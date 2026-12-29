//! One `pytty-render` renderer per pane, turning frames into `GdkTexture`s.
//!
//! Preferred: the dmabuf target, wrapped zero-copy in `GdkDmabufTexture` (which
//! `GtkGraphicsOffload` can put on a compositor subsurface). Fallback when the driver cannot
//! export dmabufs (or `PYTTY_RENDER=offscreen`): the offscreen target read back into a
//! `GdkMemoryTexture`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gtk::{gdk, glib};
use pytty_core::{Frame, PaneId};
use pytty_render::{FontConfig, Padding, RenderError, Renderer, SurfaceTarget};

/// DRM_FORMAT_XBGR8888: same 32-bit R8G8B8X8 layout as AB24 but opaque, allowing GTK's
/// `GtkGraphicsOffload` and the compositor to skip alpha blending on opaque terminals.
const FOURCC_XBGR8888: u32 = u32::from_le_bytes(*b"XB24");

enum Output {
    /// Ids of dmabufs GTK released, returned to the renderer before the next frame.
    Dmabuf {
        released: Arc<Mutex<Vec<u64>>>,
        /// Coalesces async release wakeups while the owning widget is unmapped.
        release_pending: Arc<AtomicBool>,
        /// True while the owning widget is unmapped, enabling immediate idle dmabuf reclamation.
        unmapped: Arc<AtomicBool>,
        /// Owning pane id used to look up the widget on the main thread when a dmabuf is released.
        pane: Option<PaneId>,
        /// Number of dmabufs handed to GTK whose release callbacks have not yet been drained.
        held_count: usize,
        /// False once the driver/GDK rejects `FOURCC_XBGR8888`, falling back to `AB24`.
        opaque_supported: bool,
    },
    Offscreen,
}

pub struct PaneRenderer {
    renderer: Renderer,
    output: Output,
}

impl PaneRenderer {
    pub fn new(
        size_px: (u32, u32),
        scale: f32,
        font: FontConfig,
        pane: Option<PaneId>,
        unmapped: bool,
    ) -> Result<Self, RenderError> {
        let offscreen = std::env::var("PYTTY_RENDER").is_ok_and(|v| v == "offscreen");
        if !offscreen {
            match Renderer::new(SurfaceTarget::Dmabuf, size_px, scale, font.clone()) {
                Ok(renderer) => {
                    return Ok(Self {
                        renderer,
                        output: Output::Dmabuf {
                            released: Arc::default(),
                            release_pending: Arc::new(AtomicBool::new(false)),
                            unmapped: Arc::new(AtomicBool::new(unmapped)),
                            pane,
                            held_count: 0,
                            opaque_supported: true,
                        },
                    });
                }
                Err(err) => {
                    log::warn!("dmabuf rendering unavailable ({err}); using offscreen");
                    glib::g_info!(
                        "pytty",
                        "dmabuf rendering unavailable ({err}); using offscreen"
                    );
                }
            }
        }
        let renderer = Renderer::new(SurfaceTarget::Offscreen, size_px, scale, font)?;
        Ok(Self {
            renderer,
            output: Output::Offscreen,
        })
    }

    pub fn set_unmapped(&self, is_unmapped: bool) {
        if let Output::Dmabuf { unmapped, .. } = &self.output {
            unmapped.store(is_unmapped, Ordering::Release);
        }
    }

    /// Returns whether GTK still holds any dmabuf exported by this renderer (after draining
    /// any callbacks that have already arrived).
    pub fn has_held_dmabufs(&mut self) -> bool {
        self.apply_releases();
        matches!(self.output, Output::Dmabuf { held_count, .. } if held_count > 0)
    }

    pub fn is_dmabuf(&self) -> bool {
        matches!(self.output, Output::Dmabuf { .. })
    }

    /// Pane GPU memory in bytes (exported frames, upload and row buffers).
    pub fn gpu_memory_bytes(&self) -> u64 {
        self.renderer.gpu_memory().pane
    }

    pub fn resize(
        &mut self,
        size_px: (u32, u32),
        scale: f32,
        padding: f32,
    ) -> Result<(), RenderError> {
        self.renderer.set_padding(Padding::uniform(padding));
        self.renderer.resize(size_px.0, size_px.1, scale)
    }

    pub fn set_font(&mut self, font: FontConfig) -> Result<(), RenderError> {
        self.renderer.set_font(font)
    }

    /// Columns and rows that fit `size_px` with the current font and padding.
    pub fn grid_size_for(&self, size_px: (u32, u32)) -> (u16, u16) {
        self.renderer.grid_size_for(size_px.0, size_px.1)
    }

