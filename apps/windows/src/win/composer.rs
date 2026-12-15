//! The docked bottom composer: an owned popup hosting a native multi-line Win32 Edit
//! control plus Paste, Send and Close buttons. Because terminal windows use
//! `WS_EX_NOREDIRECTIONBITMAP` (DirectComposition only), GDI child controls inside them
//! would not be visible; docking an owned popup into the strip subtracted from
//! `State::content_rect()` pushes every terminal pane upward without obscuring text.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DeleteObject, FIXED_PITCH, FW_NORMAL, FillRect, HBRUSH, HDC, HFONT, InvalidateRect,
    OUT_DEFAULT_PRECIS, SetBkColor, SetTextColor,
};
use windows::Win32::UI::Controls::SetWindowTheme;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::findbar::set_accessible_names;
use super::input;
use super::util::{hiword, loword, pcwstr, wide};
use super::window::Window;
use crate::geometry::Rect;

pub const CLASS_NAME: PCWSTR = w!("KukkaComposerBar");
pub const DEFAULT_HEIGHT_DIP: f32 = 112.0;

const ID_EDIT: u16 = 1;
const ID_PASTE: u16 = 2;
const ID_SEND: u16 = 3;
const ID_CLOSE: u16 = 4;

const WM_APP_SEND: u32 = WM_APP + 20;
const WM_APP_CLOSE: u32 = WM_APP + 21;
const WM_APP_KEY: u32 = WM_APP + 22;

const GLYPH_CLOSE: &str = "\u{E711}";

struct Colors {
    bar: COLORREF,
    field: COLORREF,
    border: COLORREF,
    text: COLORREF,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

fn colors(dark: bool) -> Colors {
    if dark {
        Colors {
            bar: rgb(0x28, 0x28, 0x28),
            field: rgb(0x1E, 0x1E, 0x1E),
            border: rgb(0x45, 0x45, 0x45),
            text: rgb(0xFF, 0xFF, 0xFF),
        }
    } else {
        Colors {
            bar: rgb(0xF5, 0xF5, 0xF5),
            field: rgb(0xFF, 0xFF, 0xFF),
            border: rgb(0xD0, 0xD0, 0xD0),
            text: rgb(0x1A, 0x1A, 0x1A),
        }
    }
}

pub struct ComposerBar {
    hwnd: HWND,
    edit: HWND,
    owner: Weak<Window>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    syncing: Cell<bool>,
    editor_font: Cell<HFONT>,
    ui_font: Cell<HFONT>,
    icon_font: Cell<HFONT>,
    bar_brush: Cell<HBRUSH>,
    field_brush: Cell<HBRUSH>,
    border_brush: Cell<HBRUSH>,
}

impl ComposerBar {
    pub fn register_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            // SAFETY: loading a system cursor.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        // SAFETY: valid class description with a static name.
        if unsafe { RegisterClassExW(&class) } == 0 {
            return Err(windows::core::Error::from_thread());
        }
        Ok(())
    }

