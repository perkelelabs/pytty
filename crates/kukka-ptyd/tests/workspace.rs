//! `[restore] processes` through the core, with the real daemon: quitting leaves the
//! programs running and the next workspace shows them again.
//!
//! One test in a binary of its own: the workspace saves to the state directory the
//! environment names, which is this process's.
#![cfg(unix)]

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kukka_core::{
    Action, AppUi, Config, PaneId, PaneScope, SpawnOptions, Workspace, WorkspaceEvent,
};

mod support;
use support::{PTYD, alive, eventually, wait_until};

/// The command [`open_shell`] starts, as `session.toml` saves it.
const LAUNCH: &str = r#"launch = ["/bin/sh"]"#;

/// A workspace as the app makes it at launch, with the daemon enabled.
fn launch(state: &Path, change: impl FnOnce(&mut Config)) -> Workspace {
    let mut config = Config::default();
    change(&mut config);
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

fn run(ws: &Workspace, pane: PaneId, line: &str) {
    ws.session(pane)
        .unwrap()
        .write(format!("{line}\n").as_bytes());
}

fn wait_for_text(ws: &Workspace, pane: PaneId, needle: &str) {
    wait_until(&format!("no {needle:?} on screen"), || {
        screen(ws, pane).contains(needle)
    });
}

fn foreground(ws: &Workspace, pane: PaneId) -> Option<String> {
    Some(ws.session(pane)?.foreground_process()?.name)
}

fn quits_without_asking(ws: &mut Workspace, action: Action, pane: PaneId) -> bool {
    ws.poll_events();
    ws.perform(action, pane).unwrap();
    let events = ws.poll_events();
    let asked = events.iter().any(|event| {
        matches!(
            event,
            WorkspaceEvent::Ui {
                ui: AppUi::ConfirmClose(_),
                ..
            }
        )
    });
    assert_ne!(asked, events.contains(&WorkspaceEvent::Quit), "{events:?}");
    !asked
}

#[test]
fn programs_outlive_the_app_until_their_pane_closes() {
    let home = std::env::temp_dir().join(format!("kptyd-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&home)
        .unwrap();
    // SAFETY: the only test of this binary; no other thread reads the environment yet.
    unsafe { std::env::set_var("XDG_STATE_HOME", &home) };
    let state: PathBuf = kukka_core::default_state_dir().unwrap();
    assert!(state.starts_with(&home), "{}", state.display());

    // A shell with a program in the foreground and something on its screen.
    let mut ws = launch(&state, |_| {});
    let pane = open_shell(&mut ws);
    let shell = ws.session(pane).unwrap().child_pid();
    assert!(
        ws.session(pane).unwrap().daemon_session().is_some(),
        "not a daemon session"
    );
    run(&ws, pane, "echo marker-$((40 + 2)); sleep 300");
    wait_for_text(&ws, pane, "marker-42");
    wait_until("sleep did not start", || {
        foreground(&ws, pane).as_deref() == Some("sleep")
    });
    assert_eq!(ws.busy_panes(PaneScope::All), [pane]);

    // Quitting ends nothing, so it has nothing to ask.
    assert!(quits_without_asking(&mut ws, Action::Quit, pane));
    ws.save_on_quit().unwrap();
    drop(ws);
    assert!(alive(shell), "the program ended with the app");
    let saved = std::fs::read_to_string(state.join("session.toml")).unwrap();
    assert!(saved.contains("process = \""), "{saved}");
    // How the program started, for one that reports how to start it again (OSC 7577).
    assert!(saved.contains(LAUNCH), "{saved}");
    assert!(
        !state.join("pane-0.snapshot").exists(),
        "the screen went to disk"
    );

    // The next launch shows the same program with its screen, and keeps how it started
    // whatever the config says now.
    let mut ws = launch(&state, |config| {
        config.terminal.command = vec!["/kukka/not/this/shell".into()];
    });
    let windows = ws.restore_on_launch().unwrap();
    assert_eq!(windows.len(), 1);
    let known_as = pane;
    let pane = ws.focused_pane(windows[0]).unwrap();
    assert_eq!(ws.session(pane).unwrap().child_pid(), shell);
    assert_eq!(
        pane, known_as,
        "KUKKA_PANE in the program's environment is stale"
    );
    assert!(
        screen(&ws, pane).contains("marker-42"),
        "{:?}",
        screen(&ws, pane)
    );
    assert_eq!(foreground(&ws, pane).as_deref(), Some("sleep"));

    // Lost its saved workspace (as after a crash): the program comes back in a tab anyway.
    ws.save_on_quit().unwrap();
    drop(ws);
    let saved = std::fs::read_to_string(state.join("session.toml")).unwrap();
    assert!(saved.contains(LAUNCH), "{saved}");
    std::fs::remove_file(state.join("session.toml")).unwrap();
    let mut ws = launch(&state, |_| {});
    let windows = ws.restore_on_launch().unwrap();
    assert_eq!(windows.len(), 1);
    let pane = ws.focused_pane(windows[0]).unwrap();
    assert_eq!(ws.session(pane).unwrap().child_pid(), shell);

    // Closing the pane ends its program.
    ws.close_pane(pane);
    wait_until("the program survived its pane", || !alive(shell));

    // The hotkey window is not saved, so quitting ends its program and asks about it;
    // the program of the other window is kept and comes back alone.
    let kept = open_shell(&mut ws);
    let kept_shell = ws.session(kept).unwrap().child_pid();
    let hotkey = open_shell(&mut ws);
    ws.set_hotkey_window(ws.window_of(hotkey).unwrap());
    let hotkey_shell = ws.session(hotkey).unwrap().child_pid();
    run(&ws, hotkey, "sleep 300");
    wait_until("sleep did not start", || {
        foreground(&ws, hotkey).as_deref() == Some("sleep")
    });
    assert!(!quits_without_asking(&mut ws, Action::Quit, hotkey));
    ws.save_on_quit().unwrap();
    drop(ws);
    wait_until("the hotkey window's program survived quit", || {
        !alive(hotkey_shell)
    });
    assert!(alive(kept_shell), "the saved window's program ended");
    let mut ws = launch(&state, |_| {});
    let windows = ws.restore_on_launch().unwrap();
    assert_eq!(windows.len(), 1);
    let kept = ws.focused_pane(windows[0]).unwrap();
    assert_eq!(ws.session(kept).unwrap().child_pid(), kept_shell);
    ws.close_pane(kept);
    wait_until("the program survived its pane", || !alive(kept_shell));

    // Quitting to end the programs asks, as it ends them, and leaves nothing behind.
    let pane = open_shell(&mut ws);
    let shell = ws.session(pane).unwrap().child_pid();
    run(&ws, pane, "sleep 300");
    wait_until("sleep did not start", || {
        foreground(&ws, pane).as_deref() == Some("sleep")
    });
    assert!(!quits_without_asking(
        &mut ws,
        Action::QuitAndEndPrograms,
        pane
    ));
    let Some(WorkspaceEvent::Ui {
        ui: AppUi::ConfirmClose(request),
        ..
    }) = ws
        .perform(Action::QuitAndEndPrograms, pane)
        .map(|_| ws.poll_events().pop())
        .unwrap()
    else {
        panic!("no confirmation");
    };
    assert!(ws.confirm_close(request, true));
    assert!(ws.poll_events().contains(&WorkspaceEvent::Quit));
    ws.save_on_quit().unwrap();
    drop(ws);
    wait_until("the program survived quit_and_end_programs", || {
        !alive(shell)
    });
    let saved = std::fs::read_to_string(state.join("session.toml")).unwrap();
    assert!(!saved.contains("process"), "{saved}");

    // Turned off between launches: what was left running is ended, not forgotten.
    let mut ws = launch(&state, |_| {});
    let pane = open_shell(&mut ws);
    let shell = ws.session(pane).unwrap().child_pid();
    let session = ws.session(pane).unwrap().daemon_session();
    assert!(session.is_some(), "not a daemon session");
    ws.save_on_quit().unwrap();
    drop(ws);
    assert!(alive(shell));
    let daemon = kukka_pty::Daemon::connect_running(&state).unwrap();
    let sessions = daemon.as_ref().map(|daemon| daemon.sessions().unwrap());
    assert_eq!(
        sessions.map(|s| s.len()),
        Some(1),
        "{session:?} is not left running"
    );
    drop(daemon);
    let mut ws = launch(&state, |config| config.restore.processes = false);
    let windows = ws.restore_on_launch().unwrap();
    if !eventually(|| !alive(shell)) {
        let daemon = kukka_pty::Daemon::connect_running(&state);
        let sessions = daemon.as_ref().map(|d| d.as_ref().map(|d| d.sessions()));
        panic!("a program ran on with programs not kept: the daemon has {sessions:?}");
    }
    // Its pane is restored with a new shell, which is the app's own child again.
    let pane = ws.focused_pane(windows[0]).unwrap();
    assert!(ws.session(pane).unwrap().daemon_session().is_none());
    drop(ws);

    // With nothing left to run, the daemon is gone and so is its socket.
    let socket = kukka_pty::Daemon::socket_path(&state);
    wait_until("the daemon stayed without sessions", || !socket.exists());
    std::fs::remove_dir_all(&home).unwrap();
}
