//! GPU renderer for kukka terminal surfaces: consumes [`kukka_frame::Frame`] and draws it
//! with wgpu (Metal, DirectX 12, Vulkan, GL) behind a narrow backend trait.
//!
//! Per frame: backgrounds (with the background image) come from a per-cell texture drawn by
//! one full-screen triangle; glyphs, sprites, decorations, cursor and overlays are instanced
//! quads sampling a coverage atlas and a colour atlas; inline images and the badge are
//! textured quads. Rows are cached and only rebuilt and re-uploaded when dirty.

mod atlas;
mod backend;
mod badge;
mod grid;

#[cfg(any(target_os = "macos", windows))]
use std::ffi::c_void;
#[cfg(any(target_os = "macos", windows))]
use std::ptr::NonNull;

use atlas::GlyphAtlas;
use backend::{Backend, DrawList, ImageDraw, Quad, Uniforms};
use badge::BadgeCache;
use grid::Grid;
use kukka_frame::{Frame, ImageFit};
pub use kukka_text::{CellMetrics, FontConfig};
use kukka_text::Fonts;

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("font: {0}")]
    Font(#[from] kukka_text::Error),
    #[error("no compatible GPU adapter: {0}")]
    Adapter(String),
    #[error("GPU device: {0}")]
    Device(String),
    #[error("surface: {0}")]
    Surface(String),
    #[error("operation needs a {0} target")]
    WrongTarget(&'static str),
}

/// A `CAMetalLayer` owned by the frontend's view.
#[cfg(target_os = "macos")]
pub struct MetalLayer(NonNull<c_void>);

#[cfg(target_os = "macos")]
impl MetalLayer {
    /// # Safety
    /// `layer` must point to a `CAMetalLayer` that outlives the [`Renderer`]. The frontend
    /// keeps the layer's `contentsScale` and bounds in sync with the window.
    pub unsafe fn new(layer: NonNull<c_void>) -> Self {
        Self(layer)
    }
}

/// A Win32 window or DirectComposition visual to present into.
#[cfg(windows)]
pub struct WindowsTarget(pub(crate) WindowsHandle);

#[cfg(windows)]
pub(crate) enum WindowsHandle {
    Hwnd(std::num::NonZeroIsize),
    CompositionVisual(NonNull<c_void>),
}

#[cfg(windows)]
impl WindowsTarget {
    /// An `IDCompositionVisual*`: supports transparency (Mica, background opacity). Call
    /// `IDCompositionDevice::Commit` once after [`Renderer::new`].
    ///
    /// # Safety
    /// `visual` must be a valid `IDCompositionVisual` that outlives the [`Renderer`].
    pub unsafe fn composition_visual(visual: NonNull<c_void>) -> Self {
        Self(WindowsHandle::CompositionVisual(visual))
    }

    /// An `HWND`. Swap chains on a window cannot be transparent.
    ///
    /// # Safety
    /// `hwnd` must be a valid window that outlives the [`Renderer`].
    pub unsafe fn hwnd(hwnd: std::num::NonZeroIsize) -> Self {
        Self(WindowsHandle::Hwnd(hwnd))
    }
}

/// Where frames go.
pub enum SurfaceTarget {
    #[cfg(target_os = "macos")]
    MetalLayer(MetalLayer),
    #[cfg(windows)]
    Windows(WindowsTarget),
    /// An offscreen texture, read back with [`Renderer::read_pixels`] (tests, screenshots).
    Offscreen,
    /// Exportable dmabufs for GTK's `GdkDmabufTextureBuilder`, see [`Renderer::dmabuf`].
    #[cfg(target_os = "linux")]
    Dmabuf,
}

/// DRM fourcc of exported dmabufs: `AB24` (`DRM_FORMAT_ABGR8888`: bytes R, G, B, A in
/// memory, the layout of Vulkan R8G8B8A8), sRGB-encoded, premultiplied alpha.
#[cfg(target_os = "linux")]
pub const DMABUF_FOURCC: u32 = u32::from_le_bytes(*b"AB24");

/// DRM format modifier of exported dmabufs: `DRM_FORMAT_MOD_LINEAR`.
#[cfg(target_os = "linux")]
pub const DMABUF_MODIFIER: u64 = 0;

/// A frame exported as a dmabuf. The fd stays owned by the renderer; hand it to
/// `GdkDmabufTextureBuilder` (dup it if GTK should own a copy) and call
/// [`Renderer::release_dmabuf`] with `id` once GTK releases the texture.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug)]
pub struct DmabufFrame {
    pub id: u64,
    pub fd: std::os::fd::RawFd,
    /// Always [`DMABUF_FOURCC`].
    pub fourcc: u32,
    /// Always [`DMABUF_MODIFIER`].
    pub modifier: u64,
    pub offset: u32,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
}

/// Space around the grid, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Padding {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Padding {
    pub fn uniform(px: f32) -> Self {
        Self { left: px, top: px, right: px, bottom: px }
    }
}

