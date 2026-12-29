//! Inline images: the kitty graphics protocol, iTerm2 files (OSC 1337 `File`) and sixel.
//!
//! All three live in the engine's kitty image storage, which pins each placement to its
//! rows: placements scroll and reflow with the text, leave with the scrollback, are cleared
//! with the screen, and the storage keeps to the memory budget by evicting the oldest
//! images. Kitty commands reach the engine as they are. iTerm2 files and sixel graphics are
//! taken from the stream by the sniffer, decoded and scaled without the terminal
//! ([`InlineImage::prepare`]) and placed at the cursor as kitty images
//! ([`crate::Vt::place_image`]); the cursor then moves the way the original protocol moves
//! it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Cursor, Write as _};
use std::sync::Arc;

use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD};
use base64::engine::{DecodePaddingMode, Engine};
use icy_sixel::{DcsSettings, SixelImage};
use libghostty_vt::Terminal;
use libghostty_vt::kitty::graphics::{ImageFormat, PlacementIterator};
use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::terminal::{Point, PointCoordinate, PointSpace};
use pytty_frame::{ImageData, ImagePlacement};

use crate::Result;

/// What the engine may keep in images per screen (primary and alternate) unless configured
/// otherwise, as in kitty and Ghostty.
pub const DEFAULT_IMAGE_MEMORY: u64 = 320 * 1024 * 1024;

/// First kitty image id given to iTerm2 and sixel images. Programs pick small ids and the
/// engine numbers anonymous images up from 2^31 - 1, so this range stays clear of both.
const FIRST_INLINE_ID: u32 = 0xF000_0000;

/// Largest width or height of an image the engine stores.
pub(crate) const MAX_DIMENSION: u32 = 10_000;

/// Sixel colour registers (the decoder's palette).
pub(crate) const SIXEL_REGISTERS: u16 = 256;

/// Largest width or height of a file decoded before scaling.
const MAX_SOURCE_DIMENSION: u32 = 20_000;

/// Raw bytes per kitty transmission chunk: a multiple of 3, so every chunk but the last
/// encodes to base64 without padding, and well under the engine's 65 MiB per sequence.
const CHUNK_BYTES: usize = 3 * 1024 * 1024;

/// Placements kept for [`InlineImages::place`] to replace; older ones are forgotten.
const MAX_TRACKED: usize = 256;

/// Bytes of uploaded images the renderer may keep for images not on screen, per view.
const TEXTURE_BUDGET: usize = 128 * 1024 * 1024;

/// Stacking of iTerm2 and sixel images: under text, over cell backgrounds. In both
/// protocols the image is cell content that later text replaces; after a sixel the cursor
/// stays on the image's last row, where text drawn over it must stay readable.
const INLINE_Z: i32 = -1;

/// Cell size assumed before the frontend reports one.
const FALLBACK_CELL: (u32, u32) = (8, 16);

/// Base64 as iTerm2 programs send it: padding optional, stray trailing bits tolerated.
const LENIENT_BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// An image sequence the sniffer took from the stream.
#[derive(Debug)]
pub(crate) enum Capture {
    /// OSC 1337 `File`, or a `MultipartFile` that ended: its arguments and, from `start`,
    /// the base64 contents.
    File {
        args: String,
        data: Vec<u8>,
        start: usize,
    },
    /// A sixel DCS: its parameters and the data between `q` and the terminator.
    Sixel { params: Vec<u8>, data: Vec<u8> },
}

/// Where an image goes: the grid around the cursor when it arrived.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Geometry {
    pub(crate) cell_width: u32,
    pub(crate) cell_height: u32,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// The cursor column; the image's left edge.
    pub(crate) col: u16,
}

impl Geometry {
    fn cell(&self) -> (u32, u32) {
        if self.cell_width == 0 || self.cell_height == 0 {
            FALLBACK_CELL
        } else {
            (self.cell_width, self.cell_height)
        }
    }
}

