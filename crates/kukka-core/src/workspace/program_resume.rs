//! A program that comes back in its pane at launch (OSC 7577, ADR 0023).
//!
//! A pane saves the record of one program that told how to start it again
//! ([`crate::resume`]), and the command that the pane started with. At the next launch,
//! when the program does not run on in the daemon, the pane starts it again through that
//! command ([`crate::resume::resume_command`]): at once when `restore.programs` trusts
//! it, else after a line in the pane, where Enter starts it and another key a shell. The
//! waiting pane has no process; its keys come here.

use std::path::Path;

use kukka_vt::{KeyAction, KeyCode, KeyEvent};

use super::ended::display_command;
use super::{PaneId, PaneStart, Result, SpawnOptions, WindowId, Workspace};
use crate::config::{RestoreConfig, ResumePrograms};
use crate::resume::{ResumeRecord, resume_command};
use kukka_vt::GridSize;

/// A pane that waits for the user to choose: its program again, or its usual shell.
#[derive(Clone, Debug)]
pub(super) struct Waiting {
    record: ResumeRecord,
    /// The command the pane started with before ([`launch_command`]).
    launch: Vec<String>,
    /// What the pane starts without the program.
    usual: SpawnOptions,
}

/// How a saved program comes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// Show the line and wait for a key.
    Ask,
    /// Start it at once.
    Start,
}

/// Whether the program of `record` comes back, and how; the reason when not.
fn decide(
    record: &ResumeRecord,
    restore: &RestoreConfig,
    user: &str,
    elevated: bool,
) -> std::result::Result<Choice, &'static str> {
    if restore.programs == ResumePrograms::Off {
        return Err("restore.programs is off");
    }
    if elevated {
        return Err("kukka runs as root or elevated");
    }
    if record.user != user {
        return Err("another user saved it");
    }
    if record.cwd.as_deref().is_some_and(|cwd| !cwd.is_dir()) {
        return Err("the directory that it reported is gone");
    }
    // Text equality: a name without `/` never matches a path, and the reverse.
    let trusted = restore.programs == ResumePrograms::Trusted
        && (restore.trusted_programs.iter()).any(|name| record.argv.first() == Some(name));
    Ok(if trusted { Choice::Start } else { Choice::Ask })
}

/// The command a pane started with, as a resumed program needs it: the given command, or
/// for the login shell (empty) the user's shell, with `-l` on Unix (it is a login shell
/// there).
pub(super) fn launch_command(command: &[String]) -> Vec<String> {
    if !command.is_empty() {
        return command.to_vec();
    }
    let shell = kukka_pty::default_shell_program()
        .to_string_lossy()
        .into_owned();
    if cfg!(unix) {
        vec![shell, "-l".to_owned()]
    } else {
        vec![shell]
    }
}

/// What starts the program of `record` through `launch`, in the directory of the report,
/// else in the one its owner had, else where `usual` starts.
fn resumed_spawn(record: &ResumeRecord, launch: &[String], usual: &SpawnOptions) -> SpawnOptions {
    let owner_cwd = record.owner_cwd.clone().filter(|cwd| cwd.is_dir());
    SpawnOptions {
        cwd: record
            .cwd
            .clone()
            .or(owner_cwd)
            .or_else(|| usual.cwd.clone()),
        command: Some(resume_command(launch, &record.argv)),
        profile: usual.profile.clone(),
    }
}

