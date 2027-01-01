//! The activity list with real programs: which panes it lists, in which group and order, and
//! where `pane:<id>` goes. Programs report their state with OSC 7501 and OSC 9;4 (sh only:
//! cmd.exe cannot print these sequences); desktop notifications work on every platform.

// Only `script` of the shared helpers is used here.
#[allow(dead_code)]
mod common;

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::script;
use pytty_core::workspace::AppUi;
use pytty_core::{
    Action, ActivityGroup, Config, KeyBindings, Notify, PaletteKind, PaneId, Platform, TabOrder,
    WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Harness {
    /// Panes run a program that waits for a line, so they stay open.
    fn new(tab_order: TabOrder) -> Self {
        let mut config = Config::default();
        config.terminal.command = script("read x", "set /p x=")
            .into_iter()
            .map(str::to_owned)
            .collect();
        config.window.tab_order = tab_order;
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

    /// Poll as a frontend does until `done` is true.
    fn wait_until(&mut self, what: &str, done: impl Fn(&Workspace) -> bool) -> Vec<WorkspaceEvent> {
        let deadline = Instant::now() + TIMEOUT;
        let mut events = Vec::new();
        loop {
            events.extend(self.ws.poll_events());
            if done(&self.ws) {
                return events;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    fn groups(&self) -> Vec<(PaneId, ActivityGroup)> {
        self.ws
            .activity()
            .into_iter()
            .map(|entry| (entry.pane, entry.group))
            .collect()
    }
}

fn pane_id(pane: PaneId) -> String {
    format!("pane:{}", pane.get())
}

#[test]
fn an_empty_list_has_one_disabled_row() {
    let mut h = Harness::new(TabOrder::Manual);
    h.ws.open_window(None).unwrap();
    assert!(h.ws.activity().is_empty());
    for query in ["", "zzzz"] {
        let items = h.ws.activity_items(query);
        assert_eq!(items.len(), 1, "{query:?}: {items:?}");
        assert_eq!(items[0].title, "No pane needs you");
        assert!(!items[0].enabled);
        assert_eq!(items[0].kind, PaletteKind::Pane);
        assert!(!h.ws.run_palette_item(&items[0].id).unwrap_or(false));
    }
}

#[test]
fn show_activity_asks_for_the_list_and_has_no_default_shortcut() {
    let mut h = Harness::new(TabOrder::Manual);
    let window = h.ws.open_window(None).unwrap();
    let pane = h.ws.focused_pane(window).unwrap();
    h.ws.poll_events();
    assert!(h.ws.perform_id("show_activity", pane).unwrap());
    assert!(h.ws.poll_events().contains(&WorkspaceEvent::Ui {
        window,
        ui: AppUi::Activity,
    }));
    // The palette lists it with the other lists of the View category.
    let found = h.ws.palette_items("activity");
    let item = found
        .iter()
        .find(|i| i.id == "action:show_activity")
        .unwrap();
    assert!(item.enabled);
    assert_eq!(item.subtitle, "View");
    // No default shortcut on any platform: it opens from the menu and the palette.
    for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
        assert_eq!(
            KeyBindings::defaults(platform).chord_for(Action::ShowActivity),
            None,
            "{platform:?}"
        );
    }
}

/// A desktop notification of a pane in a second window lists the pane; its item selects the
/// tab, focuses the pane and brings the window to the front. When the user looks at the
/// pane, its notifications go, and so does the item.
#[test]
fn a_pane_item_focuses_the_pane_in_another_window() {
    let mut h = Harness::new(TabOrder::Manual);
    let first = h.ws.open_window(None).unwrap();
    let second = h.ws.open_window(None).unwrap();
    let target = h.ws.focused_pane(second).unwrap();
    assert!(h.ws.perform(Action::NewTab, target).unwrap());
    let other = h.ws.focused_pane(second).unwrap();
    assert_ne!(other, target);
    // A new window is the key one until the frontend says otherwise: the first one is.
    h.ws.set_window_focused(second, false);
    h.ws.set_window_focused(first, true);
    h.ws.poll_events();

    let revision = h.ws.activity_revision();
    let id = h.ws.register_notification(target).unwrap();
    assert_ne!(
        h.ws.activity_revision(),
        revision,
        "a notification changes the list"
    );
    assert_eq!(h.groups(), [(target, ActivityGroup::Notifications)]);
    let entry = &h.ws.activity()[0];
    assert_eq!(
        (entry.window, entry.place.as_str()),
        (second, "Tab 1 in window 2")
    );
    let items = h.ws.activity_items("");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, pane_id(target));
    assert_eq!(items[0].subtitle, "Notifications \u{b7} Tab 1 in window 2");
    assert!(items[0].enabled);

    assert!(h.ws.run_palette_item(&pane_id(target)).unwrap());
    let events = h.ws.poll_events();
    assert!(
        events.contains(&WorkspaceEvent::ActivateWindow(second)),
        "{events:?}"
    );
    assert_eq!(h.ws.snapshot(second).unwrap().active_tab, 0);
    assert_eq!(h.ws.focused_pane(second), Some(target));

    // The frontend brings the window to the front: the pane is in view.
    let revision = h.ws.activity_revision();
    h.ws.set_window_focused(first, false);
    h.ws.set_window_focused(second, true);
    let events = h.ws.poll_events();
    assert!(
        events.contains(&WorkspaceEvent::WithdrawNotifications(vec![id])),
        "{events:?}"
    );
    assert_ne!(
        h.ws.activity_revision(),
        revision,
        "a withdrawal changes the list"
    );
    assert!(h.ws.activity().is_empty());

    // A pane that is gone does nothing; an id that is no number is not an item.
    assert!(!h.ws.run_palette_item("pane:999999").unwrap());
    assert!(h.ws.run_palette_item("pane:x").is_err());
}

/// When a window or a tab before a listed pane closes, the place of the pane changes ("in
/// window 2" goes, "Tab 2" becomes "Tab 1"), so the revision changes.
#[test]
fn a_closed_window_or_tab_changes_the_revision() {
    let mut h = Harness::new(TabOrder::Manual);
    let first = h.ws.open_window(None).unwrap();
    let second = h.ws.open_window(None).unwrap();
    let first_tab = h.ws.focused_pane(second).unwrap();
    assert!(h.ws.perform(Action::NewTab, first_tab).unwrap());
    let pane = h.ws.focused_pane(second).unwrap();
    h.ws.set_window_focused(second, false);
    h.ws.register_notification(pane).unwrap();
    h.ws.poll_events();
    let place = |ws: &Workspace| ws.activity()[0].place.clone();
    assert_eq!(place(&h.ws), "Tab 2 in window 2");

    let revision = h.ws.activity_revision();
    h.ws.close_window(first);
    let events = h.ws.poll_events();
    assert!(
        events.contains(&WorkspaceEvent::WindowClosed(first)),
        "{events:?}"
    );
    assert_ne!(h.ws.activity_revision(), revision, "a window closed");
    assert_eq!(place(&h.ws), "Tab 2");

    let revision = h.ws.activity_revision();
    h.ws.close_pane(first_tab);
    let events = h.ws.poll_events();
    assert!(
        events.contains(&WorkspaceEvent::LayoutChanged(second)),
        "{events:?}"
    );
    assert_ne!(h.ws.activity_revision(), revision, "a tab closed");
    assert_eq!(place(&h.ws), "Tab 1");
}

#[cfg(unix)]
mod reports {
    use super::*;
    use pytty_core::{Event, SpawnOptions};

    impl Harness {
        /// A new tab after `after` whose program prints the OSC `sequence` and waits.
        fn tab_printing(&mut self, after: PaneId, sequence: &str) -> PaneId {
            self.tab_running(after, &format!("{}; read x", osc(sequence)))
        }

        /// A new tab after `after` whose program runs `script` in sh.
        fn tab_running(&mut self, after: PaneId, script: &str) -> PaneId {
            let window = self.ws.window_of(after).unwrap();
            let spawn = SpawnOptions {
                command: Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
                ..SpawnOptions::default()
            };
            assert!(self.ws.perform_with(Action::NewTab, after, &spawn).unwrap());
            self.ws.focused_pane(window).unwrap()
        }
    }

    /// The sh command that prints the OSC `sequence`.
    fn osc(sequence: &str) -> String {
        format!("printf '\\033]{sequence}\\033\\\\'")
    }

    /// The panes of the tabs of `window`, in the order of the tab bar.
    fn tab_panes(ws: &Workspace, window: WindowId) -> Vec<PaneId> {
        let tabs = ws.snapshot(window).unwrap().tabs;
        tabs.iter().map(|t| t.focused).collect()
    }

    /// Three panes report `working`, `error` and `blocked`; the list puts the blocked one
    /// first, then the failed one, then the working one, each in its group.
    #[test]
    fn lists_blocked_failed_and_working_panes_in_that_order() {
        let mut h = Harness::new(TabOrder::Manual);
        let window = h.ws.open_window(None).unwrap();
        let quiet = h.ws.focused_pane(window).unwrap();
        h.ws.poll_events();
        let revision = h.ws.activity_revision();
        // Titles are base64: "Build", "Tests", "Deploy".
        let working = h.tab_printing(quiet, "7501;state=working:title=QnVpbGQ=");
        let failed = h.tab_printing(working, "7501;state=error:title=VGVzdHM=");
        let blocked = h.tab_printing(failed, "7501;state=blocked:kind=permission:title=RGVwbG95");
        h.wait_until("three reports", |ws| ws.activity().len() == 3);

        assert_eq!(
            h.groups(),
            [
                (blocked, ActivityGroup::NeedsYou),
                (failed, ActivityGroup::Failed),
                (working, ActivityGroup::Working),
            ]
        );
        assert_ne!(
            h.ws.activity_revision(),
            revision,
            "reports change the list"
        );
        let items = h.ws.activity_items("");
        let rows: Vec<(&str, &str, &str)> = items
            .iter()
            .map(|i| (i.id.as_str(), i.title.as_str(), i.subtitle.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (
                    pane_id(blocked).as_str(),
                    "Deploy",
                    "Needs you \u{b7} Tab 4"
                ),
                (pane_id(failed).as_str(), "Tests", "Failed \u{b7} Tab 3"),
                (pane_id(working).as_str(), "Build", "Working \u{b7} Tab 2"),
            ]
        );
        assert!(
            items
                .iter()
                .all(|i| i.enabled && i.kind == PaletteKind::Pane)
        );

        // A query filters the titles with the matcher of the palette.
        let found = h.ws.activity_items("test");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].id, pane_id(failed));
        assert_eq!(found[0].matched, [0, 1, 2, 3]);
        assert!(h.ws.activity_items("zzzz").is_empty());

        assert!(h.ws.run_palette_item(&pane_id(failed)).unwrap());
        assert_eq!(h.ws.focused_pane(window), Some(failed));
        assert_eq!(h.ws.snapshot(window).unwrap().active_tab, 2);
    }

    /// With `tab_order = "attention"` the tabs and the list put the same panes first, in the
    /// same order: they use one ranking. The window does not have the keyboard focus: a new
    /// tab ends the result of the pane that the user leaves.
    #[test]
    fn the_list_and_the_attention_tab_order_agree() {
        let mut h = Harness::new(TabOrder::Attention);
        let window = h.ws.open_window(None).unwrap();
        h.ws.set_window_focused(window, false);
        let quiet = h.ws.focused_pane(window).unwrap();
        let done = h.tab_printing(quiet, "7501;state=done");
        let working = h.tab_printing(done, "7501;state=working");
        let failed = h.tab_printing(working, "7501;state=error");
        let blocked = h.tab_printing(failed, "7501;state=blocked:kind=question");
        let expected = [blocked, failed, done, working];
        // The list reads the status at once, but the tabs move only when `poll_events` gives
        // the report of each pane: wait for both orders.
        h.wait_until("four reports and the new tab order", |ws| {
            let listed: Vec<PaneId> = ws.activity().iter().map(|e| e.pane).collect();
            listed == expected && tab_panes(ws, window)[..3] == expected[..3]
        });

        let subtitles: Vec<String> =
            h.ws.activity_items("")
                .into_iter()
                .map(|i| i.subtitle)
                .collect();
        assert_eq!(
            subtitles[..3],
            [
                "Needs you \u{b7} Tab 1",
                "Failed \u{b7} Tab 2",
                "Finished \u{b7} Tab 3"
            ]
        );
    }

    /// OSC 9;4 progress makes a pane Working, also when paused, and Failed in the error
    /// state; an idle program does not need the user.
    #[test]
    fn progress_is_working_or_failed_and_idle_is_not_listed() {
        let mut h = Harness::new(TabOrder::Manual);
        let window = h.ws.open_window(None).unwrap();
        let quiet = h.ws.focused_pane(window).unwrap();
        let idle = h.tab_printing(quiet, "7501;state=idle:title=SWRsZQ==");
        let progress = h.tab_printing(idle, "9;4;1;40");
        let failed = h.tab_printing(progress, "9;4;2;50");
        let paused = h.tab_printing(failed, "9;4;4;60");
        h.wait_until("the progress and the idle reports", |ws| {
            [progress, failed, paused]
                .iter()
                .all(|&pane| ws.session(pane).unwrap().status().progress.is_some())
                && !ws.session(idle).unwrap().status().records.is_empty()
        });
        assert_eq!(
            h.groups(),
            [
                (failed, ActivityGroup::Failed),
                (progress, ActivityGroup::Working),
                (paused, ActivityGroup::Working),
            ]
        );
        let entry = &h.ws.activity()[1];
        assert_eq!(
            entry.title,
            h.ws.pane_title(progress),
            "no record: the pane title"
        );
    }

    /// A report that comes after the layout events changes `activity_revision`, in the
    /// poll that gives the event `reported`, so that an open list reads it again. The
    /// program prints the OSC `sequence` 1 s after its tab opens.
    fn a_later_report_changes_the_revision(sequence: &str, reported: fn(&Event) -> bool) {
        let mut h = Harness::new(TabOrder::Manual);
        let window = h.ws.open_window(None).unwrap();
        let quiet = h.ws.focused_pane(window).unwrap();
        let pane = h.tab_running(quiet, &format!("sleep 1; {}; read x", osc(sequence)));
        h.ws.poll_events();
        let before = h.ws.activity_revision();
        let still = Instant::now() + Duration::from_millis(300);
        while Instant::now() < still {
            h.ws.poll_events();
            assert_eq!(h.ws.activity_revision(), before, "no report yet");
            let _ = h.woken.recv_timeout(Duration::from_millis(20));
        }
        let events = h.wait_until("the report", |ws| ws.activity_revision() != before);
        assert!(
            events.iter().any(|e| matches!(
                e,
                WorkspaceEvent::Pane { pane: p, event } if *p == pane && reported(event)
            )),
            "{events:?}"
        );
    }

    #[test]
    fn a_status_report_changes_the_revision() {
        a_later_report_changes_the_revision("7501;state=working", |e| {
            matches!(e, Event::StatusChanged(_))
        });
    }

    #[test]
    fn a_title_changes_the_revision() {
        a_later_report_changes_the_revision("2;Deploy", |e| matches!(e, Event::TitleChanged(_)));
    }

    #[test]
    fn a_directory_changes_the_revision() {
        a_later_report_changes_the_revision("7;file:///srv/data", |e| {
            matches!(e, Event::CwdChanged(_))
        });
    }

    /// A pane in two groups is listed once, in the group that needs the user most.
    #[test]
    fn a_pane_is_listed_once_in_its_most_urgent_group() {
        let mut h = Harness::new(TabOrder::Manual);
        let window = h.ws.open_window(None).unwrap();
        let quiet = h.ws.focused_pane(window).unwrap();
        let blocked = h.tab_printing(quiet, "7501;state=blocked:kind=auth:msg=TG9nIGluPw==");
        h.ws.focus_pane(quiet);
        h.ws.set_window_focused(window, true);
        h.wait_until("the report", |ws| !ws.activity().is_empty());
        h.ws.register_notification(blocked).unwrap();
        assert_eq!(h.groups(), [(blocked, ActivityGroup::NeedsYou)]);
        // No title in the record: its message, "Log in?".
        assert_eq!(h.ws.activity()[0].title, "Log in?");
    }
}