/// An iTerm2 file or sixel image taken from the output. Decode it with
/// [`InlineImage::prepare`], preferably without holding the terminal (it can take a while
/// for a large photo), then give the result to [`crate::Vt::place_image`].
#[derive(Debug)]
pub struct InlineImage {
    capture: Capture,
    at: Geometry,
    id: u32,
    /// Decoding may not allocate more than this.
    max_bytes: u64,
}

/// A decoded [`InlineImage`], ready for [`crate::Vt::place_image`].
#[derive(Debug)]
pub struct PreparedImage(pub(crate) Prepared);

#[derive(Debug)]
pub(crate) enum Prepared {
    /// Kitty commands that put the image at the cursor and move the cursor past it, and
    /// the cells the image covers.
    Place {
        id: u32,
        cols: u16,
        rows: u32,
        commands: Vec<u8>,
    },
    /// An iTerm2 file sent to be saved rather than shown (`inline=0`).
    Download { name: String, data: Vec<u8> },
    /// Not an image this can decode, or too large.
    Nothing,
}

/// Decoded pixels, straight RGBA8.
struct Rgba {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl InlineImage {
    pub(crate) fn new(capture: Capture, at: Geometry, id: u32, max_bytes: u64) -> Self {
        Self {
            capture,
            at,
            id,
            max_bytes,
        }
    }

    /// Decode and scale the image and work out where it goes. Needs no terminal.
    pub fn prepare(self) -> PreparedImage {
        let prepared = match &self.capture {
            Capture::File { args, data, start } => {
                self.prepare_file(&FileArgs::parse(args), &data[*start..])
            }
            Capture::Sixel { params, data } => self.prepare_sixel(params, data),
        };
        PreparedImage(prepared.unwrap_or(Prepared::Nothing))
    }

    fn prepare_file(&self, args: &FileArgs, encoded: &[u8]) -> Option<Prepared> {
        let bytes = LENIENT_BASE64.decode(encoded).ok()?;
        if !args.inline {
            return Some(Prepared::Download {
                name: args.name.clone().unwrap_or_else(|| "Unnamed file".into()),
                data: bytes,
            });
        }
        let image = decode_file(&bytes, self.max_bytes)?;
        drop(bytes);
        let fit = Fit::file(args, (image.width, image.height), self.at);
        let (image, cells) = if fit.size.0 <= image.width && fit.size.1 <= image.height {
            // Smaller: scale here, which looks better than the GPU's filtering and keeps
            // less in memory.
            (scale_to(image, fit.size)?, None)
        } else {
            // Larger: keep the pixels and let the placement stretch them over whole cells.
            let (cell_width, cell_height) = self.at.cell();
            let cols = (f64::from(fit.size.0) / f64::from(cell_width))
                .round()
                .max(1.0) as u32;
            let rows = (f64::from(fit.size.1) / f64::from(cell_height))
                .round()
                .max(1.0) as u32;
            (image, Some((cols, (!fit.keep_aspect).then_some(rows))))
        };
        let mut commands = Vec::new();
        transmit(&mut commands, self.id, &image, cells, INLINE_Z);
        let (cols, rows) = fit.cells;
        // iTerm2 leaves the cursor right of the image on its last row.
        let col = self
            .at
            .col
            .saturating_add(cols)
            .min(self.at.cols.saturating_sub(1));
        move_cursor(&mut commands, rows.saturating_sub(1), 0, col);
        Some(Prepared::Place {
            id: self.id,
            cols,
            rows,
            commands,
        })
    }

