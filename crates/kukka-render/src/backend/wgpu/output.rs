//! Where frames are rendered to: a presentable surface, an offscreen texture, or (Linux)
//! exportable dmabufs.

use crate::{RenderError, SurfaceTarget};

/// Render target format: sRGB, so blending happens in linear space.
pub(super) const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

pub(super) enum Output {
    Surface(SurfaceOutput),
    Offscreen(wgpu::Texture),
    #[cfg(target_os = "linux")]
    Dmabuf(super::dmabuf::Exporter),
}

/// A view to draw one frame into, and the surface texture to present afterwards.
pub(super) struct FrameTarget {
    pub view: wgpu::TextureView,
    pub present: Option<wgpu::SurfaceTexture>,
}

/// Wraps the raw layer pointer so the backend stays `Send`; it is only used to set the
/// layer's colour space after configuring.
#[cfg(target_os = "macos")]
struct LayerPtr(std::ptr::NonNull<std::ffi::c_void>);

#[cfg(target_os = "macos")]
// SAFETY: CAMetalLayer properties may be set from any thread (wgpu does the same).
unsafe impl Send for LayerPtr {}

pub(super) struct SurfaceOutput {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    opaque_mode: wgpu::CompositeAlphaMode,
    translucent_mode: Option<wgpu::CompositeAlphaMode>,
    view_format: wgpu::TextureFormat,
    suboptimal: bool,
    #[cfg(target_os = "macos")]
    layer: LayerPtr,
}

/// Creates the platform surface for window targets.
#[cfg(any(target_os = "macos", windows))]
pub(super) fn create_surface(
    instance: &wgpu::Instance,
    target: &SurfaceTarget,
) -> Result<Option<wgpu::Surface<'static>>, RenderError> {
    let raw = match target {
        #[cfg(target_os = "macos")]
        SurfaceTarget::MetalLayer(layer) => wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer.0.as_ptr()),
        #[cfg(windows)]
        SurfaceTarget::Windows(crate::WindowsTarget(crate::WindowsHandle::CompositionVisual(visual))) => {
            wgpu::SurfaceTargetUnsafe::CompositionVisual(visual.as_ptr())
        }
        #[cfg(windows)]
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

/// Linux renders into dmabufs or offscreen textures, never into a window surface.
#[cfg(not(any(target_os = "macos", windows)))]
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
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        if let Some(surface) = surface {
            #[cfg(target_os = "macos")]
            let SurfaceTarget::MetalLayer(layer) = target else { unreachable!("surfaces come from window targets") };
            // wgpu attaches a DirectComposition swap chain to the visual only when it creates
            // one, and the frontend has to commit that. Switching alpha modes would recreate
            // it, so composition visuals stay premultiplied (they host Mica anyway).
            #[cfg(windows)]
            let fixed_alpha =
                matches!(target, SurfaceTarget::Windows(crate::WindowsTarget(crate::WindowsHandle::CompositionVisual(_))));
            #[cfg(not(windows))]
            let fixed_alpha = false;
            return Ok(Output::Surface(SurfaceOutput::new(
                surface,
                adapter,
                device,
                width,
                height,
                fixed_alpha,
                #[cfg(target_os = "macos")]
                LayerPtr(layer.0),
            )?));
        }
        match target {
            #[cfg(target_os = "linux")]
            SurfaceTarget::Dmabuf => Ok(Output::Dmabuf(super::dmabuf::Exporter::new(device, width, height)?)),
            _ => Ok(Output::Offscreen(offscreen_texture(device, width, height))),
        }
    }

    /// The format pipelines render to.
    pub fn view_format(&self) -> wgpu::TextureFormat {
        match self {
            Output::Surface(s) => s.view_format,
            Output::Offscreen(_) => OFFSCREEN_FORMAT,
            #[cfg(target_os = "linux")]
            Output::Dmabuf(_) => super::dmabuf::VIEW_FORMAT,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        match self {
            Output::Surface(s) => {
                s.config.width = width;
                s.config.height = height;
                s.configure(device);
            }
            Output::Offscreen(texture) => *texture = offscreen_texture(device, width, height),
            #[cfg(target_os = "linux")]
            Output::Dmabuf(exporter) => exporter.resize(width, height),
        }
    }

    /// Acquires the texture for the next frame; `None` skips the frame (window occluded or
    /// the compositor timed out).
    pub fn acquire(&mut self, device: &wgpu::Device, translucent: bool) -> Result<Option<FrameTarget>, RenderError> {
        match self {
            Output::Surface(s) => s.acquire(device, translucent),
            Output::Offscreen(texture) => Ok(Some(FrameTarget {
                view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
                present: None,
            })),
            #[cfg(target_os = "linux")]
            Output::Dmabuf(exporter) => exporter.acquire(device).map(Some),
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
    fn new(
        surface: wgpu::Surface<'static>,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        fixed_alpha: bool,
        #[cfg(target_os = "macos")] layer: LayerPtr,
    ) -> Result<Self, RenderError> {
        let caps = surface.get_capabilities(adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f.remove_srgb_suffix(), wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| RenderError::Surface("no supported surface format".into()))?;
        let view_format = format.add_srgb_suffix();
        // Mailbox shows the newest frame at the next vblank without tearing; we only render
        // on vsync when dirty, so it never burns frames. Metal only offers Fifo, which with a
        // frame latency of one is just as responsive.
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
        // We write premultiplied pixels. Metal only lists PostMultiplied, which just makes
        // the layer non-opaque; Core Animation composites it as premultiplied.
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
        let output = Self {
            surface,
            config,
            opaque_mode,
            translucent_mode,
            view_format,
            suboptimal: false,
            #[cfg(target_os = "macos")]
            layer,
        };
        output.configure(device);
        log::debug!("surface {format:?} {present_mode:?}, translucency via {translucent_mode:?}");
        Ok(output)
    }

    fn configure(&self, device: &wgpu::Device) {
        self.surface.configure(device, &self.config);
        #[cfg(target_os = "macos")]
        self.set_srgb_colorspace();
    }

    /// wgpu resets the layer's colour space to "unmanaged", which shows sRGB colours
    /// oversaturated on wide-gamut displays. Terminal colours are sRGB: say so.
    #[cfg(target_os = "macos")]
    fn set_srgb_colorspace(&self) {
        use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
        use objc2_quartz_core::CAMetalLayer;
        // SAFETY: `MetalLayer::new` guarantees a live CAMetalLayer.
        let layer = unsafe { &*(self.layer.0.as_ptr() as *const CAMetalLayer) };
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
        layer.setColorspace(srgb.as_deref());
    }

    fn acquire(&mut self, device: &wgpu::Device, translucent: bool) -> Result<Option<FrameTarget>, RenderError> {
        let alpha_mode = match self.translucent_mode {
            Some(mode) if translucent => mode,
            _ => self.opaque_mode,
        };
        if alpha_mode != self.config.alpha_mode || self.suboptimal {
            self.config.alpha_mode = alpha_mode;
            self.suboptimal = false;
            self.configure(device);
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
                    self.configure(device);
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
            return Ok(Some(FrameTarget { view, present: Some(texture) }));
        }
        Ok(None)
    }
}
