//! Terminals that another process owns (Unix).
//!
//! An agent process opens the PTYs and starts the programs with the native Unix code, and
//! answers a client over a Unix socket; each PTY's master descriptor comes back with
//! `SCM_RIGHTS`, so the client reads, writes and resizes the terminal directly. Two agents
//! use this:
//!
//! - `pytty-host-agent` ([`crate::flatpak`]): on the host, for a pytty inside a Flatpak
//!   sandbox. It serves one client over a socket pair and hangs up everything it started
//!   when that client goes away.
//! - `pytty-ptyd` ([`crate::daemon`]): the persistent daemon. Its sessions outlive their
//!   client: while nobody is attached it reads each terminal into a bounded buffer, and a
//!   later client attaches to them again.
//!
//! Wire format: frames of a little-endian `u32` length and a payload that starts with the
//! message tag (`u8`) and the request number (`u64`, 0 for unsolicited messages); integers
//! are little-endian, byte strings are length-prefixed. A connection starts with the
//! client's [`Request::Hello`]; an agent of another major version refuses it. Within a
//! major version both sides tolerate what they do not know: an unknown request is
//! answered with [`Reply::Failed`], an unknown reply is dropped, and bytes after the
//! fields a side knows are ignored (so messages can grow).

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, IoSlice, IoSliceMut, Read};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex, MutexGuard};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};

use crate::{
    Command, ExitStatus, PathKind, ProcessCommand, ProcessInfo, ProgramError, Pty, PtyReader,
    PtySize, PtyWriter, unix,
};

/// What a daemon hands to the new image of itself (ADR 0023).
pub(crate) mod state;
use state::SessionState;
pub(crate) mod upgrade;

/// Bumped when an older agent could no longer serve a newer client (or the reverse). The
/// persistent daemon's socket carries it in its name, so another major version is simply
/// not found.
pub(crate) const PROTOCOL_MAJOR: u16 = 1;
/// Bumped when messages are added. 1: [`Request::FindProgram`]. 2: [`Request::PathKind`].
/// 3: [`Request::Modes`] and the modes of [`Reply::Attached`]. 4: [`Request::ListDir`].
/// 5: retired (tag 15 request / tag 14 reply reserved). 6: [`Request::ProcessCommand`].
/// 7: [`Request::Upgrade`].
/// 8: [`Request::ProcessDescendant`].
/// 9: [`Request::ForegroundNames`].
/// 10: [`Request::HandOff`] and [`Request::Adopt`].
/// 11: [`Request::ReadFile`].
pub(crate) const PROTOCOL_MINOR: u16 = 11;
/// The first minor version that knows [`Request::Upgrade`].
const UPGRADE_MINOR: u16 = 7;
/// The first minor version that knows [`Request::HandOff`] and [`Request::Adopt`].
const MIGRATE_MINOR: u16 = 10;

/// What an agent answers to a request of a newer minor version ([`Reply::Failed`]).
const UNKNOWN_REQUEST: &str = "unknown request";
/// What `--resume-check` prints when it can resume from the state on its standard input.
pub(crate) const RESUME_OK: &str = "resume-ok";

/// How long to wait for the agent's answer to the hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(3);
/// A terminal snapshot (screen and scrollback) travels in one frame.
const MAX_FRAME: usize = 512 << 20;
/// Output kept per session while no client is attached; older output is dropped.
pub(crate) const DETACHED_OUTPUT: usize = 4 << 20;
/// Path lookups and folder lists of an agent that can run at one time. A lookup on a disk
/// that hangs keeps its thread.
const MAX_PATH_LOOKUPS: usize = 8;
/// How often a client whose agent died looks whether a child is still there.
const ORPHAN_POLL: Duration = Duration::from_millis(500);
/// How long a client waits for the daemon to replace itself: the check of the new binary
/// takes 2 s at most.
const UPGRADE_TIMEOUT: Duration = Duration::from_secs(20);

// ---- the parts of a remote terminal -----------------------------------------------------

/// A PTY master: native, one whose descriptor an agent passed over, or a `tyttyy` session.
pub(crate) enum AnyMaster {
    Native(unix::Master),
    Remote(RemoteMaster),
    Tyttyy(crate::tyttyy::TyttyyMaster),
}

impl From<unix::Master> for AnyMaster {
    fn from(master: unix::Master) -> Self {
        Self::Native(master)
    }
}

impl AnyMaster {
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        match self {
            Self::Native(master) => master.resize(size),
            Self::Remote(master) => Ok(rustix::termios::tcsetwinsize(
                &master.fd,
                unix::winsize(size),
            )?),
            Self::Tyttyy(master) => master.resize(size),
        }
    }

    pub(crate) fn foreground_process(&self, shell: u32) -> Option<ProcessInfo> {
        match self {
            Self::Native(master) => master.foreground_process(shell),
            // Process ids mean the same here and there: no need to ask.
            Self::Remote(master) if master.client.local => unix::foreground_process(&master.fd),
            Self::Remote(master) => master.client.foreground(master.id),
            Self::Tyttyy(master) => master.foreground_process(),
        }
    }

    pub(crate) fn foreground_command_names(&self, shell: u32) -> Option<Vec<String>> {
        #[cfg(target_os = "linux")]
        {
            let _ = shell;
            match self {
                Self::Native(master) => master.foreground_group_names(),
                Self::Remote(master) if master.client.local => {
                    unix::foreground_group_names(&master.fd)
                }
                Self::Remote(master) => master.client.foreground_names(master.id),
                Self::Tyttyy(master) => master.foreground_command_names(),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            match self {
                Self::Tyttyy(master) => master.foreground_command_names(),
                _ => self.foreground_process(shell).map(|p| p.names()),
            }
        }
    }

    pub(crate) fn process_cwd(&self, pid: u32, deadline: Instant) -> Option<PathBuf> {
        match self {
            Self::Remote(master) if !master.client.local => {
                master.client.process_cwd(pid, Some(deadline))
            }
            Self::Tyttyy(master) if master.is_local() && pid != 0 => {
                #[cfg(target_os = "linux")]
                if crate::flatpak::in_sandbox() {
                    return crate::flatpak::process_cwd_with_deadline(pid, deadline)
                        .flatten()
                        .or_else(|| master.process_cwd());
                }
                crate::process_cwd(pid).or_else(|| master.process_cwd())
            }
            Self::Tyttyy(master) => master.process_cwd(),
            _ => crate::process_cwd(pid),
        }
    }

    pub(crate) fn process_command(&self, pid: u32, deadline: Instant) -> Option<ProcessCommand> {
        match self {
            Self::Native(master) => master.process_command(pid),
            Self::Remote(master) if master.client.local => unix::process_command(pid),
            Self::Remote(master) => master.client.process_command(pid, deadline),
            Self::Tyttyy(master) if master.is_local() && pid != 0 => {
                #[cfg(target_os = "linux")]
                if crate::flatpak::in_sandbox() {
                    return crate::flatpak::process_command(pid, deadline).flatten();
                }
                unix::process_command(pid)
            }
            Self::Tyttyy(_) => None,
        }
    }

    pub(crate) fn process_is_descendant(
        &self,
        pid: u32,
        ancestor: u32,
        deadline: Instant,
    ) -> Option<bool> {
        match self {
            Self::Native(master) => Some(master.process_is_descendant(pid, ancestor)),
            Self::Remote(master) if master.client.local => {
                Some(unix::process_is_descendant(pid, ancestor))
            }
            Self::Remote(master) => master.client.process_is_descendant(pid, ancestor, deadline),
            Self::Tyttyy(master) if master.is_local() && pid != 0 && ancestor != 0 => {
                #[cfg(target_os = "linux")]
                if crate::flatpak::in_sandbox() {
                    return crate::flatpak::process_is_descendant(pid, ancestor, deadline)
                        .flatten();
                }
                Some(unix::process_is_descendant(pid, ancestor))
            }
            Self::Tyttyy(_) => None,
        }
    }

    pub(crate) fn tyttyy_echo_state(&self) -> Option<crate::tyttyy::EchoState> {
        match self {
            Self::Tyttyy(m) => Some(m.echo_state()),
            _ => None,
        }
    }

    pub(crate) fn tyttyy_connection(
        &self,
    ) -> Option<(std::sync::Arc<crate::tyttyy::TyttyyConnection>, String)> {
        match self {
            Self::Tyttyy(m) => Some(m.connection()),
            _ => None,
        }
    }

    pub(crate) fn tyttyy_identity(&self) -> Option<(String, String)> {
        match self {
            Self::Tyttyy(m) => Some((m.host(), m.session_id())),
            _ => None,
        }
    }

    pub(crate) fn initial_replay_bytes(&self) -> u64 {
        match self {
            Self::Tyttyy(m) => m.initial_replay_bytes(),
            _ => 0,
        }
    }

    pub(crate) fn tyttyy_size(&self) -> Option<PtySize> {
        match self {
            Self::Tyttyy(m) => Some(m.size()),
            _ => None,
        }
    }

    pub(crate) fn clear_tyttyy_size(&self) {
        if let Self::Tyttyy(m) = self {
            m.clear_size();
        }
    }

    pub(crate) fn take_initial_replay(&self) -> Vec<Vec<u8>> {
        match self {
            Self::Tyttyy(m) => m.take_initial_replay(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn tyttyy_takeover_writer(&self) -> io::Result<()> {
        match self {
            Self::Tyttyy(m) => m.takeover_writer(),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "not a tyttyy session",
            )),
        }
    }

    pub(crate) fn tyttyy_kept_status(&self) -> Option<Option<crate::tyttyy::StatusReport>> {
        match self {
            Self::Tyttyy(m) => m.kept_status(),
            _ => None,
        }
    }

    pub(crate) fn tyttyy_report_status(&self, report: &crate::tyttyy::StatusReport) {
        if let Self::Tyttyy(m) = self {
            m.report_status(report);
        }
    }

    pub(crate) fn tyttyy_reconnect(&self) -> io::Result<()> {
        match self {
            Self::Tyttyy(m) => m.reconnect(),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "not a tyttyy session",
            )),
        }
    }
}

/// A child process: native, one an agent runs, or a `tyttyy` session.
pub(crate) enum AnyChild {
    Native(unix::Child),
    Remote(RemoteChild),
    Tyttyy(crate::tyttyy::TyttyyChild),
}

impl From<unix::Child> for AnyChild {
    fn from(child: unix::Child) -> Self {
        Self::Native(child)
    }
}

impl AnyChild {
    pub(crate) fn is_external(&self) -> bool {
        matches!(self, Self::Native(child) if child.is_external())
    }

    pub(crate) fn pid(&self) -> u32 {
        match self {
            Self::Native(child) => child.pid(),
            Self::Remote(child) => child.pid,
            Self::Tyttyy(child) => child.pid(),
        }
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        match self {
            Self::Native(child) => child.wait(),
            Self::Remote(child) => {
                if let Some(status) = child.status.get() {
                    return Ok(*status);
                }
                let status = child.client.wait_exit(child.id, child.pid)?;
                Ok(*child.status.get_or_init(|| status))
            }
            Self::Tyttyy(child) => child.wait(),
        }
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        match self {
            Self::Native(child) => child.exit_status(),
            Self::Remote(child) => child
                .status
                .get()
                .copied()
                .or_else(|| child.client.exited(child.id)),
            Self::Tyttyy(child) => child.exit_status(),
        }
    }

    pub(crate) fn hangup(&self) -> io::Result<()> {
        match self {
            Self::Native(child) => child.hangup(),
            Self::Remote(child) => child.hangup(),
            Self::Tyttyy(child) => child.hangup(),
        }
    }

    /// The persistent session this child runs in, if any.
    pub(crate) fn session(&self) -> Option<u64> {
        match self {
            Self::Remote(child) if child.client.persistent => Some(child.id),
            _ => None,
        }
    }

    pub(crate) fn stop_reading(&self) {
        match self {
            Self::Remote(child) => child.stop.stop(),
            Self::Tyttyy(child) => child.stop_reading(),
            Self::Native(_) => {}
        }
    }

    pub(crate) fn report_modes(&self, modes: Vec<u8>) {
        if let Self::Remote(child) = self
            && child.client.persistent
            && let Err(err) = child.client.report_modes(child.id, modes)
        {
            log::debug!(
                "the modes of session {} did not reach the daemon: {err}",
                child.id
            );
        }
    }

    pub(crate) fn detach(&self, snapshot: Option<Vec<u8>>) -> io::Result<()> {
        match self {
            Self::Remote(child) if child.client.persistent => child.detach(snapshot),
            Self::Tyttyy(child) => child.detach(),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "not a persistent session",
            )),
        }
    }
}

pub(crate) struct RemoteMaster {
    fd: OwnedFd,
    id: u64,
    client: Arc<Client>,
}

pub(crate) struct RemoteChild {
    id: u64,
    pid: u32,
    client: Arc<Client>,
    status: OnceLock<ExitStatus>,
    /// Ends this side's reading of the terminal ([`AnyChild::stop_reading`]).
    stop: Arc<Stop>,
}

impl RemoteChild {
    fn hangup(&self) -> io::Result<()> {
        if self.status.get().is_some() || self.client.forgotten(self.id) {
            return Ok(());
        }
        match self.client.send(
            &Request::Hangup {
                req: 0,
                id: self.id,
            },
            None,
        ) {
            // The agent is gone and nobody else ends the program.
            Err(_) if self.client.local => unix::hangup_group(self.pid),
            result => result,
        }
    }

    fn detach(&self, snapshot: Option<Vec<u8>>) -> io::Result<()> {
        self.stop.stop();
        let id = self.id;
        match self
            .client
            .call(|req| Request::Detach { req, id, snapshot })?
        {
            (Reply::Done { .. }, _) => {
                self.client.forget(id);
                Ok(())
            }
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to detach")),
        }
    }
}

impl Drop for RemoteChild {
    fn drop(&mut self) {
        let mut state = self.client.state.lock();
        state.exits.remove(&self.id);
        state.detached.remove(&self.id);
    }
}

/// Makes a reader of a terminal stop: its blocking read returns end of file from then on.
pub(crate) struct Stop {
    stopped: AtomicBool,
    /// A pipe: a byte in it wakes whoever polls the read end.
    wake: (OwnedFd, OwnedFd),
}

impl Stop {
    pub(crate) fn new() -> io::Result<Arc<Self>> {
        let (read, write) = io::pipe()?;
        let wake = (OwnedFd::from(read), OwnedFd::from(write));
        unix::set_nonblocking(&wake.1)?;
        Ok(Arc::new(Self {
            stopped: AtomicBool::new(false),
            wake,
        }))
    }

    pub(crate) fn stop(&self) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            let _ = rustix::io::write(&self.wake.1, &[1]);
        }
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// What to poll next to the terminal.
    pub(crate) fn wake_fd(&self) -> &OwnedFd {
        &self.wake.0
    }
}

/// A session a client attached to again ([`Client::attach`]).
pub(crate) struct AttachedParts {
    pub(crate) pty: Pty,
    pub(crate) snapshot: Option<Vec<u8>>,
    pub(crate) size: PtySize,
    pub(crate) truncated: bool,
    pub(crate) modes: Option<Vec<u8>>,
}

// ---- protocol ----------------------------------------------------------------------------

