//! Unix PTY: `posix_openpt`, and a child started with `posix_spawn` in a new session with
//! the PTY slave as its controlling terminal.
//!
//! `posix_spawn` instead of `fork`: forking a multithreaded process runs libSystem's
//! atfork handlers in the child, and on macOS those abort (the child dies with SIGKILL)
//! when another thread was initialising a library at that moment, e.g. CoreFoundation
//! state used by FSEvents. `posix_spawn` runs no code in the child before `exec`.
//!
//! The slave becomes the controlling terminal differently per system. glibc creates the
//! new session (`POSIX_SPAWN_SETSID`) before the file actions run, so on Linux opening the
//! slave as the child's stdin makes it the session's controlling terminal. macOS runs the
//! file actions first, so the session starts without one; there the child is a tiny exec
//! helper (`helper/ctty_exec.c`, built by `build.rs`) that claims the terminal
//! (`TIOCSCTTY`) and then runs the program.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rustix::fs::{Mode, OFlags};
use rustix::io::{Errno, FdFlags};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, WaitOptions};
use rustix::pty::OpenptFlags;
use rustix::termios::{self, InputModes, OptionalActions, Winsize};

use crate::{
    Command, ExitStatus, ProcessCommand, ProcessInfo, ProgramError, Pty, PtyMaster, PtyReader,
    PtySize, PtyWriter, process_env,
};

