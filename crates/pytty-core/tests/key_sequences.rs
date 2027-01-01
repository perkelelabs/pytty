//! Key sequences and the prefix key (ADR 0029) with real programs reading what is typed: the
//! rules of a sequence that waits for its second key, and what reaches the program.

mod common;

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::{script, settle, without_pty};
use pytty_core::{
    Action, Config, Direction, KeyAction, KeyChord, KeyCode, KeyEvent, Mods, MouseAction,
    MouseButton, MouseEvent, Notify, PaneId, Unavailable, WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Harness {
    /// The prefix `ctrl+f` with `prefix+n` (new tab), `prefix+shift+n` (split down),
    /// `prefix+prefix` (new window), `prefix+plus` (bigger text, which repeats),
    /// `prefix+s` (send the prefix), `prefix+x` (close the pane), `prefix+g` (find, which
    /// takes the focus to the find bar of the frontend), `prefix+l` (last pane), `prefix+j`
    /// (next agent) and the sequence `ctrl+g t` (new tab). Panes run `unix` (or `windows`).
    fn with(unix: &str, windows: &str) -> Self {
        Self::with_prefix(unix, windows, "ctrl+f")
    }

    /// [`Harness::with`] with another prefix.
    fn with_prefix(unix: &str, windows: &str, prefix: &str) -> Self {
        let mut config = Config::default();
        config.terminal.command = script(unix, windows)
            .into_iter()
            .map(str::to_owned)
            .collect();
        config.keys.prefix = prefix.to_owned();
        for (shortcut, action) in [
            ("prefix+n", "new_tab"),
            ("prefix+shift+n", "split:down"),
            ("prefix+prefix", "new_window"),
            ("prefix+plus", "increase_font_size"),
            ("ctrl+g t", "new_tab"),
            ("prefix+s", "send_prefix"),
            ("prefix+x", "close_pane"),
            ("prefix+g", "find"),
            ("prefix+l", "focus_last_pane"),
            ("prefix+j", "next_agent"),
        ] {
            config
                .keybindings
                .insert(shortcut.to_owned(), action.to_owned());
        }
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    /// Panes read a line, so what is typed shows (the terminal echoes).
    fn new() -> Self {
        Self::with("read x", "set /p x=")
    }

    /// The default shortcuts and the default prefix. Panes run `unix` (or `windows`).
    fn defaults(unix: &str, windows: &str) -> Self {
        let mut config = Config::default();
        config.terminal.command = script(unix, windows)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    /// `alt+s` is the shortcut of `new_space` and `alt+t` that of `new_tab`. Panes read a
    /// line.
    #[cfg(unix)]
    fn with_a_space_shortcut() -> Self {
        let mut config = Config::default();
        config.terminal.command = script("read x", "")
            .into_iter()
            .map(str::to_owned)
            .collect();
        // On macOS, Option sends ESC only with this option. It changes only the bytes that
        // the program gets, not the lookup of a shortcut.
        config.terminal.option_as_alt = pytty_core::config::OptionAsAltName::Both;
        for (shortcut, action) in [("alt+s", "new_space"), ("alt+t", "new_tab")] {
            config
                .keybindings
                .insert(shortcut.to_owned(), action.to_owned());
        }
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    fn window(&mut self) -> (WindowId, PaneId) {
        let window = self.ws.open_window(None).unwrap();
        let pane = self.ws.focused_pane(window).unwrap();
        (window, pane)
    }

    fn press(&mut self, pane: PaneId, code: KeyCode, mods: Mods, text: &str) -> bool {
        let event = KeyEvent::text(code, mods, text);
        self.ws.key(pane, &event).unwrap()
    }

    fn event(&mut self, pane: PaneId, event: KeyEvent) -> bool {
        self.ws.key(pane, &event).unwrap()
    }

    fn prefix(&mut self, pane: PaneId) {
        assert!(self.press(pane, KeyCode::KeyF, Mods::CTRL, "f"));
        assert!(self.ws.prefix_pending());
    }

    /// The label of `chord` as the indicator of this platform shows it (`Ctrl+F`, `⌃F`).
    fn label(&self, chord: &str) -> String {
        chord.parse::<KeyChord>().unwrap().label(self.ws.platform())
    }

    fn tabs(&self, window: WindowId) -> usize {
        self.ws.snapshot(window).unwrap().tabs.len()
    }

    /// Text without a key, as an input method commits it.
    fn type_text(&mut self, pane: PaneId, text: &str) -> bool {
        let event = KeyEvent::text(KeyCode::Unidentified, Mods::empty(), text);
        self.ws.key(pane, &event).unwrap()
    }

    fn screen(&self, pane: PaneId) -> String {
        self.ws.session(pane).unwrap().text(false).unwrap()
    }

    /// Wait until `pane` shows `text`.
    fn wait_for(&mut self, pane: PaneId, text: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.ws.poll_events();
            let mut frame = pytty_core::Frame::default();
            self.ws
                .session(pane)
                .unwrap()
                .fill_frame(&mut frame)
                .unwrap();
            let screen = self.screen(pane);
            if screen.contains(text) {
                settle();
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no {text:?} on {screen:?}");
            let _ = self.woken.recv_timeout(left);
        }
    }

    /// The `PrefixPending` events since the last call, as `(pane, pending)`.
    fn indicator(&mut self) -> Vec<(PaneId, bool)> {
        self.ws
            .poll_events()
            .into_iter()
            .filter_map(|event| match event {
                WorkspaceEvent::PrefixPending { pane, pending, .. } => Some((pane, pending)),
                _ => None,
            })
            .collect()
    }
}

fn release(event: KeyEvent) -> KeyEvent {
    KeyEvent {
        action: KeyAction::Release,
        ..event
    }
}

fn repeat(event: KeyEvent) -> KeyEvent {
    KeyEvent {
        action: KeyAction::Repeat,
        ..event
    }
}

/// A frontend that does not show spaces: the key of a space action goes to the program,
/// because the action can do nothing. The shortcut stays in the list of the shortcuts.
#[cfg(unix)]
#[test]
fn a_shortcut_of_a_space_action_goes_to_the_program_without_spaces() {
    let mut h = Harness::with_a_space_shortcut();
    let (window, pane) = h.window();
    let alt_s = KeyEvent::text(KeyCode::KeyS, Mods::ALT, "s");
    let release = KeyEvent {
        action: KeyAction::Release,
        ..alt_s.clone()
    };

    assert_eq!(h.ws.lookup_key(&alt_s), None);
    assert!(!h.ws.key_is_bound(&alt_s));
    // The program gets the key (Alt as ESC) and its release.
    assert!(h.event(pane, alt_s.clone()));
    h.wait_for(pane, "^[s");
    h.event(pane, release.clone());
    assert_eq!(h.ws.spaces(window).unwrap().spaces.len(), 1);
    let info = h.ws.action_info(Action::NewSpace, pane);
    assert_eq!(info.unavailable, Some(Unavailable::NoSpaces));
    assert!(info.shortcuts.contains(&"alt+s".parse().unwrap()));
    // The default shortcuts of Linux and macOS for the spaces: their keys go to the
    // program too.
    let defaults = [
        KeyEvent::text(KeyCode::Digit1, Mods::CTRL, "1"),
        KeyEvent::text(KeyCode::Digit9, Mods::CTRL, "9"),
        KeyEvent::text(KeyCode::ArrowDown, Mods::ALT, ""),
        KeyEvent::text(KeyCode::ArrowUp, Mods::ALT, ""),
        KeyEvent::text(KeyCode::KeyS, Mods::CTRL | Mods::SHIFT, "S"),
    ];
    for event in &defaults {
        assert_eq!(h.ws.lookup_key(event), None, "{event:?}");
        assert!(!h.ws.key_is_bound(event), "{event:?}");
    }
    // A shortcut of another action is not changed.
    let alt_t = KeyEvent::text(KeyCode::KeyT, Mods::ALT, "t");
    assert_eq!(h.ws.lookup_key(&alt_t), Some(Action::NewTab));

    // A frontend that shows spaces: the key is the shortcut.
    h.ws.set_shows_spaces(true);
    assert_eq!(h.ws.lookup_key(&alt_s), Some(Action::NewSpace));
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert_eq!(h.ws.lookup_key(&defaults[0]), Some(Action::SelectSpace(1)));
        assert_eq!(h.ws.lookup_key(&defaults[2]), Some(Action::NextSpace));
        assert_eq!(h.ws.lookup_key(&defaults[4]), Some(Action::NewSpace));
    }
    assert!(h.ws.key_is_bound(&alt_s));
    assert!(h.event(pane, alt_s));
    assert!(h.event(pane, release), "the release goes with its press");
    assert_eq!(h.ws.spaces(window).unwrap().spaces.len(), 2);
    assert!(!h.screen(pane).contains("^[s^[s"));
}

/// The hotkey window has one space also where the frontend shows spaces: no space action
/// can run there, so the program gets the keys.
#[cfg(unix)]
#[test]
fn a_shortcut_of_a_space_action_goes_to_the_program_in_the_hotkey_window() {
    let mut h = Harness::with_a_space_shortcut();
    h.ws.set_shows_spaces(true);
    let window = h.ws.open_hotkey_window().unwrap();
    let pane = h.ws.focused_pane(window).unwrap();
    let alt_s = KeyEvent::text(KeyCode::KeyS, Mods::ALT, "s");
    let with_action = |action| KeyEvent {
        action,
        ..alt_s.clone()
    };

    assert!(h.event(pane, alt_s.clone()));
    h.wait_for(pane, "^[s");
    assert!(
        !h.ws.key_held(pane, &with_action(KeyAction::Repeat)),
        "a repeat is for the program too"
    );
    assert!(h.event(pane, with_action(KeyAction::Repeat)));
    h.wait_for(pane, "^[s^[s");
    h.event(pane, with_action(KeyAction::Release));
    assert_eq!(h.ws.spaces(window).unwrap().spaces.len(), 1);
    let info = h.ws.action_info(Action::NewSpace, pane);
    assert_eq!(info.unavailable, Some(Unavailable::HotkeyWindow));

    // A shortcut of another action works there, and the space shortcut works in a
    // normal window.
    let tabs = h.tabs(window);
    assert!(h.press(pane, KeyCode::KeyT, Mods::ALT, "t"));
    assert_eq!(h.tabs(window), tabs + 1);
    let (normal, pane) = h.window();
    assert!(h.event(pane, alt_s));
    assert_eq!(h.ws.spaces(normal).unwrap().spaces.len(), 2);
}

#[test]
fn a_prefix_waits_for_one_key_and_shows_an_indicator() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    h.indicator();
    assert!(!h.ws.prefix_pending());

    h.prefix(pane);
    assert_eq!(h.indicator(), [(pane, true)]);
    assert_eq!(
        h.ws.pending_sequence_label().as_deref(),
        Some(h.label("ctrl+f").as_str())
    );
    // The release of the prefix does not end the wait, and does not reach the program.
    assert!(h.event(
        pane,
        release(KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f"))
    ));
    assert!(h.ws.prefix_pending());
    assert!(h.press(pane, KeyCode::KeyN, Mods::empty(), "n"));
    assert!(!h.ws.prefix_pending());
    assert_eq!(h.indicator(), [(pane, false)]);
    assert_eq!(h.tabs(window), 2);
}

/// The hide event names the window: after `prefix+x` the pane is gone.
#[test]
fn the_indicator_of_a_closed_pane_hides_in_its_window() {
    let mut h = Harness::new();
    let (window, left) = h.window();
    assert!(h.ws.perform(Action::Split(Direction::Right), left).unwrap());
    let right = h.ws.focused_pane(window).unwrap();
    h.ws.poll_events();
    h.prefix(right);
    assert!(h.press(right, KeyCode::KeyX, Mods::empty(), "x"));
    assert_eq!(h.ws.window_of(right), None, "the pane is closed");
    let events: Vec<(WindowId, PaneId, bool)> =
        h.ws.poll_events()
            .into_iter()
            .filter_map(|event| match event {
                WorkspaceEvent::PrefixPending {
                    window,
                    pane,
                    pending,
                } => Some((window, pane, pending)),
                _ => None,
            })
            .collect();
    assert_eq!(events, [(window, right, true), (window, right, false)]);
}

#[test]
fn modifier_keys_wait_with_the_prefix_for_a_chord_with_shift() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    h.prefix(pane);
    // Ctrl goes up and Shift goes down: neither ends the wait. Ctrl went down before the
    // wait, so the program gets its release; Shift went down in the wait, so its release
    // goes nowhere, also after the wait.
    let ctrl_up = release(KeyEvent::press(KeyCode::ControlLeft, Mods::empty()));
    h.event(pane, ctrl_up);
    assert!(h.ws.prefix_pending());
    let shift = KeyEvent::press(KeyCode::ShiftLeft, Mods::SHIFT);
    assert!(h.event(pane, shift.clone()));
    assert!(h.event(pane, repeat(shift.clone())));
    assert!(h.ws.prefix_pending());
    assert!(h.press(pane, KeyCode::KeyN, Mods::SHIFT, "N"));
    assert!(!h.ws.prefix_pending());
    assert!(
        h.event(pane, release(shift)),
        "the release of Shift is swallowed"
    );
    let tab = &h.ws.snapshot(window).unwrap().tabs[0];
    assert_eq!(tab.nodes.len(), 3, "split down: a split and two panes");
}

#[test]
fn a_repeat_never_ends_a_sequence() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    h.prefix(pane);
    // A held prefix: its repeats wait, they are no `prefix+prefix`.
    let held = repeat(KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f"));
    assert!(h.event(pane, held.clone()));
    assert!(h.event(pane, held));
    assert!(h.ws.prefix_pending());
    assert_eq!(h.ws.windows().len(), 1);
    // A press of the prefix again is the second key.
    assert!(h.press(pane, KeyCode::KeyF, Mods::CTRL, "f"));
    assert!(!h.ws.prefix_pending());
    assert_eq!(h.ws.windows().len(), 2, "prefix+prefix opened a window");
    let _ = window;
}

#[test]
fn a_held_second_key_repeats_only_an_action_that_repeats() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    // `prefix+n` opens one tab, however long the n stays down.
    h.prefix(pane);
    let n = KeyEvent::text(KeyCode::KeyN, Mods::empty(), "n");
    assert!(h.event(pane, n.clone()));
    let new = h.ws.focused_pane(window).unwrap();
    for _ in 0..3 {
        assert!(h.event(new, repeat(n.clone())));
    }
    assert!(h.event(new, release(n)));
    assert_eq!(h.tabs(window), 2);
    // `prefix+plus` makes the text bigger again on each repeat.
    let size = |h: &Harness| h.ws.pane_font_config(new).size;
    let before = size(&h);
    h.prefix(new);
    let plus = KeyEvent::text(KeyCode::Equal, Mods::empty(), "+");
    let plus = KeyEvent {
        unshifted: Some('+'),
        ..plus
    };
    assert!(h.event(new, plus.clone()));
    let once = size(&h);
    assert!(once > before);
    assert!(h.event(new, repeat(plus.clone())));
    assert!(size(&h) > once);
    assert!(h.event(new, release(plus.clone())));
    // After the release, the key is a key again.
    assert!(!h.ws.key_held(new, &repeat(plus)));
    // Nothing of it reached the program.
    assert!(h.type_text(new, "Z"));
    h.wait_for(new, "Z");
    assert!(!h.screen(new).contains('n'), "{}", h.screen(new));
}

/// On Linux the first repeat of a held key comes as a new press when the action of the
/// sequence gave the keyboard to another terminal view (`prefix+n`: the new tab). That press
/// and its repeats do not reach the program of the new pane.
#[test]
fn a_held_second_key_does_not_reach_the_pane_that_the_action_focused() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    h.prefix(pane);
    let n = KeyEvent::text(KeyCode::KeyN, Mods::empty(), "n");
    assert!(h.event(pane, n.clone()));
    let new = h.ws.focused_pane(window).unwrap();
    assert_ne!(new, pane);
    assert!(h.ws.key_is_bound(&n), "the press goes to the core first");
    assert!(h.event(new, n.clone()), "the first repeat as a new press");
    assert!(h.event(new, repeat(n.clone())));
    assert!(h.event(new, release(n.clone())));
    assert_eq!(h.tabs(window), 2, "one tab, however long the n stays down");
    // `prefix+prefix` opens a window: the held prefix starts no wait there.
    h.prefix(new);
    let f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    assert!(h.event(new, f.clone()));
    let other = h.ws.windows()[1];
    let there = h.ws.focused_pane(other).unwrap();
    assert!(h.event(there, f.clone()), "the first repeat as a new press");
    assert!(!h.ws.prefix_pending(), "the held prefix started a wait");
    assert!(h.event(there, release(f)));
    assert_eq!(h.ws.windows().len(), 2, "one window");
    // `prefix+x` closes the pane: the focus goes back to the first one.
    h.prefix(new);
    let x = KeyEvent::text(KeyCode::KeyX, Mods::empty(), "x");
    assert!(h.event(new, x.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(pane));
    assert!(h.event(pane, x.clone()));
    // Another key ends the hold, also when the release of x went elsewhere.
    assert!(h.type_text(pane, "Z"));
    h.wait_for(pane, "Z");
    assert!(!h.ws.key_is_bound(&x));
    // A new press of x after another key goes to the program.
    assert!(h.event(pane, x));
    h.wait_for(pane, "Zx");
    assert!(!h.screen(pane).contains("xZ"), "{}", h.screen(pane));
    assert!(!h.screen(pane).contains('n'), "{}", h.screen(pane));
}

/// Two windows; window 1 has the keyboard, and the focus history has the pane of window 2
/// before the pane of window 1.
fn two_windows(h: &mut Harness) -> ((WindowId, PaneId), (WindowId, PaneId)) {
    let (w1, p1) = h.window();
    let (w2, p2) = h.window();
    for (from, to) in [(w1, w2), (w2, w1)] {
        h.ws.set_window_focused(from, false);
        h.ws.set_window_focused(to, true);
        h.ws.poll_events();
    }
    ((w1, p1), (w2, p2))
}

/// Hold the second key `key` of a sequence whose action brought window `to` to the front:
/// the first repeat comes to pane `there` as a press (Linux), then a repeat and the
/// release. Then text, so the screen of `there` shows what reached its program.
fn hold_into(h: &mut Harness, (from, to): (WindowId, WindowId), there: PaneId, key: &KeyEvent) {
    let events = h.ws.poll_events();
    assert!(
        events.contains(&WorkspaceEvent::ActivateWindow(to)),
        "{events:?}"
    );
    h.ws.set_window_focused(from, false);
    h.ws.set_window_focused(to, true);
    assert!(h.ws.key_is_bound(key), "the press goes to the core first");
    assert!(
        h.event(there, key.clone()),
        "the first repeat as a new press"
    );
    assert!(h.event(there, repeat(key.clone())));
    assert!(h.event(there, release(key.clone())));
    assert!(h.type_text(there, "Z"));
    h.wait_for(there, "Z");
}

/// `prefix+l` (last pane) gives the keyboard to a pane of another window that is open: the
/// held l does not reach the program there.
#[test]
fn a_held_second_key_does_not_reach_a_pane_of_another_open_window() {
    let mut h = Harness::new();
    let ((w1, p1), (w2, p2)) = two_windows(&mut h);
    h.prefix(p1);
    let l = KeyEvent::text(KeyCode::KeyL, Mods::empty(), "l");
    assert!(h.event(p1, l.clone()));
    hold_into(&mut h, (w1, w2), p2, &l);
    assert!(!h.screen(p2).contains('l'), "{}", h.screen(p2));
}

/// `prefix+j` (next agent) goes to the agent pane of another window: the held j does not
/// reach the program there. Each pane is an agent pane (OSC 7501).
#[cfg(unix)]
#[test]
fn a_held_second_key_does_not_reach_the_agent_pane_of_another_window() {
    let mut h = Harness::with("printf '\\033]7501;state=blocked\\007'; read x", "");
    let ((w1, p1), (w2, p2)) = two_windows(&mut h);
    let deadline = Instant::now() + TIMEOUT;
    while h.ws.agent_panes(w1).len() < 2 {
        assert!(Instant::now() < deadline, "no two agent panes");
        h.ws.poll_events();
        let _ = h.woken.recv_timeout(Duration::from_millis(20));
    }
    h.prefix(p1);
    let j = KeyEvent::text(KeyCode::KeyJ, Mods::empty(), "j");
    assert!(h.event(p1, j.clone()));
    hold_into(&mut h, (w1, w2), p2, &j);
    assert!(!h.screen(p2).contains('j'), "{}", h.screen(p2));
}

/// A press of a modifier while the second key is down does not end the hold: the repeats
/// with Shift do not reach the program of the new pane.
#[test]
fn a_modifier_does_not_end_the_hold_of_the_second_key() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    h.prefix(pane);
    let n = KeyEvent::text(KeyCode::KeyN, Mods::empty(), "n");
    assert!(h.event(pane, n.clone()));
    let new = h.ws.focused_pane(window).unwrap();
    assert!(h.event(new, n.clone()), "the first repeat as a new press");
    let shift = KeyEvent::press(KeyCode::ShiftLeft, Mods::SHIFT);
    h.event(new, shift.clone());
    let big = KeyEvent::text(KeyCode::KeyN, Mods::SHIFT, "N");
    assert!(h.event(new, repeat(big.clone())));
    assert!(h.event(new, release(big)));
    h.event(new, release(shift));
    assert!(h.type_text(new, "Z"));
    h.wait_for(new, "Z");
    assert!(!h.screen(new).contains('N'), "{}", h.screen(new));
    assert_eq!(h.tabs(window), 2);
}

