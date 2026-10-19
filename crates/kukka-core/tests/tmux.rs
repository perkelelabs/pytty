//! tmux control mode end to end: a pane runs a stand-in for `tmux -CC` (a shell script
//! speaking the control protocol), and the workspace shows its windows as tabs, feeds its
//! panes, types into them and detaches.
#![cfg(unix)]

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kukka_core::{
    Action, Config, KeyCode, KeyEvent, Mods, Notify, PaneId, WindowId, Workspace, WorkspaceEvent,
};
use kukka_core::layout::LayoutNodeKind;

/// Speaks tmux's control protocol: one window `@1` with pane `%1`, more on `new-window`.
/// Pane contents are two lines, typed keys come back as output, resizing lays the window
/// out at 50x11, and `detach-client` ends control mode.
const FAKE_TMUX: &str = r#"
stty raw -echo
printf '\033P1000p%%begin 1 1 0\n%%end 1 1 0\n'
n=1
reply() { printf '%%begin 1 %d 1\n' "$n"; if [ -n "$1" ]; then printf '%s\n' "$1"; fi; printf '%%end 1 %d 1\n' "$n"; }
while IFS= read -r line; do
  n=$((n+1))
  case "$line" in
    "display-message -p '#{version}'") reply 3.4 ;;
    list-windows*) reply '@1 1 b25d,40x10,0,0,1 first' ;;
    "display-message -p -t @"*) w=${line#*-t @}; w=${w%% *}; reply "@$w 0 b25d,40x10,0,0,$w win$w" ;;
    "display-message -p -t %"*) reply '%0 6 1 0 0 9 0 0 1 0 0 0 0 0' ;;
    capture-pane*) p=${line#*-t %}; p=${p%% *}; printf '%%begin 1 %d 1\nold line\nhello pane %s\n%%end 1 %d 1\n' "$n" "$p" "$n" ;;
    send-keys*) p=${line#*-t %}; p=${p%% *}; reply ''; printf '%%output %%%s typed\\015\\012\n' "$p" ;;
    new-window) reply ''; printf '%%window-add @2\n' ;;
    refresh-client*) reply ''; printf '%%layout-change @1 c0de,50x11,0,0,1\n' ;;
    detach-client) reply ''; printf '%%exit\n\033\\'; stty sane; echo detached; read x ;;
    *) reply '' ;;
  esac
done
"#;

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
    events: Vec<WorkspaceEvent>,
}

impl Harness {
    fn start() -> (Self, PaneId) {
        let mut config = Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), FAKE_TMUX.into()];
        let (wake, woken) = mpsc::channel();
        let (mut ws, _) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        let window = ws.open_window(None).unwrap();
        let gateway = ws.focused_pane(window).unwrap();
        (
            Self {
                ws,
                woken,
                events: Vec::new(),
            },
            gateway,
        )
    }

    /// Pump events until `done` holds; panics after ten seconds.
    fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.events.extend(self.ws.poll_events());
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            let _ = self.woken.recv_timeout(Duration::from_millis(50));
        }
    }

    /// The window that opened for tmux.
    fn tmux_window(&self, gateway_window: WindowId) -> Option<WindowId> {
        self.ws
            .windows()
            .into_iter()
            .find(|&w| w != gateway_window)
    }

    fn panes(&self, window: WindowId) -> Vec<PaneId> {
        let snapshot = self.ws.snapshot(window).unwrap();
        snapshot
            .tabs
            .iter()
            .flat_map(|tab| tab.nodes.iter())
            .filter_map(|node| match node.kind {
                LayoutNodeKind::Pane(pane) => Some(pane),
                LayoutNodeKind::Split { .. } => None,
            })
            .collect()
    }

    fn text(&self, pane: PaneId) -> String {
        self.ws
            .session(pane)
            .map(|s| s.accessibility_text().text)
            .unwrap_or_default()
    }
}

