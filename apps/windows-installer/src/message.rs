//! What a user reads when an install fails: what happened, what is installed now, and how to
//! correct it. The dialog, the log and `just windows install` show the same text
//! (docs/windows.md#packaging).

use std::fmt;

/// Windows: the operation needs a file or a folder that another program uses.
pub const ERROR_ACCESS_DENIED: i32 = 5;
pub const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_HANDLE_DISK_FULL: i32 = 39;
const ERROR_DISK_FULL: i32 = 112;

/// What failed, and how to correct it. As an error it is only what failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub what: String,
    pub fix: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.what)
    }
}

impl std::error::Error for Problem {}

impl Problem {
    /// Any failure without a text of its own. `code`: the Windows error code, if there is one.
    pub fn other(what: String, code: Option<i32>) -> Self {
        let fix = match code {
            Some(ERROR_SHARING_VIOLATION) => {
                "To correct it: close the program that uses this file, then install again. If you \
                 do not know the program, restart Windows first."
            }
            Some(ERROR_HANDLE_DISK_FULL | ERROR_DISK_FULL) => {
                "To correct it: make free space on this drive, then install again."
            }
            _ => {
                "To correct it: correct the problem above, then install again. If you do not know \
                 the cause, restart Windows first."
            }
        };
        Self {
            what,
            fix: fix.into(),
        }
    }

    /// Windows refused to rename `folder` with the error `code`. `programs`: the ones that have
    /// a file in it open, as far as Windows tells. `None`: the code has another cause.
    ///
    /// Measured on Windows 11: 32 when a program has the folder itself as its working
    /// directory, 5 when it has a file in the folder open or works in a subfolder. The
    /// Restart Manager names the programs with an open file, but not those that only work in
    /// the folder.
    pub fn blocked(folder: &str, code: i32, programs: &[String]) -> Option<Self> {
        let names = programs.join(", ");
        let (cause, fix) = match code {
            ERROR_SHARING_VIOLATION => (
                "A program has this folder as its working directory. Windows does not tell which \
                 program."
                    .into(),
                "To correct it: close the terminals and programs that are in this folder, or \
                 change their directory. If you started pytty from this folder, quit pytty too. \
                 Then install again."
                    .into(),
            ),
            ERROR_ACCESS_DENIED if programs.is_empty() => (
                "A program has a file or a subfolder in it open. Windows does not tell which \
                 program."
                    .into(),
                "To correct it: close the terminals, editors and File Explorer windows that use \
                 a file or a subfolder of this folder. Then install again."
                    .into(),
            ),
            ERROR_ACCESS_DENIED => (
                format!("These programs have a file in it open: {names}."),
                format!("To correct it: close {names}. Then install again."),
            ),
            _ => return None,
        };
        Some(Self {
            what: format!(
                "Setup cannot rename the folder {folder} (Windows error {code}). {cause}"
            ),
            fix,
        })
    }
}

/// What is installed after a failed install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// There was no pytty, and there is none now.
    NotInstalled,
    /// Everything is as before.
    OldWorks,
    /// The old files are back, but these other parts are not.
    OldWithout { problems: Vec<String> },
    /// The install folder is missing. The old version is in `backup`.
    OldAside { folder: String, backup: String },
    /// The new version is in the install folder, without its registration.
    NewUnregistered { folder: String, backup: String },
}

