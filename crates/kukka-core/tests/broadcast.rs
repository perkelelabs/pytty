//! Broadcast input with real programs (sh, or cmd.exe on Windows) reading what is typed:
//! input in a pane of the group reaches every pane of it, input elsewhere only its own pane.

mod common;

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::{script, without_pty};
use kukka_core::{
    Action, Broadcast, Config, Direction, Frame, KeyCode, KeyEvent, Mods, Notify, PaneId,
    PasteOutcome, TabId, WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Harness {
    /// Panes run a program that reads a line, so what is typed shows (the terminal echoes).
    fn new() -> Self {
        let mut config = Config::default();
        config.terminal.command = script("read x", "set /p x=")
            .into_iter()
            .map(str::to_owned)
            .collect();
        config.clipboard.confirm_paste = true;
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

    /// A window with panes `a` and `b` side by side in one tab and `c` in a second tab.
    fn two_tabs(&mut self) -> (WindowId, [PaneId; 3], [TabId; 2]) {
        let ws = &mut self.ws;
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::Split(Direction::Right), a).unwrap());
        let b = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, b).unwrap());
        let c = ws.focused_pane(window).unwrap();
        let tabs = ws.snapshot(window).unwrap().tabs;
        (window, [a, b, c], [tabs[0].id, tabs[1].id])
    }

    fn screen(&self, pane: PaneId) -> String {
        self.ws.session(pane).unwrap().text(false).unwrap()
    }

    /// Wait until each of `panes` shows `text`.
    fn wait_for(&mut self, panes: &[PaneId], text: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            // Taking the events and rendering, as a frontend does, let the panes notify again.
            self.ws.poll_events();
            for &pane in panes {
                self.frame(pane);
            }
            if panes.iter().all(|&pane| self.screen(pane).contains(text)) {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let screens: Vec<String> = panes.iter().map(|&pane| self.screen(pane)).collect();
            assert!(!left.is_zero(), "no {text:?} on {screens:#?}");
            let _ = self.woken.recv_timeout(left);
        }
    }

    fn type_text(&mut self, pane: PaneId, text: &str) {
        for c in text.chars() {
            let event = KeyEvent::text(KeyCode::Unidentified, Mods::empty(), &c.to_string());
            assert!(self.ws.key(pane, &event).unwrap());
        }
    }

    fn frame(&self, pane: PaneId) -> Frame {
        let mut frame = Frame::default();
        self.ws
            .session(pane)
            .unwrap()
            .fill_frame(&mut frame)
            .unwrap();
        frame
    }

    fn checked(&self, action: Action, pane: PaneId) -> bool {
        self.ws.action_info(action, pane).checked
    }
}

#[test]
fn broadcast_actions_toggle_groups() {
    let mut h = Harness::new();
    let (window, [a, b, c], tabs) = h.two_tabs();
    assert_eq!(h.ws.broadcast(window), None);
    assert!(!h.ws.action_info(Action::BroadcastOff, a).enabled);

    // A tab's panes type together; each tab toggled on is a group of its own.
    assert!(h.ws.perform(Action::BroadcastTab, a).unwrap());
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Tabs(vec![tabs[0]]))
    );
    assert!(h.ws.is_broadcasting(a) && h.ws.is_broadcasting(b) && !h.ws.is_broadcasting(c));
    assert!(h.checked(Action::BroadcastTab, b) && !h.checked(Action::BroadcastTab, c));
    assert!(h.ws.action_info(Action::BroadcastOff, c).enabled);
    // Their frames carry the indicator.
    assert_eq!(
        [a, b, c].map(|pane| h.frame(pane).broadcast),
        [true, true, false]
    );
    assert!(h.ws.perform(Action::BroadcastTab, c).unwrap());
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Tabs(tabs.to_vec()))
    );

    // Toggling a pane turns its group into chosen panes, without it.
    assert!(h.ws.perform(Action::BroadcastPane, b).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::Panes(vec![a])));
    assert!(h.checked(Action::BroadcastPane, a) && !h.checked(Action::BroadcastPane, b));
    assert!(h.ws.perform(Action::BroadcastPane, c).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::Panes(vec![a, c])));

    // The whole window, toggled on and off.
    assert!(h.ws.perform(Action::BroadcastWindow, b).unwrap());
    assert!(h.ws.is_broadcasting(b) && h.checked(Action::BroadcastWindow, c));
    assert!(h.frame(c).broadcast);
    assert!(h.ws.perform(Action::BroadcastWindow, b).unwrap());
    assert_eq!(h.ws.broadcast(window), None);
    assert!(!h.frame(c).broadcast);
    assert!(!h.ws.perform(Action::BroadcastOff, b).unwrap());

    // Picked on a pane that is not focused (a context menu), the focused pane joins.
    assert_eq!(h.ws.focused_pane(window), Some(c));
    assert!(h.ws.perform(Action::BroadcastPane, a).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::Panes(vec![a, c])));

    // Closed panes leave the group; a group of none ends.
    h.ws.close_pane(c);
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::Panes(vec![a])));
    assert!(h.ws.set_broadcast(window, Some(Broadcast::Panes(vec![c]))));
    assert_eq!(h.ws.broadcast(window), None);
    assert!(!h.ws.set_broadcast(window, None));
}