/// ADR 0029: a second key with no sequence ends the wait and does nothing. Its repeats do not
/// reach the program either.
#[test]
fn a_held_second_key_without_a_sequence_reaches_no_program() {
    let mut h = Harness::new();
    let (_, pane) = h.window();
    h.prefix(pane);
    let q = KeyEvent::text(KeyCode::KeyQ, Mods::empty(), "q");
    assert!(h.event(pane, q.clone()));
    assert!(!h.ws.prefix_pending());
    assert!(h.ws.key_is_bound(&repeat(q.clone())));
    assert!(h.event(pane, repeat(q.clone())));
    assert!(h.event(pane, repeat(q.clone())));
    assert_eq!(h.ws.held_key(), Some(KeyCode::KeyQ));
    assert!(h.event(pane, release(q.clone())));
    assert_eq!(h.ws.held_key(), None);
    // The release in a text field of the frontend ends the hold too.
    h.prefix(pane);
    assert!(h.event(pane, q.clone()));
    h.ws.held_key_released(KeyCode::KeyQ);
    assert_eq!(h.ws.held_key(), None);
    assert!(!h.ws.key_is_bound(&repeat(q)));
    assert!(h.type_text(pane, "Z"));
    h.wait_for(pane, "Z");
    assert!(!h.screen(pane).contains('q'), "{}", h.screen(pane));
}

