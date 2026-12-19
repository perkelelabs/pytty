//! Keyboard glue: GDK key events -> `pytty_core::KeyEvent`, core shortcuts -> GTK
//! accelerator strings for display (menus), and key presses -> core shortcuts for the
//! shortcut editor. Matching shortcuts is the core's job
//! (`Workspace::key` / `lookup_key`); GTK never gets accelerators of its own.

use gtk::gdk;
use gtk::prelude::*;
use pytty_core::action::Key;
use pytty_core::{KeyAction, KeyChord, KeyCode, KeyEvent, Mods};

pub fn mods(state: gdk::ModifierType) -> Mods {
    use gdk::ModifierType as M;
    [
        (M::SHIFT_MASK, Mods::SHIFT),
        (M::CONTROL_MASK, Mods::CTRL),
        (M::ALT_MASK, Mods::ALT),
        (M::SUPER_MASK, Mods::SUPER),
        (M::LOCK_MASK, Mods::CAPS_LOCK),
    ]
    .into_iter()
    .filter(|(gdk, _)| state.contains(*gdk))
    .fold(Mods::empty(), |acc, (_, m)| acc | m)
}

/// The key event without `text`; the caller fills it in after the input method had its say.
pub fn key_event(event: &gdk::KeyEvent, action: KeyAction) -> KeyEvent {
    let keycode = event.keycode();
    let unshifted = event
        .display()
        .and_then(|d| d.translate_key(keycode, gdk::ModifierType::empty(), event.layout() as i32))
        .and_then(|(keyval, ..)| keyval.to_unicode())
        .filter(|c| !c.is_control());
    KeyEvent {
        action,
        code: KeyCode::from_xkb(keycode),
        mods: mods(event.modifier_state()),
        consumed_mods: mods(event.consumed_modifiers()),
        text: None,
        unshifted,
        composing: false,
    }
}

/// What the key types in the current layout before Ctrl/Alt, if it types anything.
pub fn typed_text(keyval: gdk::Key) -> Option<String> {
    keyval
        .to_unicode()
        .filter(|c| !c.is_control())
        .map(String::from)
}

/// GTK accelerator syntax for a core shortcut, e.g. `<Control><Shift>t`.
pub fn accel(chord: &KeyChord) -> Option<String> {
    let mut out = String::new();
    for (m, name) in [
        (Mods::CTRL, "<Control>"),
        (Mods::ALT, "<Alt>"),
        (Mods::SHIFT, "<Shift>"),
        (Mods::SUPER, "<Super>"),
    ] {
        if chord.mods.contains(m) {
            out.push_str(name);
        }
    }
    out.push_str(&keyval(chord)?.name()?);
    Some(out)
}

/// The GDK keyval of a core shortcut's key.
pub fn keyval(chord: &KeyChord) -> Option<gdk::Key> {
    match chord.key {
        Key::Char(c) => {
            // SAFETY: any u32 is a valid keyval; gdk_unicode_to_keyval returns one for every char.
            Some(unsafe { gtk::glib::translate::from_glib(gdk::unicode_to_keyval(c as u32)) })
        }
        Key::Code(code) => gdk::Key::from_name(keyval_name(code.w3c())?),
    }
}

/// The shortcut that a key press makes, for recording a new shortcut (`None` for a
/// modifier key alone, see `KeyChord::from_key_event`).
pub fn chord(event: &gdk::KeyEvent) -> Option<KeyChord> {
    KeyChord::from_key_event(&key_event(event, KeyAction::Press))
}

/// A core shortcut (`ctrl+grave`) in the XDG shortcuts format the GlobalShortcuts portal
/// takes as a preferred trigger (`CTRL+grave`).
pub fn xdg_trigger(shortcut: &str) -> Option<String> {
    let chord: KeyChord = shortcut.parse().ok()?;
    let mut out = String::new();
    for (m, name) in [
        (Mods::CTRL, "CTRL+"),
        (Mods::ALT, "ALT+"),
        (Mods::SHIFT, "SHIFT+"),
        (Mods::SUPER, "LOGO+"),
    ] {
        if chord.mods.contains(m) {
            out.push_str(name);
        }
    }
    let plain = KeyChord {
        mods: Mods::empty(),
        key: chord.key,
    };
    out.push_str(&accel(&plain)?);
    Some(out)
}

/// GDK keyval name for a W3C `KeyboardEvent.code` of a named (non-character) key.
fn keyval_name(w3c: &str) -> Option<&str> {
    Some(match w3c {
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "Tab" | "Escape" | "Delete" | "Insert" | "Home" | "End" => w3c,
        f if f.starts_with('F') && f[1..].parse::<u8>().is_ok() => f,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_key_maps_to_section_accel() {
        let chord: KeyChord = "section".parse().unwrap();
        assert_eq!(accel(&chord).as_deref(), Some("section"));
    }
}
