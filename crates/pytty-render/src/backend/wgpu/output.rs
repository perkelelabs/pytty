//! Where frames are rendered to: a `CAMetalLayer` (macOS), a wgpu window surface
//! (Windows), an offscreen texture, or (Linux) exportable dmabufs.

use super::gpu::Gpu;
use crate::{RenderError, SurfaceTarget};

/// Render target format: sRGB, so blending happens in linear space.
pub(super) const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

pub(super) enum Output {
    #[cfg(target_vendor = "apple")]
    Metal(super::metal::MetalOutput),
    #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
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
    #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
    Surface(wgpu::SurfaceTexture),
    /// With what to tell once it reaches the display.
    #[cfg(target_vendor = "apple")]
    Drawable(super::metal::Drawable, Option<crate::backend::PresentTrace>),
}

#[cfg(any(windows, target_family = "wasm", target_os = "android"))]
pub(super) struct SurfaceOutput {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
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
        SurfaceTarget::Windows(crate::WindowsTarget(visual)) => {
            wgpu::SurfaceTargetUnsafe::CompositionVisual(visual.as_ptr())
        }
        _ => return Ok(None),
    };
    // SAFETY: `WindowsTarget::composition_visual` made the caller guarantee a live visual.
    let surface = unsafe { instance.create_surface_unsafe(raw) }
        .map_err(|e| RenderError::Surface(e.to_string()))?;
    Ok(Some(surface))
}

/// Creates the wgpu surface of a canvas.
#[cfg(target_family = "wasm")]
pub(super) fn create_surface(
    instance: &wgpu::Instance,
    target: &SurfaceTarget,
) -> Result<Option<wgpu::Surface<'static>>, RenderError> {
    match target {
        SurfaceTarget::Canvas(canvas) => instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map(Some)
            .map_err(|e| RenderError::Surface(e.to_string())),
        _ => Ok(None),
    }
}

/// Creates the wgpu surface of a window of Android.
#[cfg(target_os = "android")]
pub(super) fn create_surface(
    instance: &wgpu::Instance,
    target: &SurfaceTarget,
) -> Result<Option<wgpu::Surface<'static>>, RenderError> {
    let SurfaceTarget::Android(crate::AndroidWindow(window)) = target else {
        return Ok(None);
    };
    let window = wgpu::rwh::AndroidNdkWindowHandle::new(*window);
    let raw = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(wgpu::rwh::AndroidDisplayHandle::new().into()),
        raw_window_handle: window.into(),
    };
    // SAFETY: `AndroidWindow::new` made the caller guarantee a live window.
    let surface = unsafe { instance.create_surface_unsafe(raw) }
        .map_err(|e| RenderError::Surface(e.to_string()))?;
    Ok(Some(surface))
}

