//! Which windows the next launch restores, with real programs: the windows open at quit,
//! or the last window when the user closed it and the app ended with it (not on macOS,
//! where the app stays open).
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pytty_core::config::RestoredFrame;
use pytty_core::window_placement::{PlaceReport, Stack, WindowPlace, WindowScreen, WindowTarget};
use pytty_core::workspace::{AppUi, SavedPinned, SavedTab, WindowFrame, WindowState};
use pytty_core::{
    Action, AgentsSort, Config, Direction, Frame, LayoutNodeKind, Notify, PaneId,
    SIDEBAR_SPLIT_MAX, SIDEBAR_SPLIT_MIN, SIDEBAR_WIDTH, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN,
    WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);
/// Linux and Windows end the app when its last window closes; macOS keeps it open.
const KEEPS_LAST_WINDOW: bool = !cfg!(target_os = "macos");
/// The shell reports a running command (OSC 133 C) that never ends: the pane is busy.
const BUSY: &str = "printf '\\033]133;C\\007'; read x";

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
    dir: PathBuf,
}

/// A workspace whose panes run `sh -c script`, and its notifications.
fn workspace(script: &str, config: impl FnOnce(&mut Config)) -> (Workspace, mpsc::Receiver<()>) {
    let mut cfg = Config::default();
    cfg.terminal.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
    config(&mut cfg);
    let (wake, woken) = mpsc::channel();
    let (ws, problems) = Workspace::new(
        cfg,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");
    (ws, woken)
}

impl Harness {
    /// See [`workspace`]; the state directory is a new temporary one.
    fn new(name: &str, script: &str, config: impl FnOnce(&mut Config)) -> Self {
        let (ws, woken) = workspace(script, config);
        let dir = std::env::temp_dir().join(format!("pytty-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self { ws, woken, dir }
    }

    /// A window with `tabs` tabs; the first tab of a three-tab window has a split.
    fn window(&mut self, tabs: usize) -> (WindowId, Vec<PaneId>) {
        let ws = &mut self.ws;
        let window = ws.open_window(None).unwrap();
        let mut panes = vec![ws.focused_pane(window).unwrap()];
        if tabs == 3 {
            assert!(
                ws.perform(Action::Split(Direction::Right), panes[0])
                    .unwrap()
            );
            panes.push(ws.focused_pane(window).unwrap());
        }
        for _ in 1..tabs {
            assert!(ws.perform(Action::NewTab, panes[0]).unwrap());
            panes.push(ws.focused_pane(window).unwrap());
        }
        (window, panes)
    }

    /// Wait until every pane in `panes` shows `text`.
    fn wait_for(&mut self, panes: &[PaneId], text: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            // Taking the events and rendering, as a frontend does, lets the panes notify again.
            self.ws.poll_events();
            for &pane in panes {
                let mut frame = Frame::default();
                self.ws
                    .session(pane)
                    .unwrap()
                    .fill_frame(&mut frame)
                    .unwrap();
            }
            if panes
                .iter()
                .all(|&pane| screen(&self.ws, pane).contains(text))
            {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no {text:?} in every pane");
            let _ = self.woken.recv_timeout(left);
        }
    }

    /// Wait until a program runs in each pane of `panes`.
    fn wait_busy(&mut self, panes: &[PaneId]) {
        let deadline = Instant::now() + TIMEOUT;
        while !panes
            .iter()
            .all(|&p| self.ws.session(p).is_some_and(|s| s.is_busy()))
        {
            self.ws.poll_events();
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "the panes never became busy");
            let _ = self.woken.recv_timeout(left);
        }
    }

    /// Wait for the busy state of `panes`, perform `action` on the first one and give the
    /// close confirmation `answer`.
    fn close_and_answer(&mut self, action: Action, panes: &[PaneId], answer: bool) {
        self.wait_busy(panes);
        assert!(self.ws.perform(action, panes[0]).unwrap());
        let id = self
            .ws
            .poll_events()
            .into_iter()
            .find_map(|event| match event {
                WorkspaceEvent::Ui {
                    ui: AppUi::ConfirmClose(id),
                    ..
                } => Some(id),
                _ => None,
            })
            .expect("a close confirmation");
        assert!(self.ws.confirm_close(id, answer));
    }

    /// What the next launch gets after a save now: the tab count of each window.
    fn next_launch(&self, contents: bool) -> Vec<usize> {
        self.ws.save_session(&self.dir, contents).unwrap();
        let (mut next, _) = workspace("read x", |_| {});
        next.restore_session(&self.dir)
            .unwrap()
            .into_iter()
            .map(|window| next.snapshot(window).unwrap().tabs.len())
            .collect()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn screen(ws: &Workspace, pane: PaneId) -> String {
    ws.session(pane).unwrap().text(false).unwrap()
}

fn pane_count(ws: &Workspace, window: WindowId) -> usize {
    let tabs = ws.snapshot(window).unwrap().tabs;
    tabs.iter()
        .flat_map(|tab| &tab.nodes)
        .filter(|node| matches!(node.kind, LayoutNodeKind::Pane(_)))
        .count()
}

fn snapshot_files(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".snapshot")
        })
        .count()
}

#[test]
fn the_last_window_closed_by_the_user_comes_back() {
    let mut h = Harness::new(
        "last-window",
        &format!("echo restored-content; {BUSY}"),
        |c| {
            c.restore.contents = true;
        },
    );
    let (window, panes) = h.window(3);
    h.wait_for(&panes, "restored-content");
    let frame = WindowFrame {
        x: 0.0,
        y: 0.0,
        width: 900.0,
        height: 600.0,
    };
    h.ws.set_window_frame(window, frame);
    // The close button with programs running: the user confirms.
    h.close_and_answer(Action::CloseWindow, &panes, true);
    assert!(h.ws.windows().is_empty(), "closed");

    h.ws.save_session(&h.dir, true).unwrap();
    // The next launch runs another program: the screens come from the saved contents.
    let (mut next, _) = workspace("read x", |_| {});
    let windows = next.restore_session(&h.dir).unwrap();
    if !KEEPS_LAST_WINDOW {
        assert!(windows.is_empty(), "macOS: what is open at quit");
        return;
    }
    assert_eq!(windows.len(), 1);
    assert_eq!(next.snapshot(windows[0]).unwrap().tabs.len(), 3);
    assert_eq!(pane_count(&next, windows[0]), 4);
    assert_eq!(next.window_frame(windows[0]), Some(frame));
    let restored: Vec<PaneId> = next.snapshot(windows[0]).unwrap().tabs[0]
        .nodes
        .iter()
        .filter_map(|node| match node.kind {
            LayoutNodeKind::Pane(pane) => Some(pane),
            LayoutNodeKind::Split { .. } => None,
        })
        .collect();
    assert!(
        restored
            .iter()
            .all(|&pane| screen(&next, pane).contains("restored-content")),
        "the screens came back"
    );

    // Saved without contents, the screens of the closed window are not written.
    h.ws.save_session(&h.dir, false).unwrap();
    assert_eq!(snapshot_files(&h.dir), 0);
}

#[test]
fn a_window_closed_while_another_stays_open_does_not_come_back() {
    let mut h = Harness::new("other-open", "read x", |_| {});
    let (_, first) = h.window(2);
    let (_, second) = h.window(1);
    assert!(h.ws.perform(Action::CloseWindow, first[0]).unwrap());
    assert_eq!(h.next_launch(false), [1], "only the open window");
    // Then the last one closes too: it alone comes back.
    assert!(h.ws.perform(Action::CloseWindow, second[0]).unwrap());
    let expected: &[usize] = if KEEPS_LAST_WINDOW { &[1] } else { &[] };
    assert_eq!(h.next_launch(false), expected);
}

#[test]
fn quit_keeps_every_open_window() {
    let mut h = Harness::new("quit", "read x", |_| {});
    let (_, first) = h.window(2);
    h.window(1);
    assert!(h.ws.perform(Action::Quit, first[0]).unwrap());
    assert!(h.ws.poll_events().contains(&WorkspaceEvent::Quit));
    assert_eq!(h.next_launch(false), [2, 1]);
}

#[test]
fn a_cancelled_close_keeps_nothing_aside() {
    let mut h = Harness::new("cancel", BUSY, |_| {});
    let (window, panes) = h.window(1);
    h.close_and_answer(Action::CloseWindow, &panes, false);
    assert_eq!(h.ws.windows(), [window], "still open");
    assert_eq!(h.next_launch(false), [1]);
    // As the hotkey window it is not saved, so a copy kept by the close would show now.
    h.ws.set_hotkey_window(window);
    assert_eq!(h.next_launch(false), [] as [usize; 0]);
}

#[test]
fn a_window_that_ends_with_its_last_pane_does_not_come_back() {
    let mut h = Harness::new("last-pane", "read x", |_| {});
    let (_, first) = h.window(2);
    assert!(h.ws.perform(Action::CloseWindow, first[0]).unwrap());
    // A window opened later replaces the closed one, also when it ends with its last pane.
    let (_, second) = h.window(1);
    assert!(h.ws.perform(Action::ClosePane, second[0]).unwrap());
    assert!(h.ws.windows().is_empty());
    assert_eq!(h.next_launch(false), [] as [usize; 0]);
}

#[test]
fn the_hotkey_window_is_never_saved() {
    let mut h = Harness::new("hotkey", "read x", |_| {});
    let (_, normal) = h.window(2);
    let (hotkey, hotkey_panes) = h.window(1);
    h.ws.set_hotkey_window(hotkey);
    assert_eq!(h.next_launch(false), [2]);
    // The last normal window closes while the hotkey window stays.
    assert!(h.ws.perform(Action::CloseWindow, normal[0]).unwrap());
    let expected: &[usize] = if KEEPS_LAST_WINDOW { &[2] } else { &[] };
    assert_eq!(h.next_launch(false), expected);
    assert!(h.ws.perform(Action::ClosePane, hotkey_panes[0]).unwrap());
    assert_eq!(h.next_launch(false), expected);
}

/// The close confirmation that `perform` or `close_windows` queued: its action and how
/// many busy panes it names.
fn confirmation(
    ws: &mut Workspace,
) -> Option<(pytty_core::workspace::CloseRequestId, Action, usize)> {
    let events = ws.poll_events();
    let mut asked = events.iter().filter_map(|event| match event {
        WorkspaceEvent::Ui {
            ui: AppUi::ConfirmClose(id),
            ..
        } => Some(*id),
        _ => None,
    });
    let id = asked.next()?;
    assert_eq!(asked.next(), None, "one question");
    let request = ws.close_request(id).unwrap();
    Some((id, request.action, request.busy.len()))
}

#[test]
fn the_desktop_closing_every_window_at_once_is_a_quit() {
    // GNOME's dock "Quit" asks each window to close, in one go.
    let mut h = Harness::new("close-all", "read x", |_| {});
    let (first, _) = h.window(2);
    let (second, _) = h.window(1);
    let (third, _) = h.window(3);
    h.ws.close_windows(&[third, first, second]).unwrap();
    assert!(h.ws.poll_events().contains(&WorkspaceEvent::Quit));
    assert_eq!(h.ws.windows().len(), 3, "the frontend quits");
    assert_eq!(h.next_launch(false), [2, 1, 3]);
}

#[test]
fn the_desktop_closing_every_window_asks_once_for_running_programs() {
    let mut h = Harness::new("close-all-busy", BUSY, |_| {});
    let (first, first_panes) = h.window(1);
    let (second, second_panes) = h.window(1);
    h.wait_busy(&[first_panes[0], second_panes[0]]);
    h.ws.close_windows(&[first, second]).unwrap();
    let (id, action, busy) = confirmation(&mut h.ws).expect("a question");
    assert_eq!((action, busy), (Action::Quit, 2));
    assert!(h.ws.confirm_close(id, true));
    assert!(h.ws.poll_events().contains(&WorkspaceEvent::Quit));
    assert_eq!(h.next_launch(false), [1, 1]);
}

#[test]
fn the_desktop_closing_some_windows_closes_each_one() {
    let mut h = Harness::new("close-some", "read x", |_| {});
    let (first, _) = h.window(2);
    let (second, _) = h.window(1);
    h.window(3);
    h.ws.close_windows(&[first, second]).unwrap();
    assert!(!h.ws.poll_events().contains(&WorkspaceEvent::Quit));
    assert_eq!(h.next_launch(false), [3], "closed while another stays open");
}

#[test]
fn one_window_closed_by_the_desktop_is_closed_as_its_close_button_does() {
    let mut h = Harness::new("close-one", "read x", |_| {});
    let (first, _) = h.window(2);
    let (second, _) = h.window(1);
    h.ws.close_windows(&[first]).unwrap();
    assert_eq!(h.ws.windows(), [second]);
    // The last window: the app ends with it, and it comes back.
    h.ws.close_windows(&[second]).unwrap();
    assert!(!h.ws.poll_events().contains(&WorkspaceEvent::Quit));
    assert!(h.ws.windows().is_empty());
    let expected: &[usize] = if KEEPS_LAST_WINDOW { &[1] } else { &[] };
    assert_eq!(h.next_launch(false), expected);
}

#[test]
fn the_hotkey_window_does_not_stop_a_desktop_quit() {
    let mut h = Harness::new("close-all-hotkey", "read x", |_| {});
    let (first, _) = h.window(1);
    let (second, _) = h.window(2);
    let (hotkey, _) = h.window(1);
    h.ws.set_hotkey_window(hotkey);
    // The desktop does not ask the hidden hotkey window.
    h.ws.close_windows(&[first, second]).unwrap();
    assert!(h.ws.poll_events().contains(&WorkspaceEvent::Quit));
    assert_eq!(h.next_launch(false), [1, 2]);
}

#[test]
fn a_maximized_window_comes_back_maximized_with_its_normal_size() {
    let mut h = Harness::new("state", "read x", |_| {});
    let (maximized, _) = h.window(1);
    let (fullscreen, _) = h.window(1);
    let (normal, _) = h.window(1);
    let frame = |width| WindowFrame {
        x: 0.0,
        y: 0.0,
        width,
        height: 600.0,
    };
    for (window, width) in [(maximized, 900.0), (fullscreen, 800.0), (normal, 700.0)] {
        h.ws.set_window_frame(window, frame(width));
    }
    h.ws.set_window_state(maximized, WindowState::Maximized);
    h.ws.set_window_state(fullscreen, WindowState::Fullscreen);
    assert_eq!(h.ws.window_state(normal), WindowState::Normal);

    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    assert!(text.contains("state = \"maximized\""), "{text}");
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap();
    let shown: Vec<_> = restored
        .iter()
        .map(|&w| (next.window_state(w), next.window_frame(w).unwrap().width))
        .collect();
    assert_eq!(
        shown,
        [
            (WindowState::Maximized, 900.0),
            (WindowState::Fullscreen, 800.0),
            (WindowState::Normal, 700.0)
        ]
    );
}

#[test]
fn with_restore_off_a_closed_window_is_not_kept() {
    let mut h = Harness::new("off", "read x", |c| c.restore.enabled = false);
    let (_, panes) = h.window(2);
    assert!(h.ws.perform(Action::CloseWindow, panes[0]).unwrap());
    assert_eq!(h.next_launch(false), [] as [usize; 0]);
}

/// The large screen of issue #35, as the GNOME Shell extension sends it.
fn large() -> WindowScreen {
    WindowScreen {
        connector: "DP-6".into(),
        vendor: "AUS".into(),
        product: "PA32QCV".into(),
        serial: "L1".into(),
        x: 1440.0,
        y: 496.0,
        width: 3008.0,
        height: 1692.0,
        scale: 2.0,
    }
}

/// The laptop screen: its EDID has no serial.
fn laptop() -> WindowScreen {
    WindowScreen {
        connector: "eDP-1".into(),
        vendor: "SDC".into(),
        product: "0x41b3".into(),
        serial: String::new(),
        x: 4448.0,
        y: 788.0,
        width: 1920.0,
        height: 1200.0,
        scale: 1.5,
    }
}

fn frame(x: f64, y: f64, width: f64, height: f64) -> WindowFrame {
    WindowFrame {
        x,
        y,
        width,
        height,
    }
}

/// The target of a window that shows: its place, no place in the order of the windows.
fn target(place: &WindowPlace) -> WindowTarget {
    WindowTarget {
        place: place.clone(),
        stack: None,
    }
}

/// A report of the GNOME Shell extension: the window in the normal state at `frame`.
fn shell(screen: &WindowScreen, frame: WindowFrame, placed: bool) -> PlaceReport {
    PlaceReport::Shell {
        connector: screen.connector.clone(),
        state: WindowState::Normal,
        frame: Some(frame),
        placed,
        workspace: None,
        all_workspaces: false,
        minimized: false,
    }
}

/// A window with a maximized home place on the large screen and a temporary place on the
/// laptop screen, after the dock went away.
fn window_with_two_places(h: &mut Harness) -> (WindowId, WindowPlace, WindowPlace) {
    let (window, _) = h.window(1);
    h.ws.set_screens(vec![large(), laptop()]);
    let home = shell(&large(), frame(565.0, 0.0, 2005.0, 1660.0), false);
    h.ws.report_window_place(window, home);
    let maximized = PlaceReport::Shell {
        connector: "DP-6".into(),
        state: WindowState::Maximized,
        frame: None,
        placed: false,
        workspace: None,
        all_workspaces: false,
        minimized: false,
    };
    h.ws.report_window_place(window, maximized);
    assert_eq!(h.ws.set_screens(vec![laptop()]), []);
    let away = shell(&laptop(), frame(100.0, 50.0, 1200.0, 800.0), false);
    h.ws.report_window_place(window, away);
    let home = WindowPlace {
        state: WindowState::Maximized,
        frame: Some(frame(565.0, 0.0, 2005.0, 1660.0)),
        screen: Some(large()),
        ..WindowPlace::default()
    };
    let away = WindowPlace {
        state: WindowState::Normal,
        frame: Some(frame(100.0, 50.0, 1200.0, 800.0)),
        screen: Some(laptop()),
        ..WindowPlace::default()
    };
    assert_eq!(h.ws.window_home(window).as_ref(), Some(&home));
    assert_eq!(h.ws.window_away(window).as_ref(), Some(&away));
    (window, home, away)
}

#[test]
fn a_window_comes_back_with_its_home_place_and_its_temporary_place() {
    let mut h = Harness::new("places", "read x", |_| {});
    let (_, home, away) = window_with_two_places(&mut h);
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    for table in [
        "[windows.screen]",
        "[windows.away.frame]",
        "[windows.away.screen]",
    ] {
        assert!(text.contains(table), "{text}");
    }
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(next.window_home(restored[0]), Some(home.clone()));
    assert_eq!(next.window_away(restored[0]), Some(away));
    // macOS and Windows read the home place as before.
    assert_eq!(next.window_frame(restored[0]), home.frame);
    assert_eq!(next.window_state(restored[0]), WindowState::Maximized);
}

/// A session file of a pytty from before the two places.
const OLDER_FILE: &str = r#"version = 1

[[windows]]
active_tab = 0
font_size = 11.0

[windows.frame]
x = 0.0
y = 0.0
width = 2005.0
height = 1660.0

[[windows.tabs]]
zoomed = false

[[windows.tabs.nodes]]
kind = "pane"
focused = true
"#;

#[test]
fn a_file_of_an_older_pytty_gives_a_home_place_without_a_screen() {
    let h = Harness::new("older-file", "read x", |_| {});
    std::fs::create_dir_all(&h.dir).unwrap();
    std::fs::write(h.dir.join("session.toml"), OLDER_FILE).unwrap();
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(restored.len(), 1);
    let home = WindowPlace {
        state: WindowState::Normal,
        frame: Some(frame(0.0, 0.0, 2005.0, 1660.0)),
        screen: None,
        ..WindowPlace::default()
    };
    assert_eq!(next.window_home(restored[0]), Some(home));
    assert_eq!(next.window_away(restored[0]), None);
}

/// `SavedSession` and `SavedWindow` as a pytty from before the two places has them.
#[derive(serde::Deserialize)]
struct OlderSession {
    version: u32,
    #[serde(default)]
    windows: Vec<OlderWindow>,
}

#[derive(serde::Deserialize)]
struct OlderWindow {
    active_tab: usize,
    font_size: f32,
    #[serde(default)]
    state: WindowState,
    #[serde(default)]
    frame: Option<WindowFrame>,
    #[serde(default)]
    pinned: Option<SavedPinned>,
    tabs: Vec<SavedTab>,
}

#[test]
fn an_older_pytty_reads_the_home_place_of_a_new_file() {
    let mut h = Harness::new("newer-file", "read x", |_| {});
    let (_, home, _) = window_with_two_places(&mut h);
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    let older: OlderSession = toml::from_str(&text).unwrap();
    assert_eq!(older.version, 1);
    let window = &older.windows[0];
    assert_eq!(window.active_tab, 0);
    assert!(window.font_size > 0.0);
    assert_eq!(window.state, home.state);
    assert_eq!(window.frame, home.frame);
    assert!(window.pinned.is_none());
    assert_eq!(window.tabs.len(), 1);
}

/// The titles of the tabs of each space of `window`.
fn space_titles(ws: &Workspace, window: WindowId) -> Vec<Vec<String>> {
    let spaces = ws.spaces(window).unwrap().spaces;
    let titles = |space: &pytty_core::SpaceSnapshot| {
        let tabs = space.tabs.iter();
        tabs.map(|tab| tab.title.clone()).collect()
    };
    spaces.iter().map(titles).collect()
}

/// A session file of a pytty with spaces: tabs `one` and `two` in the space `pytty`, the
/// tab `three` in a second space, which is on screen.
const WITH_SPACES: &str = r#"
version = 1

[[windows]]
active_tab = 2
font_size = 13.0
active_space = 1
sidebar = true

[[windows.spaces]]
name = "pytty"
active_tab = 1

[[windows.spaces]]
active_tab = 0

[[windows.tabs]]
title = "one"

[[windows.tabs.nodes]]
kind = "pane"
focused = true

[[windows.tabs]]
title = "two"

[[windows.tabs.nodes]]
kind = "pane"
focused = true

[[windows.tabs]]
title = "three"
space = 1

[[windows.tabs.nodes]]
kind = "pane"
focused = true
"#;

/// A frontend that shows spaces restores the spaces of the file.
#[test]
fn a_file_with_spaces_restores_the_spaces() {
    let mut h = Harness::new("with-spaces", "read x", |_| {});
    h.ws.set_shows_spaces(true);
    std::fs::create_dir_all(&h.dir).unwrap();
    std::fs::write(h.dir.join("session.toml"), WITH_SPACES).unwrap();
    let restored = h.ws.restore_session(&h.dir).unwrap();
    let window = restored[0];
    assert_eq!(
        space_titles(&h.ws, window),
        [vec!["one", "two"], vec!["three"]]
    );
    let all = h.ws.spaces(window).unwrap();
    assert_eq!(all.active_space, 1);
    assert_eq!(all.spaces[0].custom_name.as_deref(), Some("pytty"));
    assert_eq!(all.spaces[0].active_tab, 1);
    assert_eq!(all.spaces[1].custom_name, None);
    // The window shows the tabs of the space on screen.
    let snapshot = h.ws.snapshot(window).unwrap();
    assert_eq!(snapshot.tabs.len(), 1);
    assert_eq!(snapshot.tabs[0].title, "three");

    // The next save writes the same spaces, and the tabs stay one flat list.
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    for key in [
        "active_space = 1",
        "sidebar = true",
        "name = \"pytty\"",
        "space = 1",
    ] {
        assert!(text.contains(key), "{key}: {text}");
    }
    assert_eq!(text.matches("[[windows.tabs]]").count(), 3, "{text}");
    assert_eq!(text.matches("[[windows.spaces]]").count(), 2, "{text}");
    assert!(text.contains("version = 1"), "{text}");
    let (mut next, _) = workspace("read x", |_| {});
    next.set_shows_spaces(true);
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(
        space_titles(&next, restored[0]),
        [vec!["one", "two"], vec!["three"]]
    );
    assert_eq!(next.spaces(restored[0]).unwrap().active_space, 1);
}

/// A change of the order of the spaces and a tab that moved to another space come back
/// after a restart.
#[test]
fn the_order_of_the_spaces_and_a_moved_tab_come_back() {
    let mut h = Harness::new("spaces-order", "read x", |_| {});
    h.ws.set_shows_spaces(true);
    std::fs::create_dir_all(&h.dir).unwrap();
    std::fs::write(h.dir.join("session.toml"), WITH_SPACES).unwrap();
    let window = h.ws.restore_session(&h.dir).unwrap()[0];
    let all = h.ws.spaces(window).unwrap();
    let second = all.spaces[1].id;
    assert!(h.ws.move_space_to(second, 0));
    let one = all.spaces[0].tabs[0].id;
    assert!(h.ws.move_tab_to_space(one, second));
    assert_eq!(
        space_titles(&h.ws, window),
        [vec!["three", "one"], vec!["two"]]
    );
    h.ws.save_session(&h.dir, false).unwrap();

    let (mut next, _) = workspace("read x", |_| {});
    next.set_shows_spaces(true);
    let window = next.restore_session(&h.dir).unwrap()[0];
    assert_eq!(
        space_titles(&next, window),
        [vec!["three", "one"], vec!["two"]]
    );
    let all = next.spaces(window).unwrap();
    assert_eq!(
        all.active_space, 0,
        "the space on screen moved to the start"
    );
    assert_eq!(all.spaces[0].active_tab, 1, "the moved tab is active there");
    assert_eq!(all.spaces[1].custom_name.as_deref(), Some("pytty"));
}

/// The override of Toggle Sidebar comes back: a window with two spaces keeps its hidden
/// sidebar.
#[test]
fn a_restore_keeps_the_override_of_the_sidebar() {
    let mut h = Harness::new("sidebar-override", "read x", |_| {});
    h.ws.set_shows_spaces(true);
    std::fs::create_dir_all(&h.dir).unwrap();
    let hidden = WITH_SPACES.replace("sidebar = true", "sidebar = false");
    std::fs::write(h.dir.join("session.toml"), hidden).unwrap();
    let restored = h.ws.restore_session(&h.dir).unwrap();
    assert_eq!(h.ws.spaces(restored[0]).unwrap().spaces.len(), 2);
    assert!(!h.ws.sidebar_shown(restored[0]));
}

/// The width of the sidebar comes back with its window. A file with no width (from before
/// the width) gives the default width, and a width out of the limits comes back in them.
#[test]
fn a_restore_keeps_the_width_of_the_sidebar_of_each_window() {
    let mut h = Harness::new("sidebar-width", "read x", |_| {});
    h.ws.set_shows_spaces(true);
    let (first, _) = h.window(1);
    let (second, _) = h.window(1);
    assert!(h.ws.set_sidebar_width(first, 320));
    h.ws.set_window_focused(second, true);
    h.ws.set_window_focused(first, true);
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    assert_eq!(text.matches("sidebar_width = 320").count(), 1, "{text}");
    assert!(!text.contains("sidebar_width = 200"), "{text}");

    let (mut next, _) = workspace("read x", |_| {});
    next.set_shows_spaces(true);
    let restored = next.restore_session(&h.dir).unwrap();
    let widths: Vec<u32> = restored.iter().map(|&w| next.sidebar_width(w)).collect();
    assert_eq!(widths, [SIDEBAR_WIDTH, 320], "in the order of their focus");

    for (file, width) in [
        (WITH_SPACES.to_owned(), SIDEBAR_WIDTH),
        (
            WITH_SPACES.replace("sidebar = true", "sidebar = true\nsidebar_width = 260"),
            260,
        ),
        (
            WITH_SPACES.replace("sidebar = true", "sidebar = true\nsidebar_width = 9999"),
            SIDEBAR_WIDTH_MAX,
        ),
        (
            WITH_SPACES.replace("sidebar = true", "sidebar = true\nsidebar_width = 1"),
            SIDEBAR_WIDTH_MIN,
        ),
    ] {
        std::fs::write(h.dir.join("session.toml"), file).unwrap();
        let (mut next, _) = workspace("read x", |_| {});
        next.set_shows_spaces(true);
        let restored = next.restore_session(&h.dir).unwrap();
        assert_eq!(next.sidebar_width(restored[0]), width);
    }
}

/// The divider of the sidebar comes back with its window, and only a window where the user
/// dragged it writes it. A file with no divider (from before the divider) gives none, and a
/// share out of the limits comes back in them.
#[test]
fn a_restore_keeps_the_divider_of_the_sidebar_of_each_window() {
    let mut h = Harness::new("sidebar-split", "read x", |_| {});
    h.ws.set_shows_spaces(true);
    let (first, _) = h.window(1);
    let (second, _) = h.window(1);
    assert!(h.ws.set_sidebar_split(first, Some(600)));
    h.ws.set_window_focused(second, true);
    h.ws.set_window_focused(first, true);
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    assert_eq!(text.matches("sidebar_split").count(), 1, "{text}");
    assert!(text.contains("sidebar_split = 600"), "{text}");

    let (mut next, _) = workspace("read x", |_| {});
    next.set_shows_spaces(true);
    let restored = next.restore_session(&h.dir).unwrap();
    let splits: Vec<Option<u32>> = restored.iter().map(|&w| next.sidebar_split(w)).collect();
    assert_eq!(splits, [None, Some(600)], "in the order of their focus");

    let with =
        |line: &str| WITH_SPACES.replace("sidebar = true", &format!("sidebar = true\n{line}"));
    for (file, split) in [
        (WITH_SPACES.to_owned(), None),
        (with("sidebar_split = 250"), Some(250)),
        (with("sidebar_split = 9999"), Some(SIDEBAR_SPLIT_MAX)),
        (with("sidebar_split = 1"), Some(SIDEBAR_SPLIT_MIN)),
    ] {
        std::fs::write(h.dir.join("session.toml"), file).unwrap();
        let (mut next, _) = workspace("read x", |_| {});
        next.set_shows_spaces(true);
        let restored = next.restore_session(&h.dir).unwrap();
        assert_eq!(next.sidebar_split(restored[0]), split);
    }
}

/// The order of the agents list that the user chose in a window comes back with it; a
/// window that follows the setting writes no key, and a file with no key follows the
/// setting.
#[test]
fn a_restore_keeps_the_sort_of_the_agents_list_of_each_window() {
    let mut h = Harness::new("agents-sort", "read x", |_| {});
    h.ws.set_shows_spaces(true);
    let (first, panes) = h.window(1);
    let (second, _) = h.window(1);
    assert!(h.ws.perform(Action::ToggleAgentsSort, panes[0]).unwrap());
    h.ws.set_window_focused(second, true);
    h.ws.set_window_focused(first, true);
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    assert_eq!(text.matches("agents_sort").count(), 1, "{text}");
    assert!(text.contains("agents_sort = \"priority\""), "{text}");

    let (mut next, _) = workspace("read x", |_| {});
    next.set_shows_spaces(true);
    let restored = next.restore_session(&h.dir).unwrap();
    let sorts: Vec<AgentsSort> = restored.iter().map(|&w| next.agents_sort(w)).collect();
    assert_eq!(sorts, [AgentsSort::Spaces, AgentsSort::Priority]);

    // The setting is `priority` now. A saved sort that is the same as the setting is no
    // override any more: the next save does not write it.
    let with = |sort: &str| {
        let key = format!("sidebar = true\nagents_sort = \"{sort}\"");
        WITH_SPACES.replace("sidebar = true", &key)
    };
    for (file, sort, kept) in [
        (WITH_SPACES.to_owned(), AgentsSort::Priority, false),
        (with("spaces"), AgentsSort::Spaces, true),
        (with("priority"), AgentsSort::Priority, false),
    ] {
        std::fs::write(h.dir.join("session.toml"), file).unwrap();
        let (mut next, _) = workspace("read x", |c| c.sidebar.agents_sort = AgentsSort::Priority);
        next.set_shows_spaces(true);
        let restored = next.restore_session(&h.dir).unwrap();
        assert_eq!(next.agents_sort(restored[0]), sort);
        next.save_session(&h.dir, false).unwrap();
        let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
        assert_eq!(text.contains("agents_sort"), kept, "{text}");
    }
}

/// A frontend that does not show spaces has no control that reaches a space that is not on
/// screen, so all tabs of the file open in one space, as in an older pytty.
#[test]
fn a_frontend_that_does_not_show_spaces_restores_all_tabs_in_one_space() {
    let mut h = Harness::new("spaces-not-shown", "read x", |_| {});
    std::fs::create_dir_all(&h.dir).unwrap();
    std::fs::write(h.dir.join("session.toml"), WITH_SPACES).unwrap();
    let restored = h.ws.restore_session(&h.dir).unwrap();
    let window = restored[0];
    assert_eq!(space_titles(&h.ws, window), [vec!["one", "two", "three"]]);
    let all = h.ws.spaces(window).unwrap();
    assert_eq!(all.spaces[0].custom_name, None);
    // The tab on screen of the file is the tab on screen.
    let snapshot = h.ws.snapshot(window).unwrap();
    assert_eq!(snapshot.tabs.len(), 3);
    assert_eq!(snapshot.tabs[snapshot.active_tab].title, "three");

    // The next save has no spaces, as that of an older pytty.
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    for key in ["spaces", "active_space", "\nspace ="] {
        assert!(!text.contains(key), "{key}: {text}");
    }
    assert_eq!(text.matches("[[windows.tabs]]").count(), 3, "{text}");
}

#[test]
fn an_older_pytty_reads_all_tabs_of_a_file_with_spaces() {
    let mut h = Harness::new("spaces-older", "read x", |_| {});
    h.ws.set_shows_spaces(true);
    std::fs::create_dir_all(&h.dir).unwrap();
    std::fs::write(h.dir.join("session.toml"), WITH_SPACES).unwrap();
    h.ws.restore_session(&h.dir).unwrap();
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    // The structs of a pytty from before the spaces: one list of tabs, and the tab on
    // screen is `tabs[active_tab]`.
    let older: OlderSession = toml::from_str(&text).unwrap();
    assert_eq!(older.version, 1);
    let window = &older.windows[0];
    let titles: Vec<_> = window.tabs.iter().map(|tab| tab.title.as_deref()).collect();
    assert_eq!(titles, [Some("one"), Some("two"), Some("three")]);
    assert_eq!(window.active_tab, 2);
    assert!(window.tabs.iter().all(|tab| tab.nodes.len() == 1));
}

#[test]
fn a_file_from_before_the_spaces_restores_one_space() {
    let mut h = Harness::new("no-spaces", "read x", |_| {});
    let (window, panes) = h.window(3);
    assert!(h.ws.focus_pane(panes[2]));
    h.ws.save_session(&h.dir, false).unwrap();
    // A window with one space has the form of a file from before the spaces.
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    for key in ["spaces", "active_space", "\nspace =", "sidebar"] {
        assert!(!text.contains(key), "{key}: {text}");
    }
    assert_eq!(h.ws.spaces(window).unwrap().spaces.len(), 1);

    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap();
    let all = next.spaces(restored[0]).unwrap();
    assert_eq!(all.spaces.len(), 1);
    assert_eq!(all.active_space, 0);
    assert_eq!(all.spaces[0].custom_name, None);
    assert_eq!(all.spaces[0].tabs.len(), 3);
    assert_eq!(all.spaces[0].active_tab, 1);
    assert_eq!(next.snapshot(restored[0]).unwrap().tabs, all.spaces[0].tabs);
}

#[test]
fn with_default_size_a_restored_window_keeps_only_its_state() {
    let mut h = Harness::new("default-size", "read x", |_| {});
    let (_, home, _) = window_with_two_places(&mut h);
    h.ws.save_session(&h.dir, false).unwrap();
    let (mut next, _) = workspace("read x", |c| {
        c.restore.window_frame = RestoredFrame::DefaultSize;
    });
    next.set_screens(vec![large(), laptop()]);
    let restored = next.restore_session(&h.dir).unwrap();
    let state_only = WindowPlace {
        state: WindowState::Maximized,
        ..WindowPlace::default()
    };
    assert_eq!(home.state, state_only.state);
    assert_eq!(next.window_home(restored[0]), Some(state_only.clone()));
    assert_eq!(next.window_away(restored[0]), None);
    assert_eq!(next.window_frame(restored[0]), None);
    // It opens as a new window does, in its state.
    assert_eq!(next.window_opening(restored[0]), Some(state_only));
}

#[test]
fn set_window_frame_and_state_write_the_home_place() {
    let mut h = Harness::new("home-api", "read x", |_| {});
    let (window, _) = h.window(1);
    h.ws.set_window_frame(window, frame(40.0, 50.0, 900.0, 600.0));
    h.ws.set_window_state(window, WindowState::Fullscreen);
    let home = WindowPlace {
        state: WindowState::Fullscreen,
        frame: Some(frame(40.0, 50.0, 900.0, 600.0)),
        screen: None,
        ..WindowPlace::default()
    };
    assert_eq!(h.ws.window_home(window), Some(home));
    assert_eq!(h.ws.window_away(window), None);
}

#[test]
fn a_report_with_only_a_size_keeps_the_position() {
    let mut h = Harness::new("size-report", "read x", |_| {});
    let (window, _) = h.window(1);
    h.ws.set_window_frame(window, frame(40.0, 50.0, 900.0, 600.0));
    let size = |width, height| PlaceReport::Size { width, height };
    h.ws.report_window_place(window, size(1000.0, 700.0));
    h.ws.report_window_place(window, PlaceReport::State(WindowState::Maximized));
    assert_eq!(
        h.ws.window_frame(window),
        Some(frame(40.0, 50.0, 1000.0, 700.0))
    );
    assert_eq!(h.ws.window_state(window), WindowState::Maximized);
    // A home place with a screen does not follow the toolkit.
    h.ws.set_screens(vec![large()]);
    let placed = frame(10.0, 20.0, 1600.0, 900.0);
    h.ws.report_window_place(window, shell(&large(), placed, false));
    h.ws.report_window_place(window, size(800.0, 500.0));
    assert_eq!(h.ws.window_frame(window), Some(placed));
    assert_eq!(h.ws.window_state(window), WindowState::Normal);
}

#[test]
fn each_terminal_window_waits_for_its_target() {
    let mut h = Harness::new("targets", "read x", |_| {});
    let (window, _) = h.window(1);
    let hotkey = h.ws.open_hotkey_window().unwrap();
    h.ws.set_screens(vec![laptop(), large()]);
    let home = frame(565.0, 0.0, 2005.0, 1660.0);
    for w in [window, hotkey] {
        h.ws.report_window_place(w, shell(&large(), home, false));
    }
    let (opening, _) = h.window(1);
    assert_eq!(h.ws.window_target(opening), None);
    assert_eq!(h.ws.window_opening(opening), Some(WindowPlace::default()));
    assert_eq!(h.ws.wait_for_target(opening), Some(WindowTarget::default()));
    // A list of screens: the window goes home, the new window still opens, and the hotkey
    // window is not a terminal window.
    let home_place = WindowPlace {
        state: WindowState::Normal,
        frame: Some(home),
        screen: Some(large()),
        ..WindowPlace::default()
    };
    assert_eq!(
        h.ws.set_screens(vec![large(), laptop()]),
        [
            (window, target(&home_place)),
            (opening, WindowTarget::default())
        ]
    );
    assert_eq!(h.ws.window_target(window), Some(target(&home_place)));
    assert_eq!(h.ws.window_target(hotkey), None);
    // While the target waits, a report changes nothing.
    let moved = frame(0.0, 0.0, 1500.0, 846.0);
    h.ws.report_window_place(window, shell(&large(), moved, false));
    assert_eq!(h.ws.window_home(window), Some(home_place.clone()));
    // The confirmation ends it.
    h.ws.report_window_place(window, shell(&large(), moved, true));
    assert_eq!(h.ws.window_target(window), None);
    assert_eq!(h.ws.window_home(window), Some(home_place));
    // Shown before the extension had the target: no target, so a report counts.
    h.ws.cancel_window_target(opening);
    assert_eq!(h.ws.window_target(opening), None);
    h.ws.report_window_place(opening, shell(&laptop(), moved, false));
    assert_eq!(
        h.ws.window_home(opening).and_then(|home| home.screen),
        Some(laptop())
    );
    // The extension is gone for good (case A5).
    h.ws.forget_screens();
    assert_eq!(h.ws.window_home(window).unwrap().screen, None);
    assert_eq!(h.ws.window_home(window).unwrap().frame, Some(home));
}

#[test]
fn restores_distinct_commands_and_environments_in_the_same_directory() {
    use pytty_core::SpawnOptions;

    let dir = std::env::temp_dir().join(format!(
        "pytty-restore-cmd-env-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let work = dir.join("shared-home");
    std::fs::create_dir_all(&work).unwrap();

    let mut cfg = Config::default();
    cfg.terminal.command = vec!["/bin/sh".into()];
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_| {}));

    // Two panes in the exact same directory, each launched with a custom command and a
    // distinct CLAUDE_CONFIG_DIR environment variable.
    let spawn_a = SpawnOptions {
        cwd: Some(work.clone()),
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "echo \"CFG=$CLAUDE_CONFIG_DIR\"; read x".into(),
        ]),
        env: vec![("CLAUDE_CONFIG_DIR".into(), "/tmp/cfg-alpha".into())],
        ..SpawnOptions::default()
    };
    let spawn_b = SpawnOptions {
        cwd: Some(work.clone()),
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "echo \"CFG=$CLAUDE_CONFIG_DIR\"; read x".into(),
        ]),
        env: vec![("CLAUDE_CONFIG_DIR".into(), "/tmp/cfg-beta".into())],
        ..SpawnOptions::default()
    };

    let window = ws.open_window_with(None, &spawn_a).unwrap();
    let pane_a = ws.focused_pane(window).unwrap();
    assert!(
        ws.perform_with(Action::Split(Direction::Right), pane_a, &spawn_b)
            .unwrap()
    );
    let pane_b = ws.focused_pane(window).unwrap();

    let wait_text = |ws: &Workspace, pane: PaneId, needle: &str| {
        let deadline = Instant::now() + TIMEOUT;
        while !screen(ws, pane).contains(needle) {
            assert!(
                Instant::now() < deadline,
                "pane did not print {needle:?}: {:?}",
                screen(ws, pane)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait_text(&ws, pane_a, "CFG=/tmp/cfg-alpha");
    wait_text(&ws, pane_b, "CFG=/tmp/cfg-beta");

    ws.save_session(&dir, false).unwrap();
    drop(ws);

    let saved_text = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(saved_text.contains("/tmp/cfg-alpha"), "{saved_text}");
    assert!(saved_text.contains("/tmp/cfg-beta"), "{saved_text}");

    // Restore into a fresh workspace whose default shell does NOT echo CFG.
    let mut cfg = Config::default();
    cfg.terminal.command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo WRONG_DEFAULT; read x".into(),
    ];
    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let windows = next.restore_session(&dir).unwrap();
    assert_eq!(windows.len(), 1);
    let panes: Vec<PaneId> = next.snapshot(windows[0]).unwrap().tabs[0]
        .nodes
        .iter()
        .filter_map(|n| match n.kind {
            LayoutNodeKind::Pane(p) => Some(p),
            LayoutNodeKind::Split { .. } => None,
        })
        .collect();
    assert_eq!(panes.len(), 2);
    wait_text(&next, panes[0], "CFG=/tmp/cfg-alpha");
    wait_text(&next, panes[1], "CFG=/tmp/cfg-beta");

    drop(next);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restores_foreground_child_with_its_env_and_falls_back_to_shell_on_exit() {
    let dir = std::env::temp_dir().join(format!(
        "pytty-restore-fg-env-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    // Interactive shell pane where the user exports a per-pane env var and starts a
    // foreground child process.
    let mut cfg = Config::default();
    cfg.terminal.command = vec!["/bin/sh".into()];
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();

    let wait_text = |ws: &Workspace, pane: PaneId, needle: &str| {
        let deadline = Instant::now() + TIMEOUT;
        while !screen(ws, pane).contains(needle) {
            assert!(
                Instant::now() < deadline,
                "pane did not print {needle:?}: {:?}",
                screen(ws, pane)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // Start a foreground child (`sh -c ...`) with a custom env var inside the shell.
    // On macOS, SIP omits `/bin/sh`'s env from `KERN_PROCARGS2`, so use an ad-hoc-signed
    // copy as a stand-in for user binaries (e.g. claude, node, Homebrew tools).
    let fg_sh = {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let copy = dir.join("fg-sh");
            std::fs::write(&copy, std::fs::read("/bin/bash").unwrap()).unwrap();
            std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();
            let status = std::process::Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&copy)
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "codesign failed");
            copy.to_string_lossy().into_owned()
        }
        #[cfg(not(target_os = "macos"))]
        {
            "/bin/sh".to_owned()
        }
    };
    ws.session(pane).unwrap().write(
        format!(
            "CLAUDE_CONFIG_DIR=/tmp/fg-profile {fg_sh} -c 'echo FG=$CLAUDE_CONFIG_DIR; read x'\n"
        )
        .as_bytes(),
    );
    wait_text(&ws, pane, "FG=/tmp/fg-profile");
    let root_pid = ws.session(pane).unwrap().child_pid();
    let deadline = Instant::now() + TIMEOUT;
    while !ws
        .session(pane)
        .unwrap()
        .foreground_process()
        .is_some_and(|p| p.pid != root_pid)
    {
        assert!(Instant::now() < deadline, "foreground child did not appear");
        std::thread::sleep(Duration::from_millis(20));
    }

    ws.save_session(&dir, false).unwrap();
    drop(ws);

    // Restore in a fresh workspace: the foreground command restarts directly with its env.
    let mut cfg = Config::default();
    cfg.terminal.command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo USUAL_SHELL_BACK; read y".into(),
    ];
    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let windows = next.restore_session(&dir).unwrap();
    assert_eq!(windows.len(), 1);
    let restored = next.focused_pane(windows[0]).unwrap();
    wait_text(&next, restored, "FG=/tmp/fg-profile");

    // Ending the restored foreground command drops cleanly into the pane's usual shell.
    next.session(restored).unwrap().write(b"\n");
    let deadline = Instant::now() + TIMEOUT;
    loop {
        next.poll_events();
        if let Some(pane) = next.focused_pane(windows[0])
            && screen(&next, pane).contains("USUAL_SHELL_BACK")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "pane did not fall back to usual shell after restored command exited"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    drop(next);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restores_pane_restore_command_override_and_expires_with_pid() {
    let dir = std::env::temp_dir().join(format!(
        "pytty-restore-override-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let mut cfg = Config::default();
    cfg.terminal.command = vec!["/bin/sh".into()];
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();

    let wait_text = |ws: &Workspace, pane: PaneId, needle: &str| {
        let deadline = Instant::now() + TIMEOUT;
        while !screen(ws, pane).contains(needle) {
            assert!(
                Instant::now() < deadline,
                "pane did not print {needle:?}: {:?}",
                screen(ws, pane)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // Start a foreground child inside the shell with a custom env var.
    let fg_sh = {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let copy = dir.join("fg-sh");
            std::fs::write(&copy, std::fs::read("/bin/bash").unwrap()).unwrap();
            std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();
            let status = std::process::Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&copy)
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "codesign failed");
            copy.to_string_lossy().into_owned()
        }
        #[cfg(not(target_os = "macos"))]
        {
            "/bin/sh".to_owned()
        }
    };
    ws.session(pane)
        .unwrap()
        .write(format!("MY_OVERRIDE_ENV=keep-me {fg_sh} -c 'echo ORIG; read x'\n").as_bytes());
    wait_text(&ws, pane, "ORIG");
    let root_pid = ws.session(pane).unwrap().child_pid();
    let deadline = Instant::now() + TIMEOUT;
    let fg_pid = loop {
        if let Some(p) = ws
            .session(pane)
            .unwrap()
            .foreground_process()
            .filter(|p| p.pid != root_pid)
        {
            break p.pid;
        }
        assert!(Instant::now() < deadline, "foreground child did not appear");
        std::thread::sleep(Duration::from_millis(20));
    };

    // Register an override bound to a non-matching PID first: it must NOT apply.
    assert_eq!(
        ws.set_pane_restore_command(
            pane,
            Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo WRONG; read x".into()
            ]),
            Some(fg_pid.wrapping_add(99_999)),
        ),
        Ok(true)
    );
    ws.save_session(&dir, false).unwrap();
    let saved_wrong = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(!saved_wrong.contains("WRONG"), "{saved_wrong}");

    // Register an override bound to the live foreground PID: it replaces the saved command
    // while keeping the captured environment.
    assert_eq!(
        ws.set_pane_restore_command(
            pane,
            Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo RESUMED=$MY_OVERRIDE_ENV; read x".into(),
            ]),
            Some(fg_pid),
        ),
        Ok(true)
    );
    ws.save_session(&dir, false).unwrap();
    drop(ws);

    let saved_text = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(saved_text.contains("RESUMED="), "{saved_text}");
    assert!(
        saved_text.contains("command_override = true"),
        "{saved_text}"
    );
    assert!(
        saved_text.contains(&format!("command_override_pid = {fg_pid}")),
        "{saved_text}"
    );

    // Restore into a fresh workspace: the override runs directly with the captured env,
    // and exiting it falls back to the pane's usual shell.
    let mut cfg = Config::default();
    cfg.terminal.command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo SHELL_AFTER_OVERRIDE; read y".into(),
    ];
    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let windows = next.restore_session(&dir).unwrap();
    assert_eq!(windows.len(), 1);
    let restored = next.focused_pane(windows[0]).unwrap();
    assert_eq!(
        next.pane_restore_command(restored),
        None,
        "respawned pane must not retain stale pre-reboot override pid"
    );
    // Restored foreground-root pane without OSC 0/2/7 falls back to the program name for
    // pane_title and "<dir>: <program>" for the tab title instead of "pytty".
    assert_eq!(next.pane_title(restored), "sh");
    let tab_title = &next.snapshot(windows[0]).unwrap().tabs[0].title;
    assert!(
        tab_title.ends_with(": sh"),
        "expected restored tab title to include dir and program, got {tab_title:?}"
    );
    wait_text(&next, restored, "RESUMED=keep-me");

    next.session(restored).unwrap().write(b"\n");
    let deadline = Instant::now() + TIMEOUT;
    loop {
        next.poll_events();
        if let Some(pane) = next.focused_pane(windows[0])
            && screen(&next, pane).contains("SHELL_AFTER_OVERRIDE")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "pane did not fall back to usual shell after override exited"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    drop(next);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A shell pane launched with `PANE_ENV=kept` that runs the foreground program `sh -c
/// 'echo PROGRAM; read x'`, with a `set-restore-command` override; and a new state
/// directory for it.
fn pane_with_foreground_program(name: &str) -> (Workspace, PaneId, PathBuf) {
    use pytty_core::SpawnOptions;

    let dir = std::env::temp_dir().join(format!("pytty-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.terminal.command = vec!["/bin/sh".into()];
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let spawn = SpawnOptions {
        env: vec![("PANE_ENV".into(), "kept".into())],
        ..SpawnOptions::default()
    };
    let window = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    ws.session(pane)
        .unwrap()
        .write(b"/bin/sh -c 'echo PROGRAM; read x'\n");
    let root_pid = ws.session(pane).unwrap().child_pid();
    let deadline = Instant::now() + TIMEOUT;
    while !screen(&ws, pane).contains("PROGRAM")
        || !ws
            .session(pane)
            .unwrap()
            .foreground_process()
            .is_some_and(|p| p.pid != root_pid)
    {
        assert!(
            Instant::now() < deadline,
            "the foreground program did not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let resume = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo OVERRIDE; read x".into(),
    ];
    assert_eq!(
        ws.set_pane_restore_command(pane, Some(resume), None),
        Ok(true)
    );
    (ws, pane, dir)
}

#[test]
fn a_plain_quit_saves_the_command_for_the_next_launch() {
    let (ws, _, dir) = pane_with_foreground_program("plain-quit-command");

    ws.save_session(&dir, false).unwrap();

    let saved = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(saved.contains("OVERRIDE"), "{saved}");
    drop(ws);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quit_and_end_programs_saves_no_program_and_the_next_launch_starts_the_shell() {
    let (mut ws, _, dir) = pane_with_foreground_program("ended-quit-command");

    ws.end_programs_on_quit();
    ws.save_session(&dir, false).unwrap();
    drop(ws);

    let saved = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(!saved.contains("PROGRAM"), "{saved}");
    assert!(!saved.contains("OVERRIDE"), "{saved}");
    let mut cfg = Config::default();
    cfg.terminal.command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo SHELL=$PANE_ENV; read y".into(),
    ];
    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let windows = next.restore_session(&dir).unwrap();
    let pane = next.focused_pane(windows[0]).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !screen(&next, pane).contains("SHELL=kept") {
        assert!(
            Instant::now() < deadline,
            "the restored pane did not start its shell with its launch environment: {:?}",
            screen(&next, pane)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(next);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_restore_opens_the_windows_in_the_order_of_their_focus() {
    let mut h = Harness::new("focus-order", "read x", |_| {});
    let windows: Vec<WindowId> = (0..3).map(|_| h.window(1).0).collect();
    for (window, width) in windows.iter().zip([100.0, 200.0, 300.0]) {
        h.ws.set_window_frame(*window, frame(0.0, 0.0, width, 100.0));
    }
    h.ws.set_window_focused(windows[2], true);
    h.ws.set_window_focused(windows[2], false);
    h.ws.set_window_focused(windows[0], true);
    h.ws.save_session(&h.dir, false).unwrap();
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap();
    let widths: Vec<f64> = restored
        .iter()
        .map(|w| next.window_frame(*w).unwrap().width)
        .collect();
    assert_eq!(widths, [200.0, 300.0, 100.0]);
    // Each window opens at its place in that order; the last one had the focus.
    next.set_screens(vec![large()]);
    for (order, window) in (0u32..).zip(&restored) {
        let target = next.wait_for_target(*window).unwrap();
        let focus = order == 2;
        assert_eq!(target.stack, Some(Stack { order, focus }));
        assert_eq!(next.window_target(*window).unwrap().stack, target.stack);
    }
    // A new window has no place in the order.
    let new = next.open_window(None).unwrap();
    assert_eq!(next.wait_for_target(new).unwrap().stack, None);
}

/// The session file of a quit, changed into the file of a relaunch (`restart = true`).
fn as_relaunch(h: &Harness) {
    let file = h.dir.join("session.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("restart = true\n{text}")).unwrap();
}

/// GNOME removes an empty workspace and renumbers the later ones, so a saved workspace
/// number is correct only after a relaunch, which keeps the workspaces (`Restarting`).
/// After a quit the windows open on the workspace in use; the minimized state and "on all
/// workspaces" come back after each launch.
#[test]
fn a_window_comes_back_on_its_workspace_only_after_a_relaunch() {
    let mut h = Harness::new("workspace-keys", "read x", |_| {});
    let (window, _) = h.window(1);
    let (everywhere, _) = h.window(1);
    h.ws.set_screens(vec![large()]);
    let on = |workspace, all_workspaces, minimized| PlaceReport::Shell {
        connector: "DP-6".into(),
        state: WindowState::Normal,
        frame: Some(frame(100.0, 50.0, 1200.0, 800.0)),
        placed: false,
        workspace,
        all_workspaces,
        minimized,
    };
    h.ws.report_window_place(window, on(Some(3), false, true));
    h.ws.report_window_place(everywhere, on(None, true, false));
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    assert!(text.contains("workspace = 3\nminimized = true\n"), "{text}");
    let desk = |ws: &Workspace, window| {
        let home = ws.window_home(window).unwrap();
        (home.workspace, home.all_workspaces, home.minimized)
    };

    let (mut next, _) = workspace("read x", |_| {});
    next.set_screens(vec![large()]);
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(desk(&next, restored[0]), (None, false, true));
    assert_eq!(desk(&next, restored[1]), (None, true, false));
    let target = next.wait_for_target(restored[0]).unwrap();
    assert_eq!(
        (target.place.workspace, target.place.minimized),
        (None, true)
    );

    as_relaunch(&h);
    let (mut relaunched, _) = workspace("read x", |_| {});
    relaunched.set_screens(vec![large()]);
    let restored = relaunched.restore_session(&h.dir).unwrap();
    assert_eq!(desk(&relaunched, restored[0]), (Some(3), false, true));
    assert_eq!(desk(&relaunched, restored[1]), (None, true, false));
    let target = relaunched.wait_for_target(restored[0]).unwrap();
    assert_eq!(
        (target.place.workspace, target.place.minimized),
        (Some(3), true)
    );

    // With `window_frame = "default"` the window opens on the workspace in use, minimized.
    let (mut default, _) = workspace("read x", |c| {
        c.restore.window_frame = RestoredFrame::DefaultSize;
    });
    std::fs::write(h.dir.join("session.toml"), &text).unwrap();
    let restored = default.restore_session(&h.dir).unwrap();
    assert_eq!(desk(&default, restored[0]), (None, false, true));
}

/// The temporary place (the home screen is not connected) follows the same rule.
#[test]
fn the_temporary_place_keeps_its_workspace_only_after_a_relaunch() {
    let mut h = Harness::new("away-workspace", "read x", |_| {});
    let (window, _, _) = window_with_two_places(&mut h);
    let away = PlaceReport::Shell {
        connector: "eDP-1".into(),
        state: WindowState::Normal,
        frame: Some(frame(100.0, 50.0, 1200.0, 800.0)),
        placed: false,
        workspace: Some(2),
        all_workspaces: false,
        minimized: false,
    };
    h.ws.report_window_place(window, away);
    assert_eq!(h.ws.window_away(window).unwrap().workspace, Some(2));
    h.ws.save_session(&h.dir, false).unwrap();
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(next.window_away(restored[0]).unwrap().workspace, None);
    as_relaunch(&h);
    let (mut relaunched, _) = workspace("read x", |_| {});
    let restored = relaunched.restore_session(&h.dir).unwrap();
    assert_eq!(
        relaunched.window_away(restored[0]).unwrap().workspace,
        Some(2)
    );
}

/// A zoom of a pane group comes back as the same group: the file has the number of split
/// levels from the focused pane up to the zoom root. A file without that number zooms the
/// focused pane.
#[test]
fn a_zoom_of_a_pane_group_comes_back() {
    let mut h = Harness::new("zoom-group", "read x", |_| {});
    let (window, panes) = h.window(1);
    assert!(
        h.ws.perform(Action::Split(Direction::Down), panes[0])
            .unwrap()
    );
    assert!(
        h.ws.perform(Action::Split(Direction::Right), panes[0])
            .unwrap()
    );
    let second = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::ZoomPaneGroup, second).unwrap());
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    assert!(text.contains("zoom_levels = 1"), "{text}");

    let restored_tab = |text: &str| {
        std::fs::write(h.dir.join("session.toml"), text).unwrap();
        let (mut next, _) = workspace("read x", |_| {});
        let restored = next.restore_session(&h.dir).unwrap();
        next.snapshot(restored[0]).unwrap().tabs.remove(0)
    };
    // `(first | second) / third` in pre-order: the split of the group is the second node.
    let tab = restored_tab(&text);
    let LayoutNodeKind::Split { id: group, .. } = tab.nodes[1].kind else {
        panic!("the group is a split: {:?}", tab.nodes);
    };
    assert!(tab.zoomed);
    assert_eq!(tab.zoomed_split, Some(group));
    assert_eq!(tab.zoomed_pane, Some(tab.focused));

    let tab = restored_tab(&text.replace("zoom_levels = 1\n", ""));
    assert!(tab.zoomed);
    assert_eq!(tab.zoomed_split, None);
}

#[test]
fn a_session_file_without_the_new_keys_restores() {
    let mut h = Harness::new("no-workspace-keys", "read x", |_| {});
    h.window(1);
    h.ws.save_session(&h.dir, false).unwrap();
    let text = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    for key in ["workspace", "all_workspaces", "minimized"] {
        assert!(!text.contains(key), "{text}");
    }
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(restored.len(), 1);
    let home = next.window_home(restored[0]).unwrap();
    assert_eq!(
        (home.workspace, home.all_workspaces, home.minimized),
        (None, false, false)
    );
}

#[test]
fn a_pinned_pane_keeps_or_leaves_the_focus_across_restore() {
    let mut h = Harness::new("pinned-focus", "read x", |_| {});
    let (window, panes) = h.window(1);
    let pinned = panes[0];
    assert!(
        h.ws.perform(Action::Split(Direction::Right), pinned)
            .unwrap()
    );
    assert!(h.ws.set_pane_pinned(pinned, Some(true)).unwrap());
    assert!(h.ws.perform(Action::NewTab, pinned).unwrap());
    let tab_pane = h.ws.focused_pane(window).unwrap();
    assert_ne!(tab_pane, pinned);

    // Saved with focus in the pinned pane: focus comes back there.
    assert!(h.ws.focus_pane(pinned));
    h.ws.save_session(&h.dir, false).unwrap();
    let focused_toml = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    let pinned_section = focused_toml
        .split("[windows.pinned]\n")
        .nth(1)
        .expect("[windows.pinned]")
        .split("\n[")
        .next()
        .unwrap();
    assert!(pinned_section.contains("focused = true"), "{focused_toml}");

    // An older pytty without `SavedPinned::focused` still parses the file.
    #[derive(serde::Deserialize)]
    struct OlderPinned {
        edge: String,
        share: f32,
        #[serde(default)]
        nodes: Vec<pytty_core::workspace::SavedNode>,
        #[serde(flatten)]
        _pane: pytty_core::workspace::SavedPane,
    }
    #[derive(serde::Deserialize)]
    struct OlderPinnedWindow {
        pinned: Option<OlderPinned>,
    }
    #[derive(serde::Deserialize)]
    struct OlderPinnedSession {
        windows: Vec<OlderPinnedWindow>,
    }
    let parsed: OlderPinnedSession = toml::from_str(&focused_toml).unwrap();
    let older_pin = parsed.windows[0].pinned.as_ref().unwrap();
    assert_eq!(older_pin.edge, "left");
    assert!(older_pin.share > 0.0 && older_pin.nodes.is_empty());

    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap()[0];
    let snap = next.snapshot(restored).unwrap();
    assert_eq!(snap.active_tab, 1);
    assert_eq!(snap.pinned.len(), 1);
    assert_eq!(next.focused_pane(restored), Some(snap.pinned[0]));
    assert_eq!(snap.tabs[snap.active_tab].focused, snap.pinned[0]);

    // An older session file without `focused` in `[windows.pinned]` restores focus to the tab.
    let older_toml = focused_toml.replacen("focused = true\n", "", 1);
    std::fs::write(h.dir.join("session.toml"), &older_toml).unwrap();
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap()[0];
    let snap = next.snapshot(restored).unwrap();
    assert_eq!(snap.pinned.len(), 1);
    let focused = next.focused_pane(restored).unwrap();
    assert!(!snap.pinned.contains(&focused));
    assert_eq!(snap.tabs[snap.active_tab].focused, focused);

    // Saved with focus in a tab: focus comes back in the tab and omits `focused` under pinned.
    assert!(h.ws.focus_pane(tab_pane));
    h.ws.save_session(&h.dir, false).unwrap();
    let tab_toml = std::fs::read_to_string(h.dir.join("session.toml")).unwrap();
    let pinned_section = tab_toml
        .split("[windows.pinned]\n")
        .nth(1)
        .expect("[windows.pinned]")
        .split("\n[")
        .next()
        .unwrap();
    assert!(!pinned_section.contains("focused"), "{tab_toml}");
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap()[0];
    let snap = next.snapshot(restored).unwrap();
    assert_eq!(snap.pinned.len(), 1);
    let focused = next.focused_pane(restored).unwrap();
    assert!(!snap.pinned.contains(&focused));
    assert_eq!(snap.tabs[snap.active_tab].focused, focused);

    // A split pinned group restores focus to its focused member when focused, and to the tab
    // when unfocused.
    assert!(h.ws.focus_pane(pinned));
    assert!(
        h.ws.perform(Action::Split(Direction::Down), pinned)
            .unwrap()
    );
    let second_pinned = h.ws.focused_pane(window).unwrap();
    assert_ne!(second_pinned, pinned);
    h.ws.save_session(&h.dir, false).unwrap();
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap()[0];
    let snap = next.snapshot(restored).unwrap();
    assert_eq!(snap.pinned.len(), 2);
    assert_eq!(next.focused_pane(restored), Some(snap.pinned[1]));

    assert!(h.ws.focus_pane(tab_pane));
    h.ws.save_session(&h.dir, false).unwrap();
    let (mut next, _) = workspace("read x", |_| {});
    let restored = next.restore_session(&h.dir).unwrap()[0];
    let snap = next.snapshot(restored).unwrap();
    assert_eq!(snap.pinned.len(), 2);
    assert!(!snap.pinned.contains(&next.focused_pane(restored).unwrap()));
}

#[test]
fn set_restore_command_tracks_a_descendant_pid_and_expires_when_it_leaves() {
    let dir =
        std::env::temp_dir().join(format!("pytty-descendant-override-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.terminal.command = vec!["/bin/sh".into()];
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    let root_pid = ws.session(pane).unwrap().child_pid();

    ws.session(pane).unwrap().write(
        b"/bin/sh -c 'sleep 30 & pid=$!; echo CHILD=$pid; read x; kill -9 $pid 2>/dev/null || true'\n",
    );
    let deadline = Instant::now() + TIMEOUT;
    let grandchild_pid: u32 = loop {
        assert!(
            Instant::now() < deadline,
            "wrapper did not print CHILD=<pid>: {:?}",
            screen(&ws, pane)
        );
        let text = screen(&ws, pane);
        if let Some(rest) = text.rsplit("CHILD=").next()
            && let Some(line) = rest.lines().next()
            && let Ok(pid) = line.trim().parse::<u32>()
            && ws
                .session(pane)
                .unwrap()
                .foreground_process()
                .is_some_and(|p| p.pid != root_pid)
        {
            break pid;
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    let resume = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo GRANDCHILD_OVERRIDE; read y".into(),
    ];
    assert_eq!(
        ws.set_pane_restore_command(pane, Some(resume), Some(grandchild_pid)),
        Ok(true)
    );
    ws.save_session(&dir, false).unwrap();
    let saved = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(saved.contains("GRANDCHILD_OVERRIDE"), "{saved}");
    assert!(saved.contains("command_override = true"), "{saved}");

    // Ending the wrapper kills the grandchild and returns to the root shell.
    ws.session(pane).unwrap().write(b"\n");
    let deadline = Instant::now() + TIMEOUT;
    while !ws
        .session(pane)
        .unwrap()
        .foreground_process()
        .is_some_and(|p| p.pid == root_pid)
    {
        assert!(Instant::now() < deadline, "shell did not return to prompt");
        std::thread::sleep(Duration::from_millis(20));
    }

    ws.save_session(&dir, false).unwrap();
    let after = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(!after.contains("GRANDCHILD_OVERRIDE"), "{after}");

    drop(ws);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restore_skips_failing_pane_and_keeps_siblings() {
    let mut h = Harness::new("partial-fail", "read x", |_| {});
    let (_, panes) = h.window(3);
    assert_eq!(panes.len(), 4);
    h.ws.save_session(&h.dir, false).unwrap();

    // Mark the first pane in the split with a profile whose SHELL does not exist.
    let path = h.dir.join("session.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let patched = text.replacen(
        "kind = \"pane\"\n",
        "kind = \"pane\"\nprofile = \"broken\"\n",
        1,
    );
    assert_ne!(patched, text, "expected a pane node in session.toml");
    std::fs::write(&path, patched).unwrap();

    let mut cfg = Config::default();
    cfg.restore.commands = false;
    cfg.shell_integration.enabled = false;
    cfg.terminal.command = Vec::new();
    let mut broken = pytty_core::config::Profile::default();
    broken
        .env
        .insert("SHELL".into(), "/nonexistent/pytty-test-shell".into());
    cfg.profiles.insert("broken".into(), broken);

    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(restored.len(), 1);
    let snap = next.snapshot(restored[0]).unwrap();
    assert_eq!(snap.tabs.len(), 3);
    assert_eq!(pane_count(&next, restored[0]), 3);
    let tab0_panes = snap.tabs[0]
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, LayoutNodeKind::Pane(_)))
        .count();
    assert_eq!(tab0_panes, 1);

    drop(next);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn restore_returns_err_when_every_pane_fails() {
    let mut h = Harness::new("total-fail", "read x", |_| {});
    h.window(2);
    h.ws.save_session(&h.dir, false).unwrap();

    let mut cfg = Config::default();
    cfg.restore.commands = false;
    cfg.shell_integration.enabled = false;
    cfg.terminal.command = Vec::new();
    cfg.terminal
        .env
        .insert("SHELL".into(), "/nonexistent/pytty-test-shell".into());

    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    assert!(next.restore_session(&h.dir).is_err());
    assert!(next.windows().is_empty());

    drop(next);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn restore_falls_back_to_home_when_saved_cwd_is_missing() {
    let mut h = Harness::new("missing-cwd", "read x", |_| {});
    h.window(1);
    h.ws.save_session(&h.dir, false).unwrap();

    let path = h.dir.join("session.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut replaced_cwd = false;
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        if !replaced_cwd && line.starts_with("cwd = ") {
            lines.push("cwd = \"/nonexistent/pytty-deleted-dir-12345\"".into());
            replaced_cwd = true;
            continue;
        }
        lines.push(line.to_owned());
    }
    let mut patched = lines.join("\n") + "\n";
    if !replaced_cwd {
        patched = patched.replacen(
            "kind = \"pane\"\n",
            "kind = \"pane\"\ncwd = \"/nonexistent/pytty-deleted-dir-12345\"\n",
            1,
        );
    }
    patched = patched.replacen(
        "kind = \"pane\"\n",
        "kind = \"pane\"\ncommand = [\"/bin/sh\", \"-c\", \"printf CWD_FALLBACK_OK; read x\"]\n",
        1,
    );
    assert_ne!(patched, text);
    std::fs::write(&path, patched).unwrap();

    let mut cfg = Config::default();
    cfg.restore.commands = true;
    cfg.shell_integration.enabled = false;
    cfg.terminal.command = Vec::new();
    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(restored.len(), 1);
    let pane = next.focused_pane(restored[0]).unwrap();
    let session = next.session(pane).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !session
        .text(true)
        .unwrap_or_default()
        .contains("CWD_FALLBACK_OK")
    {
        assert!(Instant::now() < deadline, "fallback command did not start");
        std::thread::sleep(Duration::from_millis(20));
    }

    drop(next);
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn restore_cold_respawn_preserves_reported_title() {
    let mut h = Harness::new("cold-title", "read x", |_| {});
    h.window(1);
    h.ws.save_session(&h.dir, false).unwrap();

    let path = h.dir.join("session.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let patched = text.replacen(
        "kind = \"pane\"\n",
        "kind = \"pane\"\ncommand = [\"/bin/sh\", \"-c\", \"printf RESPAWN_OK; read x\"]\nreported_title = \"Agent Conversation Title\"\n",
        1,
    );
    assert_ne!(patched, text);
    std::fs::write(&path, patched).unwrap();

    let mut cfg = Config::default();
    cfg.restore.commands = true;
    cfg.shell_integration.enabled = false;
    cfg.terminal.command = Vec::new();
    let (mut next, _) = Workspace::new(cfg, Arc::new(|_| {}));
    let restored = next.restore_session(&h.dir).unwrap();
    assert_eq!(restored.len(), 1);
    let pane = next.focused_pane(restored[0]).unwrap();
    let session = next.session(pane).unwrap();
    assert_eq!(
        session.reported_title().as_deref(),
        Some("Agent Conversation Title")
    );
    assert_eq!(next.pane_title(pane), "Agent Conversation Title");

    drop(next);
    let _ = std::fs::remove_dir_all(&h.dir);
}
