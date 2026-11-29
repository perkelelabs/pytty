//! The command line: GNU-style options plus the installer conventions people and winget
//! know from NSIS (`/S`, `/D=<dir>`) and Windows (`/?`).

use std::ffi::OsString;
use std::path::PathBuf;

use clap::Parser;

/// Exit codes: a stable contract (winget's manifest maps them; docs/windows.md#packaging).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Ok = 0,
    /// Failed; an install or upgrade rolled back, so nothing changed.
    Failed = 1,
    Usage = 2,
    Cancelled = 3,
    /// kukka is running from the install folder.
    InUse = 4,
    /// A newer kukka is installed (see `--allow-downgrade`).
    Newer = 5,
    /// Another kukka-setup is running.
    Busy = 6,
}

const EXIT_CODES: &str = "Exit codes: 0 done, 1 failed (an install rolls back), 2 bad command line, \
3 cancelled, 4 kukka is running, 5 a newer kukka is installed, 6 another kukka-setup is running.";

#[derive(Debug, Parser)]
#[command(
    name = "kukka-setup",
    version,
    about = "Installs kukka for the current user; no administrator rights needed.",
    after_help = EXIT_CODES
)]
pub struct Cli {
    /// No windows: report through the exit code and --log (also /S)
    #[arg(short, long)]
    pub quiet: bool,

    /// Install into DIR [default: where kukka is installed, else %LOCALAPPDATA%\Programs\kukka] (also /D=DIR)
    #[arg(long, value_name = "DIR")]
    pub dir: Option<PathBuf>,

    /// Add "Open kukka here" to folder context menus [default for new installs; upgrades keep the current choice]
    #[arg(long, conflicts_with = "no_context_menu")]
    pub context_menu: bool,

    /// Leave "Open kukka here" out, removing it if present
    #[arg(long)]
    pub no_context_menu: bool,

    /// Close a running kukka first (it still asks about tabs with running programs)
    #[arg(long)]
    pub close_running: bool,

    /// With --quiet: how long a running kukka may take to exit before setup gives up with 4
    /// [default: 5, or 60 with --close-running]
    #[arg(long, value_name = "SECONDS")]
    pub wait: Option<u64>,

    /// Replace a newer installed version
    #[arg(long)]
    pub allow_downgrade: bool,

    /// Start kukka when done
    #[arg(long)]
    pub launch: bool,

    /// Remove kukka (what Apps & features runs); settings and history stay
    #[arg(long, conflicts_with_all = ["dir", "context_menu", "no_context_menu", "allow_downgrade", "launch"])]
    pub uninstall: bool,

    /// Append a log of what setup does to FILE
    #[arg(long, value_name = "FILE")]
    pub log: Option<PathBuf>,
}

impl Cli {
    /// `args` includes the program name, as from `std::env::args_os()`.
    pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Self, clap::Error> {
        Self::try_parse_from(
            args.into_iter().enumerate().map(
                |(i, arg)| {
                    if i == 0 { arg } else { windows_style(arg) }
                },
            ),
        )
    }

    /// How long a running kukka may take to exit (`--quiet`): long enough for one that was
    /// just asked to quit, or for answering its question about running programs.
    pub fn wait(&self) -> std::time::Duration {
        let default = if self.close_running { 60 } else { 5 };
        std::time::Duration::from_secs(self.wait.unwrap_or(default))
    }

    /// `None`: keep what is installed (on for a new install).
    pub fn context_menu(&self) -> Option<bool> {
        match (self.context_menu, self.no_context_menu) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        }
    }
}

fn windows_style(arg: OsString) -> OsString {
    let Some(text) = arg.to_str() else {
        return arg;
    };
    if text.eq_ignore_ascii_case("/S") {
        return "--quiet".into();
    }
    if text == "/?" {
        return "--help".into();
    }
    match text.get(..3) {
        Some(prefix) if prefix.eq_ignore_ascii_case("/D=") => {
            format!("--dir={}", &text[3..]).into()
        }
        _ => arg,
    }
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;

    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::parse_args(["kukka-setup"].iter().chain(args).map(OsString::from))
    }

    #[test]
    fn defaults() {
        let cli = parse(&[]).unwrap();
        assert!(!cli.quiet && !cli.uninstall && !cli.close_running && !cli.launch);
        assert_eq!(cli.context_menu(), None);
        assert_eq!(cli.wait().as_secs(), 5);
        assert_eq!(parse(&["--close-running"]).unwrap().wait().as_secs(), 60);
        assert_eq!(cli.dir, None);
    }

    #[test]
    fn nsis_style_switches() {
        assert!(parse(&["/S"]).unwrap().quiet);
        assert!(parse(&["/s"]).unwrap().quiet);
        let cli = parse(&["/S", r"/D=C:\Tools\kukka x"]).unwrap();
        assert_eq!(cli.dir, Some(PathBuf::from(r"C:\Tools\kukka x")));
        assert_eq!(parse(&["/?"]).unwrap_err().kind(), ErrorKind::DisplayHelp);
    }

    #[test]
    fn gnu_style_options() {
        let cli = parse(&[
            "--quiet",
            "--dir",
            r"D:\k",
            "--no-context-menu",
            "--wait",
            "0",
            "--log",
            "x.log",
        ])
        .unwrap();
        assert_eq!(cli.dir, Some(PathBuf::from(r"D:\k")));
        assert_eq!(cli.context_menu(), Some(false));
        assert_eq!(cli.wait().as_secs(), 0);
        assert_eq!(cli.log, Some(PathBuf::from("x.log")));
        assert_eq!(
            parse(&["--context-menu"]).unwrap().context_menu(),
            Some(true)
        );
        assert!(parse(&["-q", "--uninstall"]).unwrap().uninstall);
    }

    #[test]
    fn rejects_contradictions() {
        for args in [
            &["--context-menu", "--no-context-menu"][..],
            &["--uninstall", "--dir", "x"],
            &["--uninstall", "--launch"],
            &["--bogus"],
            &["--wait", "soon"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
        assert_eq!(
            parse(&["--version"]).unwrap_err().kind(),
            ErrorKind::DisplayVersion
        );
    }
}
