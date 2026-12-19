//! tmux control mode end to end: a pane runs a stand-in for `tmux -CC` (a shell script
//! speaking the control protocol), and the workspace shows its windows as tabs, feeds its
//! panes, types into them and detaches.
#![cfg(unix)]

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pytty_core::layout::LayoutNodeKind;
use pytty_core::{
    Action, CellPoint, Config, KeyCode, KeyEvent, Mods, Notify, PaneId, WindowId, Workspace,
    WorkspaceEvent,
};

/// Speaks tmux's control protocol: one window `@1` with pane `%1`, more on `new-window`.
/// Pane contents are two lines, typed keys come back as output (`p` pauses the pane),
/// resizing lays the window out at 50x11, and `detach-client` ends control mode.
const FAKE_TMUX: &str = r#"
stty raw -echo
printf '\033P1000p%%begin 1 1 0\n%%end 1 1 0\n'
n=1
reply() { printf '%%begin 1 %d 1\n' "$n"; if [ -n "$1" ]; then printf '%s\n' "$1"; fi; printf '%%end 1 %d 1\n' "$n"; }
while IFS= read -r line; do
  n=$((n+1))
  case "$line" in
    "display-message -p '#{version}'") reply 3.4 ;;
    list-windows*) reply '@1 1 b25d,40x10,0,0,1 b25d,40x10,0,0,1 0 first' ;;
    "display-message -p -t @"*) w=${line#*-t @}; w=${w%% *}; reply "@$w 0 b25d,40x10,0,0,$w b25d,40x10,0,0,$w 0 win$w" ;;
    "display-message -p -t %"*) reply '%0 6 1 0 0 9 0 0 1 0 0 0 0 0' ;;
    capture-pane*) p=${line#*-t %}; p=${p%% *}; printf '%%begin 1 %d 1\nold line\nhello pane %s\n%%end 1 %d 1\n' "$n" "$p" "$n" ;;
    "send-keys -H -t %1 70") reply ''; printf '%%pause %%1\n' ;;
    send-keys*) p=${line#*-t %}; p=${p%% *}; reply ''; printf '%%output %%%s typed\\015\\012\n' "$p" ;;
    new-window) reply ''; printf '%%window-add @2\n' ;;
    "refresh-client -C"*) reply ''; printf '%%layout-change @1 c0de,50x11,0,0,1\n' ;;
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
        Self::start_with(Config::default(), FAKE_TMUX)
    }

    fn start_with(mut config: Config, tmux: &str) -> (Self, PaneId) {
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), tmux.into()];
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
        self.ws.windows().into_iter().find(|&w| w != gateway_window)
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

    fn size(&self, pane: PaneId) -> (u16, u16) {
        let size = self.ws.session(pane).unwrap().size();
        (size.cols, size.rows)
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
    h.wait("the tmux window", |h| {
        h.tmux_window(gateway_window).is_some()
    });
    let window = h.tmux_window(gateway_window).unwrap();
    let snapshot = h.ws.snapshot(window).unwrap();
    assert_eq!(snapshot.tabs.len(), 1);
    assert_eq!(snapshot.tabs[0].title, "first");
    let pane = h.panes(window)[0];
    // In cells as tmux has it; other tabs have no such layout.
    let cells = h.ws.tmux_cells(snapshot.tabs[0].id).unwrap();
    assert_eq!((cells.cols, cells.rows), (40, 10));
    assert_eq!(cells.panes, [(pane, cell(0, 0, 40, 10))]);
    let gateway_tab = h.ws.snapshot(gateway_window).unwrap().tabs[0].id;
    assert_eq!(h.ws.tmux_cells(gateway_tab), None);
    // tmux's window opens without the keyboard: its pane draws the unfocused cursor.
    let cursor = |h: &Harness| {
        let mut frame = pytty_core::Frame::default();
        h.ws.session(pane).unwrap().fill_frame(&mut frame).unwrap();
        frame.cursor.map(|c| c.shape)
    };
    use pytty_core::frame_types::CursorShape;
    assert_eq!(cursor(&h), Some(CursorShape::HollowBlock));
    h.ws.set_window_focused(window, true);
    assert_eq!(cursor(&h), Some(CursorShape::Block));

    // The pane's history and screen, with the cursor where tmux has it.
    h.wait("the pane's contents", |h| {
        h.text(pane).contains("hello pane 1")
    });
    assert!(h.text(pane).starts_with("old line\n"));
    let size = h.ws.session(pane).unwrap().size();
    assert_eq!((size.cols, size.rows), (40, 10));

    // Typing goes to tmux, whose output comes back to the pane.
    assert!(
        h.ws.key(
            pane,
            &KeyEvent::text(KeyCode::Unidentified, Mods::empty(), "x")
        )
        .unwrap()
    );
    h.wait("typed output", |h| h.text(pane).contains("hello typed"));
    // The gateway pane takes no typing meanwhile.
    assert!(
        h.ws.key(
            gateway,
            &KeyEvent::text(KeyCode::Unidentified, Mods::empty(), "y")
        )
        .unwrap()
    );

    // A view of another size asks tmux for room; tmux's layout decides the grid.
    let view = pytty_core::GridSize {
        cols: 50,
        rows: 12,
        ..size
    };
    h.ws.session(pane).unwrap().resize(view).unwrap();
    h.wait("tmux's new layout", |h| {
        h.ws.session(pane)
            .is_some_and(|s| s.size().cols == 50 && s.size().rows == 11)
    });

    // New tabs are tmux windows.
    assert!(h.ws.perform(Action::NewTab, pane).unwrap());
    h.wait("the second window", |h| {
        h.ws.snapshot(window).is_some_and(|s| s.tabs.len() == 2)
    });
    let second = h.panes(window)[1];
    h.wait("the second pane's contents", |h| {
        h.text(second).contains("hello pane 2")
    });
    assert_eq!(h.ws.snapshot(window).unwrap().tabs[1].title, "win2");

    // Saved sessions leave tmux's windows to tmux.
    let dir = std::env::temp_dir().join(format!("pytty-tmux-save-{}", std::process::id()));
    h.ws.save_session(&dir, false).unwrap();
    let saved = std::fs::read_to_string(dir.join("session.toml")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(saved.matches("[[windows]]").count(), 1, "{saved}");

    // Escape in the gateway detaches: the tmux window closes, the pane is a terminal again.
    assert!(
        h.ws.key(gateway, &KeyEvent::press(KeyCode::Escape, Mods::empty()))
            .unwrap()
    );
    h.wait("the tmux window to close", |h| {
        h.events.contains(&WorkspaceEvent::WindowClosed(window))
    });
    h.wait("the shell after tmux", |h| {
        h.text(gateway).contains("detached")
    });
    assert!(h.text(gateway).contains("[tmux control mode"));
}

/// A rule that opens a tab for a link: the tab is pytty's, in the window of the tmux pane.
/// tmux gets no `new-window`, which would start a shell in place of the program.
#[test]
fn a_tab_of_a_link_in_a_tmux_pane_is_a_tab_of_pytty() {
    let config = Config::from_toml(
        r#"
        [[links.open]]
        kind = "web"
        open = "tab"
        program = '/bin/sh -c "echo opened:$1; read x" sh'
        "#,
    )
    .unwrap();
    let tmux = FAKE_TMUX.replace("hello pane %s", "https://example.com/pane/%s");
    let (mut h, gateway) = Harness::start_with(config, &tmux);
    let gateway_window = h.ws.window_of(gateway).unwrap();
    h.wait("the tmux window", |h| {
        h.tmux_window(gateway_window).is_some()
    });
    let window = h.tmux_window(gateway_window).unwrap();
    let pane = h.panes(window)[0];
    let link = |h: &Harness| {
        (0..10)
            .map(|row| CellPoint { col: 3, row })
            .find(|&at| h.ws.hit_test(pane, at).is_some())
    };
    h.wait("the link", |h| link(h).is_some());

    assert!(h.ws.open_link(pane, link(&h)));
    h.wait("the tab", |h| h.panes(window).len() == 2);
    let tab = h.panes(window)[1];
    assert_eq!(h.ws.focused_pane(window), Some(tab));
    h.wait("the program", |h| {
        h.text(tab).contains("opened:https://example.com/pane/1")
    });
    let snapshot = h.ws.snapshot(window).unwrap();
    assert_eq!(h.ws.tmux_cells(snapshot.tabs[1].id), None, "not tmux's");

    // New tabs of the tmux pane are still tmux windows.
    assert!(h.ws.perform(Action::NewTab, pane).unwrap());
    h.wait("the second tmux window", |h| h.panes(window).len() == 3);

    // tmux goes, the program stays.
    assert!(
        h.ws.key(gateway, &KeyEvent::press(KeyCode::Escape, Mods::empty()))
            .unwrap()
    );
    h.wait("tmux's tabs to close", |h| h.panes(window) == [tab]);
    h.ws.session(tab).unwrap().write(b"\n");
    h.wait("the window to close", |h| {
        h.events.contains(&WorkspaceEvent::WindowClosed(window))
    });
}

#[test]
fn a_paused_pane_shows_what_tmux_shows_again() {
    let (mut h, gateway) = Harness::start();
    let gateway_window = h.ws.window_of(gateway).unwrap();
    h.wait("the tmux window", |h| {
        h.tmux_window(gateway_window).is_some()
    });
    let window = h.tmux_window(gateway_window).unwrap();
    let pane = h.panes(window)[0];
    h.wait("the pane's contents", |h| {
        h.text(pane).contains("hello pane 1")
    });
    let key = |c: &str| KeyEvent::text(KeyCode::Unidentified, Mods::empty(), c);
    h.ws.key(pane, &key("x")).unwrap();
    h.wait("typed output", |h| h.text(pane).contains("hello typed"));
    // tmux paused the pane (pytty fell behind): its contents come again, whole.
    h.ws.key(pane, &key("p")).unwrap();
    h.wait("the contents again", |h| {
        h.text(pane).contains("hello pane 1")
    });
    assert!(h.text(pane).starts_with("old line\n"), "{}", h.text(pane));
    assert!(!h.text(pane).contains("typed"));
    // And its output flows again.
    h.ws.key(pane, &key("x")).unwrap();
    h.wait("output after the pause", |h| {
        h.text(pane).contains("hello typed")
    });
}

/// A private tmux server (own socket, no config file), killed when dropped.
struct RealTmux {
    path: std::path::PathBuf,
    socket: String,
}

impl RealTmux {
    /// `None` (the test passes) where tmux is not installed.
    fn new(name: &str) -> Option<Self> {
        let Some(path) = std::env::var_os("PATH").and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("tmux"))
                .find(|p| p.is_file())
        }) else {
            eprintln!("skipped: tmux is not installed");
            return None;
        };
        let tmux = Self {
            path,
            socket: format!("pytty-test-{name}-{}", std::process::id()),
        };
        tmux.say(&["kill-server"]);
        Some(tmux)
    }

    /// Run a tmux command on this server; its output.
    fn say(&self, args: &[&str]) -> String {
        let out = std::process::Command::new(&self.path)
            .args(["-L", &self.socket])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
    }

    /// A workspace whose window runs `tmux -CC new-session command`; also the window
    /// tmux's windows open in.
    fn attach(&self, command: &str) -> (Harness, WindowId, WindowId) {
        let mut config = Config::default();
        config.terminal.command = vec![
            self.path.to_string_lossy().into_owned(),
            "-L".into(),
            self.socket.clone(),
            "-f".into(),
            "/dev/null".into(),
            "-CC".into(),
            "new-session".into(),
            command.into(),
        ];
        let (wake, woken) = mpsc::channel();
        let (mut ws, _) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        let gateway_window = ws.open_window(None).unwrap();
        let mut h = Harness {
            ws,
            woken,
            events: Vec::new(),
        };
        h.wait("the tmux window", |h| {
            h.tmux_window(gateway_window).is_some()
        });
        let window = h.tmux_window(gateway_window).unwrap();
        (h, gateway_window, window)
    }
}

