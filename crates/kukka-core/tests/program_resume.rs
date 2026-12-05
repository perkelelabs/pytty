//! Program resume (OSC 7577) with real shells: a program in a pane reports how to start it
//! again with the token of the pane, the session saves the report at quit, and the next
//! launch starts the program through the shell of the pane after a key, or at once when it
//! is trusted.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use kukka_core::config::ResumePrograms;
use kukka_core::workspace::{SavedNode, SavedPane, SavedSession};
use kukka_core::{
    Config, Frame, KeyAction, KeyCode, KeyEvent, Mods, Notify, PaneId, WindowId, Workspace,
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Functions for the shell of a pane: `b64 TEXT`, and `report PID REST` that sends a
/// report signed with the token of the pane.
const REPORTER: &str = r#"
b64() { printf %s "$1" | base64 | tr -d '\n'; }
if command -v sha256sum >/dev/null 2>&1; then sum() { sha256sum; }; else sum() { shasum -a 256; }; fi
report() {
  signed="pid=$1:time=$(date +%s):$2"
  mac=$(printf '%s:%s' "$signed" "$OSC7577_TOKEN" | sum | cut -d' ' -f1)
  printf '\033]7577;%s:mac=%s\033\\' "$signed" "$mac"
}
"#;

/// kukka takes no reports as root (the Linux test container): the programs get no token.
fn skipped_as_root() -> bool {
    let root = kukka_pty::elevated();
    if root {
        eprintln!("skipped: as root, kukka gives programs no token");
    }
    root
}

/// The program that comes back: it shows its arguments, which must arrive as data.
const PROGRAM: &str = r#"echo "resumed:$0:$1"; read x"#;

struct Launch {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Launch {
    /// A workspace whose panes run an interactive `sh` (no shell integration).
    fn new(config: impl FnOnce(&mut Config)) -> Self {
        let mut cfg = Config::default();
        cfg.terminal.command = vec!["/bin/sh".into(), "-i".into()];
        config(&mut cfg);
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::new(
            cfg,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    fn pane(&self, window: WindowId) -> PaneId {
        self.ws.focused_pane(window).unwrap()
    }

    fn screen(&self, window: WindowId) -> String {
        let session = self.ws.session(self.pane(window)).unwrap();
        session.text(false).unwrap()
    }

    /// Wait until the pane of `window` shows `text`, taking events as a frontend does.
    fn wait_for(&mut self, window: WindowId, text: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.ws.poll_events();
            let pane = self.pane(window);
            let mut frame = Frame::default();
            let _ = self.ws.session(pane).unwrap().fill_frame(&mut frame);
            if self.screen(window).contains(text) {
                // The reader shows the text before it hands over the report that came with
                // it: take events until the panes are quiet.
                self.ws.poll_events();
                while self.woken.recv_timeout(Duration::from_millis(100)).is_ok() {
                    self.ws.poll_events();
                }
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no {text:?} in:\n{}", self.screen(window));
            let _ = self.woken.recv_timeout(left);
        }
    }

    /// Type `line` and Enter into the pane of `window`.
    fn run(&self, window: WindowId, line: &str) {
        let session = self.ws.session(self.pane(window)).unwrap();
        session.write(format!("{line}\n").as_bytes());
    }

    /// Wait until another pane than `old` is the pane of `window`.
    fn wait_new_pane(&mut self, window: WindowId, old: PaneId) {
        let deadline = Instant::now() + TIMEOUT;
        while self.pane(window) == old {
            self.ws.poll_events();
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "the pane was not replaced");
            let _ = self.woken.recv_timeout(left);
        }
    }

    fn key(&mut self, window: WindowId, code: KeyCode, text: Option<&str>) {
        let event = match text {
            Some(text) => KeyEvent::text(code, Mods::empty(), text),
            None => KeyEvent::press(code, Mods::empty()),
        };
        assert!(self.ws.key(self.pane(window), &event).unwrap());
    }
}

/// A temporary state directory with the reporter script.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("kukka-resume-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("reporter.sh"), REPORTER).unwrap();
        Self(dir)
    }

    /// The line that loads the reporter into the shell.
    fn load(&self) -> String {
        format!(". '{}'", self.0.join("reporter.sh").display())
    }

    fn panes(&self) -> Vec<SavedPane> {
        let text = std::fs::read_to_string(self.0.join("session.toml")).unwrap();
        let saved: SavedSession = toml::from_str(&text).unwrap();
        let tabs = saved.windows.into_iter().flat_map(|w| w.tabs);
        let nodes = tabs.flat_map(|tab| tab.nodes);
        nodes
            .filter_map(|node| match node {
                SavedNode::Pane { pane, .. } => Some(pane),
                SavedNode::Split { .. } => None,
            })
            .collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A window whose shell reported [`PROGRAM`] with the arguments `a b` and `$(echo no)`,
/// saved to `dir`.
fn reported(dir: &Dir, config: fn(&mut Config)) -> Launch {
    let mut first = Launch::new(config);
    let window = first.ws.open_window(None).unwrap();
    first.run(window, &dir.load());
    let argv =
        format!("$(b64 /bin/sh),$(b64 -c),$(b64 '{PROGRAM}'),$(b64 'a b'),$(b64 '$(echo no)')");
    first.run(
        window,
        &format!("report $$ \"argv={argv}\"; echo reported-$((1 + 1))"),
    );
    first.wait_for(window, "reported-2");
    first.ws.save_session(&dir.0, true).unwrap();
    first
}

fn resumed_text() -> &'static str {
    "resumed:a b:$(echo no)"
}

#[test]
fn a_reported_program_comes_back_after_enter_with_its_arguments_as_data() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("enter");
    let first = reported(&dir, |_| {});
    let saved = dir.panes();
    let record = saved[0].resume.as_ref().expect("a saved record");
    let record_argv = ["/bin/sh", "-c", PROGRAM, "a b", "$(echo no)"];
    assert_eq!(record.argv, record_argv);
    assert_eq!(saved[0].launch, ["/bin/sh", "-i"]);
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.0.join("session.toml"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "only the user reads the records");
    }

    let mut next = Launch::new(|_| {});
    let windows = next.ws.restore_session(&dir.0).unwrap();
    let window = windows[0];
    // The launch takes the records out of the file before anything starts.
    assert!(dir.panes().iter().all(|pane| pane.resume.is_none()));
    next.wait_for(window, "was open here.");
    let waiting = next.pane(window);
    assert!(
        next.screen(window).contains("reported-2"),
        "below the contents"
    );
    assert!(next.screen(window).contains(
        r#"/bin/sh -c "echo \"resumed:$0:$1\"; read x" "a b" "$(echo no)" was open here."#
    ));
    assert_eq!(
        next.ws.session(waiting).unwrap().child_pid(),
        0,
        "no process waits"
    );
    // A held Enter (its repeats) starts nothing; a fresh press does.
    let held = KeyEvent {
        action: KeyAction::Repeat,
        ..KeyEvent::press(KeyCode::Enter, Mods::empty())
    };
    assert!(next.ws.key(waiting, &held).unwrap());
    next.ws.poll_events();
    assert_eq!(next.pane(window), waiting, "a repeat started the program");
    next.key(window, KeyCode::Enter, None);
    next.wait_for(window, resumed_text());
    let resumed = next.pane(window);
    assert_ne!(resumed, waiting);

    // Saved again while it runs: the record belongs to the new process.
    next.ws.save_session(&dir.0, true).unwrap();
    let again = dir.panes()[0]
        .resume
        .clone()
        .expect("the record of the new process");
    assert_eq!(again.argv, record_argv);
    assert_eq!(again.pid, next.ws.session(resumed).unwrap().child_pid());

    // When it ends, the usual shell of the pane starts in its place, with no record.
    next.run(window, "");
    next.wait_new_pane(window, resumed);
    next.run(window, "echo usual-$((40 + 2))");
    next.wait_for(window, "usual-42");
    next.ws.save_session(&dir.0, true).unwrap();
    assert!(dir.panes()[0].resume.is_none());
    drop(first);
}

