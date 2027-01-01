//! Broadcast input with real programs (sh, or cmd.exe on Windows) reading what is typed:
//! input in a pane of the group reaches every pane of it, input elsewhere only its own pane.

mod common;

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::{script, settle, without_pty};
use pytty_core::workspace::AppUi;
use pytty_core::{
    Action, Broadcast, Config, Direction, Frame, KeyAction, KeyCode, KeyEvent, Mods, Notify,
    PaneId, PasteOutcome, TabId, WindowId, Workspace, WorkspaceEvent,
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

    /// `two_tabs` with the first tab on screen and a pane `p` pinned (seen in every tab).
    fn two_tabs_and_a_pinned_pane(&mut self) -> (WindowId, [PaneId; 4], [TabId; 2]) {
        let (window, [a, b, c], tabs) = self.two_tabs();
        let ws = &mut self.ws;
        assert!(ws.perform(Action::Split(Direction::Down), c).unwrap());
        let p = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::PinPane, p).unwrap());
        assert_eq!(ws.pinned_panes(window), [p]);
        assert!(ws.perform(Action::SelectTab(1), a).unwrap());
        ws.focus_pane(a);
        assert_eq!(ws.focused_pane(window), Some(a));
        (window, [a, b, c, p], tabs)
    }

    /// The default shortcut of `action` on `key`, pressed, repeating or released.
    fn shortcut(&self, action: Action, key: KeyCode, how: KeyAction) -> KeyEvent {
        let chord = self.ws.keybindings().chord_for(action).unwrap();
        KeyEvent {
            action: how,
            ..KeyEvent::press(key, chord.mods)
        }
    }

    /// The chooser as its rows' ids, the ones in effect marked `+`; `-` is a separator.
    fn choices(&self, pane: PaneId) -> Vec<String> {
        self.ws
            .broadcast_choices(pane)
            .into_iter()
            .map(|choice| match choice {
                Some(info) if info.checked => format!("+{}", info.id),
                Some(info) => info.id,
                None => "-".to_owned(),
            })
            .collect()
    }

    /// The chooser requests among the events so far.
    fn choosers(&mut self) -> Vec<PaneId> {
        self.ws
            .poll_events()
            .into_iter()
            .filter_map(|event| match event {
                WorkspaceEvent::Ui {
                    ui: AppUi::BroadcastChooser(pane),
                    ..
                } => Some(pane),
                _ => None,
            })
            .collect()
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
                settle();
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
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::tab(tabs[0])));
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
        Some(&Broadcast::Tabs {
            tabs: tabs.to_vec(),
            pinned: false
        })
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

    // A source in no group starts its tab's group, which it alone sends to.
    let tab = h.ws.snapshot(window).unwrap().tabs[0].id;
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::tab(tab)));
    assert_eq!(h.ws.broadcast_source(), Some(a));
    assert!(h.checked(Action::BroadcastSource, a) && !h.checked(Action::BroadcastSource, b));
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    assert_eq!(h.ws.broadcast_source(), None);
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::tab(tab)),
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
    let bracketed = pytty_core::SpawnOptions {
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

/// What the shortcut starts: the panes of the tab on screen type together, typed and pasted;
/// the other tab and the pinned pane get nothing until the chooser's choices add them.
#[test]
fn the_shortcut_reaches_only_the_tab_on_screen() {
    if without_pty() {
        return;
    }
    let mut h = Harness::new();
    let (window, [a, b, c, p], tabs) = h.two_tabs_and_a_pinned_pane();
    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::tab(tabs[0])));
    assert_eq!(
        [a, b, c, p].map(|pane| h.ws.is_broadcasting(pane)),
        [true, true, false, false]
    );
    assert_eq!(
        [a, b, c, p].map(|pane| h.frame(pane).broadcast),
        [true, true, false, false]
    );

    // Each pane gets its input in order: `c` and `p` showing only their own typing means
    // nothing of the tab's ever went there.
    h.type_text(a, "ab");
    assert_eq!(h.ws.paste(b, "cd").unwrap(), PasteOutcome::Pasted);
    h.ws.paste_unchecked(a, "ef").unwrap();
    h.type_text(c, "ij");
    h.type_text(p, "kl");
    h.wait_for(&[a, b], "abcdef");
    h.wait_for(&[c], "ij");
    h.wait_for(&[p], "kl");
    for pane in [c, p] {
        let screen = h.screen(pane);
        assert!(!screen.contains("ab") && !screen.contains("cd"), "{screen}");
    }
    assert!(!h.screen(a).contains("ij") && !h.screen(a).contains("kl"));

    // Also the pinned panes: from the tab to them, and from them to the tab on screen.
    assert!(h.ws.perform(Action::BroadcastPinned, a).unwrap());
    h.type_text(a, "mn");
    h.type_text(p, "op");
    h.wait_for(&[a, b], "abcdefmnop");
    h.wait_for(&[p], "klmnop");
    assert!(!h.screen(c).contains("mn"), "{}", h.screen(c));

    // Also the other tabs.
    assert!(h.ws.perform(Action::BroadcastOtherTabs, a).unwrap());
    h.type_text(a, "qr");
    assert_eq!(h.ws.paste(a, "st").unwrap(), PasteOutcome::Pasted);
    h.wait_for(&[a, b], "abcdefmnopqrst");
    h.wait_for(&[p], "klmnopqrst");
    h.wait_for(&[c], "ijqrst");

    // The pinned panes out again: the tabs still type together.
    assert!(h.ws.perform(Action::BroadcastPinned, a).unwrap());
    h.type_text(c, "uv");
    h.type_text(p, "wx");
    h.wait_for(&[a, b], "abcdefmnopqrstuv");
    h.wait_for(&[p], "klmnopqrstwx");
    assert!(!h.screen(p).contains("uv") && !h.screen(a).contains("wx"));
}

