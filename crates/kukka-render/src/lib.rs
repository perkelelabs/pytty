//! GPU renderer for kukka terminal surfaces: consumes [`kukka_frame::Frame`] and draws it
//! with wgpu (Metal, DirectX 12, Vulkan, GL) behind a narrow backend trait.
//!
//! Per frame: backgrounds (with the background image) come from a per-cell texture drawn by
//! one full-screen triangle; glyphs, sprites, decorations, cursor and overlays are instanced
//! quads sampling a coverage atlas and a colour atlas; inline images and the badge are
//! textured quads. Rows are cached and only rebuilt and re-uploaded when dirty.

mod adapter;
mod atlas;
mod backend;
mod badge;
mod grid;
mod overlays;
mod target;

use atlas::GlyphAtlas;
use backend::{Backend, DrawList, ImageDraw, Quad, Uniforms};
use badge::BadgeCache;
use grid::Grid;
use kukka_frame::{Frame, ImageFit};
pub use adapter::{AdapterInfo, adapter_info};
pub use kukka_text::{CellMetrics, FontConfig};
#[cfg(target_os = "linux")]
pub use target::{DMABUF_FOURCC, DMABUF_MODIFIER, DmabufFrame};
#[cfg(target_os = "macos")]
pub use target::MetalLayer;
pub use target::SurfaceTarget;
use target::Target;
#[cfg(windows)]
pub use target::WindowsTarget;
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
    /// A GPU error (validation, out of memory) while drawing. The renderer starts over on
    /// the next frame; give it a new `Frame` (`Frame::default()`) then, so the core sends
    /// everything again, images included.
    #[error("GPU: {0}")]
    Gpu(String),
    /// The GPU device is gone (driver reset, GPU removed). The renderer starts over on a new
    /// device on the next frame; give it a new `Frame` then, as after [`RenderError::Gpu`].
    #[error("GPU device lost")]
    DeviceLost,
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
    target: Target,
    /// The last frame hit a GPU error: start over before the next one.
    failed: bool,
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
        let backend = backend::wgpu::WgpuBackend::new(target.clone(), size_px.0.max(1), size_px.1.max(1))?;
        let atlas = GlyphAtlas::new(backend.max_texture_size());
        Ok(Self {
            backend: Box::new(backend),
            target: Target(target),
            failed: false,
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

    /// Draws `frame` and presents it, catching GPU errors: after one the renderer starts over
    /// on the next frame, on a new device if the old one is lost. On macOS this waits until
    /// Core Animation frees a drawable if it holds both (fetched ahead, so rarely; at most a
    /// second, then the frame is skipped), so use one render thread per pane. Nothing is
    /// presented while the window is occluded.
    pub fn render(&mut self, frame: &Frame) -> Result<(), RenderError> {
        if self.failed || self.backend.device_lost() {
            self.start_over()?;
        }
        let scope = self.backend.error_scope();
        let drawn = self.draw_frame(frame);
        if let Some(error) = scope.finish() {
            log::error!("GPU error drawing a frame, starting over: {error}");
            self.failed = true;
            return Err(RenderError::Gpu(error));
        }
        if self.backend.device_lost() {
            self.failed = true;
            return Err(RenderError::DeviceLost);
        }
        drawn
    }

    /// Drops all GPU state and builds it again: a new backend (on a new device if the old one
    /// is lost), with glyphs rasterized and rows built afresh. Images are gone until sent
    /// again. On failure the renderer tries again at the next frame.
    fn start_over(&mut self) -> Result<(), RenderError> {
        // The old backend goes first: a window may only have one swap chain.
        self.backend = Box::new(backend::Unavailable);
        self.failed = true;
        let backend = backend::wgpu::WgpuBackend::new(self.target.0.clone(), self.size.0, self.size.1)?;
        self.atlas = GlyphAtlas::new(backend.max_texture_size());
        self.backend = Box::new(backend);
        self.grid = Grid::new();
        self.badge = BadgeCache::default();
        self.failed = false;
        log::info!("renderer started over on a new GPU backend");
        Ok(())
    }

    fn draw_frame(&mut self, frame: &Frame) -> Result<(), RenderError> {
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
        self.under.clear();
        self.over.clear();
        // Timestamps first: the cursor and prompt marks go over them.
        self.grid.timestamp_quads(frame, &mut self.fonts, &mut self.atlas, &mut self.over);
        overlays::overlay_quads(frame, &metrics, surface, &mut self.under, &mut self.over);
        self.grid.preedit_quads(frame, &mut self.fonts, &mut self.atlas, &mut self.over);
        self.over.extend(overlays::flash_quad(frame, surface));
        overlays::image_draws(frame, &metrics, &mut self.images);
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
        self.backend.draw(&list)
    }

    /// Calls `f`, from a Core Animation thread, with the host time in seconds (the clock of
    /// `CACurrentMediaTime` and `CLOCK_UPTIME_RAW`) at which the next frame this renderer
    /// presents reached the display; 0 when it never did (a layer outside any window). For
    /// latency measurements.
    #[cfg(target_os = "macos")]
    pub fn trace_next_present(&mut self, f: impl FnOnce(f64) + Send + 'static) {
        self.backend.trace_next_present(Box::new(f));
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
        let scope = self.backend.error_scope();
        let pixels = self.backend.read_pixels();
        match scope.finish() {
            Some(error) => Err(RenderError::Gpu(error)),
            None => pixels,
        }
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

#[cfg(test)]
mod tests {
    use kukka_frame::{Cell, CellWidth, Row, Style};

    use super::*;

    fn frame() -> Frame {
        let style = Style { fg: kukka_frame::Rgb::WHITE, ..Style::default() };
        let cells = "kukka".chars().map(|c| Cell { text: c.to_string().into(), width: CellWidth::Narrow, style }).collect();
        Frame {
            cols: 5,
            rows: vec![Row { cells, dirty: true, wrapped: false }],
            background_opacity: 1.0,
            full_redraw: true,
            ..Frame::default()
        }
    }

    #[test]
    fn reports_the_adapter_windows_use() {
        let info = adapter_info().expect("an adapter");
        assert!(!info.name.is_empty(), "{info:?}");
        assert!(info.to_string().starts_with(&info.name), "{info}");
        if cfg!(target_os = "macos") {
            assert_eq!(info.api, "Metal", "{info:?}");
        }
    }

    /// GPU errors fail the frame instead of panicking, and the renderer starts over by itself:
    /// after a validation error on the same device, after device loss on a new one. One test,
    /// as losing the device breaks it for everything else in the process.
    #[test]
    fn gpu_errors_fail_the_frame_and_the_renderer_starts_over() {
        let font = FontConfig { thicken: Some(false), ..FontConfig::default() };
        let mut renderer = Renderer::new(SurfaceTarget::Offscreen, (96, 40), 1.0, font).unwrap();
        let frame = frame();
        renderer.render(&frame).unwrap();
        let expected = renderer.read_pixels().unwrap();

        renderer.backend.break_next_frame();
        let error = renderer.render(&frame).expect_err("an invalid copy fails validation");
        assert!(matches!(error, RenderError::Gpu(_)), "{error}");
        renderer.render(&frame).unwrap();
        assert!(renderer.read_pixels().unwrap() == expected, "the same frame after starting over");

        renderer.backend.lose_device();
        assert!(renderer.backend.device_lost());
        renderer.render(&frame).unwrap();
        assert!(!renderer.backend.device_lost(), "a new device");
        assert!(renderer.read_pixels().unwrap() == expected, "the same frame on a new device");
    }
}