/// What a spawned process gets as stdin, stdout and stderr.
#[derive(Clone, Copy)]
pub(crate) enum Stdio<'a> {
    /// All three are this terminal (or `/dev/null`).
    Tty(&'a CStr),
    /// No input, `stdout` (an open descriptor of ours) as its output, and its errors
    /// appended to the file `stderr`.
    Service { stdout: RawFd, stderr: &'a CStr },
    /// No input, and this process's output and errors.
    Inherit,
}

pub(crate) fn spawn(command: &Command, size: PtySize) -> io::Result<Pty> {
    spawn_via(command, size, None)
}

/// [`spawn`] through `launcher`, a program that takes `--scope-exec PROGRAM ARGV0 ARG...`
/// and starts the program (Linux; macOS always uses its own helper).
pub(crate) fn spawn_via(
    command: &Command,
    size: PtySize,
    launcher: Option<&Path>,
) -> io::Result<Pty> {
    // macOS rejects O_CLOEXEC in posix_openpt, so set it right after (the child does not
    // inherit it either way: see `POSIX_SPAWN_CLOEXEC_DEFAULT` below).
    let master = open_master()?;
    rustix::io::fcntl_setfd(&master, FdFlags::CLOEXEC)?;
    set_nonblocking(&master)?;
    rustix::pty::grantpt(&master)?;
    rustix::pty::unlockpt(&master)?;
    let slave_path = rustix::pty::ptsname(&master, Vec::new())?;

    // UTF-8 aware line editing (backspace over multi-byte characters in cooked mode). The
    // child opens the slave itself; this descriptor only configures it.
    let slave = rustix::fs::open(
        slave_path.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mut attrs = termios::tcgetattr(&slave)?;
    attrs.input_modes |= InputModes::IUTF8;
    termios::tcsetattr(&slave, OptionalActions::Now, &attrs)?;
    termios::tcsetwinsize(&master, winsize(size))?;

    let pid = spawn_child(command, &slave_path, launcher)?;
    // Without the parent's copy, reads see end of file once the child side is gone.
    drop(slave);

    let (reader, writer) = (master.try_clone()?, master.try_clone()?);
    let child = Child {
        pid,
        wait_kind: WaitKind::Direct,
        reaped: Mutex::new(false),
        status: OnceLock::new(),
    };
    Ok(Pty {
        reader: PtyReader::new(File::from(reader)),
        writer: PtyWriter::file(File::from(writer)),
        master: PtyMaster(Master(master).into()),
        child: crate::Child(child.into()),
    })
}

/// The PTY never blocks its readers and writers ([`crate::PtyWriter::try_write`]); the
/// blocking ones wait with [`wait_ready`]. The flag is the open file's, so the reader and
/// writer duplicated from `fd` share it.
pub(crate) fn set_nonblocking(fd: impl std::os::fd::AsFd) -> io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(&fd)?;
    rustix::fs::fcntl_setfl(&fd, flags | OFlags::NONBLOCK)?;
    Ok(())
}

/// Wait until `file` can be read (`POLLIN`) or written (`POLLOUT`), or is closed, or
/// until `wake` (the read end of a pipe) can be read.
pub(crate) fn wait_ready(
    file: &File,
    events: libc::c_short,
    wake: Option<&OwnedFd>,
) -> io::Result<()> {
    let pollfd = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let mut fds = [
        pollfd(file.as_raw_fd(), events),
        pollfd(wake.map_or(-1, AsRawFd::as_raw_fd), libc::POLLIN),
    ];
    let count = if wake.is_some() { 2 } else { 1 };
    loop {
        // SAFETY: `count` valid pollfds, which outlive the call.
        if unsafe { libc::poll(fds.as_mut_ptr(), count, -1) } >= 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// A new PTY master. macOS hands out PTY numbers racily: while other processes open
/// `/dev/ptmx` at the same time, an open can fail with ENXIO, or with the kernel-internal
/// EREDRIVEOPEN (-6) once the kernel's own retries are used up. Both are retried here.
fn open_master() -> io::Result<OwnedFd> {
    const EREDRIVEOPEN: i32 = -6;
    let mut retries = 0;
    loop {
        match rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY) {
            Err(err)
                if retries < 8 && (err == Errno::NXIO || err.raw_os_error() == EREDRIVEOPEN) =>
            {
                retries += 1;
                std::thread::yield_now();
            }
            result => return Ok(result?),
        }
    }
}

/// `POSIX_SPAWN_SETSID`; the libc crate lacks it for Apple targets.
#[cfg(target_vendor = "apple")]
const POSIX_SPAWN_SETSID: libc::c_short = 0x0400;
#[cfg(not(target_vendor = "apple"))]
const POSIX_SPAWN_SETSID: libc::c_short = libc::POSIX_SPAWN_SETSID as libc::c_short;

/// macOS: the child inherits only the descriptors the file actions set up, whatever else
/// the app has open. Elsewhere every descriptor pytty opens is close-on-exec already.
#[cfg(target_vendor = "apple")]
const POSIX_SPAWN_CLOEXEC_DEFAULT: libc::c_short =
    libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short;
#[cfg(not(target_vendor = "apple"))]
const POSIX_SPAWN_CLOEXEC_DEFAULT: libc::c_short = 0;

#[cfg(target_vendor = "apple")]
unsafe extern "C" {
    /// The child keeps `fd` also with `POSIX_SPAWN_CLOEXEC_DEFAULT` (macOS 10.7 and later);
    /// the libc crate lacks it.
    fn posix_spawn_file_actions_addinherit_np(
        actions: *mut libc::posix_spawn_file_actions_t,
        fd: libc::c_int,
    ) -> libc::c_int;
}

/// Start the child with `tty` as its stdin, stdout, stderr and controlling terminal.
#[cfg_attr(target_os = "macos", allow(unused_variables))]
fn spawn_child(command: &Command, tty: &CStr, launcher: Option<&Path>) -> io::Result<Pid> {
    let environment = command.environment();
    let (program, argv0) = match command.program() {
        Some(program) => (program.to_owned(), program.to_owned()),
        None => {
            // The child's own `SHELL`: a session started for another process (the daemon's
            // client) runs that process's shell.
            let shell = user_shell(|key| env_var(&environment, key));
            let argv0 = login_argv0(&shell);
            (shell, argv0)
        }
    };
    let argv = std::iter::once(argv0.as_os_str())
        .chain(command.args.iter().map(OsString::as_os_str))
        .map(c_string)
        .collect::<io::Result<Vec<_>>>()?;
    let envp = env_strings(&environment)?;
    let cwd = command
        .working_dir()
        .map(|dir| c_string(dir.as_os_str()))
        .transpose()?;
    // Found here, so a missing program fails the spawn with the reason that `find_program`
    // gives (macOS: the helper runs the program).
    let found = resolve_program(
        &program,
        command.working_dir().as_deref(),
        child_path(&environment),
    )?;
    #[cfg(target_os = "macos")]
    let spawned = {
        let program = c_string(found.as_os_str())?;
        let spawn = |helper: &Path| {
            let helper = c_string(helper.as_os_str())?;
            let argv: Vec<CString> = [helper.clone(), program.clone()]
                .into_iter()
                .chain(argv.iter().cloned())
                .collect();
            posix_spawn_child(&helper, &argv, &envp, Stdio::Tty(tty), cwd.as_deref())
        };
        match CTTY_HELPER.get() {
            // A signed copy shipped with the app: never fall back to writing one.
            Some(helper) => spawn(helper),
            None => match spawn(&ctty_exec(false)?) {
                // The system cleaned the temporary directory since: write the helper again.
                Err(err) if err.kind() == io::ErrorKind::NotFound => spawn(&ctty_exec(true)?),
                result => result,
            },
        }
    };
    #[cfg(not(target_os = "macos"))]
    let spawned = {
        let program = c_string(found.as_os_str())?;
        match launcher {
            None => posix_spawn_child(&program, &argv, &envp, Stdio::Tty(tty), cwd.as_deref()),
            Some(launcher) => {
                let launcher = c_string(launcher.as_os_str())?;
                let argv: Vec<CString> =
                    [launcher.clone(), CString::from(c"--scope-exec"), program]
                        .into_iter()
                        .chain(argv)
                        .collect();
                posix_spawn_child(&launcher, &argv, &envp, Stdio::Tty(tty), cwd.as_deref())
            }
        }
    };
    spawned
}

/// Start a process in its own session with no terminal. Reap it off the UI thread.
pub(crate) fn spawn_detached(argv: &[String], env: &[(String, String)]) -> io::Result<()> {
    reap_in_background(start_detached(argv, env)?, |_| {})
}

/// How long a program of the user is watched for an error: one that cannot do its work (no
/// such file, no such app for `open -a`) ends at once.
pub(crate) const START_TIMEOUT: Duration = Duration::from_secs(3);

/// Like [`spawn_detached`]. `failed` gets the exit status, on another thread, of a process
/// that ends with an error within `limit`.
pub(crate) fn spawn_watched(
    argv: &[String],
    limit: Duration,
    failed: impl FnOnce(ExitStatus) + Send + 'static,
) -> io::Result<()> {
    let started = Instant::now();
    reap_in_background(start_detached(argv, &[])?, move |status| {
        if !status.success() && started.elapsed() < limit {
            failed(status);
        }
    })
}

fn start_detached(argv: &[String], env: &[(String, String)]) -> io::Result<Pid> {
    let argv = argv
        .iter()
        .map(|arg| c_string(OsStr::new(arg)))
        .collect::<io::Result<Vec<_>>>()?;
    let changes = env
        .iter()
        .map(|(key, value)| (OsStr::new(key), Some(OsStr::new(value))));
    let envp = env_strings(&environment(std::env::vars_os().collect(), changes))?;
    posix_spawn_child(&argv[0], &argv, &envp, Stdio::Tty(c"/dev/null"), None)
}

/// Start a long-lived helper in its own session, with this process's environment and `/`
/// as its directory: it outlives this process. `stdout` is where it reports that it is
/// ready; its errors are appended to the file `stderr`.
pub(crate) fn spawn_service(argv: &[OsString], stdout: RawFd, stderr: &Path) -> io::Result<()> {
    let argv = argv
        .iter()
        .map(|arg| c_string(arg))
        .collect::<io::Result<Vec<_>>>()?;
    let envp = env_strings(&std::env::vars_os().collect::<Vec<_>>())?;
    let stderr = c_string(stderr.as_os_str())?;
    let stdio = Stdio::Service {
        stdout,
        stderr: &stderr,
    };
    let pid = posix_spawn_child(&argv[0], &argv, &envp, stdio, Some(c"/"))?;
    reap_in_background(pid, |_| {})
}

/// Start `program` with `argv` in its own session, with this process's environment, output
/// and errors and `/` as its directory, and do not wait for it: this process is about to
/// exit, and the process that it started takes its place.
pub(crate) fn spawn_in_place(program: &Path, argv: &[OsString]) -> io::Result<()> {
    let argv = argv
        .iter()
        .map(|arg| c_string(arg))
        .collect::<io::Result<Vec<_>>>()?;
    let envp = env_strings(&std::env::vars_os().collect::<Vec<_>>())?;
    let program = c_string(program.as_os_str())?;
    posix_spawn_child(&program, &argv, &envp, Stdio::Inherit, Some(c"/")).map(drop)
}

/// Wait for a child nobody else waits for, so it does not stay a zombie, then call `ended`.
pub(crate) fn reap_in_background(
    pid: Pid,
    ended: impl FnOnce(ExitStatus) + Send + 'static,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("pytty-detached".into())
        .spawn(move || {
            if let Ok(status) = reap(pid) {
                ended(status);
            }
        })?;
    Ok(())
}

/// Wait for child `pid` that nothing else waits for, so it does not stay a zombie.
pub(crate) fn reap_pid(pid: u32) -> io::Result<ExitStatus> {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other(format!("{pid} is not a process id")))?;
    reap(pid)
}

fn reap(pid: Pid) -> io::Result<ExitStatus> {
    retry_eintr(|| rustix::process::waitpid(Some(pid), WaitOptions::empty()))?
        .map(|(_, status)| ExitStatus {
            code: status.exit_status(),
            signal: status.terminating_signal(),
        })
        .ok_or_else(|| io::Error::other("waitpid returned no status"))
}

fn env_strings(vars: &[(OsString, OsString)]) -> io::Result<Vec<CString>> {
    vars.iter()
        .map(|(key, value)| {
            let mut pair = key.clone();
            pair.push("=");
            pair.push(value);
            c_string(&pair)
        })
        .collect()
}

/// Where [`spawn`] finds the program of `command` (see [`crate::find_program`]).
pub(crate) fn find_program(command: &Command) -> Result<std::path::PathBuf, ProgramError> {
    let environment = command.environment();
    let Some(program) = command.program() else {
        return Ok(user_shell(|key| env_var(&environment, key)).into());
    };
    resolve_program(
        program,
        command.working_dir().as_deref(),
        child_path(&environment),
    )
}

/// The value of `key` in `environment`.
fn env_var(environment: &[(OsString, OsString)], key: &str) -> Option<OsString> {
    let var = environment.iter().find(|(k, _)| k == key);
    var.map(|(_, value)| value.clone())
}

/// The `PATH` of the child's environment.
fn child_path(environment: &[(OsString, OsString)]) -> Option<&OsStr> {
    environment
        .iter()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.as_os_str())
}