#[test]
fn a_program_that_cannot_start_again_gives_its_place_to_the_shell() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("missing");
    let mut first = Launch::new(|_| {});
    let window = first.ws.open_window(None).unwrap();
    first.run(window, &dir.load());
    let line = "report $$ \"argv=$(b64 /no/such/kukka-program)\"; echo reported-$((1 + 1))";
    first.run(window, line);
    first.wait_for(window, "reported-2");
    first.ws.save_session(&dir.0, false).unwrap();
    let mut next = Launch::new(|config| {
        config.restore.programs = ResumePrograms::Trusted;
        config.restore.trusted_programs = vec!["/no/such/kukka-program".into()];
    });
    let window = next.ws.restore_session(&dir.0).unwrap()[0];
    next.wait_for(
        window,
        "/no/such/kukka-program ended right after it started",
    );
    next.run(window, "echo shell-$((40 + 2))");
    next.wait_for(window, "shell-42");
}

#[test]
fn another_key_starts_the_shell_and_a_trusted_program_starts_at_once() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("other-key");
    let first = reported(&dir, |_| {});
    let mut next = Launch::new(|_| {});
    let window = next.ws.restore_session(&dir.0).unwrap()[0];
    next.wait_for(window, "was open here.");
    next.key(window, KeyCode::KeyX, Some("x"));
    next.run(window, "echo shell-$((40 + 2))");
    next.wait_for(window, "shell-42");
    assert!(!next.screen(window).contains(resumed_text()));

    first.ws.save_session(&dir.0, true).unwrap();
    let mut trusted = Launch::new(|config| {
        config.restore.programs = ResumePrograms::Trusted;
        config.restore.trusted_programs = vec!["/bin/sh".into()];
    });
    let window = trusted.ws.restore_session(&dir.0).unwrap()[0];
    trusted.wait_for(window, resumed_text());
    assert!(!trusted.screen(window).contains("was open here."));

    // A name in the list does not trust a path.
    first.ws.save_session(&dir.0, true).unwrap();
    let mut by_name = Launch::new(|config| {
        config.restore.programs = ResumePrograms::Trusted;
        config.restore.trusted_programs = vec!["sh".into()];
    });
    let window = by_name.ws.restore_session(&dir.0).unwrap()[0];
    by_name.wait_for(window, "was open here.");

    // Off: no line and no program.
    first.ws.save_session(&dir.0, true).unwrap();
    let mut off = Launch::new(|config| config.restore.programs = ResumePrograms::Off);
    let window = off.ws.restore_session(&dir.0).unwrap()[0];
    off.run(window, "echo off-$((40 + 2))");
    off.wait_for(window, "off-42");
    assert!(!off.screen(window).contains("was open here."));

    // A state file that cannot lose the records: none starts at this launch either.
    first.ws.save_session(&dir.0, true).unwrap();
    set_mode(&dir.0, 0o500);
    let mut locked = Launch::new(|config| {
        config.restore.programs = ResumePrograms::Trusted;
        config.restore.trusted_programs = vec!["/bin/sh".into()];
    });
    let window = locked.ws.restore_session(&dir.0).unwrap()[0];
    set_mode(&dir.0, 0o700);
    assert!(dir.panes()[0].resume.is_some(), "the file was written");
    locked.run(window, "echo locked-$((40 + 2))");
    locked.wait_for(window, "locked-42");
    let screen = locked.screen(window);
    assert!(!screen.contains(resumed_text()) && !screen.contains("was open here."));
}

