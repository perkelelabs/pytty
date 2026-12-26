//! The program that starts the command of a new pane: where the pane finds it, and the
//! commands of the config, which the workspace checks for the config problem banner.

use std::path::PathBuf;

pub use pytty_pty::ProgramError;
use pytty_vt::GridSize;

use super::{Appearance, Config, ConfigDiagnostic, expand_home};
use crate::session::pty_command;
use crate::shell_quote::quote_posix;

/// List options whose first item is a program. Settings windows check it with
/// [`Config::find_program`] before they write the list; the arguments are not checked.
pub const COMMAND_OPTIONS: &[&str] = &["terminal.command"];

/// `words` as one line that [`words_of_line`] splits into the same words: a word with a
/// character that is not plain is in single quotes.
pub(super) fn line_of_words<'a>(words: impl Iterator<Item = &'a str>) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./:@%+=,~".contains(c);
    let quoted = words.map(|word| {
        if !word.is_empty() && word.chars().all(plain) {
            word.to_owned()
        } else {
            quote_posix(word)
        }
    });
    quoted.collect::<Vec<_>>().join(" ")
}

/// The words of a command line, with the quotes and backslashes of a POSIX shell and no other
/// syntax. `None` when a quote does not end.
pub(super) fn words_of_line(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            words.extend(word.take());
            continue;
        }
        let word = word.get_or_insert_default();
        match c {
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    c => word.push(c),
                }
            },
            '"' => loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => match chars.next()? {
                        c @ ('"' | '\\' | '$' | '`') => word.push(c),
                        c => word.extend(['\\', c]),
                    },
                    c => word.push(c),
                }
            },
            '\\' => word.push(chars.next()?),
            c => word.push(c),
        }
    }
    words.extend(word);
    Some(words)
}

/// A program typed together with its arguments (`zsh -l`), as separate items: the words
/// between the spaces. `None` for one word, and for text with quotes or backslashes, where
/// the words would be a guess.
pub fn split_command_line(text: &str) -> Option<Vec<String>> {
    if text.contains(['"', '\'', '\\']) {
        return None;
    }
    let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    (words.len() > 1).then_some(words)
}

/// The command that new panes of a profile start, and the entry that sets it.
#[derive(Clone, Debug)]
pub(crate) struct ConfiguredCommand {
    /// `["terminal", "command"]` or `["profiles", <name>, "command"]`.
    pub keys: Vec<String>,
    /// The first item, as the config has it.
    pub program: String,
    /// All items, as the config has them.
    pub argv: Vec<String>,
    command: pytty_pty::Command,
}

impl ConfiguredCommand {
    /// Why the program cannot start; `None` when it is found. Blocks like
    /// [`Config::find_program`].
    pub fn problem(&self) -> Option<ProgramError> {
        find(&self.program, &self.command).err()
    }
}

impl Config {
    /// Where a new pane of `profile` (`None`: the default profile) finds `program`, the
    /// first item of its command. A `~` that starts it is the home directory; a name without
    /// a directory part is looked up in the `PATH` that the pane gets (`terminal.env` and the
    /// profile's `env` can set it; on Windows pytty's own `PATH`, as `CreateProcessW` looks).
    /// Inside a Flatpak sandbox the host answers, because panes run there. A relative path
    /// with a directory part is an error: new tabs start in the directory of the current
    /// pane, so the program would not always be found.
    ///
    /// Blocks on the file system, and in the Flatpak on the host agent: call it on a worker
    /// thread with a clone of the config, never on the UI thread.
    pub fn find_program(
        &self,
        profile: Option<&str>,
        program: &str,
    ) -> Result<PathBuf, ProgramError> {
        let mut session = self.session_config(profile, Appearance::Dark, GridSize::new(1, 1));
        session.command = vec![program.to_owned()];
        find(program, &pty_command(&session))
    }

    /// The commands that new panes start: one without a profile (the default profile) and
    /// one for each profile. Login shells are left out.
    pub(crate) fn configured_commands(&self) -> Vec<ConfiguredCommand> {
        let profiles =
            std::iter::once(None).chain(self.profiles.keys().map(|name| Some(name.as_str())));
        profiles
            .filter_map(|profile| {
                let session = self.session_config(profile, Appearance::Dark, GridSize::new(1, 1));
                Some(ConfiguredCommand {
                    keys: self.command_keys(profile),
                    program: session.command.first()?.clone(),
                    argv: session.command.clone(),
                    command: pty_command(&session),
                })
            })
            .collect()
    }

    /// The entry that sets the command of new panes of `profile`.
    pub(crate) fn command_keys(&self, profile: Option<&str>) -> Vec<String> {
        match self.profile_entry(profile) {
            Some((name, p)) if p.command.is_some() => {
                vec!["profiles".into(), name.into(), "command".into()]
            }
            _ => vec!["terminal".into(), "command".into()],
        }
    }

    /// A problem with the entry at `keys`, located in the file.
    pub(crate) fn command_diagnostic(&self, keys: &[String], message: &str) -> ConfigDiagnostic {
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        self.diagnostic(&keys, message)
    }
}

