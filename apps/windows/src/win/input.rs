//! Keyboard and mouse translation into `pytty_core` input events.
//!
//! Keys: on `WM_KEYDOWN`/`WM_SYSKEYDOWN` we look ahead (PeekMessage) for the `WM_CHAR`s that
//! `TranslateMessage` queued for the same key and fold them into one [`KeyEvent`] carrying the
//! physical key (scan code), modifiers and text (the approach winit and Alacritty use). Dead
//! keys produce `WM_DEADCHAR` and no event; the composed character arrives with the next key.
//! The core wants text "before Ctrl/Alt", so for Ctrl/Alt chords the text is recomputed with
//! `ToUnicode` on a keyboard state without Ctrl/Alt (flag 0x4: leaves dead-key state alone).
//! Text that arrives without a key (emoji panel, `SendInput` unicode, VK_PACKET) comes through
//! `WM_CHAR`/`WM_UNICHAR` and is pasted as plain text by the window.

use pytty_core::{KeyAction, KeyCode, KeyEvent, Mods};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardState, MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, ToUnicode,
    VIRTUAL_KEY, VK_CAPITAL, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU,
    VK_NUMLOCK, VK_PACKET, VK_PROCESSKEY, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, SPI_GETWHEELSCROLLLINES,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_CHAR, WM_DEADCHAR, WM_KEYFIRST,
    WM_KEYLAST, WM_SYSCHAR, WM_SYSDEADCHAR,
};

use crate::keymap::{ModState, consumed_mods};

fn down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: plain state query for the message being processed.
    unsafe { GetKeyState(i32::from(vk.0)) < 0 }
}

fn toggled(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: as above; the low bit is the toggle state.
    unsafe { GetKeyState(i32::from(vk.0)) & 1 != 0 }
}

pub fn mod_state() -> ModState {
    ModState {
        lshift: down(VK_LSHIFT),
        rshift: down(VK_RSHIFT),
        lctrl: down(VK_LCONTROL),
        rctrl: down(VK_RCONTROL),
        lalt: down(VK_LMENU),
        ralt: down(VK_RMENU),
        lwin: down(VK_LWIN),
        rwin: down(VK_RWIN),
        caps_lock: toggled(VK_CAPITAL),
        num_lock: toggled(VK_NUMLOCK),
    }
}

/// Physical key from the message's scan code (`0xE0`-prefixed when extended). Synthesized
/// input may carry no scan code; derive it from the virtual key then.
fn key_code(vk: VIRTUAL_KEY, lp: LPARAM) -> KeyCode {
    let flags = lp.0 as u32;
    let mut scan = ((flags >> 16) & 0xFF) as u16;
    if flags & (1 << 24) != 0 {
        scan |= 0xE000;
    }
    if scan & 0xFF == 0 {
        // SAFETY: pure translation query; returns 0xE0xx for extended keys.
        scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC_EX) } as u16;
    }
    KeyCode::from_windows_scancode(scan)
}

/// What the key types with no modifiers in the active layout (the logical key).
fn unshifted(vk: VIRTUAL_KEY) -> Option<char> {
    // SAFETY: pure translation query. Bit 31 marks a dead key; the low word is the character.
    let mapped = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_CHAR) } & 0xFFFF;
    char::from_u32(mapped)
        .filter(|c| mapped != 0 && !c.is_control())
        .map(|c| c.to_lowercase().next().unwrap_or(c))
}

/// The key's text with Ctrl and Alt released but Shift/Caps kept (Ctrl+Shift+T types "T").
fn text_without_ctrl_alt(vk: VIRTUAL_KEY, lp: LPARAM) -> Option<String> {
    let mut state = [0u8; 256];
    // SAFETY: out-buffer of the required size.
    unsafe { GetKeyboardState(&mut state) }.ok()?;
    for k in [
        VK_CONTROL,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_MENU,
        VK_LMENU,
        VK_RMENU,
    ] {
        state[usize::from(k.0)] = 0;
    }
    let scan = ((lp.0 as u32) >> 16) & 0xFF;
    let mut buf = [0u16; 8];
    // SAFETY: valid state and buffer; flag 0x4 keeps the kernel's dead-key state untouched.
    let n = unsafe { ToUnicode(u32::from(vk.0), scan, Some(&state), &mut buf, 0x4) };
    if n <= 0 {
        return None;
    }
    let text: String = char::decode_utf16(buf[..n as usize].iter().copied())
        .filter_map(Result::ok)
        .filter(|c| !c.is_control())
        .collect();
    (!text.is_empty()).then_some(text)
}

/// Result of folding a key-down with the characters it produced.
pub enum KeyDown {
    Event(KeyEvent),
    /// A dead key was pressed; its composed result arrives with the next key.
    Dead,
    /// Not ours (IME processing, VK_PACKET text injection).
    Ignore,
}