    fn prepare_sixel(&self, params: &[u8], data: &[u8]) -> Option<Prepared> {
        let mut values = params
            .split(|&b| b == b';')
            .map(|value| std::str::from_utf8(value).ok()?.parse::<u16>().ok());
        let mut next = || values.next().flatten();
        let settings = DcsSettings::new(next(), next(), next());
        let image = SixelImage::decode_from_dcs(data, settings).ok()?;
        let width = u32::try_from(image.width).ok()?;
        let height = u32::try_from(image.height).ok()?;
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return None;
        }
        let image = Rgba {
            width,
            height,
            pixels: image.pixels,
        };
        let (cell_width, cell_height) = self.at.cell();
        let cols = u16::try_from(width.div_ceil(cell_width)).unwrap_or(u16::MAX);
        let rows = height.div_ceil(cell_height);
        // The text cursor ends on the row of the sixel cursor's last band, at the image's
        // left edge (VT340; `-` moves the sixel cursor down a six pixel band). The screen
        // still scrolls far enough to show the whole image.
        let bands = u32::try_from(memchr::memchr_iter(b'-', data).count()).unwrap_or(u32::MAX);
        let last_row = bands.saturating_mul(6) / cell_height;
        let down = rows.saturating_sub(1).max(last_row);
        let mut commands = Vec::new();
        transmit(&mut commands, self.id, &image, None, INLINE_Z);
        move_cursor(&mut commands, down, down - last_row, self.at.col);
        Some(Prepared::Place {
            id: self.id,
            cols,
            rows,
            commands,
        })
    }
}

/// OSC 1337 `File` arguments that matter here.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileArgs {
    name: Option<String>,
    width: Length,
    height: Length,
    keep_aspect: bool,
    inline: bool,
}

impl FileArgs {
    /// `key=value;...`, iTerm2's defaults for what is missing.
    fn parse(args: &str) -> Self {
        let mut parsed = Self {
            name: None,
            width: Length::Auto,
            height: Length::Auto,
            keep_aspect: true,
            inline: false,
        };
        for arg in args.split(';') {
            let (key, value) = arg.split_once('=').unwrap_or((arg, ""));
            match key {
                "name" => {
                    parsed.name = LENIENT_BASE64
                        .decode(value)
                        .ok()
                        .map(|name| String::from_utf8_lossy(&name).into_owned());
                }
                "width" => parsed.width = Length::parse(value),
                "height" => parsed.height = Length::parse(value),
                "preserveAspectRatio" => parsed.keep_aspect = truthy(value),
                "inline" => parsed.inline = truthy(value),
                _ => {}
            }
        }
        parsed
    }
}

/// A boolean the way iTerm2 reads one (`NSString.boolValue`): `Y`, `y`, `T`, `t` or a digit
/// 1 to 9 first, after spaces, a sign and zeros.
fn truthy(value: &str) -> bool {
    let value = value.trim_start().trim_start_matches(['+', '-']);
    let value = value.trim_start_matches('0');
    matches!(
        value.bytes().next(),
        Some(b'Y' | b'y' | b'T' | b't' | b'1'..=b'9')
    )
}

/// An iTerm2 `width` or `height`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Length {
    Auto,
    Cells(u32),
    Pixels(u32),
    Percent(u32),
}

impl Length {
    fn parse(value: &str) -> Self {
        let value = value.trim();
        let number = |text: &str| text.trim().parse::<u32>().ok();
        let length = if let Some(pixels) = value.strip_suffix("px") {
            number(pixels).map(Self::Pixels)
        } else if let Some(percent) = value.strip_suffix('%') {
            number(percent).map(|p| Self::Percent(p.min(100)))
        } else {
            number(value).map(Self::Cells)
        };
        length
            .filter(|&l| l != Self::Cells(0))
            .unwrap_or(Self::Auto)
    }

    /// The length in pixels, on a grid `cells` long with `cell`-pixel cells.
    fn pixels(self, cells: u16, cell: u32) -> Option<f64> {
        let cell = f64::from(cell);
        match self {
            Self::Auto => None,
            Self::Cells(n) => Some(f64::from(n) * cell),
            Self::Pixels(n) => Some(f64::from(n)),
            Self::Percent(p) => Some(f64::from(cells) * cell * f64::from(p) / 100.0),
        }
    }
}

/// How an iTerm2 image is drawn: its size in pixels, and the cells it takes (the cursor
/// moves past them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fit {
    size: (u32, u32),
    cells: (u16, u32),
    keep_aspect: bool,
}

