//! One wgpu device per process and backend set, shared by every renderer (pane): devices
//! are heavy, and creating one costs 15-20 ms.
//!
//! Renderers of different panes may run on different threads. wgpu's `Surface::configure`
//! waits for the whole device to go idle and fails if another thread submits meanwhile, so
//! configuring, submitting, presenting and waiting all happen under [`Gpu::lock_queue`].

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use rustc_hash::FxHashMap;

use super::mipmap::Mipmapper;
use crate::{RenderError, SurfaceTarget};

pub(super) struct Gpu {
    instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub max_texture_size: u32,
    queue_lock: Mutex<()>,
    /// Uploaded images by id, shared by the renderers on this device, so a background image
    /// every pane shows is uploaded once.
    images: Mutex<FxHashMap<u64, Weak<GpuImage>>>,
    mipmapper: OnceLock<Mipmapper>,
}

/// An uploaded image (alpha premultiplied in linear light).
pub(super) struct GpuImage {
    pub texture: wgpu::Texture,
    pub size: [u32; 2],
    /// Address of the pixels it was made from (`ImageData::rgba`): an image is shared only
    /// with the same id and the same pixel buffer, so an id sent again with other pixels
    /// (which the core never does) still shows those.
    pub source: usize,
}

static SHARED: Mutex<Vec<(wgpu::Backends, Weak<Gpu>)>> = Mutex::new(Vec::new());

impl Gpu {
    /// The shared device for `target`, plus its window surface if it has one. A device that
    /// cannot present to the surface is not reused.
    pub fn for_target(target: &SurfaceTarget) -> Result<(Arc<Gpu>, Option<wgpu::Surface<'static>>), RenderError> {
        let backends = backends_for(target);
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|(_, gpu)| gpu.strong_count() > 0);
        let existing = shared.iter().find(|(b, _)| *b == backends).and_then(|(_, gpu)| gpu.upgrade());
        if let Some(gpu) = existing {
            let surface = super::output::create_surface(&gpu.instance, target)?;
            if surface.as_ref().is_none_or(|s| gpu.adapter.is_surface_supported(s)) {
                return Ok((gpu, surface));
            }
        }
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = backends;
        let instance = wgpu::Instance::new(desc.with_env());
        let surface = super::output::create_surface(&instance, target)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: false,
            compatible_surface: surface.as_ref(),
            apply_limit_buckets: false,
        }))
        .map_err(|e| RenderError::Adapter(e.to_string()))?;
        let info = adapter.get_info();
        log::debug!("GPU adapter: {} ({:?})", info.name, info.backend);
        let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        // Dmabuf export uses VK_KHR_external_memory_fd directly; ask for it where available.
        let required_features = adapter.features() & wgpu::Features::VULKAN_EXTERNAL_MEMORY_FD;
        let max_texture_size = limits.max_texture_dimension_2d;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("kukka"),
            required_features,
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| RenderError::Device(e.to_string()))?;
        let gpu = Arc::new(Gpu {
            instance,
            adapter,
            device,
            queue,
            max_texture_size,
            queue_lock: Mutex::new(()),
            images: Mutex::default(),
            mipmapper: OnceLock::new(),
        });
        shared.push((backends, Arc::downgrade(&gpu)));
        Ok((gpu, surface))
    }
}

impl Gpu {
    /// Held while configuring a surface, submitting, presenting or waiting on the queue.
    pub fn lock_queue(&self) -> MutexGuard<'_, ()> {
        self.queue_lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The image a renderer uploaded as `id` from the pixels at `source`, if still in use.
    pub fn shared_image(&self, id: u64, source: usize) -> Option<Arc<GpuImage>> {
        let images = self.images.lock().unwrap_or_else(PoisonError::into_inner);
        images.get(&id).and_then(Weak::upgrade).filter(|image| image.source == source)
    }

    /// Mipmap generation for images in [`super::IMAGE_FORMAT`], set up on first use.
    pub fn mipmapper(&self) -> &Mipmapper {
        self.mipmapper.get_or_init(|| Mipmapper::new(&self.device, super::IMAGE_FORMAT))
    }

    /// Offers `image` to the other renderers.
    pub fn share_image(&self, id: u64, image: &Arc<GpuImage>) {
        let mut images = self.images.lock().unwrap_or_else(PoisonError::into_inner);
        images.retain(|_, image| image.strong_count() > 0);
        images.insert(id, Arc::downgrade(image));
    }
}

fn backends_for(target: &SurfaceTarget) -> wgpu::Backends {
    match target {
        #[cfg(target_os = "macos")]
        SurfaceTarget::MetalLayer(_) => wgpu::Backends::METAL,
        #[cfg(windows)]
        SurfaceTarget::Windows(_) => wgpu::Backends::DX12,
        #[cfg(target_os = "linux")]
        SurfaceTarget::Dmabuf => wgpu::Backends::VULKAN,
        SurfaceTarget::Offscreen => wgpu::Backends::PRIMARY | wgpu::Backends::GL,
    }
}
