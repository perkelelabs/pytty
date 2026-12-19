//! The modes that a program sets one time, as a value and as escape sequences. The app
//! reports them to the pty daemon, and after a crash of the app (no snapshot) the next app
//! gives them to a new terminal.

use libghostty_vt::terminal::Mode;

use crate::Vt;

/// The DEC modes of [`Modes`]: a program can set each one time, and a new terminal cannot
/// know it. The order is the order of the sets in [`Modes::to_sequences`]. The mouse modes
/// of one group share one state in the engine and the last set wins, as when a program sets
/// several of them (1000, 1002, 1003; the encodings 1015, then 1006).
///
/// Not in the list: 12 (cursor blinking), because each repaint sets it again. 2026
/// (synchronized output), because programs set it around each paint, which would make more
/// reports, and a restored "on" holds the rendering until the hold times out. 2027
/// (grapheme clusters), because pytty sets it from its configuration.
const REPORTED: [Mode; 17] = [
    Mode::DECCKM,
    Mode::WRAPAROUND,
    Mode::CURSOR_VISIBLE,
    Mode::KEYPAD_KEYS,
    Mode::X10_MOUSE,
    Mode::NORMAL_MOUSE,
    Mode::BUTTON_MOUSE,
    Mode::ANY_MOUSE,
    Mode::UTF8_MOUSE,
    Mode::URXVT_MOUSE,
    Mode::SGR_MOUSE,
    Mode::SGR_PIXELS_MOUSE,
    Mode::FOCUS_EVENT,
    Mode::ALT_SCROLL,
    Mode::BRACKETED_PASTE,
    Mode::COLOR_SCHEME_REPORT,
    Mode::IN_BAND_RESIZE,
];

/// The modes of a terminal that a program sets one time ([`Vt::modes`]): the alternate
/// screen, the DEC modes of [`REPORTED`] and the kitty keyboard flags of the active screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modes {
    alt_screen: bool,
    /// Bit `i` is mode `REPORTED[i]`.
    dec: u32,
    kitty_flags: u8,
}

impl Modes {
    /// Escape sequences that give a new terminal these modes ([`Vt::apply_modes`]).
    pub fn to_sequences(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.alt_screen {
            out.extend_from_slice(b"\x1b[?1049h");
        }
        // Every mode explicitly, so a new terminal needs no table of defaults. The resets
        // first: a reset of one mouse mode turns off the state of its whole group.
        for set in [false, true] {
            for (i, mode) in REPORTED.into_iter().enumerate() {
                if (self.dec >> i) & 1 == u32::from(set) {
                    let end = if set { 'h' } else { 'l' };
                    out.extend_from_slice(format!("\x1b[?{}{end}", mode.value()).as_bytes());
                }
            }
        }
        // After the screen switch: each screen has its own flags.
        out.extend_from_slice(format!("\x1b[={};1u", self.kitty_flags).as_bytes());
        out
    }
}

impl Vt {
    /// The modes that a program set, to report them when they change.
    pub fn modes(&self) -> Modes {
        let mut dec = 0;
        for (i, mode) in REPORTED.into_iter().enumerate() {
            if self.mode(mode) {
                dec |= 1 << i;
            }
        }
        Modes {
            alt_screen: self.alt_screen(),
            dec,
            kitty_flags: self.term.kitty_keyboard_flags().map_or(0, |f| f.bits()),
        }
    }

    /// Give a new terminal the modes of [`Modes::to_sequences`]. They are not output of the
    /// program, so they make no line times and no events, and triggers do not see them.
    /// When mode 2048 is set, the engine puts a size report in [`Vt::take_replies`].
    pub fn apply_modes(&mut self, sequences: &[u8]) {
        self.term.vt_write(sequences);
    }
}