#[test]
fn shows_tmux_windows_as_tabs() {
    let (mut h, gateway) = Harness::start();
    let gateway_window = h.ws.window_of(gateway).unwrap();
    h.wait("the tmux window", |h| h.tmux_window(gateway_window).is_some());
    let window = h.tmux_window(gateway_window).unwrap();
    let snapshot = h.ws.snapshot(window).unwrap();
    assert_eq!(snapshot.tabs.len(), 1);
    assert_eq!(snapshot.tabs[0].title, "first");
    let pane = h.panes(window)[0];

    // The pane's history and screen, with the cursor where tmux has it.
    h.wait("the pane's contents", |h| h.text(pane).contains("hello pane 1"));
    assert!(h.text(pane).starts_with("old line\n"));
    let size = h.ws.session(pane).unwrap().size();
    assert_eq!((size.cols, size.rows), (40, 10));

    // Typing goes to tmux, whose output comes back to the pane.
    assert!(h.ws.key(pane, &KeyEvent::text(KeyCode::Unidentified, Mods::empty(), "x")).unwrap());
    h.wait("typed output", |h| h.text(pane).contains("hello typed"));
    // The gateway pane takes no typing meanwhile.
    assert!(h.ws.key(gateway, &KeyEvent::text(KeyCode::Unidentified, Mods::empty(), "y")).unwrap());

    // A view of another size asks tmux for room; tmux's layout decides the grid.
    let view = kukka_core::GridSize {
        cols: 50,
        rows: 12,
        ..size
    };
    h.ws.session(pane).unwrap().resize(view).unwrap();
    h.wait("tmux's new layout", |h| {
        h.ws.session(pane).is_some_and(|s| s.size().cols == 50 && s.size().rows == 11)
    });

    // New tabs are tmux windows.
    assert!(h.ws.perform(Action::NewTab, pane).unwrap());
    h.wait("the second window", |h| {
        h.ws.snapshot(window).is_some_and(|s| s.tabs.len() == 2)
    });
    let second = h.panes(window)[1];
    h.wait("the second pane's contents", |h| h.text(second).contains("hello pane 2"));
    assert_eq!(h.ws.snapshot(window).unwrap().tabs[1].title, "win2");

    // Saved sessions leave tmux's windows to tmux.
    let dir = std::env::temp_dir().join(format!("kukka-tmux-save-{}", std::process::id()));
    h.ws.save_session(&dir, false).unwrap();
    let saved = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(saved.matches("[[windows]]").count(), 1, "{saved}");

    // Escape in the gateway detaches: the tmux window closes, the pane is a terminal again.
    assert!(h.ws.key(gateway, &KeyEvent::press(KeyCode::Escape, Mods::empty())).unwrap());
    h.wait("the tmux window to close", |h| {
        h.events.contains(&WorkspaceEvent::WindowClosed(window))
    });
    h.wait("the shell after tmux", |h| h.text(gateway).contains("detached"));
    assert!(h.text(gateway).contains("[tmux control mode"));
}

/// The real tmux, where it is installed: a private server (own socket, no config file).
#[test]
fn works_with_real_tmux() {
    let Some(tmux) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("tmux"))
            .find(|p| p.is_file())
    }) else {
        eprintln!("skipped: tmux is not installed");
        return;
    };
    let socket = format!("kukka-test-{}", std::process::id());
    let kill_server = || {
        let _ = std::process::Command::new(&tmux)
            .args(["-L", &socket, "kill-server"])
            .output();
    };
    kill_server();
    let mut config = Config::default();
    config.terminal.command = vec![
        tmux.to_string_lossy().into_owned(),
        "-L".into(),
        socket.clone(),
        "-f".into(),
        "/dev/null".into(),
        "-CC".into(),
        "new-session".into(),
        "printf 'hello from tmux'; cat".into(),
    ];
    let (wake, woken) = mpsc::channel();
    let (mut ws, _) = Workspace::new(
        config,
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    let gateway_window = ws.open_window(None).unwrap();
    let gateway = ws.focused_pane(gateway_window).unwrap();
    let mut h = Harness {
        ws,
        woken,
        events: Vec::new(),
    };
    h.wait("the tmux window", |h| h.tmux_window(gateway_window).is_some());
    let window = h.tmux_window(gateway_window).unwrap();
    let pane = h.panes(window)[0];
    h.wait("the pane's output", |h| h.text(pane).contains("hello from tmux"));
    // Typed text goes through tmux to cat, which echoes it back.
    for c in "kukka".chars() {
        let event = KeyEvent::text(KeyCode::Unidentified, Mods::empty(), &c.to_string());
        h.ws.key(pane, &event).unwrap();
    }
    h.ws.key(pane, &KeyEvent::press(KeyCode::Enter, Mods::empty())).unwrap();
    h.wait("the echo", |h| h.text(pane).matches("kukka").count() >= 2);
    // A split made here is tmux's: it lays out both panes.
    assert!(h.ws.perform(Action::Split(kukka_core::Direction::Right), pane).unwrap());
    h.wait("the split", |h| h.panes(window).len() == 2);
    assert!(h.ws.key(gateway, &KeyEvent::press(KeyCode::Escape, Mods::empty())).unwrap());
    h.wait("detaching", |h| h.events.contains(&WorkspaceEvent::WindowClosed(window)));
    kill_server();
}
