//! Modal Win32 dialog to add or edit a send-to-terminal keybinding (global or per-profile).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kukka_core::{KeyChord, Platform, SendBinding, SendBindingInfo, SendKind, SendScope, Shortcut};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject, HBRUSH, HFONT};
use windows::Win32::System::SystemServices::{SS_LEFT, SS_NOPREFIX};
use windows::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON,
    CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CBN_SELCHANGE, CBS_DROPDOWNLIST, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, EN_CHANGE, ES_AUTOHSCROLL, GWLP_USERDATA,
    GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HMENU, IDC_ARROW,
    IsDialogMessageW, LoadCursorW, MSG, RegisterClassW, SW_SHOW, SendMessageW, SetWindowLongPtrW,
    SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE,
    WM_COMMAND, WM_KEYDOWN, WM_SETFONT, WM_SYSKEYDOWN, WNDCLASSW, WS_CAPTION, WS_CHILD,
    WS_DLGFRAME, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use super::util::{pcwstr, wide};

const CLASS: PCWSTR = w!("KukkaSendBindingDialog");

const ID_RECORD: u16 = 101;
const ID_KIND: u16 = 102;
const ID_VALUE: u16 = 103;
const ID_PRIMARY: u16 = 104;
const ID_PREVIEW: u16 = 105;
const ID_OK: u16 = 106;
const ID_CANCEL: u16 = 107;

/// What the user saved in the dialog.
#[derive(Clone, Debug)]
pub enum EditedSendBinding {
    Send {
        shortcut: Shortcut,
        binding: SendBinding,
    },
    ProfileUnbind {
        chord: KeyChord,
    },
}

struct State {
    is_profile: bool,
    recorded: RefCell<Option<Shortcut>>,
    recording: Cell<bool>,
    record_btn: Cell<HWND>,
    kind_combo: Cell<HWND>,
    value_edit: Cell<HWND>,
    primary_check: Cell<HWND>,
    preview_label: Cell<HWND>,
    ok_btn: Cell<HWND>,
    result: RefCell<Option<EditedSendBinding>>,
    done: Cell<bool>,
}

impl State {
    fn selected_kind_index(&self) -> usize {
        // SAFETY: our own combo box.
        let idx = unsafe { SendMessageW(self.kind_combo.get(), CB_GETCURSEL, None, None) }.0;
        if idx < 0 { 0 } else { idx as usize }
    }

    fn value_text(&self) -> String {
        let hwnd = self.value_edit.get();
        // SAFETY: our own edit control.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n as usize])
    }

    fn primary_checked(&self) -> bool {
        // SAFETY: our own checkbox.
        let state = unsafe { SendMessageW(self.primary_check.get(), BM_GETCHECK, None, None) }.0;
        state == BST_CHECKED.0 as isize
    }

    fn update_ui(&self) {
        let selected = self.selected_kind_index();
        let is_unbind = self.is_profile && selected == 3;
        // SAFETY: our own controls.
        unsafe {
            let _ = EnableWindow(self.value_edit.get(), !is_unbind);
            let _ = EnableWindow(self.primary_check.get(), !is_unbind);
        }
        let has_shortcut = self.recorded.borrow().is_some();
        let (preview, valid) = if is_unbind {
            (
                "Disables the global/default binding in this profile.".to_owned(),
                has_shortcut,
            )
        } else {
            let kind = SendKind::ALL
                .get(selected)
                .copied()
                .unwrap_or(SendKind::Escape);
            let text = self.value_text();
            let scope = if self.primary_checked() {
                SendScope::PrimaryScreen
            } else {
                SendScope::Always
            };
            match SendBinding::new(kind, text.as_str(), scope) {
                Ok(b) => (format!("Bytes: {}", b.hex_preview()), has_shortcut),
                Err(err) => {
                    let msg = if text.is_empty() {
                        "Enter a value to preview bytes.".to_owned()
                    } else {
                        err.to_string()
                    };
                    (msg, false)
                }
            }
        };
        let preview_w = wide(&preview);
        // SAFETY: our own controls.
        unsafe {
            let _ = SetWindowTextW(self.preview_label.get(), pcwstr(&preview_w));
            let _ = EnableWindow(self.ok_btn.get(), valid);
        }
    }