pub fn failure(problem: &Problem, state: &State) -> String {
    let Problem { what, fix } = problem;
    match state {
        State::NotInstalled => {
            format!("{what}\n\npytty is not installed. Setup changed nothing.\n\n{fix}")
        }
        State::OldWorks => format!(
            "{what}\n\nThe old version of pytty is still installed and works. Setup changed \
             nothing.\n\n{fix}"
        ),
        State::OldWithout { problems } => format!(
            "{what}\n\nThe old version of pytty is still installed, but setup could not put back \
             {}.\n\n{fix} The next install repairs this.",
            problems.join(", ")
        ),
        State::OldAside { folder, backup } => format!(
            "{what}\n\nSetup could not put the old version of pytty back, so the Start menu and \
             the pytty command do not find it. The old version is complete in {backup}.\n\n\
             To correct it: close the programs that use {backup}, then install again. Setup puts \
             the old version back first. If this also fails, rename {backup} to {folder}. Your \
             settings in pytty did not change."
        ),
        State::NewUnregistered { folder, backup } => format!(
            "{what}\n\nSetup could not put the old version of pytty back. The files of the new \
             version are in {folder}, but the install is not complete. The old version is in \
             {backup}.\n\n\
             To correct it: close the programs that use {folder}, then install again. This \
             completes the install. Your settings in pytty did not change."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Programs\pytty";
    const OLD: &str = r"C:\Programs\pytty.pytty-setup-old-1";

    fn blocked(code: i32, programs: &[&str]) -> Problem {
        let programs: Vec<String> = programs.iter().map(|name| name.to_string()).collect();
        Problem::blocked(DIR, code, &programs).expect("a code of a blocked rename")
    }

    #[test]
    fn a_blocked_rename_names_the_folder_and_the_correction() {
        for (code, programs, cause, fix) in [
            (32, &[][..], "working directory", "change their directory"),
            (5, &[], "a file or a subfolder", "File Explorer"),
            (5, &["Notepad"], "open: Notepad.", "close Notepad. Then"),
            (
                5,
                &["a.exe", "b.exe"],
                "open: a.exe, b.exe.",
                "close a.exe, b.exe. Then",
            ),
        ] {
            let text = failure(&blocked(code, programs), &State::OldWorks);
            for part in [
                DIR,
                &format!("Windows error {code}"),
                cause,
                fix,
                "To correct it: ",
                "install again",
                "The old version of pytty is still installed and works",
            ] {
                assert!(text.contains(part), "no {part:?} in {text}");
            }
            assert_eq!(
                text.contains("does not tell which program"),
                programs.is_empty(),
                "{text}"
            );
        }
        assert_eq!(Problem::blocked(DIR, 112, &[]), None);
    }

    #[test]
    fn other_failures_have_a_correction_too() {
        for (code, fix) in [
            (Some(32), "close the program that uses this file"),
            (Some(112), "free space"),
            (Some(5), "correct the problem above"),
            (None, "correct the problem above"),
        ] {
            let text = failure(
                &Problem::other("cannot write X.".into(), code),
                &State::OldWorks,
            );
            assert!(text.starts_with("cannot write X.\n\n"), "{text}");
            assert!(
                text.contains(fix) && text.contains("install again"),
                "{text}"
            );
        }
    }

    #[test]
    fn each_state_says_what_is_installed_and_what_to_do() {
        let (folder, backup) = (DIR.to_string(), OLD.to_string());
        for (state, parts) in [
            (State::NotInstalled, &["pytty is not installed"][..]),
            (
                State::OldWithout {
                    problems: vec!["the shortcut".into()],
                },
                &["still installed", "the shortcut", "repairs"],
            ),
            (
                State::OldAside {
                    folder: folder.clone(),
                    backup: backup.clone(),
                },
                &["complete in", OLD, "puts the old version back", "rename"],
            ),
            (
                State::NewUnregistered { folder, backup },
                &["new version are in", DIR, OLD, "completes the install"],
            ),
        ] {
            let text = failure(&blocked(5, &[]), &state);
            for part in parts.iter().chain(&["To correct it: ", "install again"]) {
                assert!(text.contains(part), "no {part:?} in {text}");
            }
            assert_eq!(text.matches("To correct it: ").count(), 1, "{text}");
            assert!(!text.contains("  "), "{text}");
            assert!(!text.contains([';', '\u{2013}', '\u{2014}']), "{text}");
        }
    }
}
