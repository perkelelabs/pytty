//! A pane whose program ended. As a rule it closes (`terminal.close_on_exit`) or stays.
//!
//! A program that ended right after it started ([`QUICK_EXIT`]), before any input went to
//! it, did not end because the user wanted it to: a wrong command, or a wrong argument
//! (`zsh "echo toinen"` reads the argument as a script file and ends with status 127).
//! Its pane does not close, so a bad command cannot close the last window and end the app
//! without a word. The output stays, and a notice under it tells what ended and how. Then:
//!
//! - a command of the config (`terminal.command`, a profile's `command`) gives its place to
//!   the login shell, and the config problem banner names the command, as for a command
//!   that cannot start (`command_check`);
//! - the login shell has no fallback: its pane stays, Enter starts it again and Ctrl+D
//!   closes the pane. A pane that stays because `close_on_exit` is off does the same.
//!
//! A program that opens a link in a window or a tab (a rule, the editor) has no fallback too:
//! its pane stays, but only after an error. A viewer that ends at once with status 0 showed all
//! that it had.
//!
//! A command that the caller gave ([`SpawnOptions::command`], scripting) is the caller's choice;
//! its pane closes as before.
//!
//! A program that started again at launch gives its place to the usual program of its
//! pane whenever it ends, with a notice when it ended at once.
//!
//! Input decides before time: a shell that the user ends with Ctrl+D one second after the
//! tab opened closes as before. For a shell and a command of the config the exit status does
//! not decide: `exit` returns the status of the last command, and `["true"]` ends with status 0
//! but leaves nothing to see.

use std::time::Duration;

use kukka_pty::ExitStatus;
use kukka_vt::{KeyAction, KeyCode, KeyEvent, Mods};

use super::{Broadcast, PaneId, PaneStart, Result, SpawnOptions, WindowId, Workspace};
use crate::action::{Key, KeyChord};
use crate::config::LinkExit;
use crate::session::SessionConfig;

/// A program that ends sooner than this after it started, with no input, ended at once.
/// iTerm2 warns about sessions that end within the same time (`shortLivedSessionDuration`).
pub(super) const QUICK_EXIT: Duration = Duration::from_secs(3);

/// The longest line of output that a banner line quotes.
const MAX_OUTPUT: usize = 120;

/// How the program of a pane started: to start it again, or the login shell in its place.
#[derive(Clone, Debug)]
pub(super) struct Start {
    /// The options it started with, with the working directory that it got.
    spawn: SpawnOptions,
    /// The program and arguments; empty for the login shell.
    command: Vec<String>,
    /// It opens a link, and how it ends.
    link: Option<LinkExit>,
    /// It ended and its pane stays: Enter starts it again, Ctrl+D closes the pane.
    ended: bool,
    /// It is a program that started again at launch.
    resumed: Option<Resumed>,
}

/// A program that started again at launch.
#[derive(Clone, Debug)]
struct Resumed {
    /// What starts in its pane when it ends.
    usual: SpawnOptions,
    /// The program and its arguments, as the notices name it.
    name: String,
}

/// What runs in a pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Program {
    /// The command of the config for the pane's profile.
    Config,
    /// The login shell: the config has no command, or it runs in the place of one.
    LoginShell,
    /// The program that opens a link.
    Link(LinkExit),
    /// A command that the caller gave.
    Given,
    /// A program that started again at launch.
    Resumed,
}

/// What happens to a pane whose program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Close,
    /// The pane stays with a notice; Enter starts the program again, Ctrl+D closes it.
    Stay,
    /// The login shell starts in the place of the config command, below its output.
    LoginShell,
    /// The login shell starts in the place of a link command, below its output.
    LinkShell,
    /// The usual program of the pane starts in the place of a resumed one.
    Usual,
}

impl Start {
    pub(super) fn new(spawn: &SpawnOptions, config: &SessionConfig) -> Self {
        Self {
            spawn: SpawnOptions {
                cwd: config.cwd.clone(),
                ..spawn.clone()
            },
            command: config.command.clone(),
            link: None,
            ended: false,
            resumed: None,
        }
    }

