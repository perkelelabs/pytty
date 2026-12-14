//! Keyboard and mouse input.

use std::ffi::c_char;

use kukka_core::{
    KeyAction, KeyCode, KeyEvent, Mods, MouseAction, MouseButton, MouseEvent, MouseOutcome,
};

use crate::app::{KukkaApp, app, pane};
use crate::{c_string, log_err, read_str};

/// Modifier bits, shared by key and mouse events (same values as the core's `Mods`).
pub const KUKKA_MODS_SHIFT: u16 = 1 << 0;
pub const KUKKA_MODS_CTRL: u16 = 1 << 1;
/// Option.
pub const KUKKA_MODS_ALT: u16 = 1 << 2;
/// Command.
pub const KUKKA_MODS_SUPER: u16 = 1 << 3;
pub const KUKKA_MODS_CAPS_LOCK: u16 = 1 << 4;
pub const KUKKA_MODS_NUM_LOCK: u16 = 1 << 5;
/// Set together with the plain bit when the right-hand key is held.
pub const KUKKA_MODS_SHIFT_RIGHT: u16 = 1 << 6;
pub const KUKKA_MODS_CTRL_RIGHT: u16 = 1 << 7;
pub const KUKKA_MODS_ALT_RIGHT: u16 = 1 << 8;
pub const KUKKA_MODS_SUPER_RIGHT: u16 = 1 << 9;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaKeyAction {
    Press,
    Repeat,
    Release,
}

#[repr(C)]
pub struct KukkaKeyEvent {
    pub action: KukkaKeyAction,
    /// `NSEvent.keyCode` (the core maps it to a physical key).
    pub keycode: u16,
    pub mods: u16,
    /// Modifiers the layout used to produce `text`.
    pub consumed_mods: u16,
    /// What the key types (UTF-8, NUL-terminated), NULL for none. Never control characters.
    pub text: *const c_char,
    /// What the key types with no modifiers (Unicode scalar), 0 for none.
    pub unshifted: u32,
    /// IME composition in progress.
    pub composing: bool,
}

/// # Safety
/// `e.text` is NULL or a valid string.
unsafe fn key_event(e: &KukkaKeyEvent) -> KeyEvent {
    KeyEvent {
        action: match e.action {
            KukkaKeyAction::Press => KeyAction::Press,
            KukkaKeyAction::Repeat => KeyAction::Repeat,
            KukkaKeyAction::Release => KeyAction::Release,
        },
        code: KeyCode::from_macos(e.keycode),
        mods: Mods::from_bits_truncate(e.mods),
        consumed_mods: Mods::from_bits_truncate(e.consumed_mods),
        text: unsafe { read_str(e.text) }
            .filter(|t| !t.is_empty())
            .map(str::to_owned),
        unshifted: char::from_u32(e.unshifted).filter(|c| *c != '\0'),
        composing: e.composing,
    }
}

/// A key for `pane`: a bound shortcut performs its action, anything else is encoded for the
/// terminal. Returns whether the key was used.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `event` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_key(
    app: *mut KukkaApp,
    pane: u64,
    event: *const KukkaKeyEvent,
) -> bool {
    let app = unsafe { self::app(app) };
    let event = unsafe { key_event(&*event) };
    log_err("key", app.ws.key(self::pane(pane), &event)).unwrap_or(false)
}

/// Offer a repeat of a held key before the menu bar runs it as a shortcut. True: the key is
/// bound to an action that acts once per press (select a tab, a toggle; the core's
/// `Action::repeats`) and the core did what a held key does (the broadcast shortcut asks
/// for its chooser); swallow the event. False: let the menu or `kukka_app_key` have it.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `event` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_key_held(
    app: *mut KukkaApp,
    pane: u64,
    event: *const KukkaKeyEvent,
) -> bool {
    let app = unsafe { self::app(app) };
    let event = unsafe { key_event(&*event) };
    app.ws.key_held(self::pane(pane), &event)
}

/// Whether the key goes to `kukka_app_key` before the IME: it is bound to an action, it
/// starts a key sequence, or a key sequence waits for its second key
/// (`kukka_app_prefix_pending`).
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `event` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_key_is_bound(
    app: *mut KukkaApp,
    event: *const KukkaKeyEvent,
) -> bool {
    let app = unsafe { self::app(app) };
    let event = unsafe { key_event(&*event) };
    app.ws.key_is_bound(&event)
}

/// Like `kukka_app_key_is_bound`, scoped to `pane` so per-profile send bindings and
/// primary-screen scope are checked accurately.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `event` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_key_is_bound_in(
    app: *mut KukkaApp,
    pane: u64,
    event: *const KukkaKeyEvent,
) -> bool {
    let app = unsafe { self::app(app) };
    let event = unsafe { key_event(&*event) };
    app.ws.key_is_bound_in(self::pane(pane), &event)
}