impl Fit {
    /// iTerm2's rules: lengths in cells, pixels or percent of the grid, `auto` keeping the
    /// aspect ratio (or the image's own size if both are), a box given both ways filled
    /// with the aspect kept unless `preserveAspectRatio=0`, scaled down to fit the rest of
    /// the row.
    fn file(args: &FileArgs, (image_width, image_height): (u32, u32), at: Geometry) -> Self {
        let (cell_width, cell_height) = at.cell();
        let (iw, ih) = (f64::from(image_width), f64::from(image_height));
        let width = args.width.pixels(at.cols, cell_width);
        let height = args.height.pixels(at.rows, cell_height);
        let mut boxed = match (width, height) {
            (None, None) => (iw, ih),
            (Some(w), None) => (w, w * ih / iw),
            (None, Some(h)) => (h * iw / ih, h),
            (Some(w), Some(h)) => (w, h),
        };
        let both = width.is_some() && height.is_some();
        let keep_aspect = args.keep_aspect || !both;
        let mut size = if both && args.keep_aspect {
            let scale = (boxed.0 / iw).min(boxed.1 / ih);
            (iw * scale, ih * scale)
        } else {
            boxed
        };
        let room = f64::from(at.cols.saturating_sub(at.col).max(1)) * f64::from(cell_width);
        if boxed.0 > room {
            let scale = room / boxed.0;
            boxed = (room, boxed.1 * scale);
            size = (size.0 * scale, size.1 * scale);
        }
        let largest = size.0.max(size.1);
        if largest > f64::from(MAX_DIMENSION) {
            let scale = f64::from(MAX_DIMENSION) / largest;
            size = (size.0 * scale, size.1 * scale);
        }
        let pixels = |length: f64| (length.round() as u32).clamp(1, MAX_DIMENSION);
        let cells = |length: f64, cell: u32| (length / f64::from(cell)).ceil().max(1.0) as u32;
        Self {
            size: (pixels(size.0), pixels(size.1)),
            cells: (
                u16::try_from(cells(boxed.0, cell_width)).unwrap_or(u16::MAX),
                cells(boxed.1, cell_height),
            ),
            keep_aspect,
        }
    }
}

/// Decode an image file (PNG, JPEG, GIF's first frame, WebP, BMP, TIFF, ICO) to RGBA.
fn decode_file(bytes: &[u8], max_bytes: u64) -> Option<Rgba> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_DIMENSION);
    limits.max_image_height = Some(MAX_SOURCE_DIMENSION);
    limits.max_alloc = Some(max_bytes);
    reader.limits(limits);
    let image = reader.decode().ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    (width > 0 && height > 0).then(|| Rgba {
        width,
        height,
        pixels: image.into_raw(),
    })
}

/// An image file (PNG, JPEG, GIF's first frame, WebP, BMP, TIFF, ICO) as straight RGBA8,
/// scaled down to at most `max_side` pixels on its longer side: width, height and pixels.
/// For pictures such as background images; `None` when it does not decode.
pub fn decode_picture(bytes: &[u8], max_side: u32) -> Option<(u32, u32, Vec<u8>)> {
    let image = decode_file(bytes, DEFAULT_IMAGE_MEMORY)?;
    let longest = image.width.max(image.height);
    let image = if longest > max_side.max(1) {
        let scale = f64::from(max_side.max(1)) / f64::from(longest);
        let size = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        let target = (size(image.width), size(image.height));
        scale_to(image, target)?
    } else {
        image
    };
    Some((image.width, image.height, image.pixels))
}

/// `image` resampled to `size` (Lanczos3, alpha-aware), or as it is when the size matches.
fn scale_to(image: Rgba, (width, height): (u32, u32)) -> Option<Rgba> {
    use fast_image_resize::images::Image;
    use fast_image_resize::{PixelType, Resizer};
    if (width, height) == (image.width, image.height) {
        return Some(image);
    }
    let source =
        Image::from_vec_u8(image.width, image.height, image.pixels, PixelType::U8x4).ok()?;
    let mut scaled = Image::new(width, height, PixelType::U8x4);
    Resizer::new().resize(&source, &mut scaled, None).ok()?;
    Some(Rgba {
        width,
        height,
        pixels: scaled.into_vec(),
    })
}