#[test]
fn typing_and_pasting_reach_the_group() {
    if without_pty() {
        return;
    }
    let mut h = Harness::new();
    let (window, [a, b, c], _) = h.two_tabs();
    h.ws.poll_events();
    assert!(h.ws.perform(Action::BroadcastTab, a).unwrap());
    assert!(
        h.ws.poll_events()
            .contains(&WorkspaceEvent::LayoutChanged(window))
    );

    // From a pane of the group to all of it; from outside only to itself. Each pane gets
    // its input in order, so `c` showing "cd" alone means "ab" never went there.
    h.type_text(a, "ab");
    h.type_text(c, "cd");
    h.wait_for(&[a, b], "ab");
    h.wait_for(&[c], "cd");
    assert!(!h.screen(c).contains("ab"), "{}", h.screen(c));
    assert_eq!(h.ws.paste(b, "ef").unwrap(), PasteOutcome::Pasted);
    h.ws.paste_unchecked(a, "gh").unwrap();
    h.wait_for(&[a, b], "abefgh");

    assert!(h.ws.perform(Action::BroadcastWindow, c).unwrap());
    h.type_text(c, "ij");
    h.wait_for(&[a, b], "abefghij");
    h.wait_for(&[c], "cdij");

    // With `a` the source, `b`'s typing stays in `b`, and `a`'s reaches all of them.
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    h.type_text(b, "kl");
    h.type_text(a, "mn");
    h.wait_for(&[a], "abefghijmn");
    h.wait_for(&[b], "abefghijklmn");
    h.wait_for(&[c], "cdijmn");

    // All windows: typing in another window reaches this one too.
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    let other = h.ws.open_window(None).unwrap();
    let d = h.ws.focused_pane(other).unwrap();
    assert!(h.ws.perform(Action::BroadcastAll, d).unwrap());
    h.type_text(d, "op");
    h.wait_for(&[a], "abefghijmnop");
    h.wait_for(&[c], "cdijmnop");
    h.wait_for(&[d], "op");
}

#[test]
fn all_windows_and_a_source() {
    let mut h = Harness::new();
    let (window, [a, b, c], _) = h.two_tabs();
    let other = h.ws.open_window(None).unwrap();
    let d = h.ws.focused_pane(other).unwrap();

    // Every pane of every window, also of windows opened later.
    assert!(h.ws.perform(Action::BroadcastAll, d).unwrap());
    assert!(h.ws.broadcast_all() && h.checked(Action::BroadcastAll, a));
    assert!([a, b, c, d].iter().all(|&pane| h.ws.is_broadcasting(pane)));
    assert_eq!([a, d].map(|pane| h.frame(pane).broadcast), [true, true]);
    let later = h.ws.open_window(None).unwrap();
    let e = h.ws.focused_pane(later).unwrap();
    assert!(h.ws.is_broadcasting(e) && h.frame(e).broadcast);
    assert!(h.ws.perform(Action::BroadcastOff, a).unwrap());
    assert!(!h.ws.broadcast_all() && !h.frame(d).broadcast);

    // A source in no group starts its window's group, which it alone sends to.
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::Window));
    assert_eq!(h.ws.broadcast_source(), Some(a));
    assert!(h.checked(Action::BroadcastSource, a) && !h.checked(Action::BroadcastSource, b));
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    assert_eq!(h.ws.broadcast_source(), None);
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Window),
        "the group stays"
    );
    // Off ends the group and its source.
    assert!(h.ws.perform(Action::BroadcastSource, b).unwrap());
    assert!(h.ws.perform(Action::BroadcastOff, a).unwrap());
    assert_eq!(
        (h.ws.broadcast(window), h.ws.broadcast_source()),
        (None, None)
    );
    assert!(!h.ws.action_info(Action::BroadcastOff, a).enabled);
}

#[cfg(unix)]
#[test]
fn pasting_asks_when_any_pane_of_the_group_would() {
    let mut h = Harness::new();
    let window = h.ws.open_window(None).unwrap();
    let a = h.ws.focused_pane(window).unwrap();
    // `b` turns bracketed paste on, where newlines are safe; in `a` they would run `read`.
    let bracketed = kukka_core::SpawnOptions {
        command: Some(
            script("printf '\\033[?2004hready'; read x", "")
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ),
        ..Default::default()
    };
    assert!(
        h.ws.perform_with(Action::Split(Direction::Right), a, &bracketed)
            .unwrap()
    );
    let b = h.ws.focused_pane(window).unwrap();
    h.wait_for(&[b], "ready");
    assert!(h.ws.session(b).unwrap().paste_is_safe("x\ny"));
    assert!(!h.ws.session(a).unwrap().paste_is_safe("x\ny"));

    assert!(h.ws.perform(Action::BroadcastTab, b).unwrap());
    assert_eq!(
        h.ws.paste(b, "x\ny").unwrap(),
        PasteOutcome::NeedsConfirmation
    );
    // Nothing was pasted anywhere: what is typed next starts each line.
    h.type_text(b, "zz");
    h.wait_for(&[a, b], "zz");
    assert!(!h.screen(a).contains('x') && h.screen(b).contains("readyzz"));
}