fn set_mode(dir: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn only_a_valid_report_of_a_process_of_the_pane_is_saved() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("invalid");
    let mut ws = Launch::new(|_| {});
    let window = ws.ws.open_window(None).unwrap();
    ws.run(window, &dir.load());
    let argv = "argv=$(b64 vim)";
    let mut saved_after = |line: &str, marker: &str| {
        ws.run(window, &format!("{line}; echo {marker}-$((1 + 1))"));
        ws.wait_for(window, &format!("{marker}-2"));
        ws.ws.save_session(&dir.0, false).unwrap();
        dir.panes()[0].resume.is_some()
    };
    // Another token (in a subshell: `$$` stays the shell), then the process 1, which is
    // not in the pane.
    let forged = format!("(OSC7577_TOKEN=wrong-token-0123456789abcdef; report $$ \"{argv}\")");
    assert!(!saved_after(&forged, "forged"));
    assert!(!saved_after(&format!("report 1 \"{argv}\""), "elsewhere"));
    assert!(saved_after(&format!("report $$ \"{argv}\""), "valid"));
    assert!(!saved_after("report $$ clear=1", "cleared"));
}

#[test]
fn a_save_of_two_panes_keeps_the_record_of_each() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("two-panes");
    let mut ws = Launch::new(|_| {});
    let window = ws.ws.open_window(None).unwrap();
    let sides = ["left", "right"];
    let mut panes = Vec::new();
    for side in sides {
        if side == "right" {
            let split = kukka_core::Action::Split(kukka_core::Direction::Right);
            let left = ws.pane(window);
            assert!(ws.ws.perform(split, left).unwrap());
        }
        ws.run(window, &dir.load());
        let report = format!("report $$ \"argv=$(b64 vim),$(b64 {side})\"");
        ws.run(window, &format!("{report}; echo {side}-$((1 + 1))"));
        ws.wait_for(window, &format!("{side}-2"));
        panes.push(ws.pane(window));
    }
    // With more than one pane, the save prepares the panes on worker threads.
    ws.ws.save_session(&dir.0, false).unwrap();
    let saved = dir.panes();
    assert_eq!(saved.len(), 2);
    for ((saved, pane), side) in saved.iter().zip(panes).zip(sides) {
        assert_eq!(saved.launch, ["/bin/sh", "-i"], "{side}");
        let record = saved.resume.as_ref();
        let record = record.unwrap_or_else(|| panic!("no record of the {side} pane"));
        assert_eq!(record.argv, ["vim", side]);
        assert_eq!(record.pid, ws.ws.session(pane).unwrap().child_pid());
    }
}