fn find(program: &str, command: &pytty_pty::Command) -> Result<PathBuf, ProgramError> {
    if program.is_empty() {
        Err(ProgramError::Empty)
    } else if program.contains(std::path::is_separator) && expand_home(program).is_relative() {
        Err(ProgramError::Relative)
    } else {
        pytty_pty::find_program(command)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A directory with an executable `tool`, a plain file `notes` and a directory `sub`.
    fn programs(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pytty-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for (file, mode) in [("tool", 0o755), ("notes", 0o644)] {
            std::fs::write(dir.join(file), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(mode))
                .unwrap();
        }
        dir
    }

    fn config(text: &str) -> Config {
        Config::from_toml(text).unwrap()
    }

    #[test]
    fn finds_the_program_or_says_why_not() {
        let dir = programs("find");
        let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let config = config(&format!(
            "[terminal]\nenv = {{ PATH = \"/no/such/dir:{}\" }}\n",
            dir.display()
        ));
        let find = |program: &str| config.find_program(None, program);

        assert_eq!(find(&at("tool")), Ok(dir.join("tool")));
        assert_eq!(find("tool"), Ok(dir.join("tool")), "PATH of terminal.env");
        assert_eq!(find(&at("missing")), Err(ProgramError::NotFound));
        assert_eq!(find(&at("sub")), Err(ProgramError::Directory));
        assert_eq!(find(&at("notes")), Err(ProgramError::NotExecutable));
        assert_eq!(
            find("notes"),
            Err(ProgramError::NotInPath(format!(
                "/no/such/dir:{}",
                dir.display()
            )))
        );
        assert_eq!(find(""), Err(ProgramError::Empty));
        assert_eq!(find("sub/../tool"), Err(ProgramError::Relative));
        assert_eq!(find("./tool"), Err(ProgramError::Relative));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tilde_starts_the_program_at_the_home_directory() {
        let config = Config::default();

        assert_eq!(
            config.find_program(None, "~/no-such-pytty-program"),
            Err(ProgramError::NotFound),
            "an absolute path, not a relative one"
        );
        assert_eq!(config.find_program(None, "~"), Err(ProgramError::Directory));
    }

    #[test]
    fn a_profile_looks_in_its_own_path() {
        let dir = programs("profile");
        let config = config(&format!(
            "[terminal]\nenv = {{ PATH = \"/no/such/dir\" }}\n[profiles.p]\nenv = {{ PATH = \"{}\" }}\n",
            dir.display()
        ));

        assert_eq!(config.find_program(Some("p"), "tool"), Ok(dir.join("tool")));
        assert_eq!(
            config.find_program(None, "tool"),
            Err(ProgramError::NotInPath("/no/such/dir".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_the_commands_that_panes_start_and_where_they_are_set() {
        let config = config(
            "[terminal]\ncommand = [\"/no/such/program\", \"-l\"]\n\
             [profiles.own]\ncommand = [\"/bin/sh\"]\n[profiles.shared]\ncwd = \"/\"\n\
             [profiles.login]\ncommand = []\n",
        );
        let commands: Vec<(String, String, Option<ProgramError>)> = config
            .configured_commands()
            .into_iter()
            .map(|c| (c.keys.join("."), c.program.clone(), c.problem()))
            .collect();

        let missing = (
            "terminal.command".to_owned(),
            "/no/such/program".to_owned(),
            Some(ProgramError::NotFound),
        );
        assert_eq!(
            commands,
            [
                missing.clone(),
                (
                    "profiles.own.command".to_owned(),
                    "/bin/sh".to_owned(),
                    None
                ),
                missing,
            ],
            "the login shell of `login` is left out"
        );
    }

    #[test]
    fn a_line_has_the_same_words_after_a_round_trip() {
        for words in [
            vec!["koppi"],
            vec!["ssh", "-o", "ProxyCommand=nc %h 22", "u@h"],
            vec!["a", "", "it's", "$HOME", "x;y", "back\\slash", "\"q\""],
        ] {
            let line = line_of_words(words.iter().copied());
            assert_eq!(words_of_line(&line).unwrap(), words, "{line}");
        }
        let words = |line| words_of_line(line);
        assert_eq!(
            words(r#" a "b \" c"  d\ e'f' "#).unwrap(),
            ["a", "b \" c", "d ef"]
        );
        assert_eq!(words("  "), Some(vec![]));
        assert_eq!(words("ssh 'a"), None);
        assert_eq!(words("ssh \"a"), None);
    }

    #[test]
    fn splits_a_command_line_only_when_the_words_are_clear() {
        let words = |items: &[&str]| Some(items.iter().map(|s| (*s).to_owned()).collect());

        assert_eq!(split_command_line("zsh -l"), words(&["zsh", "-l"]));
        assert_eq!(
            split_command_line("  /bin/zsh   -l -i "),
            words(&["/bin/zsh", "-l", "-i"])
        );
        assert_eq!(split_command_line("/bin/zsh"), None);
        assert_eq!(split_command_line("sh -c 'echo hi'"), None);
        assert_eq!(split_command_line(r"C:\Program Files\x.exe"), None);
    }
}
