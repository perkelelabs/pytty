//! A modal Win32 dialog that asks for one name (Rename Space).

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DeleteObject, FW_NORMAL,
    HBRUSH, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::SystemServices::{SS_LEFT, SS_NOPREFIX};
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, EM_SETSEL};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::util::{log, pcwstr, wide};
use crate::geometry::Scale;

const CLASS: PCWSTR = w!("PyTTYNameDialog");
const ID_NAME: i32 = 100;
/// The client area in DIPs.
const SIZE_DIP: (f32, f32) = (360.0, 128.0);

pub struct Question<'a> {
    pub title: &'a str,
    /// The line above the field.
    pub help: &'a str,
    pub name: &'a str,
    /// Shows in the empty field.
    pub placeholder: &'a str,
    /// The label of the button that accepts the name.
    pub accept: &'a str,
}

#[derive(Default)]
struct State {
    edit: Cell<HWND>,
    done: Cell<bool>,
    name: RefCell<Option<String>>,
}

/// The name without spaces around it (it can be empty), or `None` when the user cancelled.
/// Runs a message loop of its own: hold no borrow across it.
pub fn ask(owner: HWND, hinstance: HINSTANCE, question: &Question<'_>) -> Option<String> {
    let state = State::default();
    // SAFETY: windows and a font of our own on the UI thread. `state` and the strings outlive
    // the dialog, which is gone (or has no pointer to `state`) before this function returns.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(16 as _), // COLOR_3DFACE + 1
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Fails after the first time, when the class is there.
        RegisterClassW(&class);

        let dpi = GetDpiForWindow(owner);
        let scale = Scale::from_dpi(dpi);
        let px = |dip: f32| scale.px(dip).round() as i32;
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let mut frame = RECT {
            right: px(SIZE_DIP.0),
            bottom: px(SIZE_DIP.1),
            ..Default::default()
        };
        let _ = AdjustWindowRectExForDpi(&mut frame, style, false, WS_EX_DLGMODALFRAME, dpi);
        let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
        let mut over = RECT::default();
        let _ = GetWindowRect(owner, &mut over);
        let at = POINT {
            x: (over.left + over.right - width) / 2,
            y: (over.top + over.bottom - height) / 2,
        };
        let title = wide(question.title);
        let dialog = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            CLASS,
            pcwstr(&title),
            style,
            at.x,
            at.y,
            width,
            height,
            Some(owner),
            None,
            Some(hinstance),
            None,
        );
        let dialog = match dialog {
            Ok(dialog) => dialog,
            Err(err) => {
                log!("name dialog failed: {err}");
                return None;
            }
        };
        SetWindowLongPtrW(dialog, GWLP_USERDATA, &raw const state as isize);

        let font = CreateFontW(
            -px(14.0),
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
            w!("Segoe UI"),
        );
        let control = |class: PCWSTR,
                       text: &str,
                       ex_style: WINDOW_EX_STYLE,
                       style: u32,
                       (x, y, w, h): (f32, f32, f32, f32),
                       id: i32| {
            let text = wide(text);
            let control = CreateWindowExW(
                ex_style,
                class,
                pcwstr(&text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(x),
                px(y),
                px(w),
                px(h),
                Some(dialog),
                Some(HMENU(id as usize as _)),
                Some(hinstance),
                None,
            )
            .unwrap_or_default();
            SendMessageW(
                control,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(0)),
            );
            control
        };
        let none = WINDOW_EX_STYLE(0);
        control(
            w!("STATIC"),
            question.help,
            none,
            SS_LEFT.0 | SS_NOPREFIX.0,
            (16.0, 14.0, 328.0, 20.0),
            0,
        );
        let edit = control(
            w!("EDIT"),
            question.name,
            WS_EX_CLIENTEDGE,
            WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
            (16.0, 40.0, 328.0, 28.0),
            ID_NAME,
        );
        let placeholder = wide(question.placeholder);
        SendMessageW(
            edit,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(placeholder.as_ptr() as isize)),
        );
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        control(
            w!("BUTTON"),
            question.accept,
            none,
            WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
            (144.0, 84.0, 96.0, 30.0),
            IDOK.0,
        );
        control(
            w!("BUTTON"),
            "Cancel",
            none,
            WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
            (248.0, 84.0, 96.0, 30.0),
            IDCANCEL.0,
        );
        state.edit.set(edit);

        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(dialog, SW_SHOW);
        let _ = SetFocus(Some(edit));

        // The key of the shortcut that opened the dialog can still be down: its repeats are
        // no text.
        let mut fresh_key = false;
        let mut msg = MSG::default();
        while !state.done.get() {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                // The app quits: its own message loop must see that too.
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
            if msg.message == WM_KEYDOWN {
                fresh_key |= msg.lParam.0 & (1 << 30) == 0;
                if !fresh_key {
                    continue;
                }
            }
            if !IsDialogMessageW(dialog, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // The owner first: else Windows activates another app.
        let _ = EnableWindow(owner, true);
        if IsWindow(Some(dialog)).as_bool() {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, 0);
            let _ = DestroyWindow(dialog);
        }
        let _ = DeleteObject(font.into());
    }
    state.name.take()
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` is null or points to the `State` in the frame of `ask`.
    unsafe {
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        let Some(state) = state.as_ref() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_COMMAND => {
                // Enter and Escape come here too (`IsDialogMessageW`).
                match MESSAGEBOX_RESULT((wp.0 & 0xFFFF) as i32) {
                    IDOK => {
                        let edit = state.edit.get();
                        let mut text = vec![0u16; GetWindowTextLengthW(edit).max(0) as usize + 1];
                        let len = GetWindowTextW(edit, &mut text).max(0) as usize;
                        let text = String::from_utf16_lossy(&text[..len]);
                        *state.name.borrow_mut() = Some(text.trim().to_owned());
                        state.done.set(true);
                    }
                    IDCANCEL => state.done.set(true),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                state.done.set(true);
                LRESULT(0)
            }
            // The owner closed, and this window with it.
            WM_DESTROY => {
                state.done.set(true);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
