//! Automatic shell integration end to end: each installed shell starts in a pane with an
//! empty home directory, and its prompts and commands come back as OSC 133 marks and
//! `CommandFinished` events without any user setup. Shells that are not installed are
//! skipped.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kukka_core::{
    Config, Event, Notify, PaneId, SemanticMark, Workspace, WorkspaceEvent, shell_integration,
};

fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|p| p.is_file())
}

struct Pane {
    ws: Workspace,
    pane: PaneId,
    woken: mpsc::Receiver<()>,
    events: Vec<Event>,
    home: PathBuf,
}

impl Pane {
    fn start(name: &str, shell: &str) -> Option<Self> {
        let program = find(shell)?;
        let home = std::env::temp_dir().join(format!("kukka-si-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        // An empty .zshrc keeps zsh's new-user wizard away.
        std::fs::write(home.join(".zshrc"), "").unwrap();
        let mut config = Config::default();
        config.terminal.command = vec![program.to_string_lossy().into_owned()];
        config
            .terminal
            .env
            .insert("HOME".into(), home.to_string_lossy().into_owned());
        config.terminal.env.insert(
            "XDG_CONFIG_HOME".into(),
            home.join(".config").to_string_lossy().into_owned(),
        );
        let (wake, woken) = mpsc::channel();
        let (mut ws, _) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        Some(Self {
            ws,
            pane,
            woken,
            events: Vec::new(),
            home,
        })
    }

    /// Wait until an event matches and consume it; panics with what arrived after 20 seconds.
    fn wait(&mut self, what: &str, matches: impl Fn(&Event) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(i) = self.events.iter().position(&matches) {
                // Only the match: reports of one prompt arrive in any order.
                self.events.remove(i);
                return;
            }
            assert!(
                Instant::now() < deadline,
                "no {what}; got {:?}",
                self.events
            );
            let _ = self.woken.recv_timeout(Duration::from_millis(50));
            for event in self.ws.poll_events() {
                if let WorkspaceEvent::Pane { pane, event } = event
                    && pane == self.pane
                {
                    self.events.push(event);
                }
            }
        }
    }

    fn run(&mut self, line: &str) {
        self.ws
            .session(self.pane)
            .unwrap()
            .write(format!("{line}\r").as_bytes());
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn check(name: &str, shell: &str) {
    let Some(mut pane) = Pane::start(name, shell) else {
        eprintln!("skipped: {shell} is not installed");
        return;
    };
    let prompt = |e: &Event| matches!(e, Event::Semantic(SemanticMark::PromptStart { .. }));
    pane.wait("prompt mark", prompt);
    pane.wait("input mark", |e| {
        matches!(e, Event::Semantic(SemanticMark::CommandStart))
    });
    pane.wait("directory", |e| matches!(e, Event::CwdChanged(_)));
    pane.run("false");
    pane.wait("output mark", |e| {
        matches!(e, Event::Semantic(SemanticMark::CommandExecuted))
    });
    pane.wait("failed command", |e| {
        matches!(
            e,
            Event::CommandFinished {
                exit_code: Some(1),
                ..
            }
        )
    });
    pane.wait("prompt mark", prompt);
    pane.run("cd / && true");
    pane.wait("successful command", |e| {
        matches!(
            e,
            Event::CommandFinished {
                exit_code: Some(0),
                ..
            }
        )
    });
    let cwd =
        |e: &Event| matches!(e, Event::CwdChanged(cwd) if cwd.path == std::path::Path::new("/"));
    pane.wait("new directory", cwd);
}

#[test]
fn zsh() {
    check("zsh", "zsh");
}

#[test]
fn bash() {
    // macOS's bash 3.2 is left alone; a newer bash elsewhere on the PATH is not.
    if cfg!(target_os = "macos")
        && find("bash").as_deref() == Some(std::path::Path::new("/bin/bash"))
    {
        eprintln!("skipped: macOS system bash 3.2 has no integration");
        return;
    }
    check("bash", "bash");
}

#[test]
fn fish() {
    check("fish", "fish");
}

#[test]
fn nushell() {
    check("nu", "nu");
}

#[test]
fn pwsh() {
    check("pwsh", "pwsh");
}

#[test]
fn scripts_are_installed_privately() {
    use std::os::unix::fs::PermissionsExt;
    let dir = shell_integration::scripts_dir().expect("scripts written");
    let mode = std::fs::metadata(dir.join("zsh/.zshenv"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");
}