#[test]
fn the_shortcut_toggles_the_tab_and_stops_any_group() {
    let mut h = Harness::new();
    let (window, [a, _, c, p], tabs) = h.two_tabs_and_a_pinned_pane();
    assert!(!h.checked(Action::BroadcastToggle, a));
    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    assert!(h.checked(Action::BroadcastToggle, a) && !h.checked(Action::BroadcastToggle, c));
    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    assert_eq!(h.ws.broadcast(window), None);

    // In a pane outside the group it starts that pane's tab instead.
    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    assert!(h.ws.perform(Action::BroadcastToggle, c).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::tab(tabs[1])));

    // Whatever the pane is part of ends: a wider group, all windows, a source.
    assert!(h.ws.perform(Action::BroadcastWindow, a).unwrap());
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    assert!(h.ws.perform(Action::BroadcastAll, a).unwrap());
    assert!(h.ws.perform(Action::BroadcastToggle, c).unwrap());
    assert_eq!(
        (
            h.ws.broadcast(window),
            h.ws.broadcast_all(),
            h.ws.broadcast_source()
        ),
        (None, false, None)
    );

    // From a pinned pane: the tab on screen and the pinned panes, or it would be left out.
    assert!(h.ws.perform(Action::BroadcastToggle, p).unwrap());
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Tabs {
            tabs: vec![tabs[0]],
            pinned: true
        })
    );
    assert!(h.ws.is_broadcasting(p) && h.ws.is_broadcasting(a) && !h.ws.is_broadcasting(c));
}

