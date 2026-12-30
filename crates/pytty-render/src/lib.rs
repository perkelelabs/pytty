//! GPU renderer for pytty terminal surfaces: consumes [`pytty_frame::Frame`] and draws it
//! with wgpu (Metal, DirectX 12, Vulkan, GL) behind a narrow backend trait.
//!
//! Per frame: backgrounds (with the background image) come from a per-cell texture drawn by
//! one full-screen triangle; glyphs, sprites, decorations, cursor and overlays are instanced
//! quads sampling a coverage atlas and a colour atlas; inline images and the badge are
//! textured quads. Rows are cached and only rebuilt and re-uploaded when dirty.

mod adapter;
#[cfg(test)]
mod alloc_tests;
mod atlas;
mod backend;
mod badge;
mod grid;
mod overlays;
mod target;
mod text;

// The scenes of the integration tests, for unit tests.
#[cfg(test)]
extern crate self as pytty_render;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

use backend::{Backend, DrawList, ImageDraw, Quad, Uniforms};
use badge::BadgeCache;
use grid::Grid;
use std::sync::Arc;
use text::SharedText;

pub use adapter::{AdapterInfo, adapter_info};
use pytty_frame::{Frame, ImageFit};
pub use pytty_text::{CellMetrics, FontConfig};
#[cfg(not(target_family = "wasm"))]
pub(crate) use std::time::Instant;
#[cfg(target_family = "wasm")]
pub(crate) use web_time::Instant;

#[cfg(target_vendor = "apple")]
pub use target::MetalLayer;
pub use target::SurfaceTarget;
use target::Target;
#[cfg(windows)]
pub use target::WindowsTarget;
#[cfg(target_os = "linux")]
pub use target::{DMABUF_FOURCC, DMABUF_MODIFIER, DmabufFrame};

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("font: {0}")]
    Font(#[from] pytty_text::Error),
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
        Self {
            left: px,
            top: px,
            right: px,
            bottom: px,
        }
    }
}

/// Whether `target` is in a window: renderers in windows share one device, offscreen ones
/// another.
fn is_windowed(target: &SurfaceTarget) -> bool {
    !matches!(target, SurfaceTarget::Offscreen)
}

/// Where a background image of `image` px goes on a surface of `surface` px: its
/// rectangle (one tile when it repeats) and whether it repeats.
fn background_rect(
    fit: ImageFit,
    image: [u32; 2],
    surface: (u32, u32),
    scale_factor: f32,
) -> ([f32; 4], bool) {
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

/// Starts, on background threads, the work the first renderer in a window would otherwise
/// do on the critical path to the first frame: creating the GPU device and compiling every
/// pipeline (on Metal hundreds of milliseconds when the system's shader cache is cold, as
/// after each app update), and discovering the fonts of `font` at `scale_factor`. Call it at
/// process launch, before the window exists, with the font and scale the first window will
/// most likely use; renderers created later find the work done, or wait for what is still in
/// progress instead of doing it again. The device then stays for the rest of the process.
///
/// Dropping the returned handle lets the work go on; [`WarmUp::wait`] waits for it.
pub fn warm_up(font: &FontConfig, scale_factor: f32) -> WarmUp {
    let font = font.clone();
    let gpu = spawn("pytty-warm-up-gpu", || {
        let started = Instant::now();
        match backend::wgpu::warm_up() {
            Ok(()) => log::debug!("GPU warm-up done in {:.1?}", started.elapsed()),
            Err(err) => log::warn!("GPU warm-up: {err}"),
        }
    });
    let fonts = spawn("pytty-warm-up-fonts", move || {
        let started = Instant::now();
        match SharedText::get(&font, scale_factor, true) {
            Ok(text) => {
                let mut state = text.lock();
                state.prerender_ascii();
                // Into the atlas texture on the window device, once the other thread has it.
                if let Some((device_id, max_texture_size, store)) =
                    backend::wgpu::window_atlas_store()
                {
                    state.attach_to(device_id, max_texture_size, || store);
                    state.flush();
                }
                log::debug!("font warm-up done in {:.1?}", started.elapsed());
            }
            Err(err) => log::warn!("font warm-up: {err}"),
        }
    });
    WarmUp {
        threads: [gpu, fonts],
    }
}

/// The cell metrics a renderer drawing `font` at `scale_factor` in a window has (device px),
/// for sizing a window before it has a renderer. Uses the fonts [`warm_up`] discovered
/// (waiting for it if it is still at it), which renderers created later share.
pub fn cell_metrics(font: &FontConfig, scale_factor: f32) -> Result<CellMetrics, RenderError> {
    Ok(SharedText::get(font, scale_factor, true)?.metrics)
}

/// The work [`warm_up`] started.
pub struct WarmUp {
    threads: [Option<std::thread::JoinHandle<()>>; 2],
}

impl WarmUp {
    /// Waits until the warm-up is done (benchmarks, tests).
    pub fn wait(self) {
        for thread in self.threads.into_iter().flatten() {
            let _ = thread.join();
        }
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .inspect_err(|err| log::warn!("cannot start {name}: {err}"))
        .ok()
}

/// What the last [`Renderer::render`] did, for tests and diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Rows shaped and built again.
    pub rows_built: u32,
    /// Rows drawn from what another row of the previous frame built (output or the view
    /// scrolled).
    pub rows_moved: u32,
    /// Glyphs rasterized into the glyph atlas (shared with the panes that use the same font).
    pub glyphs_rasterized: u32,
}

/// GPU memory a renderer uses (see [`Renderer::gpu_memory`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuMemory {
    /// The renderer's own: frames it renders into, row and overlay buffers, cell backgrounds,
    /// upload buffers.
    pub pane: u64,
    /// The glyph atlas textures (and their upload buffers) it shares with every renderer
    /// drawing the same font at the same scale.
    pub shared_atlas: u64,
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
    /// Fonts and glyph atlas, shared with the other renderers drawing the same font.
    text: Arc<SharedText>,
    scale_factor: f32,
    size: (u32, u32),
    padding: Padding,
    grid: Grid,
    under: Vec<Quad>,
    over: Vec<Quad>,
    images: [Vec<ImageDraw>; 3],
    badge: BadgeCache,
    stats: FrameStats,
}

