//! The find bar: a Windows Terminal style search box at the top right of a pane, built from
//! real Win32 controls (Edit with cue banner, push-like toggle buttons, a count label), so IME,
//! clipboard, undo and screen readers work as everywhere else.
//!
//! Terminal windows are `WS_EX_NOREDIRECTIONBITMAP` (DirectComposition only), so GDI child
//! controls inside them would not be visible. The bar is therefore a small owned popup window
//! that follows its pane; the owner keeps its active look while the bar has focus (see
//! `Window::refresh_active`). `crate::find_layout` decides its place, its controls and the area
//! of the pane that it covers (ADR 0003).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUNDSMALL, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DeleteObject, FW_NORMAL, FillRect, HBRUSH, HDC, HFONT, InvalidateRect, OUT_DEFAULT_PRECIS,
    RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SetBkColor, SetTextColor,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::SystemServices::{SS_CENTER, SS_CENTERIMAGE};
use windows::Win32::UI::Accessibility::{CLSID_AccPropServices, IAccPropServices, PROPID_ACC_NAME};
use windows::Win32::UI::Controls::{BST_CHECKED, EM_SETCUEBANNER, EM_SETSEL, SetWindowTheme};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_ESCAPE, VK_F3, VK_RETURN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::input;
use super::util::{hiword, loword, pcwstr, wide};
use super::window::Window;
use crate::find_layout::{self, Control, SEE_THROUGH_ALPHA};
use crate::geometry::Rect;

pub const CLASS_NAME: PCWSTR = w!("PyTTYFindBar");

const ID_EDIT: u16 = 1;
const ID_REGEX: u16 = 2;
const ID_CASE: u16 = 3;
const ID_COUNT: u16 = 4;
const ID_PREV: u16 = 5;
const ID_NEXT: u16 = 6;
const ID_CLOSE: u16 = 7;
/// The control of each id, for `find_layout`.
const CONTROLS: [(u16, Control); 7] = [
    (ID_EDIT, Control::Field),
    (ID_REGEX, Control::Regex),
    (ID_CASE, Control::Case),
    (ID_COUNT, Control::Count),
    (ID_PREV, Control::Previous),
    (ID_NEXT, Control::Next),
    (ID_CLOSE, Control::Close),
];
/// Enter / Shift+Enter / F3 in the edit field (wParam 1 = towards older output).
const WM_APP_STEP: u32 = WM_APP + 10;
const WM_APP_CLOSE: u32 = WM_APP + 11;
/// Another key down in the edit field (wParam, lParam of the key): 1 when the window used it.
const WM_APP_KEY: u32 = WM_APP + 12;

/// Segoe Fluent Icons / MDL2 glyphs.
const GLYPH_UP: &str = "\u{E70E}";
const GLYPH_DOWN: &str = "\u{E70D}";
const GLYPH_CLOSE: &str = "\u{E711}";

/// What the bar asks of its window.
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
}