/// Kitty commands that transmit `image` as `id` and place it at the cursor without moving
/// the cursor, quietly. `cells` stretches it over that many columns (and rows, if given;
/// otherwise the aspect ratio is kept).
fn transmit(out: &mut Vec<u8>, id: u32, image: &Rgba, cells: Option<(u32, Option<u32>)>, z: i32) {
    let mut chunks = image.pixels.chunks(CHUNK_BYTES).peekable();
    let mut first = true;
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        if first {
            let _ = write!(
                out,
                "\x1b_Ga=T,f=32,s={},v={},i={id},C=1,q=2,z={z}",
                image.width, image.height
            );
            if let Some((cols, rows)) = cells {
                let _ = write!(out, ",c={cols}");
                if let Some(rows) = rows {
                    let _ = write!(out, ",r={rows}");
                }
            }
            let _ = write!(out, ",m={more};");
            first = false;
        } else {
            let _ = write!(out, "\x1b_Gq=2,m={more};");
        }
        let start = out.len();
        out.resize(start + chunk.len().div_ceil(3) * 4, 0);
        let written = STANDARD.encode_slice(chunk, &mut out[start..]).unwrap_or(0);
        out.truncate(start + written);
        out.extend_from_slice(b"\x1b\\");
    }
}

/// Line feeds `down` (scrolling as needed), then up `up` rows and to column `col`.
fn move_cursor(out: &mut Vec<u8>, down: u32, up: u32, col: u16) {
    out.extend(std::iter::repeat_n(b'\n', down as usize));
    if up > 0 {
        let _ = write!(out, "\x1b[{up}A");
    }
    let _ = write!(out, "\x1b[{}G", u32::from(col) + 1);
}

/// The engine's image settings: `limit` bytes of storage per screen, 0 turning images off.
/// Programs may also load images from files, temporary files and shared memory, as kitty
/// allows (`kitten icat` uses them when it shares the filesystem).
pub(crate) fn configure(term: &mut Terminal<'static, 'static>, limit: u64) -> Result<()> {
    let on = limit > 0;
    term.set_kitty_image_storage_limit(limit)?;
    term.set_kitty_image_from_file_allowed(on)?;
    term.set_kitty_image_from_shared_mem_allowed(on)?;
    let temp = std::env::temp_dir();
    let temp = temp.to_str().filter(|_| on).map(std::path::Path::new);
    term.set_kitty_image_temp_file_dir(temp)?;
    Ok(())
}

/// Let the engine decode kitty PNG images on this thread. Its decoder is per thread.
pub(crate) fn install_png_decoder() {
    use libghostty_vt::kitty::graphics::{RustPngDecoder, set_png_decoder};
    thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    INSTALLED.with(|installed| {
        if !installed.replace(true) {
            let _ = set_png_decoder(Some(Box::new(RustPngDecoder::new())));
        }
    });
}

/// iTerm2 and sixel images placed so far, for replacing. In those protocols an image is
/// part of the cells under it, so one drawn over another replaces it; the kitty storage
/// would stack them instead (an animation drawn frame by frame would pile up), so earlier
/// images under a new one are deleted first.
pub(crate) struct InlineImages {
    /// Storage per screen in bytes; 0 turns images off.
    pub(crate) limit: u64,
    next_id: u32,
    placed: VecDeque<Placed>,
}

struct Placed {
    id: u32,
    at: TrackedGridRef,
    alt: bool,
    cols: u16,
    rows: u32,
}

impl InlineImages {
    pub(crate) fn new(limit: u64) -> Self {
        Self {
            limit,
            next_id: 0,
            placed: VecDeque::new(),
        }
    }

    pub(crate) fn next_id(&mut self) -> u32 {
        let id = FIRST_INLINE_ID + self.next_id;
        self.next_id = (self.next_id + 1) % (u32::MAX - FIRST_INLINE_ID);
        id
    }

