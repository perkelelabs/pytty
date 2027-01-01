//! What the app was started with: `pytty [--cwd DIR] [--toggle-quick-terminal]`. The CLI's
//! subcommands never get here (`pytty_cli::run` takes them first); the Explorer "Open pytty
//! here" verb and `bin\pytty.exe` (the console CLI forwarding to the app) pass these. A third
//! argument, `--relaunched-from`, is only for Relaunch to Update (`win::relaunch`).

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use clap::Parser;

#[derive(Debug, Default, PartialEq, Eq, Parser)]
#[command(name = "pytty", about = "pytty terminal", disable_version_flag = true)]
pub struct Launch {
    /// Starting directory of the first window's shell (instead of restoring the last session)
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    /// Open the hotkey window (sent here when no pytty was running to toggle it)
    #[arg(long = "toggle-quick-terminal")]
    pub hotkey_window: bool,
    /// Relaunch to Update: the old pytty that this one takes over from. An argument and not an
    /// environment variable, so that no program in a pane inherits it. Later versions must keep
    /// its name and its form, because an older pytty passes it.
    #[arg(long, hide = true, value_name = "PROCESS")]
    pub relaunched_from: Option<OldProcess>,
}

/// The old pytty of a relaunch: its process id, and a random number that names the event with
/// which the new one answers. The event is there only while the old process waits for the
/// answer, so an id that Windows gave to another program later does no harm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OldProcess {
    pub pid: u32,
    pub nonce: u64,
}

impl fmt::Display for OldProcess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{:016x}", self.pid, self.nonce)
    }
}

impl FromStr for OldProcess {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parse = || {
            let (pid, nonce) = text.split_once('-')?;
            let old = Self {
                pid: pid.parse().ok().filter(|pid| *pid != 0)?,
                nonce: u64::from_str_radix(nonce, 16).ok()?,
            };
            (old.to_string() == text).then_some(old)
        };
        parse().ok_or("not the process of a relaunch")
    }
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
        assert_eq!(Launch::parse(["pytty"]), Ok(Launch::default()));
    }

    #[test]
    fn cwd_is_made_absolute_without_dot() {
        let dir = std::env::temp_dir();
        let with_dot = dir.join(".");
        let launch =
            Launch::parse([OsString::from("pytty"), "--cwd".into(), with_dot.into()]).unwrap();
        assert_eq!(launch.cwd, Some(std::path::absolute(&dir).unwrap()));
    }

    #[test]
    fn hotkey_flag() {
        let launch = Launch::parse(["pytty", "--toggle-quick-terminal"]).unwrap();
        assert!(launch.hotkey_window);
    }

    #[test]
    fn the_old_process_of_a_relaunch() {
        let old = OldProcess {
            pid: 1234,
            nonce: 0xab,
        };
        let text = old.to_string();
        assert_eq!(text, "1234-00000000000000ab");
        let launch = Launch::parse(["pytty", "--relaunched-from", &text]).unwrap();
        assert_eq!(launch.relaunched_from, Some(old));
        assert_eq!((launch.cwd, launch.hotkey_window), (None, false));
        for bad in [
            "",
            "1234",
            "0-00000000000000ab",
            "1234-ab",
            "-1-00000000000000ab",
            "1234-00000000000000AB",
        ] {
            assert!(bad.parse::<OldProcess>().is_err(), "{bad}");
        }
    }

    #[test]
    fn unknown_argument_is_an_error() {
        let err = Launch::parse(["pytty", "--nope"]).unwrap_err();
        assert!(err.contains("--nope"), "{err}");
    }
}
