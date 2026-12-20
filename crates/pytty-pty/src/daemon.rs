//! Sessions that outlive the app (macOS and Linux).
//!
//! The daemon `pytty-ptyd` opens the PTYs and is the parent of the programs in them; the
//! app is its client ([`Daemon`]) and gets each terminal's master descriptor, so it reads
//! and writes the terminal as directly as one of its own. When the app goes away (quit,
//! crash, update) the sessions run on: the daemon reads each terminal into a bounded
//! buffer, so no program waits for a reader, and the next app attaches to them again
//! ([`Daemon::attach`]). The protocol and the daemon's sessions are [`crate::remote`]'s,
//! shared with the Flatpak host agent.
//!
//! The daemon listens on `ptyd-v<major>.sock` in the app's private state directory (the
//! directory 0700, the socket 0600, and both sides check that the other is the same
//! user). The protocol's major version is in the name: a daemon that an incompatible
//! build left running is not found, and keeps serving the sessions it has until they end.
//! It is started on demand with `posix_spawn` in its own session, and exits when its last
//! session ended and no client is connected.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::remote::state::DaemonState;
use crate::remote::{Client, Link, PROTOCOL_MAJOR, RESUME_OK, Server, adopt_fd};
use crate::{Command, Pty, PtySize, SessionId, unix};

/// How long a daemon that was just started may take to listen.
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a daemon without sessions waits for its first client.
const FIRST_CLIENT_TIMEOUT: Duration = Duration::from_secs(10);
/// A daemon can be on its way out while a client connects: try again that often.
const CONNECT_ATTEMPTS: u32 = 6;
/// The pause after the first failed attempt, doubled after each one (0.3 s in all): a
/// daemon on its way out still holds the lock, so one started meanwhile gives way to it.
const CONNECT_PAUSE: Duration = Duration::from_millis(20);
const LOG_FILE: &str = "ptyd.log";
/// The pause after an accept that failed, as when the daemon has no free descriptor.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// A connection to the daemon. Cheap to clone; the connection closes with the last clone
/// and the last terminal that came from it. Sessions still attached then run on in the
/// daemon (see [`Daemon::end_sessions`]).
#[derive(Clone)]
pub struct Daemon(Arc<Client>);

impl std::fmt::Debug for Daemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Daemon").field("pid", &self.pid()).finish()
    }
}

/// What [`Daemon::upgrade`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upgrade {
    /// The daemon already runs that file.
    Current,
    /// The daemon replaced itself with that file and kept its sessions. Its connections
    /// closed: connect again.
    Replaced,
}

/// A session handed off from `pytty-ptyd` for live migration into another backend.
pub struct HandedOff {
    pub master: std::os::fd::OwnedFd,
    pub pid: u32,
    pub tag: u64,
    pub size: PtySize,
    pub snapshot: Option<Vec<u8>>,
    pub output: Vec<u8>,
    pub truncated: bool,
    pub modes: Option<Vec<u8>>,
}

/// A live session transferred into `pytty-ptyd` via `SCM_RIGHTS`.
pub struct AdoptSession {
    pub master: std::os::fd::OwnedFd,
    pub pid: u32,
    pub tag: u64,
    pub snapshot: Option<Vec<u8>>,
    pub output: Vec<u8>,
    pub truncated: bool,
    pub modes: Option<Vec<u8>>,
}

/// A session attached to again.
pub struct Attached {
    /// The terminal. Its reader returns what the program wrote while nobody was attached
    /// before anything newer.
    pub pty: Pty,
    /// The terminal's contents as the client that detached saw them
    /// ([`crate::Child::detach`]); `None` when that client went away without saying (a
    /// crash).
    pub snapshot: Option<Vec<u8>>,
    /// The size the terminal has.
    pub size: PtySize,
    /// More was written meanwhile than the daemon keeps: the oldest of it is missing.
    pub truncated: bool,
    /// The last modes that a client reported ([`crate::Child::report_modes`]), for a
    /// terminal without a snapshot. `None` from a daemon of an older version.
    pub modes: Option<Vec<u8>>,
}

