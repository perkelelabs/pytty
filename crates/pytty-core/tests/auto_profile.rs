#![cfg(unix)]
//! Automatic profile switching through a real session: the shell reports directories with
//! OSC 7 and the pane switches profiles and back.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pytty_core::{Config, Notify, Workspace, WorkspaceEvent};

#[test]
fn panes_follow_profile_rules() {
    let script = r"printf '\033]7;file:///pytty-auto/a\007'; read x; printf '\033]7;file:///elsewhere\007'; read y";
    let config = Config::from_toml(&format!(
        r##"
        [terminal]
        command = ["/bin/sh", "-c", "{script}"]
        [profiles.t]
        badge = "T"
        font_size = 26.0
        colors = {{ background = "#123456" }}
        when = [{{ cwd = "/pytty-auto/**" }}]
        "##,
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
    let base_font = ws.pane_font_config(pane).size;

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
    assert_eq!(ws.pane_badge(pane), Some("T"));
    assert!(ws.pane_font_config(pane).size > base_font);

    ws.session(pane).unwrap().write(b"\n");
    wait_for_switch(&mut ws);
    assert_eq!(
        ws.pane_profile(pane),
        None,
        "back to the pane's own profile"
    );
    assert_eq!(ws.pane_badge(pane), None);
    ws.set_pane_badge(pane, Some("scripted".into()));
    assert_eq!(ws.pane_badge(pane), Some("scripted"));
}

#[test]
fn programs_set_badges() {
    // OSC 1337 SetBadgeFormat with base64 "HI".
    let script = r"printf '\033]1337;SetBadgeFormat=SEk=\007'; read x";
    let mut config = Config::default();
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
    let (wake, woken) = mpsc::channel();
    let (mut ws, _) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while ws.pane_badge(pane).is_none() {
        assert!(Instant::now() < deadline, "no badge");
        let _ = woken.recv_timeout(Duration::from_millis(50));
        ws.poll_events();
    }
    assert_eq!(ws.pane_badge(pane), Some("HI"));
}
