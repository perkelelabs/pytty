#![cfg(unix)]
//! `terminal.timestamps` and a profile's `timestamps` reach the open panes when the config
//! changes; a pane where `toggle_timestamps` was used keeps its own state. While a pane shows
//! them, its terminal grid has the timestamp column's columns less.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pytty_core::frame_types::TIMESTAMP_COLUMNS;
use pytty_core::{
    Action, Config, ConfigValue, Frame, Notify, PaneId, SpawnOptions, Workspace, WorkspaceEvent,
};

const SHELL: &str = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n";

/// A config file in a directory of its own; removed on drop.
struct ConfigDir(PathBuf);

impl ConfigDir {
    fn new(name: &str, text: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pytty-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), text).unwrap();
        Self(dir)
    }

    fn path(&self) -> PathBuf {
        self.0.join("config.toml")
    }
}

impl Drop for ConfigDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn load(path: &Path) -> Workspace {
    let (ws, problems) = Workspace::load(Some(path.to_owned()), Arc::new(|_| {}));
    assert!(problems.is_empty(), "{problems:?}");
    ws
}

fn shown(ws: &Workspace, pane: PaneId) -> bool {
    ws.session(pane).unwrap().timestamps()
}

/// The columns of the pane's terminal grid once it drew a frame.
fn grid_cols(ws: &Workspace, pane: PaneId) -> u16 {
    let session = ws.session(pane).unwrap();
    session.fill_frame(&mut Frame::default()).unwrap();
    session.size().cols
}

/// A window's pane without timestamps (`window.columns`) and with them.
const WIDE: u16 = 100;
const NARROW: u16 = WIDE - TIMESTAMP_COLUMNS;

#[test]
fn the_option_reaches_open_and_new_panes() {
    let dir = ConfigDir::new("timestamps-option", SHELL);
    let mut ws = load(&dir.path());
    let window = ws.open_window(None).unwrap();
    let first = ws.focused_pane(window).unwrap();
    assert!(!shown(&ws, first));
    assert_eq!(grid_cols(&ws, first), WIDE);

    // The preferences' switch.
    ws.set_config("terminal.timestamps", true).unwrap();
    assert!(shown(&ws, first), "the open pane follows the option");
    let mut frame = Frame::default();
    ws.session(first).unwrap().fill_frame(&mut frame).unwrap();
    assert!(frame.timestamps.is_some(), "and its frames carry the times");
    assert_eq!(frame.cols, NARROW, "beside a narrower grid");
    assert!(ws.perform_id("split:right", first).unwrap());
    let second = ws.focused_pane(window).unwrap();
    assert!(shown(&ws, second), "a new pane starts with the option");
    assert_eq!(
        grid_cols(&ws, second),
        WIDE / 2 - TIMESTAMP_COLUMNS,
        "half the pane"
    );

    // An edit of the file.
    std::fs::write(dir.path(), format!("{SHELL}timestamps = false\n")).unwrap();
    assert!(ws.reload_config());
    assert!(!shown(&ws, first) && !shown(&ws, second));
    assert_eq!(grid_cols(&ws, first), WIDE);
    assert_eq!(grid_cols(&ws, second), WIDE / 2);
}

#[test]
fn a_toggled_pane_keeps_its_state() {
    let dir = ConfigDir::new("timestamps-toggled", SHELL);
    let mut ws = load(&dir.path());
    let window = ws.open_window(None).unwrap();
    let toggled = ws.focused_pane(window).unwrap();
    assert!(ws.perform_id("split:right", toggled).unwrap());
    let other = ws.focused_pane(window).unwrap();

    assert!(ws.perform(Action::ToggleTimestamps, toggled).unwrap());
    assert!(shown(&ws, toggled) && !shown(&ws, other));
    assert_eq!(grid_cols(&ws, toggled), NARROW);
    assert_eq!(grid_cols(&ws, other), WIDE / 2);
    ws.set_config("terminal.timestamps", true).unwrap();
    assert!(shown(&ws, toggled) && shown(&ws, other));
    ws.set_config("terminal.timestamps", false).unwrap();
    assert!(shown(&ws, toggled), "the toggle wins over the option");
    assert!(!shown(&ws, other));

    // Off again with the toggle, and still its own after the option changes.
    assert!(ws.perform(Action::ToggleTimestamps, toggled).unwrap());
    assert_eq!(grid_cols(&ws, toggled), WIDE);
    ws.set_config("terminal.timestamps", true).unwrap();
    assert!(!shown(&ws, toggled) && shown(&ws, other));
    assert_eq!(grid_cols(&ws, other), WIDE / 2 - TIMESTAMP_COLUMNS);
}