/// What to start: [`Command`] as plain data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SpawnSpec {
    program: Option<Vec<u8>>,
    args: Vec<Vec<u8>>,
    cwd: Option<Vec<u8>>,
    env: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    size: [u16; 4],
    /// `env` is the whole environment, not changes to the agent's own.
    clean_env: bool,
    /// A number of the client's choosing that the agent keeps with the session and tells
    /// whoever lists it later (pytty: the pane the program was started for).
    tag: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    /// The first message. Its layout never changes.
    Hello {
        req: u64,
        major: u16,
        minor: u16,
    },
    Spawn {
        req: u64,
        spec: SpawnSpec,
    },
    Foreground {
        req: u64,
        id: u64,
    },
    ProcessCwd {
        req: u64,
        pid: u32,
    },
    DefaultShell {
        req: u64,
    },
    /// Not answered.
    Hangup {
        req: u64,
        id: u64,
    },
    /// Take over a session nobody is attached to.
    Attach {
        req: u64,
        id: u64,
    },
    /// Leave a session running; the agent reads its terminal from now on and keeps
    /// `snapshot` (the terminal's contents up to here) for whoever attaches next.
    Detach {
        req: u64,
        id: u64,
        snapshot: Option<Vec<u8>>,
    },
    /// The sessions nobody is attached to.
    Sessions {
        req: u64,
    },
    /// Hang up every session of this client: it is about to leave on purpose.
    EndAll {
        req: u64,
    },
    /// Where the agent finds the program of `spec` (`size` and `tag` are not used).
    FindProgram {
        req: u64,
        spec: SpawnSpec,
    },
    /// What is at an absolute path. The answer can come after the answers to later requests.
    PathKind {
        req: u64,
        path: Vec<u8>,
    },
    /// The modes of a session's terminal as escape sequences, from the client attached to
    /// it. The agent keeps the last report for whoever attaches after a crash. Not answered.
    Modes {
        req: u64,
        id: u64,
        modes: Vec<u8>,
    },
    /// The entries of the folder at an absolute path (`crate::list_dir`). The answer can come
    /// after the answers to later requests.
    ListDir {
        req: u64,
        path: Vec<u8>,
    },
    /// The content of the regular file at an absolute path, when it has at most `max` bytes
    /// (`crate::read_file`). The answer can come after the answers to later requests. Wire
    /// tag 22.
    ReadFile {
        req: u64,
        path: Vec<u8>,
        max: u64,
    },
    /// How process `pid` was started on the host (`argv`, `exe`, and env diff against the
    /// host baseline). Wire tag 16 (tag 15 retired from minor 5).
    ProcessCommand {
        req: u64,
        pid: u32,
    },
    /// Replace the daemon with `program args --resume-fd N`, the daemon of the client's
    /// build, keeping its sessions (ADR 0023). Its layout never changes, so that a client of
    /// a later major version can still send it. Success has no answer: the connection
    /// closes at the `exec`.
    Upgrade {
        req: u64,
        program: Vec<u8>,
        args: Vec<Vec<u8>>,
    },
    /// Whether `pid` is `ancestor` or a live non-zombie descendant of `ancestor`. Wire tag 18.
    ProcessDescendant {
        req: u64,
        pid: u32,
        ancestor: u32,
    },
    /// Names of processes in the session's foreground process group. Wire tag 19.
    ForegroundNames {
        req: u64,
        id: u64,
    },
    /// Hand off a session (detached or owned by caller) without sending `SIGHUP`. Wire tag 20.
    HandOff {
        req: u64,
        id: u64,
    },
    /// Adopt an existing PTY master fd (`SCM_RIGHTS`) and child PID. Wire tag 21.
    Adopt {
        req: u64,
        pid: u32,
        tag: u64,
        snapshot: Option<Vec<u8>>,
        output: Vec<u8>,
        truncated: bool,
        modes: Option<Vec<u8>>,
    },
    /// A request of a newer minor version.
    Unknown {
        req: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    /// The answer to the hello, with the agent's process id. Its layout never changes.
    Hello {
        req: u64,
        major: u16,
        minor: u16,
        pid: u32,
    },
    /// The PTY master descriptor travels with this message. `id` names the session from
    /// then on.
    Spawned {
        req: u64,
        id: u64,
        pid: u32,
    },
    Failed {
        req: u64,
        message: String,
    },
    Foreground {
        req: u64,
        process: Option<(u32, String)>,
    },
    ProcessCwd {
        req: u64,
        path: Option<Vec<u8>>,
    },
    DefaultShell {
        req: u64,
        program: Vec<u8>,
    },
    /// Unsolicited: a session of this client ended.
    Exited {
        id: u64,
        code: Option<i32>,
        signal: Option<i32>,
    },
    /// The PTY master descriptor travels with this message. `output` is what the program
    /// wrote while nobody was attached (`truncated`: only the end of it), to show after
    /// `snapshot`. `modes` is the last [`Request::Modes`] of the session.
    Attached {
        req: u64,
        pid: u32,
        snapshot: Option<Vec<u8>>,
        output: Vec<u8>,
        truncated: bool,
        modes: Option<Vec<u8>>,
    },
    Done {
        req: u64,
    },
    /// Each session with its tag.
    Sessions {
        req: u64,
        sessions: Vec<(u64, u64)>,
    },
    /// The path of the program, or why it cannot start.
    Program {
        req: u64,
        found: Result<Vec<u8>, ProgramError>,
    },
    PathKind {
        req: u64,
        kind: PathKind,
    },
    /// Each name in the folder and what it is.
    ListDir {
        req: u64,
        entries: Vec<(Vec<u8>, PathKind)>,
    },
    /// Answer to [`Request::ReadFile`]. Wire tag 21.
    ReadFile {
        req: u64,
        content: Vec<u8>,
    },
    /// Answer to [`Request::ProcessCommand`]. Wire tag 15 (tag 14 retired from minor 5).
    ProcessCommand {
        req: u64,
        command: Option<ProcessCommand>,
    },
    /// Answer to a [`Request::Upgrade`] that did not need the `exec`.
    Upgrade {
        req: u64,
        outcome: UpgradeOutcome,
    },
    /// Answer to [`Request::ProcessDescendant`]. Wire tag 17.
    ProcessDescendant {
        req: u64,
        descendant: bool,
    },
    /// Answer to [`Request::ForegroundNames`]. Wire tag 18.
    ForegroundNames {
        req: u64,
        names: Vec<String>,
    },
    /// Answer to [`Request::HandOff`], carrying the PTY master fd via `SCM_RIGHTS`. Wire tag 19.
    HandedOff {
        req: u64,
        pid: u32,
        tag: u64,
        snapshot: Option<Vec<u8>>,
        output: Vec<u8>,
        truncated: bool,
        modes: Option<Vec<u8>>,
    },
    /// Answer to [`Request::Adopt`]. Wire tag 20.
    Adopted {
        req: u64,
        id: u64,
    },
    /// A message of a newer minor version.
    Unknown,
}

/// Why the daemon did not replace itself, though nothing failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpgradeOutcome {
    /// It already runs that file.
    Current,
    /// An outcome of a newer minor version.
    Unknown(u8),
}

#[derive(Default)]
struct Encoder(Vec<u8>);

impl Encoder {
    fn message(tag: u8, req: u64) -> Self {
        let mut e = Self::default();
        e.u8(tag).u64(req);
        e
    }
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn opt_i32(&mut self, v: Option<i32>) -> &mut Self {
        match v {
            Some(v) => self.u8(1).u32(v as u32),
            None => self.u8(0),
        }
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v);
        self
    }
    fn opt_bytes(&mut self, v: Option<&[u8]>) -> &mut Self {
        match v {
            Some(v) => self.u8(1).bytes(v),
            None => self.u8(0),
        }
    }
    fn spec(&mut self, spec: &SpawnSpec) -> &mut Self {
        self.opt_bytes(spec.program.as_deref())
            .u32(spec.args.len() as u32);
        for arg in &spec.args {
            self.bytes(arg);
        }
        self.opt_bytes(spec.cwd.as_deref())
            .u32(spec.env.len() as u32);
        for (key, value) in &spec.env {
            self.bytes(key).opt_bytes(value.as_deref());
        }
        for v in spec.size {
            self.u16(v);
        }
        self.u8(spec.clean_env.into()).u64(spec.tag)
    }
    /// A found program (0 and its path), or the error's tag and text.
    fn found(&mut self, found: &Result<Vec<u8>, ProgramError>) -> &mut Self {
        match found {
            Ok(path) => self.u8(0).bytes(path),
            Err(ProgramError::Empty) => self.u8(1),
            Err(ProgramError::Relative) => self.u8(2),
            Err(ProgramError::NotFound) => self.u8(3),
            Err(ProgramError::NotInPath(path)) => self.u8(4).bytes(path.as_bytes()),
            Err(ProgramError::Directory) => self.u8(5),
            Err(ProgramError::NotExecutable) => self.u8(6),
            Err(ProgramError::Unchecked(reason)) => self.u8(7).bytes(reason.as_bytes()),
        }
    }
    fn path_kind(&mut self, kind: PathKind) -> &mut Self {
        self.u8(match kind {
            PathKind::Missing => 0,
            PathKind::File => 1,
            PathKind::Folder => 2,
        })
    }
    /// The frame: length prefix and payload.
    fn frame(&self) -> Vec<u8> {
        let mut out = (self.0.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&self.0);
        out
    }
}

struct Decoder<'a>(&'a [u8]);

impl Decoder<'_> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        if self.0.len() < n {
            return Err(invalid("truncated message"));
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }
    fn opt_i32(&mut self) -> io::Result<Option<i32>> {
        Ok(match self.u8()? {
            0 => None,
            _ => Some(self.u32()? as i32),
        })
    }
    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    fn opt_bytes(&mut self) -> io::Result<Option<Vec<u8>>> {
        Ok(match self.u8()? {
            0 => None,
            _ => Some(self.bytes()?),
        })
    }
    fn string(&mut self) -> io::Result<String> {
        String::from_utf8(self.bytes()?).map_err(|_| invalid("invalid UTF-8"))
    }
    fn spec(&mut self) -> io::Result<SpawnSpec> {
        let program = self.opt_bytes()?;
        let args = (0..self.u32()?)
            .map(|_| self.bytes())
            .collect::<io::Result<_>>()?;
        let cwd = self.opt_bytes()?;
        let env = (0..self.u32()?)
            .map(|_| Ok((self.bytes()?, self.opt_bytes()?)))
            .collect::<io::Result<_>>()?;
        Ok(SpawnSpec {
            program,
            args,
            cwd,
            env,
            size: [self.u16()?, self.u16()?, self.u16()?, self.u16()?],
            clean_env: self.u8()? != 0,
            tag: self.u64()?,
        })
    }
    fn found(&mut self) -> io::Result<Result<Vec<u8>, ProgramError>> {
        Ok(match self.u8()? {
            0 => Ok(self.bytes()?),
            1 => Err(ProgramError::Empty),
            2 => Err(ProgramError::Relative),
            3 => Err(ProgramError::NotFound),
            4 => Err(ProgramError::NotInPath(self.string()?)),
            5 => Err(ProgramError::Directory),
            6 => Err(ProgramError::NotExecutable),
            7 => Err(ProgramError::Unchecked(self.string()?)),
            tag => return Err(invalid(&format!("unknown program result {tag}"))),
        })
    }
    fn path_kind(&mut self) -> io::Result<PathKind> {
        Ok(match self.u8()? {
            0 => PathKind::Missing,
            1 => PathKind::File,
            2 => PathKind::Folder,
            tag => return Err(invalid(&format!("unknown path kind {tag}"))),
        })
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("pytty pty agent: {message}"),
    )
}

impl Request {
    fn encode(&self) -> Vec<u8> {
        let e = match self {
            Request::Hello { req, major, minor } => {
                let mut e = Encoder::message(1, *req);
                e.u16(*major).u16(*minor);
                e
            }
            Request::Spawn { req, spec } => {
                let mut e = Encoder::message(2, *req);
                e.spec(spec);
                e
            }
            Request::Foreground { req, id } => {
                let mut e = Encoder::message(3, *req);
                e.u64(*id);
                e
            }
            Request::ProcessCwd { req, pid } => {
                let mut e = Encoder::message(4, *req);
                e.u32(*pid);
                e
            }
            Request::DefaultShell { req } => Encoder::message(5, *req),
            Request::Hangup { req, id } => {
                let mut e = Encoder::message(6, *req);
                e.u64(*id);
                e
            }
            Request::Attach { req, id } => {
                let mut e = Encoder::message(7, *req);
                e.u64(*id);
                e
            }
            Request::Detach { req, id, snapshot } => {
                let mut e = Encoder::message(8, *req);
                e.u64(*id).opt_bytes(snapshot.as_deref());
                e
            }
            Request::Sessions { req } => Encoder::message(9, *req),
            Request::EndAll { req } => Encoder::message(10, *req),
            Request::FindProgram { req, spec } => {
                let mut e = Encoder::message(11, *req);
                e.spec(spec);
                e
            }
            Request::PathKind { req, path } => {
                let mut e = Encoder::message(12, *req);
                e.bytes(path);
                e
            }
            Request::Modes { req, id, modes } => {
                let mut e = Encoder::message(13, *req);
                e.u64(*id).bytes(modes);
                e
            }
            Request::ListDir { req, path } => {
                let mut e = Encoder::message(14, *req);
                e.bytes(path);
                e
            }
            Request::ReadFile { req, path, max } => {
                let mut e = Encoder::message(22, *req);
                e.bytes(path).u64(*max);
                e
            }
            Request::ProcessCommand { req, pid } => {
                let mut e = Encoder::message(16, *req);
                e.u32(*pid);
                e
            }
            Request::Upgrade { req, program, args } => {
                let mut e = Encoder::message(17, *req);
                e.bytes(program).u32(args.len() as u32);
                for arg in args {
                    e.bytes(arg);
                }
                e
            }
            Request::ProcessDescendant { req, pid, ancestor } => {
                let mut e = Encoder::message(18, *req);
                e.u32(*pid).u32(*ancestor);
                e
            }
            Request::ForegroundNames { req, id } => {
                let mut e = Encoder::message(19, *req);
                e.u64(*id);
                e
            }
            Request::HandOff { req, id } => {
                let mut e = Encoder::message(20, *req);
                e.u64(*id);
                e
            }
            Request::Adopt {
                req,
                pid,
                tag,
                snapshot,
                output,
                truncated,
                modes,
            } => {
                let mut e = Encoder::message(21, *req);
                e.u32(*pid)
                    .u64(*tag)
                    .opt_bytes(snapshot.as_deref())
                    .bytes(output)
                    .u8((*truncated).into())
                    .opt_bytes(modes.as_deref());
                e
            }
            Request::Unknown { req } => Encoder::message(0, *req),
        };
        e.frame()
    }