/// `posix_spawn` (`posix_spawnp` for a bare name) in a new session, with `stdio` as stdin,
/// stdout and stderr, signals at their defaults, and no other descriptors.
fn posix_spawn_child(
    program: &CStr,
    argv: &[CString],
    envp: &[CString],
    stdio: Stdio<'_>,
    cwd: Option<&CStr>,
) -> io::Result<Pid> {
    let mut attr = SpawnAttr::new()?;
    let flags = POSIX_SPAWN_SETSID
        | POSIX_SPAWN_CLOEXEC_DEFAULT
        | libc::POSIX_SPAWN_SETSIGDEF as libc::c_short
        | libc::POSIX_SPAWN_SETSIGMASK as libc::c_short;
    let mut actions = FileActions::new()?;
    // SAFETY: the attribute and action objects are initialized and outlive the calls; all
    // strings are NUL-terminated and alive until `posix_spawn` returns.
    unsafe {
        check(libc::posix_spawnattr_setflags(&mut attr.0, flags))?;
        // Signals the app ignores or blocks (Rust ignores SIGPIPE) must not leak into the
        // shell.
        let mut all = MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigfillset(all.as_mut_ptr());
        check(libc::posix_spawnattr_setsigdefault(
            &mut attr.0,
            all.as_ptr(),
        ))?;
        let mut none = MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigemptyset(none.as_mut_ptr());
        check(libc::posix_spawnattr_setsigmask(&mut attr.0, none.as_ptr()))?;

        let mut open = |fd, path: &CStr, flags| {
            check(libc::posix_spawn_file_actions_addopen(
                &mut actions.0,
                fd,
                path.as_ptr(),
                flags,
                0o600,
            ))
        };
        match stdio {
            Stdio::Tty(tty) => {
                open(0, tty, libc::O_RDWR)?;
                check(libc::posix_spawn_file_actions_adddup2(&mut actions.0, 0, 1))?;
                check(libc::posix_spawn_file_actions_adddup2(&mut actions.0, 0, 2))?;
            }
            Stdio::Service { stdout, stderr } => {
                open(0, c"/dev/null", libc::O_RDWR)?;
                open(2, stderr, libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND)?;
                check(libc::posix_spawn_file_actions_adddup2(
                    &mut actions.0,
                    stdout,
                    1,
                ))?;
            }
            Stdio::Inherit => {
                open(0, c"/dev/null", libc::O_RDONLY)?;
                #[cfg(target_vendor = "apple")]
                for fd in [1, 2] {
                    check(posix_spawn_file_actions_addinherit_np(&mut actions.0, fd))?;
                }
            }
        }
        // iOS has no such call, and an app there cannot start programs: its terminals are of
        // another machine.
        #[cfg(target_os = "ios")]
        if cwd.is_some() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        #[cfg(not(target_os = "ios"))]
        if let Some(cwd) = cwd {
            check(libc::posix_spawn_file_actions_addchdir_np(
                &mut actions.0,
                cwd.as_ptr(),
            ))?;
        }

        let argv_ptrs = null_terminated(argv);
        let envp_ptrs = null_terminated(envp);
        let spawn = if program.to_bytes().contains(&b'/') {
            libc::posix_spawn
        } else {
            libc::posix_spawnp
        };
        let mut pid: libc::pid_t = 0;
        check(spawn(
            &mut pid,
            program.as_ptr(),
            &actions.0,
            &attr.0,
            argv_ptrs.as_ptr(),
            envp_ptrs.as_ptr(),
        ))?;
        Pid::from_raw(pid).ok_or_else(|| io::Error::other("posix_spawn returned no pid"))
    }
}

/// macOS: the exec helper, built for this target by `build.rs`.
#[cfg(target_os = "macos")]
const CTTY_EXEC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pytty-ctty-exec"));

/// macOS: an exec helper installed with the app (e.g. `PyTTY.app/Contents/Helpers`).
#[cfg(target_os = "macos")]
static CTTY_HELPER: OnceLock<std::path::PathBuf> = OnceLock::new();

