#![cfg(unix)]
//! `terminal.timestamps` and a profile's `timestamps` reach the open panes when the config
//! changes; a pane where `toggle_timestamps` was used keeps its own state.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kukka_core::{Action, Config, Frame, Notify, PaneId, SpawnOptions, Workspace, WorkspaceEvent};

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

#[test]
fn the_option_reaches_open_and_new_panes() {
    let dir = ConfigDir::new("timestamps-option", SHELL);
    let mut ws = load(&dir.path());
    let window = ws.open_window(None).unwrap();
    let first = ws.focused_pane(window).unwrap();
    assert!(!shown(&ws, first));

    // The preferences' switch.
    ws.set_config("terminal.timestamps", true).unwrap();
    assert!(shown(&ws, first), "the open pane follows the option");
    let mut frame = Frame::default();
    ws.session(first).unwrap().fill_frame(&mut frame).unwrap();
    assert!(frame.timestamps.is_some(), "and its frames carry the times");
    assert!(ws.perform_id("split:right", first).unwrap());
    let second = ws.focused_pane(window).unwrap();
    assert!(shown(&ws, second), "a new pane starts with the option");

    // An edit of the file.
    std::fs::write(dir.path(), format!("{SHELL}timestamps = false\n")).unwrap();
    assert!(ws.reload_config());
    assert!(!shown(&ws, first) && !shown(&ws, second));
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
    ws.set_config("terminal.timestamps", true).unwrap();
    assert!(shown(&ws, toggled) && shown(&ws, other));
    ws.set_config("terminal.timestamps", false).unwrap();
    assert!(shown(&ws, toggled), "the toggle wins over the option");
    assert!(!shown(&ws, other));

    // Off again with the toggle, and still its own after the option changes.
    assert!(ws.perform(Action::ToggleTimestamps, toggled).unwrap());
    ws.set_config("terminal.timestamps", true).unwrap();
    assert!(!shown(&ws, toggled) && shown(&ws, other));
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

    // The profile's value changes in the file.
    let text = format!("{SHELL}timestamps = true\n[profiles.quiet]\ntimestamps = true\n");
    std::fs::write(dir.path(), text).unwrap();
    assert!(ws.reload_config());
    assert!(shown(&ws, quiet));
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
    ws.session(pane).unwrap().write(b"\n");
    wait_for_switch(&mut ws);
    assert_eq!(ws.pane_profile(pane), None);
    assert!(!shown(&ws, pane), "back to the option");
}
