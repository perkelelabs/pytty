//! Terminals on the host from inside a Flatpak sandbox (Linux only).
//!
//! A sandboxed terminal must run the user's shell on the host, and needs host-side facts
//! about it (foreground process, working directory) that the sandbox cannot see: host PIDs
//! live in another PID namespace. As in Ptyxis, a small agent runs on the host
//! (`kukka-host-agent`, started with `flatpak-spawn --host`), opens the PTYs and spawns the
//! processes there with the native Unix code, and answers over a socket pair; each PTY's
//! master descriptor comes back with `SCM_RIGHTS`, so reading, writing and resizing stay
//! direct. Outside Flatpak, or when the agent cannot start, everything runs natively.
//!
//! Wire format: frames of a little-endian `u32` length and a payload whose first byte is the
//! message tag; integers are little-endian, byte strings are length-prefixed.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};

use crate::{
    Command, ExitStatus, ProcessInfo, ProgramError, Pty, PtyReader, PtySize, PtyWriter, unix,
};

/// The agent's path inside the Flatpak (`/app/libexec`), seen from the host under the
/// deployment's `app-path`.
const AGENT_IN_APP: &str = "libexec/kukka-host-agent";
/// How long to wait for the agent's hello before running terminals in the sandbox.
const AGENT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_FRAME: usize = 16 << 20;

// ---- choosing the backend ---------------------------------------------------------------

/// Running inside a Flatpak sandbox (`KUKKA_PTY_NATIVE=1` forces native terminals).
fn in_sandbox() -> bool {
    Path::new("/.flatpak-info").exists() && std::env::var_os("KUKKA_PTY_NATIVE").is_none()
}

/// The agent connection, started on first use; `None` outside Flatpak or when the agent
/// cannot run on the host (then terminals run inside the sandbox).
fn agent() -> Option<Arc<Client>> {
    static AGENT: OnceLock<Option<Arc<Client>>> = OnceLock::new();
    AGENT
        .get_or_init(|| {
            if !in_sandbox() {
                return None;
            }
            match Client::start() {
                Ok(client) => Some(client),
                Err(err) => {
                    eprintln!(
                        "kukka: host agent unavailable ({err}); terminals run inside the sandbox"
                    );
                    None
                }
            }
        })
        .clone()
}

pub(crate) fn spawn(command: &Command, size: PtySize) -> Option<io::Result<Pty>> {
    agent().map(|client| client.spawn(command, size))
}

pub(crate) fn process_cwd(pid: u32) -> Option<Option<PathBuf>> {
    agent().map(|client| client.process_cwd(pid))
}

pub(crate) fn default_shell_program() -> Option<OsString> {
    agent().and_then(|client| client.default_shell().ok())
}

pub(crate) fn find_program(command: &Command) -> Option<Result<PathBuf, ProgramError>> {
    agent().map(|client| client.find_program(command))
}

/// A PTY master: native, or a host PTY whose descriptor the agent passed over.
pub(crate) enum AnyMaster {
    Native(unix::Master),
    Host(HostMaster),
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
            Self::Host(master) => Ok(rustix::termios::tcsetwinsize(
                &master.fd,
                unix::winsize(size),
            )?),
        }
    }

    pub(crate) fn foreground_process(&self, shell: u32) -> Option<ProcessInfo> {
        match self {
            Self::Native(master) => master.foreground_process(shell),
            Self::Host(master) => master.client.foreground(master.id),
        }
    }
}

/// A child process: native, or one the agent runs on the host.
pub(crate) enum AnyChild {
    Native(unix::Child),
    Host(HostChild),
}

impl From<unix::Child> for AnyChild {
    fn from(child: unix::Child) -> Self {
        Self::Native(child)
    }
}

impl AnyChild {
    pub(crate) fn pid(&self) -> u32 {
        match self {
            Self::Native(child) => child.pid(),
            Self::Host(child) => child.pid,
        }
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        match self {
            Self::Native(child) => child.wait(),
            Self::Host(child) => {
                if let Some(status) = child.status.get() {
                    return Ok(*status);
                }
                let status = child.client.wait_exit(child.id)?;
                Ok(*child.status.get_or_init(|| status))
            }
        }
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        match self {
            Self::Native(child) => child.exit_status(),
            Self::Host(child) => child
                .status
                .get()
                .copied()
                .or_else(|| child.client.exited(child.id)),
        }
    }