#[test]
fn a_profile_value_wins_over_the_option() {
    let profiles = "[profiles.quiet]\ntimestamps = false\n";
    let dir = ConfigDir::new("timestamps-profile", &format!("{SHELL}{profiles}"));
    let mut ws = load(&dir.path());
    let window = ws.open_window(None).unwrap();
    let plain = ws.focused_pane(window).unwrap();
    let spawn = SpawnOptions {
        profile: Some("quiet".into()),
        ..SpawnOptions::default()
    };
    assert!(ws.perform_with(Action::NewTab, plain, &spawn).unwrap());
    let quiet = ws.focused_pane(window).unwrap();

    ws.set_config("terminal.timestamps", true).unwrap();
    assert!(shown(&ws, plain));
    assert!(!shown(&ws, quiet), "the profile says no");
    assert_eq!(grid_cols(&ws, plain), NARROW);
    assert_eq!(grid_cols(&ws, quiet), WIDE);

    // The profile's value changes in the file.
    let text = format!("{SHELL}timestamps = true\n[profiles.quiet]\ntimestamps = true\n");
    std::fs::write(dir.path(), text).unwrap();
    assert!(ws.reload_config());
    assert!(shown(&ws, quiet));
    assert_eq!(grid_cols(&ws, quiet), NARROW);
}

/// The Profiles page writes `profiles.<name>.timestamps`: on, off, and "Not set" (the
/// option applies). The grid follows each time.
#[test]
fn the_profiles_page_value_moves_the_grid() {
    let dir = ConfigDir::new(
        "timestamps-profile-page",
        &format!("{SHELL}[profiles.work]\n"),
    );
    let mut ws = load(&dir.path());
    let window = ws.open_window(None).unwrap();
    let plain = ws.focused_pane(window).unwrap();
    let spawn = SpawnOptions {
        profile: Some("work".into()),
        ..SpawnOptions::default()
    };
    assert!(ws.perform_with(Action::NewTab, plain, &spawn).unwrap());
    let work = ws.focused_pane(window).unwrap();

    ws.set_config("profiles.work.timestamps", true).unwrap();
    assert_eq!(grid_cols(&ws, work), NARROW);
    assert_eq!(grid_cols(&ws, plain), WIDE, "only the panes of the profile");
    ws.set_config("terminal.timestamps", true).unwrap();
    ws.set_config("profiles.work.timestamps", false).unwrap();
    assert_eq!(grid_cols(&ws, work), WIDE);
    assert_eq!(grid_cols(&ws, plain), NARROW);
    ws.set_config("profiles.work.timestamps", ConfigValue::Unset)
        .unwrap();
    assert!(shown(&ws, work), "not set: the option applies");
    assert_eq!(grid_cols(&ws, work), NARROW);
}

#[test]
fn a_switched_profile_brings_its_timestamps() {
    let script = r"printf '\033]7;file:///pytty-stamps/a\007'; read x; printf '\033]7;file:///elsewhere\007'; read y";
    let config = Config::from_toml(&format!(
        r#"
        [terminal]
        command = ["/bin/sh", "-c", "{script}"]
        [profiles.t]
        timestamps = true
        when = [{{ cwd = "/pytty-stamps/**" }}]
        "#,
        script = script.replace('\\', "\\\\")
    ))
    .unwrap();
    let (wake, woken) = mpsc::channel();
    let (mut ws, problems) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    let wait_for_switch = |ws: &mut Workspace| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let _ = woken.recv_timeout(Duration::from_millis(50));
            if ws
                .poll_events()
                .contains(&WorkspaceEvent::PaneAppearanceChanged { pane })
            {
                return;
            }
            assert!(Instant::now() < deadline, "no profile switch");
        }
    };

    wait_for_switch(&mut ws);
    assert_eq!(ws.pane_profile(pane), Some("t"));
    assert!(shown(&ws, pane), "the profile turns them on");
    assert_eq!(grid_cols(&ws, pane), NARROW);
    ws.session(pane).unwrap().write(b"\n");
    wait_for_switch(&mut ws);
    assert_eq!(ws.pane_profile(pane), None);
    assert!(!shown(&ws, pane), "back to the option");
    assert_eq!(grid_cols(&ws, pane), WIDE);
}