    /// Run `commands` placing image `id` at the cursor (`cols` by `rows` cells), after
    /// deleting the earlier images it covers.
    pub(crate) fn place(
        &mut self,
        term: &mut Terminal<'static, 'static>,
        alt: bool,
        (id, cols, rows): (u32, u16, u32),
        commands: &[u8],
    ) {
        let cursor = (|| {
            let (x, y) = (term.cursor_x().ok()?, term.cursor_y().ok()?);
            term.track_grid_ref(Point::Active(PointCoordinate { x, y: y.into() }))
                .ok()
        })();
        let origin = cursor
            .as_ref()
            .and_then(|at| at.point(PointSpace::Screen).ok().flatten());
        let mut covered = Vec::new();
        self.placed.retain(|placed| {
            if placed.alt != alt {
                return true;
            }
            let Ok(Some(at)) = placed.at.point(PointSpace::Screen) else {
                return false;
            };
            let overlaps = origin.is_some_and(|origin| {
                let (x, y) = (u64::from(origin.x), u64::from(origin.y));
                let (px, py) = (u64::from(at.x), u64::from(at.y));
                px < x + u64::from(cols)
                    && x < px + u64::from(placed.cols)
                    && py < y + u64::from(rows)
                    && y < py + u64::from(placed.rows)
            });
            if overlaps {
                covered.push(placed.id);
            }
            !overlaps
        });
        for covered in covered {
            term.vt_write(format!("\x1b_Ga=d,d=I,i={covered},q=2\x1b\\").as_bytes());
        }
        term.vt_write(commands);
        if let Some(at) = cursor {
            if self.placed.len() >= MAX_TRACKED {
                self.placed.pop_front();
            }
            self.placed.push_back(Placed {
                id,
                at,
                alt,
                cols,
                rows,
            });
        }
    }
}

/// The renderer's side of the images: which ones it has, so each is uploaded once and
/// freed when it is gone. One per [`crate::RenderView`].
#[derive(Default)]
pub(crate) struct ImageSync {
    /// Uploaded images by key (the engine's image generation).
    sent: HashMap<u64, Sent>,
    sent_bytes: usize,
    frame: u64,
    placements: Option<PlacementIterator<'static>>,
}

struct Sent {
    bytes: usize,
    /// The frame that last drew it.
    drawn: u64,
}

/// A frame's images: placements bottom to top, pixels to upload, uploads to free.
#[derive(Debug, Default)]
pub(crate) struct ImageFrame {
    pub(crate) placements: Vec<ImagePlacement>,
    pub(crate) uploads: Vec<ImageData>,
    pub(crate) dropped: Vec<u64>,
}

impl ImageSync {
    /// Upload everything again (the renderer starts over).
    pub(crate) fn forget(&mut self) {
        self.sent.clear();
        self.sent_bytes = 0;
    }