    pub fn create(
        hinstance: HINSTANCE,
        owner: &Rc<Window>,
        dark: bool,
        dpi: u32,
    ) -> windows::core::Result<Rc<Self>> {
        // SAFETY: creating an owned popup and its child controls; every handle is ours.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("Composer"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                Some(owner.hwnd()),
                None,
                Some(hinstance),
                None,
            )?;
            let child =
                |class: PCWSTR, text: &str, style: u32, id: u16| -> windows::core::Result<HWND> {
                    let text = wide(text);
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        class,
                        pcwstr(&text),
                        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(style),
                        0,
                        0,
                        0,
                        0,
                        Some(hwnd),
                        Some(HMENU(usize::from(id) as _)),
                        Some(hinstance),
                        None,
                    )
                };
            let edit_style = (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0;
            let edit = child(w!("EDIT"), "", edit_style, ID_EDIT)?;
            let paste = child(w!("BUTTON"), "Paste", BS_PUSHBUTTON as u32, ID_PASTE)?;
            let send = child(w!("BUTTON"), "Send", BS_DEFPUSHBUTTON as u32, ID_SEND)?;
            let close = child(w!("BUTTON"), GLYPH_CLOSE, BS_PUSHBUTTON as u32, ID_CLOSE)?;
            set_accessible_names(&[
                (edit, "Composer editor"),
                (paste, "Paste without Enter (Alt+Enter)"),
                (send, "Send message (Ctrl+Enter)"),
                (close, "Close composer (Esc)"),
            ]);
            let _ = SetWindowSubclass(edit, Some(edit_subclass), 1, hwnd.0 as usize);

            let bar = Rc::new(Self {
                hwnd,
                edit,
                owner: Rc::downgrade(owner),
                dark: Cell::new(!dark),
                dpi: Cell::new(0),
                syncing: Cell::new(false),
                editor_font: Cell::new(HFONT::default()),
                ui_font: Cell::new(HFONT::default()),
                icon_font: Cell::new(HFONT::default()),
                bar_brush: Cell::new(HBRUSH::default()),
                field_brush: Cell::new(HBRUSH::default()),
                border_brush: Cell::new(HBRUSH::default()),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(bar.clone()) as isize);
            bar.set_style(dark, dpi);
            Ok(bar)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_style(&self, dark: bool, dpi: u32) {
        let s = dpi as f32 / 96.0;
        let px = |dip: f32| (dip * s).round() as i32;
        // SAFETY: GDI objects and control properties owned by this bar.
        unsafe {
            if self.dark.replace(dark) != dark {
                let value = windows::core::BOOL::from(dark);
                let _ = DwmSetWindowAttribute(
                    self.hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    (&value as *const windows::core::BOOL).cast(),
                    size_of::<windows::core::BOOL>() as u32,
                );
                let (edit_theme, button_theme) = if dark {
                    (w!("DarkMode_CFD"), w!("DarkMode_Explorer"))
                } else {
                    (w!("CFD"), w!("Explorer"))
                };
                let _ = SetWindowTheme(self.edit, edit_theme, PCWSTR::null());
                for id in [ID_PASTE, ID_SEND, ID_CLOSE] {
                    let _ = SetWindowTheme(self.control(id), button_theme, PCWSTR::null());
                }
                let c = colors(dark);
                for (cell, color) in [
                    (&self.bar_brush, c.bar),
                    (&self.field_brush, c.field),
                    (&self.border_brush, c.border),
                ] {
                    let old = cell.replace(CreateSolidBrush(color));
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
            }
            if self.dpi.replace(dpi) != dpi {
                let make_font = |family: PCWSTR, dip: f32, pitch: u32| {
                    CreateFontW(
                        -px(dip),
                        0,
                        0,
                        0,
                        FW_NORMAL.0 as i32,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET,
                        OUT_DEFAULT_PRECIS,
                        CLIP_DEFAULT_PRECIS,
                        CLEARTYPE_QUALITY,
                        pitch,
                        family,
                    )
                };
                for (cell, new) in [
                    (
                        &self.editor_font,
                        make_font(w!("Consolas"), 14.0, FIXED_PITCH.0 as u32),
                    ),
                    (&self.ui_font, make_font(w!("Segoe UI"), 13.0, 0)),
                    (&self.icon_font, make_font(icon_family(), 12.0, 0)),
                ] {
                    let old = cell.replace(new);
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
                for (id, font) in [
                    (ID_EDIT, self.editor_font.get()),
                    (ID_PASTE, self.ui_font.get()),
                    (ID_SEND, self.ui_font.get()),
                    (ID_CLOSE, self.icon_font.get()),
                ] {
                    SendMessageW(
                        self.control(id),
                        WM_SETFONT,
                        Some(WPARAM(font.0 as usize)),
                        Some(LPARAM(1)),
                    );
                }
            }
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    fn control(&self, id: u16) -> HWND {
        // SAFETY: lookup of our own child.
        unsafe { GetDlgItem(Some(self.hwnd), i32::from(id)) }.unwrap_or_default()
    }

    /// Place docked at `area` (owner client pixels).
    pub fn place(&self, owner: HWND, area: Rect) {
        let s = self.dpi.get() as f32 / 96.0;
        let px = |dip: f32| (dip * s).round() as i32;
        let pad_x = px(10.0);
        let top_pad = px(8.0);
        let footer_h = px(32.0);
        let gap = px(6.0);
        let w = (area.w as i32).max(120);
        let h = (area.h as i32).max(72);
        let btn_h = px(24.0);
        let close_w = px(28.0);
        let avail_btns = (w - 2 * pad_x - close_w - 2 * gap).max(40);
        let btn_w = px(68.0).min(avail_btns / 2).max(20);
        let footer_y = h - footer_h + (footer_h - btn_h) / 2;
        let close_x = w - pad_x - close_w;
        let send_x = close_x - gap - btn_w;
        let paste_x = send_x - gap - btn_w;
        let edit_h = (h - top_pad - footer_h).max(24);
        let mut origin = windows::Win32::Foundation::POINT {
            x: area.x as i32,
            y: area.y as i32,
        };
        // SAFETY: positioning our own popup and child controls.
        unsafe {
            let _ = SetWindowPos(
                self.edit,
                None,
                pad_x,
                top_pad,
                (w - 2 * pad_x).max(40),
                edit_h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = SetWindowPos(
                self.control(ID_PASTE),
                None,
                paste_x,
                footer_y,
                btn_w,
                btn_h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = SetWindowPos(
                self.control(ID_SEND),
                None,
                send_x,
                footer_y,
                btn_w,
                btn_h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = SetWindowPos(
                self.control(ID_CLOSE),
                None,
                close_x,
                footer_y,
                close_w,
                btn_h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(owner, &mut origin);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                origin.x,
                origin.y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn focus(&self) {
        // SAFETY: focus on our own editor.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.edit));
        }
    }

    pub fn hide(&self) {
        // SAFETY: hiding our own popup.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    pub fn text(&self) -> String {
        // SAFETY: reading our own Edit control.
        unsafe {
            let len = GetWindowTextLengthW(self.edit).max(0) as usize;
            let mut buf = vec![0u16; len + 1];
            let n = GetWindowTextW(self.edit, &mut buf).max(0) as usize;
            String::from_utf16_lossy(&buf[..n]).replace("\r\n", "\n")
        }
    }

    pub fn set_text(&self, text: &str) {
        let win_text = text.replace('\n', "\r\n");
        let w = wide(&win_text);
        self.syncing.set(true);
        // SAFETY: updating our own Edit control.
        let _ = unsafe { SetWindowTextW(self.edit, pcwstr(&w)) };
        self.syncing.set(false);
    }

    fn handle(&self, msg: u32, wp: WPARAM, _lp: LPARAM) -> Option<LRESULT> {
        let owner = self.owner.upgrade();
        match msg {
            WM_COMMAND => {
                let (id, code) = (loword(wp.0), u32::from(hiword(wp.0)));
                let owner = owner?;
                match (id, code) {
                    (ID_EDIT, EN_CHANGE) if !self.syncing.get() => owner.composer_changed(),
                    (ID_PASTE, BN_CLICKED) => owner.send_composer(false),
                    (ID_SEND, BN_CLICKED) => owner.send_composer(true),
                    (ID_CLOSE, BN_CLICKED) => owner.close_composer(),
                    _ => return None,
                }
                Some(LRESULT(0))
            }
            WM_APP_SEND => {
                owner?.send_composer(wp.0 != 0);
                Some(LRESULT(0))
            }
            WM_APP_CLOSE => {
                owner?.close_composer();
                Some(LRESULT(0))
            }
            WM_APP_KEY => {
                let used = owner?.composer_field_key(&input::shortcut_key(wp, _lp));
                Some(LRESULT(isize::from(used)))
            }
            WM_ACTIVATE => {
                if let Some(owner) = owner {
                    owner.refresh_active(u32::from(loword(wp.0)) == WA_INACTIVE);
                }
                None
            }
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                // SAFETY: painting our own client area with our brush.
                unsafe {
                    let _ = GetClientRect(self.hwnd, &mut rect);
                    let hdc = HDC(wp.0 as _);
                    FillRect(hdc, &rect, self.bar_brush.get());
                    let top_line = RECT {
                        left: rect.left,
                        top: rect.top,
                        right: rect.right,
                        bottom: rect.top + 1,
                    };
                    FillRect(hdc, &top_line, self.border_brush.get());
                }
                Some(LRESULT(1))
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let c = colors(self.dark.get());
                let hdc = HDC(wp.0 as _);
                let is_edit = msg == WM_CTLCOLOREDIT;
                // SAFETY: colouring our own control DCs.
                unsafe {
                    SetTextColor(hdc, c.text);
                    SetBkColor(hdc, if is_edit { c.field } else { c.bar });
                }
                let brush = if is_edit {
                    self.field_brush.get()
                } else {
                    self.bar_brush.get()
                };
                Some(LRESULT(brush.0 as isize))
            }
            _ => None,
        }
    }
}

impl Drop for ComposerBar {
    fn drop(&mut self) {
        // SAFETY: deleting GDI objects owned by this bar.
        unsafe {
            for font in [
                self.editor_font.get(),
                self.ui_font.get(),
                self.icon_font.get(),
            ] {
                if !font.is_invalid() {
                    let _ = DeleteObject(font.into());
                }
            }
            for brush in [
                self.bar_brush.get(),
                self.field_brush.get(),
                self.border_brush.get(),
            ] {
                if !brush.is_invalid() {
                    let _ = DeleteObject(brush.into());
                }
            }
        }
    }
}

fn icon_family() -> PCWSTR {
    if super::frame::is_windows_11() {
        w!("Segoe Fluent Icons")
    } else {
        w!("Segoe MDL2 Assets")
    }
}

unsafe extern "system" fn edit_subclass(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    bar: usize,
) -> LRESULT {
    // SAFETY: `bar` is the popup's HWND passed to SetWindowSubclass; posting to it is safe.
    unsafe {
        let bar = HWND(bar as _);
        let ctrl = GetKeyState(i32::from(VK_CONTROL.0)) < 0;
        let alt = GetKeyState(i32::from(VK_MENU.0)) < 0;
        let shift = GetKeyState(i32::from(VK_SHIFT.0)) < 0;
        match msg {
            WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 && ctrl && !alt && !shift => {
                let _ = PostMessageW(Some(bar), WM_APP_SEND, WPARAM(1), LPARAM(0));
                return LRESULT(0);
            }
            WM_SYSKEYDOWN | WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 && alt && !ctrl && !shift => {
                let _ = PostMessageW(Some(bar), WM_APP_SEND, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
                let _ = PostMessageW(Some(bar), WM_APP_CLOSE, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN
                if SendMessageW(bar, WM_APP_KEY, Some(wp), Some(lp)).0 != 0 =>
            {
                let _ = input::take_chars(hwnd);
                return LRESULT(0);
            }
            WM_CHAR if wp.0 == 0x1B => return LRESULT(0),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA is 0 or Rc<ComposerBar> leaked in `create`, released on WM_NCDESTROY.
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ComposerBar;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        Rc::increment_strong_count(ptr);
        let bar = Rc::from_raw(ptr);
        bar.handle(msg, wp, lp)
            .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}
