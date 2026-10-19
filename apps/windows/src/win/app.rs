//! Process-level state: window classes, the shared GPU device, the window list, the global
//! hotkey, and the UI-thread message loop.
//!
//! A message-only window (`HWND_MESSAGE`) owns the global hotkey and is where phase 2's core
//! threads will post their coalesced "wakeup" notifications.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MAPVK_VSC_TO_VK_EX, MOD_ALT, MOD_NOREPEAT, MOD_WIN, MapVirtualKeyW, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetMessageW, GetWindowLongPtrW, HWND_MESSAGE, IDC_ARROW, LoadCursorW, LoadIconW, MB_ICONERROR, MB_OK, MSG,
    MessageBoxW, PostQuitMessage, RegisterClassExW, SetTimer, SetWindowLongPtrW, TranslateMessage, WM_TIMER, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_HOTKEY, WM_NCCREATE, WNDCLASSEXW,
};
use windows::core::{PCWSTR, Result, w};

use super::compositor::Gpu;
use super::util::{log, pcwstr, wide};
use super::window::{self, Window, WindowKind};
use crate::layout::PaneId;

const MESSAGE_CLASS: PCWSTR = w!("KukkaMessages");
const HOTKEY_DROPDOWN: i32 = 1;
const TIMER_SMOKE_EXIT: usize = 1;
/// `KUKKA_SMOKE_EXIT_MS=<ms>`: start even without a GPU and quit after that many milliseconds.
const SMOKE_EXIT_ENV: &str = "KUKKA_SMOKE_EXIT_MS";
/// Scan code of the key left of `1` (`~` on US, `§` on Finnish/Swedish): the conventional
/// dropdown-terminal key, resolved per layout at startup.
const SCAN_BACKTICK: u32 = 0x29;
/// Resource id of the icon group embedded by build/main.rs.
const IDI_APP: u16 = 1;

pub struct App {
    hinstance: HINSTANCE,
    gpu: RefCell<Option<Rc<Gpu>>>,
    windows: RefCell<Vec<Weak<Window>>>,
    dropdown: RefCell<Option<Weak<Window>>>,
    next_pane: Cell<PaneId>,
    message_hwnd: Cell<HWND>,
}

impl App {
    fn new() -> Result<Rc<Self>> {
        // SAFETY: handle of our own executable.
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
        let app = Rc::new(Self {
            hinstance,
            gpu: RefCell::new(None),
            windows: RefCell::new(Vec::new()),
            dropdown: RefCell::new(None),
            next_pane: Cell::new(1),
            message_hwnd: Cell::new(HWND::default()),
        });
        app.register_classes()?;
        app.create_message_window()?;
        app.register_hotkey();
        Ok(app)
    }

    pub fn hinstance(&self) -> HINSTANCE {
        self.hinstance
    }

    pub fn next_pane_id(&self) -> PaneId {
        let id = self.next_pane.get();
        self.next_pane.set(id + 1);
        id
    }

    /// The shared device, created on first use and after device loss.
    pub fn gpu(&self) -> Result<Rc<Gpu>> {
        if let Some(gpu) = self.gpu.borrow().as_ref() {
            return Ok(gpu.clone());
        }
        let gpu = Rc::new(Gpu::new()?);
        *self.gpu.borrow_mut() = Some(gpu.clone());
        Ok(gpu)
    }

    /// Drop the device; every window rebuilds its visual tree on the next paint.
    pub fn device_lost(&self) {
        log!("graphics device lost; recreating");
        *self.gpu.borrow_mut() = None;
        for window in self.live_windows() {
            window.reset_graphics();
        }
    }

    fn live_windows(&self) -> Vec<Rc<Window>> {
        self.windows.borrow().iter().filter_map(Weak::upgrade).collect()
    }

    pub fn open_window(self: &Rc<Self>) -> Result<()> {
        let window = Window::create(self, WindowKind::Normal)?;
        self.windows.borrow_mut().push(Rc::downgrade(&window));
        Ok(())
    }

    fn toggle_dropdown(self: &Rc<Self>) {
        let existing = self.dropdown.borrow().as_ref().and_then(Weak::upgrade);
        let window = match existing {
            Some(window) => window,
            None => match Window::create(self, WindowKind::Quake) {
                Ok(window) => {
                    *self.dropdown.borrow_mut() = Some(Rc::downgrade(&window));
                    self.windows.borrow_mut().push(Rc::downgrade(&window));
                    window
                }
                Err(err) => {
                    log!("failed to create dropdown window: {err}");
                    return;
                }
            },
        };
        window.toggle_dropdown();
    }

