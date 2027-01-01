//! Window frame: DWM attributes (Mica Alt, dark mode, rounded corners) and the non-client
//! tricks that put our tab strip in the title bar while keeping native resize borders,
//! Aero Snap and the Windows 11 snap-layouts flyout.
//!
//! Technique (same as Windows Terminal `NonClientIslandWindow` and Zed `gpui_windows`):
//! `WM_NCCALCSIZE` lets `DefWindowProc` compute the standard frame and then restores the
//! original top, so the left/right/bottom resize borders stay native while the caption area
//! becomes client area. `WM_NCHITTEST` then reports `HTTOP` for the top resize band,
//! `HTCAPTION` for empty strip, and `HTMINBUTTON`/`HTMAXBUTTON`/`HTCLOSE` over our caption
//! buttons. Returning `HTMAXBUTTON` is what makes Windows 11 show the snap layouts flyout.

use std::sync::OnceLock;

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_NONE, DWMSBT_TABBEDWINDOW,
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE, ABS_AUTOHIDE,
    APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowRect, HTBOTTOM, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON,
    HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, NCCALCSIZE_PARAMS, SM_CXPADDEDBORDER,
    SM_CYSIZEFRAME, WM_NCCALCSIZE, WM_NCHITTEST,
};

use crate::chrome::{CaptionButton, ChromeHit, ChromeLayout};
use crate::dropdown::Edge;

/// Windows 11 22H2: first build with `DWMWA_SYSTEMBACKDROP_TYPE`.
const BACKDROP_MIN_BUILD: u32 = 22621;
/// Windows 11 21H2: first build with rounded corners and the snap layouts flyout.
const WIN11_MIN_BUILD: u32 = 22000;
/// Leave a strip this tall (px) when an auto-hide taskbar shares the edge, so it can still pop up.
const AUTOHIDE_TASKBAR_GAP: i32 = 2;

pub fn os_build() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a properly sized, writable OSVERSIONINFOW.
        let status = unsafe { RtlGetVersion(&mut info) };
        if status.is_ok() {
            info.dwBuildNumber
        } else {
            0
        }
    })
}

pub fn system_backdrop_supported() -> bool {
    os_build() >= BACKDROP_MIN_BUILD
}

pub fn is_windows_11() -> bool {
    os_build() >= WIN11_MIN_BUILD
}

fn set_attr<T>(hwnd: HWND, attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE, value: &T) {
    // SAFETY: `value` points to a live `T` whose size we pass; DWM copies it.
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr,
            (value as *const T).cast(),
            size_of::<T>() as u32,
        )
    };
    if let Err(err) = result {
        super::util::log!("DwmSetWindowAttribute({}) failed: {err}", attr.0);
    }
}

/// Apply theme-dependent DWM attributes. Call on creation and on theme change. With
/// `Backdrop::None` areas without content are fully transparent (a translucent terminal
/// without blur, the dropdown sliding its content in over the desktop).
pub fn apply_dwm(hwnd: HWND, dark: bool, rounded: bool, backdrop: super::theme::Backdrop) {
    set_attr(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &windows::core::BOOL::from(dark),
    );
    if is_windows_11() {
        let corners: DWM_WINDOW_CORNER_PREFERENCE = if rounded {
            DWMWCP_ROUND
        } else {
            DWMWCP_DONOTROUND
        };
        set_attr(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners);
    }
    if system_backdrop_supported() {
        // "Mica Alt": the backdrop Microsoft recommends for apps with tabs in the title bar.
        let kind: DWM_SYSTEMBACKDROP_TYPE = match backdrop {
            super::theme::Backdrop::MicaAlt => DWMSBT_TABBEDWINDOW,
            super::theme::Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
            super::theme::Backdrop::None => DWMSBT_NONE,
        };
        set_attr(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind);
    }
}

/// Height of the invisible top resize band (there is no SM_CYPADDEDBORDER; X is used for both).
pub fn resize_band(dpi: u32) -> i32 {
    // SAFETY: plain metric queries.
    unsafe {
        GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) + GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
    }
}