    pub(crate) fn hangup(&self) -> io::Result<()> {
        match self {
            Self::Native(child) => child.hangup(),
            Self::Host(child) if child.status.get().is_some() => Ok(()),
            Self::Host(child) => child.client.send(&Request::Hangup { id: child.id }, None),
        }
    }
}

pub(crate) struct HostMaster {
    fd: OwnedFd,
    id: u64,
    client: Arc<Client>,
}

pub(crate) struct HostChild {
    id: u64,
    pid: u32,
    client: Arc<Client>,
    status: OnceLock<ExitStatus>,
}

// ---- protocol ----------------------------------------------------------------------------

/// What to start on the host: [`Command`] as plain data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SpawnSpec {
    program: Option<Vec<u8>>,
    args: Vec<Vec<u8>>,
    cwd: Option<Vec<u8>>,
    env: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    size: [u16; 4],
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    /// `id` names the child from then on.
    Spawn {
        id: u64,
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
    Hangup {
        id: u64,
    },
    /// Where the host finds the program of `spec` (`size` is not used).
    FindProgram {
        req: u64,
        spec: SpawnSpec,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Reply {
    /// The agent is up (first message).
    Ready,
    /// The PTY master descriptor travels with this message.
    Spawned {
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
    Exited {
        id: u64,
        code: Option<i32>,
        signal: Option<i32>,
    },
    /// The path of the program, or why it cannot start.
    Program {
        req: u64,
        found: Result<Vec<u8>, ProgramError>,
    },
}

#[derive(Default)]
struct Encoder(Vec<u8>);

impl Encoder {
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
        self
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
    /// The frame: length prefix and payload.
    fn frame(&self) -> Vec<u8> {
        let mut out = (self.0.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&self.0);
        out
    }
}

struct Decoder<'a>(&'a [u8]);

impl Decoder<'_> {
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
        let size = [self.u16()?, self.u16()?, self.u16()?, self.u16()?];
        Ok(SpawnSpec {
            program,
            args,
            cwd,
            env,
            size,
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
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("kukka host agent: {message}"),
    )
}

impl Request {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::default();
        match self {
            Request::Spawn { id, spec } => {
                e.u8(1).u64(*id).spec(spec);
            }
            Request::Foreground { req, id } => {
                e.u8(2).u64(*req).u64(*id);
            }
            Request::ProcessCwd { req, pid } => {
                e.u8(3).u64(*req).u32(*pid);
            }
            Request::DefaultShell { req } => {
                e.u8(4).u64(*req);
            }
            Request::Hangup { id } => {
                e.u8(5).u64(*id);
            }
            Request::FindProgram { req, spec } => {
                e.u8(6).u64(*req).spec(spec);
            }
        }
        e.frame()
    }

    fn decode(payload: &[u8]) -> io::Result<Self> {
        let mut d = Decoder(payload);
        Ok(match d.u8()? {
            1 => Request::Spawn {
                id: d.u64()?,
                spec: d.spec()?,
            },
            2 => Request::Foreground {
                req: d.u64()?,
                id: d.u64()?,
            },
            3 => Request::ProcessCwd {
                req: d.u64()?,
                pid: d.u32()?,
            },
            4 => Request::DefaultShell { req: d.u64()? },
            5 => Request::Hangup { id: d.u64()? },
            6 => Request::FindProgram {
                req: d.u64()?,
                spec: d.spec()?,
            },
            tag => return Err(invalid(&format!("unknown request {tag}"))),
        })
    }
}

impl Reply {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::default();
        match self {
            Reply::Ready => {
                e.u8(1);
            }
            Reply::Spawned { id, pid } => {
                e.u8(2).u64(*id).u32(*pid);
            }
            Reply::Failed { req, message } => {
                e.u8(3).u64(*req).bytes(message.as_bytes());
            }
            Reply::Foreground { req, process } => {
                e.u8(4).u64(*req);
                match process {
                    Some((pid, name)) => e.u8(1).u32(*pid).bytes(name.as_bytes()),
                    None => e.u8(0),
                };
            }
            Reply::ProcessCwd { req, path } => {
                e.u8(5).u64(*req).opt_bytes(path.as_deref());
            }
            Reply::DefaultShell { req, program } => {
                e.u8(6).u64(*req).bytes(program);
            }
            Reply::Exited { id, code, signal } => {
                e.u8(7).u64(*id).opt_i32(*code).opt_i32(*signal);
            }
            Reply::Program { req, found } => {
                e.u8(8).u64(*req).found(found);
            }
        }
        e.frame()
    }

    fn decode(payload: &[u8]) -> io::Result<Self> {
        let mut d = Decoder(payload);
        Ok(match d.u8()? {
            1 => Reply::Ready,
            2 => Reply::Spawned {
                id: d.u64()?,
                pid: d.u32()?,
            },
            3 => Reply::Failed {
                req: d.u64()?,
                message: d.string()?,
            },
            4 => {
                let req = d.u64()?;
                let process = match d.u8()? {
                    0 => None,
                    _ => Some((d.u32()?, d.string()?)),
                };
                Reply::Foreground { req, process }
            }
            5 => Reply::ProcessCwd {
                req: d.u64()?,
                path: d.opt_bytes()?,
            },
            6 => Reply::DefaultShell {
                req: d.u64()?,
                program: d.bytes()?,
            },
            7 => Reply::Exited {
                id: d.u64()?,
                code: d.opt_i32()?,
                signal: d.opt_i32()?,
            },
            8 => Reply::Program {
                req: d.u64()?,
                found: d.found()?,
            },
            tag => return Err(invalid(&format!("unknown reply {tag}"))),
        })
    }

    /// The request this answers (`None` for unsolicited messages).
    fn req(&self) -> Option<u64> {
        match self {
            Reply::Ready | Reply::Exited { .. } => None,
            Reply::Spawned { id: req, .. }
            | Reply::Failed { req, .. }
            | Reply::Foreground { req, .. }
            | Reply::ProcessCwd { req, .. }
            | Reply::DefaultShell { req, .. }
            | Reply::Program { req, .. } => Some(*req),
        }
    }
}