impl Drop for RealTmux {
    fn drop(&mut self) {
        self.say(&["kill-server"]);
    }
}

#[test]
fn works_with_real_tmux() {
    let Some(tmux) = RealTmux::new("basics") else {
        return;
    };
    let (mut h, gateway_window, window) = tmux.attach("printf 'hello from tmux'; cat");
    let gateway = h.ws.focused_pane(gateway_window).unwrap();
    let pane = h.panes(window)[0];
    h.wait("the pane's output", |h| {
        h.text(pane).contains("hello from tmux")
    });
    // Typed text goes through tmux to cat, which echoes it back.
    for c in "pytty".chars() {
        let event = KeyEvent::text(KeyCode::Unidentified, Mods::empty(), &c.to_string());
        h.ws.key(pane, &event).unwrap();
    }
    h.ws.key(pane, &KeyEvent::press(KeyCode::Enter, Mods::empty()))
        .unwrap();
    h.wait("the echo", |h| h.text(pane).matches("pytty").count() >= 2);
    // A split made here is tmux's: it lays out both panes.
    assert!(
        h.ws.perform(Action::Split(pytty_core::Direction::Right), pane)
            .unwrap()
    );
    h.wait("the split", |h| h.panes(window).len() == 2);
    assert!(
        h.ws.key(gateway, &KeyEvent::press(KeyCode::Escape, Mods::empty()))
            .unwrap()
    );
    h.wait("detaching", |h| {
        h.events.contains(&WorkspaceEvent::WindowClosed(window))
    });
}