    fn decode(payload: &[u8]) -> io::Result<Self> {
        let mut d = Decoder(payload);
        let (tag, req) = (d.u8()?, d.u64()?);
        Ok(match tag {
            1 => Request::Hello {
                req,
                major: d.u16()?,
                minor: d.u16()?,
            },
            2 => Request::Spawn {
                req,
                spec: d.spec()?,
            },
            3 => Request::Foreground { req, id: d.u64()? },
            4 => Request::ProcessCwd { req, pid: d.u32()? },
            5 => Request::DefaultShell { req },
            6 => Request::Hangup { req, id: d.u64()? },
            7 => Request::Attach { req, id: d.u64()? },
            8 => Request::Detach {
                req,
                id: d.u64()?,
                snapshot: d.opt_bytes()?,
            },
            9 => Request::Sessions { req },
            10 => Request::EndAll { req },
            11 => Request::FindProgram {
                req,
                spec: d.spec()?,
            },
            12 => Request::PathKind {
                req,
                path: d.bytes()?,
            },
            13 => Request::Modes {
                req,
                id: d.u64()?,
                modes: d.bytes()?,
            },
            14 => Request::ListDir {
                req,
                path: d.bytes()?,
            },
            // Tag 15 retired (was minor 5 ProcessFacts).
            16 => Request::ProcessCommand { req, pid: d.u32()? },
            17 => Request::Upgrade {
                req,
                program: d.bytes()?,
                args: (0..d.u32()?)
                    .map(|_| d.bytes())
                    .collect::<io::Result<_>>()?,
            },
            18 => Request::ProcessDescendant {
                req,
                pid: d.u32()?,
                ancestor: d.u32()?,
            },
            19 => Request::ForegroundNames { req, id: d.u64()? },
            20 => Request::HandOff { req, id: d.u64()? },
            21 => Request::Adopt {
                req,
                pid: d.u32()?,
                tag: d.u64()?,
                snapshot: d.opt_bytes()?,
                output: d.bytes()?,
                truncated: d.u8()? != 0,
                modes: if d.is_empty() { None } else { d.opt_bytes()? },
            },
            22 => Request::ReadFile {
                req,
                path: d.bytes()?,
                max: d.u64()?,
            },
            _ => Request::Unknown { req },
        })
    }

    fn carries_fd(&self) -> bool {
        matches!(self, Request::Adopt { .. })
    }
}

impl Reply {
    fn encode(&self) -> Vec<u8> {
        let e = match self {
            Reply::Hello {
                req,
                major,
                minor,
                pid,
            } => {
                let mut e = Encoder::message(1, *req);
                e.u16(*major).u16(*minor).u32(*pid);
                e
            }
            Reply::Spawned { req, id, pid } => {
                let mut e = Encoder::message(2, *req);
                e.u64(*id).u32(*pid);
                e
            }
            Reply::Failed { req, message } => {
                let mut e = Encoder::message(3, *req);
                e.bytes(message.as_bytes());
                e
            }
            Reply::Foreground { req, process } => {
                let mut e = Encoder::message(4, *req);
                match process {
                    Some((pid, name)) => e.u8(1).u32(*pid).bytes(name.as_bytes()),
                    None => e.u8(0),
                };
                e
            }
            Reply::ProcessCwd { req, path } => {
                let mut e = Encoder::message(5, *req);
                e.opt_bytes(path.as_deref());
                e
            }
            Reply::DefaultShell { req, program } => {
                let mut e = Encoder::message(6, *req);
                e.bytes(program);
                e
            }
            Reply::Exited { id, code, signal } => {
                let mut e = Encoder::message(7, 0);
                e.u64(*id).opt_i32(*code).opt_i32(*signal);
                e
            }
            Reply::Attached {
                req,
                pid,
                snapshot,
                output,
                truncated,
                modes,
            } => {
                let mut e = Encoder::message(8, *req);
                e.u32(*pid)
                    .opt_bytes(snapshot.as_deref())
                    .bytes(output)
                    .u8((*truncated).into())
                    .opt_bytes(modes.as_deref());
                e
            }
            Reply::Done { req } => Encoder::message(9, *req),
            Reply::Sessions { req, sessions } => {
                let mut e = Encoder::message(10, *req);
                e.u32(sessions.len() as u32);
                for (id, tag) in sessions {
                    e.u64(*id).u64(*tag);
                }
                e
            }
            Reply::Program { req, found } => {
                let mut e = Encoder::message(11, *req);
                e.found(found);
                e
            }
            Reply::PathKind { req, kind } => {
                let mut e = Encoder::message(12, *req);
                e.path_kind(*kind);
                e
            }
            Reply::ListDir { req, entries } => {
                let mut e = Encoder::message(13, *req);
                e.u32(entries.len() as u32);
                for (name, kind) in entries {
                    e.bytes(name).path_kind(*kind);
                }
                e
            }
            Reply::ReadFile { req, content } => {
                let mut e = Encoder::message(21, *req);
                e.bytes(content);
                e
            }
            Reply::ProcessCommand { req, command } => {
                let mut e = Encoder::message(15, *req);
                match command {
                    Some(cmd) => {
                        e.u8(1);
                        e.u32(cmd.argv.len() as u32);
                        for arg in &cmd.argv {
                            e.bytes(arg.as_bytes());
                        }
                        let exe = cmd.exe.as_ref().map(|p| p.as_os_str().as_bytes());
                        e.opt_bytes(exe);
                        e.u32(cmd.env.len() as u32);
                        for (k, v) in &cmd.env {
                            e.bytes(k.as_bytes()).bytes(v.as_bytes());
                        }
                        e.u32(cmd.env_remove.len() as u32);
                        for k in &cmd.env_remove {
                            e.bytes(k.as_bytes());
                        }
                    }
                    None => {
                        e.u8(0);
                    }
                }
                e
            }
            Reply::Upgrade { req, outcome } => {
                let mut e = Encoder::message(16, *req);
                e.u8(match outcome {
                    UpgradeOutcome::Current => 0,
                    UpgradeOutcome::Unknown(code) => *code,
                });
                e
            }
            Reply::ProcessDescendant { req, descendant } => {
                let mut e = Encoder::message(17, *req);
                e.u8((*descendant).into());
                e
            }
            Reply::ForegroundNames { req, names } => {
                let mut e = Encoder::message(18, *req);
                e.u32(names.len() as u32);
                for name in names {
                    e.bytes(name.as_bytes());
                }
                e
            }
            Reply::HandedOff {
                req,
                pid,
                tag,
                snapshot,
                output,
                truncated,
                modes,
            } => {
                let mut e = Encoder::message(19, *req);
                e.u32(*pid)
                    .u64(*tag)
                    .opt_bytes(snapshot.as_deref())
                    .bytes(output)
                    .u8((*truncated).into())
                    .opt_bytes(modes.as_deref());
                e
            }
            Reply::Adopted { req, id } => {
                let mut e = Encoder::message(20, *req);
                e.u64(*id);
                e
            }
            Reply::Unknown => Encoder::message(0, 0),
        };
        e.frame()
    }

    fn decode(payload: &[u8]) -> io::Result<Self> {
        let mut d = Decoder(payload);
        let (tag, req) = (d.u8()?, d.u64()?);
        Ok(match tag {
            1 => Reply::Hello {
                req,
                major: d.u16()?,
                minor: d.u16()?,
                pid: d.u32()?,
            },
            2 => Reply::Spawned {
                req,
                id: d.u64()?,
                pid: d.u32()?,
            },
            3 => Reply::Failed {
                req,
                message: d.string()?,
            },
            4 => {
                let process = match d.u8()? {
                    0 => None,
                    _ => Some((d.u32()?, d.string()?)),
                };
                Reply::Foreground { req, process }
            }
            5 => Reply::ProcessCwd {
                req,
                path: d.opt_bytes()?,
            },
            6 => Reply::DefaultShell {
                req,
                program: d.bytes()?,
            },
            7 => Reply::Exited {
                id: d.u64()?,
                code: d.opt_i32()?,
                signal: d.opt_i32()?,
            },
            8 => Reply::Attached {
                req,
                pid: d.u32()?,
                snapshot: d.opt_bytes()?,
                output: d.bytes()?,
                truncated: d.u8()? != 0,
                // An agent of minor version 2 ends the message here; minor 5 may append
                // retired fields after `modes`, which are ignored.
                modes: if d.is_empty() { None } else { d.opt_bytes()? },
            },
            9 => Reply::Done { req },
            10 => Reply::Sessions {
                req,
                sessions: (0..d.u32()?)
                    .map(|_| Ok((d.u64()?, d.u64()?)))
                    .collect::<io::Result<_>>()?,
            },
            11 => Reply::Program {
                req,
                found: d.found()?,
            },
            12 => Reply::PathKind {
                req,
                kind: d.path_kind()?,
            },
            13 => Reply::ListDir {
                req,
                entries: (0..d.u32()?)
                    .map(|_| Ok((d.bytes()?, d.path_kind()?)))
                    .collect::<io::Result<_>>()?,
            },
            21 => Reply::ReadFile {
                req,
                content: d.bytes()?,
            },
            // Tag 14 retired (was minor 5 ProcessFacts).
            15 => {
                let command = match d.u8()? {
                    0 => None,
                    _ => {
                        let argv = (0..d.u32()?)
                            .map(|_| d.string())
                            .collect::<io::Result<Vec<_>>>()?;
                        let exe = d.opt_bytes()?.map(|b| PathBuf::from(OsString::from_vec(b)));
                        let env = (0..d.u32()?)
                            .map(|_| Ok((d.string()?, d.string()?)))
                            .collect::<io::Result<Vec<_>>>()?;
                        let env_remove = (0..d.u32()?)
                            .map(|_| d.string())
                            .collect::<io::Result<Vec<_>>>()?;
                        Some(ProcessCommand {
                            argv,
                            exe,
                            env,
                            env_remove,
                        })
                    }
                };
                Reply::ProcessCommand { req, command }
            }
            16 => Reply::Upgrade {
                req,
                outcome: match d.u8()? {
                    0 => UpgradeOutcome::Current,
                    code => UpgradeOutcome::Unknown(code),
                },
            },
            17 => Reply::ProcessDescendant {
                req,
                descendant: d.u8()? != 0,
            },
            18 => Reply::ForegroundNames {
                req,
                names: (0..d.u32()?)
                    .map(|_| d.string())
                    .collect::<io::Result<Vec<_>>>()?,
            },
            19 => Reply::HandedOff {
                req,
                pid: d.u32()?,
                tag: d.u64()?,
                snapshot: d.opt_bytes()?,
                output: d.bytes()?,
                truncated: d.u8()? != 0,
                modes: if d.is_empty() { None } else { d.opt_bytes()? },
            },
            20 => Reply::Adopted { req, id: d.u64()? },
            _ => Reply::Unknown,
        })
    }

    /// The request this answers (`None` for unsolicited messages).
    fn req(&self) -> Option<u64> {
        match self {
            Reply::Exited { .. } | Reply::Unknown => None,
            Reply::Hello { req, .. }
            | Reply::Spawned { req, .. }
            | Reply::Failed { req, .. }
            | Reply::Foreground { req, .. }
            | Reply::ProcessCwd { req, .. }
            | Reply::DefaultShell { req, .. }
            | Reply::Attached { req, .. }
            | Reply::Done { req }
            | Reply::Sessions { req, .. }
            | Reply::Program { req, .. }
            | Reply::PathKind { req, .. }
            | Reply::ListDir { req, .. }
            | Reply::ReadFile { req, .. }
            | Reply::ProcessCommand { req, .. }
            | Reply::Upgrade { req, .. }
            | Reply::ProcessDescendant { req, .. }
            | Reply::ForegroundNames { req, .. }
            | Reply::HandedOff { req, .. }
            | Reply::Adopted { req, .. } => Some(*req),
        }
    }

    /// A PTY master descriptor comes with this message.
    fn carries_fd(&self) -> bool {
        matches!(
            self,
            Reply::Spawned { .. } | Reply::Attached { .. } | Reply::HandedOff { .. }
        )
    }
}

// ---- transport ---------------------------------------------------------------------------

/// A write to a peer that is gone is an error, never a SIGPIPE: the flag where there is one,
/// the socket option on macOS ([`quiet`]).
#[cfg(not(target_vendor = "apple"))]
const SEND_FLAGS: SendFlags = SendFlags::NOSIGNAL;
#[cfg(target_vendor = "apple")]
const SEND_FLAGS: SendFlags = SendFlags::empty();

/// Received descriptors are close-on-exec: atomically where the system can, right after
/// receiving them on macOS (whose spawns pass on nothing they were not told to anyway).
#[cfg(not(target_vendor = "apple"))]
const RECV_FLAGS: RecvFlags = RecvFlags::CMSG_CLOEXEC;
#[cfg(target_vendor = "apple")]
const RECV_FLAGS: RecvFlags = RecvFlags::empty();

/// Prepare a socket for [`send_frame`]: no SIGPIPE for the process when the peer is gone
/// (the app is not a Rust program that ignores it).
fn quiet(socket: &UnixStream) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    rustix::net::sockopt::set_socket_nosigpipe(socket, true)?;
    let _ = socket;
    Ok(())
}

/// Sends one frame, with `fd` attached when given.
fn send_frame(socket: &UnixStream, frame: &[u8], fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut ancillary = SendAncillaryBuffer::new(&mut space);
    let fds;
    if let Some(fd) = fd {
        fds = [fd];
        ancillary.push(SendAncillaryMessage::ScmRights(&fds));
    }
    let mut sent =
        rustix::net::sendmsg(socket, &[IoSlice::new(frame)], &mut ancillary, SEND_FLAGS)?;
    // The descriptor went with the first chunk; send whatever is left plainly.
    while sent < frame.len() {
        sent += rustix::net::send(socket, &frame[sent..], SEND_FLAGS)?;
    }
    Ok(())
}

/// Reads frames and collects descriptors that arrive with them.
struct Receiver {
    socket: UnixStream,
    buffer: Vec<u8>,
    fds: VecDeque<OwnedFd>,
}

impl Receiver {
    fn new(socket: UnixStream) -> Self {
        Self {
            socket,
            buffer: Vec::new(),
            fds: VecDeque::new(),
        }
    }

    /// The next frame's payload; `None` at end of stream.
    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut chunk = vec![0u8; 64 << 10];
        loop {
            if self.buffer.len() >= 4 {
                let len =
                    u32::from_le_bytes(self.buffer[..4].try_into().expect("4 bytes")) as usize;
                if len > MAX_FRAME {
                    return Err(invalid("frame too large"));
                }
                if self.buffer.len() >= 4 + len {
                    let payload = self.buffer[4..4 + len].to_vec();
                    self.buffer.drain(..4 + len);
                    return Ok(Some(payload));
                }
            }
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
            let mut ancillary = RecvAncillaryBuffer::new(&mut space);
            let received = match rustix::net::recvmsg(
                &self.socket,
                &mut [IoSliceMut::new(&mut chunk)],
                &mut ancillary,
                RECV_FLAGS,
            ) {
                Err(rustix::io::Errno::INTR) => continue,
                result => result?,
            };
            for message in ancillary.drain() {
                if let RecvAncillaryMessage::ScmRights(fds) = message {
                    for fd in fds {
                        #[cfg(target_vendor = "apple")]
                        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
                        self.fds.push_back(fd);
                    }
                }
            }
            if received.bytes == 0 {
                return Ok(None);
            }
            self.buffer.extend_from_slice(&chunk[..received.bytes]);
        }
    }
}

// ---- client ------------------------------------------------------------------------------

