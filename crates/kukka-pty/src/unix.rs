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
    Command, ExitStatus, ProcessFacts, ProcessInfo, ProgramError, Pty, PtyMaster, PtyReader,
    PtySize, PtyWriter,
};

/// What a spawned process gets as stdin, stdout and stderr.
#[derive(Clone, Copy)]
pub(crate) enum Stdio<'a> {
    /// All three are this terminal (or `/dev/null`).
    Tty(&'a CStr),
    /// No input, `stdout` (an open descriptor of ours) as its output, and its errors
    /// appended to the file `stderr`.
    Service { stdout: RawFd, stderr: &'a CStr },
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
        reaped: Mutex::new(false),
        status: OnceLock::new(),
    };
    Ok(Pty {
        reader: PtyReader::new(File::from(reader)),
        writer: PtyWriter(File::from(writer)),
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
/// the app has open. Elsewhere every descriptor kukka opens is close-on-exec already.
#[cfg(target_vendor = "apple")]
const POSIX_SPAWN_CLOEXEC_DEFAULT: libc::c_short =
    libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short;
#[cfg(not(target_vendor = "apple"))]
const POSIX_SPAWN_CLOEXEC_DEFAULT: libc::c_short = 0;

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

/// Wait for a child nobody else waits for, so it does not stay a zombie, then call `ended`.
fn reap_in_background(pid: Pid, ended: impl FnOnce(ExitStatus) + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name("kukka-detached".into())
        .spawn(move || {
            if let Ok(status) = reap(pid) {
                ended(status);
            }
        })?;
    Ok(())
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
        }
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
const CTTY_EXEC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/kukka-ctty-exec"));

/// macOS: an exec helper installed with the app (e.g. `Kukka.app/Contents/Helpers`).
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
    let dir = std::env::temp_dir().join(format!("kukka-{uid}"));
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
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        Ok(termios::tcsetwinsize(&self.0, winsize(size))?)
    }

    pub(crate) fn foreground_process(&self, _shell: u32) -> Option<ProcessInfo> {
        foreground_process(&self.0)
    }

    #[expect(clippy::unnecessary_wraps, reason = "the remote form can fail")]
    pub(crate) fn process_facts(&self, shell: u32, pid: u32) -> io::Result<Option<ProcessFacts>> {
        Ok(process_facts(shell, pid))
    }

    #[expect(clippy::unnecessary_wraps, reason = "the remote form can fail")]
    pub(crate) fn process_start(&self, pid: u32) -> io::Result<Option<u64>> {
        Ok(process_start(pid))
    }
}

/// [`crate::PtyMaster::process_start`] as this machine sees it.
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    process_entry(pid).map(|entry| entry.start)
}

/// [`crate::PtyMaster::process_facts`] as this machine sees it.
pub(crate) fn process_facts(shell: u32, pid: u32) -> Option<ProcessFacts> {
    let entry = process_entry(pid)?;
    let (mut current, mut parent, mut depth) = (pid, entry.parent, None);
    // Bounded: recycled pids can make the parent links loop.
    for steps in 0..64 {
        if current == shell {
            depth = Some(steps);
            break;
        }
        if current <= 1 {
            break;
        }
        current = parent;
        parent = process_entry(current).map_or(0, |entry| entry.parent);
    }
    Some(ProcessFacts {
        start: entry.start,
        same_user: entry.uid == rustix::process::geteuid().as_raw(),
        depth,
    })
}

/// A running process: its parent, its effective user and when it started.
struct ProcessEntry {
    parent: u32,
    uid: u32,
    start: u64,
}

#[cfg(target_vendor = "apple")]
fn process_entry(pid: u32) -> Option<ProcessEntry> {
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
    (info.pbi_status != libc::SZOMB).then_some(ProcessEntry {
        parent: info.pbi_ppid,
        uid: info.pbi_uid,
        start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
    })
}

#[cfg(not(target_vendor = "apple"))]
fn process_entry(pid: u32) -> Option<ProcessEntry> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name in parentheses can hold anything: the fields come after the last `)`, from
    // the state (field 3) on.
    let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    if matches!(fields.first(), Some(&("Z" | "X"))) {
        return None;
    }
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let uids = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    Some(ProcessEntry {
        parent: fields.get(1)?.parse().ok()?,
        uid: uids.split_whitespace().nth(1)?.parse().ok()?,
        start: fields.get(19)?.parse().ok()?,
    })
}

pub(crate) fn elevated() -> bool {
    rustix::process::geteuid().is_root()
}

pub(crate) fn user_id() -> String {
    rustix::process::getuid().as_raw().to_string()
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

#[cfg(target_vendor = "apple")]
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

#[cfg(not(target_vendor = "apple"))]
fn process_name(pid: u32) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned())
}

#[cfg(target_vendor = "apple")]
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

#[cfg(not(target_vendor = "apple"))]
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
    /// Set (under the lock) when the child has been reaped, after which its pid may be
    /// recycled and must not be signalled.
    reaped: Mutex<bool>,
    status: OnceLock<ExitStatus>,
}

impl Child {
    pub(crate) fn pid(&self) -> u32 {
        self.pid.as_raw_pid().unsigned_abs()
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status.get() {
            return Ok(*status);
        }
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
        Ok(*self.status.get_or_init(|| status))
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        self.status.get().copied()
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

    /// A child never inherits the resume token of the terminal kukka runs in; it gets the
    /// one its caller sets.
    #[test]
    fn a_child_gets_only_the_resume_token_it_is_given() {
        let token = |command: Command| {
            let inherited = vec![(crate::RESUME_TOKEN.into(), "outer".into())];
            let vars = environment(inherited, command.env_changes());
            let mut found = vars
                .into_iter()
                .filter(|(key, _)| key == crate::RESUME_TOKEN);
            found.next().map(|(_, value)| value)
        };
        assert_eq!(token(Command::new("sh")), None);
        let given = Command::new("sh").env(crate::RESUME_TOKEN, "inner");
        assert_eq!(token(given), Some("inner".into()));
    }

    /// The owner check sees this process and its parents, and nothing for a pid that is not
    /// in use.
    #[test]
    fn process_facts_follow_the_parents() {
        let me = std::process::id();
        let parent = rustix::process::getppid().map_or(0, |pid| pid.as_raw_nonzero().get() as u32);
        let facts = process_facts(me, me).unwrap();
        assert_eq!((facts.same_user, facts.depth), (true, Some(0)));
        assert_eq!(process_facts(parent, me).unwrap().depth, Some(1));
        assert_eq!(process_facts(me, parent).unwrap().depth, None);
        assert_eq!(process_facts(me, me).unwrap().start, facts.start);
        assert_eq!(process_start(me), Some(facts.start));
        // Pids stay below 2^22 on Linux and 99999 on macOS.
        assert_eq!(process_facts(me, 0x7fff_fff0), None);
        assert_eq!(process_start(0x7fff_fff0), None);
    }

    #[test]
    fn login_shell_argv0() {
        assert_eq!(login_argv0(OsStr::new("/bin/zsh")), "-zsh");
        assert_eq!(login_argv0(OsStr::new("fish")), "-fish");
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
            user_shell(|_| Some("/bin/kukka-sh".into())),
            "/bin/kukka-sh"
        );
    }

    #[test]
    fn finds_programs_or_says_why_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("kukka-find-{}", std::process::id()));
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
}