    /// The visible placements of the active screen, with what to upload and free.
    pub(crate) fn collect(&mut self, term: &Terminal<'static, 'static>) -> Result<ImageFrame> {
        let mut frame = ImageFrame::default();
        self.frame += 1;
        let graphics = term.kitty_graphics()?;
        if graphics.generation()? == 0 && self.sent.is_empty() {
            // Never had an image.
            return Ok(frame);
        }
        let iterator = match &mut self.placements {
            Some(iterator) => iterator,
            None => self.placements.insert(PlacementIterator::new()?),
        };
        let mut placements = Vec::new();
        // Images placed anywhere, on screen or not.
        let mut placed = HashSet::new();
        let mut iteration = iterator.update(&graphics)?;
        while let Some(placement) = iteration.next() {
            if placement.is_virtual()? {
                continue;
            }
            let Some(image) = graphics.image(placement.image_id()?) else {
                continue;
            };
            let key = image.generation()?;
            let info = placement.placement_render_info(&image, term)?;
            if !info.viewport_visible || info.pixel_width == 0 || info.pixel_height == 0 {
                // Off screen, or gone with the scrollback: those have no place any more,
                // and the engine removes them later.
                if placement.rect(&image, term).is_ok() {
                    placed.insert(key);
                }
                continue;
            }
            placed.insert(key);
            if !self.sent.contains_key(&key) {
                // Still arriving.
                let Some(data) = image.data()? else {
                    continue;
                };
                let (width, height) = (image.width()?, image.height()?);
                let Some(rgba) = to_rgba(data, image.format()?, width, height) else {
                    continue;
                };
                self.sent_bytes += rgba.len();
                self.sent.insert(
                    key,
                    Sent {
                        bytes: rgba.len(),
                        drawn: 0,
                    },
                );
                frame.uploads.push(ImageData {
                    id: key,
                    width,
                    height,
                    rgba,
                });
            }
            if let Some(sent) = self.sent.get_mut(&key) {
                sent.drawn = self.frame;
            }
            let whole = info.source_x == 0
                && info.source_y == 0
                && info.source_width == image.width()?
                && info.source_height == image.height()?;
            placements.push((
                placement.z()?,
                ImagePlacement {
                    image_id: key,
                    col: info.viewport_col,
                    row: info.viewport_row,
                    offset: [placement.x_offset()?, placement.y_offset()?],
                    size: [info.pixel_width, info.pixel_height],
                    source: (!whole).then_some([
                        info.source_x,
                        info.source_y,
                        info.source_width,
                        info.source_height,
                    ]),
                    z: placement.z()?,
                },
            ));
        }
        // Bottom to top; newer images over older ones at the same depth.
        placements.sort_by_key(|(z, placement)| (*z, placement.image_id));
        frame.placements = placements.into_iter().map(|(_, p)| p).collect();

        // Images deleted, replaced, or with every placement gone (cleared, scrolled out of
        // the scrollback); the engine may keep the pixels until it needs the room.
        let gone: Vec<u64> = self
            .sent
            .keys()
            .filter(|key| !placed.contains(key))
            .copied()
            .collect();
        self.free(gone, &mut frame.dropped);
        // Over budget: free what is not on screen.
        if self.sent_bytes > TEXTURE_BUDGET {
            let hidden: Vec<u64> = self
                .sent
                .iter()
                .filter(|(_, sent)| sent.drawn != self.frame)
                .map(|(key, _)| *key)
                .collect();
            self.free(hidden, &mut frame.dropped);
        }
        Ok(frame)
    }

    fn free(&mut self, keys: Vec<u64>, dropped: &mut Vec<u64>) {
        for key in keys {
            if let Some(sent) = self.sent.remove(&key) {
                self.sent_bytes -= sent.bytes;
                dropped.push(key);
            }
        }
    }
}

/// Engine pixels as straight RGBA8.
fn to_rgba(data: &[u8], format: ImageFormat, width: u32, height: u32) -> Option<Arc<[u8]>> {
    let pixels = usize::try_from(width).ok()? * usize::try_from(height).ok()?;
    let take = |bytes_per_pixel: usize| data.get(..pixels.checked_mul(bytes_per_pixel)?);
    Some(match format {
        ImageFormat::Rgba => Arc::from(take(4)?),
        ImageFormat::Rgb => expand(take(3)?, 3, |p| [p[0], p[1], p[2], 255]),
        ImageFormat::GrayAlpha => expand(take(2)?, 2, |p| [p[0], p[0], p[0], p[1]]),
        ImageFormat::Gray => expand(take(1)?, 1, |p| [p[0], p[0], p[0], 255]),
        _ => return None,
    })
}