struct Colors {
    bar: COLORREF,
    field: COLORREF,
    text: COLORREF,
    dim: COLORREF,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

fn colors(dark: bool) -> Colors {
    if dark {
        Colors {
            bar: rgb(0x2C, 0x2C, 0x2C),
            field: rgb(0x1F, 0x1F, 0x1F),
            text: rgb(0xFF, 0xFF, 0xFF),
            dim: rgb(0xC5, 0xC5, 0xC5),
        }
    } else {
        Colors {
            bar: rgb(0xF9, 0xF9, 0xF9),
            field: rgb(0xFF, 0xFF, 0xFF),
            text: rgb(0x1A, 0x1A, 0x1A),
            dim: rgb(0x5C, 0x5C, 0x5C),
        }
    }
}

pub struct FindBar {
    hwnd: HWND,
    edit: HWND,
    regex: HWND,
    case: HWND,
    count: HWND,
    owner: Weak<Window>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    text_font: Cell<HFONT>,
    icon_font: Cell<HFONT>,
    bar_brush: Cell<HBRUSH>,
    field_brush: Cell<HBRUSH>,
    /// Count label text, kept to skip redundant updates.
    count_text: RefCell<String>,
    /// Translucent: the selected match is under the bar.
    see_through: Cell<bool>,
}

impl FindBar {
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
                w!("Find"),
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
            let toggle = (BS_AUTOCHECKBOX | BS_PUSHLIKE) as u32;
            let edit = child(w!("EDIT"), "", ES_AUTOHSCROLL as u32, ID_EDIT)?;
            let regex = child(w!("BUTTON"), ".*", toggle, ID_REGEX)?;
            let case = child(w!("BUTTON"), "Aa", toggle, ID_CASE)?;
            let count = child(w!("STATIC"), "", SS_CENTER.0 | SS_CENTERIMAGE.0, ID_COUNT)?;
            let prev = child(w!("BUTTON"), GLYPH_UP, BS_PUSHBUTTON as u32, ID_PREV)?;
            let next = child(w!("BUTTON"), GLYPH_DOWN, BS_PUSHBUTTON as u32, ID_NEXT)?;
            let close = child(w!("BUTTON"), GLYPH_CLOSE, BS_PUSHBUTTON as u32, ID_CLOSE)?;
            let cue = wide("Find");
            SendMessageW(
                edit,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
            set_accessible_names(&[
                (edit, "Find"),
                (regex, "Regular expression"),
                (case, "Match case"),
                (prev, "Previous match (Shift+Enter)"),
                (next, "Next match (Enter)"),
                (close, "Close find (Esc)"),
            ]);
            let _ = SetWindowSubclass(edit, Some(edit_subclass), 1, hwnd.0 as usize);

            let bar = Rc::new(Self {
                hwnd,
                edit,
                regex,
                case,
                count,
                owner: Rc::downgrade(owner),
                dark: Cell::new(!dark),
                dpi: Cell::new(0),
                text_font: Cell::new(HFONT::default()),
                icon_font: Cell::new(HFONT::default()),
                bar_brush: Cell::new(HBRUSH::default()),
                field_brush: Cell::new(HBRUSH::default()),
                count_text: RefCell::new(String::new()),
                see_through: Cell::new(false),
            });
            // The popup holds a strong reference; released in WM_NCDESTROY.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(bar.clone()) as isize);
            let rounded: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUNDSMALL;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&rounded as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            bar.set_style(dark, dpi);
            Ok(bar)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Theme and DPI: colours, control themes and fonts (`place` lays out the controls).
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
                // The same control themes Explorer and the common file dialog use in dark mode.
                let (edit_theme, button_theme) = if dark {
                    (w!("DarkMode_CFD"), w!("DarkMode_Explorer"))
                } else {
                    (w!("CFD"), w!("Explorer"))
                };
                let _ = SetWindowTheme(self.edit, edit_theme, PCWSTR::null());
                for id in [ID_REGEX, ID_CASE, ID_PREV, ID_NEXT, ID_CLOSE] {
                    let _ = SetWindowTheme(self.control(id), button_theme, PCWSTR::null());
                }
                let c = colors(dark);
                for (cell, color) in [(&self.bar_brush, c.bar), (&self.field_brush, c.field)] {
                    let old = cell.replace(CreateSolidBrush(color));
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
            }
            if self.dpi.replace(dpi) != dpi {
                let font = |family: PCWSTR, dip: f32| {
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
                        0,
                        family,
                    )
                };
                for (cell, new) in [
                    (&self.text_font, font(w!("Segoe UI"), 14.0)),
                    (&self.icon_font, font(icon_family(), 12.0)),
                ] {
                    let old = cell.replace(new);
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
                let text = self.text_font.get();
                let icons = self.icon_font.get();
                for (id, font) in [
                    (ID_EDIT, text),
                    (ID_REGEX, text),
                    (ID_CASE, text),
                    (ID_COUNT, text),
                    (ID_PREV, icons),
                    (ID_NEXT, icons),
                    (ID_CLOSE, icons),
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

    /// Show over the top right corner of `pane` (client area of the owner, physical pixels)
    /// with the controls that fit there. Returns what the bar covers of the pane, in pixels
    /// from its top left corner (`pytty_core::SearchCover`).
    pub fn place(&self, owner: HWND, pane: Rect) -> (u32, u32) {
        let layout = find_layout::layout(pane, self.dpi.get());
        let mut origin = windows::Win32::Foundation::POINT {
            x: layout.bar.x as i32,
            y: layout.bar.y as i32,
        };
        // SAFETY: coordinate conversion and positioning of our own windows.
        unsafe {
            for (id, control) in CONTROLS {
                let hwnd = self.control(id);
                match layout.controls.iter().find(|(c, _)| *c == control) {
                    Some((_, at)) => {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            at.x as i32,
                            at.y as i32,
                            at.w as i32,
                            at.h as i32,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                    None => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(owner, &mut origin);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                origin.x,
                origin.y,
                layout.bar.w as i32,
                layout.bar.h as i32,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
        }
        layout.cover
    }

    /// Translucent while the selected match is under the bar (ADR 0003). The bar is a
    /// layered window only meanwhile, so that it keeps its normal look when it is opaque.
    pub fn set_see_through(&self, see_through: bool) {
        if self.see_through.replace(see_through) == see_through {
            return;
        }
        let layered = WS_EX_LAYERED.0 as isize;
        // SAFETY: the extended style and the layered attributes of our own popup.
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            if see_through {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style | layered);
                let _ = SetLayeredWindowAttributes(
                    self.hwnd,
                    COLORREF(0),
                    SEE_THROUGH_ALPHA,
                    LWA_ALPHA,
                );
            } else {
                // Without the layered style the window is opaque again; it must draw again.
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style & !layered);
                let _ = RedrawWindow(
                    Some(self.hwnd),
                    None,
                    None,
                    RDW_ERASE | RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
                );
            }
        }
    }

    pub fn hide(&self) {
        // SAFETY: hiding our own window.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// Focus the field and select its text (Ctrl+Shift+F again re-selects for a new search).
    pub fn focus(&self) {
        // SAFETY: focus and selection on our own controls.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.edit));
            SendMessageW(self.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }

    pub fn query(&self) -> Query {
        // SAFETY: reading our own controls' state.
        unsafe {
            let len = GetWindowTextLengthW(self.edit).max(0) as usize;
            let mut buf = vec![0u16; len + 1];
            let n = GetWindowTextW(self.edit, &mut buf).max(0) as usize;
            let checked =
                |h: HWND| SendMessageW(h, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize;
            Query {
                pattern: String::from_utf16_lossy(&buf[..n]),
                regex: checked(self.regex),
                case_sensitive: checked(self.case),
            }
        }
    }

    /// Replace the field's text (scripts); the change notification runs the search.
    pub fn set_text(&self, text: &str) {
        let w = wide(text);
        // SAFETY: our own control.
        let _ = unsafe { SetWindowTextW(self.edit, pcwstr(&w)) };
    }

    pub fn set_count(&self, text: &str) {
        if *self.count_text.borrow() == text {
            return;
        }
        *self.count_text.borrow_mut() = text.to_owned();
        let w = wide(text);
        // SAFETY: our own control.
        let _ = unsafe { SetWindowTextW(self.count, pcwstr(&w)) };
    }

    fn handle(&self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let owner = self.owner.upgrade();
        match msg {
            WM_COMMAND => {
                let (id, code) = (loword(wp.0), u32::from(hiword(wp.0)));
                let owner = owner?;
                match (id, code) {
                    (ID_EDIT, EN_CHANGE) => owner.find_changed(),
                    (ID_REGEX | ID_CASE, BN_CLICKED) => owner.find_changed(),
                    (ID_PREV, BN_CLICKED) => owner.find_step(false),
                    (ID_NEXT, BN_CLICKED) => owner.find_step(true),
                    (ID_CLOSE, BN_CLICKED) => owner.close_find(),
                    _ => return None,
                }
                Some(LRESULT(0))
            }
            WM_APP_STEP => {
                owner?.find_step(wp.0 == 1);
                Some(LRESULT(0))
            }
            WM_APP_CLOSE => {
                owner?.close_find();
                Some(LRESULT(0))
            }
            WM_APP_KEY => {
                let used = owner?.find_field_key(&input::shortcut_key(wp, lp));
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
                    FillRect(HDC(wp.0 as _), &rect, self.bar_brush.get());
                }
                Some(LRESULT(1))
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let c = colors(self.dark.get());
                let hdc = HDC(wp.0 as _);
                let is_edit = msg == WM_CTLCOLOREDIT;
                // SAFETY: colouring the control's DC as the message asks.
                unsafe {
                    SetTextColor(
                        hdc,
                        if HWND(lp.0 as _) == self.count {
                            c.dim
                        } else {
                            c.text
                        },
                    );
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

impl Drop for FindBar {
    fn drop(&mut self) {
        // SAFETY: deleting the GDI objects this bar created.
        unsafe {
            for font in [self.text_font.get(), self.icon_font.get()] {
                if !font.is_invalid() {
                    let _ = DeleteObject(font.into());
                }
            }
            for brush in [self.bar_brush.get(), self.field_brush.get()] {
                if !brush.is_invalid() {
                    let _ = DeleteObject(brush.into());
                }
            }
        }
    }
}

/// Name the controls for screen readers: the icon buttons' text is a private-use glyph, so
/// attach a name through MSAA dynamic annotation (UI Automation honours it for Win32 controls).
/// The Settings window names its search fields and its result buttons with it.
pub(super) fn set_accessible_names(names: &[(HWND, &str)]) {
    if names.is_empty() {
        return;
    }
    // SAFETY: annotation calls on our own controls.
    unsafe {
        let Ok(props) = prop_services() else {
            return;
        };
        for (control, name) in names {
            let name = wide(name);
            let _ = props.SetHwndPropStr(
                *control,
                OBJID_CLIENT.0 as u32,
                CHILDID_SELF,
                PROPID_ACC_NAME,
                pcwstr(&name),
            );
        }
    }
}

/// Removes the names of [`set_accessible_names`] from controls that go: the documentation
/// does not say that a destroyed window loses them, and a new control can get its handle.
pub(super) fn clear_accessible_names(controls: &[HWND]) {
    if controls.is_empty() {
        return;
    }
    // SAFETY: annotation calls on our own controls.
    unsafe {
        let Ok(props) = prop_services() else {
            return;
        };
        for control in controls {
            let _ = props.ClearHwndProps(
                *control,
                OBJID_CLIENT.0 as u32,
                CHILDID_SELF,
                &[PROPID_ACC_NAME],
            );
        }
    }
}

/// The annotation service of MSAA (in-proc COM; the UI thread has COM).
fn prop_services() -> windows::core::Result<IAccPropServices> {
    // SAFETY: in-proc COM activation.
    unsafe { CoCreateInstance(&CLSID_AccPropServices, None, CLSCTX_INPROC_SERVER) }
}

fn icon_family() -> PCWSTR {
    if super::frame::is_windows_11() {
        w!("Segoe Fluent Icons")
    } else {
        w!("Segoe MDL2 Assets")
    }
}

/// Enter, Shift+Enter, F3 and Escape in the edit field (the Edit control would just beep),
/// and the `find` shortcut, which the window gets.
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
        let shift = GetKeyState(i32::from(VK_SHIFT.0)) < 0;
        match msg {
            WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 || wp.0 as u16 == VK_F3.0 => {
                let _ = PostMessageW(
                    Some(bar),
                    WM_APP_STEP,
                    WPARAM(usize::from(!shift)),
                    LPARAM(0),
                );
                return LRESULT(0);
            }
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
                let _ = PostMessageW(Some(bar), WM_APP_CLOSE, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN
                if SendMessageW(bar, WM_APP_KEY, Some(wp), Some(lp)).0 != 0 =>
            {
                // The field must not type the character of the key (Ctrl+Shift+F: U+0006).
                let _ = input::take_chars(hwnd);
                return LRESULT(0);
            }
            WM_CHAR if wp.0 == 0x0D || wp.0 == 0x1B => return LRESULT(0),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA is 0 or the Rc<FindBar> leaked in `create`, released once in
    // WM_NCDESTROY.
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const FindBar;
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
