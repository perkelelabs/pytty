//! Where frames go: the platform window targets and offscreen rendering.

#[cfg(any(target_vendor = "apple", windows, target_os = "android"))]
use std::ffi::c_void;
#[cfg(any(target_vendor = "apple", windows, target_os = "android"))]
use std::ptr::NonNull;

/// A `CAMetalLayer` owned by the frontend's view.
#[cfg(target_vendor = "apple")]
#[derive(Clone)]
pub struct MetalLayer(pub(crate) NonNull<c_void>);

#[cfg(target_vendor = "apple")]
impl MetalLayer {
    /// # Safety
    /// `layer` must point to a `CAMetalLayer` that outlives the
    /// [`Renderer`](crate::Renderer). The frontend keeps the layer's `contentsScale` and
    /// bounds in sync with the window.
    pub unsafe fn new(layer: NonNull<c_void>) -> Self {
        Self(layer)
    }
}

/// A DirectComposition visual to present into; it supports transparency (Mica, background
/// opacity).
#[cfg(windows)]
#[derive(Clone)]
pub struct WindowsTarget(pub(crate) NonNull<c_void>);

#[cfg(windows)]
impl WindowsTarget {
    /// An `IDCompositionVisual*`. Call `IDCompositionDevice::Commit` once after
    /// [`Renderer::new`](crate::Renderer::new).
    ///
    /// # Safety
    /// `visual` must be a valid `IDCompositionVisual` that outlives the
    /// [`Renderer`](crate::Renderer).
    pub unsafe fn composition_visual(visual: NonNull<c_void>) -> Self {
        Self(visual)
    }
}

/// An `ANativeWindow` of the app.
#[cfg(target_os = "android")]
#[derive(Clone)]
pub struct AndroidWindow(pub(crate) NonNull<c_void>);

#[cfg(target_os = "android")]
impl AndroidWindow {
    /// # Safety
    /// `window` must point to an `ANativeWindow` that outlives the
    /// [`Renderer`](crate::Renderer).
    pub unsafe fn new(window: NonNull<c_void>) -> Self {
        Self(window)
    }
}

/// Where frames go.
#[derive(Clone)]
pub enum SurfaceTarget {
    #[cfg(target_vendor = "apple")]
    MetalLayer(MetalLayer),
    #[cfg(windows)]
    Windows(WindowsTarget),
    #[cfg(target_os = "android")]
    Android(AndroidWindow),
    /// A canvas of a web page, drawn with WebGL 2.
    #[cfg(target_family = "wasm")]
    Canvas(web_sys::HtmlCanvasElement),
    /// An offscreen texture, read back with
    /// [`Renderer::read_pixels`](crate::Renderer::read_pixels) (tests, screenshots).
    Offscreen,
    /// Exportable dmabufs for GTK's `GdkDmabufTextureBuilder`, see
    /// [`Renderer::dmabuf`](crate::Renderer::dmabuf).
    #[cfg(target_os = "linux")]
    Dmabuf,
}

/// DRM fourcc of exported dmabufs: `AB24` (`DRM_FORMAT_ABGR8888`: bytes R, G, B, A in
/// memory, the layout of Vulkan R8G8B8A8), sRGB-encoded, premultiplied alpha.
#[cfg(target_os = "linux")]
pub const DMABUF_FOURCC: u32 = u32::from_le_bytes(*b"AB24");

/// DRM format modifier the renderer asks the driver for: `DRM_FORMAT_MOD_LINEAR`.
#[cfg(target_os = "linux")]
pub const DMABUF_MODIFIER: u64 = 0;

/// A frame exported as a dmabuf. The fd stays owned by the renderer; hand it to
/// `GdkDmabufTextureBuilder` (dup it if GTK should own a copy) and call
/// [`Renderer::release_dmabuf`](crate::Renderer::release_dmabuf) with `id` once GTK releases
/// the texture.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug)]
pub struct DmabufFrame {
    pub id: u64,
    pub fd: std::os::fd::RawFd,
    /// Always [`DMABUF_FOURCC`].
    pub fourcc: u32,
    /// The DRM format modifier of the image, as the driver reports it: [`DMABUF_MODIFIER`].
    pub modifier: u64,
    pub offset: u32,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
}

/// The target, kept to start over on a new device.
pub(crate) struct Target(pub SurfaceTarget);

// SAFETY: the frontend guarantees the target outlives the renderer, which may move to a
// render thread with it (as the backends built from it do); it is only used from there.
unsafe impl Send for Target {}
