//! One wgpu device per process and backend set, shared by every renderer (pane): devices
//! are heavy, and creating one costs 15-20 ms.
//!
//! Renderers of different panes may run on different threads. wgpu's `Surface::configure`
//! waits for the whole device to go idle and fails if another thread submits meanwhile, so
//! configuring, submitting, presenting and waiting all happen under [`Gpu::lock_queue`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use rustc_hash::FxHashMap;

use super::mipmap::Mipmapper;
use super::pipelines::{DeviceResources, Pipelines};
use crate::{RenderError, SurfaceTarget};

pub(super) struct Gpu {
    /// Unique in the process (devices are created again after a loss).
    pub id: u64,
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
    /// Layouts, samplers and pipelines, set up by the first renderer (or the warm-up).
    resources: OnceLock<DeviceResources>,
    /// The device was lost: its renderers start over on a new one.
    lost: Arc<AtomicBool>,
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

/// The device for windows, kept for the rest of the process once created: closing the last
/// window and opening another must not pay for a device and shader compilation again.
static WINDOW_GPU: Mutex<Option<Arc<Gpu>>> = Mutex::new(None);

impl Gpu {
    /// The shared device for `target`, plus its window surface if it has one. A device that
    /// cannot present to the surface is not reused. Creating one holds the registry, so
    /// renderers asking meanwhile (or while [`Gpu::warm_up`] creates it) wait for it.
    pub fn for_target(
        target: &SurfaceTarget,
    ) -> Result<(Arc<Gpu>, Option<wgpu::Surface<'static>>), RenderError> {
        let backends = backends_for(target);
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|(_, gpu)| gpu.upgrade().is_some_and(|gpu| !gpu.is_lost()));
        // Each canvas has a WebGL context of its own, and a device cannot draw in another one.
        let shareable = !cfg!(target_family = "wasm");
        let existing = shared
            .iter()
            .filter(|_| shareable)
            .find(|(b, _)| *b == backends)
            .and_then(|(_, gpu)| gpu.upgrade());
        if let Some(gpu) = existing {
            let surface = super::output::create_surface(&gpu.instance, target)?;
            if surface
                .as_ref()
                .is_none_or(|s| gpu.adapter.is_surface_supported(s))
            {
                return Ok((gpu, surface));
            }
        }
        let instance = instance(backends);
        let surface = super::output::create_surface(&instance, target)?;
        let gpu = Gpu::create(instance, surface.as_ref())?;
        shared.push((backends, Arc::downgrade(&gpu)));
        if backends == WINDOW_BACKENDS {
            *WINDOW_GPU.lock().unwrap_or_else(PoisonError::into_inner) = Some(gpu.clone());
        }
        Ok((gpu, surface))
    }

    /// The device windows use, created now if there is none (warm-up). Callers while another
    /// thread creates it wait for that one.
    pub fn window() -> Result<Arc<Gpu>, RenderError> {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|(_, gpu)| gpu.upgrade().is_some_and(|gpu| !gpu.is_lost()));
        if let Some(gpu) = shared
            .iter()
            .find(|(b, _)| *b == WINDOW_BACKENDS)
            .and_then(|(_, gpu)| gpu.upgrade())
        {
            return Ok(gpu);
        }
        let gpu = Gpu::create(instance(WINDOW_BACKENDS), None)?;
        shared.push((WINDOW_BACKENDS, Arc::downgrade(&gpu)));
        *WINDOW_GPU.lock().unwrap_or_else(PoisonError::into_inner) = Some(gpu.clone());
        Ok(gpu)
    }

    /// An offscreen device of its own, for a test that must not share one: another test
    /// may lose the shared device.
    #[cfg(test)]
    pub fn unshared() -> Arc<Gpu> {
        Gpu::create(instance(OFFSCREEN_BACKENDS), None).expect("an offscreen device")
    }

    /// [`Gpu::window`] with the resources and the pipelines for `format` set up.
    pub fn warm_up(format: wgpu::TextureFormat) -> Result<Arc<Gpu>, RenderError> {
        let gpu = Self::window()?;
        gpu.pipelines(format);
        Ok(gpu)
    }

    /// A new device on the adapter `instance` picks for `surface`.
    fn create(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Arc<Gpu>, RenderError> {
        let started = crate::Instant::now();
        let adapter = request_adapter(&instance, surface)?;
        let info = adapter.get_info();
        log::debug!("GPU adapter: {} ({:?})", info.name, info.backend);
        let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        // Dmabuf export uses VK_KHR_external_memory_fd directly; ask for it where available.
        let required_features = adapter.features() & wgpu::Features::VULKAN_EXTERNAL_MEMORY_FD;
        let max_texture_size = limits.max_texture_dimension_2d;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("pytty"),
            required_features,
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| RenderError::Device(e.to_string()))?;
        // wgpu panics on errors nobody captures; frames capture theirs (`error_scope`).
        device.on_uncaptured_error(Arc::new(|error| {
            log::error!("GPU error outside a frame: {error}")
        }));
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            log::error!("GPU device lost ({reason:?}): {message}");
            flag.store(true, Ordering::Release);
        });
        log::debug!("GPU device created in {:.1?}", started.elapsed());
        static IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Ok(Arc::new(Gpu {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            instance,
            adapter,
            device,
            queue,
            max_texture_size,
            queue_lock: Mutex::new(()),
            images: Mutex::default(),
            mipmapper: OnceLock::new(),
            resources: OnceLock::new(),
            lost,
        }))
    }

    /// Layouts, samplers and the transparent texel, shared by the renderers on this device.
    pub fn resources(&self) -> &DeviceResources {
        self.resources
            .get_or_init(|| DeviceResources::new(&self.device, &self.queue))
    }

    /// The pipelines rendering to `format` (see [`DeviceResources::pipelines`]).
    pub fn pipelines(&self, format: wgpu::TextureFormat) -> Arc<Pipelines> {
        self.resources().pipelines(&self.device, format)
    }
}