/// In copy mode the keys of copy mode come first: Ctrl-F is one page down there, also when
/// `ctrl+f` is the prefix, and nothing reaches the program. A first key that copy mode does
/// not use still starts its sequence.
#[cfg(unix)]
#[test]
fn copy_mode_keys_come_before_a_key_sequence() {
    let mut h = Harness::with("stty raw -echo; head -c 1 | od -An -tx1; read x", "");
    let (window, pane) = h.window();
    assert!(h.ws.perform(Action::CopyMode, pane).unwrap());
    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    assert!(h.event(pane, ctrl_f.clone()));
    assert!(!h.ws.prefix_pending(), "Ctrl-F is a copy mode key");
    assert!(h.ws.session(pane).unwrap().copy_mode());
    assert!(h.event(pane, release(ctrl_f)));
    // `ctrl+g t` opens a tab: copy mode has no Ctrl-G.
    assert!(h.press(pane, KeyCode::KeyG, Mods::CTRL, "g"));
    assert!(h.ws.prefix_pending());
    assert!(h.press(pane, KeyCode::KeyT, Mods::empty(), "t"));
    assert_eq!(h.tabs(window), 2);
    assert!(h.ws.focus_pane(pane));
    // Escape ends copy mode; then the program gets its first key: Z, not Ctrl-F.
    assert!(h.press(pane, KeyCode::Escape, Mods::empty(), ""));
    assert!(!h.ws.session(pane).unwrap().copy_mode());
    assert!(h.press(pane, KeyCode::KeyZ, Mods::empty(), "Z"));
    h.wait_for(pane, "5a");
    assert!(!h.screen(pane).contains("06"), "{}", h.screen(pane));
}