impl Workspace {
    /// Restore a pane whose saved program (`record`) does not run on: it comes back as
    /// `restore.programs` says, else `usual` starts. Both below `snapshot`.
    pub(super) fn restore_program(
        &mut self,
        window: WindowId,
        size: GridSize,
        usual: &SpawnOptions,
        snapshot: Option<&[u8]>,
        record: ResumeRecord,
        launch: Vec<String>,
    ) -> Result<PaneId> {
        let user = kukka_pty::user_id();
        let choice = decide(&record, &self.config.restore, &user, kukka_pty::elevated());
        let name = record.argv.first().cloned().unwrap_or_default();
        let start = PaneStart::below(snapshot);
        match choice {
            Err(reason) => {
                log::info!("{name} does not start again: {reason}");
                self.spawn_pane_with(window, size, None, usual, start)
            }
            Ok(Choice::Start) => {
                let spawn = resumed_spawn(&record, &launch, usual);
                match self.spawn_pane_with(window, size, None, &spawn, start) {
                    Ok(pane) => {
                        self.resumed(pane, usual.clone(), launch, record);
                        Ok(pane)
                    }
                    Err(err) => {
                        log::warn!("{name} cannot start again: {err}");
                        self.spawn_pane_with(window, size, None, usual, start)
                    }
                }
            }
            Ok(Choice::Ask) => {
                let idle = PaneStart::Idle(snapshot);
                let pane = self.spawn_pane_with(window, size, None, usual, idle)?;
                self.notice(
                    pane,
                    &format!(
                        "{} was open here.\nPress Enter to start it again, or another key for a shell.",
                        display_command(&record.argv)
                    ),
                );
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.launch.clone_from(&launch);
                    p.waiting = Some(Waiting {
                        record,
                        launch,
                        usual: usual.clone(),
                    });
                }
                Ok(pane)
            }
        }
    }

    /// A key for `pane`; true when the pane waits ([`Workspace::restore_program`]): Enter
    /// starts the program again, another key the usual shell, a repeat or a release
    /// nothing. Neither gets the key.
    pub(super) fn waiting_pane_key(&mut self, pane: PaneId, event: &KeyEvent) -> bool {
        let Some(p) = self.panes.get_mut(&pane) else {
            return false;
        };
        if p.waiting.is_none() {
            return false;
        }
        // A fresh press only: a held Enter does not start the program.
        if event.action != KeyAction::Press || event.code.is_modifier() || event.composing {
            return true;
        }
        let Some(waiting) = p.waiting.take() else {
            return true;
        };
        let enter = matches!(event.code, KeyCode::Enter | KeyCode::NumpadEnter)
            && event.mods.binding_mods().is_empty();
        let started = if enter {
            let spawn = resumed_spawn(&waiting.record, &waiting.launch, &waiting.usual);
            match self.replace_pane(pane, &spawn) {
                Ok(new) => {
                    let Waiting {
                        record,
                        launch,
                        usual,
                    } = waiting;
                    self.resumed(new, usual, launch, record);
                    return true;
                }
                Err(err) => {
                    let name = display_command(&waiting.record.argv);
                    self.notice(pane, &format!("{name} cannot start: {err}."));
                    false
                }
            }
        } else {
            false
        };
        if !started && let Err(err) = self.replace_pane(pane, &waiting.usual) {
            self.notice(
                pane,
                &format!("The shell of this pane cannot start: {err}."),
            );
        }
        true
    }

    /// `pane` runs the program of `record` again: `usual` starts when it ends, and the
    /// pane keeps `launch` for the next resume. The record belongs to the new process
    /// until it reports, sends `clear` or ends.
    fn resumed(
        &mut self,
        pane: PaneId,
        usual: SpawnOptions,
        launch: Vec<String>,
        record: ResumeRecord,
    ) {
        let argv = record.argv.clone();
        if let Some(p) = self.panes.get_mut(&pane) {
            p.launch = launch;
            p.session.adopt_started_record(record);
        }
        self.mark_resumed(pane, usual, &argv);
    }

    /// What `pane` saves for program resume: the command it started with, also without a
    /// record (a program left running in the daemon reports after the next launch), and
    /// the record of its program; nothing when `restore.programs` is off.
    pub(super) fn saved_program(&self, pane: PaneId) -> (Vec<String>, Option<Box<ResumeRecord>>) {
        let Some(p) = self.panes.get(&pane) else {
            return (Vec::new(), None);
        };
        if self.config.restore.programs == ResumePrograms::Off {
            return (Vec::new(), None);
        }
        let record = match &p.waiting {
            Some(waiting) => Some(waiting.record.clone()),
            None => p.session.resume_record(),
        };
        (launch_command(&p.launch), record.map(Box::new))
    }

    /// The directory where a waiting pane would start its shell.
    pub(super) fn waiting_cwd(&self, pane: PaneId) -> Option<&Path> {
        let waiting = self.panes.get(&pane)?.waiting.as_ref()?;
        waiting.usual.cwd.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn record(argv: &[&str]) -> ResumeRecord {
        toml::from_str(&format!(
            "argv = {argv:?}\nuser = {:?}\npid = 7\ntime = 1\n",
            kukka_pty::user_id()
        ))
        .unwrap()
    }

    fn restore(programs: ResumePrograms, trusted: &[&str]) -> RestoreConfig {
        RestoreConfig {
            programs,
            trusted_programs: trusted.iter().map(|name| (*name).to_owned()).collect(),
            ..RestoreConfig::default()
        }
    }

    #[test]
    fn a_program_comes_back_as_the_settings_say() {
        let user = kukka_pty::user_id();
        let nvim = record(&["nvim", "notes.md"]);
        let ask = restore(ResumePrograms::Ask, &["nvim"]);
        assert_eq!(decide(&nvim, &ask, &user, false), Ok(Choice::Ask));
        let trusted = restore(ResumePrograms::Trusted, &["nvim"]);
        assert_eq!(decide(&nvim, &trusted, &user, false), Ok(Choice::Start));
        // A name never matches a path, nor a path a name.
        let path = record(&["/usr/bin/nvim"]);
        assert_eq!(decide(&path, &trusted, &user, false), Ok(Choice::Ask));
        let by_path = restore(ResumePrograms::Trusted, &["/usr/bin/nvim"]);
        assert_eq!(decide(&nvim, &by_path, &user, false), Ok(Choice::Ask));
        assert_eq!(decide(&path, &by_path, &user, false), Ok(Choice::Start));
        let off = restore(ResumePrograms::Off, &["nvim"]);
        assert!(decide(&nvim, &off, &user, false).is_err());
    }

    #[test]
    fn another_user_root_and_a_gone_directory_refuse() {
        let user = kukka_pty::user_id();
        let ask = restore(ResumePrograms::Ask, &[]);
        let nvim = record(&["nvim"]);
        assert!(decide(&nvim, &ask, "someone-else", false).is_err());
        assert!(decide(&nvim, &ask, &user, true).is_err());
        let mut gone = nvim.clone();
        gone.cwd = Some(PathBuf::from("/no/such/kukka/dir"));
        assert!(decide(&gone, &ask, &user, false).is_err());
        let mut here = nvim;
        here.cwd = Some(std::env::temp_dir());
        assert_eq!(decide(&here, &ask, &user, false), Ok(Choice::Ask));
    }

    #[test]
    fn the_program_starts_where_it_reported_else_where_its_owner_was() {
        let usual = SpawnOptions {
            cwd: Some(PathBuf::from("/usual")),
            command: None,
            profile: Some("work".into()),
        };
        let launch = ["/bin/bash".to_owned()];
        let mut nvim = record(&["nvim"]);
        assert_eq!(resumed_spawn(&nvim, &launch, &usual).cwd, usual.cwd);
        nvim.owner_cwd = Some(std::env::temp_dir());
        assert_eq!(
            resumed_spawn(&nvim, &launch, &usual).cwd,
            Some(std::env::temp_dir())
        );
        nvim.cwd = Some(PathBuf::from("/reported"));
        let spawn = resumed_spawn(&nvim, &launch, &usual);
        assert_eq!(spawn.cwd, Some(PathBuf::from("/reported")));
        assert_eq!(spawn.profile.as_deref(), Some("work"));
        assert_eq!(
            spawn.command.unwrap(),
            ["/bin/bash", "-i", "-c", r#"exec "$@""#, "bash", "nvim"]
        );
    }
}