impl Daemon {
    /// Where the daemon for the state directory `dir` listens.
    pub fn socket_path(dir: &Path) -> PathBuf {
        dir.join(format!("ptyd-v{PROTOCOL_MAJOR}.sock"))
    }

    /// Connect to the daemon serving the private directory `dir`, starting `program`
    /// (`pytty-ptyd`) first when none runs. The daemon's errors go to `ptyd.log` in `dir`.
    pub fn connect(dir: &Path, program: &Path) -> io::Result<Self> {
        let mut failure = None;
        for attempt in 0..CONNECT_ATTEMPTS {
            if attempt > 1 {
                std::thread::sleep(CONNECT_PAUSE * 2u32.pow(attempt - 2));
            }
            match Self::connect_running(dir) {
                Ok(Some(daemon)) => {
                    warn_about_other_versions(dir);
                    return Ok(daemon);
                }
                Ok(None) => {}
                Err(err) => failure = Some(err),
            }
            start(dir, program)?;
        }
        Err(failure.unwrap_or_else(|| {
            io::Error::other(format!("{} did not start listening", program.display()))
        }))
    }

    /// Connect to the daemon serving `dir` if one runs.
    pub fn connect_running(dir: &Path) -> io::Result<Option<Self>> {
        let socket = match UnixStream::connect(Self::socket_path(dir)) {
            Ok(socket) => socket,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        check_peer(&socket)?;
        let link = Link {
            socket,
            // From a Flatpak sandbox the daemon is on the host: other process ids, and the
            // host's environment for the programs.
            local: !in_sandbox(),
            persistent: true,
            process: None,
        };
        Ok(Some(Self(Client::connect(link)?)))
    }

    /// Spawn `command` on a new terminal of the given size, as a session of the daemon.
    /// The program gets this process's environment with the command's changes. `tag` is
    /// kept with the session and comes back from [`Daemon::sessions`]: what the client
    /// needs to know a session by before it attaches (pytty: the pane the program was
    /// started for, which its environment names).
    pub fn spawn(&self, command: &Command, size: PtySize, tag: u64) -> io::Result<Pty> {
        self.0.spawn(command, size, tag)
    }

    /// Take over a session nobody is attached to.
    pub fn attach(&self, id: SessionId) -> io::Result<Attached> {
        let parts = self.0.attach(id.0)?;
        Ok(Attached {
            pty: parts.pty,
            snapshot: parts.snapshot,
            size: parts.size,
            truncated: parts.truncated,
            modes: parts.modes,
        })
    }

    /// The sessions nobody is attached to, each with the tag it was spawned with.
    pub fn sessions(&self) -> io::Result<Vec<(SessionId, u64)>> {
        let sessions = self.0.sessions()?.into_iter();
        Ok(sessions.map(|(id, tag)| (SessionId(id), tag)).collect())
    }

    /// Hang up a session nobody is attached to.
    pub fn hangup(&self, id: SessionId) -> io::Result<()> {
        self.0.hangup(id.0)
    }

    /// Hang up every session this connection is attached to: before leaving on purpose.
    /// Sessions of a connection that just closes run on.
    pub fn end_sessions(&self) -> io::Result<()> {
        self.0.end_all()
    }

    /// The connection is up (the daemon runs).
    pub fn is_connected(&self) -> bool {
        self.0.connected()
    }

    /// The daemon's process id.
    pub fn pid(&self) -> u32 {
        self.0.agent_pid()
    }

    /// The daemon's protocol version: major and minor.
    pub fn protocol(&self) -> (u16, u16) {
        self.0.agent_version()
    }

    /// The daemon knows [`Daemon::upgrade`]: it is not older than that request.
    pub fn can_upgrade(&self) -> bool {
        self.0.can_upgrade()
    }

    /// The daemon knows [`Daemon::handoff`] and [`Daemon::adopt`].
    pub fn can_migrate(&self) -> bool {
        self.0.can_migrate()
    }

    /// Hand off a session (detached or owned by this client) without sending `SIGHUP`.
    pub fn handoff(&self, id: SessionId) -> io::Result<HandedOff> {
        self.0.handoff(id.0)
    }

    /// Adopt an existing PTY master and child PID into the daemon as a new detached session.
    pub fn adopt(&self, session: AdoptSession) -> io::Result<SessionId> {
        self.0.adopt_session(session).map(SessionId)
    }

    /// Ask the daemon of the state directory `dir` to replace itself with `program`, the
    /// daemon of this build, and keep its sessions (ADR 0023). It does so only while this
    /// is its one client and no session is attached. Call it before the first attach. An
    /// error of kind `Unsupported` comes from a daemon that is older than this request.
    /// Another error has the reason of the daemon (another client, an attached session, a
    /// failed check). The daemon serves on as before.
    pub fn upgrade(&self, dir: &Path, program: &Path) -> io::Result<Upgrade> {
        // From a Flatpak sandbox: the agent of this deployment, as the host sees it.
        #[cfg(target_os = "linux")]
        let program = &match in_sandbox() {
            true => crate::flatpak::host_agent()?,
            false => program.to_owned(),
        };
        let args = daemon_args(dir);
        match self.0.upgrade(program, &args)? {
            true => Ok(Upgrade::Replaced),
            false => Ok(Upgrade::Current),
        }
    }
}

/// Only the same user is talked to.
fn check_peer(socket: &UnixStream) -> io::Result<()> {
    let me = rustix::process::geteuid().as_raw();
    let peer = peer_uid(socket)?;
    if peer == me {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("the other end of the pty daemon's socket is user {peer}, not {me}"),
    ))
}