#[test]
fn a_pane_gets_a_token_of_its_own_unless_off_or_as_root() {
    let token = |config: fn(&mut Config)| {
        let mut launch = Launch::new(config);
        let window = launch.ws.open_window(None).unwrap();
        // Quoted apart, so that the typed line does not show what the output shows.
        launch.run(window, r#"echo "tok""en=[${OSC7577_TOKEN-none}]""#);
        launch.wait_for(window, "token=[");
        let screen = launch.screen(window);
        // dash prints the output on its prompt line when the line is typed before the prompt.
        let (_, output) = screen.rsplit_once("token=[").unwrap();
        let (token, _) = output.split_once(']').unwrap();
        token.to_owned()
    };
    let (first, second) = (token(|_| {}), token(|_| {}));
    if kukka_pty::elevated() {
        assert_eq!(first, "none");
    } else {
        assert_eq!(first.len(), 43, "{first}");
        assert_ne!(first, second);
    }
    assert_eq!(
        token(|config| config.restore.programs = ResumePrograms::Off),
        "none"
    );
}

#[test]
fn a_record_goes_when_its_owner_ended_before_a_prompt_mark() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("ended");
    let mut ws = Launch::new(|_| {});
    let window = ws.ws.open_window(None).unwrap();
    ws.run(window, &dir.load());
    // A child reports for itself, is checked while it runs, and ends; prompt marks make
    // kukka look.
    let load = dir.load().replace('\'', "'\\''");
    let child =
        format!("sh -c '{load}; report $$ argv=$(b64 vim); echo child-$((1 + 1)); sleep 1'");
    ws.run(
        window,
        &format!("{child}; printf '\\033]133;A\\007'; echo first-$((1 + 1))"),
    );
    ws.wait_for(window, "child-2");
    ws.wait_for(window, "first-2");
    ws.ws.save_session(&dir.0, false).unwrap();
    assert!(dir.panes()[0].resume.is_some(), "ended within the grace");
    std::thread::sleep(Duration::from_millis(2100));
    ws.run(window, "printf '\\033]133;A\\007'; echo second-$((1 + 1))");
    ws.wait_for(window, "second-2");
    ws.ws.save_session(&dir.0, false).unwrap();
    assert!(dir.panes()[0].resume.is_none());
}