// ---- transport ---------------------------------------------------------------------------

/// Sends one frame, with `fd` attached when given.
fn send_frame(socket: &UnixStream, frame: &[u8], fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut ancillary = SendAncillaryBuffer::new(&mut space);
    let fds;
    if let Some(fd) = fd {
        fds = [fd];
        ancillary.push(SendAncillaryMessage::ScmRights(&fds));
    }
    let mut sent = rustix::net::sendmsg(
        socket,
        &[IoSlice::new(frame)],
        &mut ancillary,
        SendFlags::NOSIGNAL,
    )?;
    // The descriptor went with the first chunk; send whatever is left plainly.
    while sent < frame.len() {
        sent += rustix::net::send(socket, &frame[sent..], SendFlags::NOSIGNAL)?;
    }
    Ok(())
}

/// Reads frames and collects descriptors that arrive with them.
struct Receiver {
    socket: UnixStream,
    buffer: Vec<u8>,
    fds: std::collections::VecDeque<OwnedFd>,
}

impl Receiver {
    fn new(socket: UnixStream) -> Self {
        Self {
            socket,
            buffer: Vec::new(),
            fds: Default::default(),
        }
    }

    /// The next frame's payload; `None` at end of stream.
    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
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
            let mut chunk = [0u8; 8192];
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
            let mut ancillary = RecvAncillaryBuffer::new(&mut space);
            let received = rustix::net::recvmsg(
                &self.socket,
                &mut [IoSliceMut::new(&mut chunk)],
                &mut ancillary,
                RecvFlags::CMSG_CLOEXEC,
            )?;
            for message in ancillary.drain() {
                if let RecvAncillaryMessage::ScmRights(fds) = message {
                    self.fds.extend(fds);
                }
            }
            if received.bytes == 0 {
                return Ok(None);
            }
            self.buffer.extend_from_slice(&chunk[..received.bytes]);
        }
    }
}

// ---- client (in the sandbox) ------------------------------------------------------------

struct Client {
    writer: Mutex<UnixStream>,
    state: Mutex<State>,
    changed: Condvar,
    next: AtomicU64,
    /// The `flatpak-spawn --host` process (gone with the agent).
    _agent: Option<Mutex<std::process::Child>>,
}

#[derive(Default)]
struct State {
    ready: bool,
    replies: HashMap<u64, (Reply, Option<OwnedFd>)>,
    exits: HashMap<u64, ExitStatus>,
    closed: bool,
}

impl Client {
    fn start() -> io::Result<Arc<Client>> {
        let agent = std::env::var_os("KUKKA_HOST_AGENT")
            .map(PathBuf::from)
            .map_or_else(agent_path, Ok)?;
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
        Self::connect(ours, Some(process))
            .map_err(|err| io::Error::other(format!("{}: {err}", agent.display())))
    }