/// The connection to an agent.
pub(crate) struct Client {
    writer: Mutex<UnixStream>,
    state: Mutex<State>,
    changed: Condvar,
    next: AtomicU64,
    /// The agent runs next to this process (same machine, same process ids): what can be
    /// read here is not asked for.
    local: bool,
    /// The agent keeps sessions when this client leaves.
    persistent: bool,
    /// The agent's process id, from its hello.
    agent_pid: AtomicU32,
    /// The agent's minor protocol version, from its hello.
    agent_minor: AtomicU16,
    /// The process the agent was started through (gone with the agent).
    _agent: Option<Mutex<std::process::Child>>,
}

#[derive(Default)]
struct State {
    /// The requests that callers wait for, each with its reply once that is here.
    replies: HashMap<u64, Option<(Reply, Option<OwnedFd>)>>,
    exits: HashMap<u64, ExitStatus>,
    /// Sessions this client detached from: their children are no longer its concern.
    detached: HashSet<u64>,
    closed: bool,
}

/// How a client reaches its agent.
pub(crate) struct Link {
    pub(crate) socket: UnixStream,
    pub(crate) local: bool,
    pub(crate) persistent: bool,
    pub(crate) process: Option<std::process::Child>,
}

impl Client {
    /// Talks to an agent on `link.socket`: reads its replies on a thread and greets it (no
    /// answer within [`HELLO_TIMEOUT`] means it did not start).
    pub(crate) fn connect(link: Link) -> io::Result<Arc<Client>> {
        let Link {
            socket,
            local,
            persistent,
            process,
        } = link;
        quiet(&socket)?;
        let client = Arc::new(Client {
            writer: Mutex::new(socket.try_clone()?),
            state: Mutex::default(),
            changed: Condvar::new(),
            next: AtomicU64::new(1),
            local,
            persistent,
            agent_pid: AtomicU32::new(0),
            agent_minor: AtomicU16::new(0),
            _agent: process.map(Mutex::new),
        });
        let reader = Arc::downgrade(&client);
        std::thread::Builder::new()
            .name("pytty-pty-agent".into())
            .spawn(move || {
                let mut receiver = Receiver::new(socket);
                while let Ok(Some(payload)) = receiver.next() {
                    let Some(client) = reader.upgrade() else {
                        return;
                    };
                    let Ok(reply) = Reply::decode(&payload) else {
                        continue;
                    };
                    let fd = reply
                        .carries_fd()
                        .then(|| receiver.fds.pop_front())
                        .flatten();
                    let mut state = client.state.lock();
                    match (&reply, reply.req()) {
                        (Reply::Exited { id, code, signal }, _) => {
                            state.exits.insert(
                                *id,
                                ExitStatus {
                                    code: *code,
                                    signal: *signal,
                                },
                            );
                        }
                        // Number 0 is for requests nobody waits on.
                        (_, Some(0) | None) => {}
                        (_, Some(req)) => {
                            // Without a slot, the caller gave up waiting.
                            if let Some(slot) = state.replies.get_mut(&req) {
                                *slot = Some((reply, fd));
                            }
                        }
                    }
                    client.changed.notify_all();
                }
                if let Some(client) = reader.upgrade() {
                    client.state.lock().closed = true;
                    client.changed.notify_all();
                }
            })?;

        let hello = |req| Request::Hello {
            req,
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
        };
        match client.call_until(hello, Some(Instant::now() + HELLO_TIMEOUT))? {
            (
                Reply::Hello {
                    major: PROTOCOL_MAJOR,
                    minor,
                    pid,
                    ..
                },
                _,
            ) => {
                client.agent_pid.store(pid, Ordering::Relaxed);
                client.agent_minor.store(minor, Ordering::Relaxed);
                Ok(client)
            }
            (Reply::Hello { major, minor, .. }, _) => Err(io::Error::other(format!(
                "the agent speaks protocol {major}.{minor}, not {PROTOCOL_MAJOR}.{PROTOCOL_MINOR}"
            ))),
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to hello")),
        }
    }

    pub(crate) fn agent_pid(&self) -> u32 {
        self.agent_pid.load(Ordering::Relaxed)
    }

    /// The agent's protocol version: major and minor.
    pub(crate) fn agent_version(&self) -> (u16, u16) {
        (PROTOCOL_MAJOR, self.agent_minor.load(Ordering::Relaxed))
    }

    /// The agent knows [`Request::Upgrade`].
    pub(crate) fn can_upgrade(&self) -> bool {
        self.agent_version().1 >= UPGRADE_MINOR
    }

    /// The agent knows [`Request::HandOff`] and [`Request::Adopt`].
    pub(crate) fn can_migrate(&self) -> bool {
        self.agent_version().1 >= MIGRATE_MINOR
    }