/// macOS: use `path` as the exec helper for every spawn in this process, instead of the
/// embedded copy written under the temporary directory. A notarized app bundle must call this
/// before its first spawn: Gatekeeper may refuse an unsigned executable the app writes itself.
/// Fails if `path` is not an executable file, or if a helper was already set.
#[cfg(target_os = "macos")]
pub fn set_ctty_helper(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = path.metadata()?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not an executable file", path.display()),
        ));
    }
    CTTY_HELPER
        .set(path.to_path_buf())
        .map_err(|_| io::Error::new(io::ErrorKind::AlreadyExists, "ctty helper already set"))
}

/// The helper [`set_ctty_helper`] installed, for a daemon started from here to use too.
#[cfg(target_os = "macos")]
pub(crate) fn ctty_helper() -> Option<std::path::PathBuf> {
    CTTY_HELPER.get().cloned()
}

/// The exec helper on disk, written once per process (again with `refresh`): in a private
/// directory of the per-user temporary directory, named by its contents.
#[cfg(target_os = "macos")]
fn ctty_exec(refresh: bool) -> io::Result<std::path::PathBuf> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};

    static WRITTEN: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
    let mut written = WRITTEN.lock();
    if let Some(path) = written.as_ref().filter(|_| !refresh) {
        return Ok(path.clone());
    }
    let uid = rustix::process::getuid().as_raw();
    let dir = std::env::temp_dir().join(format!("pytty-{uid}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
        _ => {}
    }
    // Only a directory of our own that nobody else can write into.
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a private directory", dir.display()),
        ));
    }
    // FNV-1a: a new build gets a new name, so running sessions keep theirs.
    let hash = CTTY_EXEC
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let path = dir.join(format!("ctty-exec-{hash:016x}"));
    if std::fs::read(&path).ok().as_deref() != Some(CTTY_EXEC) {
        let temporary = dir.join(format!("ctty-exec.{}.tmp", std::process::id()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o700)
            .open(&temporary)?;
        file.write_all(CTTY_EXEC)?;
        drop(file);
        std::fs::rename(&temporary, &path)?;
    }
    *written = Some(path.clone());
    Ok(path)
}

/// `program` as `posix_spawnp` would find it: a path with a `/` as it is (relative to the
/// working directory the child gets), a bare name on `path` (the child's `PATH`).
fn resolve_program(
    program: &OsStr,
    cwd: Option<&Path>,
    path: Option<&OsStr>,
) -> Result<std::path::PathBuf, ProgramError> {
    if program.is_empty() {
        return Err(ProgramError::Empty);
    }
    let in_cwd = |candidate: &Path| match cwd {
        Some(cwd) if candidate.is_relative() => cwd.join(candidate),
        _ => candidate.to_owned(),
    };
    if program.as_bytes().contains(&b'/') {
        let program = Path::new(program);
        return runnable(&in_cwd(program)).map(|()| program.to_owned());
    }
    let path = path.unwrap_or(OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin"));
    std::env::split_paths(path)
        .map(|dir| in_cwd(&dir.join(program)))
        .find(|candidate| runnable(candidate).is_ok())
        .ok_or_else(|| ProgramError::NotInPath(path.to_string_lossy().into_owned()))
}

/// Whether this user can execute the file at `path`.
fn runnable(path: &Path) -> Result<(), ProgramError> {
    let meta = path.metadata().map_err(|err| match err.kind() {
        io::ErrorKind::PermissionDenied => ProgramError::NotExecutable,
        _ => ProgramError::NotFound,
    })?;
    if meta.is_dir() {
        return Err(ProgramError::Directory);
    }
    if meta.is_file() && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok() {
        Ok(())
    } else {
        Err(ProgramError::NotExecutable)
    }
}

/// `vars` with the command's changes applied in order.
pub(crate) fn environment<'a>(
    mut vars: Vec<(OsString, OsString)>,
    changes: impl Iterator<Item = (&'a OsStr, Option<&'a OsStr>)>,
) -> Vec<(OsString, OsString)> {
    for (key, value) in changes {
        vars.retain(|(k, _)| k != key);
        if let Some(value) = value {
            vars.push((key.to_owned(), value.to_owned()));
        }
    }
    vars
}

fn c_string(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} contains a NUL byte", s.to_string_lossy()),
        )
    })
}

fn null_terminated(strings: &[CString]) -> Vec<*mut libc::c_char> {
    strings
        .iter()
        .map(|s| s.as_ptr().cast_mut())
        .chain(std::iter::once(std::ptr::null_mut()))
        .collect()
}

/// posix_spawn functions return an error number instead of setting `errno`.
fn check(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(rc))
    }
}

struct SpawnAttr(libc::posix_spawnattr_t);

impl SpawnAttr {
    fn new() -> io::Result<Self> {
        let mut attr = MaybeUninit::<libc::posix_spawnattr_t>::uninit();
        // SAFETY: initializes `attr`; on success it is valid until destroyed in Drop.
        unsafe {
            check(libc::posix_spawnattr_init(attr.as_mut_ptr()))?;
            Ok(Self(attr.assume_init()))
        }
    }
}

impl Drop for SpawnAttr {
    fn drop(&mut self) {
        // SAFETY: initialized in `new`.
        unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
    }
}

struct FileActions(libc::posix_spawn_file_actions_t);

impl FileActions {
    fn new() -> io::Result<Self> {
        let mut actions = MaybeUninit::<libc::posix_spawn_file_actions_t>::uninit();
        // SAFETY: initializes `actions`; on success it is valid until destroyed in Drop.
        unsafe {
            check(libc::posix_spawn_file_actions_init(actions.as_mut_ptr()))?;
            Ok(Self(actions.assume_init()))
        }
    }
}