#[test]
fn the_chooser_lists_the_scopes_and_their_state() {
    let mut h = Harness::new();
    let (window, [a, _, c, p], tabs) = h.two_tabs_and_a_pinned_pane();
    let rows = |marked: &[&str]| -> Vec<String> {
        [
            "broadcast_tab",
            "broadcast_other_tabs",
            "broadcast_pinned",
            "broadcast_all",
            "-",
            "broadcast_source",
            "-",
            "broadcast_off",
        ]
        .into_iter()
        .map(|id| match marked.contains(&id) {
            true => format!("+{id}"),
            false => id.to_owned(),
        })
        .collect()
    };
    let pick = |h: &mut Harness, id: &str| assert!(h.ws.perform_id(id, a).unwrap(), "{id}");
    let stop = |h: &Harness| h.ws.broadcast_choices(a)[7].as_ref().unwrap().enabled;
    assert_eq!(h.choices(a), rows(&[]));
    assert!(!stop(&h));
    let titles: Vec<String> =
        h.ws.broadcast_choices(a)
            .into_iter()
            .flatten()
            .map(|info| info.title)
            .collect();
    assert_eq!(
        titles[1..3],
        [
            "Broadcast Input Also to Other Tabs of Window",
            "Broadcast Input Also to Pinned Panes"
        ]
    );

    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    assert_eq!(h.choices(a), rows(&["broadcast_tab"]));
    assert!(stop(&h));

    // The pinned panes and the other tabs join and leave independently of each other.
    pick(&mut h, "broadcast_pinned");
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Tabs {
            tabs: vec![tabs[0]],
            pinned: true
        })
    );
    assert_eq!(h.choices(a), rows(&["broadcast_tab", "broadcast_pinned"]));
    pick(&mut h, "broadcast_other_tabs");
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::WINDOW));
    assert_eq!(
        h.choices(a),
        rows(&["broadcast_other_tabs", "broadcast_pinned"])
    );
    assert!(h.checked(Action::BroadcastWindow, a));
    pick(&mut h, "broadcast_pinned");
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Window { pinned: false })
    );
    assert!(h.ws.is_broadcasting(c) && !h.ws.is_broadcasting(p));
    assert!(!h.checked(Action::BroadcastWindow, a));
    pick(&mut h, "broadcast_other_tabs");
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::tab(tabs[0])));

    // Without a group each starts one: the tab with the pinned panes, the tabs.
    pick(&mut h, "broadcast_off");
    pick(&mut h, "broadcast_pinned");
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Tabs {
            tabs: vec![tabs[0]],
            pinned: true
        })
    );
    pick(&mut h, "broadcast_off");
    pick(&mut h, "broadcast_other_tabs");
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Window { pinned: false })
    );

    // Wider and narrower: all windows, only from this pane, the tab alone, stop.
    pick(&mut h, "broadcast_all");
    pick(&mut h, "broadcast_source");
    assert_eq!(
        h.choices(a),
        rows(&["broadcast_other_tabs", "broadcast_all", "broadcast_source"])
    );
    pick(&mut h, "broadcast_tab");
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::tab(tabs[0])));
    pick(&mut h, "broadcast_off");
    assert_eq!(h.choices(a), rows(&[]));

    // Nothing to add in a window without pinned panes.
    assert!(h.ws.perform(Action::PinPane, p).unwrap());
    let pinned = h.ws.action_info(Action::BroadcastPinned, a);
    assert!(!pinned.enabled && !h.ws.perform(Action::BroadcastPinned, a).unwrap());
}