/// `SO_PEERCRED` itself: rustix's `socket_peercred` fails (with errno 0) when the peer's
/// pid is 0, which is what a Flatpak sandbox sees of the daemon on the host (another pid
/// namespace). Only the user matters here.
#[cfg(target_os = "linux")]
fn peer_uid(socket: &UnixStream) -> io::Result<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: a valid socket, and `cred` is writable for the `len` bytes passed.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid)
}

#[cfg(not(target_os = "linux"))]
fn peer_uid(socket: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: a valid socket and two valid out pointers.
    if unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

/// A daemon of another protocol version still runs for `dir`: say so once, because its
/// sessions are not coming back in this app.
fn warn_about_other_versions(dir: &Path) {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let ours = Daemon::socket_path(dir);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let other = name.starts_with("ptyd-v") && name.ends_with(".sock") && path != ours;
        if other && UnixStream::connect(&path).is_ok() {
            WARNED.call_once(|| {
                log::warn!(
                    "{} belongs to a pty daemon of another protocol version (this one is \
                     {PROTOCOL_MAJOR}): the programs it runs are not restored, and it exits \
                     when they end",
                    path.display()
                );
            });
        }
    }
}

/// Inside a Flatpak sandbox the daemon runs on the host, as a mode of the host agent.
fn in_sandbox() -> bool {
    #[cfg(target_os = "linux")]
    return crate::flatpak::in_sandbox();
    #[cfg(not(target_os = "linux"))]
    false
}

/// The arguments of the daemon for the state directory `dir`, after its program.
fn daemon_args(dir: &Path) -> Vec<OsString> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut args: Vec<OsString> = vec![
        // Selects the daemon in a program with other modes (the Flatpak host agent).
        "--ptyd".into(),
        "--socket".into(),
        Daemon::socket_path(dir).into(),
    ];
    #[cfg(target_os = "macos")]
    if let Some(helper) = unix::ctty_helper() {
        args.extend(["--ctty-helper".into(), helper.into()]);
    }
    args
}

/// Start the daemon here: `program --ptyd --socket PATH`, in its own session.
fn start_here(dir: &Path, program: &Path) -> io::Result<io::PipeReader> {
    let (ready, report) = io::pipe()?;
    let argv: Vec<OsString> = std::iter::once(program.into())
        .chain(daemon_args(dir))
        .collect();
    unix::spawn_service(&argv, report.as_raw_fd(), &dir.join(LOG_FILE))
        .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", program.display())))?;
    Ok(ready)
}