impl Drop for FileActions {
    fn drop(&mut self) {
        // SAFETY: initialized in `new`.
        unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

/// A leading dash in `argv[0]` makes a shell a login shell.
fn login_argv0(shell: &OsStr) -> OsString {
    let mut argv0 = OsString::from("-");
    argv0.push(Path::new(shell).file_name().unwrap_or(shell));
    argv0
}

pub(crate) fn default_shell_program() -> OsString {
    user_shell(|key| std::env::var_os(key))
}

/// `$SHELL` (looked up with `var`), else the login shell from the password database, else
/// `/bin/sh`.
fn user_shell(var: impl Fn(&str) -> Option<OsString>) -> OsString {
    var("SHELL")
        .filter(|shell| Path::new(shell).is_absolute())
        .or_else(passwd_shell)
        .unwrap_or_else(|| "/bin/sh".into())
}

fn passwd_shell() -> Option<OsString> {
    let mut passwd = MaybeUninit::<libc::passwd>::uninit();
    let mut buf = vec![0 as libc::c_char; 1024];
    let mut result = std::ptr::null_mut();
    loop {
        // SAFETY: all pointers are valid for the given buffer sizes.
        let rc = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                passwd.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        break;
    }
    // SAFETY: getpwuid_r succeeded, so `passwd` is initialized and `pw_shell` points into
    // `buf`, which is still alive.
    let shell = unsafe { CStr::from_ptr(passwd.assume_init().pw_shell) };
    (!shell.is_empty()).then(|| OsStr::from_bytes(shell.to_bytes()).to_owned())
}

pub(crate) fn winsize(size: PtySize) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.cols.saturating_mul(size.cell_width),
        ws_ypixel: size.rows.saturating_mul(size.cell_height),
    }
}

pub(crate) struct Master(OwnedFd);

impl Master {
    /// A master that a daemon kept through an `exec` of itself.
    pub(crate) fn from_fd(fd: OwnedFd) -> Self {
        Self(fd)
    }

    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        Ok(termios::tcsetwinsize(&self.0, winsize(size))?)
    }

    pub(crate) fn foreground_process(&self, _shell: u32) -> Option<ProcessInfo> {
        foreground_process(&self.0)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn foreground_group_names(&self) -> Option<Vec<String>> {
        foreground_group_names(&self.0)
    }

    pub(crate) fn process_command(&self, pid: u32) -> Option<ProcessCommand> {
        process_command(pid)
    }

    pub(crate) fn process_is_descendant(&self, pid: u32, ancestor: u32) -> bool {
        process_is_descendant(pid, ancestor)
    }
}

/// How process `pid` was started on this machine, with its environment diffed against
/// this process's baseline environment (which is the host environment in the Flatpak
/// host agent and persistent daemon).
#[cfg(target_vendor = "apple")]
pub(crate) fn process_command(pid: u32) -> Option<ProcessCommand> {
    let buf = procargs2(pid)?;
    let parsed = process_env::parse_procargs2(&buf)?;
    let baseline = process_env::current_env_baseline();
    let (env, mut env_remove) = process_env::diff_env(&parsed.env, &baseline, false);
    // If the environment block was truncated at 1 MiB or omitted by macOS SIP
    // (platform binaries return only argv), missing keys are unknown rather than unset.
    if !parsed.env_terminated {
        env_remove.clear();
    }
    Some(ProcessCommand {
        argv: parsed.argv,
        exe: parsed.exe,
        env,
        env_remove,
    })
}

/// The name in `argv[0]` of process `pid` ([`argv0_name`]): the name that it was started
/// by (a symlink's own name) or the title that it set (`pi` that node runs).
#[cfg(target_vendor = "apple")]
pub(crate) fn process_argv0_name(pid: u32) -> Option<String> {
    let argv = process_env::parse_procargs2(&procargs2(pid)?)?.argv;
    let name = argv0_name(argv.first()?);
    (!name.is_empty()).then(|| name.to_owned())
}

/// The last component of `argv0` when it is a path (it starts with `/` or `.`), else all
/// of it: a process title can have a `/` in its text (`pi - fix /tmp/claude`).
#[cfg(target_vendor = "apple")]
fn argv0_name(argv0: &str) -> &str {
    if argv0.starts_with(['/', '.']) {
        argv0.rsplit('/').next().unwrap_or(argv0)
    } else {
        argv0
    }
}

/// The `sysctl(CTL_KERN, KERN_PROCARGS2, pid)` buffer of process `pid`, at most 1 MiB.
#[cfg(target_vendor = "apple")]
fn procargs2(pid: u32) -> Option<Vec<u8>> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut argmax: libc::c_int = 0;
    let mut argmax_size = std::mem::size_of::<libc::c_int>();
    let mut argmax_mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: valid MIB and writable output buffer.
    let initial = if unsafe {
        libc::sysctl(
            argmax_mib.as_mut_ptr(),
            2,
            (&raw mut argmax).cast(),
            &raw mut argmax_size,
            std::ptr::null_mut(),
            0,
        )
    } == 0
        && argmax > 0
    {
        usize::try_from(argmax)
            .unwrap_or(262_144)
            .clamp(4096, 1 << 20)
    } else {
        262_144
    };

    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut cap = initial;
    let mut buf = vec![0u8; cap];
    let len = loop {
        let mut size = cap;
        // SAFETY: valid MIB and writable buffer of `size` bytes.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            break size.min(buf.len());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOMEM) && cap < (1 << 20) {
            cap = (cap * 2).min(1 << 20);
            buf.resize(cap, 0);
            continue;
        }
        return None;
    };
    buf.truncate(len);
    Some(buf)
}

/// How process `pid` was started on this machine, with its environment diffed against
/// this process's baseline environment (which is the host environment in the Flatpak
/// host agent and persistent daemon).
#[cfg(not(target_vendor = "apple"))]
pub(crate) fn process_command(pid: u32) -> Option<ProcessCommand> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let argv = process_env::parse_proc_cmdline(&cmdline)?;
    // Requiring `/proc/<pid>/environ` to be readable also prevents capturing processes
    // owned by another user or setuid binaries. A 0-byte environ indicates a mid-execve
    // or exiting process: skip it rather than emitting every baseline variable as removed.
    let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    if environ.is_empty() {
        return None;
    }
    let raw_env = process_env::parse_proc_environ(&environ);
    let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .filter(|path| !path.to_string_lossy().ends_with(" (deleted)"));
    let baseline = process_env::current_env_baseline();
    let (env, env_remove) = process_env::diff_env(&raw_env, &baseline, false);
    Some(ProcessCommand {
        argv,
        exe,
        env,
        env_remove,
    })
}