/// Where a background image of `image` px goes on a surface of `surface` px: its
/// rectangle (one tile when it repeats) and whether it repeats.
fn background_rect(fit: ImageFit, image: [u32; 2], surface: (u32, u32), scale_factor: f32) -> ([f32; 4], bool) {
    let [iw, ih] = image.map(|v| v.max(1) as f32);
    let (sw, sh) = (surface.0 as f32, surface.1 as f32);
    let centred = |scale: f32| {
        let (w, h) = (iw * scale, ih * scale);
        [(sw - w) / 2.0, (sh - h) / 2.0, w, h]
    };
    match fit {
        ImageFit::Contain => (centred((sw / iw).min(sh / ih)), false),
        ImageFit::Cover => (centred((sw / iw).max(sh / ih)), false),
        ImageFit::Stretch => ([0.0, 0.0, sw, sh], false),
        ImageFit::Tile => ([0.0, 0.0, iw * scale_factor, ih * scale_factor], true),
    }
}

/// Pixels read back from an offscreen target: sRGB RGBA8, straight alpha, rows top down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Moves to a render thread with the frame source.
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Renderer>();
};

pub struct Renderer {
    backend: Box<dyn Backend>,
    fonts: Fonts,
    scale_factor: f32,
    size: (u32, u32),
    padding: Padding,
    grid: Grid,
    atlas: GlyphAtlas,
    under: Vec<Quad>,
    over: Vec<Quad>,
    images: [Vec<ImageDraw>; 3],
    badge: BadgeCache,
}

impl Renderer {
    /// Creates a renderer drawing to `target`, which is `size_px` device pixels large.
    pub fn new(target: SurfaceTarget, size_px: (u32, u32), scale_factor: f32, font: FontConfig) -> Result<Self, RenderError> {
        let fonts = Fonts::new(&font, scale_factor)?;
        let backend = backend::wgpu::WgpuBackend::new(target, size_px.0.max(1), size_px.1.max(1))?;
        let atlas = GlyphAtlas::new(backend.max_texture_size());
        Ok(Self {
            backend: Box::new(backend),
            fonts,
            scale_factor,
            size: (size_px.0.max(1), size_px.1.max(1)),
            padding: Padding::default(),
            grid: Grid::new(),
            atlas,
            under: Vec::new(),
            over: Vec::new(),
            images: Default::default(),
            badge: BadgeCache::default(),
        })
    }

    /// The target changed size or moved to a display with another scale factor. A new scale
    /// changes the cell size: ask [`grid_size_for`](Self::grid_size_for) again.
    pub fn resize(&mut self, width: u32, height: u32, scale_factor: f32) -> Result<(), RenderError> {
        if scale_factor != self.scale_factor {
            self.scale_factor = scale_factor;
            self.reload_fonts(self.fonts.config().clone())?;
        }
        self.size = (width.max(1), height.max(1));
        self.backend.resize(self.size.0, self.size.1);
        Ok(())
    }

    pub fn set_font(&mut self, font: FontConfig) -> Result<(), RenderError> {
        self.reload_fonts(font)
    }

    fn reload_fonts(&mut self, font: FontConfig) -> Result<(), RenderError> {
        self.fonts = Fonts::new(&font, self.scale_factor)?;
        self.atlas.clear();
        self.grid.invalidate();
        Ok(())
    }

    pub fn set_padding(&mut self, padding: Padding) {
        self.padding = padding;
    }

    /// Cell size in device pixels.
    pub fn cell_size(&self) -> (u32, u32) {
        let m = self.fonts.metrics();
        (m.cell_width, m.cell_height)
    }

    pub fn metrics(&self) -> &CellMetrics {
        self.fonts.metrics()
    }

    /// Columns and rows that fit a target of `width` x `height` device pixels.
    pub fn grid_size_for(&self, width: u32, height: u32) -> (u16, u16) {
        let [left, top, right, bottom] = self.padding_px();
        let (cw, ch) = self.cell_size();
        let cols = (width as i32 - left - right).max(0) as u32 / cw;
        let rows = (height as i32 - top - bottom).max(0) as u32 / ch;
        (cols.clamp(1, u16::MAX as u32) as u16, rows.clamp(1, u16::MAX as u32) as u16)
    }

    fn padding_px(&self) -> [i32; 4] {
        let p = self.padding;
        [p.left, p.top, p.right, p.bottom].map(|v| (v * self.scale_factor).round() as i32)
    }

    /// Draws `frame` and presents it. On macOS this waits until Core Animation frees a
    /// drawable if it holds all of them (up to a second, then the frame is skipped); a render
    /// thread serving several panes should use [`try_render`](Self::try_render) instead.
    pub fn render(&mut self, frame: &Frame) -> Result<(), RenderError> {
        self.draw(frame, true).map(|_| ())
    }