/// In navigation mode copy mode gets no keys, so the prefix starts its wait also in a pane in
/// copy mode, as without copy mode.
#[test]
fn navigation_mode_takes_the_prefix_also_in_copy_mode() {
    let mut h = Harness::new();
    h.ws.set_shows_spaces(true);
    let (window, pane) = h.window();
    assert!(h.ws.perform(Action::CopyMode, pane).unwrap());
    assert!(h.ws.perform(Action::NavigateSidebar, pane).unwrap());
    assert!(h.ws.sidebar_navigation(window).is_some());
    h.prefix(pane);
    assert!(h.press(pane, KeyCode::KeyN, Mods::empty(), "n"));
    assert_eq!(h.tabs(window), 2);
}

/// Send Prefix Key types nothing in the program while its pane is in copy mode: from a key
/// sequence (the prefix `ctrl+a`, which copy mode does not use) and from a menu.
#[cfg(unix)]
#[test]
fn send_prefix_types_nothing_below_copy_mode() {
    let program = "stty raw -echo; head -c 1 | od -An -tx1; read x";
    let first_byte_is_z = |h: &mut Harness, pane: PaneId| {
        assert!(h.press(pane, KeyCode::Escape, Mods::empty(), ""));
        assert!(!h.ws.session(pane).unwrap().copy_mode());
        assert!(h.press(pane, KeyCode::KeyZ, Mods::empty(), "Z"));
        h.wait_for(pane, "5a");
    };
    let mut h = Harness::with_prefix(program, "", "ctrl+a");
    let (_, pane) = h.window();
    assert!(h.ws.perform(Action::CopyMode, pane).unwrap());
    assert!(h.press(pane, KeyCode::KeyA, Mods::CTRL, "a"));
    assert!(h.ws.prefix_pending());
    assert!(h.press(pane, KeyCode::KeyS, Mods::empty(), "s"));
    assert!(h.ws.session(pane).unwrap().copy_mode());
    first_byte_is_z(&mut h, pane);

    let mut h = Harness::with(program, "");
    let (_, pane) = h.window();
    assert!(h.ws.perform(Action::CopyMode, pane).unwrap());
    assert!(!h.ws.perform(Action::SendPrefix, pane).unwrap());
    first_byte_is_z(&mut h, pane);
}

/// A press of another key ends the hold of the second key, also when its release went to a
/// text field of the frontend (here: no release comes after Find).
#[test]
fn a_press_ends_the_hold_of_a_second_key_whose_release_went_elsewhere() {
    let mut h = Harness::new();
    let (_, pane) = h.window();
    h.prefix(pane);
    assert!(h.press(pane, KeyCode::KeyG, Mods::empty(), "g"));
    let g = KeyEvent::text(KeyCode::KeyG, Mods::empty(), "g");
    assert!(
        h.ws.key_held(pane, &repeat(g.clone())),
        "held; Find does not repeat"
    );
    // Later the key goes down again in the terminal: its repeats are keys again.
    h.event(pane, g.clone());
    assert!(!h.ws.key_held(pane, &repeat(g.clone())));
    assert!(!h.ws.key_is_bound(&repeat(g)));
}

#[test]
fn escape_and_keys_without_a_binding_end_the_wait_and_reach_no_program() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    h.prefix(pane);
    let escape = KeyEvent::press(KeyCode::Escape, Mods::empty());
    assert!(h.event(pane, escape.clone()));
    assert!(!h.ws.prefix_pending());
    assert!(h.event(pane, release(escape)), "its release is swallowed");
    h.prefix(pane);
    assert!(h.press(pane, KeyCode::KeyQ, Mods::empty(), "q"));
    assert!(!h.ws.prefix_pending());
    // The next key is typed again.
    assert!(h.press(pane, KeyCode::KeyA, Mods::empty(), "a"));
    h.wait_for(pane, "a");
    assert!(!h.screen(pane).contains('q'), "{}", h.screen(pane));
    assert_eq!(h.tabs(window), 1);
}

