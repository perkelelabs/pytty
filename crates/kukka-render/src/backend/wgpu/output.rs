//! Where frames are rendered to: a `CAMetalLayer` (macOS), a wgpu window surface
//! (Windows), an offscreen texture, or (Linux) exportable dmabufs.

use super::gpu::Gpu;
use crate::{RenderError, SurfaceTarget};

/// Render target format: sRGB, so blending happens in linear space.
pub(super) const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

pub(super) enum Output {
    #[cfg(target_os = "macos")]
    Metal(super::metal::MetalOutput),
    Surface(SurfaceOutput),
    Offscreen(wgpu::Texture),
    #[cfg(target_os = "linux")]
    Dmabuf(super::dmabuf::Exporter),
}

/// A view to draw one frame into, and what to present afterwards.
pub(super) struct FrameTarget {
    pub view: wgpu::TextureView,
    pub present: Option<Present>,
}

pub(super) enum Present {
    Surface(wgpu::SurfaceTexture),
    #[cfg(target_os = "macos")]
    Drawable(super::metal::Drawable),
}

pub(super) struct SurfaceOutput {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    opaque_mode: wgpu::CompositeAlphaMode,
    translucent_mode: Option<wgpu::CompositeAlphaMode>,
    view_format: wgpu::TextureFormat,
    suboptimal: bool,
}

/// Creates the wgpu surface for window targets that use one (Windows).
#[cfg(windows)]
pub(super) fn create_surface(
    instance: &wgpu::Instance,
    target: &SurfaceTarget,
) -> Result<Option<wgpu::Surface<'static>>, RenderError> {
    let raw = match target {
        SurfaceTarget::Windows(crate::WindowsTarget(crate::WindowsHandle::CompositionVisual(visual))) => {
            wgpu::SurfaceTargetUnsafe::CompositionVisual(visual.as_ptr())
        }
        SurfaceTarget::Windows(crate::WindowsTarget(crate::WindowsHandle::Hwnd(hwnd))) => {
            let handle = wgpu::rwh::Win32WindowHandle::new(*hwnd);
            wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Windows(wgpu::rwh::WindowsDisplayHandle::new())),
                raw_window_handle: wgpu::rwh::RawWindowHandle::Win32(handle),
            }
        }
        _ => return Ok(None),
    };
    // SAFETY: the constructors of the window targets make the caller guarantee validity.
    let surface = unsafe { instance.create_surface_unsafe(raw) }.map_err(|e| RenderError::Surface(e.to_string()))?;
    Ok(Some(surface))
}

/// macOS presents to its `CAMetalLayer` directly and Linux into dmabufs: no wgpu surfaces.
#[cfg(not(windows))]
pub(super) fn create_surface(
    _instance: &wgpu::Instance,
    _target: &SurfaceTarget,
) -> Result<Option<wgpu::Surface<'static>>, RenderError> {
    Ok(None)
}

impl Output {
    pub fn new(
        target: &SurfaceTarget,
        surface: Option<wgpu::Surface<'static>>,
        gpu: &Gpu,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        if let Some(surface) = surface {
            // wgpu attaches a DirectComposition swap chain to the visual only when it creates
            // one, and the frontend has to commit that. Switching alpha modes would recreate
            // it, so composition visuals stay premultiplied (they host Mica anyway).
            #[cfg(windows)]
            let fixed_alpha =
                matches!(target, SurfaceTarget::Windows(crate::WindowsTarget(crate::WindowsHandle::CompositionVisual(_))));
            #[cfg(not(windows))]
            let fixed_alpha = false;
            return Ok(Output::Surface(SurfaceOutput::new(surface, gpu, width, height, fixed_alpha)?));
        }
        match target {
            // SAFETY: `MetalLayer::new` made the caller guarantee a live CAMetalLayer.
            #[cfg(target_os = "macos")]
            SurfaceTarget::MetalLayer(layer) => Ok(Output::Metal(unsafe { super::metal::MetalOutput::new(layer.0, gpu, width, height)? })),
            #[cfg(target_os = "linux")]
            SurfaceTarget::Dmabuf => Ok(Output::Dmabuf(super::dmabuf::Exporter::new(&gpu.device, width, height)?)),
            _ => Ok(Output::Offscreen(offscreen_texture(&gpu.device, width, height))),
        }
    }

