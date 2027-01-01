//! The profile "Default": the general settings for one window or tab, also while
//! `default_profile` names another profile.
#![cfg(unix)]

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pytty_core::config::Appearance;
use pytty_core::{Action, Config, Frame, KeyCode, KeyEvent, Mods, Notify, PaneId, Workspace};

const TIMEOUT: Duration = Duration::from_secs(10);

/// The general settings and two profiles that replace all of them.
const CONFIG: &str = r##"
default_profile = "work"

[terminal]
command = ["/bin/sh", "-c", "echo GENERAL; read x"]

[font]
family = "General"
size = 12

[colors]
background = "#101010"

[profiles.work]
command = ["/bin/sh", "-c", "echo WORK; read x"]
font_family = "Work"
font_size = 18
colors = { background = "#202020" }

[profiles.work.keybindings]
"ctrl+left" = "unbind"

[[triggers]]
regex = 'x'
action = "mark"
profile = "work"
"##;

/// What the import from iTerm2 can add.
const TABLE: &str = r##"
[profiles.Default]
command = ["/bin/sh", "-c", "echo TABLE; read x"]
font_size = 24
colors = { background = "#303030" }

[profiles.Default.keybindings]
"ctrl+left" = "unbind"
"##;

fn workspace(config: &str) -> (Workspace, mpsc::Receiver<()>) {
    let (wake, woken) = mpsc::channel();
    let (ws, problems) = Workspace::new(
        Config::from_toml(config).unwrap(),
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");
    (ws, woken)
}

fn wait_for(ws: &mut Workspace, woken: &mpsc::Receiver<()>, pane: PaneId, text: &str) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        ws.poll_events();
        let session = ws.session(pane).unwrap();
        session.fill_frame(&mut Frame::default()).unwrap();
        let screen = session.text(false).unwrap();
        if screen.contains(text) {
            return;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "no {text:?}: {screen:?}");
        let _ = woken.recv_timeout(left);
    }
}

/// The font, the size, the background and whether Ctrl+Left has its default binding.
fn look(ws: &Workspace, pane: PaneId) -> (String, f32, String, bool) {
    let font = ws.pane_font_config(pane);
    let (theme, problems) = ws.config().theme(Appearance::Dark, ws.pane_profile(pane));
    assert!(problems.is_empty(), "{problems:?}");
    let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
    (
        font.families[0].clone(),
        font.size,
        theme.background.to_hex(),
        ws.key_is_bound_in(pane, &left),
    )
}

fn general() -> (String, f32, String, bool) {
    ("General".into(), 12.0, "#101010".into(), true)
}

/// A pane with the built-in profile `name` has each general setting, and the others keep
/// theirs.
fn has_the_general_settings(config: &str, name: &str) {
    let (mut ws, woken) = workspace(config);
    assert_eq!(ws.config().built_in_profile(), name);
    let window = ws.open_window(None).unwrap();
    let usual = ws.focused_pane(window).unwrap();
    wait_for(&mut ws, &woken, usual, "WORK");
    assert_eq!(
        look(&ws, usual),
        ("Work".into(), 18.0, "#202020".into(), false)
    );

    assert!(
        ws.open_with_profile(Action::NewTab, Some(usual), name)
            .unwrap()
    );
    let pane = ws.focused_pane(window).unwrap();
    assert_eq!(ws.pane_profile(pane), Some(name));
    wait_for(&mut ws, &woken, pane, "GENERAL");
    assert_eq!(look(&ws, pane), general());
    assert!(ws.config().triggers_for(ws.pane_profile(pane)).is_empty());
    assert_eq!(ws.config().triggers_for(ws.pane_profile(usual)).len(), 1);
}

#[test]
fn a_pane_with_default_has_the_general_settings() {
    has_the_general_settings(CONFIG, "Default");
}

#[test]
fn a_table_with_the_name_default_keeps_its_settings() {
    let config = format!("{CONFIG}{TABLE}");
    has_the_general_settings(&config, "PyTTY Default");

    let (mut ws, woken) = workspace(&config);
    ws.open_with_profile(Action::NewWindow, None, "Default")
        .unwrap();
    let pane = ws.focused_pane(ws.windows()[0]).unwrap();
    wait_for(&mut ws, &woken, pane, "TABLE");
    assert_eq!(
        look(&ws, pane),
        ("General".into(), 24.0, "#303030".into(), false)
    );
}

#[test]
fn a_restored_session_keeps_the_built_in_profile() {
    for (at, (config, name)) in [
        (CONFIG.to_owned(), "Default"),
        (format!("{CONFIG}{TABLE}"), "PyTTY Default"),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = std::env::temp_dir().join(format!(
            "pytty-built-in-profile-{at}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut ws, _) = workspace(&config);
        ws.open_with_profile(Action::NewWindow, None, name).unwrap();
        ws.save_session(&dir, false).unwrap();

        let (mut next, woken) = workspace(&config);
        let window = next.restore_session(&dir).unwrap()[0];
        let pane = next.focused_pane(window).unwrap();
        assert_eq!(next.pane_profile(pane), Some(name));
        wait_for(&mut next, &woken, pane, "GENERAL");
        assert_eq!(look(&next, pane), general());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The options and the triggers can name the built-in profile.
#[test]
fn the_config_can_name_the_built_in_profile() {
    for config in [
        "default_profile = \"Default\"\n[hotkey]\nprofile = \"Default\"\n",
        "default_profile = \"PyTTY Default\"\n[hotkey]\nprofile = \"PyTTY Default\"\n\
         [profiles.Default]\n",
    ] {
        let config = Config::from_toml(config).unwrap();
        let problems = config.diagnostics(pytty_core::Platform::Linux);
        assert!(problems.is_empty(), "{problems:?}");
    }

    // With another default profile, the hotkey window keeps the general font.
    let config = format!("{CONFIG}\n[hotkey]\nprofile = \"Default\"\n");
    let (mut ws, _) = workspace(&config);
    assert_eq!(ws.hotkey_font_config(None).size, 12.0);
    let window = ws.open_hotkey_window().unwrap();
    let pane = ws.focused_pane(window).unwrap();
    assert_eq!(look(&ws, pane), general());
}

#[test]
fn a_trigger_of_the_built_in_profile_runs_in_its_panes() {
    let trigger = "[[triggers]]\nregex = 'x'\naction = \"mark\"\nprofile = ";
    let runs = |config: &str, profile: Option<&str>| {
        let config = Config::from_toml(config).unwrap();
        let problems = config.diagnostics(pytty_core::Platform::Linux);
        assert!(problems.is_empty(), "{problems:?}");
        !config.triggers_for(profile).is_empty()
    };

    let config = format!("[profiles.work]\n{trigger}\"Default\"\n");
    assert!(runs(&config, None), "no profile names one");
    assert!(runs(&config, Some("Default")));
    assert!(runs(&config, Some("PyTTY Default")));
    assert!(!runs(&config, Some("work")));

    let config = format!("default_profile = \"work\"\n{config}");
    assert!(!runs(&config, None), "the panes of `work`");
    assert!(runs(&config, Some("Default")));

    // The name is that of the table while there is one.
    let table = format!("[profiles.Default]\n{trigger}");
    assert!(!runs(&format!("{table}\"Default\"\n"), None));
    assert!(runs(&format!("{table}\"Default\"\n"), Some("Default")));
    assert!(runs(&format!("{table}\"PyTTY Default\"\n"), None));
}
