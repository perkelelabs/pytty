#![cfg(unix)]
//! `terminal.timestamps` and a profile's `timestamps` reach the open panes when the config
//! changes; a pane where `toggle_timestamps` was used keeps its own state. While a pane shows
//! them, its terminal grid has the timestamp column's columns less.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kukka_core::frame_types::TIMESTAMP_COLUMNS;
use kukka_core::{
    Action, Config, ConfigValue, Frame, Notify, PaneId, SpawnOptions, Workspace, WorkspaceEvent,
};

const SHELL: &str = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n";

/// A config file in a directory of its own; removed on drop.
struct ConfigDir(PathBuf);

impl ConfigDir {
    fn new(name: &str, text: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("kukka-{name}-{}", std::process::id()));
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
    let script = r"printf '\033]7;file:///kukka-stamps/a\007'; read x; printf '\033]7;file:///elsewhere\007'; read y";
    let config = Config::from_toml(&format!(
        r#"
        [terminal]
        command = ["/bin/sh", "-c", "{script}"]
        [profiles.t]
        timestamps = true
        when = [{{ cwd = "/kukka-stamps/**" }}]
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
