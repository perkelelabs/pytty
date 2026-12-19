//! Copy mode in a pane running a real program (sh, or cmd.exe on Windows): keys select
//! instead of reaching the program, and `y` copies to the clipboard.

mod common;

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::{script, without_pty};
use pytty_core::{
    Action, ClipboardTarget, Config, Frame, KeyCode, KeyEvent, Mods, Notify, PaneId, Workspace,
    WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

fn type_text(ws: &mut Workspace, pane: PaneId, text: &str) {
    for c in text.chars() {
        let event = KeyEvent::text(KeyCode::Unidentified, Mods::empty(), &c.to_string());
        assert!(ws.key(pane, &event).unwrap());
    }
}

#[test]
fn copy_mode_selects_and_copies() {
    if without_pty() {
        return;
    }
    let mut config = Config::default();
    config.terminal.command = script(
        "echo copy me please; read x",
        "echo copy me please& set /p x=",
    )
    .into_iter()
    .map(str::to_owned)
    .collect();
    let (wake, woken) = mpsc::channel();
    let (mut ws, _) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    let window = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(window).unwrap();
    let screen = |ws: &Workspace| ws.session(pane).unwrap().text(false).unwrap();
    let mut events = Vec::new();
    let mut wait_for = |ws: &mut Workspace, what: &str, done: &dyn Fn(&Workspace) -> bool| {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            // Taking the events and rendering, as a frontend does, let the pane notify again.
            events.extend(ws.poll_events());
            ws.session(pane)
                .unwrap()
                .fill_frame(&mut Frame::default())
                .unwrap();
            if done(ws) {
                return std::mem::take(&mut events);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no {what}: {:?}", screen(ws));
            let _ = woken.recv_timeout(left);
        }
    };
    wait_for(&mut ws, "output", &|ws| {
        screen(ws).contains("copy me please")
    });

    assert!(ws.perform(Action::CopyMode, pane).unwrap());
    assert!(ws.action_info(Action::CopyMode, pane).checked);
    // Up to the output, select its first word; `x` has no use and goes nowhere.
    type_text(&mut ws, pane, "k0xve");
    assert!(ws.session(pane).unwrap().has_selection());
    type_text(&mut ws, pane, "y");
    let copied: Vec<_> = ws
        .poll_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::CopyToClipboard {
                text,
                target: ClipboardTarget::Standard,
            } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(copied, ["copy"]);
    assert!(!ws.session(pane).unwrap().copy_mode());
    assert!(!ws.action_info(Action::CopyMode, pane).checked);

    // Typing reaches the program again, and nothing typed in copy mode did.
    type_text(&mut ws, pane, "zz");
    wait_for(&mut ws, "typing", &|ws| screen(ws).contains("zz"));
    assert!(!screen(&ws).contains("xzz"), "{:?}", screen(&ws));

    // The action toggles it off too.
    assert!(ws.perform(Action::CopyMode, pane).unwrap());
    assert!(ws.perform(Action::CopyMode, pane).unwrap());
    assert!(!ws.session(pane).unwrap().copy_mode());
}