    /// Minimal start record for a re-attached daemon session whose root process is a
    /// restored foreground command, so exiting it still falls back to the usual shell.
    fn resumed_only(usual: SpawnOptions, argv: &[String]) -> Self {
        Self {
            spawn: usual.clone(),
            command: argv.to_vec(),
            link: None,
            ended: false,
            resumed: Some(Resumed {
                usual,
                name: display_command(argv),
            }),
        }
    }

    fn program(&self) -> Program {
        if self.resumed.is_some() {
            Program::Resumed
        } else if self.command.is_empty() {
            Program::LoginShell
        } else if self.spawn.command.is_none() {
            Program::Config
        } else if let Some(on_exit) = self.link {
            Program::Link(on_exit)
        } else {
            Program::Given
        }
    }

    /// The options that start the program again: the command that the config has now, or
    /// the login shell or the given command that ran.
    fn again(&self) -> SpawnOptions {
        SpawnOptions {
            command: (self.program() != Program::Config).then(|| self.command.clone()),
            ..self.spawn.clone()
        }
    }

    /// The login shell in the same directory, with the same profile.
    fn login_shell(&self) -> SpawnOptions {
        SpawnOptions {
            command: Some(Vec::new()),
            ..self.spawn.clone()
        }
    }

    /// The program as the notices name it.
    fn name(&self) -> String {
        match self.program() {
            Program::LoginShell => "Your login shell".to_owned(),
            Program::Resumed => self
                .resumed
                .as_ref()
                .map_or_else(String::new, |r| r.name.clone()),
            Program::Config | Program::Link(_) | Program::Given => display_command(&self.command),
        }
    }
}

/// Whether a program that ran for `lifetime` ended at once: sooner than `limit`, and
/// before any input went to it.
fn ended_at_once(lifetime: Option<Duration>, had_input: bool, limit: Duration) -> bool {
    !had_input && lifetime.is_some_and(|ran| ran < limit)
}

fn outcome(program: Program, at_once: bool, status: ExitStatus, close_on_exit: bool) -> Outcome {
    match program {
        Program::Resumed => Outcome::Usual,
        Program::Config if at_once => Outcome::LoginShell,
        Program::LoginShell if at_once => Outcome::Stay,
        Program::Link(LinkExit::Stay) => Outcome::Stay,
        Program::Link(LinkExit::Shell) => Outcome::LinkShell,
        Program::Link(LinkExit::Close) if at_once && !status.success() => Outcome::Stay,
        _ if close_on_exit => Outcome::Close,
        _ => Outcome::Stay,
    }
}

/// What a held pane does with a key press: start the program again (Enter) or close
/// (Ctrl+D).
fn held_key(event: &KeyEvent) -> Option<bool> {
    if event.action == KeyAction::Release {
        return None;
    }
    let mods = event.mods.binding_mods();
    if matches!(event.code, KeyCode::Enter | KeyCode::NumpadEnter) && mods.is_empty() {
        return Some(true);
    }
    let ctrl_d = KeyChord {
        mods: Mods::CTRL,
        key: Key::Char('d'),
    };
    (KeyChord::from_key_event(event) == Some(ctrl_d)).then_some(false)
}

/// The program and its arguments, as the user can read them: an argument with a space or
/// a quote, or an empty one, in double quotes, and one with a character that would not
/// show as itself (a control or a direction mark) in double quotes with escapes.
pub(super) fn display_command(command: &[String]) -> String {
    let words: Vec<String> = command
        .iter()
        .map(|word| {
            let hidden = |c: char| c != '\\' && c.escape_debug().len() > 1;
            let quoted = word.is_empty()
                || word
                    .chars()
                    .any(|c| c.is_whitespace() || c == '"' || c == '\'' || hidden(c));
            if quoted {
                format!("{word:?}")
            } else {
                word.clone()
            }
        })
        .collect();
    words.join(" ")
}

/// "exit status 127", "signal 9".
fn describe(status: ExitStatus) -> String {
    match (status.code, status.signal) {
        (Some(code), _) => format!("exit status {code}"),
        (None, Some(signal)) => format!("signal {signal}"),
        (None, None) => "no exit status".to_owned(),
    }
}

/// How a command of the config ended, for the banner: when, the status and the last line
/// that it printed (the line often names the wrong argument).
fn how_it_ended(status: ExitStatus, output: Option<&str>) -> String {
    let status = describe(status);
    match output {
        Some(line) => {
            let line: String = line.chars().take(MAX_OUTPUT).collect();
            format!("ended right after it started ({status}, last output `{line}`)")
        }
        None => format!("ended right after it started ({status})"),
    }
}