/// A held shortcut: the press toggles at once, the first repeat asks for the chooser
/// without toggling again, and broadcasting is never left off by holding.
#[test]
fn holding_the_shortcut_asks_for_the_chooser() {
    let mut h = Harness::new();
    let (window, [a, _, _, _], tabs) = h.two_tabs_and_a_pinned_pane();
    let key = |h: &Harness, how| h.shortcut(Action::BroadcastToggle, KeyCode::KeyI, how);
    let tab = Broadcast::tab(tabs[0]);
    h.ws.poll_events();

    // A short press: on, and nothing asked.
    assert!(h.ws.key(a, &key(&h, KeyAction::Press)).unwrap());
    assert!(h.ws.key(a, &key(&h, KeyAction::Release)).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&tab));
    assert_eq!(h.choosers(), []);
    // And off again.
    assert!(h.ws.key(a, &key(&h, KeyAction::Press)).unwrap());
    assert!(h.ws.key(a, &key(&h, KeyAction::Release)).unwrap());
    assert_eq!(h.ws.broadcast(window), None);

    // Held while off: on at the press, the chooser at the first repeat, nothing after.
    assert!(h.ws.key(a, &key(&h, KeyAction::Press)).unwrap());
    assert_eq!(h.ws.broadcast(window), Some(&tab));
    assert!(h.ws.key(a, &key(&h, KeyAction::Repeat)).unwrap());
    assert_eq!(h.choosers(), [a]);
    for _ in 0..3 {
        assert!(h.ws.key(a, &key(&h, KeyAction::Repeat)).unwrap());
    }
    assert_eq!(h.choosers(), []);
    assert_eq!(h.ws.broadcast(window), Some(&tab));
    assert!(h.ws.key(a, &key(&h, KeyAction::Release)).unwrap());

    // Held while on: what the press ended comes back (group, all windows, source).
    assert!(h.ws.perform(Action::BroadcastPinned, a).unwrap());
    assert!(h.ws.perform(Action::BroadcastSource, a).unwrap());
    assert!(h.ws.perform(Action::BroadcastAll, a).unwrap());
    let wide = h.ws.broadcast(window).cloned();
    assert!(h.ws.key(a, &key(&h, KeyAction::Press)).unwrap());
    assert_eq!(h.ws.broadcast(window), None);
    assert!(h.ws.key(a, &key(&h, KeyAction::Repeat)).unwrap());
    assert_eq!(
        (
            h.ws.broadcast(window).cloned(),
            h.ws.broadcast_all(),
            h.ws.broadcast_source()
        ),
        (wide, true, Some(a))
    );
    assert_eq!(h.choosers(), [a]);
    assert!(h.ws.key(a, &key(&h, KeyAction::Release)).unwrap());

    // The frontend's own question (macOS asks before its menu bar gets a repeat): a
    // repeat is taken, a press is not; the press itself came through the menu.
    assert!(h.ws.perform(Action::BroadcastOff, a).unwrap());
    assert!(!h.ws.key_held(a, &key(&h, KeyAction::Press)));
    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    assert!(h.ws.key_held(a, &key(&h, KeyAction::Repeat)));
    assert!(h.ws.key_held(a, &key(&h, KeyAction::Repeat)));
    assert_eq!(h.choosers(), [a]);
    assert_eq!(h.ws.broadcast(window), Some(&tab));

    // A repeat with no press of the toggle before it (the key came up) asks for nothing.
    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    h.ws.key(a, &key(&h, KeyAction::Release)).unwrap();
    assert!(h.ws.key_held(a, &key(&h, KeyAction::Repeat)));
    assert_eq!(h.choosers(), []);
}

/// Shortcuts that act once per press do nothing more while held; stepping ones repeat.
#[test]
fn held_shortcuts_repeat_only_where_it_helps() {
    let mut h = Harness::new();
    let (window, [a, ..], _) = h.two_tabs_and_a_pinned_pane();
    let active = |h: &Harness| h.ws.snapshot(window).unwrap().active_tab;
    let tabs = |h: &Harness| h.ws.snapshot(window).unwrap().tabs.len();

    // Select tab 2: the press selects, the repeats are used up and nothing happens.
    let select = |h: &Harness, how| h.shortcut(Action::SelectTab(2), KeyCode::Digit2, how);
    assert!(h.ws.key(a, &select(&h, KeyAction::Press)).unwrap());
    assert_eq!(active(&h), 1);
    h.ws.poll_events();
    for _ in 0..3 {
        assert!(h.ws.key(a, &select(&h, KeyAction::Repeat)).unwrap());
        assert!(h.ws.key_held(a, &select(&h, KeyAction::Repeat)));
    }
    assert_eq!(h.ws.poll_events(), []);
    assert!(!h.ws.key_held(a, &select(&h, KeyAction::Press)));

    // New tab: one per press.
    let new_tab = |h: &Harness, how| h.shortcut(Action::NewTab, KeyCode::KeyT, how);
    let focused = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.key(focused, &new_tab(&h, KeyAction::Press)).unwrap());
    let focused = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.key(focused, &new_tab(&h, KeyAction::Repeat)).unwrap());
    assert_eq!(tabs(&h), 3);

    // Scrolling steps on every repeat, and the repeat is left to the menu.
    let up = h.shortcut(Action::ScrollPageUp, KeyCode::PageUp, KeyAction::Repeat);
    assert_eq!(h.ws.lookup_key(&up), Some(Action::ScrollPageUp));
    assert!(!h.ws.key_held(focused, &up));
}

