//! Which windows the next launch restores, with real programs: the windows open at quit,
//! or the last window when the user closed it and the app ended with it (not on macOS,
//! where the app stays open).
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use kukka_core::workspace::{AppUi, WindowFrame, WindowState};
use kukka_core::{
    Action, Config, Direction, Frame, LayoutNodeKind, Notify, PaneId, WindowId, Workspace,
    WorkspaceEvent,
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
        let dir = std::env::temp_dir().join(format!("kukka-{name}-{}", std::process::id()));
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
) -> Option<(kukka_core::workspace::CloseRequestId, Action, usize)> {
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
