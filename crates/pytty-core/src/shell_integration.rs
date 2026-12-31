//! Automatic shell integration: nothing for the user to install. The scripts for zsh, bash,
//! fish, nushell and PowerShell are compiled in, written to the state directory once per
//! process, and loaded by rewriting a new session's command and environment just before
//! it starts. They make the shell report prompts and commands (OSC 133), its directory
//! (OSC 7, OSC 1337 CurrentDir), user@host (OSC 1337 RemoteHost) and a title, which is what
//! prompt marks, jump to prompt, command notifications and profile switching run on.
//!
//! How each shell is reached without touching the user's files:
//! - zsh: `ZDOTDIR` points at pytty's `.zshenv`, which restores `ZDOTDIR`, sources the
//!   user's `.zshenv` and installs the hooks; zsh then reads the user's other files.
//! - bash 4.4+: `bash --posix` with `ENV` set; the script leaves POSIX mode and runs the
//!   startup files bash would have (login or not). `ZDOTDIR` is set as for zsh while they
//!   run, so a zsh that they start also loads its hooks. macOS's bash 3.2 is left alone.
//! - fish: a `vendor_conf.d` script found through `XDG_DATA_DIRS` (restored right away).
//! - nushell: `nu --execute` sources the script after the user's config.
//! - PowerShell: `-NoExit -Command` dot-sources the script after the profile.
//!
//! Only interactive shells are touched: a program, or a shell given a script or `-c`, runs
//! as configured.
//!
//! On another machine these files do not exist, and only that machine knows the login shell:
//! there `/bin/sh` runs `remote.sh`, which writes the scripts and starts zsh or bash with them
//! ([`prepare_remote`]).

use std::ffi::{OsStr, OsString};
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::config::{create_private_dir, write_private};
use crate::session::SessionConfig;

/// What the scripts can report; `[shell_integration] features` picks from these.
pub const FEATURES: &[&str] = &["marks", "cwd", "host", "title"];

const FILES: &[(&str, &str)] = &[
    ("zsh/.zshenv", include_str!("shell_integration/zsh/.zshenv")),
    (
        "zsh/pytty-integration.zsh",
        include_str!("shell_integration/zsh/pytty-integration.zsh"),
    ),
    (
        "bash/pytty.bash",
        include_str!("shell_integration/bash/pytty.bash"),
    ),
    (
        "fish/vendor_conf.d/pytty.fish",
        include_str!("shell_integration/fish/vendor_conf.d/pytty.fish"),
    ),
    (
        "nushell/pytty.nu",
        include_str!("shell_integration/nushell/pytty.nu"),
    ),
    (
        "powershell/pytty.ps1",
        include_str!("shell_integration/powershell/pytty.ps1"),
    ),
];

/// Starts a shell on another machine; see [`prepare_remote`].
const REMOTE_START: &str = include_str!("shell_integration/remote.sh");
/// The files of [`FILES`] that go to another machine, with the variables that carry them.
const REMOTE_FILES: &[(&str, &str)] = &[
    ("PYTTY_SI_ZSHENV", "zsh/.zshenv"),
    ("PYTTY_SI_ZSH", "zsh/pytty-integration.zsh"),
    ("PYTTY_SI_BASH", "bash/pytty.bash"),
];

/// A shell pytty can integrate with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
    Nushell,
    PowerShell,
}

impl Shell {
    /// The shell a program is, by file name (`/bin/zsh`, `pwsh.exe`, `-bash`).
    pub fn from_program(program: &OsStr) -> Option<Self> {
        // Either separator: a Windows path names a Windows shell on any host.
        let name = program
            .to_str()?
            .rsplit(['/', '\\'])
            .next()?
            .to_ascii_lowercase();
        let name = name.trim_start_matches('-');
        let name = name.strip_suffix(".exe").unwrap_or(name);
        Some(match name {
            "zsh" => Self::Zsh,
            "bash" => Self::Bash,
            "fish" => Self::Fish,
            "nu" => Self::Nushell,
            "pwsh" | "powershell" => Self::PowerShell,
            _ => return None,
        })
    }
}

/// Settings for [`prepare`], from `[shell_integration]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Injection<'a> {
    pub features: &'a [String],
    /// Where the scripts are (see [`scripts_dir`]).
    pub dir: &'a Path,
}

/// The directory with the scripts, written on first use:
/// `<state dir>/shell-integration/<content hash>`, so concurrent pytty versions never
/// overwrite each other's files. `None` when it cannot be written.
pub fn scripts_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let base = crate::config::Config::state_dir()
            .unwrap_or_else(|| std::env::temp_dir().join("pytty"))
            .join("shell-integration");
        let dir = base.join(content_hash());
        install(&dir).ok().map(|()| dir)
    })
    .as_deref()
}

