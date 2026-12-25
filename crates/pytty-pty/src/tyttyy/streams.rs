//! Streams inside the connection to a `tyttyy`: a TCP port or a file of its machine. Each side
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
/// First minor version with the files of the machine.
pub const FILES_MINOR: u16 = 4;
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
const OPEN_FILE: u8 = 25;
const FIND: u8 = 26;
const OPEN_FILES: u8 = 27;

/// A file or a folder of the machine of a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteFile {
    /// Absolute.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Since 1970.
    pub modified_ms: u64,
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
    size: u64,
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

    /// The size of the file when it was opened.
    pub fn size(&self) -> u64 {
        self.0.size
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

    fn open_stream(
        self: &Arc<Self>,
        tag: u8,
        target: impl FnOnce(&mut Enc),
    ) -> io::Result<RemoteStream> {
        let writes = tag == OPEN_PORT;
        self.check(if writes { STREAMS_MINOR } else { FILES_MINOR })?;
        let id = self.next_stream.fetch_add(1, Ordering::Relaxed);
        let mut streams = self.streams.lock();
        let window = (ALL_WINDOWS / (streams.len() as u32 + 1)).clamp(MIN_WINDOW, WINDOW);
        let shared = Arc::new(Shared {
            window,
            state: Mutex::new(State {
                write_ended: !writes,
                ..State::default()
            }),
            changed: Condvar::new(),
        });
        // Before the request: the data can come right after the reply.
        streams.insert(id, shared.clone());
        drop(streams);
        let mut e = Enc::new();
        e.u32(id);
        e.u32(window);
        target(&mut e);
        // Closes the stream also when the answer does not come.
        let mut stream = Handle {
            conn: self.clone(),
            id,
            size: 0,
            shared,
        };
        match self.call_within(tag, &e.0, ANSWER_WAIT)? {
            Reply::Opened { window, size } => {
                stream.size = size;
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

    /// Connects to `port` on the loopback of the machine.
    pub fn open_port(self: &Arc<Self>, port: u16) -> io::Result<RemoteStream> {
        self.open_stream(OPEN_PORT, |e| e.u16(port))
    }

    fn open_file(
        self: &Arc<Self>,
        path: &str,
        from: u64,
        len: u64,
        follow: bool,
    ) -> io::Result<RemoteStream> {
        self.open_stream(OPEN_FILE, |e| {
            e.str(path);
            e.u64(from);
            e.u64(len);
            e.bool(follow);
        })
    }

    /// `len` bytes of a file from the byte `from`, or what there is: `u64::MAX` for all. A path
    /// can start with `~`, or with `$NAME` for a variable of the `tyttyy` there.
    pub fn read_file(
        self: &Arc<Self>,
        path: &str,
        from: u64,
        len: u64,
    ) -> io::Result<RemoteStream> {
        self.open_file(path, from, len, false)
    }

    /// A file from the byte `from`: a read at its end waits until it grows. When another file
    /// takes its place or it gets shorter, a read gives an error.
    pub fn follow_file(self: &Arc<Self>, path: &str, from: u64) -> io::Result<RemoteStream> {
        self.open_file(path, from, u64::MAX, true)
    }

    /// The files and folders that one of `patterns` names; `*` stands for any part of a name.
    /// They start as in [`Self::read_file`].
    pub fn find_files(self: &Arc<Self>, patterns: &[&str]) -> io::Result<Vec<RemoteFile>> {
        let mut e = Enc::new();
        e.str_vec(&patterns.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>());
        self.files(FIND, &e)
    }

    /// The regular files that the process `pid` of the machine has open.
    pub fn open_files(self: &Arc<Self>, pid: u32) -> io::Result<Vec<RemoteFile>> {
        let mut e = Enc::new();
        e.u32(pid);
        self.files(OPEN_FILES, &e)
    }

    fn files(self: &Arc<Self>, tag: u8, e: &Enc) -> io::Result<Vec<RemoteFile>> {
        self.check(FILES_MINOR)?;
        match self.call_within(tag, &e.0, ANSWER_WAIT)? {
            Reply::Files(files) => Ok(files),
            Reply::Failed(msg) => Err(failed(msg)),
            _ => Err(io::Error::other("unexpected files reply")),
        }
    }
}