impl Gpu {
    /// Held while configuring a surface, submitting, presenting or waiting on the queue.
    pub fn lock_queue(&self) -> MutexGuard<'_, ()> {
        self.queue_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// The image a renderer uploaded as `id` from the pixels at `source`, if still in use.
    pub fn shared_image(&self, id: u64, source: usize) -> Option<Arc<GpuImage>> {
        let images = self.images.lock().unwrap_or_else(PoisonError::into_inner);
        images
            .get(&id)
            .and_then(Weak::upgrade)
            .filter(|image| image.source == source)
    }

    /// Mipmap generation for images in [`super::IMAGE_FORMAT`], set up on first use.
    pub fn mipmapper(&self) -> &Mipmapper {
        self.mipmapper
            .get_or_init(|| Mipmapper::new(&self.device, super::IMAGE_FORMAT))
    }

    /// Offers `image` to the other renderers.
    pub fn share_image(&self, id: u64, image: &Arc<GpuImage>) {
        let mut images = self.images.lock().unwrap_or_else(PoisonError::into_inner);
        images.retain(|_, image| image.strong_count() > 0);
        images.insert(id, Arc::downgrade(image));
    }
}

/// Renderers in windows: Metal, Direct3D 12, Vulkan (dmabufs).
const WINDOW_BACKENDS: wgpu::Backends = if cfg!(target_vendor = "apple") {
    wgpu::Backends::METAL
} else if cfg!(windows) {
    wgpu::Backends::DX12
} else if cfg!(target_family = "wasm") {
    wgpu::Backends::GL
} else {
    wgpu::Backends::VULKAN
};

/// Offscreen renderers take whatever works, software rasterizers included.
const OFFSCREEN_BACKENDS: wgpu::Backends = wgpu::Backends::PRIMARY.union(wgpu::Backends::GL);

fn backends_for(target: &SurfaceTarget) -> wgpu::Backends {
    match target {
        SurfaceTarget::Offscreen => OFFSCREEN_BACKENDS,
        _ => WINDOW_BACKENDS,
    }
}

fn instance(backends: wgpu::Backends) -> wgpu::Instance {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    wgpu::Instance::new(desc.with_env())
}

/// The adapter renderers use: low power, able to present to `surface` if there is one.
fn request_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, RenderError> {
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        force_fallback_adapter: false,
        compatible_surface: surface,
        apply_limit_buckets: false,
    }))
    .map_err(|e| RenderError::Adapter(e.to_string()))
}

/// The adapter a renderer in a window would get, without a device or a surface; failing
/// that, the offscreen one (the Linux frontend falls back to offscreen rendering).
pub(crate) fn window_adapter() -> Result<wgpu::AdapterInfo, RenderError> {
    request_adapter(&instance(WINDOW_BACKENDS), None)
        .or_else(|_| request_adapter(&instance(OFFSCREEN_BACKENDS), None))
        .map(|adapter| adapter.get_info())
}

/// Serialises unit tests that create or destroy wgpu devices in the same process: software
/// Vulkan (Mesa lavapipe) can SIGSEGV when two threads create and destroy instances or
/// devices concurrently, and `device.destroy()` invalidates the shared device for other
/// tests.
#[cfg(test)]
pub(crate) fn test_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}