#[test]
fn text_of_an_input_method_ends_the_wait_and_reaches_the_program() {
    if without_pty() {
        return;
    }
    let mut h = Harness::new();
    let (_, pane) = h.window();
    h.prefix(pane);
    assert!(h.type_text(pane, "\u{e4}"));
    assert!(!h.ws.prefix_pending());
    h.wait_for(pane, "\u{e4}");
}

#[test]
fn the_wait_ends_at_a_mouse_press_a_paste_and_an_action_of_a_menu() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    h.prefix(pane);
    let click = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::Left),
        mods: Mods::empty(),
        x: 5.0,
        y: 5.0,
    };
    h.ws.mouse(pane, &click).unwrap();
    assert!(!h.ws.prefix_pending());

    h.prefix(pane);
    h.ws.paste(pane, "p").unwrap();
    assert!(!h.ws.prefix_pending());

    h.prefix(pane);
    assert!(h.ws.perform(Action::NewTab, pane).unwrap());
    assert!(!h.ws.prefix_pending(), "a menu, the palette or a script");
    assert_eq!(h.tabs(window), 2);
}

#[test]
fn the_wait_ends_when_the_focus_goes_elsewhere() {
    let mut h = Harness::new();
    let (window, left) = h.window();
    assert!(h.ws.perform(Action::Split(Direction::Right), left).unwrap());
    let right = h.ws.focused_pane(window).unwrap();

    h.prefix(right);
    h.ws.focus_pane(left);
    assert!(!h.ws.prefix_pending(), "another pane");

    h.prefix(left);
    h.ws.set_window_focused(window, false);
    assert!(!h.ws.prefix_pending(), "the window lost the focus");
    h.ws.set_window_focused(window, true);

    // A key for another pane than the one that waits ends the wait and is a key again.
    h.prefix(left);
    assert!(h.press(right, KeyCode::KeyA, Mods::empty(), "a"));
    assert!(!h.ws.prefix_pending());
    h.wait_for(right, "a");
}

#[test]
fn a_config_reload_ends_the_wait() {
    let dir = std::env::temp_dir().join(format!("pytty-sequence-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, "[keys]\nprefix = \"ctrl+f\"\n").unwrap();
    let (mut ws, problems) = Workspace::load(Some(path), Arc::new(|_| {}));
    assert!(problems.is_empty(), "{problems:?}");
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    // A prefix with no sequence waits too: its second key does nothing.
    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    assert!(ws.key(pane, &ctrl_f).unwrap());
    assert!(ws.prefix_pending());
    assert!(ws.reload_config());
    assert!(!ws.prefix_pending());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sequence_without_the_prefix_works_and_needs_no_prefix() {
    let mut h = Harness::new();
    let (window, pane) = h.window();
    assert!(h.press(pane, KeyCode::KeyG, Mods::CTRL, "g"));
    assert!(h.ws.prefix_pending());
    assert_eq!(
        h.ws.pending_sequence_label().as_deref(),
        Some(h.label("ctrl+g").as_str())
    );
    assert!(h.press(pane, KeyCode::KeyT, Mods::empty(), "t"));
    assert_eq!(h.tabs(window), 2);
}

#[test]
fn the_first_key_of_a_sequence_goes_past_the_input_method() {
    let mut h = Harness::new();
    let (_, pane) = h.window();
    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    let a = KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a");
    assert!(h.ws.key_is_bound(&ctrl_f));
    assert!(!h.ws.key_is_bound(&a));
    assert_eq!(h.ws.lookup_key(&ctrl_f), None, "the prefix is no action");
    h.prefix(pane);
    assert!(h.ws.key_is_bound(&a), "a sequence waits for it");
}

/// `send_prefix` types the prefix key, in the pane and in its broadcast group: from the
/// palette before any press a key made from the chord, after a press the key event of the
/// press.
#[cfg(unix)]
#[test]
fn send_prefix_types_the_prefix_key() {
    // `tr`: the `od` of macOS puts two spaces between the bytes.
    let mut h = Harness::with(
        "stty raw -echo; head -c 2 | od -An -tx1 | tr -s ' '; read x",
        "",
    );
    let (window, a) = h.window();
    assert!(h.ws.perform(Action::Split(Direction::Right), a).unwrap());
    let b = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::BroadcastTab, b).unwrap());
    assert!(h.ws.action_info(Action::SendPrefix, b).enabled);
    assert!(h.ws.perform(Action::SendPrefix, b).unwrap());
    h.prefix(b);
    assert!(h.press(b, KeyCode::KeyS, Mods::empty(), "s"));
    h.wait_for(a, "06 06");
    h.wait_for(b, "06 06");
}

/// With the default config, `ctrl+f` is the prefix (ADR 0033): `prefix+f` types `ctrl+f`
/// in the program.
#[cfg(unix)]
#[test]
fn the_default_prefix_is_ctrl_f_and_prefix_f_types_it() {
    let mut h = Harness::defaults("stty raw -echo; head -c 1 | od -An -tx1; read x", "");
    let (_, pane) = h.window();
    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    assert!(h.ws.key_is_bound(&ctrl_f));
    assert!(h.ws.action_info(Action::SendPrefix, pane).enabled);
    h.prefix(pane);
    assert_eq!(
        h.ws.pending_sequence_label().as_deref(),
        Some(h.label("ctrl+f").as_str())
    );
    assert!(h.press(pane, KeyCode::KeyF, Mods::empty(), "f"));
    assert!(!h.ws.prefix_pending());
    h.wait_for(pane, "06");
}

/// With the default config, `prefix prefix` goes back to the pane that had the focus
/// before, and `prefix+c` opens a tab.
#[test]
fn prefix_prefix_goes_to_the_last_pane_by_default() {
    let mut h = Harness::defaults("read x", "set /p x=");
    let (window, left) = h.window();
    assert!(h.ws.perform(Action::Split(Direction::Right), left).unwrap());
    let right = h.ws.focused_pane(window).unwrap();
    assert_ne!(right, left);
    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    h.prefix(right);
    assert!(h.event(right, release(ctrl_f.clone())));
    assert!(h.event(right, ctrl_f.clone()));
    assert!(!h.ws.prefix_pending());
    assert_eq!(h.ws.focused_pane(window), Some(left));
    assert!(h.event(left, release(ctrl_f)));
    h.prefix(left);
    assert!(h.press(left, KeyCode::KeyC, Mods::empty(), "c"));
    assert_eq!(h.tabs(window), 2);
}