impl Renderer {
    /// Creates a renderer drawing to `target`, which is `size_px` device pixels large.
    pub fn new(
        target: SurfaceTarget,
        size_px: (u32, u32),
        scale_factor: f32,
        font: FontConfig,
    ) -> Result<Self, RenderError> {
        let backend = |target: SurfaceTarget| -> Result<Box<dyn Backend>, RenderError> {
            Ok(Box::new(backend::wgpu::WgpuBackend::new(
                target,
                size_px.0.max(1),
                size_px.1.max(1),
            )?))
        };
        Self::with(target, size_px, scale_factor, font, backend)
    }

    /// A renderer drawing with `backend` (tests).
    #[cfg(test)]
    fn with_backend(
        target: SurfaceTarget,
        size_px: (u32, u32),
        scale_factor: f32,
        font: FontConfig,
        backend: Box<dyn Backend>,
    ) -> Result<Self, RenderError> {
        Self::with(target, size_px, scale_factor, font, |_| Ok(backend))
    }

    fn with(
        target: SurfaceTarget,
        size_px: (u32, u32),
        scale_factor: f32,
        font: FontConfig,
        backend: impl FnOnce(SurfaceTarget) -> Result<Box<dyn Backend>, RenderError>,
    ) -> Result<Self, RenderError> {
        let text = SharedText::get(&font, scale_factor, is_windowed(&target))?;
        let backend = backend(target.clone())?;
        Ok(Self {
            backend,
            target: Target(target),
            failed: false,
            text,
            scale_factor,
            size: (size_px.0.max(1), size_px.1.max(1)),
            padding: Padding::default(),
            grid: Grid::new(),
            under: Vec::new(),
            over: Vec::new(),
            images: Default::default(),
            badge: BadgeCache::default(),
            stats: FrameStats::default(),
        })
    }

    /// What the last frame did.
    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// The target changed size or moved to a display with another scale factor. A new scale
    /// changes the cell size: ask [`grid_size_for`](Self::grid_size_for) again.
    pub fn resize(
        &mut self,
        width: u32,
        height: u32,
        scale_factor: f32,
    ) -> Result<(), RenderError> {
        if scale_factor != self.scale_factor {
            self.scale_factor = scale_factor;
            self.reload_fonts(self.text.config.clone())?;
        }
        self.size = (width.max(1), height.max(1));
        self.backend.resize(self.size.0, self.size.1);
        Ok(())
    }

    pub fn set_font(&mut self, font: FontConfig) -> Result<(), RenderError> {
        self.reload_fonts(font)
    }

    fn reload_fonts(&mut self, font: FontConfig) -> Result<(), RenderError> {
        self.text = SharedText::get(&font, self.scale_factor, is_windowed(&self.target.0))?;
        self.grid.invalidate();
        Ok(())
    }

    pub fn set_padding(&mut self, padding: Padding) {
        self.padding = padding;
    }