/// Start the daemon and wait until it listens (or gave up because another one does).
fn start(dir: &Path, program: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let mut ready = match in_sandbox() {
        true => {
            crate::flatpak::start_daemon_on_host(&Daemon::socket_path(dir), &dir.join(LOG_FILE))?
        }
        false => start_here(dir, program)?,
    };
    #[cfg(not(target_os = "linux"))]
    let mut ready = start_here(dir, program)?;

    // The daemon writes a line once it listens; the pipe closes when it exits before that
    // (another daemon got there first, or it failed and said why in its log).
    let deadline = Instant::now() + START_TIMEOUT;
    let mut byte = [0u8; 1];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} did not start in time", program.display()),
            ));
        }
        let mut poll = libc::pollfd {
            fd: ready.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, which outlives the call.
        if unsafe { libc::poll(&mut poll, 1, left.as_millis().min(1000) as i32) } <= 0 {
            continue;
        }
        match ready.read(&mut byte) {
            Ok(0) => return Ok(()),
            Ok(_) if byte[0] == b'\n' => return Ok(()),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

// ---- the daemon itself -------------------------------------------------------------------

/// The arguments of the daemon.
#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    socket: Option<PathBuf>,
    /// Resume from the state in this descriptor: an earlier image of this daemon replaced
    /// itself with this one (ADR 0023).
    resume_fd: Option<RawFd>,
    /// Only check that the state on the standard input can be resumed from.
    resume_check: bool,
    /// Start the daemon as a process of its own in a new session, and exit.
    detach: bool,
}

impl Args {
    fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Self> {
        let mut parsed = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next().ok_or_else(|| {
                    io::Error::other(format!("{} takes a value", arg.to_string_lossy()))
                })
            };
            match arg.to_str() {
                Some("--socket") => parsed.socket = Some(PathBuf::from(value()?)),
                Some("--resume-fd") => {
                    let fd = value()?;
                    let fd = fd.to_str().and_then(|fd| fd.parse().ok());
                    parsed.resume_fd =
                        Some(fd.ok_or_else(|| io::Error::other("--resume-fd takes a number"))?);
                }
                Some("--resume-check") => parsed.resume_check = true,
                Some("--detach") => parsed.detach = true,
                #[cfg(target_os = "macos")]
                Some("--ctty-helper") => unix::set_ctty_helper(Path::new(&value()?))?,
                // An argument of a newer app: this daemon does without.
                _ => {}
            }
        }
        Ok(parsed)
    }
}

/// The daemon's main: `pytty-ptyd --socket PATH [--ctty-helper PATH]`. Serves `PATH` until
/// its last session ended and no client is connected; returns at once when another daemon
/// already serves it. With `--resume-fd N` it is the new image of a daemon that replaced
/// itself, and goes on with the state in descriptor `N`.
pub fn run(args: impl IntoIterator<Item = OsString>) -> io::Result<()> {
    crate::remote::upgrade::record_self_exe();
    let given: Vec<OsString> = args.into_iter().collect();
    let args = Args::parse(given.iter().cloned())?;
    if args.resume_check {
        return resume_check();
    }
    if args.detach {
        let argv0 = std::env::args_os()
            .next()
            .unwrap_or_else(|| "pytty-ptyd".into());
        // Linux: also when an update deleted the file.
        #[cfg(target_os = "linux")]
        let exe = PathBuf::from("/proc/self/exe");
        #[cfg(not(target_os = "linux"))]
        let exe = std::env::current_exe()?;
        return unix::spawn_in_place(&exe, &detached_argv(argv0, &given));
    }
    let socket = args
        .socket
        .ok_or_else(|| io::Error::other("usage: pytty-ptyd --socket PATH [--ctty-helper PATH]"))?;
    let dir = socket.parent().unwrap_or(Path::new("/"));
    check_private(dir)?;
    let (lock, listener, state) = match args.resume_fd {
        Some(fd) => resume(fd)?,
        None => match listen(&socket)? {
            Some((lock, listener)) => (lock, listener, None),
            None => return Ok(()),
        },
    };
    serve(&socket, &listener, &lock, state)
}

