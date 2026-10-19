//! Keyboard and mouse translation.
//!
//! Keys: on `WM_KEYDOWN`/`WM_SYSKEYDOWN` we look ahead (PeekMessage) for the `WM_CHAR`s that
//! `TranslateMessage` queued for the same key and fold them into one [`KeyEvent`] carrying both
//! the key identity and its text (the approach winit and Alacritty use). Dead keys produce
//! `WM_DEADCHAR` and no event; the composed character arrives with the next key. AltGr is
//! reported by Windows as LeftCtrl+RightAlt, so it is detected and those modifiers dropped.
//! Text that arrives without a key (emoji panel, `SendInput` unicode, VK_PACKET) comes through
//! `WM_CHAR`/`WM_UNICHAR` and is delivered as plain text.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW, VIRTUAL_KEY, VK_APPS, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE,
    VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F24, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_MENU, VK_NEXT, VK_NUMLOCK, VK_PACKET, VK_PRIOR, VK_PROCESSKEY, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_CHAR, WM_DEADCHAR, WM_KEYFIRST, WM_KEYLAST,
    WM_SYSCHAR, WM_SYSDEADCHAR,
};

use crate::keys::{Key, KeyEvent, Mods, NamedKey};

fn down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: plain state query for the current message.
    unsafe { GetKeyState(i32::from(vk.0)) < 0 }
}

/// Modifier state as of the message being processed, and whether AltGr is held.
pub fn mods_now() -> (Mods, bool) {
    let (lctrl, rctrl) = (down(VK_LCONTROL), down(VK_RCONTROL));
    let (lalt, ralt) = (down(VK_LMENU), down(VK_RMENU));
    let altgr = ralt && lctrl;
    let mods = Mods {
        shift: down(VK_LSHIFT) || down(VK_RSHIFT),
        ctrl: if altgr { rctrl } else { lctrl || rctrl },
        alt: if altgr { lalt } else { lalt || ralt },
        logo: down(VK_LWIN) || down(VK_RWIN),
    };
    (mods, altgr)
}

fn is_modifier(vk: VIRTUAL_KEY) -> bool {
    matches!(
        vk,
        VK_SHIFT
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_CONTROL
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_MENU
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
            | VK_CAPITAL
            | VK_NUMLOCK
            | VK_SCROLL
    )
}

fn named(vk: VIRTUAL_KEY) -> Option<NamedKey> {
    Some(match vk {
        VK_RETURN => NamedKey::Enter,
        VK_TAB => NamedKey::Tab,
        VK_BACK => NamedKey::Backspace,
        VK_ESCAPE => NamedKey::Escape,
        VK_SPACE => NamedKey::Space,
        VK_INSERT => NamedKey::Insert,
        VK_DELETE => NamedKey::Delete,
        VK_HOME => NamedKey::Home,
        VK_END => NamedKey::End,
        VK_PRIOR => NamedKey::PageUp,
        VK_NEXT => NamedKey::PageDown,
        VK_UP => NamedKey::Up,
        VK_DOWN => NamedKey::Down,
        VK_LEFT => NamedKey::Left,
        VK_RIGHT => NamedKey::Right,
        VK_APPS => NamedKey::ContextMenu,
        v if (VK_F1.0..=VK_F24.0).contains(&v.0) => NamedKey::F((v.0 - VK_F1.0 + 1) as u8),
        _ => return None,
    })
}

/// Layout-aware identity of a key: its unshifted character, so bindings like `ctrl+shift+t`
/// follow the active keyboard layout the way Windows Terminal's do.
fn key_for(vk: VIRTUAL_KEY) -> Key {
    if let Some(named) = named(vk) {
        return Key::Named(named);
    }
    // SAFETY: pure translation query. Bit 31 marks a dead key; the low word is the character.
    let mapped = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_CHAR) } & 0xFFFF;
    match char::from_u32(mapped) {
        Some(c) if mapped != 0 => Key::Char(c.to_lowercase().next().unwrap_or(c)),
        _ => Key::Vk(vk.0),
    }
}

/// Result of folding a key-down with the characters it produced.
pub enum KeyDown {
    Event(KeyEvent),
    /// A dead key was pressed; its composed result arrives with the next key.
    Dead,
    /// Not ours to handle (IME processing, bare modifiers, VK_PACKET).
    Ignore,
}

pub fn key_down(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> KeyDown {
    let vk = VIRTUAL_KEY(wp.0 as u16);
    if vk == VK_PROCESSKEY || vk == VK_PACKET || is_modifier(vk) {
        return KeyDown::Ignore;
    }
    let flags = lp.0 as u32;
    let mut scan_code = ((flags >> 16) & 0xFF) as u16;
    if flags & (1 << 24) != 0 {
        scan_code |= 0xE000;
    }
    let repeat = flags & (1 << 30) != 0;

    let mut text = String::new();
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
    if dead && units.is_empty() {
        return KeyDown::Dead;
    }
    // Control characters (Ctrl+letter, Enter, Tab, Backspace, Escape) are not text: the
    // terminal's key encoder derives them from key + modifiers.
    text.extend(char::decode_utf16(units).filter_map(Result::ok).filter(|c| !c.is_control()));

    let (mods, altgr) = mods_now();
    KeyDown::Event(KeyEvent { key: key_for(vk), mods, altgr, text, scan_code, repeat })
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

/// Converts wheel deltas (120 per notch; precision touchpads send smaller steps) into whole
/// lines/columns, carrying the remainder so slow touchpad scrolling still moves.
#[derive(Default)]
pub struct WheelAccumulator {
    vertical: f32,
    horizontal: f32,
}

impl WheelAccumulator {
    pub fn vertical(&mut self, delta: i16) -> i32 {
        take_whole(&mut self.vertical, f32::from(delta) / 120.0 * wheel_setting(SPI_GETWHEELSCROLLLINES))
    }

    pub fn horizontal(&mut self, delta: i16) -> i32 {
        take_whole(&mut self.horizontal, f32::from(delta) / 120.0 * wheel_setting(SPI_GETWHEELSCROLLCHARS))
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

fn take_whole(acc: &mut f32, add: f32) -> i32 {
    // A direction change discards the leftover from the other direction.
    if acc.signum() != add.signum() {
        *acc = 0.0;
    }
    *acc += add;
    let whole = acc.trunc();
    *acc -= whole;
    whole as i32
}

fn wheel_setting(action: windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_ACTION) -> f32 {
    let mut value: u32 = 3;
    // SAFETY: the out-pointer is a valid u32 as both settings require.
    let ok = unsafe {
        SystemParametersInfoW(action, 0, Some((&mut value as *mut u32).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
    // WHEEL_PAGESCROLL (u32::MAX) means "one page"; treat as a large line count for now.
    match (ok.is_ok(), value) {
        (false, _) => 3.0,
        (true, u32::MAX) => 25.0,
        (true, v) => v as f32,
    }
}
