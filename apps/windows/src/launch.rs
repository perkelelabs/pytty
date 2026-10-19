//! What the app was started with: `kukka [--cwd DIR] [--toggle-quick-terminal]`. The CLI's
//! subcommands never get here (`kukka_cli::run` takes them first); the Explorer "Open kukka
//! here" verb and `bin\kukka.exe` (the console CLI forwarding to the app) pass these.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Default, PartialEq, Eq, Parser)]
#[command(name = "kukka", about = "kukka terminal", disable_version_flag = true)]
pub struct Launch {
    /// Starting directory of the first window's shell (instead of restoring the last session)
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    /// Open the hotkey window (sent here when no kukka was running to toggle it)
    #[arg(long = "toggle-quick-terminal")]
    pub hotkey_window: bool,
}

impl Launch {
    /// Parses the process arguments (program name first); the error is clap's message.
    pub fn parse<I, T>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let mut launch = Self::try_parse_from(args).map_err(|err| err.render().to_string())?;
        // Explorer passes `"%V\."` so a drive root's trailing backslash does not escape the
        // closing quote; making the path absolute drops that `.` again.
        if let Some(cwd) = launch.cwd.take() {
            launch.cwd = Some(std::path::absolute(&cwd).unwrap_or(cwd));
        }
        Ok(launch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_arguments() {
        assert_eq!(Launch::parse(["kukka"]), Ok(Launch::default()));
    }

    #[test]
    fn cwd_is_made_absolute_without_dot() {
        let dir = std::env::temp_dir();
        let with_dot = dir.join(".");
        let launch =
            Launch::parse([OsString::from("kukka"), "--cwd".into(), with_dot.into()]).unwrap();
        assert_eq!(launch.cwd, Some(std::path::absolute(&dir).unwrap()));
    }

    #[test]
    fn hotkey_flag() {
        let launch = Launch::parse(["kukka", "--toggle-quick-terminal"]).unwrap();
        assert!(launch.hotkey_window);
    }

    #[test]
    fn unknown_argument_is_an_error() {
        let err = Launch::parse(["kukka", "--nope"]).unwrap_err();
        assert!(err.contains("--nope"), "{err}");
    }
}