/// A pane shows what tmux shows of it (here, a screen-style window name a program sends is
/// not text), windows open at the size new windows have here, and tabs take the names tmux
/// gives its windows after the programs in them.
#[test]
fn shows_what_real_tmux_shows() {
    let Some(tmux) = RealTmux::new("names") else {
        return;
    };
    let (mut h, _, window) = tmux.attach("printf 'one\\033kname\\033\\\\two\\n'; cat");
    let pane = h.panes(window)[0];
    h.wait("the pane's output", |h| h.text(pane).contains("onetwo"));
    let captured = tmux.say(&["capture-pane", "-p", "-t", "%0"]);
    assert_eq!(captured.lines().next(), Some("onetwo"));
    let config = Config::default();
    assert_eq!(h.size(pane), (config.window.columns, config.window.rows));

    // tmux names a new window after its shell once that runs; the tab follows on its own,
    // without anything else waking tmux up.
    let shell = tmux.say(&["show-options", "-gv", "default-shell"]);
    let shell = shell.rsplit('/').next().unwrap_or_default().to_owned();
    assert!(h.ws.perform(Action::NewTab, pane).unwrap());
    h.wait("the tab named after the shell", |h| {
        h.ws.snapshot(window)
            .is_some_and(|s| s.tabs.get(1).is_some_and(|tab| tab.title == shell))
    });
}

