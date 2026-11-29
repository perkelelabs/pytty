//! The commands of the config (`terminal.command`, the profiles' `command`), checked on a
//! worker thread after each config change, and the commands that did not start or that
//! ended right after they started: lines for the config problem banner. A pane whose
//! command cannot start runs the login shell instead ([`Workspace::spawn_pane`]), so a bad
//! command never keeps a window from opening; one that ends at once is replaced by the login
//! shell (`super::ended`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use parking_lot::Mutex;

use super::{Notify, Workspace, WorkspaceEvent};
use crate::config::{ConfigDiagnostic, ProgramError};

const FALLBACK: &str = "panes start your login shell instead";

/// See the module docs.
#[derive(Default)]
pub(super) struct CommandProblems {
    /// Counts the checks; the result of an older check is dropped.
    generation: u64,
    /// What the newest check that finished found.
    checked: Vec<Problem>,
    /// Commands that did not start since the config changed.
    failed: Vec<Problem>,
    /// Where the worker thread puts its result.
    finished: Arc<Mutex<Option<Checked>>>,
    /// The warnings of the last `ConfigReloaded`.
    reported: Vec<ConfigDiagnostic>,
}

#[derive(Clone, Debug, PartialEq)]
struct Problem {
    keys: Vec<String>,
    program: String,
    /// The whole command, for a problem that its arguments can cause: it stays only while
    /// the config has the same command.
    argv: Option<Vec<String>>,
    message: String,
}

impl Problem {
    fn same_command(&self, other: &Self) -> bool {
        self.keys == other.keys && self.program == other.program
    }
}

/// The result of a check.
struct Checked {
    generation: u64,
    found: Vec<Problem>,
}

fn message(program: &str, error: &ProgramError) -> String {
    match error {
        // It can start, from some directories.
        ProgramError::Relative => format!("program `{program}` {error}"),
        _ => format!("program `{program}` {error}; {FALLBACK}"),
    }
}

impl Workspace {
    /// Check the commands of the config on a worker thread; `poll_events` takes the result.
    /// Problems of commands that the config still has stay until then.
    pub(super) fn check_commands(&mut self) {
        let commands = self.config.configured_commands();
        let problems = &mut self.command_problems;
        problems.generation += 1;
        let still_set = |problem: &Problem| {
            commands.iter().any(|c| {
                c.keys == problem.keys
                    && c.program == problem.program
                    && problem.argv.as_ref().is_none_or(|argv| *argv == c.argv)
            })
        };
        problems.checked.retain(still_set);
        problems.failed.retain(still_set);
        if commands.is_empty() {
            return;
        }
        let generation = problems.generation;
        let finished = problems.finished.clone();
        let notifier = self.notifier.clone();
        let pending = self.notify_pending.clone();
        let check = move || {
            let found = commands
                .into_iter()
                .filter_map(|command| {
                    // A check that did not run tells nothing about the program.
                    let error = command
                        .problem()
                        .filter(|error| !matches!(error, ProgramError::Unchecked(_)))?;
                    Some(Problem {
                        message: message(&command.program, &error),
                        keys: command.keys,
                        program: command.program,
                        argv: None,
                    })
                })
                .collect();
            *finished.lock() = Some(Checked { generation, found });
            if !pending.swap(true, Ordering::AcqRel) {
                notifier(Notify::Workspace);
            }
        };
        // Without the thread, a command that cannot start is still reported when it fails.
        let _ = std::thread::Builder::new()
            .name("kukka-command-check".into())
            .spawn(check);
    }

    /// Take the result of the check, and report it when it changes the warnings.
    pub(super) fn take_command_check(&mut self) {
        let finished = self.command_problems.finished.lock().take();
        let generation = self.command_problems.generation;
        if let Some(checked) = finished.filter(|c| c.generation == generation) {
            self.command_problems.checked = checked.found;
            self.report_config_warnings();
        }
    }

