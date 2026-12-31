//! Terminals on the host from inside a Flatpak sandbox (Linux only).
//!
//! A sandboxed terminal must run the user's shell on the host, and needs host-side facts
//! about it (foreground process, working directory) that the sandbox cannot see: host PIDs
//! live in another PID namespace. As in Ptyxis, a small agent runs on the host
//! (`pytty-host-agent`, started with `flatpak-spawn --host`) and serves this process over a
//! socket pair with the protocol of [`crate::remote`]: it opens the PTYs and spawns the
//! processes there, and each PTY's master descriptor comes back, so reading, writing and
//! resizing stay direct. Outside Flatpak, or when the agent cannot start, everything runs
//! natively.

use std::ffi::OsString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::remote::{Client, Link, Server};
use crate::{Command, ExitStatus, PathKind, ProcessCommand, ProgramError, Pty, PtySize, unix};

/// The agent's path inside the Flatpak (`/app/libexec`), seen from the host under the
/// deployment's `app-path`.
const AGENT_IN_APP: &str = "libexec/pytty-host-agent";
/// The bundled `tyttyy` path inside the Flatpak (`/app/libexec`), seen from the host under
/// the deployment's `app-path`.
const TYTTYY_IN_APP: &str = "libexec/tyttyy";
/// How long a path lookup waits for the agent: the UI thread asks while the pointer moves.
const PATH_TIMEOUT: Duration = Duration::from_millis(100);

pub(crate) fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// The terminals run on the host: inside Flatpak, unless `PYTTY_PTY_NATIVE=1` forces native
/// terminals.
pub(crate) fn in_sandbox() -> bool {
    in_flatpak() && std::env::var_os("PYTTY_PTY_NATIVE").is_none()
}

static AGENT: OnceLock<Option<Arc<Client>>> = OnceLock::new();

/// The agent connection, started on first use; `None` outside Flatpak or when the agent
/// cannot run on the host (then terminals run inside the sandbox).
fn agent() -> Option<Arc<Client>> {
    AGENT
        .get_or_init(|| {
            if !in_sandbox() {
                return None;
            }
            match start() {
                Ok(client) => Some(client),
                Err(err) => {
                    log::warn!("host agent unavailable ({err}); terminals run inside the sandbox");
                    None
                }
            }
        })
        .clone()
}

pub(crate) fn spawn(command: &Command, size: PtySize) -> Option<io::Result<Pty>> {
    agent().map(|client| client.spawn(command, size, 0))
}

pub(crate) fn process_cwd(pid: u32) -> Option<Option<PathBuf>> {
    agent().map(|client| client.process_cwd(pid, None))
}

pub(crate) fn process_cwd_with_deadline(pid: u32, deadline: Instant) -> Option<Option<PathBuf>> {
    agent().map(|client| client.process_cwd(pid, Some(deadline)))
}

pub(crate) fn process_command(pid: u32, deadline: Instant) -> Option<Option<ProcessCommand>> {
    agent().map(|client| client.process_command(pid, deadline))
}

pub(crate) fn process_is_descendant(
    pid: u32,
    ancestor: u32,
    deadline: Instant,
) -> Option<Option<bool>> {
    agent().map(|client| client.process_is_descendant(pid, ancestor, deadline))
}

pub(crate) fn default_shell_program() -> Option<OsString> {
    agent().and_then(|client| client.default_shell().ok())
}

pub(crate) fn find_program(command: &Command) -> Option<Result<PathBuf, ProgramError>> {
    agent().map(|client| client.find_program(command))
}

/// Never starts the agent on the caller's thread, which waits for [`PATH_TIMEOUT`] at most.
/// (Panes that a new launch takes over from the daemon do not start it.)
pub(crate) fn path_kind(path: &Path) -> Option<io::Result<PathKind>> {
    if !in_sandbox() {
        return None;
    }
    let Some(agent) = AGENT.get() else {
        std::thread::spawn(agent);
        return Some(Err(io::ErrorKind::WouldBlock.into()));
    };
    Some(agent.as_ref()?.path_kind(path, PATH_TIMEOUT))
}

/// Whether the program of `command` can run; waits as [`path_kind`] does.
pub(crate) fn is_executable(command: &Command) -> Option<bool> {
    if !in_sandbox() {
        return None;
    }
    let Some(agent) = AGENT.get() else {
        std::thread::spawn(agent);
        return Some(false);
    };
    let found = agent.as_ref()?.find_program_within(command, PATH_TIMEOUT);
    Some(found.is_ok())
}

/// Starts the agent when it does not run: call it on a worker thread.
pub(crate) fn list_dir(path: &Path) -> Option<io::Result<Vec<(OsString, PathKind)>>> {
    agent().map(|client| client.list_dir(path))
}

/// Starts the agent when it does not run: call it on a worker thread.
pub(crate) fn read_file(path: &Path, max: usize) -> Option<io::Result<Vec<u8>>> {
    agent().map(|client| client.read_file(path, max))
}