/// The leader of the foreground process group of the terminal behind `master`.
pub(crate) fn foreground_process(master: &OwnedFd) -> Option<ProcessInfo> {
    // Not rustix's: it asserts a positive group, and macOS reports 0 before the
    // session has one.
    // SAFETY: the descriptor is open for the lifetime of `master`.
    let group = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
    let pid = u32::try_from(group).ok().filter(|&pid| pid > 0)?;
    Some(ProcessInfo {
        pid,
        name: process_name(pid)?,
    })
}

#[cfg(not(target_vendor = "apple"))]
fn parse_stat_pgrp(stat: &str) -> Option<u32> {
    let close = stat.rfind(')')?;
    let rest = stat.get(close + 1..)?;
    rest.split_ascii_whitespace().nth(2)?.parse::<u32>().ok()
}

#[cfg(target_os = "linux")]
fn process_pgrp(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat_pgrp(&stat)
}

#[cfg(target_os = "linux")]
fn process_group_names(leader: u32) -> Option<Vec<String>> {
    use std::collections::{HashSet, VecDeque};

    let mut names = vec![process_name(leader)?];
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(leader);
    queue.push_back(leader);

    while let Some(pid) = queue.pop_front() {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            continue;
        };
        for entry in tasks.flatten() {
            let Ok(children) = std::fs::read_to_string(entry.path().join("children")) else {
                continue;
            };
            for child in children
                .split_ascii_whitespace()
                .filter_map(|s| s.parse::<u32>().ok())
            {
                if visited.len() >= 64 {
                    return Some(names);
                }
                if !visited.insert(child) {
                    continue;
                }
                if process_pgrp(child) != Some(leader) {
                    continue;
                }
                if let Some(name) = process_name(child)
                    && !names.contains(&name)
                {
                    names.push(name);
                }
                queue.push_back(child);
            }
        }
    }
    Some(names)
}

#[cfg(target_os = "linux")]
pub(crate) fn foreground_group_names(master: &OwnedFd) -> Option<Vec<String>> {
    // SAFETY: the descriptor is open for the lifetime of `master`.
    let group = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
    let pid = u32::try_from(group).ok().filter(|&pid| pid > 0)?;
    process_group_names(pid)
}

/// The size the terminal behind `master` has now.
pub(crate) fn terminal_size(master: &OwnedFd) -> io::Result<PtySize> {
    let size = termios::tcgetwinsize(master)?;
    let per_cell = |pixels: u16, cells: u16| pixels.checked_div(cells).unwrap_or(0);
    Ok(PtySize {
        cols: size.ws_col,
        rows: size.ws_row,
        cell_width: per_cell(size.ws_xpixel, size.ws_col),
        cell_height: per_cell(size.ws_ypixel, size.ws_row),
    })
}

#[cfg(target_os = "macos")]
fn process_name(pid: u32) -> Option<String> {
    let mut name = [0u8; 256];
    // SAFETY: the buffer is valid for its whole length, which is passed along.
    let len = unsafe {
        libc::proc_name(
            i32::try_from(pid).ok()?,
            name.as_mut_ptr().cast(),
            u32::try_from(name.len()).ok()?,
        )
    };
    let len = usize::try_from(len).ok().filter(|&len| len > 0)?;
    Some(String::from_utf8_lossy(&name[..len]).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn process_name(pid: u32) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned())
}

#[cfg(target_os = "macos")]
pub(crate) fn process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    // SAFETY: `info` is a writable `proc_vnodepathinfo` of the size passed.
    let written = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the kernel filled the whole struct.
    let info = unsafe { info.assume_init() };
    let path: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .iter()
        .flatten()
        .map(|&c| c.cast_unsigned())
        .take_while(|&b| b != 0)
        .collect();
    (!path.is_empty()).then(|| std::path::PathBuf::from(OsStr::from_bytes(&path)))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

pub(crate) fn hostname() -> Option<String> {
    let uname = rustix::system::uname();
    let name = uname.nodename().to_string_lossy().into_owned();
    (!name.is_empty()).then_some(name)
}

pub(crate) struct Child {
    pid: Pid,
    wait_kind: WaitKind,
    /// Set (under the lock) when the child has been reaped, after which its pid may be
    /// recycled and must not be signalled.
    reaped: Mutex<bool>,
    status: OnceLock<ExitStatus>,
}

enum WaitKind {
    /// Direct child process (reaped via `waitid`/`waitpid`).
    Direct,
    /// Process adopted across a non-parent boundary via `SCM_RIGHTS`. We cannot call
    /// `waitpid` (`ECHILD`), so exit is detected via PTY master hangup or process lookup.
    External(OwnedFd),
}

impl Child {
    /// A child of this process that an earlier image of it started (a daemon that replaced
    /// itself with `exec` keeps its children). An error when `pid` is not a child of this
    /// process.
    pub(crate) fn adopt(pid: u32) -> io::Result<Self> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::other(format!("{pid} is not a process id")))?;
        // Neither waits nor reaps: only ECHILD matters.
        retry_eintr(|| {
            rustix::process::waitid(
                WaitId::Pid(pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
            )
        })?;
        Ok(Self {
            pid,
            wait_kind: WaitKind::Direct,
            reaped: Mutex::new(false),
            status: OnceLock::new(),
        })
    }

    /// Adopt a process that is not our direct child (for live handoff from another daemon).
    pub(crate) fn adopt_external(pid: u32, master: OwnedFd) -> io::Result<Self> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::other(format!("{pid} is not a process id")))?;
        Ok(Self {
            pid,
            wait_kind: WaitKind::External(master),
            reaped: Mutex::new(false),
            status: OnceLock::new(),
        })
    }

    pub(crate) fn is_external(&self) -> bool {
        matches!(self.wait_kind, WaitKind::External(_))
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid.as_raw_pid().unsigned_abs()
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status.get() {
            return Ok(*status);
        }
        let status = match &self.wait_kind {
            WaitKind::Direct => {
                // Block without reaping: a zombie keeps its pid, so `hangup` stays safe until
                // `reaped` is set below.
                retry_eintr(|| {
                    rustix::process::waitid(
                        WaitId::Pid(self.pid),
                        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
                    )
                })?;
                let mut reaped = self.reaped.lock();
                let status = reap(self.pid)?;
                *reaped = true;
                status
            }
            WaitKind::External(master) => {
                loop {
                    let mut pfd = libc::pollfd {
                        fd: master.as_raw_fd(),
                        events: 0,
                        revents: 0,
                    };
                    // SAFETY: valid single pollfd on stack for open `master`.
                    let rc = unsafe { libc::poll(&mut pfd, 1, 250) };
                    if rc > 0
                        && (pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0
                    {
                        break;
                    }
                    if !process_exists(self.pid()) {
                        break;
                    }
                }
                *self.reaped.lock() = true;
                ExitStatus {
                    code: None,
                    signal: None,
                }
            }
        };
        Ok(*self.status.get_or_init(|| status))
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        self.status.get().copied()
    }

    /// Keeps the child from being reaped while the guard lives; `None` when it is reaped
    /// already. A daemon that replaces itself holds each child, so that no exit status
    /// goes to a thread that its `exec` ends.
    pub(crate) fn hold(&self) -> Option<parking_lot::MutexGuard<'_, bool>> {
        let reaped = self.reaped.lock();
        (!*reaped).then_some(reaped)
    }

    pub(crate) fn hangup(&self) -> io::Result<()> {
        let reaped = self.reaped.lock();
        if *reaped {
            return Ok(());
        }
        // The child is a session leader, so its pid is also its process group id.
        match rustix::process::kill_process_group(self.pid, Signal::HUP) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(err) => Err(err.into()),
        }
    }
}