/// Removes from the queue of `hwnd` the characters that `TranslateMessage` queued for the
/// key being handled: their UTF-16 units, and whether one was a dead key.
pub fn take_chars(hwnd: HWND) -> (Vec<u16>, bool) {
    let mut units: Vec<u16> = Vec::new();
    let mut dead = false;
    let mut msg = MSG::default();
    // SAFETY: peeking/removing messages from our own thread's queue.
    unsafe {
        while PeekMessageW(&mut msg, Some(hwnd), WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE).as_bool() {
            match msg.message {
                WM_CHAR | WM_SYSCHAR => units.push(msg.wParam.0 as u16),
                WM_DEADCHAR | WM_SYSDEADCHAR => dead = true,
                _ => break,
            }
            let _ = PeekMessageW(&mut msg, Some(hwnd), msg.message, msg.message, PM_REMOVE);
        }
    }
    (units, dead)
}

/// The key of a `WM_KEYDOWN` without its text, enough to look up a shortcut. Unlike
/// [`key_down`] it leaves the queued characters to the control that gets the key.
pub fn shortcut_key(wp: WPARAM, lp: LPARAM) -> KeyEvent {
    let repeat = (lp.0 as u32) & (1 << 30) != 0;
    KeyEvent {
        action: if repeat {
            KeyAction::Repeat
        } else {
            KeyAction::Press
        },
        ..key_up(wp, lp)
    }
}

pub fn key_down(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> KeyDown {
    let vk = VIRTUAL_KEY(wp.0 as u16);
    if vk == VK_PROCESSKEY || vk == VK_PACKET {
        return KeyDown::Ignore;
    }
    let repeat = (lp.0 as u32) & (1 << 30) != 0;
    let (units, dead) = take_chars(hwnd);
    if dead && units.is_empty() {
        return KeyDown::Dead;
    }

    let state = mod_state();
    let mods = state.mods();
    let typed: String = char::decode_utf16(units)
        .filter_map(Result::ok)
        .filter(|c| !c.is_control())
        .collect();
    let text = if state.needs_plain_text() {
        text_without_ctrl_alt(vk, lp)
    } else {
        (!typed.is_empty()).then_some(typed)
    };
    let unshifted = unshifted(vk);
    KeyDown::Event(KeyEvent {
        action: if repeat {
            KeyAction::Repeat
        } else {
            KeyAction::Press
        },
        code: key_code(vk, lp),
        mods,
        consumed_mods: consumed_mods(mods, text.as_deref(), unshifted),
        text,
        unshifted,
        composing: false,
    })
}

pub fn key_up(wp: WPARAM, lp: LPARAM) -> KeyEvent {
    let vk = VIRTUAL_KEY(wp.0 as u16);
    KeyEvent {
        action: KeyAction::Release,
        code: key_code(vk, lp),
        mods: mod_state().mods(),
        unshifted: unshifted(vk),
        ..KeyEvent::default()
    }
}

/// Modifiers for mouse events.
pub fn mouse_mods() -> Mods {
    mod_state().mods() & (Mods::SHIFT | Mods::CTRL | Mods::ALT | Mods::SUPER)
}

/// Joins UTF-16 surrogate pairs arriving as separate `WM_CHAR`s.
#[derive(Default)]
pub struct CharAssembler {
    high: Option<u16>,
}

impl CharAssembler {
    pub fn push(&mut self, unit: u16) -> Option<char> {
        match unit {
            0xD800..=0xDBFF => {
                self.high = Some(unit);
                None
            }
            0xDC00..=0xDFFF => {
                let high = self.high.take()?;
                char::decode_utf16([high, unit]).next()?.ok()
            }
            _ => {
                self.high = None;
                char::from_u32(u32::from(unit)).filter(|c| !c.is_control())
            }
        }
    }
}

/// Lines per wheel notch from the user's mouse settings (`WHEEL_PAGESCROLL` means a page).
pub fn wheel_lines_per_notch(page_rows: u16) -> f64 {
    let mut value: u32 = 3;
    // SAFETY: the out-pointer is a valid u32 as SPI_GETWHEELSCROLLLINES requires.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&mut value as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    match (ok.is_ok(), value) {
        (false, _) => 3.0,
        (true, u32::MAX) => f64::from(page_rows.max(1)),
        (true, v) => f64::from(v),
    }
}

/// Converts horizontal wheel deltas (120 per notch) into whole notches, carrying the
/// remainder so slow touchpad swipes still register.
#[derive(Default)]
pub struct WheelAccumulator {
    horizontal: f32,
}

impl WheelAccumulator {
    pub fn horizontal(&mut self, delta: i16) -> i32 {
        let add = f32::from(delta) / 120.0;
        // A direction change discards the leftover from the other direction.
        if self.horizontal.signum() != add.signum() {
            self.horizontal = 0.0;
        }
        self.horizontal += add;
        let whole = self.horizontal.trunc();
        self.horizontal -= whole;
        whole as i32
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}
