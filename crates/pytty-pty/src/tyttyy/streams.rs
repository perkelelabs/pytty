//! Streams inside the connection to a `tyttyy`: a TCP port of its machine, or the log of an agent. Each side
//! sends only what the other one allowed, so a large download does not fill the connection that
//! the terminals use too. All functions here wait for the network: not on the UI thread.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use super::{Enc, Reply, TyttyyConnection};

/// First minor version with streams and pings.
pub const STREAMS_MINOR: u16 = 3;
/// First minor version with the logs of agents.
pub const LOGS_MINOR: u16 = 5;
/// First minor version that carries a line to the program in a session.
pub const CONTROL_MINOR: u16 = 6;
/// What the other side of one stream can send ahead.
const WINDOW: u32 = 256 << 10;
/// What all streams together can, roughly: the output of a terminal waits behind it.
const ALL_WINDOWS: u32 = 512 << 10;
const MIN_WINDOW: u32 = 32 << 10;
/// The most data in one frame.
const CHUNK: usize = 16 << 10;
const ANSWER_WAIT: Duration = Duration::from_secs(10);

const OPEN_PORT: u8 = 20;
const DATA: u8 = 21;
const CREDIT: u8 = 22;
const END: u8 = 23;
pub(super) const PONG: u8 = 24;
const AGENT_LOG: u8 = 28;
const READ_LOG: u8 = 29;
const CONTROL: u8 = 30;

/// How sure the machine is that a log is the one of the agent in the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogCertainty {
    Sure,
    /// The only one that fits: compare it with the screen before you show it.
    Likely,
    /// The conversation has no file yet.
    Empty,
    #[default]
    Unknown,
    NoAgent,
}

impl LogCertainty {
    pub(super) fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Sure,
            1 => Self::Likely,
            2 => Self::Empty,
            4 => Self::NoAgent,
            _ => Self::Unknown,
        }
    }
}

/// The log that the agent in the foreground of a session writes of its conversation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentLog {
    pub certainty: LogCertainty,
    /// `claude`, `codex` or `agy`.
    pub agent: String,
    pub conversation: String,
    /// Which file it is; not a path.
    pub file: String,
    pub size: u64,
    /// What Claude Code says that it does: `busy`, `idle`, `waiting`.
    pub status: String,
}

#[derive(Default)]
struct State {
    inbox: VecDeque<Vec<u8>>,
    /// What is read of the first part of `inbox`.
    at: usize,
    /// Read, and not told to the other side yet.
    taken: u32,
    credit: u64,
    read_ended: bool,
    write_ended: bool,
    /// The stream or its connection ended before its time.
    error: Option<(io::ErrorKind, String)>,
    timeout: Option<Duration>,
}

/// The part of a stream that the reader thread of the connection knows.
pub(super) struct Shared {
    window: u32,
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn fail(&self, kind: io::ErrorKind, why: String) {
        self.state.lock().error.get_or_insert((kind, why));
        self.changed.notify_all();
    }
}

struct Handle {
    conn: Arc<TyttyyConnection>,
    id: u32,
    shared: Arc<Shared>,
}

/// An open stream. Like a `TcpStream`: it can be read and written at the same time, and it
/// closes with its last clone.
pub struct RemoteStream(Arc<Handle>);

impl std::fmt::Debug for RemoteStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RemoteStream({} of {})", self.0.id, self.0.conn.host)
    }
}

impl RemoteStream {
    /// The same stream.
    #[must_use]
    pub fn try_clone(&self) -> Self {
        Self(self.0.clone())
    }

    /// The longest wait of a read, which then gives `TimedOut`; `None` waits for ever.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) {
        self.0.shared.state.lock().timeout = timeout;
        self.0.shared.changed.notify_all();
    }

    /// Nothing more comes from here; the answer can still be read.
    pub fn shutdown_write(&self) -> io::Result<()> {
        let mut state = self.0.shared.state.lock();
        if state.error.is_some() || std::mem::replace(&mut state.write_ended, true) {
            return Ok(());
        }
        let all_ended = state.read_ended;
        drop(state);
        self.0.shared.changed.notify_all();
        if all_ended {
            self.0.conn.streams.lock().remove(&self.0.id);
        }
        self.0.send_end(None)
    }

    /// Ends both directions, also a read or a write that waits now.
    pub fn close(&self) {
        self.0.close();
    }
}