/// The default `prefix prefix` with the second Ctrl+F held: the pane where the focus goes
/// gets the first repeat as a press (Linux), then repeats. None of them reaches its program,
/// and none starts a new wait for a second key.
#[cfg(unix)]
#[test]
fn a_held_prefix_prefix_does_not_reach_the_last_pane() {
    let mut h = Harness::defaults("stty -echoctl; cat -v", "");
    let (window, left) = h.window();
    assert!(h.ws.perform(Action::Split(Direction::Right), left).unwrap());
    let right = h.ws.focused_pane(window).unwrap();
    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    h.prefix(right);
    assert!(h.event(right, release(ctrl_f.clone())));
    assert!(h.event(right, ctrl_f.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(left));

    assert!(
        h.ws.key_is_bound(&ctrl_f),
        "the press in the new pane is held"
    );
    assert!(h.event(left, ctrl_f.clone()));
    assert!(h.event(left, repeat(ctrl_f.clone())));
    assert!(!h.ws.prefix_pending());
    assert!(h.event(left, release(ctrl_f.clone())));
    assert_eq!(h.ws.focused_pane(window), Some(left));
    assert!(h.press(left, KeyCode::KeyQ, Mods::empty(), "q"));
    assert!(h.event(left, KeyEvent::press(KeyCode::Enter, Mods::empty())));
    h.wait_for(left, "q");
    assert!(!h.screen(left).contains("^F"), "{}", h.screen(left));
    // After the release, Ctrl+F is the prefix again.
    h.prefix(left);
}

/// A frontend that does not show spaces (macOS and Windows now): a default key sequence of
/// a space action does nothing, and its second key does not reach the program.
#[cfg(unix)]
#[test]
fn a_default_sequence_of_a_space_action_does_nothing_without_spaces() {
    let mut h = Harness::defaults("read x", "");
    let (window, pane) = h.window();
    h.prefix(pane);
    assert!(h.press(pane, KeyCode::KeyN, Mods::SHIFT, "N"));
    assert!(!h.ws.prefix_pending());
    assert_eq!(h.ws.spaces(window).unwrap().spaces.len(), 1);
    assert!(h.press(pane, KeyCode::KeyQ, Mods::empty(), "q"));
    h.wait_for(pane, "q");
    assert!(!h.screen(pane).contains('N'), "{}", h.screen(pane));
}

#[test]
fn send_prefix_needs_a_prefix() {
    let (mut ws, _) = Workspace::new(
        {
            let mut config = Config::default();
            config.terminal.command = script("read x", "set /p x=")
                .into_iter()
                .map(str::to_owned)
                .collect();
            config.keys.prefix = String::new();
            config
        },
        Arc::new(|_| {}),
    );
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    let info = ws.action_info(Action::SendPrefix, pane);
    assert_eq!(info.unavailable, Some(Unavailable::NoPrefix));
    assert!(!ws.perform(Action::SendPrefix, pane).unwrap());
    // With no prefix, `ctrl+f` goes to the program as before.
    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    assert!(!ws.key_is_bound(&ctrl_f));
    assert!(ws.key(pane, &ctrl_f).unwrap());
    assert!(!ws.prefix_pending());
}

#[test]
fn prefix_question_requests_the_shortcuts_overlay_on_us_and_nordic_layouts() {
    let mut h = Harness::defaults("read x", "set /p x=");
    let (window, pane) = h.window();
    let _ = h.ws.poll_events();

    for question in [
        // US layout: Shift+/ types "?".
        KeyEvent {
            unshifted: Some('/'),
            text: Some("?".to_owned()),
            ..KeyEvent::press(KeyCode::Slash, Mods::SHIFT)
        },
        // Finnish/Nordic layout: Shift++ types "?".
        KeyEvent {
            unshifted: Some('+'),
            text: Some("?".to_owned()),
            ..KeyEvent::press(KeyCode::Minus, Mods::SHIFT)
        },
    ] {
        h.prefix(pane);
        assert!(h.ws.key_is_bound(&question));
        assert!(h.event(pane, question));
        assert!(!h.ws.prefix_pending());
        let events = h.ws.poll_events();
        assert!(
            events.contains(&WorkspaceEvent::Ui {
                window,
                ui: pytty_core::AppUi::ShortcutsOverlay,
            }),
            "expected ShortcutsOverlay UI event, got {events:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn prefix_ctrl_digit_moves_tab_to_space() {
    let mut h = Harness::defaults("read x", "");
    let (window, pane) = h.window();
    let ctrl_2 = KeyEvent {
        unshifted: Some('2'),
        text: None,
        ..KeyEvent::press(KeyCode::Digit2, Mods::CTRL)
    };

    // Without spaces, the sequence is swallowed and does not reach the program.
    h.prefix(pane);
    assert!(h.ws.key_is_bound(&ctrl_2));
    assert!(h.event(pane, ctrl_2.clone()));
    assert!(!h.ws.prefix_pending());
    assert!(h.press(pane, KeyCode::KeyQ, Mods::empty(), "q"));
    h.wait_for(pane, "q");
    let screen = h.screen(pane);
    assert!(!screen.contains('2'), "{screen:?}");

    // With spaces enabled, open a second space, switch back to space 1, add a second tab,
    // and move the active tab to space 2 with prefix+ctrl+2.
    h.ws.set_shows_spaces(true);
    assert!(h.ws.perform(Action::NewSpace, pane).unwrap());
    let pane_s2 = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::SelectSpace(1), pane_s2).unwrap());
    let pane_s1 = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::NewTab, pane_s1).unwrap());
    let active_s1 = h.ws.focused_pane(window).unwrap();
    let spaces = h.ws.spaces(window).unwrap().spaces;
    assert_eq!(spaces[0].tabs.len(), 2);
    assert_eq!(spaces[1].tabs.len(), 1);

    h.prefix(active_s1);
    assert!(h.ws.key_is_bound(&ctrl_2));
    assert!(h.event(active_s1, ctrl_2));
    assert!(!h.ws.prefix_pending());
    let snapshot = h.ws.spaces(window).unwrap();
    assert_eq!(snapshot.active_space, 0);
    assert_eq!(snapshot.spaces[0].tabs.len(), 1);
    assert_eq!(snapshot.spaces[1].tabs.len(), 2);
}

#[cfg(unix)]
fn wait_for_agent_panes(h: &mut Harness, window: WindowId, count: usize) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        h.ws.poll_events();
        if h.ws.agent_panes(window).len() >= count {
            // Drain any remaining StatusChanged events so attention recency has settled.
            h.ws.poll_events();
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {count} agent panes"
        );
        let _ = h.woken.recv_timeout(Duration::from_millis(20));
    }
}

#[cfg(unix)]
fn blocked_harness(prefix: &str, extra_bindings: &[(&str, &str)]) -> Harness {
    let mut config = Config::default();
    config.terminal.command = script("printf '\\033]7501;state=blocked\\007'; read x", "")
        .into_iter()
        .map(str::to_owned)
        .collect();
    config.keys.prefix = prefix.to_owned();
    config.sidebar.agents_scope = pytty_core::AgentsScope::All;
    config.sidebar.agents_sort = pytty_core::AgentsSort::Priority;
    for &(shortcut, action) in extra_bindings {
        config
            .keybindings
            .insert(shortcut.to_owned(), action.to_owned());
    }
    let (wake, woken) = mpsc::channel();
    let (ws, problems) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");
    Harness { ws, woken }
}