/// Write the scripts into `dir` (each file atomically, readable by the user only).
pub fn install(dir: &Path) -> io::Result<()> {
    for (name, text) in FILES {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|current| current == *text) {
            continue;
        }
        if let Some(parent) = path.parent() {
            create_private_dir(parent)?;
        }
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        write_private(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(())
}

fn content_hash() -> String {
    // Stable within a build, which is all the directory name needs.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    FILES.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Rewrite `session` so its shell loads pytty's integration. `default_shell` names the
/// program an empty command runs (the login shell). Returns the shell it set up, `None`
/// when the command is not an interactive shell pytty knows (left untouched).
pub fn prepare(
    injection: &Injection<'_>,
    session: &mut SessionConfig,
    default_shell: impl FnOnce() -> OsString,
) -> Option<Shell> {
    let (program, login) = if session.command.is_empty() {
        // pytty-pty starts the default shell as a login shell on Unix.
        (default_shell(), cfg!(unix))
    } else {
        interactive_shell(&session.command)?
    };
    let shell = Shell::from_program(&program)?;
    let dir = injection.dir;
    let program = program.to_string_lossy().into_owned();
    match shell {
        Shell::Zsh => {
            if let Some(zdotdir) = env_value(session, "ZDOTDIR") {
                set_env(session, "PYTTY_ZSH_ZDOTDIR", &zdotdir);
            }
            set_env(session, "ZDOTDIR", &dir.join("zsh").to_string_lossy());
        }
        Shell::Fish => {
            let original = env_value(session, "XDG_DATA_DIRS");
            set_env(
                session,
                "PYTTY_XDG_DATA_DIRS",
                original.as_deref().unwrap_or(""),
            );
            let base = original.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
            set_env(
                session,
                "XDG_DATA_DIRS",
                &format!("{}:{base}", dir.join("fish").to_string_lossy()),
            );
        }
        Shell::Bash => {
            if is_macos_system_bash(&program) {
                return None;
            }
            session.command = vec![program, "--posix".into()];
            set_env(
                session,
                "ENV",
                &dir.join("bash").join("pytty.bash").to_string_lossy(),
            );
            set_env(
                session,
                "PYTTY_BASH_INJECT",
                if login { "login" } else { "1" },
            );
            // POSIX mode would default HISTFILE to ~/.sh_history.
            if env_value(session, "HISTFILE").is_none() {
                let home = env_value(session, "HOME").unwrap_or_default();
                set_env(session, "HISTFILE", &format!("{home}/.bash_history"));
                set_env(session, "PYTTY_BASH_UNEXPORT_HISTFILE", "1");
            }
        }
        Shell::Nushell => {
            let script = dir.join("nushell").join("pytty.nu");
            let mut command = vec![program];
            if login {
                command.push("--login".into());
            }
            command.push("--execute".into());
            command.push(format!("source r#'{}'#", script.to_string_lossy()));
            session.command = command;
        }
        Shell::PowerShell => {
            let script = dir.join("powershell").join("pytty.ps1");
            let mut command = vec![program];
            // Only pwsh on Unix has -Login, and it must come first.
            if login && cfg!(unix) {
                command.push("-Login".into());
            }
            command.extend(["-NoExit".into(), "-Command".into()]);
            command.push(format!(
                ". '{}'",
                script.to_string_lossy().replace('\'', "''")
            ));
            session.command = command;
        }
    }
    set_env(
        session,
        "PYTTY_SHELL_INTEGRATION_DIR",
        &dir.to_string_lossy(),
    );
    let features = known_features(injection.features);
    set_env(session, "PYTTY_SHELL_FEATURES", &features);
    Some(shell)
}

/// Rewrite `session`, which starts on another machine, so its shell there loads pytty's
/// integration (zsh, bash and the login shell). Returns whether it did: `false` for another
/// shell, a program or a script, which start as they are.
///
/// The scripts go in the environment and not in the command, which `tyttyy list` shows.
pub fn prepare_remote(features: &[String], session: &mut SessionConfig) -> bool {
    let Some((program, login)) = remote_shell(&session.command) else {
        return false;
    };
    session.command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "eval \"$PYTTY_SI_START\"".into(),
        "pytty".into(),
        program,
        if login { "login" } else { "" }.into(),
    ];
    set_env(session, "PYTTY_SI_START", REMOTE_START);
    set_env(session, "PYTTY_SI_VERSION", &content_hash());
    set_env(session, "PYTTY_SI_FEATURES", &known_features(features));
    for (key, name) in REMOTE_FILES {
        if let Some((_, text)) = FILES.iter().find(|(file, _)| file == name) {
            set_env(session, key, text);
        }
    }
    // `tyttyy` cannot start a session in a directory that is not there; the script can.
    if let Some(cwd) = session.cwd.take() {
        set_env(session, "PYTTY_SI_CWD", &cwd.to_string_lossy());
    }
    true
}

/// Whether [`prepare_remote`] changes a session with this `command`.
pub(crate) fn integrates_remote_command(command: &[String]) -> bool {
    remote_shell(command).is_some()
}

/// `(program, login)` when `remote.sh` can start `command`: an interactive zsh or bash, or the
/// login shell (an empty program), which only the other machine knows.
fn remote_shell(command: &[String]) -> Option<(String, bool)> {
    if command.is_empty() {
        return Some((String::new(), true));
    }
    let (program, login) = interactive_shell(command)?;
    matches!(
        Shell::from_program(&program),
        Some(Shell::Zsh | Shell::Bash)
    )
    .then(|| (program.to_string_lossy().into_owned(), login))
}

/// The features that the scripts know, as they read them.
fn known_features(features: &[String]) -> String {
    let known: Vec<&str> = features
        .iter()
        .map(String::as_str)
        .filter(|f| FEATURES.contains(f))
        .collect();
    known.join(",")
}

impl crate::config::Config {
    /// [`prepare_remote`] for a new session, when `[shell_integration] enabled`.
    pub(crate) fn prepare_remote_shell_integration(&self, session: &mut SessionConfig) -> bool {
        self.shell_integration.enabled && prepare_remote(&self.shell_integration.features, session)
    }

    /// Rewrite a new session's command and environment for automatic shell integration,
    /// when `[shell_integration] enabled`. Called last before the session spawns.
    pub fn prepare_shell_integration(&self, session: &mut SessionConfig) -> Option<Shell> {
        let settings = &self.shell_integration;
        if !settings.enabled {
            return None;
        }
        let injection = Injection {
            features: &settings.features,
            dir: scripts_dir()?,
        };
        prepare(&injection, session, pytty_pty::default_shell_program)
    }
}

/// `(program, login)` when `command` is a shell started interactively: no arguments but
/// login and interactive flags.
pub(crate) fn interactive_shell(command: &[String]) -> Option<(OsString, bool)> {
    let (program, args) = command.split_first()?;
    let mut login = false;
    for arg in args {
        match arg.as_str() {
            "-l" | "--login" | "-Login" | "-login" => login = true,
            "-i" | "--interactive" | "-NoLogo" | "-nologo" => {}
            _ => return None,
        }
    }
    Some((program.into(), login))
}

/// macOS ships bash 3.2, too old for the hooks (no PS0, no array PROMPT_COMMAND).
fn is_macos_system_bash(program: &str) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let resolved = if program.contains('/') {
        Some(PathBuf::from(program))
    } else {
        std::env::var_os("PATH").and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(program))
                .find(|candidate| candidate.is_file())
        })
    };
    resolved.is_none_or(|path| path == Path::new("/bin/bash"))
}