    /// Like [`render`](Self::render), but never waits for a drawable. When Core Animation
    /// still holds every drawable (macOS), the frame is taken in (its changes uploaded) but
    /// not presented, and this returns `Ok(false)`; call it again later, at the next
    /// display-link tick for example, and that frame shows this one's content even if nothing
    /// changed. Also `false` while the window is occluded. Other targets never wait.
    pub fn try_render(&mut self, frame: &Frame) -> Result<bool, RenderError> {
        self.draw(frame, false)
    }

    fn draw(&mut self, frame: &Frame, wait: bool) -> Result<bool, RenderError> {
        for &id in &frame.dropped_images {
            self.backend.remove_image(id);
        }
        let background_id = frame.background_image.map(|b| b.image_id);
        for image in &frame.new_images {
            self.backend.upload_image(image, Some(image.id) == background_id);
        }
        let (cols, rows) = (frame.cols, frame.row_count());
        if self.grid.size() != (cols, rows) {
            self.grid.resize(cols, rows);
        }
        self.atlas.begin_frame();
        // A full atlas evicts its least recently used glyphs and rebuilds every row; if that
        // is not enough it starts over, and as a last resort skips what does not fit.
        for attempt in 0..3 {
            let strict = attempt < 2;
            match self.grid.update(frame, &mut self.fonts, &mut self.atlas, strict) {
                Ok(()) => break,
                Err(atlas::AtlasFull) if attempt == 0 => self.atlas.evict(),
                Err(atlas::AtlasFull) => self.atlas.clear(),
            }
            log::debug!("glyph atlas full, rebuilding rows");
        }
        let metrics = *self.fonts.metrics();
        let [left, top, ..] = self.padding_px();
        let surface = [-left, -top, self.size.0 as i32, self.size.1 as i32];
        grid::overlay_quads(frame, &metrics, surface, &mut self.under, &mut self.over);
        self.grid.preedit_quads(frame, &mut self.fonts, &mut self.atlas, &mut self.over);
        self.over.extend(grid::flash_quad(frame, surface));
        grid::image_draws(frame, &metrics, &mut self.images);
        let badge = self.badge.update(frame.badge.as_ref(), &self.fonts, self.scale_factor, self.size, self.backend.as_mut());
        let background = frame
            .background_image
            .and_then(|image| Some((image, self.backend.image_size(image.image_id)?)))
            .map(|(image, size)| (image, background_rect(image.fit, size, self.size, self.scale_factor)));
        let bg = frame.background;
        let contrast = self.fonts.text_contrast();
        let uniforms = Uniforms {
            viewport: [self.size.0 as f32, self.size.1 as f32],
            grid_origin: [left as f32, top as f32],
            cell_size: [metrics.cell_width as f32, metrics.cell_height as f32],
            grid_size: [cols as u32, rows as u32],
            padding_color: [
                bg.r as f32 / 255.0,
                bg.g as f32 / 255.0,
                bg.b as f32 / 255.0,
                frame.background_opacity.clamp(0.0, 1.0),
            ],
            text_gamma: contrast.gamma_ratios,
            text_contrast: [contrast.enhanced_contrast, 0.0, 0.0, 0.0],
            // A valid rectangle without an image too: the transparent texel is still sampled.
            background_rect: background.map_or([0.0, 0.0, 1.0, 1.0], |(_, (rect, _))| rect),
            background_image: background
                .map_or([0.0; 4], |(image, (_, repeat))| [image.opacity.clamp(0.0, 1.0), f32::from(u8::from(repeat)), 0.0, 0.0]),
        };
        self.atlas.flush(self.backend.as_mut());
        let row_lengths = self.grid.upload(self.backend.as_mut());
        let list = DrawList {
            uniforms,
            row_lengths,
            under: &self.under,
            over: &self.over,
            images: [&self.images[0], &self.images[1], &self.images[2]],
            background_image: background.map(|(image, (_, repeat))| (image.image_id, repeat)),
            badge: badge.map(|[x, y, w, h]| [x - left as f32, y - top as f32, w, h]),
        };
        self.backend.draw(&list, wait)
    }

    /// GPU buffers and textures this renderer has created, counting the staging memory wgpu
    /// creates for one-off uploads (images). It stays constant while frames only change
    /// content: per-frame uploads go through persistent staging buffers. For tests and
    /// diagnostics.
    pub fn gpu_allocations(&self) -> u64 {
        self.backend.gpu_allocations()
    }

    /// Pixels of the last rendered frame. Offscreen targets only.
    pub fn read_pixels(&mut self) -> Result<Image, RenderError> {
        self.backend.read_pixels()
    }

    /// The dmabuf holding the last rendered frame. Dmabuf targets only. The buffer is not
    /// rendered into again until [`release_dmabuf`](Self::release_dmabuf).
    #[cfg(target_os = "linux")]
    pub fn dmabuf(&mut self) -> Option<DmabufFrame> {
        self.backend.dmabuf()
    }

    /// GTK released the texture made from dmabuf `id`; the buffer can be reused.
    #[cfg(target_os = "linux")]
    pub fn release_dmabuf(&mut self, id: u64) {
        self.backend.release_dmabuf(id);
    }
}
