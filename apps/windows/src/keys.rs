//! Platform-neutral key events produced by `win::input` from WM_KEYDOWN + WM_CHAR, plus the
//! frontend's action bindings.
//!
//! STOPGAP: actions and keybindings belong to `kukka-core`; phase 2 hands [`KeyEvent`]s to the
//! core's binding table and encoder and drops [`default_binding`].

use crate::layout::{Axis, Direction};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Windows key.
    pub logo: bool,
}

impl Mods {
    pub const NONE: Self = Self { shift: false, ctrl: false, alt: false, logo: false };
    pub const CTRL_SHIFT: Self = Self { shift: true, ctrl: true, alt: false, logo: false };
    pub const ALT_SHIFT: Self = Self { shift: true, ctrl: false, alt: true, logo: false };
    pub const CTRL: Self = Self { shift: false, ctrl: true, alt: false, logo: false };
    pub const ALT: Self = Self { shift: false, ctrl: false, alt: true, logo: false };
    pub const CTRL_ALT: Self = Self { shift: false, ctrl: true, alt: true, logo: false };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NamedKey {
    Enter,
    Tab,
    Backspace,
    Escape,
    Space,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    /// F1..=F24
    F(u8),
    ContextMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Named(NamedKey),
    /// Unshifted character of the key in the active layout, lowercased ('a', '1', '-').
    Char(char),
    /// No better mapping: raw virtual-key code.
    Vk(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Mods,
    /// AltGr was held: `text` came from the AltGr layer and Ctrl+Alt are not shortcuts.
    pub altgr: bool,
    /// Text the key produced (after dead-key composition); empty for non-text keys.
    pub text: String,
    /// Hardware scan code (with 0xE000 for extended keys) for kitty-protocol physical keys.
    pub scan_code: u16,
    pub repeat: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    NewWindow,
    ClosePane,
    NextTab,
    PrevTab,
    SelectTab(usize),
    Split(Axis),
    /// Split along the longer side of the focused pane.
    SplitAuto,
    FocusPane(Direction),
    Copy,
    Paste,
    ToggleFullscreen,
}

/// Windows Terminal compatible defaults.
pub fn default_binding(ev: &KeyEvent) -> Option<Action> {
    if ev.altgr {
        return None;
    }
    let m = ev.mods;
    Some(match (m, ev.key) {
        (Mods::CTRL_SHIFT, Key::Char('t')) => Action::NewTab,
        (Mods::CTRL_SHIFT, Key::Char('n')) => Action::NewWindow,
        (Mods::CTRL_SHIFT, Key::Char('w')) => Action::ClosePane,
        (Mods::CTRL_SHIFT, Key::Char('c')) => Action::Copy,
        (Mods::CTRL_SHIFT, Key::Char('v')) => Action::Paste,
        (Mods::CTRL, Key::Named(NamedKey::Tab)) => Action::NextTab,
        (Mods::CTRL_SHIFT, Key::Named(NamedKey::Tab)) => Action::PrevTab,
        (Mods::CTRL_ALT, Key::Char(c @ '1'..='9')) => Action::SelectTab(c as usize - '1' as usize),
        (Mods::ALT_SHIFT, Key::Char('+' | '=')) => Action::Split(Axis::Row),
        (Mods::ALT_SHIFT, Key::Char('-')) => Action::Split(Axis::Column),
        (Mods::ALT_SHIFT, Key::Char('d')) => Action::SplitAuto,
        (Mods::ALT, Key::Named(NamedKey::Left)) => Action::FocusPane(Direction::Left),
        (Mods::ALT, Key::Named(NamedKey::Right)) => Action::FocusPane(Direction::Right),
        (Mods::ALT, Key::Named(NamedKey::Up)) => Action::FocusPane(Direction::Up),
        (Mods::ALT, Key::Named(NamedKey::Down)) => Action::FocusPane(Direction::Down),
        (Mods::NONE, Key::Named(NamedKey::F(11))) => Action::ToggleFullscreen,
        (Mods::ALT, Key::Named(NamedKey::Enter)) => Action::ToggleFullscreen,
        _ => return None,
    })
}

/// Human-readable chord, e.g. `ctrl+shift+t`, for status text and logs.
pub fn describe(ev: &KeyEvent) -> String {
    let mut s = String::new();
    for (on, name) in [
        (ev.mods.ctrl, "ctrl+"),
        (ev.mods.alt, "alt+"),
        (ev.mods.shift, "shift+"),
        (ev.mods.logo, "win+"),
        (ev.altgr, "altgr+"),
    ] {
        if on {
            s.push_str(name);
        }
    }
    match ev.key {
        Key::Named(NamedKey::F(n)) => s.push_str(&format!("f{n}")),
        Key::Named(k) => s.push_str(&format!("{k:?}").to_lowercase()),
        Key::Char(c) => s.push(c),
        Key::Vk(vk) => s.push_str(&format!("vk{vk:#04x}")),
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(mods: Mods, key: Key) -> KeyEvent {
        KeyEvent { key, mods, altgr: false, text: String::new(), scan_code: 0, repeat: false }
    }

    #[test]
    fn bindings() {
        assert_eq!(default_binding(&ev(Mods::CTRL_SHIFT, Key::Char('t'))), Some(Action::NewTab));
        assert_eq!(default_binding(&ev(Mods::CTRL_ALT, Key::Char('3'))), Some(Action::SelectTab(2)));
        assert_eq!(default_binding(&ev(Mods::CTRL, Key::Char('t'))), None);
    }

    #[test]
    fn altgr_never_triggers_shortcuts() {
        let mut e = ev(Mods::CTRL_ALT, Key::Char('2'));
        e.altgr = true;
        e.text = "@".into();
        assert_eq!(default_binding(&e), None);
    }

    #[test]
    fn describe_chord() {
        assert_eq!(describe(&ev(Mods::CTRL_SHIFT, Key::Char('t'))), "ctrl+shift+t");
        assert_eq!(describe(&ev(Mods::NONE, Key::Named(NamedKey::F(11)))), "f11");
    }
}
