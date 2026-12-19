//! `pytty-host-agent --scope-exec PROGRAM ARGV0 [ARG...]`: the launcher that puts a pane
//! program in its own transient systemd scope. `pytty-ptyd` has the same mode, and enters
//! a scope of its own the same way ([`enter_scope`]).
//!
//! In the Flatpak, every program that the agent starts is in the control group of
//! `flatpak-session-helper.service`, which systemd stops at logout, with all its
//! processes. The launcher asks the user manager for a scope that holds the launcher
//! itself, and then replaces itself with the program. The program and everything it
//! starts later are in the scope, and the scope has no `PartOf=`, so a detached daemon
//! survives the logout. Without a user manager the program starts in the old control
//! group: a pane never fails because of the scope.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

/// The first argument of the agent that selects this mode.
pub const FLAG: &str = "--scope-exec";

const SLICE: &str = "app-com.perkelelabs.PyTTY.slice";
const WAIT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(5);

#[derive(Debug, PartialEq, Eq)]
struct Launch {
    program: OsString,
    argv0: OsString,
    args: Vec<OsString>,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Option<Launch> {
    let mut args = args.into_iter();
    Some(Launch {
        program: args.next()?,
        argv0: args.next()?,
        args: args.collect(),
    })
}

/// The arguments of `busctl` that ask the user manager for a scope with `pid` in it.
fn busctl_args(pid: u32, uuid: &str, program: &Path) -> Vec<String> {
    let name = program.file_name().unwrap_or(program.as_os_str());
    [
        "--user",
        "call",
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "StartTransientUnit",
        "ssa(sv)a(sa(sv))",
        &format!("pytty-spawn-{uuid}.scope"),
        "fail",
        "4",
        "PIDs",
        "au",
        "1",
        &pid.to_string(),
        "Description",
        "s",
        &format!("PyTTY terminal: {}", name.to_string_lossy()),
        "CollectMode",
        "s",
        "inactive-or-failed",
        "Slice",
        "s",
        SLICE,
        "0",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Runs the launcher with the arguments after [`FLAG`]. Returns only when the program
/// does not start.
pub fn run(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let Some(launch) = parse(args) else {
        eprintln!("usage: pytty-host-agent {FLAG} PROGRAM ARGV0 [ARG...]");
        return ExitCode::from(2);
    };
    enter_scope(Path::new(&launch.program));
    // `Command` resets the signals that Rust changes (SIGPIPE) before it execs.
    let err = Command::new(&launch.program)
        .arg0(&launch.argv0)
        .args(&launch.args)
        .exec();
    eprintln!(
        "pytty-host-agent: {}: {err}",
        launch.program.to_string_lossy()
    );
    ExitCode::from(127)
}

/// Moves this process into a new scope, waiting at most [`WAIT`]. On any failure the
/// process stays where it is.
pub fn enter_scope(program: &Path) {
    let Ok(uuid) = std::fs::read_to_string("/proc/sys/kernel/random/uuid") else {
        return;
    };
    let before = cgroup();
    let started = Command::new("busctl")
        .args(busctl_args(std::process::id(), uuid.trim(), program))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut busctl) = started else {
        return;
    };
    let deadline = Instant::now() + WAIT;
    while cgroup() == before && Instant::now() < deadline {
        // busctl that failed will not move us, and one that hangs is killed below.
        if busctl
            .try_wait()
            .is_ok_and(|status| status.is_some_and(|s| !s.success()))
        {
            break;
        }
        std::thread::sleep(POLL);
    }
    let _ = busctl.kill();
    let _ = busctl.wait();
}

fn cgroup() -> Option<String> {
    std::fs::read_to_string("/proc/self/cgroup").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_program_argv0_and_arguments() {
        let launch = parse(os(&["/bin/zsh", "-zsh", "-i", "-l"])).unwrap();
        assert_eq!(
            launch,
            Launch {
                program: "/bin/zsh".into(),
                argv0: "-zsh".into(),
                args: os(&["-i", "-l"]),
            }
        );
    }

    #[test]
    fn rejects_a_missing_argv0() {
        assert_eq!(parse(os(&["/bin/zsh"])), None);
        assert_eq!(parse(os(&[])), None);
    }

    #[test]
    fn asks_systemd_for_a_scope_that_holds_the_pid() {
        let args = busctl_args(42, "0a554940-84bf", Path::new("/usr/bin/herdr"));
        assert_eq!(
            args,
            [
                "--user",
                "call",
                "org.freedesktop.systemd1",
                "/org/freedesktop/systemd1",
                "org.freedesktop.systemd1.Manager",
                "StartTransientUnit",
                "ssa(sv)a(sa(sv))",
                "pytty-spawn-0a554940-84bf.scope",
                "fail",
                "4",
                "PIDs",
                "au",
                "1",
                "42",
                "Description",
                "s",
                "PyTTY terminal: herdr",
                "CollectMode",
                "s",
                "inactive-or-failed",
                "Slice",
                "s",
                "app-com.perkelelabs.PyTTY.slice",
                "0",
            ]
        );
    }
}