/// `--detach`: the daemon starts itself again with the same arguments, without `--detach`,
/// and exits. Whoever started it (`flatpak-spawn --host`, which waits for its program to
/// end) is then free, and the daemon is no child of it. The new process has the standard
/// output and error, so it says on the same pipe when it listens. `argv0` stays, so
/// `pgrep -f 'pytty-host-agent --ptyd'` finds the daemon.
fn detached_argv(argv0: OsString, args: &[OsString]) -> Vec<OsString> {
    let kept = args
        .iter()
        .filter(|arg| *arg != "--detach" && *arg != "--ptyd");
    // Selects the daemon in a program with other modes (the Flatpak host agent).
    [argv0, "--ptyd".into()]
        .into_iter()
        .chain(kept.cloned())
        .collect()
}

/// Takes the lock of `socket` and listens on it, in a scope of its own. `None` when another
/// daemon serves it.
fn listen(socket: &Path) -> io::Result<Option<(std::fs::File, UnixListener)>> {
    // One daemon per socket: the lock is held for as long as this process lives.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(socket.with_extension("lock"))?;
    match rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
        Err(err) => return Err(err.into()),
    }

    // Out of the control group of whoever started this (the app's unit, or the Flatpak
    // session helper's, which systemd stops with the graphical session) into a scope of
    // its own, which nothing stops but the user manager's own end.
    #[cfg(target_os = "linux")]
    if systemd() {
        crate::scope::enter_scope(Path::new("pytty-ptyd"));
    }

    // The terminal sessions it serves are not its own: nothing hangs it up.
    // SAFETY: ignoring a signal has no preconditions.
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };

    // Left by a daemon that was killed: the lock says nobody listens there.
    let _ = std::fs::remove_file(socket);
    // Never open to others, not even between bind and chmod. The mask is put back: the
    // programs started here get the user's.
    // SAFETY: umask has no preconditions; no other thread runs yet.
    let mask = unsafe { libc::umask(0o077) };
    let listener = UnixListener::bind(socket);
    // SAFETY: as above.
    unsafe { libc::umask(mask) };
    let listener = listener?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;

    // Tell whoever started this that it listens, then let go of their pipe.
    let mut stdout = io::stdout();
    let _ = stdout.write_all(b"ready\n").and_then(|()| stdout.flush());
    rustix::stdio::dup2_stdout(std::fs::File::options().write(true).open("/dev/null")?)?;
    Ok(Some((lock, listener)))
}

/// The new image of a daemon that replaced itself: the lock, the socket and the sessions
/// come from the state in descriptor `fd`. It is in its scope and its standard output is
/// `/dev/null` already.
fn resume(fd: RawFd) -> io::Result<(std::fs::File, UnixListener, Option<DaemonState>)> {
    let state = crate::remote::upgrade::read_state(adopt_fd(fd)?)?;
    let lock = std::fs::File::from(adopt_fd(state.lock_fd)?);
    let listener = UnixListener::from(adopt_fd(state.socket_fd)?);
    // SAFETY: ignoring a signal has no preconditions.
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
    Ok((lock, listener, Some(state)))
}

/// `--resume-check`: the state on the standard input can be resumed from.
fn resume_check() -> io::Result<()> {
    let mut bytes = Vec::new();
    io::stdin().lock().read_to_end(&mut bytes)?;
    DaemonState::decode(&bytes)?;
    let mut stdout = io::stdout();
    writeln!(stdout, "{RESUME_OK}")?;
    stdout.flush()
}

