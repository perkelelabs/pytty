//! `hotkey.shortcut` (core `KeyChord` syntax) to `RegisterHotKey` modifiers and virtual key.

use pytty_core::action::Key;
use pytty_core::{KeyChord, KeyCode, Mods};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MAPVK_VSC_TO_VK_EX, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    MapVirtualKeyW, VkKeyScanW,
};

/// Scan code of the key left of `1` (`` ` `` on US, `§` on Finnish/Swedish). `grave` names
/// this physical key, the conventional dropdown-terminal key, whatever the layout types there.
const SCAN_GRAVE: u16 = 0x29;

pub fn to_win32(shortcut: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let chord: KeyChord = shortcut.parse().ok()?;
    let mut mods = HOT_KEY_MODIFIERS(0);
    for (flag, win) in [
        (Mods::CTRL, MOD_CONTROL),
        (Mods::ALT, MOD_ALT),
        (Mods::SHIFT, MOD_SHIFT),
        (Mods::SUPER, MOD_WIN),
    ] {
        if chord.mods.contains(flag) {
            mods |= win;
        }
    }
    let vk = match chord.key {
        Key::Char('`') => vk_for_scan(SCAN_GRAVE)?,
        Key::Char(c) => {
            let mut units = [0u16; 2];
            let unit = *c.encode_utf16(&mut units).first()?;
            // SAFETY: pure layout query. Low byte: virtual key; -1: not on this layout.
            let scan = unsafe { VkKeyScanW(unit) };
            if scan == -1 {
                return None;
            }
            u32::from(scan as u16 & 0xFF)
        }
        Key::Code(code) => vk_for_scan(scan_code_of(code)?)?,
    };
    Some((mods, vk))
}

/// The scan code `KeyCode::from_windows_scancode` maps to `code`.
fn scan_code_of(code: KeyCode) -> Option<u16> {
    (1..0x80u16)
        .chain(0xE001..0xE080)
        .find(|&s| KeyCode::from_windows_scancode(s) == code)
}

fn vk_for_scan(scan: u16) -> Option<u32> {
    // SAFETY: pure layout query.
    let vk = unsafe { MapVirtualKeyW(u32::from(scan), MAPVK_VSC_TO_VK_EX) };
    (vk != 0).then_some(vk)
}