    /// The format pipelines render to.
    pub fn view_format(&self) -> wgpu::TextureFormat {
        match self {
            #[cfg(target_os = "macos")]
            Output::Metal(_) => super::metal::VIEW_FORMAT,
            Output::Surface(s) => s.view_format,
            Output::Offscreen(_) => OFFSCREEN_FORMAT,
            #[cfg(target_os = "linux")]
            Output::Dmabuf(_) => super::dmabuf::VIEW_FORMAT,
        }
    }

    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        match self {
            #[cfg(target_os = "macos")]
            Output::Metal(metal) => metal.resize(width, height),
            Output::Surface(s) => {
                s.config.width = width;
                s.config.height = height;
                s.configure(gpu);
            }
            Output::Offscreen(texture) => *texture = offscreen_texture(&gpu.device, width, height),
            #[cfg(target_os = "linux")]
            Output::Dmabuf(exporter) => exporter.resize(width, height),
        }
    }

    /// Acquires the texture for the next frame, whose background (sRGB colour and opacity) is
    /// `background`; `None` skips the frame (window occluded, compositor timed out, or with
    /// `wait` false, no drawable free right now).
    pub fn acquire(
        &mut self,
        gpu: &Gpu,
        background: [f32; 4],
        #[cfg_attr(not(target_os = "macos"), allow(unused_variables, reason = "only drawables are waited for"))] wait: bool,
    ) -> Result<Option<FrameTarget>, RenderError> {
        match self {
            #[cfg(target_os = "macos")]
            Output::Metal(metal) => metal.acquire(gpu, background, wait),
            Output::Surface(s) => s.acquire(gpu, background[3] < 1.0),
            Output::Offscreen(texture) => Ok(Some(FrameTarget {
                view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
                present: None,
            })),
            #[cfg(target_os = "linux")]
            Output::Dmabuf(exporter) => exporter.acquire().map(Some),
        }
    }

    /// Presents a frame acquired here, after the commands drawing it were submitted.
    pub fn present(&self, queue: &wgpu::Queue, present: Present) {
        match (self, present) {
            #[cfg(target_os = "macos")]
            (Output::Metal(metal), Present::Drawable(drawable)) => metal.present(drawable),
            (_, Present::Surface(texture)) => queue.present(texture),
            #[cfg(target_os = "macos")]
            (_, Present::Drawable(_)) => unreachable!("drawables come from Metal outputs"),
        }
    }
}

fn offscreen_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("kukka offscreen"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OFFSCREEN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

impl SurfaceOutput {
    fn new(surface: wgpu::Surface<'static>, gpu: &Gpu, width: u32, height: u32, fixed_alpha: bool) -> Result<Self, RenderError> {
        let caps = surface.get_capabilities(&gpu.adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f.remove_srgb_suffix(), wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| RenderError::Surface("no supported surface format".into()))?;
        let view_format = format.add_srgb_suffix();
        // Mailbox shows the newest frame at the next vblank without tearing; we only render
        // on vsync when dirty, so it never burns frames.
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let has = |mode| caps.alpha_modes.contains(&mode);
        let opaque_mode = if has(wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes[0]
        };
        // We write premultiplied pixels.
        let translucent_mode = [wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::PostMultiplied]
            .into_iter()
            .find(|&m| has(m));
        let opaque_mode = match translucent_mode {
            Some(mode) if fixed_alpha => mode,
            _ => opaque_mode,
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            width,
            height,
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode: opaque_mode,
            view_formats: if view_format == format { vec![] } else { vec![view_format] },
        };
        let output = Self { surface, config, opaque_mode, translucent_mode, view_format, suboptimal: false };
        output.configure(gpu);
        log::debug!("surface {format:?} {present_mode:?}, translucency via {translucent_mode:?}");
        Ok(output)
    }

    fn configure(&self, gpu: &Gpu) {
        let _queue = gpu.lock_queue();
        self.surface.configure(&gpu.device, &self.config);
    }

    fn acquire(&mut self, gpu: &Gpu, translucent: bool) -> Result<Option<FrameTarget>, RenderError> {
        let alpha_mode = match self.translucent_mode {
            Some(mode) if translucent => mode,
            _ => self.opaque_mode,
        };
        if alpha_mode != self.config.alpha_mode || self.suboptimal {
            self.config.alpha_mode = alpha_mode;
            self.suboptimal = false;
            self.configure(gpu);
        }
        for _ in 0..2 {
            let texture = match self.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(texture) => texture,
                wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                    // Still presentable: use it and reconfigure before the next frame.
                    self.suboptimal = true;
                    texture
                }
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Ok(None),
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    self.configure(gpu);
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(RenderError::Surface("validation error acquiring a frame".into()));
                }
            };
            let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.view_format),
                ..Default::default()
            });
            return Ok(Some(FrameTarget { view, present: Some(Present::Surface(texture)) }));
        }
        Ok(None)
    }
}