/// A variable as the session will see it: set in its config, else inherited.
fn env_value(session: &SessionConfig, key: &str) -> Option<String> {
    session
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var(key).ok())
}

fn set_env(session: &mut SessionConfig, key: &str, value: &str) {
    session.env.retain(|(k, _)| k != key);
    session.env.push((key.to_owned(), value.to_owned()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(command: &[&str]) -> SessionConfig {
        SessionConfig {
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            env: vec![("HOME".into(), "/home/me".into())],
            ..SessionConfig::default()
        }
    }

    /// A path under the test's scripts directory, with the platform's separators.
    fn si(parts: &[&str]) -> String {
        let path = parts
            .iter()
            .fold(PathBuf::from("/si"), |p, part| p.join(part));
        path.to_string_lossy().into_owned()
    }

    fn env<'a>(s: &'a SessionConfig, key: &str) -> Option<&'a str> {
        s.env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn inject(command: &[&str], default: &str) -> (Option<Shell>, SessionConfig) {
        let features: Vec<String> = FEATURES.iter().map(|f| (*f).to_owned()).collect();
        let injection = Injection {
            features: &features,
            dir: Path::new("/si"),
        };
        let mut s = session(command);
        let shell = prepare(&injection, &mut s, || default.into());
        (shell, s)
    }

    #[test]
    fn zsh_and_fish_only_get_environment() {
        let (shell, s) = inject(&[], "/bin/zsh");
        assert_eq!(shell, Some(Shell::Zsh));
        assert!(s.command.is_empty(), "the login shell starts as before");
        assert_eq!(env(&s, "ZDOTDIR"), Some(si(&["zsh"]).as_str()));
        assert_eq!(
            env(&s, "PYTTY_SHELL_FEATURES"),
            Some("marks,cwd,host,title")
        );

        let (shell, s) = inject(&["/usr/bin/fish", "-l"], "/bin/zsh");
        assert_eq!(shell, Some(Shell::Fish));
        assert_eq!(s.command, ["/usr/bin/fish", "-l"]);
        assert!(
            env(&s, "XDG_DATA_DIRS")
                .unwrap()
                .starts_with(&format!("{}:", si(&["fish"])))
        );
        assert!(env(&s, "PYTTY_XDG_DATA_DIRS").is_some());
    }

    #[test]
    fn bash_nu_and_pwsh_get_arguments() {
        let (shell, s) = inject(&["/usr/local/bin/bash", "-l"], "");
        assert_eq!(shell, Some(Shell::Bash));
        assert_eq!(s.command, ["/usr/local/bin/bash", "--posix"]);
        assert_eq!(env(&s, "ENV"), Some(si(&["bash", "pytty.bash"]).as_str()));
        assert_eq!(env(&s, "PYTTY_BASH_INJECT"), Some("login"));

        let (_, s) = inject(&["nu"], "");
        assert_eq!(
            s.command,
            [
                "nu".to_owned(),
                "--execute".to_owned(),
                format!("source r#'{}'#", si(&["nushell", "pytty.nu"])),
            ]
        );

        let (shell, s) = inject(&[], "C:\\Program Files\\PowerShell\\7\\pwsh.exe");
        assert_eq!(shell, Some(Shell::PowerShell));
        assert_eq!(
            &s.command[s.command.len() - 3..],
            [
                "-NoExit".to_owned(),
                "-Command".to_owned(),
                format!(". '{}'", si(&["powershell", "pytty.ps1"])),
            ]
        );
    }

    #[test]
    fn leaves_programs_and_scripts_alone() {
        for command in [
            &["htop"][..],
            &["bash", "-c", "make"],
            &["zsh", "script.zsh"],
            &["tmux", "-CC"],
        ] {
            let (shell, s) = inject(command, "/bin/zsh");
            assert_eq!(shell, None, "{command:?}");
            assert_eq!(s.command, command);
            assert_eq!(env(&s, "ZDOTDIR"), None);
        }
    }

    #[test]
    fn a_shell_of_another_machine_gets_the_scripts_with_it() {
        let features = ["marks".to_owned(), "unknown".to_owned()];
        for (command, shell, login) in [
            (&[][..], "", "login"),
            (&["zsh"], "zsh", ""),
            (&["/bin/zsh", "-l"], "/bin/zsh", "login"),
            (&["/usr/bin/bash", "-l"], "/usr/bin/bash", "login"),
        ] {
            let mut s = session(command);
            s.cwd = Some("/there".into());
            assert!(integrates_remote_command(&s.command));
            assert!(prepare_remote(&features, &mut s));
            assert_eq!(s.command[..2], ["/bin/sh", "-c"]);
            assert_eq!(s.command[4..], [shell, login]);
            assert_eq!(s.cwd, None);
            assert_eq!(env(&s, "PYTTY_SI_CWD"), Some("/there"));
            assert_eq!(env(&s, "PYTTY_SI_FEATURES"), Some("marks"));
            // No path of this computer.
            assert_eq!(env(&s, "ZDOTDIR"), None);
            for (key, name) in REMOTE_FILES {
                let text = FILES.iter().find(|(file, _)| file == name).unwrap().1;
                assert_eq!(env(&s, key), Some(text));
                assert!(REMOTE_START.contains(key), "{key} is not used");
            }
        }
    }

    /// `remote.sh` knows only zsh and bash: another command starts on the other machine as it
    /// is, so a missing program is an error there and not another shell.
    #[test]
    fn another_command_of_another_machine_stays_as_it_is() {
        for command in [
            &["bash", "-c", "make"][..],
            &["claude"],
            &["htop"],
            &["ls", "-l"],
            &["python3", "-i"],
            &["fish"],
            &["fish", "-i"],
            &["nu", "--login"],
            &["pwsh", "-NoLogo"],
        ] {
            let mut s = session(command);
            s.cwd = Some("/there".into());
            let env = s.env.clone();
            assert!(!integrates_remote_command(&s.command), "{command:?}");
            assert!(!prepare_remote(&[], &mut s), "{command:?}");
            assert_eq!(s.command, command);
            assert_eq!(s.cwd.as_deref(), Some(Path::new("/there")));
            assert_eq!(s.env, env, "{command:?}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn skips_macos_system_bash() {
        assert_eq!(inject(&["/bin/bash"], "").0, None);
    }

    #[test]
    fn installs_scripts() {
        let dir = std::env::temp_dir().join(format!("pytty-si-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        install(&dir).unwrap();
        install(&dir).unwrap();
        for (name, text) in FILES {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), *text);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