    /// Asks the daemon to replace itself with `program args` (ADR 0023). `Ok(true)` when it
    /// did: the connection closed at its `exec`, and a new one reaches the new image.
    /// `Ok(false)` when it already runs that file. An `Unsupported` error from a daemon of
    /// a minor version before [`UPGRADE_MINOR`], which is not asked.
    pub(crate) fn upgrade(&self, program: &Path, args: &[OsString]) -> io::Result<bool> {
        let (major, minor) = self.agent_version();
        if !self.can_upgrade() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "the daemon speaks protocol {major}.{minor}, before {major}.{UPGRADE_MINOR}"
                ),
            ));
        }
        let program = program.as_os_str().as_bytes().to_vec();
        let args = args.iter().map(|arg| arg.as_bytes().to_vec()).collect();
        let request = |req| Request::Upgrade { req, program, args };
        match self.call_until(request, Some(Instant::now() + UPGRADE_TIMEOUT)) {
            Ok((Reply::Upgrade { outcome, .. }, _)) => match outcome {
                UpgradeOutcome::Current => Ok(false),
                UpgradeOutcome::Unknown(code) => Err(invalid(&format!("upgrade outcome {code}"))),
            },
            Ok((Reply::Failed { message, .. }, _)) => Err(io::Error::other(message)),
            Ok(_) => Err(invalid("unexpected reply to upgrade")),
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(true),
            Err(err) => Err(err),
        }
    }

    /// The connection is still up.
    pub(crate) fn connected(&self) -> bool {
        !self.state.lock().closed
    }

    fn send(&self, request: &Request, fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
        send_frame(&self.writer.lock(), &request.encode(), fd)
    }

    /// Sends `request` (made with a fresh number) and waits for its reply.
    fn call(&self, request: impl FnOnce(u64) -> Request) -> io::Result<(Reply, Option<OwnedFd>)> {
        self.call_until(request, None)
    }

    fn call_until(
        &self,
        request: impl FnOnce(u64) -> Request,
        deadline: Option<Instant>,
    ) -> io::Result<(Reply, Option<OwnedFd>)> {
        self.call_with_fd_until(request, None, deadline)
    }

    fn call_with_fd_until(
        &self,
        request: impl FnOnce(u64) -> Request,
        fd: Option<BorrowedFd<'_>>,
        deadline: Option<Instant>,
    ) -> io::Result<(Reply, Option<OwnedFd>)> {
        let req = self.next.fetch_add(1, Ordering::Relaxed);
        self.state.lock().replies.insert(req, None);
        let sent = self.send(&request(req), fd);
        let mut state = self.state.lock();
        let reply = sent.and_then(|()| self.wait_reply(&mut state, req, deadline));
        state.replies.remove(&req);
        reply
    }

    fn wait_reply(
        &self,
        state: &mut MutexGuard<'_, State>,
        req: u64,
        deadline: Option<Instant>,
    ) -> io::Result<(Reply, Option<OwnedFd>)> {
        loop {
            if let Some(reply) = state.replies.get_mut(&req).and_then(Option::take) {
                return Ok(reply);
            }
            if state.closed {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "pytty pty agent exited",
                ));
            }
            match deadline {
                Some(deadline) => {
                    if self.changed.wait_until(state, deadline).timed_out() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "the pty agent did not answer",
                        ));
                    }
                }
                None => self.changed.wait(state),
            }
        }
    }

    /// A [`Pty`] around a master descriptor the agent passed.
    fn pty(self: &Arc<Self>, fd: OwnedFd, id: u64, pid: u32, replay: Vec<u8>) -> io::Result<Pty> {
        unix::set_nonblocking(&fd)?;
        let file = File::from(fd);
        let stop = Stop::new()?;
        Ok(Pty {
            reader: PtyReader::remote(file.try_clone()?, stop.clone(), replay),
            writer: PtyWriter::file(file.try_clone()?),
            master: crate::PtyMaster(AnyMaster::Remote(RemoteMaster {
                fd: file.into(),
                id,
                client: self.clone(),
            })),
            child: crate::Child(AnyChild::Remote(RemoteChild {
                id,
                pid,
                client: self.clone(),
                status: OnceLock::new(),
                stop,
            })),
        })
    }

    pub(crate) fn spawn(
        self: &Arc<Self>,
        command: &Command,
        size: PtySize,
        tag: u64,
    ) -> io::Result<Pty> {
        let spec = self.spec(command, size, tag);
        match self.call(|req| Request::Spawn { req, spec })? {
            (Reply::Spawned { id, pid, .. }, Some(fd)) => self.pty(fd, id, pid, Vec::new()),
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to spawn")),
        }
    }

    /// Where the agent finds the program of `command`, as it would start it.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn find_program(&self, command: &Command) -> Result<PathBuf, ProgramError> {
        self.find_program_until(command, None)
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn find_program_within(
        &self,
        command: &Command,
        timeout: Duration,
    ) -> Result<PathBuf, ProgramError> {
        self.find_program_until(command, Some(Instant::now() + timeout))
    }

    fn find_program_until(
        &self,
        command: &Command,
        deadline: Option<Instant>,
    ) -> Result<PathBuf, ProgramError> {
        let spec = self.spec(command, PtySize::default(), 0);
        match self.call_until(|req| Request::FindProgram { req, spec }, deadline) {
            Ok((Reply::Program { found, .. }, _)) => {
                found.map(|path| PathBuf::from(OsString::from_vec(path)))
            }
            // An agent of an older minor version does not know the request.
            Ok((Reply::Failed { message, .. }, _)) => Err(ProgramError::Unchecked(message)),
            Ok(_) => Err(ProgramError::Unchecked(
                "unexpected reply of the pytty pty agent".into(),
            )),
            Err(err) => Err(ProgramError::Unchecked(err.to_string())),
        }
    }

    /// What the agent sees at `path`, when it answers within `timeout`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn path_kind(&self, path: &Path, timeout: Duration) -> io::Result<PathKind> {
        let path = path.as_os_str().as_bytes().to_vec();
        let deadline = Instant::now() + timeout;
        match self.call_until(|req| Request::PathKind { req, path }, Some(deadline))? {
            (Reply::PathKind { kind, .. }, _) => Ok(kind),
            // An agent of an older minor version does not know the request.
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to path kind")),
        }
    }

    /// The entries of the folder at `path` as the agent sees them ([`crate::list_dir`]).
    /// Waits as long as the agent's disk takes.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn list_dir(&self, path: &Path) -> io::Result<Vec<(OsString, PathKind)>> {
        let path = path.as_os_str().as_bytes().to_vec();
        match self.call(|req| Request::ListDir { req, path })? {
            (Reply::ListDir { entries, .. }, _) => Ok(entries
                .into_iter()
                .map(|(name, kind)| (OsString::from_vec(name), kind))
                .collect()),
            // An agent of an older minor version does not know the request.
            (Reply::Failed { message, .. }, _) if message == UNKNOWN_REQUEST => Err(
                io::Error::new(io::ErrorKind::Unsupported, "the agent cannot list folders"),
            ),
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to list dir")),
        }
    }

    /// The content of the file at `path` as the agent sees it ([`crate::read_file`]). Waits
    /// as long as the agent's disk takes.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn read_file(&self, path: &Path, max: usize) -> io::Result<Vec<u8>> {
        let path = path.as_os_str().as_bytes().to_vec();
        let max = max as u64;
        match self.call(|req| Request::ReadFile { req, path, max })? {
            (Reply::ReadFile { content, .. }, _) => Ok(content),
            // Also an agent of an older minor version, which does not know the request.
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to read file")),
        }
    }

    /// `command` as plain data for the agent.
    fn spec(&self, command: &Command, size: PtySize, tag: u64) -> SpawnSpec {
        let bytes = |s: &OsString| s.as_bytes().to_vec();
        // An agent next to this process starts the program with this process's environment
        // (the agent may be older than this process); one elsewhere applies the changes to
        // its own, which is the environment of the place the program runs in.
        let env = if self.local {
            let vars = command.environment().into_iter();
            vars.map(|(key, value)| (bytes(&key), Some(bytes(&value))))
                .collect()
        } else {
            let changes = command.env.iter();
            changes
                .map(|(k, v)| (bytes(k), v.as_ref().map(bytes)))
                .collect()
        };
        SpawnSpec {
            program: command.program.as_ref().map(bytes),
            args: command.args.iter().map(bytes).collect(),
            // The agent checks the directory: this side's paths may not be its own.
            cwd: command
                .cwd
                .as_ref()
                .map(|c| c.as_os_str().as_bytes().to_vec()),
            env,
            size: [size.cols, size.rows, size.cell_width, size.cell_height],
            clean_env: self.local,
            tag,
        }
    }

    pub(crate) fn attach(self: &Arc<Self>, id: u64) -> io::Result<AttachedParts> {
        match self.call(|req| Request::Attach { req, id })? {
            (
                Reply::Attached {
                    pid,
                    snapshot,
                    output,
                    truncated,
                    modes,
                    ..
                },
                Some(fd),
            ) => {
                let size = unix::terminal_size(&fd)?;
                let pty = self.pty(fd, id, pid, output)?;
                Ok(AttachedParts {
                    pty,
                    snapshot,
                    size,
                    truncated,
                    modes,
                })
            }
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to attach")),
        }
    }

    /// The sessions nobody is attached to, each with its tag.
    pub(crate) fn sessions(&self) -> io::Result<Vec<(u64, u64)>> {
        match self.call(|req| Request::Sessions { req })? {
            (Reply::Sessions { sessions, .. }, _) => Ok(sessions),
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to sessions")),
        }
    }

    pub(crate) fn hangup(&self, id: u64) -> io::Result<()> {
        self.send(&Request::Hangup { req: 0, id }, None)
    }

    pub(crate) fn handoff(&self, id: u64) -> io::Result<crate::daemon::HandedOff> {
        let (major, minor) = self.agent_version();
        if !self.can_migrate() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "the daemon speaks protocol {major}.{minor}, before {major}.{MIGRATE_MINOR}"
                ),
            ));
        }
        match self.call(|req| Request::HandOff { req, id })? {
            (
                Reply::HandedOff {
                    pid,
                    tag,
                    snapshot,
                    output,
                    truncated,
                    modes,
                    ..
                },
                Some(master),
            ) => {
                self.forget(id);
                let size = unix::terminal_size(&master).unwrap_or_default();
                Ok(crate::daemon::HandedOff {
                    master,
                    pid,
                    tag,
                    size,
                    snapshot,
                    output,
                    truncated,
                    modes,
                })
            }
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to handoff")),
        }
    }

    pub(crate) fn adopt_session(&self, session: crate::daemon::AdoptSession) -> io::Result<u64> {
        let (major, minor) = self.agent_version();
        if !self.can_migrate() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "the daemon speaks protocol {major}.{minor}, before {major}.{MIGRATE_MINOR}"
                ),
            ));
        }
        let crate::daemon::AdoptSession {
            master,
            pid,
            tag,
            snapshot,
            output,
            truncated,
            modes,
        } = session;
        match self.call_with_fd_until(
            |req| Request::Adopt {
                req,
                pid,
                tag,
                snapshot,
                output,
                truncated,
                modes,
            },
            Some(master.as_fd()),
            None,
        )? {
            (Reply::Adopted { id, .. }, _) => Ok(id),
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to adopt")),
        }
    }

    pub(crate) fn report_modes(&self, id: u64, modes: Vec<u8>) -> io::Result<()> {
        self.send(&Request::Modes { req: 0, id, modes }, None)
    }

    pub(crate) fn end_all(&self) -> io::Result<()> {
        match self.call(|req| Request::EndAll { req })? {
            (Reply::Done { .. }, _) => Ok(()),
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to end all")),
        }
    }

    fn foreground(&self, id: u64) -> Option<ProcessInfo> {
        match self.call(|req| Request::Foreground { req, id }).ok()? {
            (
                Reply::Foreground {
                    process: Some((pid, name)),
                    ..
                },
                _,
            ) => Some(ProcessInfo { pid, name }),
            _ => None,
        }
    }

    #[cfg(target_os = "linux")]
    fn foreground_names(&self, id: u64) -> Option<Vec<String>> {
        if self.agent_minor.load(Ordering::Relaxed) < 9 {
            return self.foreground(id).map(|p| p.names());
        }
        match self.call(|req| Request::ForegroundNames { req, id }).ok()? {
            (Reply::ForegroundNames { names, .. }, _) => (!names.is_empty()).then_some(names),
            (Reply::Failed { message, .. }, _) if message == UNKNOWN_REQUEST => {
                self.foreground(id).map(|p| p.names())
            }
            _ => None,
        }
    }

    /// For an agent elsewhere (the Flatpak host): here the process can be asked itself.
    /// `None` also when the agent has not answered at `deadline`.
    pub(crate) fn process_cwd(&self, pid: u32, deadline: Option<Instant>) -> Option<PathBuf> {
        let request = |req| Request::ProcessCwd { req, pid };
        match self.call_until(request, deadline).ok()? {
            (
                Reply::ProcessCwd {
                    path: Some(path), ..
                },
                _,
            ) => Some(PathBuf::from(OsString::from_vec(path))),
            _ => None,
        }
    }

    pub(crate) fn process_command(&self, pid: u32, deadline: Instant) -> Option<ProcessCommand> {
        let request = |req| Request::ProcessCommand { req, pid };
        match self.call_until(request, Some(deadline)).ok()? {
            (Reply::ProcessCommand { command, .. }, _) => command,
            _ => None,
        }
    }

    pub(crate) fn process_is_descendant(
        &self,
        pid: u32,
        ancestor: u32,
        deadline: Instant,
    ) -> Option<bool> {
        let request = |req| Request::ProcessDescendant { req, pid, ancestor };
        match self.call_until(request, Some(deadline)).ok()? {
            (Reply::ProcessDescendant { descendant, .. }, _) => Some(descendant),
            _ => None,
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn default_shell(&self) -> io::Result<OsString> {
        match self.call(|req| Request::DefaultShell { req })? {
            (Reply::DefaultShell { program, .. }, _) => Ok(OsString::from_vec(program)),
            _ => Err(invalid("unexpected reply to default shell")),
        }
    }

    fn exited(&self, id: u64) -> Option<ExitStatus> {
        self.state.lock().exits.get(&id).copied()
    }

    fn forget(&self, id: u64) {
        self.state.lock().detached.insert(id);
        self.changed.notify_all();
    }

    fn forgotten(&self, id: u64) -> bool {
        self.state.lock().detached.contains(&id)
    }

    fn wait_exit(&self, id: u64, pid: u32) -> io::Result<ExitStatus> {
        let mut state = self.state.lock();
        loop {
            if let Some(status) = state.exits.get(&id) {
                return Ok(*status);
            }
            if state.detached.contains(&id) {
                return Err(io::Error::other("detached from the session"));
            }
            if state.closed {
                break;
            }
            self.changed.wait(&mut state);
        }
        drop(state);
        if !self.local {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "pytty pty agent exited",
            ));
        }
        // The agent died and took the exit status with it; the program runs on. Its end
        // is still worth telling, if not how it ended.
        while unix::process_exists(pid) {
            std::thread::sleep(ORPHAN_POLL);
        }
        Ok(ExitStatus {
            code: None,
            signal: None,
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Ends the reader thread, and tells the agent that this client left.
        let _ = self.writer.get_mut().shutdown(std::net::Shutdown::Both);
    }
}

// ---- agent -------------------------------------------------------------------------------

/// The agent's side: the sessions it runs and the clients it serves.
pub(crate) struct Server {
    /// Sessions outlive their client, and the agent ends when nothing is left.
    persistent: bool,
    /// Each program starts through this `--scope-exec` launcher ([`crate::scope`]): in a
    /// systemd scope of its own.
    launcher: Option<PathBuf>,
    sessions: Mutex<HashMap<u64, Arc<Entry>>>,
    /// The programs that a thread waits for: those of the sessions, and those that were
    /// hung up and are not reaped yet.
    waiting: Mutex<HashSet<u32>>,
    /// Connected clients. Locked before `sessions` where both are.
    clients: Mutex<usize>,
    /// Called when a persistent agent has no client and no session left.
    on_idle: Box<dyn Fn() + Send + Sync>,
    path_kind: fn(&Path) -> PathKind,
    /// How many threads look at a path now.
    path_lookups: AtomicUsize,
    /// The listening socket and the lock of a daemon: what lives through an `exec` of
    /// itself besides the sessions. Unset for an agent that cannot replace itself.
    own_fds: OnceLock<[RawFd; 2]>,
    /// Held while a connection is accepted, and by a replacement from the freeze on: a
    /// connection that comes then waits in the queue of the socket for the new image.
    pub(crate) accepting: Mutex<()>,
}

struct Entry {
    id: u64,
    tag: u64,
    master: crate::PtyMaster,
    /// The master again: passed to clients, read while none is attached.
    file: File,
    child: Arc<crate::Child>,
    state: Mutex<EntryState>,
    /// The last [`Request::Modes`], kept for the life of the session.
    modes: Mutex<Option<Vec<u8>>>,
}

#[derive(Default)]
struct EntryState {
    owner: Option<Arc<Connection>>,
    /// Hung up by its client: it ends with that client at the latest.
    hung: bool,
    drain: Option<Drain>,
    snapshot: Option<Vec<u8>>,
}

struct Connection {
    writer: Mutex<UnixStream>,
}

impl Connection {
    fn reply(&self, message: &Reply, fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
        send_frame(&self.writer.lock(), &message.encode(), fd)
    }

    fn fail(&self, req: u64, message: impl Into<String>) -> io::Result<()> {
        self.reply(
            &Reply::Failed {
                req,
                message: message.into(),
            },
            None,
        )
    }
}

/// The end of a terminal's output, kept while nobody is attached.
#[derive(Default)]
struct Ring {
    data: VecDeque<u8>,
    truncated: bool,
}

impl Ring {
    fn push(&mut self, bytes: &[u8], capacity: usize) {
        let kept = &bytes[bytes.len().saturating_sub(capacity)..];
        let excess = (self.data.len() + kept.len()).saturating_sub(capacity);
        self.data.drain(..excess);
        self.truncated |= excess > 0 || kept.len() < bytes.len();
        self.data.extend(kept);
    }

    /// The output in order. What is left of a cut line goes with the cut when the line
    /// ends soon, so the output does not begin inside an escape sequence.
    fn into_output(mut self) -> (Vec<u8>, bool) {
        const LINE: usize = 4096;
        if self.truncated
            && let Some(newline) = self.data.iter().take(LINE).position(|&b| b == b'\n')
        {
            self.data.drain(..=newline);
        }
        (self.data.into(), self.truncated)
    }
}

/// Reads a detached session's terminal on a thread, so its program never waits for a
/// reader.
struct Drain {
    stop: Arc<Stop>,
    thread: Option<std::thread::JoinHandle<Ring>>,
}

impl Drain {
    fn start(terminal: &File) -> io::Result<Self> {
        Self::start_with(terminal, Ring::default())
    }

    /// A drain that goes on with the output that an earlier one kept.
    fn start_with(terminal: &File, mut ring: Ring) -> io::Result<Self> {
        let mut terminal = terminal.try_clone()?;
        let stop = Stop::new()?;
        let stopper = stop.clone();
        let thread = std::thread::Builder::new()
            .name("pytty-pty-drain".into())
            .spawn(move || {
                let mut buf = vec![0u8; 64 << 10];
                while !stopper.stopped() {
                    match terminal.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => ring.push(&buf[..n], DETACHED_OUTPUT),
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                            let wake = Some(stopper.wake_fd());
                            if unix::wait_ready(&terminal, libc::POLLIN, wake).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                ring
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    /// Stop reading and hand over what was read.
    fn finish(self) -> (Vec<u8>, bool) {
        self.freeze().into_output()
    }

    /// Stop reading and hand over what was read, as it is kept.
    fn freeze(mut self) -> Ring {
        self.stop.stop();
        let ring = self.thread.take().and_then(|thread| thread.join().ok());
        ring.unwrap_or_default()
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl Server {
    pub(crate) fn new(
        persistent: bool,
        launcher: Option<PathBuf>,
        on_idle: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            persistent,
            launcher,
            sessions: Mutex::default(),
            waiting: Mutex::default(),
            clients: Mutex::new(0),
            on_idle: Box::new(on_idle),
            path_kind: PathKind::local,
            path_lookups: AtomicUsize::new(0),
            own_fds: OnceLock::new(),
            accepting: Mutex::new(()),
        })
    }

    /// Lets the daemon replace itself ([`Request::Upgrade`]): `socket` and `lock` are kept
    /// open through the `exec`.
    pub(crate) fn upgradable(&self, socket: RawFd, lock: RawFd) {
        let _ = self.own_fds.set([socket, lock]);
    }

    /// Serves a client on its own thread.
    pub(crate) fn accept(self: &Arc<Self>, socket: UnixStream) -> io::Result<()> {
        *self.clients.lock() += 1;
        let server = self.clone();
        let spawned = std::thread::Builder::new()
            .name("pytty-pty-client".into())
            .spawn(move || {
                let _ = server.serve(socket);
                server.client_left();
            });
        if spawned.is_err() {
            self.client_left();
        }
        spawned.map(drop)
    }

    fn client_left(&self) {
        *self.clients.lock() -= 1;
        self.check_idle();
    }

    /// Tells a persistent agent that has nothing left to do.
    pub(crate) fn check_idle(&self) {
        if !self.persistent {
            return;
        }
        let clients = self.clients.lock();
        if *clients == 0 && self.sessions.lock().is_empty() {
            (self.on_idle)();
        }
    }

    /// Serves one client until it goes away; its sessions are then left running
    /// (persistent) or hung up.
    pub(crate) fn serve(self: &Arc<Self>, socket: UnixStream) -> io::Result<()> {
        quiet(&socket)?;
        let connection = Arc::new(Connection {
            writer: Mutex::new(socket.try_clone()?),
        });
        let mut receiver = Receiver::new(socket);
        let served = self.requests(&connection, &mut receiver);
        self.release(&connection);
        served
    }

    fn requests(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        receiver: &mut Receiver,
    ) -> io::Result<()> {
        let Some(first) = receiver.next()? else {
            return Ok(());
        };
        match Request::decode(&first)? {
            Request::Hello {
                req,
                major: PROTOCOL_MAJOR,
                ..
            } => connection.reply(
                &Reply::Hello {
                    req,
                    major: PROTOCOL_MAJOR,
                    minor: PROTOCOL_MINOR,
                    pid: std::process::id(),
                },
                None,
            )?,
            Request::Hello { req, major, minor } => {
                let message = format!(
                    "protocol version {major}.{minor} is not served here \
                     (this agent speaks {PROTOCOL_MAJOR}.{PROTOCOL_MINOR})"
                );
                // The agent's standard error: the daemon's log (`ptyd.log`).
                eprintln!("pytty pty agent: refused a client: {message}");
                return connection.fail(req, message);
            }
            _ => return Err(invalid("the first message must be the hello")),
        }
        while let Some(payload) = receiver.next()? {
            // A request that does not decode has no number to answer to.
            let Ok(request) = Request::decode(&payload) else {
                continue;
            };
            let fd = request
                .carries_fd()
                .then(|| receiver.fds.pop_front())
                .flatten();
            self.handle(connection, request, fd)?;
        }
        Ok(())
    }

    fn handle(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        request: Request,
        incoming_fd: Option<OwnedFd>,
    ) -> io::Result<()> {
        let session = |id: u64| self.sessions.lock().get(&id).cloned();
        let owns = |state: &EntryState| {
            state
                .owner
                .as_ref()
                .is_some_and(|owner| Arc::ptr_eq(owner, connection))
        };
        match request {
            Request::Hello { req, .. } => connection.fail(req, "already greeted"),
            Request::Spawn { req, spec } => match spawn_spec(&spec, self.launcher.as_deref()) {
                Ok(pty) => self.adopt(connection, req, pty, &spec),
                Err(err) => connection.fail(req, err.to_string()),
            },
            Request::FindProgram { req, spec } => {
                let found = unix::find_program(&host_command(&spec))
                    .map(|path| path.into_os_string().into_vec());
                connection.reply(&Reply::Program { req, found }, None)
            }
            Request::PathKind { req, path } => self.look_at_path(connection, req, move |server| {
                let kind = (server.path_kind)(Path::new(OsStr::from_bytes(&path)));
                Reply::PathKind { req, kind }
            }),
            Request::ListDir { req, path } => self.look_at_path(connection, req, move |_| {
                match crate::list_dir_local(Path::new(OsStr::from_bytes(&path))) {
                    Ok(entries) => {
                        let entries = entries
                            .into_iter()
                            .map(|(name, kind)| (name.into_vec(), kind))
                            .collect();
                        Reply::ListDir { req, entries }
                    }
                    Err(err) => Reply::Failed {
                        req,
                        message: err.to_string(),
                    },
                }
            }),
            Request::ReadFile { req, path, max } => self.look_at_path(connection, req, move |_| {
                let max = usize::try_from(max).unwrap_or(MAX_FRAME).min(MAX_FRAME / 2);
                match crate::read_file_local(Path::new(OsStr::from_bytes(&path)), max) {
                    Ok(content) => Reply::ReadFile { req, content },
                    Err(err) => Reply::Failed {
                        req,
                        message: err.to_string(),
                    },
                }
            }),
            Request::Foreground { req, id } => {
                let process = session(id)
                    .and_then(|e| e.master.foreground_process(&e.child))
                    .map(|p| (p.pid, p.name));
                connection.reply(&Reply::Foreground { req, process }, None)
            }
            Request::ForegroundNames { req, id } => {
                let names = session(id)
                    .and_then(|e| {
                        #[cfg(target_os = "linux")]
                        {
                            e.master.foreground_command_names(&e.child)
                        }
                        #[cfg(not(target_os = "linux"))]
                        {
                            e.master.foreground_process(&e.child).map(|p| p.names())
                        }
                    })
                    .unwrap_or_default();
                connection.reply(&Reply::ForegroundNames { req, names }, None)
            }
            Request::ProcessCwd { req, pid } => {
                let path = unix::process_cwd(pid).map(|p| p.into_os_string().into_vec());
                connection.reply(&Reply::ProcessCwd { req, path }, None)
            }
            Request::ProcessCommand { req, pid } => {
                let command = unix::process_command(pid);
                connection.reply(&Reply::ProcessCommand { req, command }, None)
            }
            Request::ProcessDescendant { req, pid, ancestor } => {
                let descendant = unix::process_is_descendant(pid, ancestor);
                connection.reply(&Reply::ProcessDescendant { req, descendant }, None)
            }
            Request::DefaultShell { req } => {
                let program = unix::default_shell_program().into_vec();
                connection.reply(&Reply::DefaultShell { req, program }, None)
            }
            Request::Hangup { id, .. } => {
                // Its own session, or one nobody is attached to.
                if let Some(entry) = session(id) {
                    let mut state = entry.state.lock();
                    if owns(&state) {
                        state.hung = true;
                        let _ = entry.child.hangup();
                    } else if state.owner.is_none() {
                        drop(state);
                        self.end(&entry);
                    }
                }
                Ok(())
            }
            Request::Attach { req, id } => {
                let Some(entry) = session(id) else {
                    return connection.fail(req, "no such session");
                };
                let mut state = entry.state.lock();
                if state.owner.is_some() || state.hung {
                    return connection.fail(req, "the session is attached elsewhere");
                }
                let (output, truncated) = state.drain.take().map(Drain::finish).unwrap_or_default();
                state.owner = Some(connection.clone());
                let reply = Reply::Attached {
                    req,
                    pid: entry.child.pid(),
                    snapshot: state.snapshot.take(),
                    output,
                    truncated,
                    modes: entry.modes.lock().clone(),
                };
                drop(state);
                connection.reply(&reply, Some(entry.file.as_fd()))
            }
            Request::Detach { req, id, snapshot } => {
                let Some(entry) = session(id) else {
                    return connection.fail(req, "no such session");
                };
                let mut state = entry.state.lock();
                if !owns(&state) || state.hung {
                    return connection.fail(req, "not attached to the session");
                }
                match Drain::start(&entry.file) {
                    Ok(drain) => {
                        *state = EntryState {
                            drain: Some(drain),
                            snapshot,
                            ..Default::default()
                        };
                        drop(state);
                        connection.reply(&Reply::Done { req }, None)
                    }
                    Err(err) => connection.fail(req, err.to_string()),
                }
            }
            Request::Modes { id, modes, .. } => {
                if let Some(entry) = session(id)
                    && owns(&entry.state.lock())
                {
                    *entry.modes.lock() = Some(modes);
                }
                Ok(())
            }
            Request::Sessions { req } => {
                let mut sessions: Vec<(u64, u64)> = (self.sessions.lock().values())
                    .filter(|entry| {
                        let state = entry.state.lock();
                        state.owner.is_none() && !state.hung
                    })
                    .map(|entry| (entry.id, entry.tag))
                    .collect();
                sessions.sort_unstable();
                connection.reply(&Reply::Sessions { req, sessions }, None)
            }
            Request::EndAll { req } => {
                for entry in self.owned_by(connection) {
                    entry.state.lock().hung = true;
                    let _ = entry.child.hangup();
                }
                connection.reply(&Reply::Done { req }, None)
            }
            Request::Upgrade { req, program, args } => {
                let program = PathBuf::from(OsString::from_vec(program));
                let args: Vec<OsString> = args.into_iter().map(OsString::from_vec).collect();
                match self.replace(&program, &args) {
                    Ok(()) => {
                        let outcome = UpgradeOutcome::Current;
                        connection.reply(&Reply::Upgrade { req, outcome }, None)
                    }
                    Err(err) => {
                        eprintln!(
                            "pytty-ptyd: did not replace itself with {}: {err}",
                            program.display()
                        );
                        connection.fail(req, err.to_string())
                    }
                }
            }
            Request::HandOff { req, id } => {
                let entry = {
                    let mut sessions = self.sessions.lock();
                    let Some(entry) = sessions.get(&id).cloned() else {
                        return connection.fail(req, "no such session");
                    };
                    let state = entry.state.lock();
                    if state.hung {
                        return connection.fail(req, "session is ending");
                    }
                    if state.owner.is_some() && !owns(&state) {
                        return connection.fail(req, "the session is attached elsewhere");
                    }
                    drop(state);
                    sessions.remove(&id);
                    entry
                };
                let (drain, snapshot) = {
                    let mut state = entry.state.lock();
                    state.owner = None;
                    state.hung = true;
                    (state.drain.take(), state.snapshot.take())
                };
                let (output, truncated) = drain.map(Drain::finish).unwrap_or_default();
                let modes = entry.modes.lock().clone();
                let reply = Reply::HandedOff {
                    req,
                    pid: entry.child.pid(),
                    tag: entry.tag,
                    snapshot,
                    output,
                    truncated,
                    modes,
                };
                let res = connection.reply(&reply, Some(entry.file.as_fd()));
                drop(entry);
                self.check_idle();
                res
            }
            Request::Adopt {
                req,
                pid,
                tag,
                snapshot,
                output,
                truncated,
                modes,
            } => {
                let Some(master) = incoming_fd else {
                    return connection.fail(req, "adopt request missing PTY master fd");
                };
                if !rustix::termios::isatty(&master) {
                    return connection.fail(req, "adopted descriptor is not a terminal");
                }
                if let Err(err) = rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)
                    .map_err(io::Error::from)
                    .and_then(|()| unix::set_nonblocking(&master))
                {
                    return connection.fail(req, err.to_string());
                }
                let ext_fd = match master.try_clone() {
                    Ok(fd) => fd,
                    Err(err) => return connection.fail(req, err.to_string()),
                };
                let child = match unix::Child::adopt_external(pid, ext_fd) {
                    Ok(c) => Arc::new(crate::Child(AnyChild::Native(c))),
                    Err(err) => return connection.fail(req, err.to_string()),
                };
                let file = match master.try_clone().map(File::from) {
                    Ok(f) => f,
                    Err(err) => return connection.fail(req, err.to_string()),
                };
                let ring = Ring {
                    data: output.into(),
                    truncated,
                };
                let drain = match Drain::start_with(&file, ring) {
                    Ok(d) => d,
                    Err(err) => return connection.fail(req, err.to_string()),
                };
                let id = self.new_id();
                let entry = Arc::new(Entry {
                    id,
                    tag,
                    master: crate::PtyMaster(AnyMaster::Native(unix::Master::from_fd(master))),
                    state: Mutex::new(EntryState {
                        drain: Some(drain),
                        snapshot,
                        ..Default::default()
                    }),
                    file,
                    child: child.clone(),
                    modes: Mutex::new(modes),
                });
                self.sessions.lock().insert(id, entry);
                if let Err(err) = self.watch(id, child) {
                    self.sessions.lock().remove(&id);
                    return connection.fail(req, err.to_string());
                }
                connection.reply(&Reply::Adopted { req, id }, None)
            }
            Request::Unknown { req } => connection.fail(req, UNKNOWN_REQUEST),
        }
    }

    /// Answers a request about a path (such as [`Request::PathKind`]) with `answer` on a thread: a slow
    /// disk must not delay the other requests of the client.
    fn look_at_path(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        req: u64,
        answer: impl FnOnce(&Server) -> Reply + Send + 'static,
    ) -> io::Result<()> {
        if self.path_lookups.fetch_add(1, Ordering::SeqCst) >= MAX_PATH_LOOKUPS {
            self.path_lookups.fetch_sub(1, Ordering::SeqCst);
            return connection.fail(req, "too many path lookups wait for a disk");
        }
        let (server, client) = (self.clone(), connection.clone());
        let spawned = std::thread::Builder::new()
            .name("pytty-pty-path".into())
            .spawn(move || {
                let reply = answer(&server);
                server.path_lookups.fetch_sub(1, Ordering::SeqCst);
                let _ = client.reply(&reply, None);
            });
        match spawned {
            Ok(_) => Ok(()),
            Err(err) => {
                self.path_lookups.fetch_sub(1, Ordering::SeqCst);
                connection.fail(req, err.to_string())
            }
        }
    }

    /// Keeps a new terminal as a session of `connection` and tells it.
    fn adopt(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        req: u64,
        pty: Pty,
        spec: &SpawnSpec,
    ) -> io::Result<()> {
        let id = self.new_id();
        let pid = pty.child.pid();
        let child = Arc::new(pty.child);
        let entry = Arc::new(Entry {
            id,
            tag: spec.tag,
            master: pty.master,
            file: pty.reader.into_file(),
            child: child.clone(),
            state: Mutex::new(EntryState {
                owner: Some(connection.clone()),
                ..Default::default()
            }),
            modes: Mutex::default(),
        });
        self.sessions.lock().insert(id, entry.clone());
        let sent = connection.reply(&Reply::Spawned { req, id, pid }, Some(entry.file.as_fd()));
        drop(entry);
        self.watch(id, child)?;
        sent
    }

    /// Waits on a thread for the program of session `id`, then ends the session and tells
    /// its client.
    fn watch(self: &Arc<Self>, id: u64, child: Arc<crate::Child>) -> io::Result<()> {
        let pid = child.pid();
        self.waiting.lock().insert(pid);
        let server = self.clone();
        let spawned = std::thread::Builder::new()
            .name("pytty-pty-wait".into())
            .spawn(move || {
                let status = child.wait().unwrap_or(ExitStatus {
                    code: None,
                    signal: None,
                });
                server.waiting.lock().remove(&pid);
                // Gone from the table already when it was ended without waiting for it.
                if let Some(entry) = server.sessions.lock().remove(&id) {
                    let owner = entry.state.lock().owner.take();
                    if let Some(owner) = owner {
                        let exited = Reply::Exited {
                            id,
                            code: status.code,
                            signal: status.signal,
                        };
                        let _ = owner.reply(&exited, None);
                    }
                }
                server.check_idle();
            });
        if spawned.is_err() {
            self.waiting.lock().remove(&pid);
        }
        spawned.map(drop)
    }

    /// Waits on a thread for program `pid`, which no session has any more.
    fn reap(self: &Arc<Self>, pid: u32) {
        self.waiting.lock().insert(pid);
        let server = self.clone();
        let spawned = std::thread::Builder::new()
            .name("pytty-pty-reap".into())
            .spawn(move || {
                // Not a child (any more): an earlier image reaped it just before its exec.
                let _ = unix::reap_pid(pid);
                server.waiting.lock().remove(&pid);
            });
        if let Err(err) = spawned {
            self.waiting.lock().remove(&pid);
            eprintln!("pytty-ptyd: process {pid} stays a zombie: {err}");
        }
    }

    /// Makes the sessions of an earlier image of this daemon again (ADR 0023): each child
    /// from its pid, each terminal from its descriptor, read from now on by a drain that
    /// starts with the output that was kept. Waits for the programs of `reap`. A session
    /// that cannot be made again is dropped and logged; the others go on.
    pub(crate) fn restore(self: &Arc<Self>, sessions: Vec<SessionState>, reap: Vec<u32>) {
        for session in sessions {
            let (id, pid) = (session.id, session.pid);
            if let Err(err) = self.restore_session(session) {
                eprintln!("pytty-ptyd: session {id:016x} (process {pid}) is lost: {err}");
            }
        }
        for pid in reap {
            self.reap(pid);
        }
    }

    fn restore_session(self: &Arc<Self>, session: SessionState) -> io::Result<()> {
        let master = adopt_fd(session.master_fd)?;
        if !rustix::termios::isatty(&master) {
            return Err(io::Error::other("its descriptor is not a terminal"));
        }
        unix::set_nonblocking(&master)?;
        let child = if session.external {
            unix::Child::adopt_external(session.pid, master.try_clone()?)?
        } else {
            unix::Child::adopt(session.pid)?
        };
        let child = Arc::new(crate::Child(AnyChild::Native(child)));
        let file = File::from(master.try_clone()?);
        let ring = Ring {
            data: session.output.into(),
            truncated: session.truncated,
        };
        let entry = Arc::new(Entry {
            id: session.id,
            tag: session.tag,
            master: crate::PtyMaster(AnyMaster::Native(unix::Master::from_fd(master))),
            state: Mutex::new(EntryState {
                drain: Some(Drain::start_with(&file, ring)?),
                snapshot: session.snapshot,
                ..Default::default()
            }),
            file,
            child: child.clone(),
            modes: Mutex::new(session.modes),
        });
        let mut sessions = self.sessions.lock();
        if sessions.contains_key(&session.id) {
            return Err(io::Error::other("its id is taken"));
        }
        sessions.insert(session.id, entry);
        drop(sessions);
        self.watch(session.id, child)
    }

    /// A session number no other session of this user has had: a client that finds an old
    /// number in its saved state must not get somebody else's session for it.
    fn new_id(&self) -> u64 {
        let mut bytes = [0u8; 8];
        let random = File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
        let sessions = self.sessions.lock();
        let mut id = match random {
            Ok(()) => u64::from_le_bytes(bytes),
            Err(_) => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |since| since.as_nanos() as u64),
        };
        while id == 0 || sessions.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        id
    }

    fn owned_by(&self, connection: &Arc<Connection>) -> Vec<Arc<Entry>> {
        (self.sessions.lock().values())
            .filter(|entry| {
                let state = entry.state.lock();
                state
                    .owner
                    .as_ref()
                    .is_some_and(|owner| Arc::ptr_eq(owner, connection))
            })
            .cloned()
            .collect()
    }

    /// Hang up a session and let go of its terminal, without waiting for its program.
    fn end(&self, entry: &Entry) {
        let _ = entry.child.hangup();
        self.sessions.lock().remove(&entry.id);
    }

    /// A client went away: its sessions run on without it (persistent, and not hung up by
    /// it), or end.
    fn release(&self, connection: &Arc<Connection>) {
        for entry in self.owned_by(connection) {
            let mut state = entry.state.lock();
            let keep = self.persistent && !state.hung;
            *state = EntryState::default();
            if keep {
                state.drain = Drain::start(&entry.file).ok();
            } else {
                drop(state);
                self.end(&entry);
            }
        }
    }
}

/// Takes a descriptor that an earlier image of this process kept open through its `exec`,
/// and makes it close-on-exec again.
pub(crate) fn adopt_fd(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: only asks about the descriptor; one that is not open gives EBADF, and is
    // then never owned (closing it would be a fault).
    if fd <= 2 || unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(io::Error::other(format!("descriptor {fd} is not open")));
    }
    // SAFETY: open, and the state names each descriptor one time for one owner.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
    Ok(fd)
}

fn spawn_spec(spec: &SpawnSpec, launcher: Option<&Path>) -> io::Result<Pty> {
    let [cols, rows, cell_width, cell_height] = spec.size;
    unix::spawn_via(
        &host_command(spec),
        PtySize {
            cols,
            rows,
            cell_width,
            cell_height,
        },
        launcher,
    )
}

/// The command that `spec` describes, as the agent runs it.
fn host_command(spec: &SpawnSpec) -> Command {
    let os = |b: &Vec<u8>| OsString::from_vec(b.clone());
    let mut command = Command {
        program: spec.program.as_ref().map(os),
        args: spec.args.iter().map(os).collect(),
        cwd: spec.cwd.as_ref().map(|c| PathBuf::from(os(c))),
        env: spec
            .env
            .iter()
            .map(|(k, v)| (os(k), v.as_ref().map(os)))
            .collect(),
        clean_env: spec.clean_env,
    };
    // A login shell on the host should not inherit the host agent's own variable.
    command.env.retain(|(key, _)| key != "PYTTY_HOST_AGENT");
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        let spawn = Request::Spawn {
            req: 7,
            spec: SpawnSpec {
                program: Some(b"/bin/bash".to_vec()),
                args: vec![b"-l".to_vec()],
                cwd: None,
                env: vec![
                    (b"TERM".to_vec(), Some(b"xterm-256color".to_vec())),
                    (b"LINES".to_vec(), None),
                ],
                size: [80, 24, 9, 18],
                clean_env: true,
                tag: 12,
            },
        };
        for request in [
            Request::Hello {
                req: 1,
                major: 3,
                minor: 4,
            },
            spawn,
            Request::Foreground { req: 1, id: 7 },
            Request::ProcessCwd { req: 2, pid: 42 },
            Request::DefaultShell { req: 3 },
            Request::Hangup { req: 0, id: 7 },
            Request::Attach { req: 4, id: 7 },
            Request::Detach {
                req: 5,
                id: 7,
                snapshot: Some(b"screen".to_vec()),
            },
            Request::Detach {
                req: 5,
                id: 7,
                snapshot: None,
            },
            Request::Sessions { req: 6 },
            Request::EndAll { req: 8 },
            Request::FindProgram {
                req: 9,
                spec: SpawnSpec {
                    program: Some(b"zsh".to_vec()),
                    env: vec![(b"PATH".to_vec(), Some(b"/usr/bin".to_vec()))],
                    ..SpawnSpec::default()
                },
            },
            Request::PathKind {
                req: 10,
                path: b"/home/u/a b".to_vec(),
            },
            Request::Modes {
                req: 0,
                id: 7,
                modes: b"\x1b[?1049h".to_vec(),
            },
            Request::ListDir {
                req: 11,
                path: b"/home/u/a b".to_vec(),
            },
            Request::ProcessCommand { req: 12, pid: 4242 },
            Request::Upgrade {
                req: 13,
                program: b"/usr/libexec/pytty-ptyd".to_vec(),
                args: vec![
                    b"--ptyd".to_vec(),
                    b"--socket".to_vec(),
                    b"/run/a b/ptyd-v1.sock".to_vec(),
                ],
            },
            Request::ProcessDescendant {
                req: 14,
                pid: 4243,
                ancestor: 4242,
            },
            Request::ForegroundNames { req: 15, id: 7 },
            Request::ReadFile {
                req: 16,
                path: b"/home/u/favicon.ico".to_vec(),
                max: 1 << 20,
            },
        ] {
            let frame = request.encode();
            assert_eq!(Request::decode(&frame[4..]).unwrap(), request);
        }
    }

    #[test]
    fn replies_round_trip() {
        for reply in [
            Reply::Hello {
                req: 1,
                major: 1,
                minor: 2,
                pid: 77,
            },
            Reply::Spawned {
                req: 7,
                id: 9,
                pid: 1234,
            },
            Reply::Failed {
                req: 7,
                message: "no such shell".into(),
            },
            Reply::Foreground {
                req: 1,
                process: Some((99, "vim".into())),
            },
            Reply::Foreground {
                req: 1,
                process: None,
            },
            Reply::ProcessCwd {
                req: 2,
                path: Some(b"/home/u".to_vec()),
            },
            Reply::DefaultShell {
                req: 3,
                program: b"/usr/bin/zsh".to_vec(),
            },
            Reply::Exited {
                id: 7,
                code: Some(0),
                signal: None,
            },
            Reply::Exited {
                id: 8,
                code: None,
                signal: Some(1),
            },
            Reply::Attached {
                req: 4,
                pid: 5,
                snapshot: Some(b"screen".to_vec()),
                output: b"more".to_vec(),
                truncated: true,
                modes: Some(b"\x1b[?1049h".to_vec()),
            },
            Reply::Attached {
                req: 4,
                pid: 5,
                snapshot: None,
                output: Vec::new(),
                truncated: false,
                modes: None,
            },
            Reply::Done { req: 5 },
            Reply::Sessions {
                req: 6,
                sessions: vec![(1, 0), (u64::MAX, 7)],
            },
        ]
        .into_iter()
        .chain(
            [
                Ok(b"/usr/bin/zsh".to_vec()),
                Err(ProgramError::Empty),
                Err(ProgramError::Relative),
                Err(ProgramError::NotFound),
                Err(ProgramError::NotInPath("/usr/bin:/bin".into())),
                Err(ProgramError::Directory),
                Err(ProgramError::NotExecutable),
                Err(ProgramError::Unchecked("agent gone".into())),
            ]
            .map(|found| Reply::Program { req: 9, found }),
        )
        .chain(
            [PathKind::Missing, PathKind::File, PathKind::Folder]
                .map(|kind| Reply::PathKind { req: 10, kind }),
        )
        .chain([
            Reply::ListDir {
                req: 11,
                entries: vec![
                    (b"a file".to_vec(), PathKind::File),
                    (b"src".to_vec(), PathKind::Folder),
                    (b"\xff\x01".to_vec(), PathKind::Missing),
                ],
            },
            Reply::ListDir {
                req: 12,
                entries: Vec::new(),
            },
            Reply::ReadFile {
                req: 16,
                content: b"\x00\xff".to_vec(),
            },
            Reply::ProcessCommand {
                req: 13,
                command: Some(ProcessCommand {
                    argv: vec!["claude".into(), "--resume".into(), "id-1".into()],
                    exe: Some(PathBuf::from("/usr/local/bin/claude")),
                    env: vec![("CLAUDE_CONFIG_DIR".into(), "/home/u/.claude-work".into())],
                    env_remove: vec!["OLD_VAR".into()],
                }),
            },
            Reply::ProcessCommand {
                req: 14,
                command: None,
            },
            Reply::Upgrade {
                req: 15,
                outcome: UpgradeOutcome::Current,
            },
            Reply::Upgrade {
                req: 16,
                outcome: UpgradeOutcome::Unknown(9),
            },
            Reply::ProcessDescendant {
                req: 17,
                descendant: true,
            },
            Reply::ProcessDescendant {
                req: 18,
                descendant: false,
            },
            Reply::ForegroundNames {
                req: 19,
                names: vec!["tokenhub".into(), "agy".into()],
            },
            Reply::ForegroundNames {
                req: 20,
                names: vec![],
            },
        ]) {
            let frame = reply.encode();
            assert_eq!(Reply::decode(&frame[4..]).unwrap(), reply);
        }
    }

    /// What a newer minor version may send: tags this version does not know, and known
    /// messages with more fields.
    #[test]
    fn unknown_messages_and_longer_ones_decode() {
        let mut unknown = Encoder::message(200, 31);
        unknown.bytes(b"whatever");
        assert_eq!(
            Request::decode(&unknown.0).unwrap(),
            Request::Unknown { req: 31 }
        );
        assert_eq!(Reply::decode(&unknown.0).unwrap(), Reply::Unknown);

        let mut longer = Request::Attach { req: 4, id: 7 }.encode()[4..].to_vec();
        longer.extend_from_slice(b"a field of the future");
        assert_eq!(
            Request::decode(&longer).unwrap(),
            Request::Attach { req: 4, id: 7 }
        );
    }

    /// An agent of minor version 2 sends an attach reply without the modes.
    #[test]
    fn an_attach_reply_without_modes_decodes() {
        let mut older = Encoder::message(8, 4);
        older.u32(5).opt_bytes(Some(b"screen")).bytes(b"more").u8(1);
        assert_eq!(
            Reply::decode(&older.0).unwrap(),
            Reply::Attached {
                req: 4,
                pid: 5,
                snapshot: Some(b"screen".to_vec()),
                output: b"more".to_vec(),
                truncated: true,
                modes: None,
            }
        );
        // Minor version 3 and 4: the modes; minor 5 may append retired fields after them.
        older.opt_bytes(Some(b"\x1b[?1049h"));
        assert!(matches!(
            Reply::decode(&older.0).unwrap(),
            Reply::Attached { modes: Some(_), .. }
        ));
        older.opt_bytes(Some(b"retired-token"));
        assert!(matches!(
            Reply::decode(&older.0).unwrap(),
            Reply::Attached { modes: Some(_), .. }
        ));
    }

    #[test]
    fn the_ring_keeps_the_end_of_the_output_from_a_line_start() {
        let mut ring = Ring::default();
        ring.push(b"one\ntwo\n", 16);
        assert_eq!(ring.into_output(), (b"one\ntwo\n".to_vec(), false));

        let mut ring = Ring::default();
        ring.push(b"0123456789\n", 16);
        ring.push(b"abc\ndef\nghi", 16);
        // "6789\nabc\ndef\nghi" is what fits; the cut line goes.
        assert_eq!(ring.into_output(), (b"abc\ndef\nghi".to_vec(), true));

        let mut ring = Ring::default();
        ring.push(&[b'x'; 40], 16);
        assert_eq!(ring.into_output(), (vec![b'x'; 16], true));
    }

    /// A drain made again after an `exec` starts with the output that the earlier one kept.
    #[test]
    fn a_ring_goes_on_after_a_thaw() {
        use std::io::Write as _;
        let (read, mut write) = io::pipe().unwrap();
        unix::set_nonblocking(&read).unwrap();
        let mut ring = Ring::default();
        ring.push(b"before-", DETACHED_OUTPUT);
        let drain = Drain::start_with(&File::from(OwnedFd::from(read)), ring).unwrap();
        write.write_all(b"after").unwrap();
        drop(write);
        let deadline = Instant::now() + SOON;
        while !drain.thread.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline, "the drain did not see the end");
            std::thread::yield_now();
        }
        assert_eq!(drain.finish(), (b"before-after".to_vec(), false));
    }

    /// The new image of a daemon makes its sessions again from the state: a client lists
    /// them, attaches to one with its snapshot, modes and kept output, and gets the exit
    /// status of its program. A session whose program is not a child is dropped.
    #[test]
    fn a_server_made_from_a_state_has_the_same_sessions() {
        use std::io::Write as _;
        use std::os::fd::IntoRawFd;
        let spawn = |script: &str| {
            let command = Command::new("/bin/sh").args(["-c", script]);
            let pty = unix::spawn(&command, PtySize::new(72, 20)).unwrap();
            (pty.child.pid(), pty.reader.into_file().into_raw_fd())
        };
        let (pid, master_fd) = spawn("read line; echo got-$line; exit 3");
        let (_, other_fd) = spawn("exec sleep 100");
        let server = Server::new(true, None, || {});
        server.restore(
            vec![
                SessionState {
                    id: 5,
                    tag: 41,
                    pid,
                    master_fd,
                    output: b"kept-output ".to_vec(),
                    truncated: false,
                    snapshot: Some(b"the screen".to_vec()),
                    modes: Some(b"\x1b[?2004h".to_vec()),
                    external: false,
                },
                SessionState {
                    id: 6,
                    tag: 42,
                    pid: std::process::id(),
                    master_fd: other_fd,
                    ..SessionState::default()
                },
            ],
            Vec::new(),
        );
        let client = another_client(&server);
        assert_eq!(client.sessions().unwrap(), [(5, 41)]);
        let mut attached = client.attach(5).unwrap();
        assert_eq!(attached.pty.child.pid(), pid);
        assert_eq!(attached.snapshot.as_deref(), Some(&b"the screen"[..]));
        assert_eq!(attached.modes.as_deref(), Some(&b"\x1b[?2004h"[..]));
        assert_eq!((attached.size.cols, attached.size.rows), (72, 20));
        attached.pty.writer.write_all(b"now\n").unwrap();
        let text = read_until(&mut attached.pty, "got-now");
        assert!(text.starts_with("kept-output "), "{text:?}");
        assert_eq!(attached.pty.child.wait().unwrap().code, Some(3));
    }

    /// A program that an earlier image hung up and did not reap yet does not stay a zombie.
    #[test]
    fn the_programs_of_the_reap_list_are_reaped() {
        let child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        drop(child);
        Server::new(true, None, || {}).restore(Vec::new(), vec![pid]);
        let deadline = Instant::now() + SOON;
        while unix::process_exists(pid) {
            assert!(Instant::now() < deadline, "{pid} was not reaped");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn pair(persistent: bool) -> (Arc<Server>, Arc<Client>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = Server::new(persistent, None, || {});
        server.accept(theirs).unwrap();
        let link = Link {
            socket: ours,
            local: true,
            persistent,
            process: None,
        };
        (server, Client::connect(link).unwrap())
    }

    fn read_until(pty: &mut Pty, needle: &str) -> String {
        let mut output = Vec::new();
        let mut buf = [0u8; 256];
        while !String::from_utf8_lossy(&output).contains(needle) {
            match pty.reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => output.extend_from_slice(&buf[..n]),
            }
        }
        String::from_utf8_lossy(&output).into_owned()
    }

    /// The whole path in one process: an agent thread serves a socket pair, the client
    /// spawns `echo` through it, reads its output from the passed descriptor and sees it
    /// exit.
    #[test]
    fn agent_round_trip() {
        let (_server, client) = pair(false);
        let command = Command::new("/bin/sh").args(["-c", "echo from-the-agent"]);
        let mut pty = client.spawn(&command, PtySize::new(80, 24), 0).unwrap();
        assert!(read_until(&mut pty, "from-the-agent").contains("from-the-agent"));
        assert_eq!(pty.child.wait().unwrap().code, Some(0));
        assert!(!client.default_shell().unwrap().is_empty());
        assert_eq!(client.agent_pid(), std::process::id());

        // The agent finds programs as it would start them.
        let find = |command: Command| client.find_program(&command);
        assert_eq!(find(Command::new("/bin/sh")), Ok(PathBuf::from("/bin/sh")));
        assert_eq!(
            find(Command::new("sh").env("PATH", "/no/such/dir:/bin")),
            Ok(PathBuf::from("/bin/sh"))
        );
        assert_eq!(
            find(Command::new("sh").env("PATH", "/no/such/dir")),
            Err(ProgramError::NotInPath("/no/such/dir".into()))
        );
        assert_eq!(
            find(Command::new("/no/such/program")),
            Err(ProgramError::NotFound)
        );
        let missing = client.spawn(&Command::new("/no/such/program"), PtySize::new(80, 24), 0);
        assert_eq!(
            missing.err().map(|err| err.to_string()).as_deref(),
            Some("does not exist")
        );
    }

    const SOON: Duration = Duration::from_secs(10);

    #[test]
    fn the_agent_tells_what_a_path_is() {
        let (_server, client) = pair(false);
        let dir = std::env::temp_dir().join(format!("pytty-kind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a file"), "").unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("folder link")).unwrap();
        std::os::unix::fs::symlink("gone", dir.join("dangling")).unwrap();
        let kind = |name: &str| client.path_kind(&dir.join(name), SOON).unwrap();
        assert_eq!(kind("a file"), PathKind::File);
        assert_eq!(kind(""), PathKind::Folder);
        assert_eq!(kind("folder link"), PathKind::Folder);
        assert_eq!(kind("dangling"), PathKind::Missing);
        assert_eq!(kind("no such file"), PathKind::Missing);
        assert_eq!(kind("a file/below"), PathKind::Missing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The agent lists a folder of its own file system: names that a shell must quote, links
    /// to folders as folders, a link to nothing as missing.
    #[test]
    fn the_agent_lists_a_folder() {
        let (_server, client) = pair(false);
        let dir = std::env::temp_dir().join(format!("pytty-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a folder")).unwrap();
        for name in ["it's $x", "line\nbreak", ".hidden"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        std::os::unix::fs::symlink(dir.join("a folder"), dir.join("folder link")).unwrap();
        std::os::unix::fs::symlink("gone", dir.join("dangling")).unwrap();
        let mut entries = client.list_dir(&dir).unwrap();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let names = |list: &[(&str, PathKind)]| -> Vec<(OsString, PathKind)> {
            list.iter().map(|(n, k)| (OsString::from(n), *k)).collect()
        };
        assert_eq!(
            entries,
            names(&[
                (".hidden", PathKind::File),
                ("a folder", PathKind::Folder),
                ("dangling", PathKind::Missing),
                ("folder link", PathKind::Folder),
                ("it's $x", PathKind::File),
                ("line\nbreak", PathKind::File),
            ])
        );
        assert_eq!(client.list_dir(&dir.join("a folder")).unwrap(), []);
        let missing = client.list_dir(&dir.join("no such folder")).unwrap_err();
        assert!(missing.to_string().contains("No such file"), "{missing}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The agent reads a regular file up to the limit, and nothing else.
    #[test]
    fn the_agent_reads_a_small_file() {
        let (_server, client) = pair(false);
        let dir = std::env::temp_dir().join(format!("pytty-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("favicon.ico");
        std::fs::write(&file, b"\x00\xff12").unwrap();
        assert_eq!(client.read_file(&file, 4).unwrap(), b"\x00\xff12");
        assert!(client.read_file(&file, 3).is_err());
        assert!(client.read_file(&dir, 4).is_err());
        assert!(client.read_file(Path::new("/dev/zero"), 4).is_err());
        assert!(client.read_file(&dir.join("gone"), 4).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent of a minor version before a request (here: a tag that no version knows)
    /// answers it with a failure and serves the next request.
    #[test]
    fn an_agent_fails_a_request_of_a_newer_version_and_goes_on() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = Server::new(false, None, || {});
        server.accept(theirs).unwrap();
        let mut receiver = Receiver::new(ours.try_clone().unwrap());
        let mut ask = |frame: &[u8]| {
            send_frame(&ours, frame, None).unwrap();
            Reply::decode(&receiver.next().unwrap().unwrap()).unwrap()
        };
        let hello = Request::Hello {
            req: 1,
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
        };
        assert!(matches!(ask(&hello.encode()), Reply::Hello { req: 1, .. }));
        let mut newer = Encoder::message(255, 2);
        newer.bytes(b"/home/u");
        assert_eq!(
            ask(&newer.frame()),
            Reply::Failed {
                req: 2,
                message: "unknown request".into()
            }
        );
        assert!(matches!(
            ask(&Request::DefaultShell { req: 3 }.encode()),
            Reply::DefaultShell { req: 3, .. }
        ));
    }

    /// The client of an agent without [`Request::ListDir`] (minor version 3 or before) gets
    /// its failure as an `Unsupported` error.
    #[test]
    fn an_agent_without_the_list_request_gives_an_error() {
        let client = client_of(|request| match request {
            Request::ListDir { req, .. } => Reply::Failed {
                req,
                message: "unknown request".into(),
            },
            request => panic!("{request:?}"),
        });
        let error = client.list_dir(Path::new("/home")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
    }

    #[test]
    fn the_agent_tells_the_command_and_env_of_a_process() {
        let dir = std::env::temp_dir().join(format!("pytty-pty-remote-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sh = {
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt as _;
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
                "/bin/sh".to_owned()
            }
        };

        let (ours, theirs) = UnixStream::pair().unwrap();
        Server::new(false, None, || {}).accept(theirs).unwrap();
        let link = Link {
            socket: ours,
            local: false,
            persistent: false,
            process: None,
        };
        let client = Client::connect(link).unwrap();
        let command = Command::new(&sh)
            .args(["-c", "echo ready; sleep 30; true"])
            .env("CLAUDE_CONFIG_DIR", "/tmp/claude-agent-test");
        let mut pty = client.spawn(&command, PtySize::new(80, 24), 0).unwrap();
        assert!(read_until(&mut pty, "ready").contains("ready"));
        let deadline = Instant::now() + SOON;
        let captured = pty
            .master
            .process_command(pty.child.pid(), deadline)
            .unwrap();
        assert_eq!(
            captured.argv,
            vec![sh.as_str(), "-c", "echo ready; sleep 30; true"]
        );
        assert!(
            captured.env.contains(&(
                "CLAUDE_CONFIG_DIR".to_owned(),
                "/tmp/claude-agent-test".to_owned()
            )),
            "{captured:?}"
        );
        pty.child.hangup().unwrap();
        let _ = pty.child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Like [`pair`], with an agent whose file system answers through `lookup`.
    fn pair_with_lookup(lookup: fn(&Path) -> PathKind) -> Arc<Client> {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let mut server = Server::new(false, None, || {});
        Arc::get_mut(&mut server).unwrap().path_kind = lookup;
        server.accept(theirs).unwrap();
        let link = Link {
            socket: ours,
            local: true,
            persistent: false,
            process: None,
        };
        Client::connect(link).unwrap()
    }

    #[test]
    fn a_slow_path_delays_no_other_request() {
        static ASKED: AtomicBool = AtomicBool::new(false);
        static MAY_ANSWER: AtomicBool = AtomicBool::new(false);
        let client = pair_with_lookup(|path| {
            if path == Path::new("/slow") {
                ASKED.store(true, Ordering::SeqCst);
                while !MAY_ANSWER.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
            }
            PathKind::File
        });
        let slow = {
            let client = client.clone();
            std::thread::spawn(move || client.path_kind(Path::new("/slow"), SOON))
        };
        while !ASKED.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        assert!(client.default_shell().is_ok());
        let fast = client.path_kind(Path::new("/fast"), SOON);
        assert_eq!(fast.unwrap(), PathKind::File);
        MAY_ANSWER.store(true, Ordering::SeqCst);
        assert_eq!(slow.join().unwrap().unwrap(), PathKind::File);
    }

    #[test]
    fn paths_on_a_disk_that_hangs_take_few_threads() {
        static MAY_ANSWER: AtomicBool = AtomicBool::new(false);
        let client = pair_with_lookup(|_| {
            while !MAY_ANSWER.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            PathKind::Folder
        });
        let error = |timeout| {
            let answer = client.path_kind(Path::new("/hangs"), timeout);
            answer.unwrap_err().kind()
        };
        for _ in 0..MAX_PATH_LOOKUPS {
            assert_eq!(error(Duration::from_millis(1)), io::ErrorKind::TimedOut);
        }
        assert_eq!(error(SOON), io::ErrorKind::Other, "refused, not started");
        MAY_ANSWER.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + SOON;
        while client.path_kind(Path::new("/hangs"), SOON).is_err() {
            assert!(Instant::now() < deadline, "the threads did not end");
        }
    }

    /// A client of an agent that answers each request after the hello with `answer`.
    fn client_of(answer: impl Fn(Request) -> Reply + Send + 'static) -> Arc<Client> {
        let (ours, theirs) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            let mut receiver = Receiver::new(theirs.try_clone().unwrap());
            while let Ok(Some(payload)) = receiver.next() {
                let reply = match Request::decode(&payload).unwrap() {
                    Request::Hello { req, .. } => Reply::Hello {
                        req,
                        major: PROTOCOL_MAJOR,
                        minor: 1,
                        pid: 1,
                    },
                    request => answer(request),
                };
                if send_frame(&theirs, &reply.encode(), None).is_err() {
                    return;
                }
            }
        });
        let link = Link {
            socket: ours,
            local: false,
            persistent: false,
            process: None,
        };
        Client::connect(link).unwrap()
    }

    #[test]
    fn a_late_answer_is_dropped() {
        static MAY_ANSWER: AtomicBool = AtomicBool::new(false);
        let client = client_of(|request| match request {
            Request::PathKind { req, .. } => {
                while !MAY_ANSWER.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                let kind = PathKind::File;
                Reply::PathKind { req, kind }
            }
            Request::DefaultShell { req } => Reply::DefaultShell {
                req,
                program: b"/bin/sh".to_vec(),
            },
            request => panic!("{request:?}"),
        });
        let late = client.path_kind(Path::new("/a"), Duration::from_millis(10));
        assert_eq!(late.unwrap_err().kind(), io::ErrorKind::TimedOut);
        MAY_ANSWER.store(true, Ordering::SeqCst);
        // Answered after the late one, on the same connection.
        assert_eq!(client.default_shell().unwrap(), "/bin/sh");
        assert!(client.state.lock().replies.is_empty());
    }

    /// An agent of a minor version before the request answers at once, with a failure.
    #[test]
    fn an_agent_without_the_path_request_gives_an_error() {
        let client = client_of(|request| match request {
            Request::PathKind { req, .. } => Reply::Failed {
                req,
                message: "unknown request".into(),
            },
            request => panic!("{request:?}"),
        });
        let error = client.path_kind(Path::new("/a"), SOON).unwrap_err();
        assert_eq!(error.to_string(), "unknown request");
    }

    /// An agent of a minor version before the modes report answers it with a failure,
    /// which nobody waits for.
    #[test]
    fn an_agent_without_the_modes_report_goes_on() {
        let client = client_of(|request| match request {
            Request::Modes { req, .. } => Reply::Failed {
                req,
                message: "unknown request".into(),
            },
            Request::DefaultShell { req } => Reply::DefaultShell {
                req,
                program: b"/bin/sh".to_vec(),
            },
            request => panic!("{request:?}"),
        });
        client.report_modes(7, b"\x1b[?2004h".to_vec()).unwrap();
        assert_eq!(client.default_shell().unwrap(), "/bin/sh");
        assert!(client.state.lock().replies.is_empty());
    }

    /// Another client of the agent behind `server`.
    fn another_client(server: &Arc<Server>) -> Arc<Client> {
        let (theirs, ours) = UnixStream::pair().unwrap();
        server.accept(theirs).unwrap();
        let link = Link {
            socket: ours,
            local: true,
            persistent: true,
            process: None,
        };
        Client::connect(link).unwrap()
    }

    /// Only the client attached to a session tells its modes. The agent gives the last
    /// report to the client that attaches after a crash.
    #[test]
    fn only_the_owner_reports_the_modes_of_a_session() {
        let (server, owner) = pair(true);
        let command = Command::new("/bin/sh").args(["-c", "echo ready; exec sleep 100"]);
        let mut pty = owner.spawn(&command, PtySize::new(80, 24), 0).unwrap();
        assert!(read_until(&mut pty, "ready").contains("ready"));
        let id = pty.child.session().unwrap().0;
        pty.child.report_modes(b"of the owner".to_vec());
        let other = another_client(&server);
        other
            .report_modes(id, b"of another client".to_vec())
            .unwrap();
        // The owner goes away without a detach.
        pty.child.stop_reading();
        drop(pty);
        drop(owner);
        let deadline = Instant::now() + SOON;
        while other.sessions().unwrap() != [(id, 0)] {
            assert!(Instant::now() < deadline, "the session was not released");
            std::thread::yield_now();
        }
        let attached = other.attach(id).unwrap();
        assert_eq!(attached.modes.as_deref(), Some(&b"of the owner"[..]));
        attached.pty.child.hangup().unwrap();
        assert!(attached.pty.child.wait().is_ok());
    }

    /// A program started through a local agent gets the client's environment and the
    /// command's changes, whatever the agent's own environment is.
    #[test]
    fn a_local_agent_starts_programs_with_the_environment_it_is_sent() {
        let (_server, client) = pair(false);
        let command = Command::new("/bin/sh")
            .args(["-c", "echo \"marker=$PYTTY_TEST_MARKER term=$TERM\""])
            .env("PYTTY_TEST_MARKER", "sent");
        let mut pty = client.spawn(&command, PtySize::new(80, 24), 0).unwrap();
        let output = read_until(&mut pty, "term=");
        assert!(
            output.contains("marker=sent term=xterm-256color"),
            "{output}"
        );
    }

    /// A reader told to stop reports the end of the terminal instead of waiting on.
    #[test]
    fn a_stopped_reader_returns_end_of_file() {
        let (_server, client) = pair(true);
        let command = Command::new("/bin/sh").args(["-c", "echo ready; exec sleep 100"]);
        let mut pty = client.spawn(&command, PtySize::new(80, 24), 0).unwrap();
        assert!(read_until(&mut pty, "ready").contains("ready"));
        let (child, mut reader) = (Arc::new(pty.child), pty.reader);
        let stopper = child.clone();
        let stopping = std::thread::spawn(move || stopper.stop_reading());
        let mut buf = [0u8; 64];
        while reader.read(&mut buf).unwrap() != 0 {}
        stopping.join().unwrap();
        child.hangup().unwrap();
        assert_eq!(child.wait().unwrap().signal, Some(libc::SIGHUP));
    }

    /// Detached, a session's output is kept and comes back in order with the snapshot;
    /// its process is the same one.
    #[test]
    fn a_session_outlives_its_client() {
        let (server, client) = pair(true);
        let command = Command::new("/bin/sh")
            .args(["-c", "echo started; read line; echo got-$line; read end"]);
        let mut pty = client.spawn(&command, PtySize::new(72, 20), 41).unwrap();
        assert!(read_until(&mut pty, "started").contains("started"));
        let (id, pid) = (pty.child.session().unwrap().0, pty.child.pid());
        use std::io::Write as _;
        pty.child.stop_reading();
        pty.writer.write_all(b"while-away\n").unwrap();
        pty.child.detach(Some(b"the screen".to_vec())).unwrap();
        assert!(
            pty.child.wait().is_err(),
            "a detached child is not waited for"
        );
        drop(pty);
        drop(client);

        let (theirs, ours) = UnixStream::pair().unwrap();
        server.accept(theirs).unwrap();
        let link = Link {
            socket: ours,
            local: true,
            persistent: true,
            process: None,
        };
        let client = Client::connect(link).unwrap();
        // The program answers while nobody is attached.
        let deadline = Instant::now() + Duration::from_secs(10);
        while client.sessions().unwrap() != [(id, 41)] {
            assert!(Instant::now() < deadline, "the session was not released");
            std::thread::yield_now();
        }
        let mut attached = client.attach(id).unwrap();
        assert_eq!(attached.pty.child.pid(), pid);
        assert_eq!(attached.snapshot.as_deref(), Some(&b"the screen"[..]));
        assert_eq!((attached.size.cols, attached.size.rows), (72, 20));
        assert!(!attached.truncated);
        assert!(client.attach(id).is_err(), "attached twice");
        assert!(read_until(&mut attached.pty, "got-while-away").contains("got-while-away"));
        attached.pty.child.hangup().unwrap();
        assert!(attached.pty.child.wait().is_ok());
    }
}