impl Handle {
    fn send_end(&self, error: Option<&str>) -> io::Result<()> {
        let mut e = Enc::new();
        e.u32(self.id);
        e.opt_str(error);
        self.conn.send_raw(END, 0, &e.0)
    }

    fn close(&self) {
        self.conn.streams.lock().remove(&self.id);
        let mut state = self.shared.state.lock();
        let ended = state.error.is_some() || (state.read_ended && state.write_ended);
        state
            .error
            .get_or_insert((io::ErrorKind::NotConnected, "the stream is closed".into()));
        drop(state);
        self.shared.changed.notify_all();
        if !ended {
            let _ = self.send_end(Some("closed"));
        }
    }

    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let started = Instant::now();
        let mut state = self.shared.state.lock();
        while state.inbox.is_empty() {
            if state.read_ended {
                return Ok(0);
            }
            if let Some((kind, why)) = &state.error {
                return Err(io::Error::new(*kind, why.clone()));
            }
            match state.timeout {
                None => self.shared.changed.wait(&mut state),
                Some(timeout) if started.elapsed() >= timeout => {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Some(timeout) => {
                    let until = started + timeout;
                    self.shared.changed.wait_until(&mut state, until);
                }
            }
        }
        let at = state.at;
        let part = &state.inbox[0][at..];
        let n = part.len().min(buf.len());
        buf[..n].copy_from_slice(&part[..n]);
        if n == part.len() {
            state.inbox.pop_front();
            state.at = 0;
        } else {
            state.at += n;
        }
        state.taken += n as u32;
        // In larger steps: the other side has the rest of its window meanwhile.
        if state.taken >= self.shared.window / 4 && !state.read_ended && state.error.is_none() {
            let taken = std::mem::take(&mut state.taken);
            drop(state);
            let mut e = Enc::new();
            e.u32(self.id);
            e.u32(taken);
            // A lost connection is an error of the next read.
            let _ = self.conn.send_raw(CREDIT, 0, &e.0);
        }
        Ok(n)
    }

    fn write(&self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut state = self.shared.state.lock();
        loop {
            if let Some((kind, why)) = &state.error {
                return Err(io::Error::new(*kind, why.clone()));
            }
            if state.write_ended {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if state.credit > 0 {
                break;
            }
            self.shared.changed.wait(&mut state);
        }
        let n = buf.len().min(CHUNK).min(state.credit as usize);
        state.credit -= n as u64;
        drop(state);
        let mut e = Enc::new();
        e.u32(self.id);
        e.bytes(&buf[..n]);
        self.conn.send_raw(DATA, 0, &e.0)?;
        Ok(n)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.close();
    }
}

impl Read for &RemoteStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Read for RemoteStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for &RemoteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for RemoteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What [`super::decode_reply`] found for a stream.
pub(super) enum StreamEvent {
    Data(Vec<u8>),
    Credit(u32),
    End(Option<String>),
}

fn failed(msg: String) -> io::Error {
    match msg.as_str() {
        // A server that is too old, or a connection over UDP.
        "unknown request" => io::Error::new(io::ErrorKind::Unsupported, msg),
        _ => io::Error::other(msg),
    }
}

impl TyttyyConnection {
    /// Whether the machine has what is in this file. Known while it is connected.
    pub fn supports_streams(&self) -> bool {
        self.server_minor.load(Ordering::Relaxed) >= STREAMS_MINOR
    }

    /// On the reader thread: it must not wait.
    pub(super) fn stream_event(&self, id: u32, event: StreamEvent) {
        let mut streams = self.streams.lock();
        let Some(shared) = streams.get(&id).cloned() else {
            return;
        };
        let mut state = shared.state.lock();
        match event {
            StreamEvent::Data(data) if !data.is_empty() => state.inbox.push_back(data),
            StreamEvent::Data(_) => {}
            StreamEvent::Credit(bytes) => state.credit += u64::from(bytes),
            StreamEvent::End(None) => {
                state.read_ended = true;
                if state.write_ended {
                    streams.remove(&id);
                }
            }
            StreamEvent::End(Some(why)) => {
                state.error.get_or_insert((io::ErrorKind::Other, why));
                streams.remove(&id);
            }
        }
        drop(state);
        shared.changed.notify_all();
    }