/// `WM_NCCALCSIZE` with `wParam == TRUE`.
///
/// # Safety
/// `lp` must be the `NCCALCSIZE_PARAMS*` the system passed with this message.
pub unsafe fn nc_calc_size(
    hwnd: HWND,
    wp: WPARAM,
    lp: LPARAM,
    maximized: bool,
    dpi: u32,
) -> LRESULT {
    let params = lp.0 as *mut NCCALCSIZE_PARAMS;
    // SAFETY: guaranteed by the caller.
    let original_top = unsafe { (*params).rgrc[0].top };
    // SAFETY: forwarding the unmodified message.
    let ret = unsafe { DefWindowProcW(hwnd, WM_NCCALCSIZE, wp, lp) };
    if ret.0 != 0 {
        return ret;
    }
    // SAFETY: see above; DefWindowProc has filled rgrc[0] with the default client rect.
    let rect = unsafe { &mut (*params).rgrc[0] };
    rect.top = original_top;
    if maximized {
        // A maximized window hangs its resize borders off-screen; keep our strip on-screen.
        rect.top += resize_band(dpi);
        leave_room_for_autohide_taskbar(hwnd, rect);
    }
    LRESULT(0)
}

fn leave_room_for_autohide_taskbar(hwnd: HWND, rect: &mut RECT) {
    let mut state = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: valid APPBARDATA.
    if unsafe { SHAppBarMessage(ABM_GETSTATE, &mut state) } as u32 & ABS_AUTOHIDE == 0 {
        return;
    }
    // SAFETY: hwnd is our live window.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: valid MONITORINFO.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return;
    }
    let has_bar = |edge: u32| {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            uEdge: edge,
            rc: info.rcMonitor,
            ..Default::default()
        };
        // SAFETY: valid APPBARDATA.
        unsafe { SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut data) != 0 }
    };
    if has_bar(ABE_TOP) {
        rect.top += AUTOHIDE_TASKBAR_GAP;
    }
    if has_bar(ABE_BOTTOM) {
        rect.bottom -= AUTOHIDE_TASKBAR_GAP;
    }
    if has_bar(ABE_LEFT) {
        rect.left += AUTOHIDE_TASKBAR_GAP;
    }
    if has_bar(ABE_RIGHT) {
        rect.right -= AUTOHIDE_TASKBAR_GAP;
    }
}

/// A dropdown window: which edge (if any) the user can drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dock {
    Resizable(Edge),
    Fixed,
}

#[derive(Clone, Copy, Debug)]
pub struct HitParams<'a> {
    pub chrome: &'a ChromeLayout,
    pub maximized: bool,
    pub fullscreen: bool,
    pub dpi: u32,
    /// Dropdown (hotkey) windows: no move; only the edge facing the screen centre resizes.
    pub dock: Option<Dock>,
}