/// Hang up process group `pid` without a [`Child`] to say whether it was reaped: for a
/// process that another process waits for.
pub(crate) fn hangup_group(pid: u32) -> io::Result<()> {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return Ok(());
    };
    match rustix::process::kill_process_group(pid, Signal::HUP) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// Whether process `pid` still exists (a zombie counts).
pub(crate) fn process_exists(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return false;
    };
    !matches!(rustix::process::test_kill_process(pid), Err(Errno::SRCH))
}

#[cfg(not(target_os = "macos"))]
fn parse_proc_stat_ppid(stat: &str) -> Option<u32> {
    let close = stat.rfind(')')?;
    let rest = stat.get(close + 1..)?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next()?;
    if matches!(state, "Z" | "X" | "x") {
        return None;
    }
    fields.next()?.parse::<u32>().ok()
}

#[cfg(not(target_os = "macos"))]
fn process_parent_alive(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_proc_stat_ppid(&stat)
}

#[cfg(target_os = "macos")]
fn process_parent_alive(pid: u32) -> Option<u32> {
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: `info` is a writable `proc_bsdinfo` of the size passed.
    let written = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the kernel filled the whole struct.
    let info = unsafe { info.assume_init() };
    // SZOMB = 5 on Darwin: a zombie is no longer running.
    if info.pbi_status == 5 {
        return None;
    }
    Some(info.pbi_ppid)
}

/// Whether `pid` is `ancestor` or a live non-zombie descendant of `ancestor`.
pub(crate) fn process_is_descendant(pid: u32, ancestor: u32) -> bool {
    if pid == 0 || ancestor == 0 {
        return false;
    }
    let mut cur = pid;
    for _ in 0..64 {
        let Some(ppid) = process_parent_alive(cur) else {
            return false;
        };
        if cur == ancestor {
            return true;
        }
        if ppid <= 1 || ppid == cur {
            return false;
        }
        cur = ppid;
    }
    false
}