/// Consecutive `prefix+space` sequences cycle through priority agent panes.
#[cfg(unix)]
#[test]
fn consecutive_prefix_space_cycles_through_agent_panes() {
    let mut h = blocked_harness("ctrl+f", &[]);
    let (window, a) = h.window();
    assert!(h.ws.perform(Action::NewTab, a).unwrap());
    let b = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::NewTab, b).unwrap());
    wait_for_agent_panes(&mut h, window, 3);
    let order: Vec<PaneId> = h.ws.agent_panes(window).iter().map(|r| r.pane).collect();
    let [p1, p2, p3] = [order[0], order[1], order[2]];
    assert!(h.ws.focus_pane(p1));
    h.ws.poll_events();

    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    let ctrl_left = KeyEvent::press(KeyCode::ControlLeft, Mods::CTRL);
    let space = KeyEvent::text(KeyCode::Space, Mods::empty(), " ");

    // Three consecutive `prefix+space` sequences visit p2, p3, then wrap to p1.
    let mut visited = Vec::new();
    let mut cur = p1;
    for _ in 0..3 {
        assert!(h.event(cur, ctrl_f.clone()));
        assert!(h.event(cur, release(ctrl_f.clone())));
        let _ = h.event(cur, release(ctrl_left.clone()));
        assert!(h.ws.prefix_pending());
        assert!(h.event(cur, space.clone()));
        assert!(!h.ws.prefix_pending(), "released prefix hides indicator");
        assert!(h.event(cur, release(space.clone())));
        cur = h.ws.focused_pane(window).unwrap();
        visited.push(cur);
    }
    assert_eq!(visited, [p2, p3, p1]);
}