/// Whether a key sequence (the prefix, or another first key of a sequence) waits for its
/// second key. While it waits, send each key press to `kukka_app_key` before the input
/// method and the menu bar, and show the indicator (`KUKKA_EVENT_KIND_PREFIX_PENDING`).
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_prefix_pending(app: *mut KukkaApp) -> bool {
    let app = unsafe { self::app(app) };
    app.ws.prefix_pending()
}

/// The first key of the waiting key sequence as the indicator shows it (`⌃F`); NULL when no
/// sequence waits. Free with `kukka_string_free`.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_pending_sequence_label(app: *mut KukkaApp) -> *mut c_char {
    let app = unsafe { self::app(app) };
    app.ws
        .pending_sequence_label()
        .map_or(std::ptr::null_mut(), |label| c_string(&label).into_raw())
}

/// End the wait of a key sequence with no action: the frontend sends text to a pane past
/// `kukka_app_key` (an input method commit), or a menu ran an action. Does nothing when no
/// sequence waits.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_end_key_sequence(app: *mut KukkaApp) {
    let app = unsafe { self::app(app) };
    app.ws.end_key_sequence();
}

/// Whether the key of `keycode` (`NSEvent.keyCode`) is the key that the core holds until its
/// release: the second key of a key sequence, or the key that ended navigation mode. Its
/// repeats go to no program. A text field that the action of the key opened (the palette,
/// Find) swallows them, and calls `kukka_app_held_key_released` at the release.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_held_key(app: *mut KukkaApp, keycode: u16) -> bool {
    let app = unsafe { self::app(app) };
    app.ws.held_key() == Some(KeyCode::from_macos(keycode))
}

/// The release of the key of `keycode` came to a view that is not a terminal (a text field):
/// the hold of `kukka_app_held_key` ends.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_held_key_released(app: *mut KukkaApp, keycode: u16) {
    let app = unsafe { self::app(app) };
    app.ws.held_key_released(KeyCode::from_macos(keycode));
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaMouseAction {
    Press,
    Release,
    Motion,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaMouseButton {
    /// Motion without a button held.
    None,
    Left,
    Middle,
    Right,
    /// One wheel notch (three lines). Prefer `kukka_app_scroll` for scrolling.
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    Back,
    Forward,
}

#[repr(C)]
pub struct KukkaMouseEvent {
    pub action: KukkaMouseAction,
    pub button: KukkaMouseButton,
    pub mods: u16,
    /// Surface pixels from the pane's top-left corner (padding included).
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaMouseOutcome {
    /// Sent to the program (mouse reporting).
    Reported,
    Selection,
    Scrolled,
    /// Not handled (right / middle click): the frontend may show a menu or paste.
    Ignored,
}

/// Mouse input for `pane`: reporting, selection, wheel scrolling. A press focuses the pane.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `event` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_mouse(
    app: *mut KukkaApp,
    pane: u64,
    event: *const KukkaMouseEvent,
) -> KukkaMouseOutcome {
    let app = unsafe { self::app(app) };
    let e = unsafe { &*event };
    let event = MouseEvent {
        action: match e.action {
            KukkaMouseAction::Press => MouseAction::Press,
            KukkaMouseAction::Release => MouseAction::Release,
            KukkaMouseAction::Motion => MouseAction::Motion,
        },
        button: match e.button {
            KukkaMouseButton::None => None,
            KukkaMouseButton::Left => Some(MouseButton::Left),
            KukkaMouseButton::Middle => Some(MouseButton::Middle),
            KukkaMouseButton::Right => Some(MouseButton::Right),
            KukkaMouseButton::WheelUp => Some(MouseButton::WheelUp),
            KukkaMouseButton::WheelDown => Some(MouseButton::WheelDown),
            KukkaMouseButton::WheelLeft => Some(MouseButton::WheelLeft),
            KukkaMouseButton::WheelRight => Some(MouseButton::WheelRight),
            KukkaMouseButton::Back => Some(MouseButton::Back),
            KukkaMouseButton::Forward => Some(MouseButton::Forward),
        },
        mods: Mods::from_bits_truncate(e.mods),
        x: e.x,
        y: e.y,
    };
    outcome(log_err("mouse", app.ws.mouse(self::pane(pane), &event)))
}

fn outcome(result: Option<MouseOutcome>) -> KukkaMouseOutcome {
    match result {
        Some(MouseOutcome::Reported) => KukkaMouseOutcome::Reported,
        Some(MouseOutcome::Selection) => KukkaMouseOutcome::Selection,
        Some(MouseOutcome::Scrolled) => KukkaMouseOutcome::Scrolled,
        Some(MouseOutcome::Ignored) | None => KukkaMouseOutcome::Ignored,
    }
}

/// Precise scrolling (trackpad, wheel lines): negative scrolls up into history. Fractions
/// accumulate in the core. Routed like the wheel (reported to programs that use the mouse,
/// arrow keys on the alternate screen with DECSET 1007, else the viewport scrolls).
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_scroll(
    app: *mut KukkaApp,
    pane: u64,
    delta_lines: f64,
) -> KukkaMouseOutcome {
    let app = unsafe { self::app(app) };
    outcome(log_err(
        "scroll",
        app.ws.scroll(self::pane(pane), delta_lines),
    ))
}

/// Milliseconds between calls of `kukka_app_selection_autoscroll_tick` (the core's
/// `SELECTION_AUTOSCROLL_INTERVAL`).
pub const KUKKA_SELECTION_AUTOSCROLL_INTERVAL_MS: u32 = 20;

/// A selection drag in `pane` left the pointer above or below it: start a repeating timer on
/// the main thread that calls `kukka_app_selection_autoscroll_tick` every
/// `KUKKA_SELECTION_AUTOSCROLL_INTERVAL_MS`. Check after each `KUKKA_MOUSE_OUTCOME_SELECTION`.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_selection_autoscrolling(app: *mut KukkaApp, pane: u64) -> bool {
    let app = unsafe { self::app(app) };
    app.ws.selection_autoscrolling(self::pane(pane))
}