fn expand(data: &[u8], bytes_per_pixel: usize, pixel: impl Fn(&[u8]) -> [u8; 4]) -> Arc<[u8]> {
    let mut rgba = Vec::with_capacity(data.len() / bytes_per_pixel * 4);
    for p in data.chunks_exact(bytes_per_pixel) {
        rgba.extend_from_slice(&pixel(p));
    }
    rgba.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(col: u16) -> Geometry {
        Geometry {
            cell_width: 10,
            cell_height: 20,
            cols: 80,
            rows: 24,
            col,
        }
    }

    #[test]
    fn reads_file_arguments() {
        let args = FileArgs::parse("name=Zm9vLnBuZw==;size=123;width=10;height=50%;inline=1");
        assert_eq!(args.name.as_deref(), Some("foo.png"));
        assert_eq!(args.width, Length::Cells(10));
        assert_eq!(args.height, Length::Percent(50));
        assert!(args.keep_aspect && args.inline);
        let args = FileArgs::parse("width=200px;height=auto;preserveAspectRatio=0");
        assert_eq!(
            (args.width, args.height),
            (Length::Pixels(200), Length::Auto)
        );
        assert!(!args.keep_aspect && !args.inline);
        assert_eq!(FileArgs::parse("width=0;height=x").width, Length::Auto);
    }

    #[test]
    fn sizes_files_like_iterm2() {
        let fit = |args: &str, size, at| Fit::file(&FileArgs::parse(args), size, at);
        // Natural size: 95 x 30 px takes 10 x 2 cells.
        let natural = fit("", (95, 30), at(0));
        assert_eq!((natural.size, natural.cells), ((95, 30), (10, 2)));
        // Ten cells wide, aspect kept.
        let wide = fit("width=10", (50, 50), at(0));
        assert_eq!((wide.size, wide.cells), ((100, 100), (10, 5)));
        // A box both ways keeps the aspect inside it, but the cursor passes the whole box.
        let boxed = fit("width=20;height=10", (100, 50), at(0));
        assert_eq!((boxed.size, boxed.cells), ((200, 100), (20, 10)));
        let stretched = fit("width=20;height=10;preserveAspectRatio=0", (100, 50), at(0));
        assert_eq!((stretched.size, stretched.cells), ((200, 200), (20, 10)));
        assert!(!stretched.keep_aspect);
        // Wider than the rest of the row: scaled down to fit.
        let clamped = fit("", (1000, 500), at(70));
        assert_eq!((clamped.size, clamped.cells), ((100, 50), (10, 3)));
        // Percent of the grid.
        let half = fit("width=50%", (400, 200), at(0));
        assert_eq!((half.size, half.cells), ((400, 200), (40, 10)));
    }

    #[test]
    fn transmits_in_chunks() {
        let image = Rgba {
            width: 1024,
            height: 1024,
            pixels: vec![7; 1024 * 1024 * 4],
        };
        let mut out = Vec::new();
        transmit(&mut out, FIRST_INLINE_ID, &image, None, INLINE_Z);
        let text = String::from_utf8(out).unwrap();
        let chunks: Vec<&str> = text.split("\x1b\\").filter(|c| !c.is_empty()).collect();
        assert_eq!(chunks.len(), 2);
        assert!(
            chunks[0].starts_with("\x1b_Ga=T,f=32,s=1024,v=1024,i=4026531840,C=1,q=2,z=-1,m=1;")
        );
        assert!(chunks[1].starts_with("\x1b_Gq=2,m=0;"));
        let payload: String = chunks
            .iter()
            .map(|chunk| chunk.split_once(';').unwrap().1)
            .collect();
        assert_eq!(STANDARD.decode(payload).unwrap(), image.pixels);
    }

    #[test]
    fn expands_engine_formats() {
        let rgb = to_rgba(&[1, 2, 3, 4, 5, 6], ImageFormat::Rgb, 2, 1).unwrap();
        assert_eq!(&rgb[..], &[1, 2, 3, 255, 4, 5, 6, 255]);
        let gray = to_rgba(&[9, 8], ImageFormat::GrayAlpha, 1, 1).unwrap();
        assert_eq!(&gray[..], &[9, 9, 9, 8]);
        assert!(to_rgba(&[1, 2], ImageFormat::Rgba, 1, 1).is_none());
    }

    #[test]
    fn booleans_read_like_iterm2() {
        assert!(truthy("1") && truthy("yes") && truthy("true") && truthy(" 01"));
        assert!(!truthy("0") && !truthy("no") && !truthy("") && !truthy("false"));
    }
}