impl Workspace {
    /// `pane` opens a link: record what happens when its program ends.
    pub(super) fn set_link_exit(&mut self, pane: PaneId, on_exit: LinkExit) {
        if let Some(start) = self.panes.get_mut(&pane).and_then(|p| p.start.as_mut()) {
            start.link = Some(on_exit);
        }
    }

    /// The program of `pane` ended with `status`: see the module docs.
    pub(super) fn program_ended(&mut self, pane: PaneId, status: ExitStatus) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let close_on_exit = self.config.terminal.close_on_exit;
        let Some(start) = p.start.clone() else {
            if close_on_exit {
                self.close_pane(pane);
            }
            return;
        };
        let at_once = ended_at_once(p.session.lifetime(), p.session.had_input(), self.quick_exit);
        if !at_once && start.program() == Program::Config {
            // It works now (a network that was down): an older line about it goes.
            let profile = p.profile.clone();
            self.command_worked(profile.as_deref(), &start.command);
        }
        match outcome(start.program(), at_once, status, close_on_exit) {
            Outcome::Close => self.close_pane(pane),
            Outcome::Stay => {
                let when = if at_once {
                    " right after it started"
                } else {
                    ""
                };
                self.record_ended_command(pane, &start);
                self.hold(
                    pane,
                    &format!("{} ended{when} ({}).", start.name(), describe(status)),
                );
            }
            Outcome::LoginShell => self.login_shell_instead(pane, &start, status),
            Outcome::LinkShell => self.link_shell_instead(pane, &start, status),
            Outcome::Usual => self.usual_instead(pane, &start, at_once, status),
        }
    }

    /// `pane` runs a program that started again at launch (`argv`): when it ends, `usual`
    /// starts in its place.
    pub(super) fn mark_resumed(&mut self, pane: PaneId, usual: SpawnOptions, argv: &[String]) {
        if let Some(p) = self.panes.get_mut(&pane) {
            if let Some(start) = p.start.as_mut() {
                start.resumed = Some(Resumed {
                    usual,
                    name: display_command(argv),
                });
            } else {
                p.start = Some(Start::resumed_only(usual, argv));
            }
        }
    }

    /// The resumed program of `pane` ended: its usual program starts in its place, below a
    /// notice when it ended at once (it may not start at all).
    fn usual_instead(&mut self, pane: PaneId, start: &Start, at_once: bool, status: ExitStatus) {
        let Some(resumed) = &start.resumed else {
            return;
        };
        let carried = self.record_and_capture_ended_command(pane, start);
        if at_once {
            self.notice(
                pane,
                &format!(
                    "{} ended right after it started ({}).",
                    resumed.name,
                    describe(status)
                ),
            );
        }
        match self.replace_pane(pane, &resumed.usual) {
            Ok(new) => {
                if let Some(text) = carried
                    && let Some(session) = self.session(new)
                {
                    session.set_carried_last_command(text);
                }
            }
            Err(err) => {
                self.notice(
                    pane,
                    &format!("The shell of this pane cannot start: {err}."),
                );
            }
        }
    }

    /// A key for `pane`; true when the pane is held and the key was Enter (start the program
    /// again) or Ctrl+D (close the pane).
    pub(super) fn ended_pane_key(&mut self, pane: PaneId, event: &KeyEvent) -> bool {
        let Some(start) = self
            .panes
            .get(&pane)
            .and_then(|p| p.start.clone())
            .filter(|start| start.ended)
        else {
            return false;
        };
        match held_key(event) {
            None => false,
            Some(true) => {
                if let Err(err) = self.replace_pane(pane, &start.again()) {
                    self.hold(pane, &format!("{} cannot start: {err}.", start.name()));
                }
                true
            }
            Some(false) => {
                self.close_pane(pane);
                true
            }
        }
    }

    /// The command of the config in `pane` ended at once: the banner says so, and the login
    /// shell starts in its place.
    fn login_shell_instead(&mut self, pane: PaneId, start: &Start, status: ExitStatus) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let output = p.session.last_output_line();
        let profile = p.profile.clone();
        let carried = self.record_and_capture_ended_command(pane, start);
        self.command_ended(
            profile.as_deref(),
            &start.command,
            &how_it_ended(status, output.as_deref()),
        );
        self.notice(
            pane,
            &format!(
                "{} ended right after it started ({}).\nThis pane runs your login shell instead.",
                start.name(),
                describe(status)
            ),
        );
        match self.replace_pane(pane, &start.login_shell()) {
            Ok(new) => {
                if let Some(text) = carried
                    && let Some(session) = self.session(new)
                {
                    session.set_carried_last_command(text);
                }
            }
            Err(err) => {
                self.hold(pane, &format!("Your login shell cannot start: {err}."));
            }
        }
    }

    /// The program of a link rule with `on_exit = "shell"` ended: start the login shell below
    /// its output.
    fn link_shell_instead(&mut self, pane: PaneId, start: &Start, status: ExitStatus) {
        let carried = self.record_and_capture_ended_command(pane, start);
        self.notice(
            pane,
            &format!("{} ended ({}).", start.name(), describe(status)),
        );
        match self.replace_pane(pane, &start.login_shell()) {
            Ok(new) => {
                if let Some(text) = carried
                    && let Some(session) = self.session(new)
                {
                    session.set_carried_last_command(text);
                }
            }
            Err(err) => {
                self.hold(pane, &format!("Your login shell cannot start: {err}."));
            }
        }
    }

    fn record_ended_command(&self, pane: PaneId, start: &Start) {
        let Some(session) = self.session(pane) else {
            return;
        };
        let header = (start.program() != Program::LoginShell).then(|| start.name());
        session.record_program_command(header);
    }

    fn record_and_capture_ended_command(&self, pane: PaneId, start: &Start) -> Option<String> {
        self.record_ended_command(pane, start);
        self.session(pane)
            .and_then(|s| s.last_command_text().ok().flatten())
    }

    /// Keep `pane` after its program ended, with `what` happened, until Enter or Ctrl+D.
    fn hold(&mut self, pane: PaneId, what: &str) {
        self.notice(
            pane,
            &format!("{what}\nPress Enter to start it again, or Ctrl+D to close this pane."),
        );
        if let Some(start) = self.panes.get_mut(&pane).and_then(|p| p.start.as_mut()) {
            start.ended = true;
        }
    }

    /// `text` under the output of `pane`; the first line marked as kukka's.
    pub(super) fn notice(&self, pane: PaneId, text: &str) {
        if let Some(session) = self.session(pane) {
            session.show_notice(&format!("[kukka] {text}"));
        }
    }

    /// A new pane that `spawn` starts, in the place of `pane`, below its contents. The
    /// window, the tab and the focus stay.
    pub(super) fn replace_pane(&mut self, pane: PaneId, spawn: &SpawnOptions) -> Result<PaneId> {
        let Some(p) = self.panes.get(&pane) else {
            return Ok(pane);
        };
        let (window, size, contents) = (p.window, p.session.pane_size(), p.session.snapshot());
        let (badge, timestamps) = (p.badge.clone(), p.timestamps);
        let link = p
            .start
            .as_ref()
            .and_then(|start| start.link)
            .filter(|_| !spawn.command.as_ref().is_some_and(Vec::is_empty));
        let start = PaneStart::below(contents.as_deref());
        let new = self.spawn_pane_with(window, size, None, spawn, start)?;
        if let Some(p) = self.panes.get_mut(&new) {
            p.badge = badge;
            p.timestamps = timestamps;
            if let Some(on) = timestamps {
                p.session.set_timestamps(on);
            }
        }
        if let Some(on_exit) = link {
            self.set_link_exit(new, on_exit);
        }
        self.refresh_badge(new);
        // Before the layout changes: the change forgets broadcast panes that left it.
        self.rename_in_broadcast(window, pane, new);
        let replaced = self.change_layout(window, |layout| {
            let tab = layout.tab_of(pane).and_then(|index| layout.tab_mut(index));
            tab.is_some_and(|tab| tab.replace_pane(pane, new))
        });
        if !replaced {
            self.rename_in_broadcast(window, new, pane);
            self.drop_pane(new);
            return Ok(pane);
        }
        if self.hovered == Some(pane) {
            self.hovered = None;
        }
        self.drop_pane(pane);
        Ok(new)
    }

    /// `to` takes the place of `from` in the broadcast group of `window` and as the source.
    fn rename_in_broadcast(&mut self, window: WindowId, from: PaneId, to: PaneId) {
        if let Some(Broadcast::Panes(panes)) =
            self.window_mut(window).and_then(|w| w.broadcast.as_mut())
        {
            for pane in panes.iter_mut().filter(|pane| **pane == from) {
                *pane = to;
            }
        }
        if self.broadcast_source == Some(from) {
            self.broadcast_source = Some(to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXITED: ExitStatus = ExitStatus {
        code: Some(127),
        signal: None,
    };
    const SUCCESS: ExitStatus = ExitStatus {
        code: Some(0),
        signal: None,
    };

    fn secs(s: f32) -> Option<Duration> {
        Some(Duration::from_secs_f32(s))
    }

    #[test]
    fn a_program_without_input_that_ends_within_the_limit_ended_at_once() {
        assert!(ended_at_once(secs(0.05), false, QUICK_EXIT));
        assert!(ended_at_once(secs(2.9), false, QUICK_EXIT));
    }

    #[test]
    fn a_program_that_ran_longer_or_got_input_did_not_end_at_once() {
        assert!(!ended_at_once(secs(3.0), false, QUICK_EXIT));
        assert!(!ended_at_once(secs(600.0), false, QUICK_EXIT));
        assert!(!ended_at_once(secs(0.5), true, QUICK_EXIT));
        assert!(!ended_at_once(None, false, QUICK_EXIT));
    }

    #[test]
    fn a_command_of_the_config_that_ends_at_once_gives_way_to_the_login_shell() {
        for status in [SUCCESS, EXITED] {
            for close_on_exit in [true, false] {
                assert_eq!(
                    outcome(Program::Config, true, status, close_on_exit),
                    Outcome::LoginShell
                );
            }
        }
    }

    #[test]
    fn a_login_shell_that_ends_at_once_stays() {
        for status in [SUCCESS, EXITED] {
            assert_eq!(
                outcome(Program::LoginShell, true, status, true),
                Outcome::Stay
            );
        }
    }

    #[test]
    fn a_normal_end_closes_as_close_on_exit_says() {
        for program in [
            Program::Config,
            Program::LoginShell,
            Program::Link(LinkExit::Close),
            Program::Given,
        ] {
            for status in [SUCCESS, EXITED] {
                assert_eq!(outcome(program, false, status, true), Outcome::Close);
                assert_eq!(outcome(program, false, status, false), Outcome::Stay);
            }
        }
    }

    #[test]
    fn a_given_command_that_ends_at_once_closes_as_before() {
        for status in [SUCCESS, EXITED] {
            assert_eq!(outcome(Program::Given, true, status, true), Outcome::Close);
            assert_eq!(outcome(Program::Given, true, status, false), Outcome::Stay);
        }
    }

    #[test]
    fn a_program_of_a_link_that_ends_at_once_stays_only_after_an_error() {
        let killed = ExitStatus {
            code: None,
            signal: Some(9),
        };
        for status in [EXITED, killed] {
            assert_eq!(
                outcome(Program::Link(LinkExit::Close), true, status, true),
                Outcome::Stay
            );
        }
        assert_eq!(
            outcome(Program::Link(LinkExit::Close), true, SUCCESS, true),
            Outcome::Close
        );
        assert_eq!(
            outcome(Program::Link(LinkExit::Close), true, SUCCESS, false),
            Outcome::Stay
        );
    }

    #[test]
    fn a_program_of_a_link_with_stay_or_shell_follows_its_on_exit() {
        for at_once in [true, false] {
            for close_on_exit in [true, false] {
                for status in [SUCCESS, EXITED] {
                    assert_eq!(
                        outcome(
                            Program::Link(LinkExit::Stay),
                            at_once,
                            status,
                            close_on_exit
                        ),
                        Outcome::Stay
                    );
                    assert_eq!(
                        outcome(
                            Program::Link(LinkExit::Shell),
                            at_once,
                            status,
                            close_on_exit
                        ),
                        Outcome::LinkShell
                    );
                }
            }
        }
    }

    #[test]
    fn what_runs_follows_the_command_and_the_options() {
        let start = |command: &[&str], given: Option<&[&str]>| Start {
            spawn: SpawnOptions {
                command: given.map(|g| g.iter().map(|s| (*s).to_owned()).collect()),
                ..SpawnOptions::default()
            },
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            link: None,
            ended: false,
            resumed: None,
        };

        assert_eq!(start(&["zsh"], None).program(), Program::Config);
        assert_eq!(start(&[], None).program(), Program::LoginShell);
        assert_eq!(start(&[], Some(&[])).program(), Program::LoginShell);
        assert_eq!(start(&["vim"], Some(&["vim"])).program(), Program::Given);
        let link = Start {
            link: Some(LinkExit::Close),
            ..start(&["vim"], Some(&["vim"]))
        };
        assert_eq!(link.program(), Program::Link(LinkExit::Close));
        assert_eq!(link.again().command, Some(vec!["vim".to_owned()]));
        assert_eq!(start(&["zsh"], None).again().command, None);
        assert_eq!(
            start(&[], Some(&[])).again().command,
            Some(Vec::new()),
            "a login shell in the place of a command starts as the login shell again"
        );
    }

    #[test]
    fn enter_starts_again_and_ctrl_d_closes() {
        let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
        let ctrl_d = KeyEvent::text(KeyCode::KeyD, Mods::CTRL, "d");
        let release = KeyEvent {
            action: KeyAction::Release,
            ..enter.clone()
        };

        assert_eq!(held_key(&enter), Some(true));
        assert_eq!(
            held_key(&KeyEvent::press(KeyCode::NumpadEnter, Mods::empty())),
            Some(true)
        );
        assert_eq!(held_key(&ctrl_d), Some(false));
        assert_eq!(held_key(&release), None);
        assert_eq!(
            held_key(&KeyEvent::text(KeyCode::KeyD, Mods::empty(), "d")),
            None
        );
        assert_eq!(
            held_key(&KeyEvent::press(KeyCode::Enter, Mods::SHIFT)),
            None
        );
    }

    #[test]
    fn the_command_reads_as_typed_with_quotes_around_spaces() {
        let command = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

        assert_eq!(
            display_command(&command(&["/home/u/.linuxbrew/bin/zsh", "echo toinen"])),
            r#"/home/u/.linuxbrew/bin/zsh "echo toinen""#
        );
        assert_eq!(display_command(&command(&["zsh", "-l"])), "zsh -l");
        assert_eq!(display_command(&command(&["sh", ""])), r#"sh """#);
        // What would not show as itself is escaped; a Windows path stays readable.
        assert_eq!(
            display_command(&command(&["vim", "a\u{202e}txt.exe", "C:\\x"])),
            r#"vim "a\u{202e}txt.exe" C:\x"#
        );
    }

    /// The time is not measured here: a limit of zero makes every end a late one.
    #[cfg(unix)]
    #[test]
    fn a_program_that_ends_after_the_limit_without_input_closes_as_before() {
        use std::sync::{Arc, mpsc};
        use std::time::Instant;

        let (wake, woken) = mpsc::channel();
        let mut config = crate::Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "exit 0".into()];
        let notifier = Arc::new(move |_: super::super::Notify| {
            let _ = wake.send(());
        });
        let (mut ws, _) = Workspace::new(config, notifier);
        ws.quick_exit = Duration::ZERO;
        ws.open_window(None).unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        while !ws.windows().is_empty() {
            ws.poll_events();
            assert!(Instant::now() < deadline, "the window stays open");
            let _ = woken.recv_timeout(Duration::from_millis(100));
        }
    }

    #[test]
    fn the_banner_tells_the_status_and_the_last_output() {
        assert_eq!(
            how_it_ended(EXITED, Some("zsh: can't open input file: echo toinen")),
            "ended right after it started (exit status 127, last output \
             `zsh: can't open input file: echo toinen`)"
        );
        let killed = ExitStatus {
            code: None,
            signal: Some(9),
        };
        assert_eq!(
            how_it_ended(killed, None),
            "ended right after it started (signal 9)"
        );
        let long = "x".repeat(500);
        assert!(how_it_ended(EXITED, Some(&long)).len() < 200);
    }
}