/// Starts `argv` on the host. `flatpak-spawn` itself starts, and ends with an error when the
/// program cannot: `failed` then gets the reason.
pub(crate) fn spawn_on_host(
    argv: &[String],
    failed: impl FnOnce(String) + Send + 'static,
) -> io::Result<()> {
    let program = Command::new(&argv[0]);
    unix::spawn_watched(&on_host(argv), unix::START_TIMEOUT, move |status| {
        failed(start_failure(find_program(&program), status));
    })
}

/// `argv` as the arguments of a process that runs it on the host.
fn on_host(argv: &[String]) -> Vec<String> {
    let prefix = ["flatpak-spawn", "--host"].map(String::from);
    prefix.into_iter().chain(argv.iter().cloned()).collect()
}

/// Why a program on the host failed. Only `status` comes back from it; `found` is where the
/// host agent, which has the `PATH` that starts programs, finds it now.
fn start_failure(found: Option<Result<PathBuf, ProgramError>>, status: ExitStatus) -> String {
    match found {
        Some(Err(err)) if !matches!(err, ProgramError::Unchecked(_)) => err.reason(),
        _ => status.failure(),
    }
}

/// The host agent of this deployment as the host sees it: `PYTTY_HOST_AGENT`, else under
/// the deployment's `app-path`.
pub(crate) fn host_agent() -> io::Result<PathBuf> {
    std::env::var_os("PYTTY_HOST_AGENT")
        .map(PathBuf::from)
        .map_or_else(agent_path, Ok)
}

/// Start the agent on the host with one end of a socket pair, and greet it.
fn start() -> io::Result<Arc<Client>> {
    let agent = host_agent()?;
    let (ours, theirs) = UnixStream::pair()?;
    let fd = theirs.as_raw_fd();
    let mut command = std::process::Command::new("flatpak-spawn");
    command
        .args(["--host", "--watch-bus", "--forward-fd=3"])
        .arg(&agent)
        .arg("--socket-fd=3")
        .stdin(std::process::Stdio::null());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if fd == 3 {
                let flags = libc::fcntl(3, libc::F_GETFD);
                libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            } else if libc::dup2(fd, 3) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let process = command.spawn()?;
    drop(theirs);
    // The host's process ids and environment are not this sandbox's.
    let link = Link {
        socket: ours,
        local: false,
        persistent: false,
        process: Some(process),
    };
    Client::connect(link).map_err(|err| io::Error::other(format!("{}: {err}", agent.display())))
}

/// `<app-path>/libexec/pytty-host-agent`: the agent as the host sees this Flatpak's files.
fn agent_path() -> io::Result<PathBuf> {
    Ok(app_path()?.join(AGENT_IN_APP))
}

/// The bundled `tyttyy` of this Flatpak deployment as the host sees it
/// (`<app-path>/libexec/tyttyy`), when `/app/libexec/tyttyy` is present in the sandbox.
pub fn bundled_tyttyy_on_host() -> Option<PathBuf> {
    if !in_flatpak() || !Path::new("/app/libexec/tyttyy").is_file() {
        return None;
    }
    app_path().ok().map(|p| p.join(TYTTYY_IN_APP))
}

/// The `app-path` of this sandbox: the files of its deployment as the host sees them.
fn app_path() -> io::Result<PathBuf> {
    app_path_in(&std::fs::read_to_string("/.flatpak-info")?)
}

fn app_path_in(info: &str) -> io::Result<PathBuf> {
    let mut in_instance = false;
    for line in info.lines().map(str::trim) {
        if line.starts_with('[') {
            in_instance = line == "[Instance]";
        } else if in_instance && let Some(path) = line.strip_prefix("app-path=") {
            return Ok(PathBuf::from(path));
        }
    }
    Err(io::Error::other("no [Instance] app-path in /.flatpak-info"))
}

/// The files of the installed deployment of this Flatpak as the host sees them. The sandbox
/// sees only the deployment that it started from (`app-path`, `.../<commit>/files`). Next
/// to it, the link `active` points to the deployment that Flatpak installed last.
pub fn installed_files_on_host() -> io::Result<PathBuf> {
    installed_files(&app_path()?)
}

fn installed_files(app_path: &Path) -> io::Result<PathBuf> {
    let deployments = (app_path.parent())
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other(format!("{}: no deployment", app_path.display())))?;
    Ok(deployments.join("active").join("files"))
}

/// Reads the file `path` of the host (`flatpak-spawn --host cat`). Gives up after `limit`.
/// Call it on a worker thread.
pub fn read_on_host(path: &Path, limit: Duration) -> io::Result<Vec<u8>> {
    let argv = [
        "flatpak-spawn".as_ref(),
        "--host".as_ref(),
        "cat".as_ref(),
        path.as_os_str(),
    ];
    output_within(&argv, limit)
}

/// The standard output of `argv`, when it ends with success within `limit`; else the
/// program is killed.
fn output_within(argv: &[&std::ffi::OsStr], limit: Duration) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut child = std::process::Command::new(argv[0])
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} did not end in {limit:?}", argv[0].display()),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let bytes = reader
        .join()
        .map_err(|_| io::Error::other("the reader failed"))??;
    if !status.success() {
        return Err(io::Error::other(format!("{}: {status}", argv[0].display())));
    }
    Ok(bytes)
}