/// The group follows the layout: a pane pinned out of a tab leaves the tab's group, the
/// pinned panes stay in a group that has them, closed panes and tabs that left are forgotten.
#[test]
fn groups_follow_pins_closes_and_moved_tabs() {
    let mut h = Harness::new();
    let (window, [a, b, c, p], tabs) = h.two_tabs_and_a_pinned_pane();
    let on = |h: &Harness| [a, b, c, p].map(|pane| h.ws.is_broadcasting(pane));
    let striped = |h: &Harness, panes: &[PaneId]| -> Vec<bool> {
        panes.iter().map(|&pane| h.frame(pane).broadcast).collect()
    };
    assert!(h.ws.perform(Action::BroadcastToggle, a).unwrap());
    assert_eq!(on(&h), [true, true, false, false]);

    // Unpinned into the tab on screen, `p` joins its group; pinned again it leaves.
    assert!(h.ws.perform(Action::PinPane, p).unwrap());
    assert_eq!(on(&h), [true, true, false, true]);
    assert_eq!(striped(&h, &[a, p]), [true, true]);
    assert!(h.ws.perform(Action::PinPane, p).unwrap());
    assert_eq!(on(&h), [true, true, false, false]);
    assert_eq!(striped(&h, &[a, p]), [true, false]);

    // In a group with the pinned panes, a pane pinned or unpinned stays in it.
    assert!(h.ws.perform(Action::BroadcastPinned, a).unwrap());
    assert_eq!(on(&h), [true, true, false, true]);
    assert!(h.ws.perform(Action::PinPane, p).unwrap());
    assert_eq!(on(&h), [true, true, false, true]);
    assert!(h.ws.perform(Action::PinPane, p).unwrap());
    assert_eq!(on(&h), [true, true, false, true]);

    // A closed pane is no one's peer; the pinned pane closed, the tab's group goes on.
    h.ws.close_pane(p);
    assert_eq!(h.ws.pinned_panes(window), []);
    assert!(h.ws.is_broadcasting(a) && h.ws.is_broadcasting(b));
    h.ws.close_pane(b);
    assert!(h.ws.is_broadcasting(a));

    // The tab moved to a window of its own takes no group along, and none stays behind.
    let moved = h.ws.move_tab_to(tabs[0], None, 0).unwrap();
    assert_ne!(moved, window);
    assert_eq!(
        (h.ws.broadcast(window), h.ws.broadcast(moved)),
        (None, None)
    );
    assert!(!h.ws.is_broadcasting(a) && !h.frame(a).broadcast);

    // A window's tabs: one that arrives is in the group; a tab closed ends nothing else.
    assert!(h.ws.perform(Action::BroadcastOtherTabs, c).unwrap());
    assert_eq!(h.ws.move_tab_to(tabs[0], Some(window), 0), Some(window));
    assert!(h.ws.is_broadcasting(a) && h.frame(a).broadcast);
    h.ws.close_pane(a);
    assert_eq!(
        h.ws.broadcast(window),
        Some(&Broadcast::Window { pinned: false })
    );
}