    pub fn window_destroyed(&self, window: &Window) {
        let hwnd = window.hwnd();
        self.windows.borrow_mut().retain(|w| w.upgrade().is_some_and(|w| w.hwnd() != hwnd));
        let normal_left = self.live_windows().iter().any(|w| w.kind() == WindowKind::Normal && w.hwnd() != hwnd);
        if window.kind() == WindowKind::Normal && !normal_left {
            // SAFETY: ends our own message loop.
            unsafe { PostQuitMessage(0) };
        }
    }

    fn register_classes(&self) -> Result<()> {
        // SAFETY: registering classes for this module with static class names and valid procs.
        unsafe {
            let icon = LoadIconW(Some(self.hinstance), PCWSTR(IDI_APP as usize as *const u16)).ok();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(window::wndproc),
                hInstance: self.hinstance,
                hIcon: icon.unwrap_or_default(),
                hIconSm: icon.unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH::default(),
                lpszClassName: window::CLASS_NAME,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            let messages = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(message_wndproc),
                hInstance: self.hinstance,
                lpszClassName: MESSAGE_CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&messages) == 0 {
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(())
    }

    fn create_message_window(self: &Rc<Self>) -> Result<()> {
        // The App outlives the message loop (it lives on `run`'s stack), so a plain borrowed
        // pointer in GWLP_USERDATA is sound; it is cleared before the App is dropped.
        let ptr = Rc::as_ptr(self);
        // SAFETY: message-only window of our registered class.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                MESSAGE_CLASS,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(self.hinstance),
                Some(ptr.cast()),
            )?
        };
        self.message_hwnd.set(hwnd);
        Ok(())
    }

    fn register_hotkey(&self) {
        // SAFETY: layout query, then a hotkey on our message window.
        unsafe {
            let vk = MapVirtualKeyW(SCAN_BACKTICK, MAPVK_VSC_TO_VK_EX);
            if let Err(err) = RegisterHotKey(Some(self.message_hwnd.get()), HOTKEY_DROPDOWN, MOD_WIN | MOD_ALT | MOD_NOREPEAT, vk) {
                log!("global hotkey Win+Alt+` unavailable: {err}");
            }
        }
    }

    fn shutdown(&self) {
        // The dropdown window outlives the last normal window; destroy it so its drop target
        // is revoked before OLE shuts down.
        for window in self.live_windows() {
            // SAFETY: destroying our own windows on the UI thread.
            let _ = unsafe { DestroyWindow(window.hwnd()) };
        }
        let hwnd = self.message_hwnd.get();
        // SAFETY: tearing down our own registrations before the App is dropped.
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_DROPDOWN);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
    }
}

unsafe extern "system" fn message_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA is either 0 or the App pointer installed at WM_NCCREATE, which
    // stays valid until `App::shutdown` clears it.
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App;
        if msg == WM_TIMER && wp.0 == TIMER_SMOKE_EXIT {
            log!("smoke test: exiting");
            PostQuitMessage(0);
            return LRESULT(0);
        }
        if msg == WM_HOTKEY && wp.0 as i32 == HOTKEY_DROPDOWN && !ptr.is_null() {
            Rc::increment_strong_count(ptr);
            let app = Rc::from_raw(ptr);
            app.toggle_dropdown();
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

pub fn run() -> Result<()> {
    // SAFETY: process/thread initialisation before any window exists.
    unsafe {
        // Normally already set by the manifest (then this fails harmlessly).
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // STA + OLE: required for drag and drop, the clipboard helpers and WinRT UISettings.
        OleInitialize(None)?;
    }
    let app = App::new()?;
    let smoke_exit_ms = std::env::var(SMOKE_EXIT_ENV).ok().and_then(|v| v.parse::<u32>().ok());
    match smoke_exit_ms {
        // Smoke tests (Wine has no DirectComposition) continue without a GPU to exercise
        // window creation and the frame code; render failures are only logged.
        Some(ms) => {
            if let Err(err) = app.gpu() {
                log!("smoke test: no GPU ({err}); continuing without rendering");
            }
            // SAFETY: timer on our own message window.
            unsafe { SetTimer(Some(app.message_hwnd.get()), TIMER_SMOKE_EXIT, ms, None) };
        }
        // Fail fast with a message box if Direct3D/DirectComposition are unavailable.
        None => drop(app.gpu()?),
    }
    app.open_window()?;

    let mut msg = MSG::default();
    // SAFETY: standard message loop on the UI thread.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    app.shutdown();
    drop(app);
    // SAFETY: balances OleInitialize on this thread.
    unsafe { OleUninitialize() };
    Ok(())
}

pub fn fatal(err: &windows::core::Error) {
    log!("fatal: {err}");
    let text = wide(&format!("kukka could not start:\n\n{err}"));
    // SAFETY: modal message box with NUL-terminated strings.
    unsafe { MessageBoxW(None, pcwstr(&text), w!("kukka"), MB_OK | MB_ICONERROR) };
}