/// Serves one sandboxed pytty over `socket` until it goes away; then hangs up every
/// terminal it started. Run by `pytty-host-agent --socket-fd N`. With a `launcher` (the
/// agent binary), each program starts through `--scope-exec` (see [`crate::scope`]).
pub fn serve(socket: UnixStream, launcher: Option<&Path>) -> io::Result<()> {
    Server::new(false, launcher.map(Path::to_owned), || {}).serve(socket)
}

/// Starts the persistent daemon on the host for a sandboxed pytty: the agent binary in its
/// `--ptyd` mode, through `flatpak-spawn --host` without `--watch-bus`, so it outlives the
/// app. With `--detach` the agent starts the daemon as a process of its own and exits, so
/// `flatpak-spawn` returns and the sandbox can end when the app quits. `socket` is a path that is the same in the sandbox and on the host (the app's
/// state directory under `~/.var/app`). Returns the daemon's standard output, where it
/// says when it listens; its errors are appended to `log`.
pub(crate) fn start_daemon_on_host(socket: &Path, log: &Path) -> io::Result<io::PipeReader> {
    let agent = host_agent()?;
    let (ready, report) = io::pipe()?;
    let errors = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?;
    let mut process = std::process::Command::new("flatpak-spawn")
        .arg("--host")
        .arg(&agent)
        .args(["--ptyd", "--detach", "--socket"])
        .arg(socket)
        .stdin(std::process::Stdio::null())
        .stdout(report)
        .stderr(errors)
        .spawn()?;
    // `flatpak-spawn` ends when the agent has started the daemon.
    std::thread::Builder::new()
        .name("pytty-detached".into())
        .spawn(move || {
            let _ = process.wait();
        })?;
    Ok(ready)
}

/// Reads the socket descriptor number from `--socket-fd=N` (or `--socket-fd N`).
pub fn socket_from_args(args: impl IntoIterator<Item = OsString>) -> io::Result<UnixStream> {
    let args: Vec<String> = args
        .into_iter()
        .filter_map(|a| a.into_string().ok())
        .collect();
    let value = args
        .iter()
        .position(|a| a == "--socket-fd")
        .and_then(|i| args.get(i + 1).cloned())
        .or_else(|| {
            args.iter()
                .find_map(|a| a.strip_prefix("--socket-fd=").map(str::to_owned))
        })
        .ok_or_else(|| io::Error::other("usage: pytty-host-agent --socket-fd=N"))?;
    let fd: i32 = value
        .parse()
        .map_err(|_| io::Error::other("--socket-fd takes a number"))?;
    // SAFETY: the descriptor was handed to this process for exactly this purpose.
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_deployment_is_the_link_next_to_this_one() {
        let info = "[Application]\nname=com.perkelelabs.PyTTY\n\n[Instance]\n\
                    app-path=/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/13528d9c/files\n";
        let app = app_path_in(info).unwrap();
        assert_eq!(
            installed_files(&app).unwrap(),
            Path::new("/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/active/files")
        );
        assert_eq!(
            app.join(TYTTYY_IN_APP),
            Path::new(
                "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/13528d9c/files/libexec/tyttyy"
            )
        );
        assert!(app_path_in("[Application]\napp-path=/x\n").is_err());
    }

    #[test]
    fn a_host_read_gives_the_output_or_gives_up() {
        let sh = |script: &str| {
            output_within(
                &["sh".as_ref(), "-c".as_ref(), script.as_ref()],
                Duration::from_secs(5),
            )
        };
        assert_eq!(sh("printf 'version = \"1\"'").unwrap(), b"version = \"1\"");
        assert!(sh("exit 1").is_err(), "a failure is no content");
        let start = std::time::Instant::now();
        let slow = output_within(
            &["sleep".as_ref(), "10".as_ref()],
            Duration::from_millis(200),
        );
        assert_eq!(slow.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(5), "the limit holds");
    }

    #[test]
    fn programs_of_the_user_start_through_flatpak_spawn() {
        let argv = ["code", "--goto", "/a b:1:1"].map(String::from);
        assert_eq!(
            on_host(&argv),
            ["flatpak-spawn", "--host", "code", "--goto", "/a b:1:1"]
        );
    }

    #[test]
    fn a_failed_start_says_why() {
        let status = |code| ExitStatus {
            code: Some(code),
            signal: None,
        };
        let missing = Some(Err(ProgramError::NotInPath("/usr/bin:/bin".into())));
        assert_eq!(
            start_failure(missing, status(1)),
            "the program is not in PATH"
        );
        let found = Some(Err(ProgramError::NotExecutable));
        assert_eq!(
            start_failure(found, status(1)),
            "the program is not executable"
        );
        // The program is there and failed, or nobody can look for it.
        for found in [
            Some(Ok("/usr/bin/xdg-open".into())),
            Some(Err(ProgramError::Unchecked("agent gone".into()))),
            None,
        ] {
            assert_eq!(start_failure(found, status(4)), "exit status 4");
        }
        let killed = ExitStatus {
            code: None,
            signal: Some(15),
        };
        assert_eq!(start_failure(None, killed), "signal 15");
    }
}
