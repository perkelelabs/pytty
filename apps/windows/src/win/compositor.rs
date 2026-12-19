//! DirectComposition visual tree per window, drawn with Direct2D.
//!
//! Windows are created with `WS_EX_NOREDIRECTIONBITMAP`: there is no GDI surface, everything
//! on screen is a DComp visual, and transparent pixels show the DWM system backdrop (Mica Alt).
//!
//! ```text
//! root
//! ├── content      terminal-area background and split dividers
//! │   └── panes    container
//! │       └── pane*  one visual per pane (child: dimming overlay), handed to pytty-render
//! │                  (WindowsTarget::composition_visual); wgpu calls SetContent on it
//! └── chrome       tab strip and caption buttons
//! ```
//!
//! The DComp device is created over a Direct2D device so `IDCompositionSurface::BeginDraw`
//! hands back an `ID2D1DeviceContext` directly.

use std::cell::Cell;

use windows::Win32::Foundation::{HMODULE, HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1DeviceContext,
    ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionAnimation, IDCompositionDesktopDevice,
    IDCompositionTarget, IDCompositionVirtualSurface, IDCompositionVisual2,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::{Interface, Result};
use windows_numerics::Matrix3x2;

use super::util::log;
use crate::geometry::Rect;

/// Process-wide device objects; one set shared by all windows on the UI thread.
pub struct Gpu {
    pub d3d: ID3D11Device,
    pub d2d_factory: ID2D1Factory1,
    pub dcomp: IDCompositionDesktopDevice,
    pub dwrite: IDWriteFactory,
}

impl Gpu {
    pub fn new() -> Result<Self> {
        let d3d = create_d3d(D3D_DRIVER_TYPE_HARDWARE).or_else(|err| {
            log!("hardware D3D11 device failed ({err}); falling back to WARP");
            create_d3d(D3D_DRIVER_TYPE_WARP)
        })?;
        let options = D2D1_FACTORY_OPTIONS::default();
        // SAFETY: plain factory/device creation; arguments are valid for the call.
        unsafe {
            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&options))?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let d2d = d2d_factory.CreateDevice(&dxgi)?;
            let dcomp: IDCompositionDesktopDevice = DCompositionCreateDevice2(&d2d)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self {
                d3d,
                d2d_factory,
                dcomp,
                dwrite,
            })
        }
    }

    /// True when the D3D device was removed (driver update, TDR); everything must be rebuilt.
    pub fn is_lost(&self) -> bool {
        // SAFETY: simple query on a live device.
        unsafe { self.d3d.GetDeviceRemovedReason() }.is_err()
    }

    pub fn commit(&self) {
        // SAFETY: committing pending visual tree changes on the UI thread.
        if let Err(err) = unsafe { self.dcomp.Commit() } {
            log!("DComp commit failed: {err}");
        }
    }
}

fn create_d3d(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    // SAFETY: out-pointer is a valid Option slot; BGRA support is required for Direct2D interop.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    device.ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))
}

/// A visual with an optional Direct2D-drawable surface of its own size.
pub struct Layer {
    pub visual: IDCompositionVisual2,
    surface: Option<IDCompositionVirtualSurface>,
    size: Cell<(u32, u32)>,
}

impl Layer {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        // SAFETY: creating a visual on a live device.
        let visual = unsafe { gpu.dcomp.CreateVisual()? };
        Ok(Self {
            visual,
            surface: None,
            size: Cell::new((0, 0)),
        })
    }

    /// Raw `IDCompositionVisual*` for the renderer (`WindowsTarget::CompositionVisual`).
    /// `IDCompositionVisual2` derives from `IDCompositionVisual`, so the pointer is valid as
    /// either; it lives as long as this layer.
    pub fn visual_ptr(&self) -> std::ptr::NonNull<std::ffi::c_void> {
        std::ptr::NonNull::new(self.visual.as_raw()).expect("live COM pointer")
    }

    /// Put `child` above this layer's content (a visual's children draw over its content,
    /// so an overlay on a pane covers the renderer's swap chain).
    pub fn add_child(&self, child: &Layer) -> Result<()> {
        // SAFETY: both visuals are live and belong to the same device.
        unsafe { self.visual.AddVisual(&child.visual, true, None) }
    }

    pub fn set_bounds(&self, rect: Rect) -> Result<()> {
        // SAFETY: setting properties on a live visual.
        unsafe {
            self.visual.SetOffsetX2(rect.x)?;
            self.visual.SetOffsetY2(rect.y)?;
        }
        Ok(())
    }

    /// Drop the surface so the visual shows nothing (e.g. the strip in fullscreen).
    pub fn clear(&mut self) -> Result<()> {
        if self.surface.take().is_some() {
            // SAFETY: clearing content of a live visual.
            unsafe { self.visual.SetContent(None::<&windows::core::IUnknown>)? };
            self.size.set((0, 0));
        }
        Ok(())
    }

    /// Redraw the whole surface at `w` x `h` pixels with `draw`. Resizes or creates it as needed.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        w: u32,
        h: u32,
        draw: impl FnOnce(&ID2D1DeviceContext) -> Result<()>,
    ) -> Result<()> {
        if w == 0 || h == 0 {
            return Ok(());
        }
        // SAFETY: all calls are on live COM objects owned by this layer/device, UI thread only.
        unsafe {
            let surface = match &self.surface {
                Some(surface) => {
                    if self.size.get() != (w, h) {
                        surface.Resize(w, h)?;
                    }
                    surface.clone()
                }
                None => {
                    let surface = gpu.dcomp.CreateVirtualSurface(
                        w,
                        h,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_ALPHA_MODE_PREMULTIPLIED,
                    )?;
                    self.visual.SetContent(&surface)?;
                    self.surface = Some(surface.clone());
                    surface
                }
            };
            self.size.set((w, h));

            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = surface.BeginDraw(None, &mut offset)?;
            // We draw in physical pixels; DPI scaling happens in our layout code.
            dc.SetDpi(96.0, 96.0);
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            let result = draw(&dc);
            surface.EndDraw()?;
            result
        }
    }
}