/// `WM_NCHITTEST`. `lp` carries screen coordinates.
pub fn nc_hit_test(hwnd: HWND, wp: WPARAM, lp: LPARAM, p: HitParams<'_>) -> LRESULT {
    if p.fullscreen {
        return LRESULT(HTCLIENT as isize);
    }
    if let Some(dock) = p.dock {
        // The dropdown has no frame (its client area is the whole window); only its inner
        // edge resizes it.
        let (sx, sy) = super::util::lparam_point(lp);
        let mut r = RECT::default();
        // SAFETY: hwnd is our live window.
        let _ = unsafe { GetWindowRect(hwnd, &mut r) };
        let band = resize_band(p.dpi);
        let code = match dock {
            Dock::Resizable(Edge::Bottom) if sy >= r.bottom - band => HTBOTTOM,
            Dock::Resizable(Edge::Top) if sy < r.top + band => HTTOP,
            Dock::Resizable(Edge::Right) if sx >= r.right - band => HTRIGHT,
            Dock::Resizable(Edge::Left) if sx < r.left + band => HTLEFT,
            _ => HTCLIENT,
        };
        return LRESULT(code as isize);
    }
    // Left, right and bottom borders are untouched; the default handles them.
    // SAFETY: forwarding the unmodified message.
    let default = unsafe { DefWindowProcW(hwnd, WM_NCHITTEST, wp, lp) };
    if default.0 != HTCLIENT as isize {
        return default;
    }

    let (sx, sy) = super::util::lparam_point(lp);
    let mut pt = POINT { x: sx, y: sy };
    // SAFETY: hwnd is our live window.
    let _ = unsafe { ScreenToClient(hwnd, &mut pt) };

    if !p.maximized && pt.y < resize_band(p.dpi) {
        let mut rect = RECT::default();
        // SAFETY: hwnd is our live window.
        let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
        let corner = resize_band(p.dpi) * 2;
        let code = if sx < rect.left + corner {
            HTTOPLEFT
        } else if sx >= rect.right - corner {
            HTTOPRIGHT
        } else {
            HTTOP
        };
        // Caption buttons win over the resize band so the close button keeps its corner.
        if !matches!(p.chrome.hit(pt.x as f32, pt.y as f32), ChromeHit::Button(_)) {
            return LRESULT(code as isize);
        }
    }

    let code = match p.chrome.hit(pt.x as f32, pt.y as f32) {
        ChromeHit::Button(CaptionButton::Minimize) => HTMINBUTTON,
        ChromeHit::Button(CaptionButton::Maximize) => HTMAXBUTTON,
        ChromeHit::Button(CaptionButton::Close) => HTCLOSE,
        ChromeHit::Caption if p.dock.is_some() => HTCLIENT,
        ChromeHit::Caption => HTCAPTION,
        ChromeHit::Tab(_)
        | ChromeHit::TabClose(_)
        | ChromeHit::NewTab
        | ChromeHit::Settings
        | ChromeHit::Banner
        | ChromeHit::BannerFix
        | ChromeHit::BannerButton
        | ChromeHit::Notice
        | ChromeHit::NoticeDecline
        | ChromeHit::NoticeDismiss
        | ChromeHit::NoticeRelaunch
        | ChromeHit::None => HTCLIENT,
    };
    LRESULT(code as isize)
}

/// Map a non-client hit code back to our caption button.
pub fn button_for_hit(code: u32) -> Option<CaptionButton> {
    match code {
        HTMINBUTTON => Some(CaptionButton::Minimize),
        HTMAXBUTTON => Some(CaptionButton::Maximize),
        HTCLOSE => Some(CaptionButton::Close),
        _ => None,
    }
}

/// Right-click on the caption: the window's system menu with states matching the window
/// (`DefWindowProc` does not open it for a custom frame).
pub fn show_system_menu(hwnd: HWND, x: i32, y: i32, maximized: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        EnableMenuItem, GetSystemMenu, MENU_ITEM_FLAGS, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED,
        PostMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE, SetMenuDefaultItem,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_SYSCOMMAND,
    };
    let state = |enabled: bool| MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED };
    // SAFETY: menu calls on our own window's system menu, on the UI thread.
    unsafe {
        let menu = GetSystemMenu(hwnd, false);
        if menu.is_invalid() {
            return;
        }
        let items: [(u32, MENU_ITEM_FLAGS); 4] = [
            (SC_RESTORE, state(maximized)),
            (SC_MOVE, state(!maximized)),
            (SC_SIZE, state(!maximized)),
            (SC_MAXIMIZE, state(!maximized)),
        ];
        for (item, flags) in items {
            let _ = EnableMenuItem(menu, item, flags);
        }
        let _ = SetMenuDefaultItem(menu, SC_CLOSE, 0);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            y,
            None,
            hwnd,
            None,
        );
        if cmd.0 != 0 {
            let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd.0 as usize), LPARAM(0));
        }
    }
}