    /// Cell size in device pixels.
    pub fn cell_size(&self) -> (u32, u32) {
        self.renderer.cell_size()
    }

    /// Returns the dmabufs GTK released to the renderer.
    pub fn apply_releases(&mut self) {
        if let Output::Dmabuf {
            released,
            held_count,
            ..
        } = &mut self.output
        {
            let mut count = 0usize;
            for id in released.lock().expect("not poisoned").drain(..) {
                self.renderer.release_dmabuf(id);
                count += 1;
            }
            *held_count = held_count.saturating_sub(count);
        }
    }

    /// Lets go of the memory kept for bursts of output, for a pane that stopped rendering:
    /// upload buffers and the dmabufs but the one GTK shows and a spare.
    pub fn trim(&mut self) {
        self.apply_releases();
        self.renderer.trim();
    }

    /// Lets go of the spare dmabuf too, for a pane idle for long: only the frame GTK shows
    /// stays.
    pub fn drop_spare(&mut self) {
        self.apply_releases();
        self.renderer.drop_spare();
    }

    /// Clears the current frame and drops all unheld dmabuf slots, for an unmapped pane.
    pub fn drop_all(&mut self) {
        self.apply_releases();
        self.renderer.drop_all();
    }

    /// Renders `frame` and returns it as a texture.
    pub fn render(&mut self, frame: &Frame) -> Result<gdk::Texture, String> {
        self.apply_releases();
        self.renderer.render(frame).map_err(|e| e.to_string())?;
        match &mut self.output {
            Output::Dmabuf {
                released,
                release_pending,
                unmapped,
                pane,
                held_count,
                opaque_supported,
            } => {
                let dmabuf = self
                    .renderer
                    .dmabuf()
                    .ok_or("renderer produced no dmabuf")?;
                let display = gdk::Display::default().ok_or("no display")?;
                let pane = *pane;
                let build = |fourcc: u32, premultiplied: bool| {
                    let released = released.clone();
                    let release_pending = release_pending.clone();
                    let unmapped = unmapped.clone();
                    // SAFETY: the renderer keeps the fd open and the buffer untouched until
                    // `release_dmabuf(id)`, which only happens after GTK's release callback.
                    unsafe {
                        gdk::DmabufTextureBuilder::new()
                            .set_display(&display)
                            .set_width(dmabuf.width)
                            .set_height(dmabuf.height)
                            .set_fourcc(fourcc)
                            .set_modifier(dmabuf.modifier)
                            .set_premultiplied(premultiplied)
                            .set_n_planes(1)
                            .set_fd(0, dmabuf.fd)
                            .set_stride(0, dmabuf.stride)
                            .set_offset(0, dmabuf.offset)
                            .build_with_release_func(move || {
                                log::trace!(
                                    "GTK releases dmabuf {} ({}x{})",
                                    dmabuf.id,
                                    dmabuf.width,
                                    dmabuf.height
                                );
                                released.lock().expect("not poisoned").push(dmabuf.id);
                                if unmapped.load(Ordering::Acquire)
                                    && let Some(pane) = pane
                                    && !release_pending.swap(true, Ordering::AcqRel)
                                {
                                    let pending = release_pending.clone();
                                    let unmapped = unmapped.clone();
                                    glib::MainContext::default().invoke(move || {
                                        pending.store(false, Ordering::Release);
                                        if unmapped.load(Ordering::Acquire)
                                            && let Some(app) =
                                                crate::ui::app::PyTTYApplication::get()
                                            && let Some(term) = app.terminal(pane)
                                        {
                                            term.dmabuf_released();
                                        }
                                    });
                                }
                            })
                    }
                };
                if *opaque_supported && frame.background_opacity >= 1.0 {
                    match build(FOURCC_XBGR8888, false) {
                        Ok(texture) => {
                            *held_count += 1;
                            return Ok(texture);
                        }
                        Err(err) => {
                            log::debug!("opaque XB24 dmabuf rejected ({err}); using AB24");
                            *opaque_supported = false;
                        }
                    }
                }
                match build(dmabuf.fourcc, true) {
                    Ok(texture) => {
                        *held_count += 1;
                        Ok(texture)
                    }
                    Err(e) => {
                        self.renderer.release_dmabuf(dmabuf.id);
                        Err(e.to_string())
                    }
                }
            }
            Output::Offscreen => {
                let image = self.renderer.read_pixels().map_err(|e| e.to_string())?;
                let stride = image.width as usize * 4;
                Ok(gdk::MemoryTexture::new(
                    image.width as i32,
                    image.height as i32,
                    gdk::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(image.rgba),
                    stride,
                )
                .into())
            }
        }
    }
}