#[test]
fn a_record_whose_directory_is_gone_does_not_come_back() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("cwd");
    let gone = dir.0.join("gone");
    std::fs::create_dir(&gone).unwrap();
    let mut first = Launch::new(|_| {});
    let window = first.ws.open_window(None).unwrap();
    first.run(window, &dir.load());
    let cwd = gone.display().to_string();
    first.run(
        window,
        &format!("report $$ \"argv=$(b64 vim):cwd=$(b64 '{cwd}')\"; echo reported-$((1 + 1))"),
    );
    first.wait_for(window, "reported-2");
    first.ws.save_session(&dir.0, true).unwrap();
    assert_eq!(
        dir.panes()[0].resume.as_ref().unwrap().cwd.as_deref(),
        Some(Path::new(&cwd))
    );
    std::fs::remove_dir(&gone).unwrap();
    let mut next = Launch::new(|_| {});
    let window = next.ws.restore_session(&dir.0).unwrap()[0];
    next.run(window, "echo fresh-$((40 + 2))");
    next.wait_for(window, "fresh-42");
    assert!(!next.screen(window).contains("was open here."));
}

#[test]
fn a_pane_that_waits_through_a_quit_shows_the_line_once() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("waits-twice");
    let first = reported(&dir, |_| {});
    let line = "was open here.";
    let text = |launch: &Launch, window| {
        let session = launch.ws.session(launch.pane(window)).unwrap();
        session.text(true).unwrap()
    };
    let mut lines = Vec::new();
    let mut launches = Vec::new();
    for _ in 0..2 {
        let mut next = Launch::new(|_| {});
        let window = next.ws.restore_session(&dir.0).unwrap()[0];
        next.wait_for(window, line);
        lines.push(text(&next, window).matches(line).count());
        // Saved with its contents while it still waits for a key.
        next.ws.save_session(&dir.0, true).unwrap();
        launches.push((next, window));
    }
    assert_eq!(lines, [1, 1]);
    // A key answers it: the line stays above the shell.
    let (mut last, window) = launches.pop().unwrap();
    last.key(window, KeyCode::KeyX, Some("x"));
    last.run(window, "echo shell-$((40 + 2))");
    last.wait_for(window, "shell-42");
    assert_eq!(text(&last, window).matches(line).count(), 1);
    drop(first);
}

#[test]
fn a_waiting_pane_saves_what_a_clear_or_a_reset_left() {
    if skipped_as_root() {
        return;
    }
    let dir = Dir::new("waits-cleared");
    let mut first = Launch::new(|_| {});
    let window = first.ws.open_window(None).unwrap();
    first.run(window, &dir.load());
    first.run(
        window,
        "seq 1 100 | sed 's/^/old-/'; report $$ \"argv=$(b64 vim)\"; echo reported-$((1 + 1))",
    );
    first.wait_for(window, "reported-2");
    first.ws.save_session(&dir.0, true).unwrap();
    let text = |launch: &Launch, window| {
        let session = launch.ws.session(launch.pane(window)).unwrap();
        session.text(true).unwrap()
    };
    let line = "was open here.";
    // `old-30` is in the scrollback, the others on the screen. Each launch must show
    // nothing that a clear or a reset of an earlier launch removed.
    let steps = [
        (Some(kukka_core::Action::ClearScrollback), &["old-30"][..]),
        (
            Some(kukka_core::Action::ResetTerminal),
            &["old-99", "reported-2"],
        ),
        (None, &[]),
    ];
    let mut removed = Vec::new();
    let mut launches = Vec::new();
    for (action, removes) in steps {
        let mut next = Launch::new(|_| {});
        let window = next.ws.restore_session(&dir.0).unwrap()[0];
        next.wait_for(window, line);
        let shown = text(&next, window);
        assert_eq!(shown.matches(line).count(), 1, "{shown}");
        for old in &removed {
            assert!(!shown.contains(old), "{old} came back:\n{shown}");
        }
        if let Some(action) = action {
            next.ws.perform(action, next.pane(window)).unwrap();
            let left = text(&next, window);
            assert!(removes.iter().all(|old| !left.contains(old)), "{action:?}");
            next.ws.save_session(&dir.0, true).unwrap();
            removed.extend_from_slice(removes);
        }
        launches.push(next);
    }
    drop((first, launches));
}