/// The per-window composition tree.
pub struct WindowTree {
    _target: IDCompositionTarget,
    root: IDCompositionVisual2,
    pub content: Layer,
    /// Container for pane visuals (no content of its own), between content and overlay.
    panes: IDCompositionVisual2,
    pub chrome: Layer,
}

impl WindowTree {
    pub fn new(gpu: &Gpu, hwnd: HWND) -> Result<Self> {
        // SAFETY: hwnd is a live top-level window owned by this thread; all visuals belong
        // to the same device.
        unsafe {
            let target = gpu.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let root = gpu.dcomp.CreateVisual()?;
            let content = Layer::new(gpu)?;
            let panes = gpu.dcomp.CreateVisual()?;
            let chrome = Layer::new(gpu)?;
            root.AddVisual(&content.visual, false, None)?;
            root.AddVisual(&chrome.visual, true, &content.visual)?;
            content.visual.AddVisual(&panes, false, None)?;
            target.SetRoot(&root)?;
            Ok(Self {
                _target: target,
                root,
                content,
                panes,
                chrome,
            })
        }
    }

    /// Slide the whole window content on the compositor between `away` (the offset where it
    /// is fully outside the window, e.g. `(0, -height)` for a top dropdown) and `(0, 0)`:
    /// in with ease-out or out with ease-in, over `seconds`. Commits.
    pub fn slide(&self, gpu: &Gpu, away: (f32, f32), slide_in: bool, seconds: f64) -> Result<()> {
        let d = seconds as f32;
        // SAFETY: animation objects on the window's own device, committed on the UI thread.
        unsafe {
            let axis = |far: f32| -> Result<IDCompositionAnimation> {
                let animation = gpu.dcomp.CreateAnimation()?;
                if slide_in {
                    // v(t) = far (1 - t/d)^3, expanded into DComp's cubic coefficients.
                    animation.AddCubic(
                        0.0,
                        far,
                        -3.0 * far / d,
                        3.0 * far / (d * d),
                        -far / (d * d * d),
                    )?;
                    animation.End(seconds, 0.0)?;
                } else {
                    // v(t) = far (t/d)^3
                    animation.AddCubic(0.0, 0.0, 0.0, 0.0, far / (d * d * d))?;
                    animation.End(seconds, far)?;
                }
                Ok(animation)
            };
            self.root.SetOffsetX(&axis(away.0)?)?;
            self.root.SetOffsetY(&axis(away.1)?)?;
        }
        gpu.commit();
        Ok(())
    }

    /// Put the content at a fixed offset (cancels a slide). Does not commit.
    pub fn set_offset(&self, x: f32, y: f32) -> Result<()> {
        // SAFETY: property changes on a live visual.
        unsafe {
            self.root.SetOffsetX2(x)?;
            self.root.SetOffsetY2(y)
        }
    }

    pub fn add_pane(&self, pane: &Layer) -> Result<()> {
        // SAFETY: both visuals are live and belong to the same device.
        unsafe { self.panes.AddVisual(&pane.visual, true, None) }
    }

    pub fn remove_pane(&self, pane: &Layer) {
        // SAFETY: both visuals are live and belong to the same device.
        if let Err(err) = unsafe { self.panes.RemoveVisual(&pane.visual) } {
            log!("RemoveVisual failed: {err}");
        }
    }
}