    /// Talks to an agent on `socket`: reads its replies on a thread and waits for its hello
    /// (no hello within `AGENT_TIMEOUT` means it did not start).
    fn connect(
        socket: UnixStream,
        process: Option<std::process::Child>,
    ) -> io::Result<Arc<Client>> {
        let client = Arc::new(Client {
            writer: Mutex::new(socket.try_clone()?),
            state: Mutex::default(),
            changed: Condvar::new(),
            next: AtomicU64::new(1),
            _agent: process.map(Mutex::new),
        });
        let reader = Arc::downgrade(&client);
        std::thread::Builder::new()
            .name("kukka-host-agent".into())
            .spawn(move || {
                let mut receiver = Receiver::new(socket);
                while let Ok(Some(payload)) = receiver.next() {
                    let Some(client) = reader.upgrade() else {
                        return;
                    };
                    let Ok(reply) = Reply::decode(&payload) else {
                        continue;
                    };
                    let mut state = client.state.lock();
                    match reply {
                        Reply::Ready => state.ready = true,
                        Reply::Exited { id, code, signal } => {
                            state.exits.insert(id, ExitStatus { code, signal });
                        }
                        Reply::Spawned { id, .. } => {
                            let fd = receiver.fds.pop_front();
                            state.replies.insert(id, (reply, fd));
                        }
                        other => {
                            if let Some(req) = other.req() {
                                state.replies.insert(req, (other, None));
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

        let mut state = client.state.lock();
        let deadline = std::time::Instant::now() + AGENT_TIMEOUT;
        while !state.ready && !state.closed {
            if client.changed.wait_until(&mut state, deadline).timed_out() {
                break;
            }
        }
        if !state.ready {
            return Err(io::Error::other("the agent did not start on the host"));
        }
        drop(state);
        Ok(client)
    }

    fn send(&self, request: &Request, fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
        send_frame(&self.writer.lock(), &request.encode(), fd)
    }

    fn next_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// Sends `request` (made with a fresh id) and waits for its reply.
    fn call(&self, request: impl FnOnce(u64) -> Request) -> io::Result<(Reply, Option<OwnedFd>)> {
        let req = self.next_id();
        self.send(&request(req), None)?;
        let mut state = self.state.lock();
        loop {
            if let Some(reply) = state.replies.remove(&req) {
                return Ok(reply);
            }
            if state.closed {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "kukka host agent exited",
                ));
            }
            self.changed.wait(&mut state);
        }
    }

    fn spawn(self: &Arc<Self>, command: &Command, size: PtySize) -> io::Result<Pty> {
        let spec = spawn_spec(command, size);
        let (reply, fd) = self.call(|id| Request::Spawn { id, spec })?;
        match (reply, fd) {
            (Reply::Spawned { id, pid }, Some(fd)) => {
                unix::set_nonblocking(&fd)?;
                let file = std::fs::File::from(fd);
                Ok(Pty {
                    reader: PtyReader(file.try_clone()?),
                    writer: PtyWriter(file.try_clone()?),
                    master: crate::PtyMaster(AnyMaster::Host(HostMaster {
                        fd: file.into(),
                        id,
                        client: self.clone(),
                    })),
                    child: crate::Child(AnyChild::Host(HostChild {
                        id,
                        pid,
                        client: self.clone(),
                        status: OnceLock::new(),
                    })),
                })
            }
            (Reply::Failed { message, .. }, _) => Err(io::Error::other(message)),
            _ => Err(invalid("unexpected reply to spawn")),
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

    fn process_cwd(&self, pid: u32) -> Option<PathBuf> {
        match self.call(|req| Request::ProcessCwd { req, pid }).ok()? {
            (
                Reply::ProcessCwd {
                    path: Some(path), ..
                },
                _,
            ) => Some(PathBuf::from(OsString::from_vec(path))),
            _ => None,
        }
    }

    fn default_shell(&self) -> io::Result<OsString> {
        match self.call(|req| Request::DefaultShell { req })? {
            (Reply::DefaultShell { program, .. }, _) => Ok(OsString::from_vec(program)),
            _ => Err(invalid("unexpected reply to default shell")),
        }
    }

    fn find_program(&self, command: &Command) -> Result<PathBuf, ProgramError> {
        let spec = spawn_spec(command, PtySize::default());
        match self.call(|req| Request::FindProgram { req, spec }) {
            Ok((Reply::Program { found, .. }, _)) => {
                found.map(|path| PathBuf::from(OsString::from_vec(path)))
            }
            Ok(_) => Err(ProgramError::Unchecked(
                "unexpected reply of the kukka host agent".into(),
            )),
            Err(err) => Err(ProgramError::Unchecked(err.to_string())),
        }
    }

    fn exited(&self, id: u64) -> Option<ExitStatus> {
        self.state.lock().exits.get(&id).copied()
    }

    fn wait_exit(&self, id: u64) -> io::Result<ExitStatus> {
        let mut state = self.state.lock();
        loop {
            if let Some(status) = state.exits.get(&id) {
                return Ok(*status);
            }
            if state.closed {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "kukka host agent exited",
                ));
            }
            self.changed.wait(&mut state);
        }
    }
}

/// `command` as plain data for the host.
fn spawn_spec(command: &Command, size: PtySize) -> SpawnSpec {
    SpawnSpec {
        program: command.program.as_ref().map(|p| p.as_bytes().to_vec()),
        args: command.args.iter().map(|a| a.as_bytes().to_vec()).collect(),
        // The host checks the directory: sandbox paths are not the host's.
        cwd: command
            .cwd
            .as_ref()
            .map(|c| c.as_os_str().as_bytes().to_vec()),
        env: command
            .env
            .iter()
            .map(|(k, v)| {
                (
                    k.as_bytes().to_vec(),
                    v.as_ref().map(|v| v.as_bytes().to_vec()),
                )
            })
            .collect(),
        size: [size.cols, size.rows, size.cell_width, size.cell_height],
    }
}

/// `<app-path>/libexec/kukka-host-agent`: the agent as the host sees this Flatpak's files.
fn agent_path() -> io::Result<PathBuf> {
    let info = std::fs::read_to_string("/.flatpak-info")?;
    let mut in_instance = false;
    for line in info.lines().map(str::trim) {
        if line.starts_with('[') {
            in_instance = line == "[Instance]";
        } else if in_instance && let Some(path) = line.strip_prefix("app-path=") {
            return Ok(Path::new(path).join(AGENT_IN_APP));
        }
    }
    Err(io::Error::other("no [Instance] app-path in /.flatpak-info"))
}

// ---- agent (on the host) -----------------------------------------------------------------

/// Serves one sandboxed kukka over `socket` until it goes away; then hangs up every
/// terminal it started. Run by `kukka-host-agent --socket-fd N`. With a `launcher` (the
/// agent binary), each program starts through `--scope-exec` (see [`crate::scope`]).
pub fn serve(socket: UnixStream, launcher: Option<&Path>) -> io::Result<()> {
    struct Entry {
        pty_master: crate::PtyMaster,
        child: Arc<crate::Child>,
    }
    let writer = Arc::new(Mutex::new(socket.try_clone()?));
    let children: Arc<Mutex<HashMap<u64, Entry>>> = Arc::default();
    let reply = |writer: &Mutex<UnixStream>, message: &Reply, fd: Option<BorrowedFd<'_>>| {
        send_frame(&writer.lock(), &message.encode(), fd)
    };
    reply(&writer, &Reply::Ready, None)?;

    let mut receiver = Receiver::new(socket);
    while let Some(payload) = receiver.next()? {
        let request = match Request::decode(&payload) {
            Ok(request) => request,
            Err(_) => continue,
        };
        match request {
            Request::Spawn { id, spec } => match spawn_on_host(&spec, launcher) {
                Ok(pty) => {
                    let pid = pty.child.pid();
                    reply(
                        &writer,
                        &Reply::Spawned { id, pid },
                        Some(pty.reader.0.as_fd()),
                    )?;
                    let child = Arc::new(pty.child);
                    children.lock().insert(
                        id,
                        Entry {
                            pty_master: pty.master,
                            child: child.clone(),
                        },
                    );
                    let (writer, children) = (writer.clone(), children.clone());
                    std::thread::spawn(move || {
                        let status = child.wait().unwrap_or(ExitStatus {
                            code: None,
                            signal: None,
                        });
                        children.lock().remove(&id);
                        let _ = reply(
                            &writer,
                            &Reply::Exited {
                                id,
                                code: status.code,
                                signal: status.signal,
                            },
                            None,
                        );
                    });
                }
                Err(err) => reply(
                    &writer,
                    &Reply::Failed {
                        req: id,
                        message: err.to_string(),
                    },
                    None,
                )?,
            },
            Request::Foreground { req, id } => {
                let process = children
                    .lock()
                    .get(&id)
                    .and_then(|e| e.pty_master.foreground_process(&e.child))
                    .map(|p| (p.pid, p.name));
                reply(&writer, &Reply::Foreground { req, process }, None)?;
            }
            Request::ProcessCwd { req, pid } => {
                let path = unix::process_cwd(pid).map(|p| p.into_os_string().into_vec());
                reply(&writer, &Reply::ProcessCwd { req, path }, None)?;
            }
            Request::DefaultShell { req } => {
                let program = unix::default_shell_program().into_vec();
                reply(&writer, &Reply::DefaultShell { req, program }, None)?;
            }
            Request::Hangup { id } => {
                if let Some(entry) = children.lock().get(&id) {
                    let _ = entry.child.hangup();
                }
            }
            Request::FindProgram { req, spec } => {
                let found = unix::find_program(&host_command(&spec))
                    .map(|path| path.into_os_string().into_vec());
                reply(&writer, &Reply::Program { req, found }, None)?;
            }
        }
    }
    for entry in children.lock().values() {
        let _ = entry.child.hangup();
    }
    Ok(())
}

fn spawn_on_host(spec: &SpawnSpec, launcher: Option<&Path>) -> io::Result<Pty> {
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

/// The command that `spec` describes, as the host runs it.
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
    };
    // A login shell on the host should not inherit the agent's own socket variable.
    command.env.retain(|(key, _)| key != "KUKKA_HOST_AGENT");
    command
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
        .ok_or_else(|| io::Error::other("usage: kukka-host-agent --socket-fd=N"))?;
    let fd: i32 = value
        .parse()
        .map_err(|_| io::Error::other("--socket-fd takes a number"))?;
    // SAFETY: the descriptor was handed to this process for exactly this purpose.
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn requests_round_trip() {
        let spawn = Request::Spawn {
            id: 7,
            spec: SpawnSpec {
                program: Some(b"/bin/bash".to_vec()),
                args: vec![b"-l".to_vec()],
                cwd: None,
                env: vec![
                    (b"TERM".to_vec(), Some(b"xterm-256color".to_vec())),
                    (b"LINES".to_vec(), None),
                ],
                size: [80, 24, 9, 18],
            },
        };
        let find = Request::FindProgram {
            req: 4,
            spec: SpawnSpec {
                program: Some(b"zsh".to_vec()),
                env: vec![(b"PATH".to_vec(), Some(b"/usr/bin".to_vec()))],
                ..SpawnSpec::default()
            },
        };
        for request in [
            spawn,
            Request::Foreground { req: 1, id: 7 },
            Request::ProcessCwd { req: 2, pid: 42 },
            Request::DefaultShell { req: 3 },
            Request::Hangup { id: 7 },
            find,
        ] {
            let frame = request.encode();
            assert_eq!(Request::decode(&frame[4..]).unwrap(), request);
        }
    }

    #[test]
    fn replies_round_trip() {
        for reply in [
            Reply::Ready,
            Reply::Spawned { id: 7, pid: 1234 },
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
        ) {
            let frame = reply.encode();
            assert_eq!(Reply::decode(&frame[4..]).unwrap(), reply);
        }
    }

    /// The whole path without Flatpak: an agent thread serves a socket pair, the client
    /// spawns `echo` through it, reads its output from the passed descriptor and sees it exit.
    #[test]
    fn agent_round_trip() {
        let (client_side, agent_side) = UnixStream::pair().unwrap();
        std::thread::spawn(move || serve(agent_side, None));
        let client = Client::connect(client_side, None).unwrap();
        let command = Command::new("/bin/sh").args(["-c", "echo from-the-host"]);
        let mut pty = client.spawn(&command, PtySize::new(80, 24)).unwrap();
        let mut output = Vec::new();
        let mut buf = [0u8; 256];
        while let Ok(n) = pty.reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            output.extend_from_slice(&buf[..n]);
        }
        assert!(String::from_utf8_lossy(&output).contains("from-the-host"));
        assert_eq!(pty.child.wait().unwrap().code, Some(0));
        assert!(!client.default_shell().unwrap().is_empty());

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
        let missing = client.spawn(&Command::new("/no/such/program"), PtySize::new(80, 24));
        assert_eq!(
            missing.err().map(|err| err.to_string()).as_deref(),
            Some("does not exist")
        );
    }
}