fn retry_eintr<T>(mut f: impl FnMut() -> rustix::io::Result<T>) -> io::Result<T> {
    loop {
        match f() {
            Err(Errno::INTR) => continue,
            result => return Ok(result?),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[cfg(target_vendor = "apple")]
    #[test]
    fn the_name_in_argv0_is_the_last_component_of_a_path_only() {
        assert_eq!(argv0_name("/opt/homebrew/bin/antigravity"), "antigravity");
        assert_eq!(argv0_name("./claude"), "claude");
        assert_eq!(argv0_name("claude"), "claude");
        // A title with a slash in its text stays whole.
        assert_eq!(argv0_name("pi - fix /tmp/claude"), "pi - fix /tmp/claude");
    }

    #[test]
    fn login_shell_argv0() {
        assert_eq!(login_argv0(OsStr::new("/bin/zsh")), "-zsh");
        assert_eq!(login_argv0(OsStr::new("fish")), "-fish");
    }

    /// Returns a shell executable whose environment is readable by `process_command`
    /// (on macOS, SIP omits the environment of `/bin/sh` from `KERN_PROCARGS2`, so we use
    /// an ad-hoc-signed copy in a temporary directory, as real user tools are not SIP).
    fn env_readable_sh(dir: &Path) -> String {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // `/bin/sh` is a stub that execs `/bin/bash` (SIP-protected); copy `/bin/bash`.
            let copy = dir.join("sh");
            std::fs::write(&copy, std::fs::read("/bin/bash").unwrap()).unwrap();
            std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();
            let output = std::process::Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&copy)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "codesign failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            copy.to_string_lossy().into_owned()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = dir;
            "/bin/sh".to_owned()
        }
    }

    #[test]
    fn reads_child_process_command_and_env_diff() {
        use std::io::BufRead as _;

        let dir = std::env::temp_dir().join(format!("pytty-pty-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sh = env_readable_sh(&dir);

        let mut child = std::process::Command::new(&sh)
            .args(["-c", "echo ready; sleep 30; true"])
            .env("CLAUDE_CONFIG_DIR", "/tmp/cfg-alpha")
            .env("PYTTY_PANE", "999")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        let captured = process_command(child.id()).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            captured.argv,
            vec![sh.as_str(), "-c", "echo ready; sleep 30; true"]
        );
        assert!(
            captured
                .env
                .contains(&("CLAUDE_CONFIG_DIR".to_owned(), "/tmp/cfg-alpha".to_owned())),
            "{captured:?}"
        );
        assert!(
            !captured.env.iter().any(|(k, _)| k == "PYTTY_PANE"),
            "{captured:?}"
        );
        assert!(captured.exe.is_some());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn sip_binary_omitted_env_does_not_mark_baseline_removed() {
        use std::io::BufRead as _;

        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "echo ready; sleep 30; true"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        let captured = process_command(child.id()).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(
            captured.argv,
            vec!["/bin/sh", "-c", "echo ready; sleep 30; true"]
        );
        assert!(
            !captured
                .env_remove
                .iter()
                .any(|k| k == "PATH" || k == "HOME"),
            "omitted env must not mark baseline vars removed: {:?}",
            captured.env_remove
        );
    }

    /// `echo` as the launcher prints the arguments that the launcher gets.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_launcher_gets_the_scope_exec_argument_form() {
        use std::io::Read;

        let command = Command::new("/bin/echo").args(["a b"]);
        let mut pty =
            spawn_via(&command, PtySize::new(80, 24), Some(Path::new("/bin/echo"))).unwrap();
        let mut output = String::new();
        // The read ends with an error once the child is gone, after it wrote everything.
        let _ = pty.reader.read_to_string(&mut output);
        assert_eq!(output.trim(), "--scope-exec /bin/echo /bin/echo a b");
    }

    #[test]
    fn a_watched_program_reports_an_early_failure() {
        use std::sync::mpsc::{RecvTimeoutError, channel};

        let run = |script: &str, limit: Duration| {
            let (sender, receiver) = channel();
            let argv = ["/bin/sh", "-c", script].map(String::from);
            spawn_watched(&argv, limit, move |status| sender.send(status).unwrap()).unwrap();
            // The sender goes when the program has ended.
            receiver.recv_timeout(Duration::from_secs(10))
        };
        let long = Duration::from_secs(60);
        assert_eq!(run("exit 3", long).map(|status| status.code), Ok(Some(3)));
        let killed = run("kill -TERM $$", long).map(|status| status.signal);
        assert_eq!(killed, Ok(Some(libc::SIGTERM)));
        assert_eq!(run("exit 0", long), Err(RecvTimeoutError::Disconnected));
        let late = run("sleep 0.1; exit 3", Duration::from_millis(1));
        assert_eq!(late, Err(RecvTimeoutError::Disconnected));
        assert!(spawn_watched(&["/no/such/program".into()], long, |_| {}).is_err());
    }

    #[test]
    fn user_shell_is_absolute() {
        assert!(Path::new(&default_shell_program()).is_absolute());
        assert_eq!(
            user_shell(|_| Some("/bin/pytty-sh".into())),
            "/bin/pytty-sh"
        );
    }

    #[test]
    fn finds_programs_or_says_why_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pytty-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for (name, mode) in [("tool", 0o755), ("notes", 0o644)] {
            std::fs::write(dir.join(name), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(mode))
                .unwrap();
        }
        let find = |program: &str, cwd: Option<&Path>, path: Option<&str>| {
            resolve_program(OsStr::new(program), cwd, path.map(OsStr::new))
        };
        let tool = dir.join("tool");
        let dir_path = dir.to_str().unwrap();

        assert_eq!(find(tool.to_str().unwrap(), None, None), Ok(tool.clone()));
        assert_eq!(
            find("sub/../tool", Some(&dir), None),
            Ok(PathBuf::from("sub/../tool")),
            "a relative path is in the child's working directory"
        );
        let search = format!("/no/such/dir:{dir_path}");
        assert_eq!(find("tool", None, Some(&search)), Ok(tool));
        assert_eq!(find("", None, None), Err(ProgramError::Empty));
        assert_eq!(
            find(&format!("{dir_path}/missing"), None, None),
            Err(ProgramError::NotFound)
        );
        assert_eq!(find(dir_path, None, None), Err(ProgramError::Directory));
        assert_eq!(
            find(&format!("{dir_path}/notes"), None, None),
            Err(ProgramError::NotExecutable)
        );
        assert_eq!(
            find("notes", None, Some(dir_path)),
            Err(ProgramError::NotInPath(dir_path.to_owned())),
            "a file without execute permission is not a program in PATH"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn proc_stat_ppid_parser_handles_parens_and_zombies() {
        assert_eq!(parse_proc_stat_ppid("42 (a (b) c) S 10 42 42 0"), Some(10));
        assert_eq!(parse_proc_stat_ppid("42 (sleep) Z 10 42 42 0"), None);
        assert_eq!(parse_proc_stat_ppid("42 (sleep) X 10 42 42 0"), None);
        assert_eq!(parse_proc_stat_ppid("bad"), None);
    }

    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn proc_stat_pgrp_parser_handles_spaces_and_parens() {
        assert_eq!(parse_stat_pgrp("42 (foo (bar)) S 10 99 42 0"), Some(99));
        assert_eq!(parse_stat_pgrp("42 (sleep) S 10 42 42 0"), Some(42));
        assert_eq!(parse_stat_pgrp("42 (sleep) S 10"), None);
        assert_eq!(parse_stat_pgrp("bad"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_group_names_includes_wrapper_and_child() {
        use std::os::unix::process::CommandExt as _;

        let mut group_leader = unsafe {
            std::process::Command::new("/bin/sh")
                .args(["-c", "sleep 30; :"])
                .pre_exec(|| {
                    if libc::setpgid(0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                })
                .spawn()
                .unwrap()
        };
        let pgid = group_leader.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut found = Vec::new();
        while std::time::Instant::now() < deadline {
            if let Some(names) = process_group_names(pgid) {
                found = names;
                if found.iter().any(|n| n == "sh") && found.iter().any(|n| n == "sleep") {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = rustix::process::kill_process_group(
            Pid::from_raw(i32::try_from(pgid).unwrap()).unwrap(),
            Signal::KILL,
        );
        let _ = group_leader.wait();
        assert!(
            found.iter().any(|n| n == "sh") && found.iter().any(|n| n == "sleep"),
            "expected sh and sleep in {found:?}"
        );
    }

    #[test]
    fn detects_live_descendant_processes() {
        use std::io::BufRead as _;

        let self_pid = std::process::id();
        assert!(process_is_descendant(self_pid, self_pid));
        assert!(!process_is_descendant(0, self_pid));
        assert!(!process_is_descendant(self_pid, 0));

        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30 & echo $!; wait"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let grandchild: u32 = line.trim().parse().unwrap();
        let child_pid = child.id();

        assert!(process_is_descendant(child_pid, self_pid));
        assert!(process_is_descendant(grandchild, child_pid));
        assert!(process_is_descendant(grandchild, self_pid));
        assert!(!process_is_descendant(self_pid, child_pid));

        let _ = rustix::process::kill_process(
            Pid::from_raw(i32::try_from(grandchild).unwrap()).unwrap(),
            Signal::KILL,
        );
        let _ = child.kill();
        let _ = child.wait();
        assert!(!process_is_descendant(child_pid, self_pid));
    }
}
