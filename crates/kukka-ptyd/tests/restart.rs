//! Relaunch to Update through the core, with the real daemon: the restart keeps the programs
//! of the windows and of the hotkey window, the new build replaces the daemon, and the
//! hotkey window waits for the hotkey with its programs. Without a hotkey in the config its
//! programs come back as tabs of the first window.
//!
//! One test in a binary of its own: the workspace saves to the state directory the
//! environment names, which is this process's.
#![cfg(unix)]

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kukka_core::update::{InfoSource, Watch};
use kukka_core::{Action, Config, PaneId, SpawnOptions, Workspace, WorkspaceEvent};
use kukka_pty::Daemon;

mod support;
use support::{PTYD, alive, wait_until};

const HOTKEY: &str = "ctrl+`";

/// A workspace as the app makes it at launch, with the daemon at `program`.
fn launch(state: &Path, program: &Path, hotkey: &str) -> Workspace {
    let mut config = Config::default();
    config.hotkey.shortcut = hotkey.into();
    config.terminal.command = vec!["/bin/sh".into()];
    let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
    ws.enable_process_daemon_in(program, state.to_owned());
    ws
}

fn shell_in(ws: &Workspace, window: kukka_core::WindowId) -> PaneId {
    ws.focused_pane(window).unwrap()
}

fn screen(ws: &Workspace, pane: PaneId) -> String {
    ws.session(pane).unwrap().text(true).unwrap()
}

/// A marker on the screen of `pane`, and `sleep` in the foreground.
fn start_program(ws: &Workspace, pane: PaneId, marker: u32) -> u32 {
    let session = ws.session(pane).unwrap();
    session.write(format!("echo marker-$(({marker} + 0)); sleep 300\n").as_bytes());
    wait_until("no marker on screen", || {
        screen(ws, pane).contains(&format!("marker-{marker}"))
    });
    wait_until("sleep did not start", || {
        let process = ws.session(pane).and_then(|s| s.foreground_process());
        process.is_some_and(|p| p.name == "sleep")
    });
    session.child_pid()
}

fn daemon_pid(state: &Path) -> u32 {
    Daemon::connect_running(state).unwrap().unwrap().pid()
}

/// A newer build is installed: the core sees the new app file, as at an update.
fn install_newer_build(ws: &mut Workspace, dir: &Path) {
    let app = dir.join("kukka");
    std::fs::write(&app, "old").unwrap();
    let watch = Watch {
        files: vec![app.clone()],
        marker: None,
        info: InfoSource::File(dir.join("build-info")),
    };
    ws.watch_installed_build_with("1.2.3", watch, Some(dir.to_owned()));
    std::fs::write(dir.join("build-info.new"), "version = \"1.2.4\"\n").unwrap();
    std::fs::rename(dir.join("build-info.new"), dir.join("build-info")).unwrap();
    std::fs::write(dir.join("kukka.new"), "new").unwrap();
    std::fs::rename(dir.join("kukka.new"), &app).unwrap();
    ws.check_installed_build();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ws.poll_events().contains(&WorkspaceEvent::UpdateInstalled) {
        assert!(Instant::now() < deadline, "no notice of the newer build");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Relaunch to Update with nothing to ask, then the normal shutdown.
fn relaunch(mut ws: Workspace, pane: PaneId) {
    ws.poll_events();
    ws.perform(Action::RelaunchToUpdate, pane).unwrap();
    let events = ws.poll_events();
    assert!(events.contains(&WorkspaceEvent::Quit), "{events:?}");
    assert!(ws.restarting());
    ws.save_on_quit().unwrap();
}

#[test]
fn a_restart_keeps_the_programs_and_the_hotkey_window() {
    let home = std::env::temp_dir().join(format!("kptyd-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&home)
        .unwrap();
    // SAFETY: the only test of this binary; no other thread reads the environment yet.
    unsafe { std::env::set_var("XDG_STATE_HOME", &home) };
    let state: PathBuf = kukka_core::default_state_dir().unwrap();
    let install = home.join("install");
    std::fs::create_dir(&install).unwrap();

    let mut ws = launch(&state, Path::new(PTYD), HOTKEY);
    let window = ws.open_window_with(None, &SpawnOptions::default()).unwrap();
    let pane = shell_in(&ws, window);
    let shell = start_program(&ws, pane, 42);
    let quick = ws.open_hotkey_window().unwrap();
    ws.set_hotkey_window_shown(true);
    let quick_shell = start_program(&ws, shell_in(&ws, quick), 7);
    let old = daemon_pid(&state);
    install_newer_build(&mut ws, &install);
    // The program of the hotkey window stays too, so there is nothing to ask.
    relaunch(ws, pane);
    assert!(alive(shell) && alive(quick_shell), "a program ended");
    let saved = std::fs::read_to_string(state.join("session.toml")).unwrap();
    assert!(saved.contains("restart = true"), "{saved}");
    assert!(saved.contains("[hotkey]\nshown = true"), "{saved}");

    // The new build, with its daemon at another path.
    let new = home.join("kukka-ptyd-new");
    std::fs::copy(PTYD, &new).unwrap();
    let mut ws = launch(&state, &new, HOTKEY);
    let windows = ws.restore_on_launch().unwrap();
    assert!(ws.restarted());
    assert_eq!(windows.len(), 1, "the hotkey window waits");
    assert_eq!(daemon_pid(&state), old, "another daemon runs");
    #[cfg(target_os = "linux")]
    assert_eq!(std::fs::read_link(format!("/proc/{old}/exe")).unwrap(), new);
    let pane = shell_in(&ws, windows[0]);
    assert_eq!(ws.session(pane).unwrap().child_pid(), shell);
    assert!(screen(&ws, pane).contains("marker-42"));
    assert!(ws.hotkey_was_shown());
    ws.poll_events();
    let quick = ws.open_hotkey_window().unwrap();
    assert!(
        ws.poll_events()
            .contains(&WorkspaceEvent::WindowOpened(quick))
    );
    let quick_pane = shell_in(&ws, quick);
    assert_eq!(ws.session(quick_pane).unwrap().child_pid(), quick_shell);
    assert!(screen(&ws, quick_pane).contains("marker-7"));

    // A restart to a launch without a hotkey shortcut: the hotkey window waits too, because
    // the toggle command can show it.
    install_newer_build(&mut ws, &install);
    relaunch(ws, pane);
    let mut ws = launch(&state, &new, "");
    let windows = ws.restore_on_launch().unwrap();
    assert_eq!(windows.len(), 1);
    let tabs = ws.snapshot(windows[0]).unwrap().tabs;
    assert_eq!(tabs.len(), 1, "{tabs:?}");
    assert_eq!(ws.session(tabs[0].focused).unwrap().child_pid(), shell);
    let quick = ws.open_hotkey_window().unwrap();
    let quick_pane = shell_in(&ws, quick);
    assert_eq!(ws.session(quick_pane).unwrap().child_pid(), quick_shell);

    ws.end_programs_on_quit();
    ws.save_on_quit().unwrap();
    drop(ws);
    for pid in [shell, quick_shell] {
        wait_until("a program survived the end", || !alive(pid));
    }
    let socket = Daemon::socket_path(&state);
    wait_until("the daemon stayed without sessions", || !socket.exists());
    std::fs::remove_dir_all(&home).unwrap();
}
