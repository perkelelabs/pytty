//! One `pytty-render` renderer per pane, turning frames into `GdkTexture`s.
//!
//! Preferred: the dmabuf target, wrapped zero-copy in `GdkDmabufTexture` (which
//! `GtkGraphicsOffload` can put on a compositor subsurface). Fallback when the driver cannot
//! export dmabufs (or `PYTTY_RENDER=offscreen`): the offscreen target read back into a
//! `GdkMemoryTexture`.

use std::sync::{Arc, Mutex};

use gtk::{gdk, glib};
use pytty_core::Frame;
use pytty_render::{FontConfig, Padding, RenderError, Renderer, SurfaceTarget};

/// DRM_FORMAT_XBGR8888: same 32-bit R8G8B8X8 layout as AB24 but opaque, allowing GTK's
/// `GtkGraphicsOffload` and the compositor to skip alpha blending on opaque terminals.
const FOURCC_XBGR8888: u32 = u32::from_le_bytes(*b"XB24");

enum Output {
    /// Ids of dmabufs GTK released, returned to the renderer before the next frame.
    Dmabuf {
        released: Arc<Mutex<Vec<u64>>>,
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
    pub fn new(size_px: (u32, u32), scale: f32, font: FontConfig) -> Result<Self, RenderError> {
        let offscreen = std::env::var("PYTTY_RENDER").is_ok_and(|v| v == "offscreen");
        if !offscreen {
            match Renderer::new(SurfaceTarget::Dmabuf, size_px, scale, font.clone()) {
                Ok(renderer) => {
                    return Ok(Self {
                        renderer,
                        output: Output::Dmabuf {
                            released: Arc::default(),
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
    fn apply_releases(&mut self) {
        if let Output::Dmabuf { released, .. } = &self.output {
            for id in released.lock().expect("not poisoned").drain(..) {
                self.renderer.release_dmabuf(id);
            }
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

    /// Renders `frame` and returns it as a texture.
    pub fn render(&mut self, frame: &Frame) -> Result<gdk::Texture, String> {
        self.apply_releases();
        self.renderer.render(frame).map_err(|e| e.to_string())?;
        match &mut self.output {
            Output::Dmabuf {
                released,
                opaque_supported,
            } => {
                let dmabuf = self
                    .renderer
                    .dmabuf()
                    .ok_or("renderer produced no dmabuf")?;
                let display = gdk::Display::default().ok_or("no display")?;
                let build = |fourcc: u32, premultiplied: bool| {
                    let released = released.clone();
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
                                released.lock().expect("not poisoned").push(dmabuf.id)
                            })
                    }
                };
                if *opaque_supported && frame.background_opacity >= 1.0 {
                    match build(FOURCC_XBGR8888, false) {
                        Ok(texture) => return Ok(texture),
                        Err(err) => {
                            log::debug!("opaque XB24 dmabuf rejected ({err}); using AB24");
                            *opaque_supported = false;
                        }
                    }
                }
                build(dmabuf.fourcc, true).map_err(|e| {
                    self.renderer.release_dmabuf(dmabuf.id);
                    e.to_string()
                })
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
