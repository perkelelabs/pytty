//! A launch of a new build replaces the daemon of the old build (ADR 0023): the next
//! workspace finds the daemon at another path, the daemon replaces itself before the
//! first attach, and each pane comes back with its program and its screen. On macOS the
//! daemon refuses to replace itself until the macOS form of the `exec` is in place: there
//! the test checks that the new build goes on with the old daemon and its panes.
//!
//! One test in a binary of its own: the workspace saves to the state directory the
//! environment names, which is this process's.
#![cfg(unix)]

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kukka_core::{Config, PaneId, SpawnOptions, Workspace};
use kukka_pty::Daemon;

mod support;
use support::{PTYD, alive, wait_until};

/// A workspace as the app makes it at launch, with the daemon at `program`.
fn launch(state: &Path, program: &Path) -> Workspace {
    let (mut ws, _) = Workspace::new(Config::default(), Arc::new(|_| {}));
    ws.enable_process_daemon_in(program, state.to_owned());
    ws
}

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

/// The daemon's process id, from a connection of its own that ends at once.
fn daemon_pid(state: &Path) -> u32 {
    Daemon::connect_running(state).unwrap().unwrap().pid()
}

#[test]
fn a_launch_of_a_new_build_replaces_the_daemon() {
    let home = std::env::temp_dir().join(format!("kptyd-up-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&home)
        .unwrap();
    // SAFETY: the only test of this binary; no other thread reads the environment yet.
    unsafe { std::env::set_var("XDG_STATE_HOME", &home) };
    let state: PathBuf = kukka_core::default_state_dir().unwrap();

    let mut ws = launch(&state, Path::new(PTYD));
    let panes = [open_shell(&mut ws), open_shell(&mut ws)];
    let mut shells = Vec::new();
    for (n, pane) in panes.into_iter().enumerate() {
        let session = ws.session(pane).unwrap();
        session.write(format!("echo marker-$((40 + {n}))\n").as_bytes());
        shells.push(session.child_pid());
    }
    for (n, pane) in panes.into_iter().enumerate() {
        wait_until("no marker on screen", || {
            screen(&ws, pane).contains(&format!("marker-{}", 40 + n))
        });
    }
    let old = daemon_pid(&state);
    ws.save_on_quit().unwrap();
    drop(ws);

    // The new build: its daemon is another file.
    let new = home.join("kukka-ptyd-new");
    std::fs::copy(PTYD, &new).unwrap();
    let mut ws = launch(&state, &new);
    let windows = ws.restore_on_launch().unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(daemon_pid(&state), old, "another daemon runs");
    #[cfg(target_os = "linux")]
    assert_eq!(std::fs::read_link(format!("/proc/{old}/exe")).unwrap(), new);
    for (n, window) in windows.into_iter().enumerate() {
        let pane = ws.focused_pane(window).unwrap();
        assert_eq!(ws.session(pane).unwrap().child_pid(), shells[n]);
        let text = screen(&ws, pane);
        assert!(text.contains(&format!("marker-{}", 40 + n)), "{text:?}");
    }

    // The same build at the next launch: the daemon stays as it is.
    ws.save_on_quit().unwrap();
    drop(ws);
    let mut ws = launch(&state, &new);
    assert_eq!(ws.restore_on_launch().unwrap().len(), 2);
    assert_eq!(daemon_pid(&state), old);
    ws.end_programs_on_quit();
    ws.save_on_quit().unwrap();
    drop(ws);
    for shell in shells {
        wait_until("a program survived the end", || !alive(shell));
    }
    let socket = Daemon::socket_path(&state);
    wait_until("the daemon stayed without sessions", || !socket.exists());
    std::fs::remove_dir_all(&home).unwrap();
}
