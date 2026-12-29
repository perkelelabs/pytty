//! macOS and iOS: frames go straight to the `CAMetalLayer`. wgpu renders into the layer's drawables
//! (wrapped with `create_texture_from_hal`) and the renderer presents them on wgpu's Metal
//! queue, as wgpu's own surface does. What differs is acquisition: `nextDrawable` blocks
//! until Core Animation frees a drawable, which with heavy output kept render threads
//! waiting most of the time. A helper thread fetches each next drawable ahead, so the render
//! thread usually finds one ready.
//!
//! Drawables are not counted from Metal's presented handlers: Core Animation frees a drawable
//! 6 to 16 ms before the handler of the frame replacing it runs (measured with
//! `window_bench`), so only `nextDrawable` itself knows.

use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::Message;
use objc2::rc::{Retained, autoreleasepool};
#[cfg(target_os = "macos")]
use objc2::runtime::NSObject;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGColor, CGColorSpace, kCGColorSpaceSRGB};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandQueue, MTLDrawable, MTLPixelFormat, MTLTexture, MTLTextureType,
};
#[cfg(target_os = "macos")]
use objc2_quartz_core::CALayer;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, CATransaction};
use wgpu::hal::api::Metal;

use super::gpu::Gpu;
use super::output::FrameTarget;
use crate::RenderError;
use crate::backend::PresentTrace;

/// The drawables' format; frames render through an sRGB view of it, and the layer is told
/// its colours are sRGB.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
pub(super) const VIEW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;
/// One drawable on screen and one being drawn: a frame latency of one. An iPhone needs a third,
/// as the fetcher always holds one: with two, a frame about 20 ms after another one did not show
/// until the next (a PowerShell prompt hides the cursor and then writes the text).
pub(super) const DRAWABLES: usize = if cfg!(target_os = "ios") { 3 } else { 2 };
/// How long `render` waits for a drawable before skipping the frame (Core Animation's own
/// `nextDrawable` timeout).
const WAIT: Duration = Duration::from_secs(1);
/// A wait for a drawable worth a log entry: several refreshes of any display.
const SLOW_WAIT: Duration = Duration::from_millis(100);

/// Objective-C objects the renderer and its fetcher thread share. `CAMetalLayer` and its
/// drawables may be used from any thread, as may Metal queues.
struct Shared<T: ?Sized>(Retained<T>);

// SAFETY: see above; the layer's `nextDrawable` is documented as callable from any thread.
unsafe impl<T: ?Sized> Send for Shared<T> {}
// SAFETY: as above.
unsafe impl<T: ?Sized> Sync for Shared<T> {}

/// A drawable fetched ahead of the frame that draws into it.
pub(super) struct Drawable(Shared<ProtocolObject<dyn CAMetalDrawable>>);

pub(super) struct MetalOutput {
    layer: Arc<Shared<CAMetalLayer>>,
    queue: Shared<ProtocolObject<dyn MTLCommandQueue>>,
    size: (u32, u32),
    opaque: bool,
    /// Frame background last given to the layer.
    backdrop: Option<[f32; 4]>,
    fetcher: Arc<Fetcher>,
    /// The last frame was skipped for want of a drawable (not for an occluded window).
    starved: bool,
    /// The last frame was skipped because the window is occluded.
    occluded: bool,
}