    fn shortcut_button_label(&self) -> String {
        if self.recording.get() {
            return "Press a key combination\u{2026}".to_owned();
        }
        match *self.recorded.borrow() {
            Some(Shortcut::Chord(c)) => c.label(Platform::Windows),
            Some(Shortcut::Sequence(s)) => s.label(Platform::Windows, None),
            None => "Click to record\u{2026}".to_owned(),
        }
    }

    fn refresh_record_button(&self) {
        let label = wide(&self.shortcut_button_label());
        // SAFETY: our own button.
        unsafe {
            let _ = SetWindowTextW(self.record_btn.get(), pcwstr(&label));
        }
    }

    fn accept(&self) -> bool {
        let Some(shortcut) = *self.recorded.borrow() else {
            return false;
        };
        let selected = self.selected_kind_index();
        if self.is_profile && selected == 3 {
            let Shortcut::Chord(chord) = shortcut else {
                return false;
            };
            *self.result.borrow_mut() = Some(EditedSendBinding::ProfileUnbind { chord });
            return true;
        }
        let kind = SendKind::ALL
            .get(selected)
            .copied()
            .unwrap_or(SendKind::Escape);
        let scope = if self.primary_checked() {
            SendScope::PrimaryScreen
        } else {
            SendScope::Always
        };
        let Ok(binding) = SendBinding::new(kind, self.value_text(), scope) else {
            return false;
        };
        *self.result.borrow_mut() = Some(EditedSendBinding::Send { shortcut, binding });
        true
    }
}

