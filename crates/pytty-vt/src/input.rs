//! Platform-neutral keyboard and mouse input, as frontends report it.

use bitflags::bitflags;
use libghostty_vt::{key, mouse};

use crate::keycode::KeyCode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

bitflags! {
    /// Modifier state. The `*_RIGHT` bits mark the right-hand key of a held modifier; they
    /// only mean something together with the base bit, and not every platform reports them.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Mods: u16 {
        const SHIFT = 1 << 0;
        const CTRL = 1 << 1;
        /// Option on macOS.
        const ALT = 1 << 2;
        /// Command on macOS, the Windows key elsewhere.
        const SUPER = 1 << 3;
        const CAPS_LOCK = 1 << 4;
        const NUM_LOCK = 1 << 5;
        const SHIFT_RIGHT = 1 << 6;
        const CTRL_RIGHT = 1 << 7;
        const ALT_RIGHT = 1 << 8;
        const SUPER_RIGHT = 1 << 9;
    }
}

impl Mods {
    /// Shift, Ctrl, Alt and Super only: what keybindings match on.
    pub fn binding_mods(self) -> Self {
        self & (Self::SHIFT | Self::CTRL | Self::ALT | Self::SUPER)
    }
}

impl KeyCode {
    /// Whether the key only changes the modifier state ([`Mods`]) and types nothing.
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            Self::ShiftLeft
                | Self::ShiftRight
                | Self::ControlLeft
                | Self::ControlRight
                | Self::AltLeft
                | Self::AltRight
                | Self::MetaLeft
                | Self::MetaRight
                | Self::CapsLock
                | Self::NumLock
                | Self::Fn
        )
    }
}

impl From<Mods> for key::Mods {
    fn from(mods: Mods) -> Self {
        const MAP: [(Mods, key::Mods); 10] = [
            (Mods::SHIFT, key::Mods::SHIFT),
            (Mods::CTRL, key::Mods::CTRL),
            (Mods::ALT, key::Mods::ALT),
            (Mods::SUPER, key::Mods::SUPER),
            (Mods::CAPS_LOCK, key::Mods::CAPS_LOCK),
            (Mods::NUM_LOCK, key::Mods::NUM_LOCK),
            (Mods::SHIFT_RIGHT, key::Mods::SHIFT_SIDE),
            (Mods::CTRL_RIGHT, key::Mods::CTRL_SIDE),
            (Mods::ALT_RIGHT, key::Mods::ALT_SIDE),
            (Mods::SUPER_RIGHT, key::Mods::SUPER_SIDE),
        ];
        MAP.iter()
            .filter(|(ours, _)| mods.contains(*ours))
            .fold(key::Mods::empty(), |acc, (_, theirs)| acc | *theirs)
    }
}

/// One keyboard event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent {
    pub action: KeyAction,
    /// The physical key.
    pub code: KeyCode,
    pub mods: Mods,
    /// Modifiers the keyboard layout used up to produce `text` (Shift for "A", Option for
    /// "å" on macOS); the encoder does not report them again.
    pub consumed_mods: Mods,
    /// Text the key produces in the current layout before Ctrl/Alt transformations. Never
    /// a control character or a platform function-key code.
    pub text: Option<String>,
    /// What the key produces with no modifiers in the current layout: the logical key
    /// used by the kitty keyboard protocol and by keybindings.
    pub unshifted: Option<char>,
    /// Part of an IME composition (pre-edit); usually encodes to nothing.
    pub composing: bool,
}

impl KeyEvent {
    /// A key press with no text, e.g. for arrows or function keys.
    pub fn press(code: KeyCode, mods: Mods) -> Self {
        Self {
            code,
            mods,
            ..Self::default()
        }
    }

    /// A key press typing `text` (unshifted character taken from `text`).
    pub fn text(code: KeyCode, mods: Mods, text: &str) -> Self {
        Self {
            code,
            mods,
            text: Some(text.to_owned()),
            unshifted: text
                .chars()
                .next()
                .map(|c| c.to_lowercase().next().unwrap_or(c)),
            ..Self::default()
        }
    }
}

impl From<KeyAction> for key::Action {
    fn from(action: KeyAction) -> Self {
        match action {
            KeyAction::Press => Self::Press,
            KeyAction::Repeat => Self::Repeat,
            KeyAction::Release => Self::Release,
        }
    }
}

/// How the Option key behaves on macOS: as Alt (sends ESC-prefixed keys) or as a
/// composing key that types special characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OptionAsAlt {
    #[default]
    None,
    Both,
    Left,
    Right,
}

impl From<OptionAsAlt> for key::OptionAsAlt {
    fn from(value: OptionAsAlt) -> Self {
        match value {
            OptionAsAlt::None => Self::False,
            OptionAsAlt::Both => Self::True,
            OptionAsAlt::Left => Self::Left,
            OptionAsAlt::Right => Self::Right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    Back,
    Forward,
}

/// One mouse event. Positions are in surface pixels from the top-left corner of the
/// terminal surface (padding included).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent {
    pub action: MouseAction,
    /// `None` for motion without a button held.
    pub button: Option<MouseButton>,
    pub mods: Mods,
    pub x: f32,
    pub y: f32,
}

impl From<MouseAction> for mouse::Action {
    fn from(action: MouseAction) -> Self {
        match action {
            MouseAction::Press => Self::Press,
            MouseAction::Release => Self::Release,
            MouseAction::Motion => Self::Motion,
        }
    }
}

impl From<MouseButton> for mouse::Button {
    fn from(button: MouseButton) -> Self {
        match button {
            MouseButton::Left => Self::Left,
            MouseButton::Middle => Self::Middle,
            MouseButton::Right => Self::Right,
            MouseButton::WheelUp => Self::Four,
            MouseButton::WheelDown => Self::Five,
            MouseButton::WheelLeft => Self::Six,
            MouseButton::WheelRight => Self::Seven,
            MouseButton::Back => Self::Eight,
            MouseButton::Forward => Self::Nine,
        }
    }
}