/// Debug builds: with `PYTTY_DEBUG_DRAWABLE_DELAY_MS=<ms>` the first drawable of each new
/// size comes that much later, as from a window server slow to free drawables (a loaded
/// Mac), so the checks can make a draw wait past [`WAIT`] and skip its frame on purpose.
#[cfg(debug_assertions)]
fn debug_drawable_delay() -> Option<Duration> {
    static DELAY: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *DELAY.get_or_init(|| {
        std::env::var("PYTTY_DEBUG_DRAWABLE_DELAY_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map(Duration::from_millis)
    })
}

/// The fetcher thread keeps one drawable ready.
struct Fetcher {
    slot: Mutex<Slot>,
    changed: Condvar,
}

#[derive(Default)]
struct Slot {
    ready: Option<Drawable>,
    closed: bool,
}

impl Fetcher {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fetches whenever no drawable is ready, until closed.
    fn run(&self, layer: &CAMetalLayer) {
        #[cfg(debug_assertions)]
        let mut fetched_size = None;
        loop {
            let mut slot = self.lock();
            while slot.ready.is_some() && !slot.closed {
                slot = self
                    .changed
                    .wait(slot)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if slot.closed {
                return;
            }
            drop(slot);
            #[cfg(debug_assertions)]
            if let Some(delay) = debug_drawable_delay() {
                let size = layer.drawableSize();
                let size = (size.width as u32, size.height as u32);
                if fetched_size.replace(size).is_some_and(|old| old != size) {
                    std::thread::sleep(delay);
                }
            }
            // Blocks until Core Animation frees a drawable; `None` after a second without one.
            let drawable = autoreleasepool(|_| layer.nextDrawable());
            let mut slot = self.lock();
            if let Some(drawable) = drawable {
                slot.ready = Some(Drawable(Shared(drawable)));
                self.changed.notify_all();
            }
        }
    }
}

impl MetalOutput {
    /// # Safety
    /// `layer` must point to a live `CAMetalLayer`.
    pub unsafe fn new(
        layer: NonNull<std::ffi::c_void>,
        gpu: &Gpu,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        // SAFETY: the caller guarantees a live CAMetalLayer.
        let layer = unsafe { Retained::retain(layer.as_ptr().cast::<CAMetalLayer>()) }
            .ok_or_else(|| RenderError::Surface("null CAMetalLayer".into()))?;
        // SAFETY: only reads the raw Metal objects of the device and queue wgpu created.
        let (device, queue) = unsafe {
            let device = gpu
                .device
                .as_hal::<Metal>()
                .ok_or_else(|| RenderError::Surface("not a Metal device".into()))?;
            let queue = gpu
                .queue
                .as_hal::<Metal>()
                .ok_or_else(|| RenderError::Surface("not a Metal queue".into()))?;
            (device.raw_device().clone(), queue.as_raw().retain())
        };
        layer.setDevice(Some(&device));
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setFramebufferOnly(true);
        layer.setMaximumDrawableCount(DRAWABLES);
        // Frames go to the window server as soon as the GPU is done, without waiting for a
        // vblank first: about 10 ms sooner on screen for a keystroke (`window_bench`).
        // iOS has no such property.
        #[cfg(target_os = "macos")]
        layer.setDisplaySyncEnabled(false);
        layer.setAllowsNextDrawableTimeout(true);
        // An unmanaged layer shows sRGB colours oversaturated on wide-gamut displays.
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
        layer.setColorspace(srgb.as_deref());
        layer.setOpaque(true);
        layer.setDrawableSize(CGSize::new(width as f64, height as f64));

        let layer = Arc::new(Shared(layer));
        let fetcher = Arc::new(Fetcher {
            slot: Mutex::new(Slot::default()),
            changed: Condvar::new(),
        });
        let (thread_layer, thread_fetcher) = (layer.clone(), fetcher.clone());
        std::thread::Builder::new()
            .name("pytty-drawables".into())
            .spawn(move || thread_fetcher.run(&thread_layer.0))
            .map_err(|e| RenderError::Surface(format!("drawable thread: {e}")))?;
        Ok(Self {
            layer,
            queue: Shared(queue),
            size: (width, height),
            opaque: true,
            backdrop: None,
            fetcher,
            starved: false,
            occluded: false,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.size = (width, height);
        self.layer
            .0
            .setDrawableSize(CGSize::new(width as f64, height as f64));
    }

    /// The next drawable to draw a frame into, `None` to skip the frame: the window is
    /// occluded, or no drawable is free within [`WAIT`].
    pub fn acquire(
        &mut self,
        gpu: &Gpu,
        background: [f32; 4],
    ) -> Result<Option<FrameTarget>, RenderError> {
        self.set_backdrop(background);
        let opaque = background[3] >= 1.0;
        if opaque != self.opaque {
            self.opaque = opaque;
            self.layer.0.setOpaque(opaque);
        }
        self.starved = false;
        self.occluded = occluded(&self.layer.0);
        if self.occluded {
            return Ok(None);
        }
        let Some(drawable) = self.take() else {
            self.starved = true;
            return Ok(None);
        };
        let raw = drawable.0.0.texture();
        let (width, height) = (raw.width() as u32, raw.height() as u32);
        let extent = wgpu::hal::CopyExtent {
            width,
            height,
            depth: 1,
        };
        // SAFETY: the drawable's texture lives while the drawable does, which outlives the
        // frame: it is presented after the frame's commands are submitted.
        let texture = unsafe {
            let hal = wgpu::hal::metal::Device::texture_from_raw(
                raw,
                FORMAT,
                MTLTextureType::Type2D,
                1,
                1,
                extent,
                None,
            );
            gpu.device.create_texture_from_hal::<Metal>(
                hal,
                &wgpu::TextureDescriptor {
                    label: Some("pytty drawable"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[VIEW_FORMAT],
                },
                wgpu::TextureUses::UNINITIALIZED,
            )
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(VIEW_FORMAT),
            ..Default::default()
        });
        Ok(Some(FrameTarget {
            view,
            present: Some(super::output::Present::Drawable(drawable, None)),
        }))
    }

    /// Whether the last [`acquire`](Self::acquire) skipped its frame because Core Animation
    /// freed no drawable in time: the frame is still owed.
    pub fn starved(&self) -> bool {
        self.starved
    }

    /// Whether the last [`acquire`](Self::acquire) skipped its frame because the window is
    /// occluded: nothing was presented, and the window draws again once it shows.
    pub fn occluded(&self) -> bool {
        self.occluded
    }

    /// Takes the ready drawable, waiting up to [`WAIT`] for one. Drawables of an older size
    /// (fetched before a resize) are dropped, which hands them back to Core Animation.
    fn take(&self) -> Option<Drawable> {
        let start = Instant::now();
        let deadline = start + WAIT;
        let mut stale = 0u32;
        let mut slot = self.fetcher.lock();
        loop {
            if let Some(drawable) = slot.ready.take() {
                // The fetcher fetches the next one meanwhile.
                self.fetcher.changed.notify_all();
                let texture = drawable.0.0.texture();
                if (texture.width() as u32, texture.height() as u32) == self.size {
                    let waited = start.elapsed();
                    if waited >= SLOW_WAIT {
                        log::warn!(
                            "waited {} ms for a {}x{} drawable ({stale} of an older size dropped)",
                            waited.as_millis(),
                            self.size.0,
                            self.size.1
                        );
                    }
                    return Some(drawable);
                }
                stale += 1;
                continue;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                log::warn!(
                    "no {}x{} drawable within {} ms ({stale} of an older size dropped): frame skipped, tried again",
                    self.size.0,
                    self.size.1,
                    WAIT.as_millis()
                );
                return None;
            };
            slot = self
                .fetcher
                .changed
                .wait_timeout(slot, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Presents `drawable` once the commands submitted so far (the frame drawing into it)
    /// have run. Inside a Core Animation transaction when the frontend asked for one
    /// (`presentsWithTransaction`, live resize).
    pub fn present(&self, drawable: Drawable, trace: Option<PresentTrace>) {
        let Some(buffer) = self.queue.0.commandBuffer() else {
            log::warn!("no Metal command buffer to present with");
            return;
        };
        let drawable: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(&*drawable.0.0);
        // The drawables of the iOS simulator do not have the handler.
        if let Some(trace) = trace
            && drawable.respondsToSelector(objc2::sel!(addPresentedHandler:))
        {
            // The block may be called only once, but Metal wants a reusable one.
            let trace = Mutex::new(Some(trace));
            let handler =
                RcBlock::new(move |drawable: NonNull<ProtocolObject<dyn MTLDrawable>>| {
                    if let Some(trace) = trace.lock().unwrap_or_else(PoisonError::into_inner).take()
                    {
                        // SAFETY: Metal passes the presented drawable.
                        trace(unsafe { drawable.as_ref() }.presentedTime());
                    }
                });
            // SAFETY: added before the drawable is presented; Metal copies the block.
            unsafe { drawable.addPresentedHandler(RcBlock::as_ptr(&handler)) };
        }
        if self.layer.0.presentsWithTransaction() {
            buffer.commit();
            buffer.waitUntilScheduled();
            drawable.present();
        } else {
            buffer.presentDrawable(drawable);
            buffer.commit();
        }
    }

    /// Core Animation shows the layer's background wherever the drawable does not reach,
    /// such as the strip a growing window gains before the frame for its new size arrives
    /// (live resize). The frame's background makes that strip look like padding. Translucent
    /// frames keep it clear, or it would show through their pixels.
    fn set_backdrop(&mut self, background: [f32; 4]) {
        if self.backdrop == Some(background) {
            return;
        }
        self.backdrop = Some(background);
        let [r, g, b, a] = background.map(f64::from);
        let color = (a >= 1.0).then(|| CGColor::new_srgb(r, g, b, 1.0));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.layer.0.setBackgroundColor(color.as_deref());
        CATransaction::commit();
    }
}

impl Drop for MetalOutput {
    fn drop(&mut self) {
        // The thread ends after its current fetch, at most Core Animation's one-second
        // timeout later; it keeps the layer alive until then.
        self.fetcher.lock().closed = true;
        self.fetcher.changed.notify_all();
    }
}

/// Whether the window hosting `layer` is fully hidden. Drawables presented meanwhile are
/// only released once it shows again (wgpu checks the same, gfx-rs/wgpu#8309).
#[cfg(target_os = "macos")]
fn occluded(layer: &CAMetalLayer) -> bool {
    const VISIBLE: usize = 1 << 1;
    let mut current: Option<Retained<CALayer>> = Some(Retained::into_super(layer.retain()));
    while let Some(layer) = current {
        if let Some(delegate) = layer.delegate() {
            // The first layer with a delegate is a view's backing layer; ask its window.
            if !delegate.respondsToSelector(objc2::sel!(window)) {
                return false;
            }
            // SAFETY: the delegate responds to `window`, an NSView's returns an NSWindow.
            let window: Option<Retained<NSObject>> =
                unsafe { objc2::msg_send![&*delegate, window] };
            return window.is_some_and(|window| {
                // SAFETY: NSWindow responds to `occlusionState`, an NSUInteger.
                let state: usize = unsafe { objc2::msg_send![&*window, occlusionState] };
                state & VISIBLE == 0
            });
        }
        current = layer.superlayer();
    }
    false
}

/// A `UIWindow` has no occlusion state: the app stops drawing in the background itself.
#[cfg(not(target_os = "macos"))]
fn occluded(_layer: &CAMetalLayer) -> bool {
    false
}