/// `terminal.timestamp_repeat_mark` (on by default) reaches the frames of open panes at
/// once, from the preferences and from an edit of the file, and new panes start with it.
#[test]
fn the_repeat_mark_option_applies_at_once() {
    let text = format!("{SHELL}timestamps = true\n");
    let dir = ConfigDir::new("timestamps-repeat-mark", &text);
    let mut ws = load(&dir.path());
    let window = ws.open_window(None).unwrap();
    let first = ws.focused_pane(window).unwrap();
    let mark = |ws: &Workspace, pane| {
        let mut frame = Frame::default();
        ws.session(pane).unwrap().fill_frame(&mut frame).unwrap();
        frame.timestamps.map(|t| t.repeat_mark)
    };
    assert_eq!(mark(&ws, first), Some(true), "on by default");

    // The preferences' switch.
    ws.set_config("terminal.timestamp_repeat_mark", false)
        .unwrap();
    assert_eq!(mark(&ws, first), Some(false));
    assert!(ws.perform_id("split:right", first).unwrap());
    let second = ws.focused_pane(window).unwrap();
    assert_eq!(mark(&ws, second), Some(false), "a new pane starts without");

    // An edit of the file.
    std::fs::write(dir.path(), format!("{text}timestamp_repeat_mark = true\n")).unwrap();
    assert!(ws.reload_config());
    assert_eq!(mark(&ws, first), Some(true));
    assert_eq!(mark(&ws, second), Some(true));
}

fn wait_for(
    ws: &mut Workspace,
    woken: &mpsc::Receiver<()>,
    what: &str,
    done: impl Fn(&Workspace) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        ws.poll_events();
        if done(ws) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        let _ = woken.recv_timeout(Duration::from_millis(20));
    }
}

fn load_with_wakeup(path: &Path) -> (Workspace, mpsc::Receiver<()>) {
    let (wake, woken) = mpsc::channel();
    let (ws, problems) = Workspace::load(
        Some(path.to_owned()),
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");
    (ws, woken)
}

/// An agent program of `[sidebar] agent_programs` hides the timestamp column while it runs,
/// and gives it back when it exits to the shell.
#[test]
fn an_agent_program_hides_timestamps_until_it_ends() {
    let dir = ConfigDir::new("timestamps-agent-program", "");
    let pid_file = dir.0.join("agent.pid");
    let script = format!(
        "set -m; read x; /bin/sh -c 'echo $$ > {pid}; exec sleep 60'; printf '\\033]133;A\\033\\\\'; read y",
        pid = pid_file.display()
    );
    let mut config = Config::default();
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script];
    config.terminal.timestamps = true;
    config.sidebar.agent_programs.push("sleep".into());
    let (wake, woken) = mpsc::channel();
    let (mut ws, problems) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");

    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    assert!(shown(&ws, pane));
    assert_eq!(grid_cols(&ws, pane), NARROW);

    // Start the agent program.
    ws.session(pane).unwrap().write(b"\n");
    wait_for(&mut ws, &woken, "sleep as an agent pane", |ws| {
        ws.agent_pane(pane).is_some()
    });
    assert!(!shown(&ws, pane));
    let mut frame = Frame::default();
    ws.session(pane).unwrap().fill_frame(&mut frame).unwrap();
    assert!(frame.timestamps.is_none());
    assert_eq!(frame.cols, WIDE);

    // End the agent program and return to the shell prompt.
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let status = std::process::Command::new("kill")
        .arg(pid.trim())
        .status()
        .unwrap();
    assert!(status.success());
    wait_for(&mut ws, &woken, "the shell again", |ws| {
        ws.agent_pane(pane).is_none()
    });
    assert!(shown(&ws, pane));
    assert_eq!(grid_cols(&ws, pane), NARROW);
}

/// `toggle_timestamps` in an agent pane turns timestamps on despite the automatic hiding,
/// and keeps that choice when the option changes.
#[test]
fn toggle_timestamps_overrides_hiding_in_an_agent_pane() {
    let text = "[terminal]\ncommand = [\"sleep\", \"60\"]\ntimestamps = true\n[sidebar]\nagent_programs = [\"sleep\"]\n";
    let dir = ConfigDir::new("timestamps-agent-toggle", text);
    let (mut ws, woken) = load_with_wakeup(&dir.path());
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();

    wait_for(&mut ws, &woken, "sleep as an agent pane", |ws| {
        ws.agent_pane(pane).is_some()
    });
    assert!(!shown(&ws, pane));
    assert_eq!(grid_cols(&ws, pane), WIDE);

    assert!(ws.perform(Action::ToggleTimestamps, pane).unwrap());
    assert!(shown(&ws, pane));
    assert_eq!(grid_cols(&ws, pane), NARROW);

    ws.set_config("terminal.timestamps", false).unwrap();
    assert!(shown(&ws, pane), "the toggle wins over the option");
    assert_eq!(grid_cols(&ws, pane), NARROW);

    assert!(ws.perform(Action::ToggleTimestamps, pane).unwrap());
    assert!(!shown(&ws, pane));
    assert_eq!(grid_cols(&ws, pane), WIDE);
}