/// macOS presents to its `CAMetalLayer` directly and Linux into dmabufs: no wgpu surfaces.
#[cfg(not(any(windows, target_family = "wasm", target_os = "android")))]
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
        #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
        if let Some(surface) = surface {
            return Ok(Output::Surface(SurfaceOutput::new(
                surface, gpu, width, height,
            )?));
        }
        #[cfg(not(any(windows, target_family = "wasm", target_os = "android")))]
        debug_assert!(
            surface.is_none(),
            "only Windows, Android and the web have wgpu surfaces"
        );
        match target {
            // SAFETY: `MetalLayer::new` made the caller guarantee a live CAMetalLayer.
            #[cfg(target_vendor = "apple")]
            SurfaceTarget::MetalLayer(layer) => Ok(Output::Metal(unsafe {
                super::metal::MetalOutput::new(layer.0, gpu, width, height)?
            })),
            #[cfg(target_os = "linux")]
            SurfaceTarget::Dmabuf => Ok(Output::Dmabuf(super::dmabuf::Exporter::new(
                &gpu.device,
                width,
                height,
            )?)),
            _ => Ok(Output::Offscreen(offscreen_texture(
                &gpu.device,
                width,
                height,
            ))),
        }
    }

    /// Bytes of the frames rendered into at `width` x `height`: the layer's drawables, the
    /// swap chain's buffers or the offscreen texture. Dmabufs count the buffers that exist,
    /// which can differ in size for a moment after a resize.
    pub fn bytes(&self, width: u32, height: u32) -> u64 {
        let frame = u64::from(width) * u64::from(height) * 4;
        match self {
            #[cfg(target_vendor = "apple")]
            Output::Metal(_) => frame * super::metal::DRAWABLES as u64,
            #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
            Output::Surface(_) => frame * 2,
            Output::Offscreen(_) => frame,
            #[cfg(target_os = "linux")]
            Output::Dmabuf(exporter) => exporter.bytes(),
        }
    }

    /// The format pipelines render to.
    pub fn view_format(&self) -> wgpu::TextureFormat {
        match self {
            #[cfg(target_vendor = "apple")]
            Output::Metal(_) => super::metal::VIEW_FORMAT,
            #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
            Output::Surface(s) => s.view_format,
            Output::Offscreen(_) => OFFSCREEN_FORMAT,
            #[cfg(target_os = "linux")]
            Output::Dmabuf(_) => super::dmabuf::VIEW_FORMAT,
        }
    }

    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        match self {
            #[cfg(target_vendor = "apple")]
            Output::Metal(metal) => metal.resize(width, height),
            #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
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
    /// `background`; `None` skips the frame (window occluded, or no drawable freed up).
    pub fn acquire(
        &mut self,
        #[cfg_attr(
            target_os = "linux",
            allow(unused_variables, reason = "for window outputs")
        )]
        gpu: &Gpu,
        #[cfg_attr(
            not(target_vendor = "apple"),
            allow(unused_variables, reason = "the layer's backdrop")
        )]
        background: [f32; 4],
    ) -> Result<Option<FrameTarget>, RenderError> {
        match self {
            #[cfg(target_vendor = "apple")]
            Output::Metal(metal) => metal.acquire(gpu, background),
            #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
            Output::Surface(s) => s.acquire(gpu),
            Output::Offscreen(texture) => Ok(Some(FrameTarget {
                view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
                present: None,
            })),
            #[cfg(target_os = "linux")]
            Output::Dmabuf(exporter) => exporter.acquire().map(Some),
        }
    }

    /// Whether the last [`acquire`](Self::acquire) skipped a frame that is still owed: no
    /// drawable freed up in time. A frame skipped for an occluded window is not owed.
    pub fn starved(&self) -> bool {
        match self {
            #[cfg(target_vendor = "apple")]
            Output::Metal(metal) => metal.starved(),
            _ => false,
        }
    }

    /// Whether the last [`acquire`](Self::acquire) skipped its frame for an occluded window.
    pub fn occluded(&self) -> bool {
        match self {
            #[cfg(target_vendor = "apple")]
            Output::Metal(metal) => metal.occluded(),
            _ => false,
        }
    }

    /// Presents a frame acquired here, after the commands drawing it were submitted.
    pub fn present(
        &self,
        #[cfg_attr(
            not(any(windows, target_family = "wasm", target_os = "android")),
            allow(unused_variables, reason = "only surfaces present through wgpu")
        )]
        queue: &wgpu::Queue,
        present: Present,
    ) {
        match present {
            #[cfg(target_vendor = "apple")]
            Present::Drawable(drawable, trace) => match self {
                Output::Metal(metal) => metal.present(drawable, trace),
                _ => unreachable!("drawables come from Metal outputs"),
            },
            #[cfg(any(windows, target_family = "wasm", target_os = "android"))]
            Present::Surface(texture) => queue.present(texture),
        }
    }
}

fn offscreen_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pytty offscreen"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OFFSCREEN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

#[cfg(any(windows, target_family = "wasm", target_os = "android"))]
impl SurfaceOutput {
    fn new(
        surface: wgpu::Surface<'static>,
        gpu: &Gpu,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let caps = surface.get_capabilities(&gpu.adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f.remove_srgb_suffix(),
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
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
        // Frames are premultiplied. wgpu attaches a DirectComposition swap chain to the visual
        // only when it creates one, and the frontend has to commit that; switching alpha modes
        // would recreate it, so it stays premultiplied for opaque frames too (they host Mica
        // anyway).
        let alpha_mode = [
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::PostMultiplied,
        ]
        .into_iter()
        .find(|mode| caps.alpha_modes.contains(mode))
        .unwrap_or(caps.alpha_modes[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            width,
            height,
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            view_formats: if view_format == format {
                vec![]
            } else {
                vec![view_format]
            },
        };
        let output = Self {
            surface,
            config,
            view_format,
            suboptimal: false,
        };
        output.configure(gpu);
        log::debug!("surface {format:?} {present_mode:?} {alpha_mode:?}");
        Ok(output)
    }

    fn configure(&self, gpu: &Gpu) {
        let _queue = gpu.lock_queue();
        self.surface.configure(&gpu.device, &self.config);
    }

    fn acquire(&mut self, gpu: &Gpu) -> Result<Option<FrameTarget>, RenderError> {
        if std::mem::take(&mut self.suboptimal) {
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
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    return Ok(None);
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    self.configure(gpu);
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(RenderError::Surface(
                        "validation error acquiring a frame".into(),
                    ));
                }
            };
            let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.view_format),
                ..Default::default()
            });
            return Ok(Some(FrameTarget {
                view,
                present: Some(Present::Surface(texture)),
            }));
        }
        Ok(None)
    }
}