/// Zoom and dividers are tmux's: pytty asks, and shows the layouts tmux sends back.
#[test]
fn zooms_and_resizes_real_tmux_panes() {
    let Some(tmux) = RealTmux::new("zoom") else {
        return;
    };
    let (mut h, _, window) = tmux.attach("cat");
    let first = h.panes(window)[0];
    assert!(
        h.ws.perform(Action::Split(pytty_core::Direction::Right), first)
            .unwrap()
    );
    h.wait("the split", |h| h.panes(window).len() == 2);
    let [left, right] = h.panes(window)[..] else {
        panic!("two panes");
    };
    let width = Config::default().window.columns;
    let height = Config::default().window.rows;
    let tab = h.ws.snapshot(window).unwrap().tabs[0].id;
    // Side by side with tmux's one-cell border between them, filling the window.
    let cells = h.ws.tmux_cells(tab).unwrap();
    let (l, r) = (h.size(left).0, h.size(right).0);
    assert_eq!((cells.cols, cells.rows, l + 1 + r), (width, height, width));
    assert_eq!(
        cells.panes,
        [
            (left, cell(0, 0, l, height)),
            (right, cell(l + 1, 0, r, height))
        ]
    );
    let zoomed = |h: &Harness| h.ws.snapshot(window).unwrap().tabs[0].zoomed;
    assert!(h.ws.perform(Action::ToggleZoom, right).unwrap());
    h.wait("the zoom", |h| zoomed(h) && h.size(right).0 == width);
    let cells = h.ws.tmux_cells(tab).unwrap();
    assert_eq!(cells.panes, [(right, cell(0, 0, width, height))]);
    assert_eq!(h.ws.focused_pane(window), Some(right));
    assert!(h.ws.perform(Action::ToggleZoom, right).unwrap());
    h.wait("the zoom undone", |h| !zoomed(h) && h.size(right).0 < width);

    // The divider dragged to a quarter: tmux resizes the left pane.
    let split = h.ws.snapshot(window).unwrap().tabs[0]
        .nodes
        .iter()
        .find_map(|node| match node.kind {
            LayoutNodeKind::Split { id, .. } => Some(id),
            LayoutNodeKind::Pane(_) => None,
        })
        .unwrap();
    assert!(h.ws.set_split_ratio(split, 0.25));
    h.wait("the left pane a quarter wide", |h| {
        h.size(left).0 == width / 4
    });
}

fn cell(col: u16, row: u16, cols: u16, rows: u16) -> pytty_core::frame_types::CellRect {
    pytty_core::frame_types::CellRect {
        col,
        row,
        cols,
        rows,
    }
}