    /// Cell size in device pixels.
    pub fn cell_size(&self) -> (u32, u32) {
        let m = &self.text.metrics;
        (m.cell_width, m.cell_height)
    }

    pub fn metrics(&self) -> &CellMetrics {
        &self.text.metrics
    }

    /// Columns and rows that fit a target of `width` x `height` device pixels.
    pub fn grid_size_for(&self, width: u32, height: u32) -> (u16, u16) {
        let [left, top, right, bottom] = self.padding_px();
        let (cw, ch) = self.cell_size();
        let cols = (width as i32 - left - right).max(0) as u32 / cw;
        let rows = (height as i32 - top - bottom).max(0) as u32 / ch;
        (
            cols.clamp(1, u16::MAX as u32) as u16,
            rows.clamp(1, u16::MAX as u32) as u16,
        )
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
        let backend =
            backend::wgpu::WgpuBackend::new(self.target.0.clone(), self.size.0, self.size.1)?;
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
            self.backend
                .upload_image(image, Some(image.id) == background_id);
        }
        let (cols, rows) = (frame.cols, frame.row_count());
        if self.grid.size() != (cols, rows) {
            self.grid.resize(cols, rows);
        }
        let metrics = self.text.metrics;
        let [left, top, ..] = self.padding_px();
        let surface = [-left, -top, self.size.0 as i32, self.size.1 as i32];
        self.under.clear();
        self.over.clear();
        {
            let text = self.text.clone();
            let mut state = text.lock();
            state.attach(self.backend.as_ref());
            let text::TextState {
                fonts,
                atlas,
                store,
            } = &mut *state;
            atlas.begin_frame();
            let rasterized = atlas.rasterized;
            // A full atlas evicts its least recently used glyphs and rebuilds every row; if
            // that is not enough it starts over, and as a last resort skips what does not fit.
            for attempt in 0..3 {
                let strict = attempt < 2;
                match self.grid.update(frame, fonts, atlas, strict) {
                    Ok(()) => break,
                    Err(atlas::AtlasFull) if attempt == 0 => atlas.evict(),
                    Err(atlas::AtlasFull) => atlas.clear(),
                }
                log::debug!("glyph atlas full, rebuilding rows");
            }
            // Timestamps, in their column right of the grid.
            self.grid
                .timestamp_quads(frame, self.scale_factor, fonts, atlas, &mut self.over);
            overlays::overlay_quads(frame, &metrics, surface, &mut self.under, &mut self.over);
            self.grid.preedit_quads(frame, fonts, atlas, &mut self.over);
            self.stats = FrameStats {
                rows_built: self.grid.built,
                rows_moved: self.grid.moved,
                glyphs_rasterized: (atlas.rasterized - rasterized) as u32,
            };
            // Before unlocking: other panes may draw with the new glyphs right after.
            let store = store.as_deref_mut().expect("attached above");
            atlas.flush(store);
            self.backend.use_atlas(store);
        }
        self.over.extend(overlays::flash_quad(frame, surface));
        overlays::image_draws(frame, &metrics, &mut self.images);
        let badge = self.badge.update(
            frame.badge.as_ref(),
            &self.text.config,
            &metrics,
            self.scale_factor,
            self.size,
            self.backend.as_mut(),
        );
        let background = frame
            .background_image
            .and_then(|image| Some((image, self.backend.image_size(image.image_id)?)))
            .map(|(image, size)| {
                (
                    image,
                    background_rect(image.fit, size, self.size, self.scale_factor),
                )
            });
        let bg = frame.background;
        let contrast = self.text.contrast;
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
            background_image: background.map_or([0.0; 4], |(image, (_, repeat))| {
                [
                    image.opacity.clamp(0.0, 1.0),
                    f32::from(u8::from(repeat)),
                    0.0,
                    0.0,
                ]
            }),
        };
        let rows = self.grid.upload(self.backend.as_mut());
        let list = DrawList {
            uniforms,
            rows,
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
    #[cfg(target_vendor = "apple")]
    pub fn trace_next_present(&mut self, f: impl FnOnce(f64) + Send + 'static) {
        self.backend.trace_next_present(Box::new(f));
    }

    /// GPU buffers and textures this renderer has created, counting the staging memory wgpu
    /// creates for one-off uploads (images). It stays constant while frames only change
    /// content: per-frame uploads go through persistent staging buffers. For tests and
    /// diagnostics.
    pub fn gpu_allocations(&self) -> u64 {
        let atlas = self
            .text
            .lock()
            .store
            .as_ref()
            .map_or(0, |store| store.allocations());
        self.backend.gpu_allocations() + atlas
    }

    /// Whether the last [`render`](Self::render) left its frame owed: the window shows, but
    /// nothing could be presented in time (macOS: Core Animation freed no drawable within a
    /// second). Render the frame again; until then the target shows an older frame, scaled
    /// to the target's size if that changed.
    pub fn starved(&self) -> bool {
        self.backend.starved()
    }

    /// Whether the last [`render`](Self::render) presented nothing because the window is
    /// occluded (macOS). Not owed: the frontend redraws the pane when the window shows.
    pub fn occluded(&self) -> bool {
        self.backend.occluded()
    }

    /// Lets go of the memory a pane keeps for bursts of output: for a pane that went idle or
    /// is hidden. That is the upload buffers and, for a dmabuf target, the free dmabufs but
    /// one spare (call `release_dmabuf` for what GTK released first). Frames after it
    /// allocate what they need again. Small frames (typing, cursor blinks, scrolling) also
    /// let go of upload buffers a burst grew, and dmabufs not rendered into for a while go by
    /// themselves.
    pub fn trim(&mut self) {
        self.backend.trim();
    }

    /// Lets go of the spare dmabuf that [`trim`](Self::trim) keeps, for a pane idle for long:
    /// only the buffers GTK holds and the current frame stay (call `release_dmabuf` for what
    /// GTK released first). The next frame creates a buffer again. Other targets have no
    /// spare.
    pub fn drop_spare(&mut self) {
        self.backend.drop_spare();
    }

    /// Lets go of every unheld dmabuf, including the current frame (call `release_dmabuf`
    /// for what GTK released first). The next frame creates a buffer again. Other targets
    /// have no dmabufs.
    pub fn drop_all(&mut self) {
        self.backend.drop_all();
    }

    /// GPU memory in use, bytes, for diagnostics.
    pub fn gpu_memory(&self) -> GpuMemory {
        let atlas = self
            .text
            .lock()
            .store
            .as_ref()
            .map_or(0, |store| store.bytes());
        GpuMemory {
            pane: self.backend.gpu_memory(),
            shared_atlas: atlas,
        }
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
    use pytty_frame::{Cell, CellWidth, Row, Style};

    use super::*;

    fn frame() -> Frame {
        let style = Style {
            fg: pytty_frame::Rgb::WHITE,
            ..Style::default()
        };
        let cells = "pytty"
            .chars()
            .map(|c| Cell {
                text: c.to_string().into(),
                width: CellWidth::Narrow,
                style,
            })
            .collect();
        Frame {
            cols: 5,
            rows: vec![Row {
                cells,
                dirty: true,
                wrapped: false,
            }],
            background_opacity: 1.0,
            full_redraw: true,
            ..Frame::default()
        }
    }

    #[test]
    fn reports_the_adapter_windows_use() {
        let _gpu = crate::backend::wgpu::test_lock();
        let info = adapter_info().expect("an adapter");
        assert!(!info.name.is_empty(), "{info:?}");
        assert!(info.to_string().starts_with(&info.name), "{info}");
        if cfg!(target_vendor = "apple") {
            assert_eq!(info.api, "Metal", "{info:?}");
        }
    }

    /// GPU errors fail the frame instead of panicking, and the renderer starts over by itself:
    /// after a validation error on the same device, after device loss on a new one. One test,
    /// as losing the device breaks it for everything else in the process.
    #[test]
    fn gpu_errors_fail_the_frame_and_the_renderer_starts_over() {
        let _gpu = crate::backend::wgpu::test_lock();
        let font = FontConfig {
            thicken: Some(false),
            ..FontConfig::default()
        };
        let mut renderer = Renderer::new(SurfaceTarget::Offscreen, (96, 40), 1.0, font).unwrap();
        let frame = frame();
        renderer.render(&frame).unwrap();
        let expected = renderer.read_pixels().unwrap();

        renderer.backend.break_next_frame();
        let error = renderer
            .render(&frame)
            .expect_err("an invalid copy fails validation");
        assert!(matches!(error, RenderError::Gpu(_)), "{error}");
        renderer.render(&frame).unwrap();
        assert!(
            renderer.read_pixels().unwrap() == expected,
            "the same frame after starting over"
        );

        renderer.backend.lose_device();
        assert!(renderer.backend.device_lost());
        renderer.render(&frame).unwrap();
        assert!(!renderer.backend.device_lost(), "a new device");
        assert!(
            renderer.read_pixels().unwrap() == expected,
            "the same frame on a new device"
        );
    }
}
