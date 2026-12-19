//! A command of the config that cannot start: panes run the login shell instead, and the
//! config warnings (the config problem banner) say why. At launch, after a reload, and in
//! new tabs and splits.

// Only `without_pty` of the shared helpers is used here.
#[allow(dead_code)]
mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::without_pty;
use pytty_core::{
    Action, Config, ConfigDiagnostic, Direction, Frame, Notify, PaneId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// A program that is nowhere.
const MISSING: &str = if cfg!(windows) {
    r"C:\no\such\program.exe"
} else {
    "/no/such/program"
};

const MISSING_WARNING: &str = if cfg!(windows) {
    r"program `C:\no\such\program.exe` does not exist; panes start your login shell instead"
} else {
    "program `/no/such/program` does not exist; panes start your login shell instead"
};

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

    /// A workspace with the config file at `path`.
    fn load(path: &Path) -> Self {
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::load(Some(path.to_owned()), notifier(wake));
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    /// The warnings of the next `ConfigReloaded` that `done` accepts.
    fn wait_for_warnings(
        &mut self,
        done: impl Fn(&[ConfigDiagnostic]) -> bool,
    ) -> Vec<ConfigDiagnostic> {
        let deadline = Instant::now() + TIMEOUT;
        let mut seen = Vec::new();
        loop {
            for event in self.ws.poll_events() {
                if let WorkspaceEvent::ConfigReloaded { warnings } = event {
                    if done(&warnings) {
                        return warnings;
                    }
                    seen.push(warnings);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no such warnings; seen {seen:#?}");
            let _ = self.woken.recv_timeout(left);
        }
    }

    /// Type `echo $((6*7))` in `pane` and wait until it shows 42: a shell runs there.
    fn shell_answers(&mut self, pane: PaneId) {
        if cfg!(windows) {
            return;
        }
        self.ws.session(pane).unwrap().write(b"echo $((6*7))\n");
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.ws.poll_events();
            let session = self.ws.session(pane).unwrap();
            session.fill_frame(&mut Frame::default()).unwrap();
            let screen = session.text(false).unwrap();
            // dash prints the output on its prompt line ("$ 42") when the line is typed before
            // the prompt.
            if screen
                .lines()
                .any(|line| line.split_whitespace().last() == Some("42"))
            {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no shell answered in {screen:?}");
            let _ = self.woken.recv_timeout(left);
        }
    }
}

fn notifier(wake: mpsc::Sender<()>) -> pytty_core::Notifier {
    Arc::new(move |_: Notify| {
        let _ = wake.send(());
    })
}

fn has(warnings: &[ConfigDiagnostic], message: &str) -> bool {
    warnings.iter().any(|w| w.message == message)
}

fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pytty-command-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn toml_string(text: &str) -> String {
    format!("'{text}'")
}

#[test]
fn a_window_opens_with_the_login_shell_when_the_command_cannot_start() {
    if without_pty() {
        return;
    }
    let mut config = Config::default();
    config.terminal.command = vec![MISSING.to_owned(), "-l".to_owned()];
    let mut h = Harness::new(config);

    let window = h.ws.open_window(None).expect("the window opens");
    let warnings = h.wait_for_warnings(|w| has(w, MISSING_WARNING));
    assert_eq!(
        warnings
            .iter()
            .find(|w| w.message == MISSING_WARNING)
            .and_then(|w| w.key.as_deref()),
        Some("terminal.command")
    );
    let first = h.ws.focused_pane(window).unwrap();
    h.shell_answers(first);

    assert!(h.ws.perform(Action::NewTab, first).unwrap());
    let tab = h.ws.focused_pane(window).unwrap();
    assert_ne!(tab, first);
    h.shell_answers(tab);
    assert!(h.ws.perform(Action::Split(Direction::Right), tab).unwrap());
    let split = h.ws.focused_pane(window).unwrap();
    assert_ne!(split, tab);
    h.shell_answers(split);
}

#[test]
fn a_reload_reports_a_bad_command_and_a_fixed_one() {
    if without_pty() {
        return;
    }
    let dir = temp_path("reload");
    let path = dir.join("config.toml");
    std::fs::write(&path, "").unwrap();
    let mut h = Harness::load(&path);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();

    std::fs::write(
        &path,
        format!("[terminal]\ncommand = [{}]\n", toml_string(MISSING)),
    )
    .unwrap();
    assert!(h.ws.reload_config());
    let warnings = h.wait_for_warnings(|w| has(w, MISSING_WARNING));
    let warning = warnings.iter().find(|w| w.message == MISSING_WARNING);
    assert_eq!(
        warning.map(|w| (w.line, w.column)),
        Some((Some(2), Some(1))),
        "the banner points at the entry"
    );
    assert!(h.ws.perform(Action::NewTab, first).unwrap());
    let tab = h.ws.focused_pane(window).unwrap();
    h.shell_answers(tab);

    std::fs::write(&path, "[terminal]\ncommand = []\n").unwrap();
    assert!(h.ws.reload_config());
    h.wait_for_warnings(|w| !has(w, MISSING_WARNING));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_profile_command_is_checked_too() {
    let mut config = Config::default();
    config.profiles.insert(
        "work".to_owned(),
        pytty_core::config::Profile {
            command: Some(vec![MISSING.to_owned()]),
            ..Default::default()
        },
    );
    let mut h = Harness::new(config);

    let warnings = h.wait_for_warnings(|w| has(w, MISSING_WARNING));
    assert!(
        warnings
            .iter()
            .any(|w| w.key.as_deref() == Some("profiles.work.command")),
        "{warnings:?}"
    );
}

/// The check at load found the program; it went away before a new tab started.
#[cfg(unix)]
#[test]
fn a_program_that_goes_away_after_the_check_falls_back_too() {
    let dir = temp_path("gone");
    let program = dir.join("shell");
    // A link, not a copy: macOS kills a copy of a system program when it starts.
    std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
    let mut config = Config::default();
    config.terminal.command = vec![program.to_string_lossy().into_owned()];
    let mut h = Harness::new(config);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    h.shell_answers(first);

    std::fs::remove_file(&program).unwrap();
    assert!(h.ws.perform(Action::NewTab, first).unwrap());
    let tab = h.ws.focused_pane(window).unwrap();
    let expected = format!(
        "program `{}` does not exist; panes start your login shell instead",
        program.display()
    );
    h.wait_for_warnings(|w| has(w, &expected));
    h.shell_answers(tab);
    let _ = std::fs::remove_dir_all(&dir);
}
