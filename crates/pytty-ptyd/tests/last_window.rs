//! Closing the last window with its close button (`close_windows`, as the Linux app does)
//! with `[restore] processes`, through the core and the real daemon. Where the app ends
//! with its last window (Linux) that is a quit: the programs run on and come back at the
//! next launch. On macOS the app stays open, so the close ends them as any close does.
//!
//! One test in a binary of its own: the workspace saves to the state directory the
//! environment names, which is this process's.
#![cfg(unix)]

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pytty_core::{AppUi, Config, PaneId, SpawnOptions, Workspace, WorkspaceEvent};

mod support;
use support::{PTYD, alive, wait_until};

/// The app ends when its last window closes (not on macOS).
const ENDS_WITH_LAST_WINDOW: bool = !cfg!(target_os = "macos");

fn launch(state: &Path) -> Workspace {
    let mut config = Config::default();
    // This test verifies immediate close with a no-op notifier (does not drive undo expiry).
    config.window.undo_close_seconds = 0;
    let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
    ws.enable_process_daemon_in(PTYD, state.to_owned());
    ws
}

/// A window running `sh`, and its pane.
fn open_shell(ws: &mut Workspace) -> PaneId {
    let spawn = SpawnOptions {
        command: Some(vec!["/bin/sh".into()]),
        ..SpawnOptions::default()
    };
    let window = ws.open_window_with(None, &spawn).unwrap();
    ws.focused_pane(window).unwrap()
}

fn screen(ws: &Workspace, pane: PaneId) -> String {
    ws.session(pane).unwrap().text(true).unwrap()
}

fn shell_pid(ws: &Workspace, pane: PaneId) -> u32 {
    ws.session(pane).unwrap().child_pid()
}

/// The close button of `pane`'s window; the events it caused.
fn close_button(ws: &mut Workspace, pane: PaneId) -> Vec<WorkspaceEvent> {
    ws.poll_events();
    let window = ws.window_of(pane).unwrap();
    ws.close_windows(&[window]).unwrap();
    ws.poll_events()
}

fn asked(events: &[WorkspaceEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            WorkspaceEvent::Ui {
                ui: AppUi::ConfirmClose(_),
                ..
            }
        )
    })
}

#[test]
fn closing_the_last_window_keeps_its_programs_where_the_app_ends_with_it() {
    let home = std::env::temp_dir().join(format!("kptyd-last-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&home)
        .unwrap();
    // SAFETY: the only test of this binary; no other thread reads the environment yet.
    unsafe { std::env::set_var("XDG_STATE_HOME", &home) };
    let state: PathBuf = pytty_core::default_state_dir().unwrap();
    assert!(state.starts_with(&home), "{}", state.display());

    let mut ws = launch(&state);
    let other = open_shell(&mut ws);
    let other_shell = shell_pid(&ws, other);
    let pane = open_shell(&mut ws);
    let shell = shell_pid(&ws, pane);
    ws.session(pane)
        .unwrap()
        .write(b"echo marker-$((40 + 2)); sleep 300\n");
    wait_until("no marker or sleep", || {
        screen(&ws, pane).contains("marker-42")
            && ws
                .session(pane)
                .unwrap()
                .foreground_process()
                .map(|p| p.name)
                == Some("sleep".into())
    });

    // A window closed while another stays open ends its program: the app runs on.
    let events = close_button(&mut ws, other);
    assert!(!events.contains(&WorkspaceEvent::Quit), "{events:?}");
    wait_until("the closed window's program survived", || {
        !alive(other_shell)
    });

    // The last window: the app ends with it.
    let events = close_button(&mut ws, pane);
    if !ENDS_WITH_LAST_WINDOW {
        // macOS stays open: the close ends the busy program, so it asks first.
        assert!(asked(&events), "{events:?}");
        ws.close_pane(pane);
        wait_until("the program survived its pane", || !alive(shell));
        drop(ws);
        std::fs::remove_dir_all(&home).unwrap();
        return;
    }
    // A quit: the busy program runs on in the daemon, so there is nothing to ask, and the
    // window stays for the save.
    assert!(
        !asked(&events),
        "asked as if the close ended the program: {events:?}"
    );
    assert!(events.contains(&WorkspaceEvent::Quit), "{events:?}");
    assert!(
        ws.window_of(pane).is_some(),
        "the window closed before the save"
    );
    ws.save_on_quit().unwrap();
    drop(ws);
    assert!(alive(shell), "closing the last window ended its program");

    // The next launch shows the same program with its screen.
    let mut ws = launch(&state);
    let windows = ws.restore_on_launch().unwrap();
    assert_eq!(windows.len(), 1);
    let pane = ws.focused_pane(windows[0]).unwrap();
    assert_eq!(shell_pid(&ws, pane), shell);
    assert!(
        screen(&ws, pane).contains("marker-42"),
        "{:?}",
        screen(&ws, pane)
    );

    ws.close_pane(pane);
    wait_until("the program survived its pane", || !alive(shell));
    drop(ws);
    std::fs::remove_dir_all(&home).unwrap();
}