/// One selection autoscroll step: scrolls the pane toward the pointer outside it (faster the
/// farther out) and extends the selection. Returns false when the timer should stop: the
/// button is up, the pointer is back inside, the screen has no scrollback or the pane closed.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_selection_autoscroll_tick(
    app: *mut KukkaApp,
    pane: u64,
) -> bool {
    let app = unsafe { self::app(app) };
    log_err(
        "selection autoscroll",
        app.ws.selection_autoscroll_tick(self::pane(pane)),
    )
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autoscroll_interval_matches_core() {
        use kukka_core::SELECTION_AUTOSCROLL_INTERVAL;
        assert_eq!(
            u128::from(KUKKA_SELECTION_AUTOSCROLL_INTERVAL_MS),
            SELECTION_AUTOSCROLL_INTERVAL.as_millis()
        );
    }

    /// The second key of a key sequence is held until its release, also when the release
    /// comes to a text field of the frontend.
    #[test]
    fn the_second_key_of_a_sequence_is_held_until_its_release() {
        use std::ffi::CString;
        let dir = std::env::temp_dir().join(format!("kukka-ffi-held-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n",
        )
        .unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::kukka_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::kukka_app_open_window(app) };
        let pane = unsafe { crate::kukka_app_focused_pane(app, window) };
        // kVK_ANSI_F and kVK_ANSI_H.
        let (f, h) = (3, 4);
        let press = |keycode, mods| KukkaKeyEvent {
            action: KukkaKeyAction::Press,
            keycode,
            mods,
            consumed_mods: 0,
            text: std::ptr::null(),
            unshifted: 'f'.into(),
            composing: false,
        };
        // The default prefix ctrl+f, then f (Send Prefix Key).
        assert!(unsafe { kukka_app_key(app, pane, &press(f, KUKKA_MODS_CTRL)) });
        assert!(
            !unsafe { kukka_app_held_key(app, f) },
            "the wait holds no key"
        );
        assert!(unsafe { kukka_app_key(app, pane, &press(f, 0)) });
        assert!(unsafe { kukka_app_held_key(app, f) });
        assert!(!unsafe { kukka_app_held_key(app, h) });
        unsafe { kukka_app_held_key_released(app, f) };
        assert!(!unsafe { kukka_app_held_key(app, f) });
        unsafe { crate::kukka_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mod_bits_match_core() {
        assert_eq!(Mods::SHIFT.bits(), KUKKA_MODS_SHIFT);
        assert_eq!(Mods::CTRL.bits(), KUKKA_MODS_CTRL);
        assert_eq!(Mods::ALT.bits(), KUKKA_MODS_ALT);
        assert_eq!(Mods::SUPER.bits(), KUKKA_MODS_SUPER);
        assert_eq!(Mods::CAPS_LOCK.bits(), KUKKA_MODS_CAPS_LOCK);
        assert_eq!(Mods::NUM_LOCK.bits(), KUKKA_MODS_NUM_LOCK);
        assert_eq!(Mods::SHIFT_RIGHT.bits(), KUKKA_MODS_SHIFT_RIGHT);
        assert_eq!(Mods::CTRL_RIGHT.bits(), KUKKA_MODS_CTRL_RIGHT);
        assert_eq!(Mods::ALT_RIGHT.bits(), KUKKA_MODS_ALT_RIGHT);
        assert_eq!(Mods::SUPER_RIGHT.bits(), KUKKA_MODS_SUPER_RIGHT);
    }
}