/// Show a modal Add/Edit Send Binding dialog. Returns `Some(EditedSendBinding)` on Save.
pub fn show(
    owner: HWND,
    hinstance: HINSTANCE,
    editing: Option<&SendBindingInfo>,
    is_profile: bool,
) -> Option<EditedSendBinding> {
    // SAFETY: standard Win32 class registration and modal window loop.
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(16 as _), // COLOR_3DFACE + 1
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = wide(if editing.is_some() {
            "Edit Send Binding"
        } else {
            "Add Send Binding"
        });
        let state = Rc::new(State {
            is_profile,
            recorded: RefCell::new(editing.map(|e| e.shortcut)),
            recording: Cell::new(false),
            record_btn: Cell::new(HWND::default()),
            kind_combo: Cell::new(HWND::default()),
            value_edit: Cell::new(HWND::default()),
            primary_check: Cell::new(HWND::default()),
            preview_label: Cell::new(HWND::default()),
            ok_btn: Cell::new(HWND::default()),
            result: RefCell::new(None),
            done: Cell::new(false),
        });

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            pcwstr(&title),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_DLGFRAME,
            200,
            200,
            420,
            290,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
        .ok()?;

        let ptr = Rc::into_raw(state.clone());
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
        let mk =
            |class: PCWSTR, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: u16| {
                let text_w = wide(text);
                let ctrl = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    pcwstr(&text_w),
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                    x,
                    y,
                    w,
                    h,
                    Some(hwnd),
                    Some(HMENU(usize::from(id) as _)),
                    Some(hinstance),
                    None,
                )
                .ok();
                if let Some(c) = ctrl {
                    SendMessageW(
                        c,
                        WM_SETFONT,
                        Some(WPARAM(font.0 as usize)),
                        Some(LPARAM(0)),
                    );
                }
                ctrl
            };

        let _ = mk(
            w!("STATIC"),
            "Shortcut:",
            SS_LEFT.0 | SS_NOPREFIX.0,
            16,
            18,
            90,
            22,
            0,
        );
        let rec = mk(
            w!("BUTTON"),
            &state.shortcut_button_label(),
            WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
            110,
            14,
            280,
            26,
            ID_RECORD,
        )?;
        state.record_btn.set(rec);

        let _ = mk(
            w!("STATIC"),
            "Action:",
            SS_LEFT.0 | SS_NOPREFIX.0,
            16,
            54,
            90,
            22,
            0,
        );
        let combo = mk(
            w!("COMBOBOX"),
            "",
            WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32,
            110,
            50,
            280,
            160,
            ID_KIND,
        )?;
        for kind in SendKind::ALL {
            let t = wide(kind.title());
            SendMessageW(combo, CB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
        }
        if is_profile {
            let t = wide("Unbind global/default");
            SendMessageW(combo, CB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
        }
        let initial_idx = match editing {
            Some(info) if is_profile && info.unbound => 3,
            Some(info) => match info.kind {
                SendKind::Escape => 0,
                SendKind::Text => 1,
                SendKind::Hex => 2,
            },
            None => 0,
        };
        SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(initial_idx)), None);
        state.kind_combo.set(combo);

        let _ = mk(
            w!("STATIC"),
            "Value:",
            SS_LEFT.0 | SS_NOPREFIX.0,
            16,
            90,
            90,
            22,
            0,
        );
        let val = mk(
            w!("EDIT"),
            editing.map_or("", |e| e.value.as_str()),
            WS_TABSTOP.0 | ES_AUTOHSCROLL as u32 | 0x0080_0000, // WS_BORDER
            110,
            86,
            280,
            24,
            ID_VALUE,
        )?;
        state.value_edit.set(val);

        let check = mk(
            w!("BUTTON"),
            "Only on primary screen",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            110,
            120,
            280,
            22,
            ID_PRIMARY,
        )?;
        let checked = if editing.is_some_and(|e| e.primary_only) {
            BST_CHECKED.0
        } else {
            BST_UNCHECKED.0
        };
        SendMessageW(check, BM_SETCHECK, Some(WPARAM(checked as usize)), None);
        state.primary_check.set(check);

        let preview = mk(
            w!("STATIC"),
            "",
            SS_LEFT.0 | SS_NOPREFIX.0,
            16,
            154,
            374,
            40,
            ID_PREVIEW,
        )?;
        state.preview_label.set(preview);

        let ok = mk(
            w!("BUTTON"),
            "Save",
            WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
            210,
            210,
            85,
            28,
            ID_OK,
        )?;
        state.ok_btn.set(ok);
        let _ = mk(
            w!("BUTTON"),
            "Cancel",
            WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
            305,
            210,
            85,
            28,
            ID_CANCEL,
        )?;

        state.update_ui();
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(rec));

        let mut msg = MSG::default();
        while !state.done.get() && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if state.recording.get() && (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN)
            {
                let event = super::input::shortcut_key(msg.wParam, msg.lParam);
                if event.code == kukka_core::KeyCode::Escape {
                    state.recording.set(false);
                    state.refresh_record_button();
                    continue;
                }
                if let Some(chord) = KeyChord::from_key_event(&event)
                    && !chord.blocks_typing()
                {
                    *state.recorded.borrow_mut() = Some(Shortcut::Chord(chord));
                    state.recording.set(false);
                    state.refresh_record_button();
                    state.update_ui();
                }
                continue;
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let _ = EnableWindow(owner, true);
        let _ = DestroyWindow(hwnd);
        let _ = Rc::from_raw(ptr);
        state.result.borrow().clone()
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` holds our `Rc<State>` while the dialog is live.
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let state = &*ptr;
        match msg {
            WM_COMMAND => {
                let id = (wp.0 & 0xffff) as u16;
                let code = ((wp.0 >> 16) & 0xffff) as u32;
                match (id, code) {
                    (ID_RECORD, BN_CLICKED) => {
                        state.recording.set(!state.recording.get());
                        state.refresh_record_button();
                    }
                    (ID_KIND, CBN_SELCHANGE) | (ID_VALUE, EN_CHANGE) | (ID_PRIMARY, BN_CLICKED) => {
                        state.update_ui();
                    }
                    (ID_OK, BN_CLICKED) => {
                        if state.accept() {
                            state.done.set(true);
                        }
                    }
                    (ID_CANCEL, BN_CLICKED) => {
                        state.done.set(true);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                state.done.set(true);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