/// Serves the clients of `listener`, with the sessions of `state`. `lock` and `listener`
/// stay open when the daemon replaces itself.
fn serve(
    socket: &Path,
    listener: &UnixListener,
    lock: &std::fs::File,
    state: Option<DaemonState>,
) -> io::Result<()> {
    // On a systemd host each program gets a scope of its own, through this binary's
    // `--scope-exec` mode (`crate::scope`).
    #[cfg(target_os = "linux")]
    let launcher = systemd().then(|| PathBuf::from("/proc/self/exe"));
    #[cfg(not(target_os = "linux"))]
    let launcher = None;
    let path = socket.to_owned();
    let server = Server::new(true, launcher, move || {
        let _ = std::fs::remove_file(&path);
        std::process::exit(0);
    });
    if let Some(state) = state {
        server.restore(state.sessions, state.reap);
    }
    server.upgradable(listener.as_raw_fd(), lock.as_raw_fd());
    let waiting = server.clone();
    std::thread::Builder::new()
        .name("pytty-ptyd-idle".into())
        .spawn(move || {
            std::thread::sleep(FIRST_CLIENT_TIMEOUT);
            waiting.check_idle();
        })?;
    // Accepts only when no replacement runs: a connection that comes meanwhile waits in the
    // queue of the socket for the new image, which answers its hello.
    listener.set_nonblocking(true)?;
    let mut failing = false;
    loop {
        wait_readable(listener)?;
        let accepting = server.accepting.lock();
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
            Err(err) => {
                // No free descriptor leaves the connection in the queue, and the poll
                // returns at once: wait, and log only the first failure.
                if !failing {
                    eprintln!("pytty-ptyd: cannot accept a connection: {err}");
                }
                failing = true;
                drop(accepting);
                std::thread::sleep(ACCEPT_PAUSE);
                continue;
            }
        };
        failing = false;
        // macOS: an accepted socket is nonblocking as its listener is.
        let checked = stream
            .set_nonblocking(false)
            .and_then(|()| check_peer(&stream));
        match checked {
            Ok(()) => {
                if let Err(err) = server.accept(stream) {
                    eprintln!("pytty-ptyd: cannot serve a client: {err}");
                }
            }
            Err(err) => eprintln!("pytty-ptyd: refused a connection: {err}"),
        }
    }
}

/// Waits until a connection is in the queue of `listener`.
fn wait_readable(listener: &UnixListener) -> io::Result<()> {
    let mut poll = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: one valid pollfd, which outlives the call.
        if unsafe { libc::poll(&mut poll, 1, -1) } >= 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// The host runs systemd: there is a user manager to ask for scopes.
#[cfg(target_os = "linux")]
fn systemd() -> bool {
    Path::new("/run/systemd/system").exists()
}

/// The socket belongs in a directory only this user can enter.
fn check_private(dir: &Path) -> io::Result<()> {
    let meta = std::fs::metadata(dir)?;
    let me = rustix::process::geteuid().as_raw();
    if meta.is_dir() && meta.uid() == me && meta.mode() & 0o077 == 0 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} is not a private directory (0700, yours)", dir.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> io::Result<Args> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn the_arguments_of_a_resume() {
        let args = parse(&[
            "--socket",
            "/s/ptyd-v1.sock",
            "--resume-fd",
            "7",
            "--new-one",
        ]);
        assert_eq!(
            args.unwrap(),
            Args {
                socket: Some(PathBuf::from("/s/ptyd-v1.sock")),
                resume_fd: Some(7),
                ..Args::default()
            }
        );
        assert!(parse(&["--resume-check"]).unwrap().resume_check);
        assert!(parse(&["--resume-fd", "seven"]).is_err());
        assert!(parse(&["--resume-fd"]).is_err());
    }

    #[test]
    fn a_detached_start_runs_the_daemon_again_without_the_argument() {
        let given = ["--detach", "--socket", "/s/ptyd-v1.sock"].map(OsString::from);
        assert!(Args::parse(given.iter().cloned()).unwrap().detach);
        let argv = detached_argv("/app/libexec/pytty-host-agent".into(), &given);
        assert_eq!(
            argv,
            [
                "/app/libexec/pytty-host-agent",
                "--ptyd",
                "--socket",
                "/s/ptyd-v1.sock"
            ]
            .map(OsString::from)
        );
        // `pytty-ptyd --ptyd`: not two times.
        let given = ["--ptyd", "--socket", "/s", "--detach"].map(OsString::from);
        let argv = detached_argv("pytty-ptyd".into(), &given);
        assert_eq!(
            argv,
            ["pytty-ptyd", "--ptyd", "--socket", "/s"].map(OsString::from)
        );
    }
}