/// Holding `Ctrl+F` together or holding `Ctrl` after tapping `F` lets repeated `Space`
/// presses cycle through agent panes while keeping the prefix indicator visible across
/// panes and windows until `Ctrl` is released.
#[cfg(unix)]
#[test]
fn held_modified_prefix_cycles_and_keeps_indicator_across_windows() {
    let mut h = blocked_harness("ctrl+f", &[]);
    let (w1, a) = h.window();
    assert!(h.ws.perform(Action::NewTab, a).unwrap());
    wait_for_agent_panes(&mut h, w1, 2);
    let (w2, _) = h.window();
    wait_for_agent_panes(&mut h, w1, 3);
    let full_order: Vec<(WindowId, PaneId)> =
        h.ws.agent_panes(w1)
            .iter()
            .map(|r| (r.window, r.pane))
            .collect();
    let (start_win, start_pane) = full_order[0];
    let (second_win, second_pane) = full_order[1];
    let (third_win, third_pane) = full_order[2];
    for &win in &[w1, w2] {
        h.ws.set_window_focused(win, win == start_win);
    }
    assert!(h.ws.focus_pane(start_pane));
    h.ws.poll_events();

    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    let ctrl_space = KeyEvent::text(KeyCode::Space, Mods::CTRL, " ");
    let ctrl_up = release(KeyEvent::press(KeyCode::ControlLeft, Mods::empty()));
    let mut saw_cross_window = false;

    // Variant 1: hold Ctrl, tap F and release F, then tap Space twice.
    assert!(h.event(start_pane, ctrl_f.clone()));
    assert!(h.event(start_pane, release(ctrl_f.clone())));
    assert!(h.ws.prefix_pending());
    let _ = h.ws.poll_events();

    assert!(h.event(start_pane, ctrl_space.clone()));
    assert_eq!(h.ws.focused_pane(second_win), Some(second_pane));
    assert!(
        h.ws.prefix_pending(),
        "indicator stays visible while Ctrl held"
    );
    assert_eq!(
        h.ws.pending_sequence_label().as_deref(),
        Some(h.label("ctrl+f").as_str())
    );
    assert!(h.ws.key_is_bound(&ctrl_space));
    assert!(
        !h.ws
            .key_is_bound(&KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a")),
        "unrelated key is not bound while held-prefix cycle is active"
    );
    let events = h.ws.poll_events();
    if second_win != start_win {
        saw_cross_window = true;
        assert!(events.contains(&WorkspaceEvent::ActivateWindow(second_win)));
        let pending_events: Vec<(WindowId, bool)> = events
            .iter()
            .filter_map(|e| match e {
                WorkspaceEvent::PrefixPending {
                    window, pending, ..
                } => Some((*window, *pending)),
                _ => None,
            })
            .collect();
        assert_eq!(pending_events, [(start_win, false), (second_win, true)]);
        h.ws.set_window_focused(start_win, false);
        h.ws.set_window_focused(second_win, true);
        assert!(h.ws.prefix_pending());
    }
    assert!(h.event(second_pane, release(ctrl_space.clone())));

    // Second Space advances to third_pane.
    let _ = h.ws.poll_events();
    assert!(h.event(second_pane, ctrl_space.clone()));
    assert_eq!(h.ws.focused_pane(third_win), Some(third_pane));
    let events = h.ws.poll_events();
    if third_win != second_win {
        saw_cross_window = true;
        assert!(events.contains(&WorkspaceEvent::ActivateWindow(third_win)));
        let pending_events: Vec<(WindowId, bool)> = events
            .iter()
            .filter_map(|e| match e {
                WorkspaceEvent::PrefixPending {
                    window, pending, ..
                } => Some((*window, *pending)),
                _ => None,
            })
            .collect();
        assert_eq!(pending_events, [(second_win, false), (third_win, true)]);
        h.ws.set_window_focused(second_win, false);
        h.ws.set_window_focused(third_win, true);
    }
    assert!(
        saw_cross_window,
        "must verify cross-window indicator handoff"
    );
    assert!(h.ws.prefix_pending());
    assert!(h.event(third_pane, release(ctrl_space.clone())));

    // Releasing Ctrl ends the held-prefix indicator in third_win, but preserves the priority cycle.
    let _ = h.event(third_pane, ctrl_up.clone());
    assert!(!h.ws.prefix_pending());
    let hide_events: Vec<(WindowId, bool)> =
        h.ws.poll_events()
            .into_iter()
            .filter_map(|e| match e {
                WorkspaceEvent::PrefixPending {
                    window, pending, ..
                } => Some((window, pending)),
                _ => None,
            })
            .collect();
    assert_eq!(hide_events, [(third_win, false)]);

    // Variant 2: hold Ctrl+F together (F not released) + Space wraps to start_pane, and
    // prefix repeats are swallowed.
    assert!(h.event(third_pane, ctrl_f.clone()));
    assert!(h.event(third_pane, ctrl_space.clone()));
    assert!(h.ws.prefix_pending());
    let events = h.ws.poll_events();
    if start_win != third_win {
        assert!(events.contains(&WorkspaceEvent::ActivateWindow(start_win)));
        h.ws.set_window_focused(third_win, false);
        h.ws.set_window_focused(start_win, true);
    }
    assert_eq!(h.ws.focused_pane(start_win), Some(start_pane));
    assert!(
        h.event(start_pane, repeat(ctrl_f.clone())),
        "prefix repeat swallowed"
    );
    assert!(h.ws.prefix_pending());
    assert!(h.event(start_pane, release(ctrl_space)));
    assert!(h.event(start_pane, release(ctrl_f)));
    assert!(
        h.ws.prefix_pending(),
        "releasing F alone keeps Ctrl hold active"
    );
    let _ = h.event(start_pane, ctrl_up);
    assert!(!h.ws.prefix_pending());
}

/// An explicit `prefix+ctrl+space` binding wins over held-prefix `FirstAgent`.
#[cfg(unix)]
#[test]
fn explicit_prefix_ctrl_space_binding_takes_precedence() {
    let mut h = blocked_harness("ctrl+f", &[("prefix+ctrl+space", "new_tab")]);
    let (window, p1) = h.window();
    assert!(h.ws.perform(Action::NewTab, p1).unwrap());
    let p2 = h.ws.focused_pane(window).unwrap();
    wait_for_agent_panes(&mut h, window, 2);
    assert!(h.ws.focus_pane(p1));
    assert_eq!(h.tabs(window), 2);

    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    let ctrl_space = KeyEvent::text(KeyCode::Space, Mods::CTRL, " ");
    assert!(h.event(p1, ctrl_f));
    assert!(h.event(p1, ctrl_space));
    assert!(!h.ws.prefix_pending());
    assert_eq!(h.tabs(window), 3, "prefix+ctrl+space ran new_tab");
    assert_ne!(h.ws.focused_pane(window), Some(p2));
}

/// Holding a single-key prefix (`f12`) lets repeated `Space` presses cycle with the
/// indicator visible until `f12` is released; releasing `f12` before `Space` does not arm
/// held-prefix mode.
#[cfg(unix)]
#[test]
fn held_single_key_prefix_cycles_until_release() {
    let mut h = blocked_harness("f12", &[]);
    let (window, a) = h.window();
    assert!(h.ws.perform(Action::NewTab, a).unwrap());
    let b = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::NewTab, b).unwrap());
    wait_for_agent_panes(&mut h, window, 3);
    let order: Vec<PaneId> = h.ws.agent_panes(window).iter().map(|r| r.pane).collect();
    let [p1, p2, p3] = [order[0], order[1], order[2]];
    assert!(h.ws.focus_pane(p1));
    h.ws.poll_events();

    let f12 = KeyEvent::press(KeyCode::F12, Mods::empty());
    let space = KeyEvent::text(KeyCode::Space, Mods::empty(), " ");

    // Hold F12 down, tap Space twice.
    assert!(h.event(p1, f12.clone()));
    assert!(h.event(p1, space.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(p2));
    assert!(h.ws.prefix_pending());
    assert!(h.event(p2, release(space.clone())));
    assert!(h.event(p2, repeat(f12.clone())), "prefix repeat swallowed");

    assert!(h.event(p2, space.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(p3));
    assert!(h.ws.prefix_pending());
    assert!(h.event(p3, release(space.clone())));

    // Releasing F12 ends the held-prefix indicator and is swallowed by consumed_keys.
    assert!(h.event(p3, release(f12.clone())));
    assert!(!h.ws.prefix_pending());

    // Tap and release F12, then press Space: cycles to p1 and hides indicator immediately.
    assert!(h.event(p3, f12.clone()));
    assert!(h.event(p3, release(f12)));
    assert!(h.event(p3, space.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(p1));
    assert!(
        !h.ws.prefix_pending(),
        "released single-key prefix does not arm hold"
    );
    assert!(h.event(p1, release(space)));
}

/// A non-Space key (or plain Space after a missed Ctrl release) clears `held_prefix_cycle`,
/// hides the indicator, and reaches the terminal cleanly.
#[cfg(unix)]
#[test]
fn non_space_key_or_missed_ctrl_release_clears_held_prefix_and_reaches_terminal() {
    let mut h = blocked_harness("ctrl+f", &[]);
    let (window, a) = h.window();
    assert!(h.ws.perform(Action::NewTab, a).unwrap());
    wait_for_agent_panes(&mut h, window, 2);
    let order: Vec<PaneId> = h.ws.agent_panes(window).iter().map(|r| r.pane).collect();
    let [p1, p2] = [order[0], order[1]];
    assert!(h.ws.focus_pane(p1));
    h.ws.poll_events();

    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    let ctrl_space = KeyEvent::text(KeyCode::Space, Mods::CTRL, " ");
    let plain_space = KeyEvent::text(KeyCode::Space, Mods::empty(), " ");

    // Arm held-prefix cycle on p2, then simulate missed Ctrl release by sending plain Space.
    assert!(h.event(p1, ctrl_f.clone()));
    assert!(h.event(p1, release(ctrl_f.clone())));
    assert!(h.event(p1, ctrl_space.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(p2));
    assert!(h.ws.prefix_pending());
    assert!(h.event(p2, release(ctrl_space.clone())));

    // Plain Space (no Ctrl) heals the missed release, hides indicator, and goes to terminal.
    assert!(!h.ws.key_is_bound(&plain_space));
    assert!(h.event(p2, plain_space));
    assert!(!h.ws.prefix_pending());
    assert_eq!(h.ws.focused_pane(window), Some(p2));
    assert!(h.press(p2, KeyCode::KeyZ, Mods::empty(), "Z"));
    h.wait_for(p2, " Z");

    // Re-arm and press an unrelated letter: clears indicator and types the letter.
    assert!(h.event(p2, ctrl_f.clone()));
    assert!(h.event(p2, release(ctrl_f)));
    assert!(h.event(p2, ctrl_space.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(p1));
    assert!(h.ws.prefix_pending());
    assert!(h.event(p1, release(ctrl_space)));
    assert!(h.press(p1, KeyCode::KeyQ, Mods::empty(), "Q"));
    assert!(!h.ws.prefix_pending());
    h.wait_for(p1, "Q");
}

/// Holding `Space` down after `prefix` repeats `FirstAgent` across panes and never leaks
/// `Space` into the terminal.
#[cfg(unix)]
#[test]
fn holding_space_after_prefix_repeats_first_agent() {
    let mut h = blocked_harness("ctrl+f", &[]);
    let (window, a) = h.window();
    assert!(h.ws.perform(Action::NewTab, a).unwrap());
    let b = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::NewTab, b).unwrap());
    wait_for_agent_panes(&mut h, window, 3);
    let order: Vec<PaneId> = h.ws.agent_panes(window).iter().map(|r| r.pane).collect();
    let [p1, p2, p3] = [order[0], order[1], order[2]];
    assert!(h.ws.focus_pane(p1));
    h.ws.poll_events();

    let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    let space = KeyEvent::text(KeyCode::Space, Mods::empty(), " ");

    assert!(h.event(p1, ctrl_f.clone()));
    assert!(h.event(p1, release(ctrl_f)));
    assert!(h.event(p1, space.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(p2));

    // On Linux GTK the first repeat in the newly focused pane arrives as a Press.
    assert!(h.ws.key_is_bound(&space));
    assert!(h.event(p2, space.clone()));
    assert_eq!(h.ws.focused_pane(window), Some(p3));

    // Subsequent repeat wraps around back to p1.
    assert!(h.event(p3, repeat(space.clone())));
    assert_eq!(h.ws.focused_pane(window), Some(p1));
    assert!(h.event(p1, release(space)));

    // Nothing leaked into p1.
    assert!(h.press(p1, KeyCode::KeyZ, Mods::empty(), "Z"));
    h.wait_for(p1, "Z");
    assert!(!h.screen(p1).contains(" Z"), "{}", h.screen(p1));
}
