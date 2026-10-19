//! Pure parts of Win32 keyboard translation (unit-tested on every host): modifier state to
//! core [`Mods`], AltGr detection, and which modifiers the layout consumed to produce text.

use kukka_core::Mods;

/// Physical modifier keys as `GetKeyState` reports them for the current message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModState {
    pub lshift: bool,
    pub rshift: bool,
    pub lctrl: bool,
    pub rctrl: bool,
    pub lalt: bool,
    pub ralt: bool,
    pub lwin: bool,
    pub rwin: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

impl ModState {
    /// Windows reports AltGr as LeftCtrl + RightAlt (the Ctrl is synthesized). Treat that
    /// pair as AltGr: neither Ctrl nor Alt reach the terminal or the shortcut table.
    pub fn altgr(&self) -> bool {
        self.ralt && self.lctrl
    }

    pub fn mods(&self) -> Mods {
        let altgr = self.altgr();
        let ctrl = if altgr {
            self.rctrl
        } else {
            self.lctrl || self.rctrl
        };
        let alt = if altgr {
            self.lalt
        } else {
            self.lalt || self.ralt
        };
        let mut m = Mods::empty();
        let mut set = |on: bool, flag: Mods| {
            if on {
                m |= flag;
            }
        };
        set(self.lshift || self.rshift, Mods::SHIFT);
        set(ctrl, Mods::CTRL);
        set(alt, Mods::ALT);
        set(self.lwin || self.rwin, Mods::SUPER);
        set(self.caps_lock, Mods::CAPS_LOCK);
        set(self.num_lock, Mods::NUM_LOCK);
        // Right-side bits only when that side alone holds the modifier.
        set(self.rshift && !self.lshift, Mods::SHIFT_RIGHT);
        // Under AltGr the left Ctrl is synthetic, so a held right Ctrl is the only one.
        set(
            ctrl && self.rctrl && (!self.lctrl || altgr),
            Mods::CTRL_RIGHT,
        );
        set(alt && self.ralt && !self.lalt && !altgr, Mods::ALT_RIGHT);
        set(self.rwin && !self.lwin, Mods::SUPER_RIGHT);
        m
    }

    /// Whether the text was produced with Ctrl/Alt transformations that must be undone
    /// (the core wants the text "before Ctrl/Alt").
    pub fn needs_plain_text(&self) -> bool {
        !self.altgr() && (self.lctrl || self.rctrl || self.lalt || self.ralt)
    }
}

/// Modifiers the layout used up to produce `text`: Shift when it changed the character
/// (`A` vs `a`, `!` vs `1`), and Caps Lock likewise for letters.
pub fn consumed_mods(mods: Mods, text: Option<&str>, unshifted: Option<char>) -> Mods {
    let Some(text) = text else {
        return Mods::empty();
    };
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return mods & Mods::SHIFT;
    };
    if Some(c) == unshifted {
        return Mods::empty();
    }
    mods & (Mods::SHIFT | Mods::CAPS_LOCK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altgr_drops_ctrl_and_alt() {
        let s = ModState {
            lctrl: true,
            ralt: true,
            ..Default::default()
        };
        assert!(s.altgr());
        assert_eq!(s.mods(), Mods::empty());
        assert!(!s.needs_plain_text());
    }

    #[test]
    fn altgr_with_extra_right_ctrl() {
        let s = ModState {
            lctrl: true,
            ralt: true,
            rctrl: true,
            ..Default::default()
        };
        assert_eq!(s.mods(), Mods::CTRL | Mods::CTRL_RIGHT);
    }

    #[test]
    fn plain_modifiers() {
        let s = ModState {
            lctrl: true,
            rshift: true,
            ..Default::default()
        };
        assert_eq!(s.mods(), Mods::CTRL | Mods::SHIFT | Mods::SHIFT_RIGHT);
        assert!(s.needs_plain_text());
        let alt = ModState {
            ralt: true,
            ..Default::default()
        };
        assert_eq!(alt.mods(), Mods::ALT | Mods::ALT_RIGHT);
    }

    #[test]
    fn consumed() {
        assert_eq!(
            consumed_mods(Mods::SHIFT, Some("A"), Some('a')),
            Mods::SHIFT
        );
        assert_eq!(
            consumed_mods(Mods::SHIFT | Mods::CTRL, Some("!"), Some('1')),
            Mods::SHIFT
        );
        assert_eq!(
            consumed_mods(Mods::CTRL, Some("a"), Some('a')),
            Mods::empty()
        );
        assert_eq!(consumed_mods(Mods::SHIFT, None, None), Mods::empty());
    }
}