/// OSC 7501 and OSC 21337 reports hide timestamps while they live; OSC 9;4 progress alone
/// does not make an agent pane and keeps its timestamps.
#[test]
fn agent_status_reports_hide_timestamps_and_progress_alone_does_not() {
    let mut config = Config::default();
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
    config.terminal.timestamps = true;
    let (wake, woken) = mpsc::channel();
    let (mut ws, problems) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");

    let window = ws.open_window(None).unwrap();
    let base = ws.focused_pane(window).unwrap();

    let tab_with = |ws: &mut Workspace, after: PaneId, script: &str| {
        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
            ..SpawnOptions::default()
        };
        assert!(ws.perform_with(Action::NewTab, after, &spawn).unwrap());
        ws.focused_pane(window).unwrap()
    };

    let osc7501 = tab_with(
        &mut ws,
        base,
        "printf '\\033]7501;state=working:app=agy\\033\\\\'; read x; printf '\\033]133;A\\033\\\\'; read y",
    );
    let osc21337 = tab_with(
        &mut ws,
        osc7501,
        "printf '\\033]21337;status=Working\\033\\\\'; read x",
    );
    let progress = tab_with(
        &mut ws,
        osc21337,
        "printf '\\033]9;4;1;40\\033\\\\'; read x",
    );

    wait_for(&mut ws, &woken, "all three reports", |ws| {
        ws.agent_pane(osc7501).is_some()
            && !shown(ws, osc7501)
            && ws.agent_pane(osc21337).is_some()
            && !shown(ws, osc21337)
            && ws.activity().iter().any(|entry| entry.pane == progress)
    });

    assert_eq!(grid_cols(&ws, osc7501), WIDE);
    assert_eq!(grid_cols(&ws, osc21337), WIDE);
    assert!(ws.agent_pane(progress).is_none());
    assert!(shown(&ws, progress));
    assert_eq!(grid_cols(&ws, progress), NARROW);

    // End the OSC 7501 report with a prompt mark: timestamps return.
    ws.session(osc7501).unwrap().write(b"\n");
    wait_for(&mut ws, &woken, "the end of the report", |ws| {
        ws.agent_pane(osc7501).is_none() && shown(ws, osc7501)
    });
    assert_eq!(grid_cols(&ws, osc7501), NARROW);
}

/// Removing a program from `[sidebar] agent_programs` gives its pane timestamps again.
#[test]
fn changing_agent_programs_refreshes_timestamps() {
    let text = "[terminal]\ncommand = [\"sleep\", \"60\"]\ntimestamps = true\n[sidebar]\nagent_programs = [\"sleep\"]\n";
    let dir = ConfigDir::new("timestamps-agent-programs-edit", text);
    let (mut ws, woken) = load_with_wakeup(&dir.path());
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();

    wait_for(&mut ws, &woken, "sleep as an agent pane", |ws| {
        ws.agent_pane(pane).is_some()
    });
    assert!(!shown(&ws, pane));
    assert_eq!(grid_cols(&ws, pane), WIDE);

    ws.set_config("sidebar.agent_programs", ConfigValue::List(Vec::new()))
        .unwrap();
    assert!(shown(&ws, pane));
    assert_eq!(grid_cols(&ws, pane), NARROW);
}

/// A pane that is an agent pane only through an OSC 7501 `done` report gets timestamps
/// back once the user views it.
#[test]
fn viewing_a_done_report_restores_timestamps() {
    let mut config = Config::default();
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
    config.terminal.timestamps = true;
    let (wake, woken) = mpsc::channel();
    let (mut ws, problems) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");

    let window = ws.open_window(None).unwrap();
    ws.set_window_focused(window, true);
    let first = ws.focused_pane(window).unwrap();
    let spawn = SpawnOptions {
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "read x; printf '\\033]7501;state=done:app=agy\\033\\\\'; read y".into(),
        ]),
        ..SpawnOptions::default()
    };
    assert!(ws.perform_with(Action::NewTab, first, &spawn).unwrap());
    let second = ws.focused_pane(window).unwrap();

    // Switch back to the first tab before the second tab reports `done`.
    assert!(ws.focus_pane(first));
    ws.session(second).unwrap().write(b"\n");
    wait_for(
        &mut ws,
        &woken,
        "the done report in the background tab",
        |ws| ws.agent_pane(second).is_some() && !shown(ws, second),
    );
    assert_eq!(grid_cols(&ws, second), WIDE);

    // Viewing the second tab clears the `done` report and restores timestamps.
    assert!(ws.focus_pane(second));
    assert!(ws.agent_pane(second).is_none());
    assert!(shown(&ws, second));
    assert_eq!(grid_cols(&ws, second), NARROW);
}