    /// The pane of `profile` could not start `program`: it runs the login shell instead.
    pub(super) fn command_failed(
        &mut self,
        profile: Option<&str>,
        program: &str,
        err: &std::io::Error,
    ) {
        let message = match err.get_ref().and_then(|e| e.downcast_ref::<ProgramError>()) {
            Some(error) => message(program, error),
            None => format!("program `{program}` cannot start: {err}; {FALLBACK}"),
        };
        let problem = Problem {
            keys: self.config.command_keys(profile),
            program: program.to_owned(),
            argv: None,
            message,
        };
        self.add_failed(problem);
    }

    /// The `command` of the config for `profile` started and `ended` (how and when, for
    /// example "ended right after it started (exit status 127)"): its pane runs the login
    /// shell instead. The line goes when the config has another command; nothing when it
    /// has another one already (a reload while the program ran).
    pub(super) fn command_ended(&mut self, profile: Option<&str>, command: &[String], ended: &str) {
        let size = kukka_vt::GridSize::new(1, 1);
        let configured = self.config.session_config(profile, self.appearance, size);
        let Some(program) = command.first().filter(|_| configured.command == command) else {
            return;
        };
        let problem = Problem {
            keys: self.config.command_keys(profile),
            program: program.clone(),
            argv: Some(command.to_vec()),
            message: format!(
                "command `{}` {ended}; {FALLBACK}",
                super::ended::display_command(command)
            ),
        };
        self.add_failed(problem);
    }

    /// The `command` of the config for `profile` ran for a while: the line of an earlier
    /// start that ended at once goes.
    pub(super) fn command_worked(&mut self, profile: Option<&str>, command: &[String]) {
        let keys = self.config.command_keys(profile);
        let failed = &mut self.command_problems.failed;
        let before = failed.len();
        failed.retain(|p| p.keys != keys || p.argv.as_deref() != Some(command));
        if failed.len() != before {
            self.report_config_warnings();
        }
    }

    fn add_failed(&mut self, problem: Problem) {
        let failed = &mut self.command_problems.failed;
        failed.retain(|p| !p.same_command(&problem));
        failed.push(problem);
        self.report_config_warnings();
    }

    /// Why the last load of the file failed (until a load succeeds), the config's warnings,
    /// the problems of its commands, one line for each command, and why there is no hot
    /// reload.
    pub(super) fn config_warnings(&self) -> Vec<ConfigDiagnostic> {
        let mut warnings: Vec<ConfigDiagnostic> = self.config_failure.iter().cloned().collect();
        warnings.extend(self.config.diagnostics(self.platform));
        let problems = &self.command_problems;
        let failed = problems
            .failed
            .iter()
            .filter(|f| !problems.checked.iter().any(|c| c.same_command(f)));
        for problem in problems.checked.iter().chain(failed) {
            let diagnostic = self
                .config
                .command_diagnostic(&problem.keys, &problem.message);
            if !warnings.contains(&diagnostic) {
                warnings.push(diagnostic);
            }
        }
        warnings.extend(self.watch_failure.clone());
        warnings
    }

    /// `ConfigReloaded` with `warnings`.
    pub(super) fn push_config_warnings(&mut self, warnings: Vec<ConfigDiagnostic>) {
        self.command_problems.reported = warnings.clone();
        self.push(WorkspaceEvent::ConfigReloaded { warnings });
    }

    /// The warnings of the last `ConfigReloaded` (the config problem banner), for a settings
    /// window that shows the problem of an option at its row ([`ConfigDiagnostic::key`]).
    pub fn config_warnings_shown(&self) -> &[ConfigDiagnostic] {
        &self.command_problems.reported
    }

    /// Remember `warnings` as the ones that the frontend shows.
    pub(super) fn set_reported_warnings(&mut self, warnings: &[ConfigDiagnostic]) {
        self.command_problems.reported = warnings.to_vec();
    }

    /// `ConfigReloaded` again when the warnings changed without a reload.
    fn report_config_warnings(&mut self) {
        let warnings = self.config_warnings();
        if warnings != self.command_problems.reported {
            self.push_config_warnings(warnings);
        }
    }
}