    /// The connection is gone, and its streams with it.
    pub(super) fn end_streams(&self) {
        let streams = std::mem::take(&mut *self.streams.lock());
        for shared in streams.values() {
            let why = format!("the connection to {} was lost", self.host);
            shared.fail(io::ErrorKind::ConnectionAborted, why);
        }
    }

    fn check(&self, minor: u16) -> io::Result<()> {
        if self.is_connected() && self.server_minor.load(Ordering::Relaxed) < minor {
            let why = format!("the tyttyy of {} is too old", self.host);
            return Err(io::Error::new(io::ErrorKind::Unsupported, why));
        }
        Ok(())
    }

    /// Connects to `port` on the loopback of the machine. `Unsupported`: the `tyttyy` there is
    /// too old.
    pub fn open_port(self: &Arc<Self>, port: u16) -> io::Result<RemoteStream> {
        self.check(STREAMS_MINOR)?;
        self.open_stream(OPEN_PORT, false, |e| e.u16(port))
    }

    /// The log of the agent in `session`. It waits until that is not `known` any more, or for
    /// `wait`, 20 seconds at most. `hint` is the conversation that the screen of Codex names.
    pub fn agent_log(
        self: &Arc<Self>,
        session: &str,
        hint: &str,
        known: &AgentLog,
        wait: Duration,
    ) -> io::Result<AgentLog> {
        self.check(LOGS_MINOR)?;
        let mut e = Enc::new();
        e.str(session);
        e.str(hint);
        e.str(&known.file);
        e.u64(known.size);
        e.str(&known.status);
        e.u32(wait.as_millis().min(20_000) as u32);
        match self.call_within(AGENT_LOG, &e.0, ANSWER_WAIT + wait)? {
            Reply::AgentLog(log) => Ok(log),
            Reply::Failed(msg) => Err(failed(msg)),
            _ => Err(io::Error::other("unexpected log reply")),
        }
    }

    /// One line for the program in `session` that names a control socket, and its answer, which
    /// can come `wait` later. Empty: it names none.
    pub fn control(
        self: &Arc<Self>,
        session: &str,
        text: &str,
        wait: Duration,
    ) -> io::Result<String> {
        self.check(CONTROL_MINOR)?;
        let mut e = Enc::new();
        e.str(session);
        e.str(text);
        match self.call_within(CONTROL, &e.0, ANSWER_WAIT + wait)? {
            Reply::Control(text) => Ok(text),
            Reply::Failed(msg) => Err(failed(msg)),
            _ => Err(io::Error::other("unexpected control reply")),
        }
    }

    /// Up to `len` bytes of the `file` of the last [`Self::agent_log`] of `session`.
    pub fn read_log(
        self: &Arc<Self>,
        session: &str,
        file: &str,
        from: u64,
        len: u64,
    ) -> io::Result<RemoteStream> {
        self.check(LOGS_MINOR)?;
        self.open_stream(READ_LOG, true, |e| {
            e.str(session);
            e.str(file);
            e.u64(from);
            e.u64(len);
        })
    }

    fn open_stream(
        self: &Arc<Self>,
        tag: u8,
        only_reads: bool,
        target: impl FnOnce(&mut Enc),
    ) -> io::Result<RemoteStream> {
        let id = self.next_stream.fetch_add(1, Ordering::Relaxed);
        let mut streams = self.streams.lock();
        let window = (ALL_WINDOWS / (streams.len() as u32 + 1)).clamp(MIN_WINDOW, WINDOW);
        let shared = Arc::new(Shared {
            window,
            state: Mutex::new(State {
                write_ended: only_reads,
                ..State::default()
            }),
            changed: Condvar::new(),
        });
        // Before the request: the data can come right after the reply.
        streams.insert(id, shared.clone());
        drop(streams);
        // Closes the stream also when the answer does not come.
        let stream = Handle {
            conn: self.clone(),
            id,
            shared,
        };
        let mut e = Enc::new();
        e.u32(id);
        e.u32(window);
        target(&mut e);
        match self.call_within(tag, &e.0, ANSWER_WAIT)? {
            Reply::Opened { window } => {
                stream.shared.state.lock().credit += u64::from(window);
                Ok(RemoteStream(Arc::new(stream)))
            }
            Reply::Failed(msg) => {
                let known = (io::ErrorKind::NotConnected, msg.clone());
                stream.shared.state.lock().error = Some(known);
                Err(failed(msg))
            }
            _ => Err(io::Error::other("unexpected stream reply")),
        }
    }
}
