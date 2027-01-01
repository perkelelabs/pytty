//! The profile of a window: "New Window with Profile" gives it to the later tabs too, a split
//! has the profile of its pane, and the next new window has the usual one.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;

use pytty_core::{
    Action, Config, Direction, LayoutNode, LayoutNodeKind, PaneId, SpawnOptions, TabSnapshot,
    WindowId, Workspace,
};

const CONFIG: &str = "[terminal]\ncommand = [\"/bin/cat\"]\n\
                      [profiles.A]\n[profiles.B]\n[profiles.quake]\n";

fn workspace(config: &str) -> Workspace {
    let config = Config::from_toml(config).unwrap();
    let (ws, problems) = Workspace::new(config, Arc::new(|_| {}));
    assert!(problems.is_empty(), "{problems:?}");
    ws
}

/// A workspace with a config file, in a directory that the caller removes.
fn with_file(name: &str, config: &str) -> (Workspace, PathBuf) {
    let dir = std::env::temp_dir().join(format!("pytty-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, config).unwrap();
    (Workspace::load(Some(path), Arc::new(|_| {})).0, dir)
}

fn open(ws: &mut Workspace, profile: &str) -> (WindowId, PaneId) {
    let before = ws.windows();
    let target = before.first().and_then(|&w| ws.focused_pane(w));
    assert!(
        ws.open_with_profile(Action::NewWindow, target, profile)
            .unwrap()
    );
    let mut windows = ws.windows().into_iter();
    let window = windows.find(|w| !before.contains(w)).unwrap();
    (window, ws.focused_pane(window).unwrap())
}

/// The pane that `action` opens in `window`, and its profile.
fn does(ws: &mut Workspace, window: WindowId, action: Action) -> (PaneId, Option<String>) {
    let before = ws.focused_pane(window).unwrap();
    assert!(ws.perform(action, before).unwrap(), "{action:?}");
    let pane = ws.focused_pane(window).unwrap();
    assert_ne!(pane, before);
    (pane, ws.pane_profile(pane).map(str::to_owned))
}

fn new_tab(ws: &mut Workspace, window: WindowId) -> Option<String> {
    does(ws, window, Action::NewTab).1
}

fn panes_of(tab: &TabSnapshot) -> Vec<PaneId> {
    let pane = |node: &LayoutNode| match node.kind {
        LayoutNodeKind::Pane(pane) => Some(pane),
        LayoutNodeKind::Split { .. } => None,
    };
    tab.nodes.iter().filter_map(pane).collect()
}

const SPLIT: Action = Action::Split(Direction::Right);

fn a() -> Option<String> {
    Some("A".into())
}

fn b() -> Option<String> {
    Some("B".into())
}

/// The tabs and splits of a window with the profile A, in a workspace where new windows have
/// Default.
fn the_window_keeps_its_profile(ws: &mut Workspace) {
    let (window, pane) = open(ws, "A");
    assert_eq!(ws.window_profile(window), Some("A"));
    assert_eq!(ws.pane_profile(pane), Some("A"));
    assert_eq!(does(ws, window, SPLIT).1, a());
    assert_eq!(new_tab(ws, window), a());

    // A tab with another profile is one tab.
    let target = ws.focused_pane(window);
    assert!(ws.open_with_profile(Action::NewTab, target, "B").unwrap());
    let tab = ws.focused_pane(window).unwrap();
    assert_eq!(ws.pane_profile(tab), Some("B"));
    assert_eq!(does(ws, window, SPLIT).1, b());
    assert_eq!(new_tab(ws, window), a());
    assert_eq!(ws.window_profile(window), Some("A"));

    // A new window from there, and its tabs.
    let before = ws.windows();
    let target = ws.focused_pane(window).unwrap();
    assert!(ws.perform(Action::NewWindow, target).unwrap());
    let other = *ws.windows().iter().find(|w| !before.contains(w)).unwrap();
    assert_eq!(ws.window_profile(other), None);
    let pane = ws.focused_pane(other).unwrap();
    assert_eq!(ws.pane_profile(pane), None);
    assert_eq!(new_tab(ws, other), None);

    // Each window decides for its own new tabs.
    ws.set_window_focused(other, false);
    ws.set_window_focused(window, true);
    assert_eq!(new_tab(ws, window), a());
    ws.set_window_focused(window, false);
    ws.set_window_focused(other, true);
    assert_eq!(new_tab(ws, other), None);
}

#[test]
fn new_tabs_and_splits_keep_the_profile() {
    let mut ws = workspace(CONFIG);
    let usual = ws.open_window(None).unwrap();
    the_window_keeps_its_profile(&mut ws);
    assert_eq!(ws.window_profile(usual), None);
}

/// With an open web page (or `[cluster]`) all windows show the same tabs.
#[test]
fn windows_that_show_the_same_tabs_have_their_own_profiles() {
    let mut ws = workspace(CONFIG);
    ws.open_window(None).unwrap();
    let view = ws.open_view().unwrap();
    the_window_keeps_its_profile(&mut ws);
    assert_eq!(ws.window_profile(view), None);
}

/// Default for one window, while `default_profile` names another profile.
#[test]
fn a_window_can_have_the_built_in_profile() {
    let mut ws = workspace(&format!("default_profile = \"B\"\n{CONFIG}"));
    let (window, _) = open(&mut ws, "Default");
    let default = Some("Default".to_owned());
    assert_eq!(new_tab(&mut ws, window), default);
    assert_eq!(does(&mut ws, window, SPLIT).1, default);
}

#[test]
fn both_panes_of_a_new_tab_and_the_shell_after_a_pin_have_the_profile() {
    let mut ws = workspace(&format!("{CONFIG}[window]\nnew_tab_split = \"right\"\n"));
    let (window, pane) = open(&mut ws, "A");
    // The only pane of the window: its tab gets a new shell.
    assert!(ws.perform(Action::PinPane, pane).unwrap());
    let tabs = ws.snapshot(window).unwrap().tabs;
    let shell = panes_of(&tabs[0]).into_iter().find(|p| *p != pane);
    let shell = shell.expect("a new shell");
    assert_eq!(ws.pane_profile(shell), Some("A"));

    assert!(ws.perform(Action::NewTab, shell).unwrap());
    let tab = ws.snapshot(window).unwrap().tabs.pop().unwrap();
    let new: Vec<PaneId> = panes_of(&tab)
        .into_iter()
        .filter(|p| ![pane, shell].contains(p))
        .collect();
    assert_eq!(new.len(), 2);
    for pane in new {
        assert_eq!(ws.pane_profile(pane), Some("A"));
    }
}

/// A split has the profile of its pane, also when that is not the one of the window.
#[test]
fn a_split_of_a_moved_tab_has_the_profile_of_its_pane() {
    let mut ws = workspace(CONFIG);
    let usual = ws.open_window(None).unwrap();
    new_tab(&mut ws, usual);
    let (window, pane) = open(&mut ws, "A");
    let tabs = ws.snapshot(usual).unwrap().tabs;

    // To a window that exists: nothing changes there.
    assert_eq!(ws.move_tab_to(tabs[0].id, Some(window), 1), Some(window));
    assert!(ws.focus_pane(tabs[0].focused));
    assert_eq!(does(&mut ws, window, SPLIT).1, None);
    assert_eq!(new_tab(&mut ws, window), a());

    // To a new window: it has the profile of the tab.
    let tab = ws.snapshot(window).unwrap().tabs;
    let tab = tab.iter().find(|t| t.focused == pane).unwrap().id;
    let moved = ws.move_tab_to(tab, None, 0).unwrap();
    assert_eq!(ws.window_profile(moved), Some("A"));
    assert_eq!(new_tab(&mut ws, moved), a());
    let moved = ws.move_tab_to(tabs[1].id, None, 0).unwrap();
    assert_eq!(ws.window_profile(moved), None);
}

/// A dragged tab of windows that show the same tabs.
#[test]
fn a_new_window_for_a_shared_tab_has_its_profile() {
    let mut ws = workspace(CONFIG);
    ws.open_window(None).unwrap();
    ws.open_view().unwrap();
    let (window, pane) = open(&mut ws, "A");
    let tabs = ws.snapshot(window).unwrap().tabs;
    let tab = |pane| tabs.iter().find(|t| t.focused == pane).unwrap().id;
    let moved = ws.move_tab_to(tab(pane), None, 0).unwrap();
    assert_ne!(moved, window);
    assert_eq!(ws.window_profile(moved), Some("A"));
}

/// The hotkey window has `hotkey.profile`, which can change while it is open.
#[test]
fn the_hotkey_window_follows_its_setting() {
    let config = format!("{CONFIG}[hotkey]\nprofile = \"quake\"\n");
    let (mut ws, dir) = with_file("hotkey-window-profile", &config);
    let hotkey = ws.open_hotkey_window().unwrap();
    let quake = Some("quake".to_owned());
    assert_eq!(new_tab(&mut ws, hotkey), quake);
    assert_eq!(does(&mut ws, hotkey, SPLIT).1, quake);
    ws.set_config("hotkey.profile", "A").unwrap();
    assert_eq!(new_tab(&mut ws, hotkey), a());
    ws.set_config("hotkey.profile", pytty_core::config::ConfigValue::Unset)
        .unwrap();
    assert_eq!(new_tab(&mut ws, hotkey), None);

    // A new window from there is a usual one.
    let pane = ws.focused_pane(hotkey).unwrap();
    assert!(ws.perform(Action::NewWindow, pane).unwrap());
    let other = *ws.windows().iter().find(|w| **w != hotkey).unwrap();
    assert_eq!(new_tab(&mut ws, other), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_profile_follows_a_rename_and_goes_with_a_delete() {
    let config = format!("{CONFIG}[window]\nconfirm_close = false\n");
    let (mut ws, dir) = with_file("window-profile-rename", &config);
    let (window, _) = open(&mut ws, "A");
    let (_, pane) = open(&mut ws, "A");
    assert!(ws.perform(Action::CloseWindow, pane).unwrap());
    assert_eq!(ws.windows(), [window]);
    ws.rename_profile("A", "Mine").unwrap();
    assert_eq!(ws.window_profile(window), Some("Mine"));
    assert_eq!(new_tab(&mut ws, window), Some("Mine".into()));

    // A window that Undo Close brings back has its profile, with the new name.
    assert!(ws.undo_close());
    let back = *ws.windows().iter().find(|w| **w != window).unwrap();
    assert_eq!(ws.window_profile(back), Some("Mine"));
    let pane = ws.focused_pane(back).unwrap();
    assert_eq!(ws.pane_profile(pane), Some("Mine"));

    ws.delete_profile("Mine").unwrap();
    assert_eq!(ws.window_profile(window), None);
    assert_eq!(new_tab(&mut ws, window), None);

    let (other, _) = open(&mut ws, "B");
    let (default, _) = open(&mut ws, "Default");
    ws.reset_all_settings().unwrap();
    assert_eq!(ws.window_profile(other), None);
    assert_eq!(ws.window_profile(default), Some("Default"), "always there");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The profile goes from the file by hand, or with a typing error that the user corrects.
#[test]
fn a_window_without_its_profile_uses_the_default_one() {
    let (mut ws, dir) = with_file("window-profile-gone", CONFIG);
    let (window, _) = open(&mut ws, "A");
    let path = dir.join("config.toml");
    std::fs::write(&path, CONFIG.replace("[profiles.A]\n", "")).unwrap();
    assert!(ws.reload_config());
    assert_eq!(new_tab(&mut ws, window), None);
    std::fs::write(&path, CONFIG).unwrap();
    assert!(ws.reload_config());
    assert_eq!(new_tab(&mut ws, window), a());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_restored_window_keeps_its_profile() {
    let dir = std::env::temp_dir().join(format!("pytty-window-profile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut ws = workspace(CONFIG);
    ws.open_window(None).unwrap();
    open(&mut ws, "A");
    open(&mut ws, "Default");
    ws.save_session(&dir, false).unwrap();

    let mut next = workspace(CONFIG);
    let windows = next.restore_session(&dir).unwrap();
    let mut profiles: Vec<Option<String>> = windows
        .iter()
        .map(|&w| {
            let profile = next.window_profile(w).map(str::to_owned);
            assert_eq!(new_tab(&mut next, w), profile);
            profile
        })
        .collect();
    profiles.sort();
    assert_eq!(profiles, [None, a(), Some("Default".into())]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `pytty new-window --profile` opens a window in this way.
#[test]
fn a_window_from_a_script_keeps_its_profile() {
    let mut ws = workspace(CONFIG);
    let spawn = SpawnOptions {
        profile: a(),
        ..SpawnOptions::default()
    };
    let window = ws.open_window_with(None, &spawn).unwrap();
    assert_eq!(new_tab(&mut ws, window), a());
}
