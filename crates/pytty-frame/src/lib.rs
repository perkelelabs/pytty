//! The contract between `pytty-core` (producer) and `pytty-render` (consumer).
//!
//! A [`Frame`] is a fully resolved, render-ready snapshot of one terminal surface:
//! colours are final (palette, inverse, faint, selection and minimum contrast already
//! applied by the core), so the renderer never needs to know terminal semantics. Plain data,
//! no locks, no GPU types.

pub mod wire;

use bitflags::bitflags;
pub use compact_str::CompactString;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `#rrggbb`, as config files write colours.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// WCAG relative luminance, 0.0 (black) to 1.0 (white).
    pub fn luminance(self) -> f32 {
        let [r, g, b] = self.linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG contrast ratio with `other`, 1.0 to 21.0.
    pub fn contrast(self, other: Rgb) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Moved towards `to` by `t` (0.0 keeps `self`), in sRGB like other terminals dim faint
    /// text.
    pub fn mix(self, to: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        // In 0..=255 after clamping, so the casts are exact.
        let lerp = |a: u8, b: u8| {
            (f32::from(a) + (f32::from(b) - f32::from(a)) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgb::new(lerp(self.r, to.r), lerp(self.g, to.g), lerp(self.b, to.b))
    }

    /// Drawn over `under` with opacity `alpha`, as the renderer composites translucent fills
    /// (in linear light): what an [`Overlay`] with a [`fill_alpha`](OverlayKind::fill_alpha)
    /// leaves under the text.
    pub fn over(self, under: Rgb, alpha: u8) -> Rgb {
        let a = f32::from(alpha) / 255.0;
        let (top, bottom) = (self.linear(), under.linear());
        let channel = |i: usize| linear_to_srgb(top[i] * a + bottom[i] * (1.0 - a));
        Rgb::new(channel(0), channel(1), channel(2))
    }

    /// Moved towards black or white, whichever reaches it, until it has at least `min_ratio`
    /// contrast with `bg`. Keeps the hue as long as possible (like iTerm2).
    pub fn ensure_contrast(self, bg: Rgb, min_ratio: f32) -> Rgb {
        if min_ratio <= 1.0 || self.contrast(bg) >= min_ratio {
            return self;
        }
        let target = if Rgb::WHITE.contrast(bg) >= Rgb::BLACK.contrast(bg) {
            Rgb::WHITE
        } else {
            Rgb::BLACK
        };
        self.ensure_contrast_toward(target, bg, min_ratio)
    }

    /// Moved towards `target` until it has at least `min_ratio` contrast with `bg`; `target`
    /// itself when that has less.
    pub fn ensure_contrast_toward(self, target: Rgb, bg: Rgb, min_ratio: f32) -> Rgb {
        if min_ratio <= 1.0 || self.contrast(bg) >= min_ratio {
            return self;
        }
        if target.contrast(bg) < min_ratio {
            return target;
        }
        // `hi` always reaches the ratio (at the start it is `target`), so the result does.
        // Toward black or white, the contrast only falls while the blend passes the
        // luminance of `bg`, where it is too low anyway, and then grows: so the result is
        // the smallest step. Toward another colour it can be a larger step than necessary.
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..12 {
            let mid = (lo + hi) / 2.0;
            if self.mix(target, mid).contrast(bg) >= min_ratio {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        self.mix(target, hi)
    }

    /// Channels in linear light, 0.0 to 1.0.
    fn linear(self) -> [f32; 3] {
        [
            srgb_to_linear(self.r),
            srgb_to_linear(self.g),
            srgb_to_linear(self.b),
        ]
    }
}

/// An 8-bit sRGB channel in linear light, 0.0 to 1.0.
pub fn srgb_to_linear(v: u8) -> f32 {
    let v = f32::from(v) / 255.0;
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear light (0.0 to 1.0) as an 8-bit sRGB channel, rounded.
pub fn linear_to_srgb(v: f32) -> u8 {
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    // In 0..=255 after clamping, so the cast is exact.
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Attrs: u16 {
        const BOLD = 1 << 0;
        const ITALIC = 1 << 1;
        const STRIKETHROUGH = 1 << 2;
        const OVERLINE = 1 << 3;
        /// Text is not drawn (SGR 8); background still is.
        const INVISIBLE = 1 << 4;
        /// Part of an OSC 8 hyperlink.
        const HYPERLINK = 1 << 5;
        /// Hyperlink or smart-selection match currently under the pointer.
        const HOVERED_LINK = 1 << 6;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Rgb,
    pub bg: Rgb,
    /// `None` means "same as fg".
    pub underline_color: Option<Rgb>,
    pub underline: Underline,
    pub attrs: Attrs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CellWidth {
    #[default]
    Narrow,
    /// First column of a double-width grapheme.
    Wide,
    /// Second column of a wide grapheme; renderer draws nothing for it.
    Spacer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// One grapheme cluster; empty means blank cell.
    pub text: CompactString,
    pub width: CellWidth,
    pub style: Style,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// Set when the row changed since the previous frame of the same surface.
    pub dirty: bool,
    /// Row ends with a soft wrap (used for ligature shaping across lines: never shape across).
    pub wrapped: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorShape {
    #[default]
    Block,
    HollowBlock,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    pub color: Rgb,
    /// Colour of the glyph under a block cursor.
    pub text_color: Rgb,
    /// Cursor covers a wide grapheme.
    pub wide: bool,
}

/// A rectangle in cell coordinates, end exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellRect {
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayKind {
    SearchMatch,
    ActiveSearchMatch,
    /// Shell-integration prompt mark in the left gutter.
    PromptMark {
        success: Option<bool>,
    },
    TriggerHighlight,
    /// The cursor's row (iTerm2's cursor guide), filled across the whole pane width.
    CursorGuide,
}

impl OverlayKind {
    /// Opacity of the fill drawn under the text of the overlay's cells, blended as
    /// [`Rgb::over`]; `None` for marks drawn beside the text.
    pub const fn fill_alpha(self) -> Option<u8> {
        match self {
            OverlayKind::SearchMatch | OverlayKind::TriggerHighlight => Some(0x60),
            OverlayKind::ActiveSearchMatch => Some(0xA0),
            OverlayKind::CursorGuide => Some(0x20),
            OverlayKind::PromptMark { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overlay {
    pub kind: OverlayKind,
    pub rect: CellRect,
    pub color: Rgb,
}

/// Pixel data the renderer uploads once and caches by `id`.
#[derive(Clone, Debug)]
pub struct ImageData {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Straight (non-premultiplied) RGBA8, `width * height * 4` bytes.
    pub rgba: std::sync::Arc<[u8]>,
}

/// Placement of an inline image (OSC 1337 File, kitty graphics, sixel). Pixel values are
/// device pixels of the cell grid: the `cell_width` and `cell_height` the frontend gives the
/// core (the renderer's cell size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImagePlacement {
    pub image_id: u64,
    /// Cell of the image's top-left corner; negative when scrolled partially off-screen.
    pub col: i32,
    pub row: i32,
    /// Offset of the top-left corner inside that cell, px (kitty `X`, `Y`).
    pub offset: [u32; 2],
    /// Drawn size, px: the image, or its `source` part, is scaled to exactly this (the core
    /// resolves kitty `c`/`r` or natural size, iTerm2 width, height and aspect, sixel size).
    pub size: [u32; 2],
    /// Part of the image to draw in image pixels: x, y, width, height (kitty `x`, `y`, `w`,
    /// `h`). `None` draws the whole image.
    pub source: Option<[u32; 4]>,
    /// Stacking, kitty's `z`: at or above 0 over text, below 0 under text, below
    /// [`Z_BELOW_BACKGROUNDS`] also under cells with a non-default background. Higher draws
    /// over lower; equal `z` keeps the order of [`Frame::images`]. iTerm2 and sixel images: -1.
    pub z: i32,
}

/// Images with a `z` below this draw under cells with a non-default background too (kitty's
/// `INT32_MIN / 2`).
pub const Z_BELOW_BACKGROUNDS: i32 = i32::MIN / 2;

/// IME composition text, drawn by the renderer over the grid at (`col`, `row`): shaped with
/// the terminal font on opaque cells, underlined, with a caret in the cursor colour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    pub text: String,
    /// Caret position as a byte offset into `text`.
    pub cursor_byte: usize,
    /// Cell where the composition starts (normally the cursor).
    pub col: u16,
    pub row: u16,
    /// Resolved colours (normally the theme's default foreground and background).
    pub fg: Rgb,
    pub bg: Rgb,
}

#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub cols: u16,
    pub rows: Vec<Row>,
    /// `None` when hidden (DECTCEM off, blink phase off, or unfocused-hidden).
    pub cursor: Option<Cursor>,
    pub background: Rgb,
    /// 0.0 fully transparent .. 1.0 opaque; applied to `background`-coloured cells only.
    pub background_opacity: f32,
    pub overlays: Vec<Overlay>,
    pub images: Vec<ImagePlacement>,
    /// Images referenced by `images` that the renderer has not been given yet.
    pub new_images: Vec<ImageData>,
    /// Ids of images the core deleted; the renderer frees their textures. An id given
    /// in `new_images` again later is uploaded afresh.
    pub dropped_images: Vec<u64>,
    /// Every row is dirty (resize, palette change, scroll); renderer must redraw all.
    pub full_redraw: bool,
    /// Active IME composition; `None` when not composing.
    pub preedit: Option<Preedit>,
    /// The pane's badge; `None` without one.
    pub badge: Option<Badge>,
    /// Visual bell: how strongly the whole pane flashes, 0.0 (not at all) to 1.0. The core
    /// animates it after a bell, reporting a change every frame until it is back at 0.
    pub flash: f32,
    /// Image over the default background, under everything else.
    pub background_image: Option<BackgroundImage>,
    /// The pane gets broadcast input (iTerm2's Broadcast Input): the renderer stripes it.
    pub broadcast: bool,
    /// When each visible row was last written (iTerm2's Show Timestamps), while the pane shows
    /// its timestamp column; `None` otherwise. The column is [`TIMESTAMP_COLUMNS`] wide, right
    /// of the grid's last column: the pane is that much wider than `cols`.
    pub timestamps: Option<Timestamps>,
}

/// Columns that a pane gives to its timestamp column while it shows
/// ([`Frame::timestamps`]): the grid ends at their left, and the times are drawn in them.
pub const TIMESTAMP_COLUMNS: u16 = 10;

/// The longest time text, in characters, that the timestamp column takes.
pub const TIMESTAMP_MAX_CHARS: usize = 10;

/// Row times, drawn in the timestamp column right of the grid: right-aligned, on the row's
/// baseline, smaller than the terminal text. A row showing the same time as the row right
/// above it gets no time drawn: a repeat mark with `repeat_mark`, else nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timestamps {
    /// Text colour (a dimmed foreground).
    pub color: Rgb,
    /// Rows with a time, top to bottom; rows never written are left out.
    pub rows: Vec<RowTimestamp>,
    /// A row that repeats the time above gets a repeat mark (iTerm2's ditto mark: two thin
    /// vertical lines the height of the row, under the middle of a time of day).
    pub repeat_mark: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowTimestamp {
    pub row: u16,
    /// Local time as the core formats it ("14:03:59", "Mon 14:03", "2026-10-12"), at most
    /// [`TIMESTAMP_MAX_CHARS`] characters.
    pub text: CompactString,
}

/// A pane badge (iTerm2's): text in the terminal font's bold face, as large as fits half the
/// pane's width and a fifth of its height, in a corner of the pane, under the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Badge {
    /// One or more lines, split at `\n`.
    pub text: String,
    pub color: Rgb,
    /// Opacity, 0.0 to 1.0.
    pub alpha: f32,
    pub position: BadgePosition,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BadgePosition {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

/// An image under the cells with the default background and in the padding. Its pixels come
/// like those of inline images, in [`Frame::new_images`] until its id is dropped; send them
/// in the frame that first names the id here, so the renderer prepares them for scaling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackgroundImage {
    pub image_id: u64,
    /// How much the image covers the background colour, 0.0 to 1.0; `background_opacity`
    /// then applies to the result.
    pub opacity: f32,
    pub fit: ImageFit,
}

/// How a background image fills the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageFit {
    /// Scaled to fit inside the pane, centred; the background colour shows around it.
    Contain,
    /// Scaled to cover the pane, centred and cropped.
    Cover,
    /// Stretched to the pane's size.
    Stretch,
    /// Repeated from the top-left corner at its size in logical pixels.
    Tile,
}

impl Frame {
    pub fn row_count(&self) -> u16 {
        u16::try_from(self.rows.len()).unwrap_or(u16::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_extremes() {
        assert!((Rgb::BLACK.contrast(Rgb::WHITE) - 21.0).abs() < 0.01);
        assert!((Rgb::WHITE.contrast(Rgb::WHITE) - 1.0).abs() < 0.001);
    }

    #[test]
    fn raises_contrast_only_when_needed() {
        let bg = Rgb::new(30, 30, 30);
        let dim = Rgb::new(50, 50, 50);
        let fixed = dim.ensure_contrast(bg, 4.5);
        assert!(fixed.contrast(bg) >= 4.5);
        assert!(fixed.contrast(bg) < 5.0, "moves no further than needed");
        let fine = Rgb::new(220, 220, 220);
        assert_eq!(fine.ensure_contrast(bg, 4.5), fine);
        assert_eq!(dim.ensure_contrast(bg, 1.0), dim);
        // Darker than a dark background: through its luminance towards white.
        let below = Rgb::new(10, 10, 10).ensure_contrast(Rgb::new(60, 60, 60), 4.5);
        assert!(
            below.contrast(Rgb::new(60, 60, 60)) >= 4.5 && below.luminance() > 0.2,
            "{below:?}"
        );
    }

    #[test]
    fn raises_contrast_towards_a_given_colour() {
        let (bg, toward) = (Rgb::new(30, 30, 30), Rgb::new(200, 220, 255));
        let dim = Rgb::new(40, 40, 90);
        let fixed = dim.ensure_contrast_toward(toward, bg, 3.0);
        assert!(
            fixed.contrast(bg) >= 3.0 && fixed.contrast(bg) < 3.5,
            "{fixed:?}"
        );
        assert!(
            fixed.b > fixed.r,
            "keeps the hue of both colours: {fixed:?}"
        );
        let fine = Rgb::new(200, 200, 200);
        assert_eq!(fine.ensure_contrast_toward(toward, bg, 3.0), fine);
        // `toward` itself is too close to the background: it is the best there is.
        let grey = Rgb::new(60, 60, 60);
        assert_eq!(dim.ensure_contrast_toward(grey, bg, 3.0), grey);
    }

    #[test]
    fn fills_blend_in_linear_light() {
        let (red, blue) = (Rgb::new(255, 0, 0), Rgb::new(0, 0, 255));
        assert_eq!(red.over(blue, 255), red);
        assert_eq!(red.over(blue, 0), blue);
        // Half of white over black is 0.5 in linear light: 188 in sRGB, not 128.
        assert_eq!(Rgb::WHITE.over(Rgb::BLACK, 128), Rgb::new(188, 188, 188));
        assert_eq!(
            Rgb::new(0x81, 0xa2, 0xbe).mix(Rgb::BLACK, 0.5),
            Rgb::new(0x41, 0x51, 0x5f)
        );
    }
}
