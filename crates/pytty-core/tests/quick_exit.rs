//! A program that ends right after it started, before the user typed into it: its pane
//! stays with the output and a notice. A command of the config is replaced by the login
//! shell, and the config warnings (the config problem banner) say why. At launch, in new tabs
//! and splits, after a reload and at session restore.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, mpsc};
use std::time::{Duration, Instant};

use pytty_core::{
    Action, Broadcast, Config, ConfigDiagnostic, Direction, Frame, KeyCode, KeyEvent, Mods, Notify,
    PaneId, WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// The report of the user: `sh` takes "echo toinen" as the name of a script file, cannot
/// open it and ends with an error: bash with status 127, dash with 2.
const SCRIPT_AS_ARGUMENT: [&str; 2] = ["/bin/sh", "echo toinen"];

/// "exit status <n>" of [`SCRIPT_AS_ARGUMENT`] on this system.
static SCRIPT_STATUS: LazyLock<String> = LazyLock::new(|| {
    let status = Command::new(SCRIPT_AS_ARGUMENT[0])
        .arg(SCRIPT_AS_ARGUMENT[1])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    format!("exit status {}", status.code().unwrap())
});

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Harness {
    fn new(config: Config) -> Self {
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::new(config, notifier(wake));
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    fn load(path: &Path) -> Self {
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::load(Some(path.to_owned()), notifier(wake));
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    /// Take events, as a frontend does, until `done` is true.
    fn wait_until(
        &mut self,
        what: &str,
        mut done: impl FnMut(&mut Self, &[WorkspaceEvent]) -> bool,
    ) {
        let deadline = Instant::now() + TIMEOUT;
        let mut seen = Vec::new();
        loop {
            let events = self.ws.poll_events();
            for pane in self.all_panes() {
                if let Some(session) = self.ws.session(pane) {
                    let _ = session.fill_frame(&mut Frame::default());
                }
            }
            let finished = done(self, &events);
            seen.extend(events);
            if finished {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "{what}: not within {TIMEOUT:?}; events {seen:#?}"
            );
            let _ = self
                .woken
                .recv_timeout(left.min(Duration::from_millis(100)));
        }
    }

    /// The warnings of the next `ConfigReloaded` that `done` accepts.
    fn wait_for_warnings(
        &mut self,
        done: impl Fn(&[ConfigDiagnostic]) -> bool,
    ) -> Vec<ConfigDiagnostic> {
        let mut found = None;
        self.wait_until("warnings", |_, events| {
            for event in events {
                if let WorkspaceEvent::ConfigReloaded { warnings } = event
                    && done(warnings)
                {
                    found = Some(warnings.clone());
                }
            }
            found.is_some()
        });
        found.unwrap()
    }

    /// Wait until the focused pane of `window` shows `text`; returns that pane.
    fn wait_for_text(&mut self, window: WindowId, text: &str) -> PaneId {
        let mut pane = None;
        self.wait_until(&format!("{text:?} in the focused pane"), |h, _| {
            pane = h.ws.focused_pane(window);
            pane.is_some_and(|p| screen(&h.ws, p).contains(text))
        });
        pane.unwrap()
    }

    /// Type `echo $((6*7))` in the focused pane of `window` and wait until it shows 42: a
    /// shell runs there. Returns that pane.
    fn shell_answers(&mut self, window: WindowId) -> PaneId {
        let pane = self.wait_for_text(window, "[pytty]");
        self.ws.session(pane).unwrap().write(b"echo $((6*7))\n");
        // dash prints the output on its prompt line ("$ 42") when the line is typed before
        // the prompt.
        self.wait_until("a shell answers", |h, _| {
            screen(&h.ws, pane)
                .lines()
                .any(|line| line.split_whitespace().last() == Some("42"))
        });
        pane
    }

    fn all_panes(&self) -> Vec<PaneId> {
        self.ws
            .windows()
            .into_iter()
            .filter_map(|w| self.ws.snapshot(w))
            .flat_map(|s| s.tabs)
            .flat_map(|t| t.nodes)
            .filter_map(|n| match n.kind {
                pytty_core::LayoutNodeKind::Pane(p) => Some(p),
                pytty_core::LayoutNodeKind::Split { .. } => None,
            })
            .collect()
    }
}

fn notifier(wake: mpsc::Sender<()>) -> pytty_core::Notifier {
    Arc::new(move |_: Notify| {
        let _ = wake.send(());
    })
}

fn screen(ws: &Workspace, pane: PaneId) -> String {
    ws.session(pane)
        .map(|s| s.text(true).unwrap())
        .unwrap_or_default()
}

fn command(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// The warning about the command of the user's report.
fn ended_at_once(warnings: &[ConfigDiagnostic]) -> Option<&ConfigDiagnostic> {
    warnings.iter().find(|w| {
        w.message.contains("ended right after it started")
            && w.message.contains("\"echo toinen\"")
            && w.message
                .contains(&format!("({}, last output", *SCRIPT_STATUS))
            && w.message.contains("panes start your login shell instead")
    })
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pytty-quick-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_command_that_ends_at_once_leaves_the_window_open_with_the_login_shell() {
    let mut config = Config::default();
    config.terminal.command = command(&SCRIPT_AS_ARGUMENT);
    let mut h = Harness::new(config);

    let window = h.ws.open_window(None).expect("the window opens");
    let warnings = h.wait_for_warnings(|w| ended_at_once(w).is_some());

    assert_eq!(
        ended_at_once(&warnings).and_then(|w| w.key.as_deref()),
        Some("terminal.command")
    );
    assert!(
        ended_at_once(&warnings)
            .unwrap()
            .message
            .contains("echo toinen: "),
        "the warning has the last line of the output: {warnings:?}"
    );
    assert_eq!(h.ws.windows(), vec![window], "the window stays");
    let pane = h.shell_answers(window);
    let text = screen(&h.ws, pane);
    assert!(text.contains("echo toinen"), "the output stays: {text}");
    assert!(
        text.contains(&format!("({}).", *SCRIPT_STATUS))
            && text.contains("This pane runs your login shell instead."),
        "the notice: {text}"
    );
}

#[test]
fn new_tabs_and_splits_fall_back_to_the_login_shell_too() {
    let mut config = Config::default();
    config.terminal.command = command(&SCRIPT_AS_ARGUMENT);
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    let first = h.shell_answers(window);

    assert!(h.ws.perform(Action::NewTab, first).unwrap());
    let tab = h.shell_answers(window);
    assert!(h.ws.perform(Action::Split(Direction::Right), tab).unwrap());
    let split = h.shell_answers(window);

    assert_ne!(tab, split);
    assert_eq!(h.ws.snapshot(window).unwrap().tabs.len(), 2);
}

#[test]
fn a_reload_reports_the_command_and_a_changed_argument_clears_it() {
    let dir = temp_dir("reload");
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n",
    )
    .unwrap();
    let mut h = Harness::load(&path);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();

    std::fs::write(
        &path,
        "[terminal]\ncommand = [\"/bin/sh\", \"echo toinen\"]\n",
    )
    .unwrap();
    assert!(h.ws.reload_config());
    assert!(h.ws.perform(Action::NewTab, first).unwrap());
    let warnings = h.wait_for_warnings(|w| ended_at_once(w).is_some());
    let warning = ended_at_once(&warnings).unwrap();
    assert_eq!(
        (warning.line, warning.column),
        (Some(2), Some(1)),
        "the banner points at the entry"
    );
    h.shell_answers(window);

    // The program stays, the argument changes: the old problem goes.
    std::fs::write(&path, "[terminal]\ncommand = [\"/bin/sh\", \"-i\"]\n").unwrap();
    assert!(h.ws.reload_config());
    h.wait_for_warnings(|w| ended_at_once(w).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restored_panes_fall_back_to_the_login_shell_too() {
    let dir = temp_dir("restore");
    let mut config = Config::default();
    config.terminal.command = command(&["/bin/sh", "-c", "echo saved-text; read x"]);
    let mut before = Harness::new(config);
    let window = before.ws.open_window(None).unwrap();
    before.wait_for_text(window, "saved-text");
    before.ws.save_session(&dir, true).unwrap();

    let mut config = Config::default();
    config.terminal.command = command(&SCRIPT_AS_ARGUMENT);
    let mut h = Harness::new(config);
    let windows = h.ws.restore_session(&dir).unwrap();
    assert_eq!(windows.len(), 1);
    let pane = h.shell_answers(windows[0]);

    assert!(
        screen(&h.ws, pane).contains("saved-text"),
        "the saved contents stay"
    );
    assert_eq!(h.ws.windows(), windows);
    let _ = std::fs::remove_dir_all(&dir);
}

/// With timestamps on, the login shell that takes the place of the command has the pane's
/// whole size, less the timestamp column: the program gets that grid, and the kept output
/// and the notice are all there.
#[test]
fn the_login_shell_in_its_place_keeps_the_timestamp_column() {
    let mut config = Config::default();
    config.terminal.command = command(&SCRIPT_AS_ARGUMENT);
    config.terminal.timestamps = true;
    let (wide, rows) = (config.window.columns, config.window.rows);
    let narrow = wide - pytty_core::frame_types::TIMESTAMP_COLUMNS;
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    let pane = h.shell_answers(window);

    let session = h.ws.session(pane).unwrap();
    assert_eq!(session.pane_size().cols, wide, "the pane keeps its size");
    let mut frame = Frame::default();
    session.fill_frame(&mut frame).unwrap();
    assert_eq!(
        (frame.cols, frame.timestamps.is_some()),
        (narrow, true),
        "the grid beside the timestamp column"
    );
    session.write(b"stty size\n");
    h.wait_until("the shell has the grid's size", |h, _| {
        screen(&h.ws, pane).contains(&format!("{rows} {narrow}"))
    });
    let text = screen(&h.ws, pane);
    assert!(text.contains("echo toinen"), "the output stays: {text}");
    assert!(
        text.contains("ended right after it started")
            && text.contains("This pane runs your login shell instead."),
        "the notice: {text}"
    );
}

#[test]
fn a_program_that_the_user_ends_at_once_closes_its_pane() {
    let mut config = Config::default();
    config.terminal.command = command(&["/bin/sh", "-c", "read x"]);
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::Split(Direction::Down), first).unwrap());
    let second = h.ws.focused_pane(window).unwrap();

    // Typed input ends it: a normal exit, however soon.
    h.ws.session(second).unwrap().write(b"\n");
    h.wait_until("the pane closes", |h, _| h.ws.session(second).is_none());

    assert_eq!(h.ws.focused_pane(window), Some(first));
}

#[test]
fn an_ended_pane_that_stays_ignores_enter_and_closes_on_ctrl_d() {
    let mut config = Config::default();
    // The output "ran-2" is not in the command line, which the notice shows.
    config.terminal.command = command(&["/bin/sh", "-c", "echo ran-$((1+1)); read x"]);
    config.terminal.close_on_exit = false;
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    let pane = h.wait_for_text(window, "ran-2");
    h.ws.session(pane).unwrap().write(b"\n");
    h.wait_for_text(window, "Press Ctrl+D to close this pane.");

    // A program that starts again gets a new pane at once, in the call.
    let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
    h.ws.key(pane, &enter).unwrap();
    assert_eq!(h.ws.focused_pane(window), Some(pane));
    assert_eq!(screen(&h.ws, pane).matches("ran-2").count(), 1);

    let ctrl_d = KeyEvent::text(KeyCode::KeyD, Mods::CTRL, "d");
    assert!(h.ws.key(pane, &ctrl_d).unwrap());
    h.wait_until("the window closes", |h, _| h.ws.windows().is_empty());
}

#[test]
fn a_profile_decides_whether_its_pane_closes() {
    let mut config = Config::default();
    config.terminal.command = command(&["/bin/sh", "-c", "echo ran-$((1+1)); read x"]);
    let stays = pytty_core::config::Profile {
        close_on_exit: Some(false),
        ..Default::default()
    };
    config.profiles.insert("stays".into(), stays);
    config.default_profile = Some("stays".into());
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    let pane = h.wait_for_text(window, "ran-2");
    h.ws.session(pane).unwrap().write(b"\n");
    h.wait_for_text(window, "Press Ctrl+D to close this pane.");
}

/// The command ended at once one time (a network that was down) and works later: its line
/// leaves the banner when a pane of it ends after a normal run.
#[test]
fn a_command_that_works_later_takes_its_line_from_the_banner() {
    let dir = temp_dir("works");
    let flag = dir.join("flag");
    let script = format!(
        "[ -e {f} ] || {{ touch {f}; echo no network; exit 3; }}; read x",
        f = flag.display()
    );
    let mut config = Config::default();
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script];
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    h.wait_for_warnings(|w| w.iter().any(|w| w.message.contains("no network")));
    let first = h.shell_answers(window);

    assert!(h.ws.perform(Action::NewTab, first).unwrap());
    let tab = h.ws.focused_pane(window).unwrap();
    h.ws.session(tab).unwrap().write(b"\n");
    h.wait_for_warnings(|w| !w.iter().any(|w| w.message.contains("no network")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The login shell that starts in the place of a command takes its place in the broadcast
/// group and as the source of the group.
#[test]
fn the_login_shell_in_place_of_a_command_keeps_its_place_in_the_broadcast_group() {
    let mut config = Config::default();
    // Time to make the group before the commands end, and still an end at once.
    config.terminal.command = command(&["/bin/sh", "-c", "sleep 1; exit 3"]);
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    assert!(
        h.ws.perform(Action::Split(Direction::Right), first)
            .unwrap()
    );
    let second = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.set_broadcast(window, Some(Broadcast::Panes(vec![first, second]))));
    assert!(h.ws.set_broadcast_source(Some(first)));

    h.wait_until("both panes run the login shell", |h, _| {
        let panes = h.all_panes();
        !panes.contains(&first) && !panes.contains(&second)
    });
    let panes = h.all_panes();

    assert_eq!(panes.len(), 2);
    assert_eq!(h.ws.broadcast_source(), Some(panes[0]));
    assert_eq!(h.ws.broadcast(window), Some(&Broadcast::Panes(panes)));
}

/// A reload that fails keeps its problem in the banner: a new warning (a command that ends at
/// once) comes with it, not in its place, until a load succeeds.
#[test]
fn the_problem_of_a_failed_reload_stays_with_later_warnings() {
    let dir = temp_dir("failed");
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        "[terminal]\ncommand = [\"/bin/sh\", \"echo toinen\"]\n",
    )
    .unwrap();
    let mut h = Harness::load(&path);
    std::fs::write(&path, "[terminal\n").unwrap();
    assert!(h.ws.reload_config());
    let failed =
        h.ws.poll_events()
            .into_iter()
            .find_map(|event| match event {
                WorkspaceEvent::ConfigFailed(problem) => Some(problem),
                _ => None,
            });
    let failed = failed.expect("the reload fails");

    h.ws.open_window(None).unwrap();
    let warnings = h.wait_for_warnings(|w| ended_at_once(w).is_some());
    assert_eq!(warnings.first(), Some(&failed), "{warnings:?}");

    std::fs::write(&path, "[terminal]\ncommand = [\"/bin/sh\", \"-i\"]\n").unwrap();
    assert!(h.ws.reload_config());
    let warnings = h.wait_for_warnings(|_| true);
    assert!(!warnings.contains(&failed), "{warnings:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
