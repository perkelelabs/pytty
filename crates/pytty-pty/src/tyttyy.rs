//! Client for the standalone `tyttyy` daemon (local and remote over a transport command).
//!
//! Speaks `tyttyy` Client Protocol v1 over stdio (`tyttyy serve`, `ssh <host> tyttyy serve`,
//! any configured transport command, or `tyttyy listen` over TCP). Spawns the transport with `posix_spawn` on Unix
//! (ADR 0015) and with pipes and no console window on Windows, keeps zero async runtime
//! (ADR 0019), supports reconnect with persistent `client_key` + `seq` deduplication + output `offset`, and supports multi-attach
//! (`writer` / `viewer` roles).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::{ExitStatus, InputSource, ProcessInfo, Pty, PtyMaster, PtyReader, PtySize, PtyWriter};

#[cfg(unix)]
mod migrate;
mod port_forward;
mod put_file;
mod streams;
#[cfg(unix)]
pub use migrate::{TyttyyAdoptRequest, TyttyyHandedOff, adopt_into_tyttyy, handoff_from_tyttyy};
pub use port_forward::PortForward;
use streams::StreamEvent;
pub use streams::{AgentLog, LOGS_MINOR, LogCertainty, RemoteStream, STREAMS_MINOR};

#[cfg_attr(unix, path = "tyttyy/transport_unix.rs")]
#[cfg_attr(windows, path = "tyttyy/transport_windows.rs")]
mod transport;
use transport::{Input, Process};

pub const PROTOCOL_MAJOR: u16 = 1;
pub const PROTOCOL_MINOR: u16 = 5;
/// First minor version supporting live session migration (`adopt` / `handoff`).
pub const MIGRATE_MINOR: u16 = 1;
/// First minor version supporting `ProcessInfo` and `child_pid` on `Attached`.
pub const PROCESS_INFO_MINOR: u16 = 2;
/// First minor version that takes [`InputSource::Terminal`] apart from the input of the user.
pub const ANSWER_MINOR: u16 = 4;
const MAX_FRAME: usize = 64 << 20;
/// `SIGHUP` on every system that `tyttyy` runs on (this side can be Windows).
const SIGHUP: i32 = 1;

pub const EVENT_CREATED: u32 = 1 << 0;
pub const EVENT_EXITED: u32 = 1 << 1;
pub const EVENT_STATUS_CHANGED: u32 = 1 << 2;
pub const EVENT_ATTACHED_CHANGED: u32 = 1 << 3;
pub const EVENT_ALL: u32 =
    EVENT_CREATED | EVENT_EXITED | EVENT_STATUS_CHANGED | EVENT_ATTACHED_CHANGED;

/// The host answered that it does not start the program, so there is no new session. After any
/// other error of [`TyttyyConnection::spawn_and_attach`] there can be one.
#[derive(Debug)]
pub struct NotStarted(String);

impl NotStarted {
    pub fn is_in(err: &io::Error) -> bool {
        err.get_ref().is_some_and(|inner| inner.is::<Self>())
    }
}

impl std::fmt::Display for NotStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotStarted {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Writer,
    Viewer,
}

impl Role {
    fn to_u8(self) -> u8 {
        match self {
            Self::Writer => 0,
            Self::Viewer => 1,
        }
    }

    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Writer),
            1 => Some(Self::Viewer),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionLifecycle {
    Running,
    Exited(ExitStatus),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub name: Option<String>,
    pub command: Vec<String>,
    pub cwd: Option<String>,
    pub size: PtySize,
    pub tags: Vec<(String, String)>,
    pub created_unix_ms: u64,
    pub state: SessionLifecycle,
    pub has_writer: bool,
    pub viewer_count: u32,
    /// The last report of the program, or of a client ([`crate::PtyMaster::tyttyy_report_status`]).
    pub status: Option<StatusReport>,
    /// When the work that `status` tells of last began, ended or began to need the user
    /// (Unix time in ms of the host). 0: not known, or a `tyttyy` before 1.8.
    pub status_unix_ms: u64,
    pub offset: u64,
    pub title: String,
    pub foreground_process: Option<String>,
    pub echo_enabled: bool,
}

/// The report that a session keeps, and its [`SessionSummary::status_unix_ms`].
pub type KeptStatus = (Option<StatusReport>, u64);

impl SessionSummary {
    /// Whether it is the short-lived session of [`TyttyyConnection::put_file`], which no
    /// client shows.
    pub fn receives_file(&self) -> bool {
        self.command.get(3).is_some_and(|name| name == RECEIVER)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EchoState {
    pub echo_enabled: bool,
    pub last_input_ack: u64,
    pub role: Role,
    /// How many of the bytes that were written here the program has. Unlike the number of the
    /// last acknowledged input it starts at 0 for each attach.
    pub acked_bytes: u64,
    /// There is a network between.
    pub is_remote: bool,
}

// ---- Wire framing -----------------------------------------------------------------------

struct Enc(Vec<u8>);

impl Enc {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
    fn opt_str(&mut self, s: Option<&str>) {
        match s {
            None => self.u8(0),
            Some(s) => {
                self.u8(1);
                self.str(s);
            }
        }
    }
    fn opt_u8(&mut self, v: Option<u8>) {
        match v {
            None => self.u8(0),
            Some(v) => {
                self.u8(1);
                self.u8(v);
            }
        }
    }
    fn size(&mut self, s: PtySize) {
        self.u16(s.rows);
        self.u16(s.cols);
        self.u16(s.cols.saturating_mul(s.cell_width));
        self.u16(s.rows.saturating_mul(s.cell_height));
    }
    fn str_vec(&mut self, items: &[String]) {
        self.u32(items.len() as u32);
        for item in items {
            self.str(item);
        }
    }
    fn kv_vec(&mut self, items: &[(String, String)]) {
        self.u32(items.len() as u32);
        for (k, v) in items {
            self.str(k);
            self.str(v);
        }
    }
}

struct Dec<'a>(&'a [u8]);

impl<'a> Dec<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self(buf)
    }
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated tyttyy frame",
            ));
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> io::Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            v => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid bool {v}"),
            )),
        }
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let len = self.u32()? as usize;
        if len > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "tyttyy field exceeds MAX_FRAME",
            ));
        }
        Ok(self.take(len)?.to_vec())
    }
    fn str(&mut self) -> io::Result<String> {
        String::from_utf8(self.bytes()?)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf-8"))
    }
    fn opt_str(&mut self) -> io::Result<Option<String>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.str()?)),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "invalid option")),
        }
    }
    fn opt_bytes(&mut self) -> io::Result<Option<Vec<u8>>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.bytes()?)),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "invalid option")),
        }
    }
    fn opt_i32(&mut self) -> io::Result<Option<i32>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.i32()?)),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "invalid option")),
        }
    }
    fn opt_u8(&mut self) -> io::Result<Option<u8>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.u8()?)),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "invalid option")),
        }
    }
    fn size(&mut self) -> io::Result<PtySize> {
        let rows = self.u16()?;
        let cols = self.u16()?;
        let pw = self.u16()?;
        let ph = self.u16()?;
        Ok(PtySize {
            cols,
            rows,
            cell_width: pw.checked_div(cols).unwrap_or(0),
            cell_height: ph.checked_div(rows).unwrap_or(0),
        })
    }
    fn exit_status(&mut self) -> io::Result<ExitStatus> {
        let code = self.opt_i32()?;
        let signal = self.opt_i32()?;
        Ok(ExitStatus { code, signal })
    }
    fn opt_status_report(&mut self) -> io::Result<Option<StatusReport>> {
        if self.u8()? == 0 {
            return Ok(None);
        }
        Ok(Some(StatusReport {
            id: self.opt_str()?,
            state: self.u8()?,
            kind: self.opt_u8()?,
            progress: self.opt_u8()?,
            app: self.opt_str()?,
            title: self.opt_str()?,
            msg: self.opt_str()?,
        }))
    }
    /// The time at the end of a message, which a `tyttyy` before 1.8 does not send.
    fn status_time(&mut self) -> io::Result<u64> {
        if self.0.len() >= 8 { self.u64() } else { Ok(0) }
    }
    /// A summary with its time directly after it.
    fn timed_summary(&mut self) -> io::Result<SessionSummary> {
        let mut summary = self.summary()?;
        summary.status_unix_ms = self.status_time()?;
        Ok(summary)
    }
    fn summary(&mut self) -> io::Result<SessionSummary> {
        let id = self.str()?;
        let name = self.opt_str()?;
        let cmd_len = self.u32()? as usize;
        let mut command = Vec::with_capacity(cmd_len.min(256));
        for _ in 0..cmd_len {
            command.push(self.str()?);
        }
        let cwd = self.opt_str()?;
        let size = self.size()?;
        let tag_len = self.u32()? as usize;
        let mut tags = Vec::with_capacity(tag_len.min(256));
        for _ in 0..tag_len {
            tags.push((self.str()?, self.str()?));
        }
        let created_unix_ms = self.u64()?;
        let state = match self.u8()? {
            0 => SessionLifecycle::Running,
            1 => SessionLifecycle::Exited(self.exit_status()?),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid lifecycle",
                ));
            }
        };
        let has_writer = self.bool()?;
        let viewer_count = self.u32()?;
        let status = self.opt_status_report()?;
        let offset = self.u64()?;
        let title = self.str()?;
        let foreground_process = self.opt_str()?;
        let echo_enabled = self.bool()?;
        Ok(SessionSummary {
            id,
            name,
            command,
            cwd,
            size,
            tags,
            created_unix_ms,
            state,
            has_writer,
            viewer_count,
            status,
            status_unix_ms: 0,
            offset,
            title,
            foreground_process,
            echo_enabled,
        })
    }
}

fn write_frame(w: &mut impl Write, tag: u8, req_id: u64, body: &[u8]) -> io::Result<()> {
    let payload_len = 9usize
        .checked_add(body.len())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    if payload_len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame exceeds MAX_FRAME",
        ));
    }
    w.write_all(&(payload_len as u32).to_le_bytes())?;
    w.write_all(&[tag])?;
    w.write_all(&req_id.to_le_bytes())?;
    w.write_all(body)?;
    w.flush()
}

fn read_frame(r: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<Option<(u8, u64)>> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let payload_len = u32::from_le_bytes(len_buf) as usize;
    if !(9..=MAX_FRAME).contains(&payload_len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid frame length {payload_len}"),
        ));
    }
    buf.resize(payload_len, 0);
    r.read_exact(buf)?;
    let tag = buf[0];
    let req_id = u64::from_le_bytes(buf[1..9].try_into().unwrap());
    Ok(Some((tag, req_id)))
}

enum Reply {
    Hello {
        major: u16,
        minor: u16,
    },
    Ok,
    Failed(String),
    Spawned(Box<SessionSummary>),
    Sessions(Vec<SessionSummary>),
    Attached {
        session: String,
        role: Role,
        offset: u64,
        snapshot: Option<Vec<u8>>,
        replay: Vec<u8>,
        echo_enabled: bool,
        size: PtySize,
        last_input_ack: u64,
        child_pid: u32,
    },
    ProcessInfo {
        _session: String,
        child_pid: u32,
        foreground_pid: u32,
        foreground_name: Option<String>,
        foreground_names: Vec<String>,
        cwd: Option<String>,
    },
    Output {
        session: String,
        offset: u64,
        input_ack: u64,
        echo_enabled: bool,
        data: Vec<u8>,
    },
    EchoAck {
        session: String,
        input_ack: u64,
        echo_enabled: bool,
    },
    Resync {
        session: String,
        offset: u64,
        snapshot: Vec<u8>,
        echo_enabled: bool,
        size: PtySize,
    },
    Created(Box<SessionSummary>),
    Exited {
        session: String,
        status: ExitStatus,
    },
    StatusChanged {
        session: String,
        status: Option<StatusReport>,
        status_unix_ms: u64,
    },
    AttachedChanged,
    AgentLog(AgentLog),
    Control(String),
    Opened {
        window: u32,
    },
    Stream(u32, StreamEvent),
    Ping,
}

fn decode_reply(tag: u8, body: &[u8]) -> io::Result<Option<Reply>> {
    let mut d = Dec::new(body);
    let r = match tag {
        1 => Reply::Hello {
            major: d.u16()?,
            minor: d.u16()?,
        },
        2 => Reply::Ok,
        3 => Reply::Failed(d.str()?),
        4 => Reply::Spawned(Box::new(d.timed_summary()?)),
        5 => {
            let count = d.u32()? as usize;
            let mut items = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                items.push(d.summary()?);
            }
            for item in &mut items {
                item.status_unix_ms = d.status_time()?;
            }
            Reply::Sessions(items)
        }
        6 => Reply::Attached {
            session: d.str()?,
            role: Role::from_u8(d.u8()?)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid role"))?,
            offset: d.u64()?,
            snapshot: d.opt_bytes()?,
            replay: d.bytes()?,
            echo_enabled: d.bool()?,
            size: d.size()?,
            last_input_ack: d.u64()?,
            child_pid: if d.0.len() >= 4 { d.u32()? } else { 0 },
        },
        9 => {
            let session = d.str()?;
            let child_pid = d.u32()?;
            let foreground_pid = d.u32()?;
            let foreground_name = d.opt_str()?;
            let names_len = d.u32()? as usize;
            let mut foreground_names = Vec::with_capacity(names_len.min(256));
            for _ in 0..names_len {
                foreground_names.push(d.str()?);
            }
            let cwd = d.opt_str()?;
            Reply::ProcessInfo {
                _session: session,
                child_pid,
                foreground_pid,
                foreground_name,
                foreground_names,
                cwd,
            }
        }
        20 => Reply::Opened { window: d.u32()? },
        22 => Reply::AgentLog(AgentLog {
            certainty: LogCertainty::from_u8(d.u8()?),
            agent: d.str()?,
            conversation: d.str()?,
            file: d.str()?,
            size: d.u64()?,
            status: d.str()?,
        }),
        23 => Reply::Control(d.str()?),
        110 => Reply::Stream(d.u32()?, StreamEvent::Data(d.bytes()?)),
        111 => Reply::Stream(d.u32()?, StreamEvent::Credit(d.u32()?)),
        112 => Reply::Stream(d.u32()?, StreamEvent::End(d.opt_str()?)),
        113 => Reply::Ping,
        100 => Reply::Output {
            session: d.str()?,
            offset: d.u64()?,
            input_ack: d.u64()?,
            echo_enabled: d.bool()?,
            data: d.bytes()?,
        },
        101 => Reply::EchoAck {
            session: d.str()?,
            input_ack: d.u64()?,
            echo_enabled: d.bool()?,
        },
        102 => Reply::Resync {
            session: d.str()?,
            offset: d.u64()?,
            snapshot: d.bytes()?,
            echo_enabled: d.bool()?,
            size: d.size()?,
        },
        103 => match d.u8()? {
            1 => Reply::Created(Box::new(d.timed_summary()?)),
            2 => Reply::Exited {
                session: d.str()?,
                status: d.exit_status()?,
            },
            3 => Reply::StatusChanged {
                session: d.str()?,
                status: d.opt_status_report()?,
                status_unix_ms: d.status_time()?,
            },
            4 => {
                let _ = d.str()?;
                let _ = d.bool()?;
                let _ = d.u32()?;
                Reply::AttachedChanged
            }
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some(r))
}

// ---- Connection and session bridges -----------------------------------------------------

struct TransportProc {
    process: Mutex<Process>,
    writer: Mutex<Option<BufWriter<Input>>>,
}

impl Drop for TransportProc {
    fn drop(&mut self) {
        // Close stdin first so `tyttyy serve` / bridge shuts down cleanly and sends UDP Close.
        drop(self.writer.lock().take());
        let process = self.process.get_mut();
        let deadline = std::time::Instant::now() + Duration::from_millis(150);
        while std::time::Instant::now() < deadline {
            if process.ended() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        process.terminate();
    }
}

const SUMMARY_REFRESH_TTL: Duration = Duration::from_millis(500);
const PROC_INFO_TTL: Duration = Duration::from_millis(250);

pub(crate) enum StreamItem {
    Data(Vec<u8>),
    Resize(PtySize),
    /// The report that the session keeps now.
    Status(Option<StatusReport>, u64),
}

struct SessionStreamState {
    initial_replay: VecDeque<Vec<u8>>,
    chunks: VecDeque<StreamItem>,
    eof: bool,
    offset: u64,
    echo_enabled: bool,
    last_input_ack: u64,
    role: Role,
    unacked_inputs: VecDeque<UnackedInput>,
    /// The number of all bytes that were written, for [`EchoState::acked_bytes`].
    written_bytes: u64,
    exit_status: Option<ExitStatus>,
    foreground: Option<String>,
    foreground_pid: u32,
    foreground_names: Vec<String>,
    cwd: Option<String>,
    size: PtySize,
    /// Size last reported by the server (`Attached` / `Resync`).
    server_size: PtySize,
    /// Size explicitly set by this client (`TyttyyMaster::resize`); replayed on reconnect.
    push_size: Option<PtySize>,
    last_proc_refresh: Option<Instant>,
}

#[derive(Clone)]
struct UnackedInput {
    seq: u64,
    source: InputSource,
    data: Vec<u8>,
}

struct SessionBridge {
    id: String,
    host: String,
    conn: Arc<TyttyyConnection>,
    child_pid: AtomicU32,
    proc_info_unsupported: AtomicBool,
    next_seq: AtomicU64,
    state: Mutex<SessionStreamState>,
    cv: Condvar,
    exit_once: OnceLock<ExitStatus>,
    detached: AtomicBool,
    initial_replay_bytes: u64,
    /// A process info request is on its way to a remote host.
    proc_info_asked: AtomicBool,
}

impl SessionBridge {
    /// The program runs as far as we know, and a pane shows it.
    fn is_live(&self) -> bool {
        let st = self.state.lock();
        !self.detached.load(Ordering::Relaxed) && !st.eof && st.exit_status.is_none()
    }

    /// Shows `text` in the terminal, after what the program wrote.
    fn note(&self, text: &str) {
        let mut st = self.state.lock();
        st.chunks.push_back(StreamItem::Data(
            format!("\r\n\x1b[2m[{text}]\x1b[0m\r\n").into_bytes(),
        ));
        self.cv.notify_all();
    }

    fn take_process_info(&self, reply: Reply) {
        match reply {
            Reply::ProcessInfo {
                child_pid,
                foreground_pid,
                foreground_name,
                foreground_names,
                cwd,
                ..
            } => {
                if child_pid != 0 {
                    self.child_pid.store(child_pid, Ordering::Relaxed);
                }
                let mut st = self.state.lock();
                st.foreground_pid = foreground_pid;
                st.foreground = foreground_name;
                st.foreground_names = foreground_names;
                st.cwd = cwd;
            }
            Reply::Failed(msg) if msg == "unknown request" => {
                self.proc_info_unsupported.store(true, Ordering::Relaxed);
            }
            _ => {}
        }
    }
}

impl Drop for SessionBridge {
    fn drop(&mut self) {
        let mut sessions = self.conn.sessions.lock();
        if let Some(existing) = sessions.get(&self.id)
            && std::ptr::eq(existing.as_ptr(), self as *const Self)
        {
            sessions.remove(&self.id);
        }
    }
}

/// An OSC 7501 report. A session keeps the last one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusReport {
    pub id: Option<String>,
    /// The number of the protocol: 0 idle, 1 working, 2 done, 3 blocked, 4 error, 5 clear.
    pub state: u8,
    /// The number of the protocol: 0 permission, 1 question, 2 auth.
    pub kind: Option<u8>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

/// Who gets the reply to a request.
enum Waiter {
    Call(Sender<Reply>),
    /// Nobody waits: the reader thread puts the reply in the session.
    ProcessInfo(Weak<SessionBridge>),
}

/// The state of the transport ([`TyttyyConnection::link`]).
const DOWN: u8 = 0;
/// The transport runs, and only the handshake can use it.
const HANDSHAKE: u8 = 1;
const UP: u8 = 2;

/// The waits between the attempts to reach a remote host again; the last one repeats.
const RECONNECT_WAITS: [Duration; 6] = [
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];

type LinkCallback = Arc<dyn Fn() + Send + Sync>;

/// The wait between attempts when no session waits for the connection.
const IDLE_WAIT: Duration = Duration::from_secs(60);

/// How long a host can be silent after [`TyttyyConnection::check_soon`] asked it.
const CHECK_WAIT: Duration = Duration::from_secs(5);

/// The `$0` of the short-lived session that receives a pasted file for a pane
/// (`sh -c <script> pytty-receive ...`). It is no terminal to show.
const RECEIVER: &str = "pytty-receive";

/// Shared connection to one `tyttyy serve` instance (local or remote).
pub struct TyttyyConnection {
    host: String,
    transport: Mutex<Vec<String>>,
    client_key: String,
    next_req: AtomicU64,
    link: AtomicU8,
    /// Counts the transports: a reader thread of an old one changes nothing.
    generation: AtomicU64,
    /// Counts what came from the host, for [`Self::check_soon`].
    heard: AtomicU64,
    /// The thread of [`Self::check_soon`] runs.
    checking: AtomicBool,
    /// The thread of [`Self::keep_connected`] runs.
    reconnecting: AtomicBool,
    /// That thread, while it runs: [`Self::reconnect_soon`] ends its wait.
    reconnect_thread: Mutex<Option<thread::Thread>>,
    /// Keep the connection also with no session ([`Self::keep_always`]).
    always: AtomicBool,
    /// The last attempt to connect failed.
    failed: AtomicBool,
    /// It failed because the host is there and does not take the connection.
    refused: AtomicBool,
    /// Why the last attempt failed, while disconnected.
    last_error: Mutex<Option<String>>,
    /// Runs when the connection comes or goes, on a thread of the connection.
    on_link: Mutex<Option<LinkCallback>>,
    /// [`Self::keep_ended`].
    keeps_ended: AtomicBool,
    /// Runs when [`Self::take_found_sessions`] has something, while somebody follows the
    /// sessions of the host ([`Self::follow_sessions`]).
    on_found: Mutex<Option<LinkCallback>>,
    found: Mutex<Vec<SessionSummary>>,
    server_minor: AtomicU16,
    proc: Mutex<Option<Arc<TransportProc>>>,
    pending: Mutex<HashMap<u64, Waiter>>,
    sessions: Mutex<BTreeMap<String, Weak<SessionBridge>>>,
    streams: Mutex<HashMap<u32, Arc<streams::Shared>>>,
    next_stream: AtomicU32,
    attaching: AtomicU32,
    early_unsolicited: Mutex<Vec<Reply>>,
    last_summary_refresh: Mutex<Option<Instant>>,
    /// The offset and the status of each session, for [`Self::kept_status`].
    kept_statuses: Mutex<HashMap<String, (u64, KeptStatus)>>,
}

struct AttachGuard<'a>(&'a TyttyyConnection);

impl Drop for AttachGuard<'_> {
    fn drop(&mut self) {
        if self.0.attaching.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _sessions = self.0.sessions.lock();
            self.0.early_unsolicited.lock().clear();
        }
    }
}

impl std::fmt::Debug for TyttyyConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TyttyyConnection")
            .field("host", &self.host)
            .field("client_key", &self.client_key)
            .field("connected", &self.is_connected())
            .finish()
    }
}

static CLIENT_KEY_SEQ: AtomicU64 = AtomicU64::new(1);

/// A short, single-line summary of why a connection attempt failed, for terminals and tooltips.
fn format_connection_error(err: &io::Error) -> String {
    const MAX_LEN: usize = 240;
    let raw = err.to_string();
    // `start_transport` appends ` (<hello error>)` after stderr; drop that redundant wrapper
    // when stderr already explains why the transport closed.
    let text = raw
        .strip_suffix(" (tyttyy transport closed)")
        .or_else(|| raw.strip_suffix(" (broken pipe)"))
        .unwrap_or(&raw);
    let mut out = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(" — ");
        }
        out.push_str(line);
    }
    let mut out = if out.is_empty() { raw } else { out };
    if out.len() > MAX_LEN {
        let mut end = MAX_LEN;
        while end > 0 && !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.push('…');
    }
    out
}

fn make_client_key(host: &str) -> String {
    let pid = std::process::id();
    let n = CLIENT_KEY_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("pytty-{host}-{pid}-{n}")
}

impl TyttyyConnection {
    /// Launch `transport` (for example `["tyttyy", "serve"]` or `["ssh", host, "tyttyy", "serve"]`)
    /// and complete the `Hello` + `Subscribe` handshake.
    pub fn connect(host: impl Into<String>, transport: Vec<String>) -> io::Result<Arc<Self>> {
        let conn = Self::new(host.into(), transport)?;
        conn.start_transport()?;
        conn.link_up();
        Ok(conn)
    }

    /// A connection to a remote host that a thread makes: this function does not wait. Until
    /// the host answers, [`Self::attach`] gives a terminal that fills later.
    pub fn connect_later(host: impl Into<String>, transport: Vec<String>) -> io::Result<Arc<Self>> {
        let conn = Self::new(host.into(), transport)?;
        conn.keep_connected();
        Ok(conn)
    }

    fn new(host: String, transport: Vec<String>) -> io::Result<Arc<Self>> {
        if transport.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty tyttyy transport command",
            ));
        }
        let client_key = make_client_key(&host);
        Ok(Arc::new(Self {
            host,
            transport: Mutex::new(transport),
            client_key,
            next_req: AtomicU64::new(1),
            link: AtomicU8::new(DOWN),
            generation: AtomicU64::new(0),
            heard: AtomicU64::new(0),
            checking: AtomicBool::new(false),
            reconnecting: AtomicBool::new(false),
            reconnect_thread: Mutex::new(None),
            always: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            last_error: Mutex::new(None),
            on_link: Mutex::new(None),
            keeps_ended: AtomicBool::new(false),
            on_found: Mutex::new(None),
            found: Mutex::new(Vec::new()),
            server_minor: AtomicU16::new(0),
            proc: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(BTreeMap::new()),
            streams: Mutex::default(),
            next_stream: AtomicU32::new(1),
            attaching: AtomicU32::new(0),
            early_unsolicited: Mutex::new(Vec::new()),
            last_summary_refresh: Mutex::new(None),
            kept_statuses: Mutex::default(),
        }))
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn is_connected(&self) -> bool {
        self.link.load(Ordering::Acquire) == UP
    }

    /// Another number for each connection to the host: what came between two of them is not
    /// known here.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The `tyttyy` server's wire protocol version `(major, minor)` negotiated at `Hello`.
    pub fn protocol(&self) -> (u16, u16) {
        (PROTOCOL_MAJOR, self.server_minor.load(Ordering::Relaxed))
    }

    /// Whether the connected `tyttyy` server supports live `adopt` / `handoff`.
    pub fn can_migrate(&self) -> bool {
        self.server_minor.load(Ordering::Relaxed) >= MIGRATE_MINOR
    }

    /// Whether the connected `tyttyy` server supports `ProcessInfo` queries.
    pub fn supports_process_info(&self) -> bool {
        self.server_minor.load(Ordering::Relaxed) >= PROCESS_INFO_MINOR
    }

    /// Only for remote hosts: the local server is there or not, without a network between.
    fn reconnects(&self) -> bool {
        self.host != "local"
    }

    /// The handshake is complete: from now on each request can use the transport. The reader
    /// thread can have seen the end of the transport already, and then it stays down.
    fn link_up(&self) -> bool {
        let up = self
            .link
            .compare_exchange(HANDSHAKE, UP, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if up {
            self.failed.store(false, Ordering::Release);
            *self.last_error.lock() = None;
            self.tell_link();
        }
        up
    }

    /// Try to reach the host now, when there is no connection.
    pub fn reconnect_soon(self: &Arc<Self>) {
        if !self.is_connected() {
            self.keep_connected();
            if let Some(thread) = &*self.reconnect_thread.lock() {
                thread.unpark();
            }
        }
    }

    /// The network can be another one now, or the device slept: a connection that looks good can
    /// be dead, and only a long silence would tell. Asks the host, and connects again when
    /// nothing comes from it. Without a connection it tries to connect now. It does not wait.
    pub fn check_soon(self: &Arc<Self>) {
        if !self.reconnects() {
            return;
        }
        if !self.is_connected() {
            self.reconnect_soon();
            return;
        }
        if self.checking.swap(true, Ordering::AcqRel) {
            return;
        }
        let conn = self.clone();
        let run = move || {
            let (generation, heard) = (conn.generation(), conn.heard.load(Ordering::Relaxed));
            let answer = conn.call_within(3, &[], CHECK_WAIT);
            // A slow network can bring other data before the answer, and that is a sign of life.
            let silent = answer.is_err() && conn.heard.load(Ordering::Relaxed) == heard;
            conn.checking.store(false, Ordering::Release);
            if silent && conn.is_connected() && conn.generation() == generation {
                log::info!("tyttyy host {}: silent, connecting again", conn.host);
                conn.lost();
            }
        };
        let spawned = thread::Builder::new()
            .name("tyttyy-check".into())
            .spawn(run);
        if spawned.is_err() {
            self.checking.store(false, Ordering::Release);
        }
    }

    /// How this connection reaches its host.
    pub fn transport(&self) -> Vec<String> {
        self.transport.lock().clone()
    }

    /// Reach the host with `transport` from now on: at once when it does not answer, else after
    /// the connection that works now.
    pub fn set_transport(self: &Arc<Self>, transport: Vec<String>) {
        if transport.is_empty() {
            return;
        }
        let old = std::mem::replace(&mut *self.transport.lock(), transport.clone());
        if old == transport || self.is_connected() {
            return;
        }
        // An attempt with the old one can wait for long, such as `ssh` that asks something.
        let attempt = self.proc.lock().take();
        // Its handshake ends now, also when something keeps its output open.
        self.pending.lock().clear();
        drop(attempt);
        self.reconnect_soon();
    }

    /// From now on, try to reach the host also when no session needs it.
    pub fn keep_always(self: &Arc<Self>) {
        self.always.store(true, Ordering::Release);
        self.reconnect_soon();
    }

    /// Undo [`Self::keep_always`]: the connection goes with its last session.
    pub fn keep_for_sessions(&self) {
        self.always.store(false, Ordering::Release);
    }

    /// Whether the last attempt to connect failed.
    pub fn failed(&self) -> bool {
        !self.is_connected() && self.failed.load(Ordering::Acquire)
    }

    /// Whether the host is there, but refused the last attempt: nothing listens, or it closed
    /// the connection at once. Only the transport "tcp" can tell.
    pub fn refused(&self) -> bool {
        self.failed() && self.refused.load(Ordering::Acquire)
    }

    /// Why the last attempt to connect failed, while disconnected.
    pub fn last_error(&self) -> Option<String> {
        if self.is_connected() {
            return None;
        }
        self.last_error.lock().clone()
    }

    /// `callback` runs each time the connection comes, goes or fails. It must not wait.
    pub fn on_link_change(&self, callback: impl Fn() + Send + Sync + 'static) {
        *self.on_link.lock() = Some(Arc::new(callback));
        // What happened before now.
        self.tell_link();
    }

    /// An attach to a session that the host does not know gives a terminal that says so, as
    /// after a reconnect, and no error. The caller then starts no program in its place.
    pub fn keep_ended(&self, keep: bool) {
        self.keeps_ended.store(keep, Ordering::Release);
    }

    fn tell_link(&self) {
        let callback = self.on_link.lock().clone();
        if let Some(callback) = callback {
            callback();
        }
    }

    /// From now on, collect the running sessions of the host for
    /// [`Self::take_found_sessions`]: those that run now, those that any client starts later,
    /// and after a lost connection all of them again. The sessions of this client are among
    /// them. `callback` runs when there are some, on a thread of the connection. It must not
    /// wait. This function does not wait either.
    pub fn follow_sessions(self: &Arc<Self>, callback: impl Fn() + Send + Sync + 'static) {
        *self.on_found.lock() = Some(Arc::new(callback));
        let conn = self.clone();
        let spawned = thread::Builder::new()
            .name("tyttyy-sessions".into())
            .spawn(move || conn.find_sessions());
        if let Err(err) = spawned {
            log::warn!("tyttyy host {}: {err}", self.host);
        }
    }

    /// Undo [`Self::follow_sessions`].
    pub fn unfollow_sessions(&self) {
        *self.on_found.lock() = None;
        self.found.lock().clear();
    }

    pub fn follows_sessions(&self) -> bool {
        self.on_found.lock().is_some()
    }

    /// The sessions found since the last call ([`Self::follow_sessions`]). One can come more
    /// than one time, and can have ended since.
    pub fn take_found_sessions(&self) -> Vec<SessionSummary> {
        std::mem::take(&mut *self.found.lock())
    }

    /// Reads the list of the host. Not on the reader thread, which must bring the reply.
    fn find_sessions(self: &Arc<Self>) {
        if self.is_connected() && self.follows_sessions() {
            match self.sessions() {
                Ok(list) => self.found_sessions(list),
                Err(err) => log::warn!("tyttyy host {}: {err}", self.host),
            }
        }
    }

    fn found_sessions(&self, mut list: Vec<SessionSummary>) {
        let callback = self.on_found.lock().clone();
        list.retain(|session| {
            session.state == SessionLifecycle::Running && !session.receives_file()
        });
        if let Some(callback) = callback.filter(|_| !list.is_empty()) {
            self.found.lock().append(&mut list);
            callback();
        }
    }

    /// Waits until there is a connection, for `limit` at most.
    pub fn wait_connected(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while !self.is_connected() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        self.is_connected()
    }

    /// Starts the thread that tries to reach the host until it answers. It ends when it has
    /// a connection, or when no pane needs one.
    fn keep_connected(self: &Arc<Self>) {
        if self.reconnecting.swap(true, Ordering::AcqRel) {
            return;
        }
        let conn = Arc::downgrade(self);
        let run = move || {
            for attempt in 0.. {
                let Some(conn) = conn.upgrade() else { return };
                *conn.reconnect_thread.lock() = Some(thread::current());
                // A new connection has no sessions at its first attempts: they come soon.
                let live = {
                    let bridges: Vec<Arc<SessionBridge>> = {
                        let mut sessions = conn.sessions.lock();
                        sessions.retain(|_, w| w.strong_count() > 0);
                        sessions.values().filter_map(Weak::upgrade).collect()
                    };
                    bridges.iter().any(|b| b.is_live())
                };
                let needed = attempt < 3 || live || conn.always.load(Ordering::Acquire);
                if !needed {
                    conn.reconnecting.store(false, Ordering::Release);
                    return;
                }
                match conn.reconnect() {
                    Ok(()) => {
                        conn.reconnecting.store(false, Ordering::Release);
                        // Down again before the flag was off: nobody else starts a thread.
                        if conn.is_connected() || conn.reconnecting.swap(true, Ordering::AcqRel) {
                            return;
                        }
                    }
                    Err(err) => {
                        log::debug!("tyttyy host {}: {err}", conn.host);
                        let why = format_connection_error(&err);
                        let error_changed = {
                            let mut last = conn.last_error.lock();
                            if last.as_deref() == Some(why.as_str()) {
                                false
                            } else {
                                *last = Some(why.clone());
                                true
                            }
                        };
                        if error_changed {
                            let bridges: Vec<Arc<SessionBridge>> = {
                                let mut sessions = conn.sessions.lock();
                                sessions.retain(|_, w| w.strong_count() > 0);
                                sessions.values().filter_map(Weak::upgrade).collect()
                            };
                            let note = format!("{}: {why}", conn.host);
                            for bridge in bridges {
                                if bridge.is_live() {
                                    bridge.note(&note);
                                }
                            }
                        }
                        let refused = err.kind() == io::ErrorKind::ConnectionRefused;
                        let changed = conn.refused.swap(refused, Ordering::AcqRel) != refused;
                        if !conn.failed.swap(true, Ordering::AcqRel) || changed || error_changed {
                            conn.tell_link();
                        }
                    }
                }
                drop(conn);
                let wait = match RECONNECT_WAITS.get(attempt) {
                    Some(wait) => *wait,
                    None if live => RECONNECT_WAITS[RECONNECT_WAITS.len() - 1],
                    None => IDLE_WAIT,
                };
                // `reconnect_soon` ends the wait.
                thread::park_timeout(wait);
            }
        };
        let spawned = thread::Builder::new()
            .name("tyttyy-reconnect".into())
            .spawn(run);
        if spawned.is_err() {
            self.reconnecting.store(false, Ordering::Release);
        }
    }

    fn start_transport(self: &Arc<Self>) -> io::Result<()> {
        // Before the new process: the reader of the old transport changes nothing now.
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.link.store(DOWN, Ordering::Release);
        self.pending.lock().clear();
        self.end_streams();
        let command = self.transport();
        transport::end_old(&command, || self.proc.lock().take().is_some());
        let (process, input, output) = transport::spawn(&command)?;
        let proc = Arc::new(TransportProc {
            process: Mutex::new(process),
            writer: Mutex::new(Some(BufWriter::new(input))),
        });
        let old = self.proc.lock().replace(proc);
        drop(old);
        self.link.store(HANDSHAKE, Ordering::Release);
        // Set while the old one started: `set_transport` did not see this attempt.
        if self.transport() != command {
            self.link.store(DOWN, Ordering::Release);
            self.proc.lock().take();
            return Err(io::Error::other("another transport"));
        }

        let shared = self.clone();
        thread::spawn(move || {
            let mut r = BufReader::new(output);
            let mut buf = Vec::new();
            while let Ok(Some((tag, req_id))) = read_frame(&mut r, &mut buf) {
                shared.heard.fetch_add(1, Ordering::Relaxed);
                let decoded = decode_reply(tag, &buf[9..]);
                if buf.capacity() > 256 * 1024 && buf.len() <= 256 * 1024 {
                    buf.shrink_to(256 * 1024);
                }
                let decoded = match decoded {
                    Ok(Some(msg)) => msg,
                    Ok(None) => continue,
                    Err(_) => break,
                };
                if req_id != 0 {
                    let waiter = shared.pending.lock().remove(&req_id);
                    match waiter {
                        Some(Waiter::Call(tx)) => {
                            let _ = tx.send(decoded);
                        }
                        Some(Waiter::ProcessInfo(bridge)) => {
                            if let Some(bridge) = bridge.upgrade() {
                                bridge.take_process_info(decoded);
                                bridge.proc_info_asked.store(false, Ordering::Release);
                            }
                        }
                        None => {}
                    }
                    continue;
                }
                shared.handle_unsolicited(decoded);
            }
            if shared.generation.load(Ordering::Acquire) != generation {
                return;
            }
            shared.link.store(DOWN, Ordering::Release);
            shared.pending.lock().clear();
            shared.lost();
        });

        if let Err(err) = self.hello() {
            // Ends the command too: the reader thread would keep it and this connection.
            let failed = self.proc.lock().take();
            let said = failed.and_then(|proc| proc.process.lock().error_output());
            if err.kind() == io::ErrorKind::BrokenPipe && command[0] == "tcp" {
                let why = "the host closed the connection at once";
                return Err(io::Error::new(io::ErrorKind::ConnectionRefused, why));
            }
            return Err(match said {
                Some(said) => io::Error::new(err.kind(), format!("{said} ({err})")),
                None => err,
            });
        }

        let mut sub = Enc::new();
        sub.u32(EVENT_ALL);
        let _ = self.call(9, &sub.0);
        Ok(())
    }

    /// Gives `bridges` the report that their session keeps now: the user can have seen a
    /// result on another device while there was no connection. Call it after the subscription
    /// to the events, so that no change is lost between the two.
    fn read_statuses(self: &Arc<Self>, bridges: &[Arc<SessionBridge>]) {
        if !bridges.iter().any(|bridge| bridge.is_live()) {
            return;
        }
        let Ok(list) = self.sessions() else {
            return;
        };
        for summary in list {
            let Some(bridge) = bridges.iter().find(|bridge| bridge.id == summary.id) else {
                continue;
            };
            let mut st = bridge.state.lock();
            // Newer output can have a newer report.
            if st.offset <= summary.offset {
                st.chunks
                    .push_back(StreamItem::Status(summary.status, summary.status_unix_ms));
                bridge.cv.notify_all();
            }
        }
    }

    fn hello(self: &Arc<Self>) -> io::Result<()> {
        let mut e = Enc::new();
        e.u16(PROTOCOL_MAJOR);
        e.u16(PROTOCOL_MINOR);
        match self.call(1, &e.0)? {
            Reply::Hello { major, minor } if major == PROTOCOL_MAJOR => {
                self.server_minor.store(minor, Ordering::Relaxed);
                Ok(())
            }
            Reply::Hello { major, minor } => Err(io::Error::other(format!(
                "tyttyy protocol mismatch: server {major}.{minor}, client {PROTOCOL_MAJOR}.{PROTOCOL_MINOR}"
            ))),
            Reply::Failed(msg) => Err(io::Error::other(msg)),
            _ => Err(io::Error::other("unexpected hello reply from tyttyy")),
        }
    }

    /// The host has no such session: its program ended while there was no connection. The
    /// pane stays, because its place in the window can matter more than its contents.
    fn session_is_gone(bridge: &SessionBridge, reason: &str) {
        log::info!("tyttyy session {}/{}: {reason}", bridge.host, bridge.id);
        bridge.detached.store(true, Ordering::Relaxed);
        bridge.note(&format!("This session on {} has ended", bridge.host));
    }

    /// Re-run the transport command and re-attach all live sessions using their last
    /// `offset` and persistent `client_key`, replaying unacked inputs (`seq > last_input_ack`).
    pub fn reconnect(self: &Arc<Self>) -> io::Result<()> {
        self.start_transport()?;
        let bridges: Vec<Arc<SessionBridge>> = {
            // `attach_later` adds a session under this lock, or sees that the link is up.
            let mut sessions = self.sessions.lock();
            if !self.link_up() {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "tyttyy transport closed",
                ));
            }
            sessions.retain(|_, w| w.strong_count() > 0);
            sessions.values().filter_map(Weak::upgrade).collect()
        };
        for bridge in &bridges {
            if !bridge.is_live() {
                continue;
            }
            bridge.proc_info_asked.store(false, Ordering::Release);
            let (from_offset, role, push_size) = {
                let st = bridge.state.lock();
                (st.offset, st.role, st.push_size)
            };
            let mut e = Enc::new();
            e.str(&bridge.id);
            e.u8(role.to_u8());
            e.u64(from_offset);
            e.bool(role == Role::Writer);
            e.bool(true);
            e.str(&self.client_key);
            let reply = self.call(4, &e.0);
            if let Ok(Reply::Failed(reason)) = &reply {
                Self::session_is_gone(bridge, reason);
            }
            if let Ok(Reply::Attached {
                offset,
                snapshot,
                replay,
                echo_enabled,
                last_input_ack,
                role: eff_role,
                child_pid,
                size: server_size,
                ..
            }) = reply
            {
                if child_pid != 0 {
                    bridge.child_pid.store(child_pid, Ordering::Relaxed);
                }
                let to_replay: Vec<UnackedInput> = {
                    let mut st = bridge.state.lock();
                    st.role = eff_role;
                    st.echo_enabled = echo_enabled;
                    let ack = st.last_input_ack.max(last_input_ack);
                    st.last_input_ack = ack;
                    bridge
                        .next_seq
                        .fetch_max(ack.saturating_add(1), Ordering::Relaxed);
                    st.offset = offset;
                    let has_replay =
                        snapshot.as_ref().is_some_and(|s| !s.is_empty()) || !replay.is_empty();
                    let server_sized = server_size.cols > 0 && server_size.rows > 0;
                    if has_replay && server_sized {
                        // Parse the snapshot at the server's grid size before reflowing.
                        st.chunks.push_back(StreamItem::Resize(server_size));
                    }
                    if let Some(snap) = snapshot
                        && !snap.is_empty()
                    {
                        st.chunks.push_back(StreamItem::Data(snap));
                    }
                    if !replay.is_empty() {
                        st.chunks.push_back(StreamItem::Data(replay));
                    }
                    if eff_role == Role::Writer
                        && let Some(size) = push_size
                        && size.cols > 0
                        && size.rows > 0
                        && server_size != size
                    {
                        st.chunks.push_back(StreamItem::Resize(size));
                    }
                    st.unacked_inputs.retain(|input| input.seq > ack);
                    let replay_inputs = st.unacked_inputs.iter().cloned().collect();
                    st.server_size = server_size;
                    st.size = push_size.unwrap_or(server_size);
                    bridge.cv.notify_all();
                    replay_inputs
                };
                for input in to_replay {
                    let _ = self.send_input(&bridge.id, input.seq, input.source, &input.data);
                }
                if eff_role == Role::Writer
                    && let Some(size) = push_size
                    && size.cols > 0
                    && size.rows > 0
                    && server_size != size
                {
                    let seq = bridge.next_seq.fetch_add(1, Ordering::Relaxed);
                    let mut r = Enc::new();
                    r.str(&bridge.id);
                    r.u64(seq);
                    r.size(size);
                    let _ = self.send_raw(7, 0, &r.0);
                }
            }
        }
        self.read_statuses(&bridges);
        // What started while there was no connection.
        self.find_sessions();
        Ok(())
    }

    fn reply_session(msg: &Reply) -> Option<&str> {
        match msg {
            Reply::Output { session, .. }
            | Reply::EchoAck { session, .. }
            | Reply::Resync { session, .. }
            | Reply::StatusChanged { session, .. }
            | Reply::Exited { session, .. } => Some(session.as_str()),
            _ => None,
        }
    }

    fn apply_unsolicited(self: &Arc<Self>, b: &Arc<SessionBridge>, msg: Reply) {
        match msg {
            Reply::Output {
                session,
                offset,
                input_ack,
                echo_enabled,
                data,
            } => {
                let mut st = b.state.lock();
                st.offset = st.offset.max(offset);
                st.echo_enabled = echo_enabled;
                if input_ack > st.last_input_ack {
                    st.last_input_ack = input_ack;
                    st.unacked_inputs.retain(|input| input.seq > input_ack);
                }
                if !data.is_empty() {
                    st.chunks.push_back(StreamItem::Data(data));
                }
                b.cv.notify_all();
                // A failed send looks at the state of each session.
                drop(st);
                let _ = self.send_ack(&session, offset);
            }
            Reply::EchoAck {
                input_ack,
                echo_enabled,
                ..
            } => {
                let mut st = b.state.lock();
                st.echo_enabled = echo_enabled;
                if input_ack > st.last_input_ack {
                    st.last_input_ack = input_ack;
                    st.unacked_inputs.retain(|input| input.seq > input_ack);
                }
            }
            Reply::Resync {
                session,
                offset,
                snapshot,
                echo_enabled,
                size,
            } => {
                let mut st = b.state.lock();
                st.offset = offset;
                st.echo_enabled = echo_enabled;
                st.server_size = size;
                st.size = size;
                if size.cols > 0 && size.rows > 0 {
                    st.chunks.push_back(StreamItem::Resize(size));
                }
                if !snapshot.is_empty() {
                    st.chunks.push_back(StreamItem::Data(snapshot));
                }
                b.cv.notify_all();
                // A failed send looks at the state of each session.
                drop(st);
                let _ = self.send_ack(&session, offset);
            }
            Reply::StatusChanged {
                status,
                status_unix_ms,
                ..
            } => {
                // In the order of the output, which can have a newer report.
                let mut st = b.state.lock();
                st.chunks
                    .push_back(StreamItem::Status(status, status_unix_ms));
                b.cv.notify_all();
            }
            Reply::Exited { status, .. } => {
                let mut st = b.state.lock();
                st.exit_status = Some(status);
                st.eof = true;
                let _ = b.exit_once.set(status);
                b.cv.notify_all();
            }
            _ => {}
        }
    }

    fn handle_unsolicited(self: &Arc<Self>, msg: Reply) {
        let msg = match msg {
            Reply::Created(session) => return self.found_sessions(vec![*session]),
            Reply::Stream(id, event) => return self.stream_event(id, event),
            Reply::Ping => {
                let _ = self.send_raw(streams::PONG, 0, &[]);
                return;
            }
            msg => msg,
        };
        let Some(session) = Self::reply_session(&msg) else {
            return;
        };
        let bridge = {
            let mut sessions = self.sessions.lock();
            if let Some(b) = sessions.get(session).and_then(Weak::upgrade) {
                Some(b)
            } else {
                sessions.retain(|_, w| w.strong_count() > 0);
                if self.attaching.load(Ordering::Acquire) > 0 {
                    let mut early = self.early_unsolicited.lock();
                    if early.len() < 256 {
                        early.push(msg);
                    }
                }
                return;
            }
        };
        if let Some(b) = bridge {
            self.apply_unsolicited(&b, msg);
        }
    }

    fn send_raw(self: &Arc<Self>, tag: u8, req_id: u64, body: &[u8]) -> io::Result<()> {
        let proc =
            self.proc.lock().clone().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "tyttyy not connected")
            })?;
        let mut guard = proc.writer.lock();
        let Some(w) = guard.as_mut() else {
            drop(guard);
            self.lost();
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "tyttyy transport closed",
            ));
        };
        let sent = write_frame(w, tag, req_id, body);
        drop(guard);
        if sent.is_err() {
            self.lost();
        }
        sent
    }

    /// The transport ended or does not answer. Panes that need the host get it back.
    fn lost(self: &Arc<Self>) {
        self.link.store(DOWN, Ordering::Release);
        self.end_streams();
        let live = || {
            let bridges: Vec<Arc<SessionBridge>> = {
                let mut sessions = self.sessions.lock();
                sessions.retain(|_, w| w.strong_count() > 0);
                sessions.values().filter_map(Weak::upgrade).collect()
            };
            bridges.iter().any(|b| b.is_live())
        };
        self.tell_link();
        if self.reconnects() && (self.always.load(Ordering::Acquire) || live()) {
            self.keep_connected();
        }
    }

    /// Whether the host answers now. A network can be gone long before ssh knows it, so a
    /// silent host counts as lost and gets a new connection.
    pub fn answers_within(self: &Arc<Self>, limit: Duration) -> bool {
        match self.call_within(3, &[], limit) {
            Ok(_) => true,
            Err(err) => {
                log::info!("tyttyy host {}: {err}", self.host);
                self.lost();
                false
            }
        }
    }

    fn call(self: &Arc<Self>, tag: u8, body: &[u8]) -> io::Result<Reply> {
        self.call_within(tag, body, Duration::from_secs(10))
    }

    fn call_within(self: &Arc<Self>, tag: u8, body: &[u8], limit: Duration) -> io::Result<Reply> {
        let (tx, rx): (Sender<Reply>, Receiver<Reply>) = mpsc::channel();
        // Hello and the subscription are the handshake. All other requests fail at once
        // until it is complete: the UI thread must not wait for a host that does not answer.
        let needs = if matches!(tag, 1 | 9) { HANDSHAKE } else { UP };
        let req_id = self.request(tag, body, needs, Waiter::Call(tx))?;
        rx.recv_timeout(limit).map_err(|err| {
            self.pending.lock().remove(&req_id);
            match err {
                mpsc::RecvTimeoutError::Disconnected => {
                    io::Error::new(io::ErrorKind::BrokenPipe, "tyttyy transport closed")
                }
                mpsc::RecvTimeoutError::Timeout => {
                    io::Error::new(io::ErrorKind::TimedOut, "tyttyy request timed out")
                }
            }
        })
    }

    /// Sends a request without a wait for its reply: the network can be gone while the UI
    /// thread closes a pane.
    fn post(self: &Arc<Self>, tag: u8, body: &[u8]) {
        let _ = self.request(tag, body, UP, Waiter::ProcessInfo(Weak::new()));
    }

    /// Sends a request whose reply goes to `waiter`, when the link is at least `needs`.
    fn request(
        self: &Arc<Self>,
        tag: u8,
        body: &[u8],
        needs: u8,
        waiter: Waiter,
    ) -> io::Result<u64> {
        let req_id = self.next_req.fetch_add(1, Ordering::Relaxed);
        {
            let mut pending = self.pending.lock();
            if self.link.load(Ordering::Acquire) < needs {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "tyttyy transport closed",
                ));
            }
            pending.insert(req_id, waiter);
        }
        if let Err(err) = self.send_raw(tag, req_id, body) {
            self.pending.lock().remove(&req_id);
            return Err(err);
        }
        Ok(req_id)
    }

    fn refresh_summaries_if_stale(self: &Arc<Self>) {
        if !self.is_connected() {
            return;
        }
        {
            let mut last = self.last_summary_refresh.lock();
            if last.is_some_and(|at| at.elapsed() < SUMMARY_REFRESH_TTL) {
                return;
            }
            *last = Some(Instant::now());
        }
        let Ok(list) = self.sessions() else {
            return;
        };
        let updates: Vec<(Arc<SessionBridge>, Option<String>, Option<String>)> = {
            let mut sessions = self.sessions.lock();
            sessions.retain(|_, w| w.strong_count() > 0);
            list.into_iter()
                .filter_map(|summary| {
                    let bridge = sessions.get(&summary.id).and_then(Weak::upgrade)?;
                    Some((bridge, summary.foreground_process, summary.cwd))
                })
                .collect()
        };
        for (bridge, foreground, cwd) in updates {
            let mut st = bridge.state.lock();
            st.foreground = foreground;
            st.cwd = cwd;
        }
    }

    /// The report that `session` keeps and its time, when its output is at `offset` or later; the outer
    /// `None` when the host does not tell. One list of the sessions serves all panes of a
    /// launch, except those whose program wrote something after it.
    fn kept_status(self: &Arc<Self>, session: &str, offset: u64) -> Option<KeptStatus> {
        let mut kept = self.kept_statuses.lock();
        if kept.get(session).is_none_or(|(at, _)| *at < offset) {
            let list = self.sessions().ok()?;
            *kept = (list.into_iter())
                .map(|s| (s.id, (s.offset, (s.status, s.status_unix_ms))))
                .collect();
        }
        // Not twice: a report of a client does not change the offset.
        kept.remove(session).map(|(_, status)| status)
    }

    fn send_ack(self: &Arc<Self>, session: &str, offset: u64) -> io::Result<()> {
        let mut e = Enc::new();
        e.str(session);
        e.u64(offset);
        self.send_raw(8, 0, &e.0)
    }

    fn send_input(
        self: &Arc<Self>,
        session: &str,
        seq: u64,
        source: InputSource,
        data: &[u8],
    ) -> io::Result<()> {
        let answers = self.server_minor.load(Ordering::Relaxed) >= ANSWER_MINOR;
        let tag = match source {
            InputSource::Terminal if answers => 18,
            _ => 6,
        };
        let mut e = Enc::new();
        e.str(session);
        e.u64(seq);
        e.bytes(data);
        self.send_raw(tag, 0, &e.0)
    }

    pub fn sessions(self: &Arc<Self>) -> io::Result<Vec<SessionSummary>> {
        match self.call(3, &[])? {
            Reply::Sessions(list) => Ok(list),
            Reply::Failed(msg) => Err(io::Error::other(msg)),
            _ => Err(io::Error::other("unexpected sessions reply")),
        }
    }

    /// Spawn a new session on this host and attach to it as writer. The error has
    /// [`NotStarted`] in it when the host answered that the program does not start.
    pub fn spawn_and_attach(
        self: &Arc<Self>,
        name: Option<&str>,
        command: &[String],
        cwd: Option<&str>,
        env: &[(String, String)],
        size: PtySize,
        tags: &[(String, String)],
    ) -> io::Result<(String, Pty)> {
        let mut e = Enc::new();
        e.opt_str(name);
        e.str_vec(command);
        e.opt_str(cwd);
        e.kv_vec(env);
        e.size(size);
        e.kv_vec(tags);
        let summary = match self.call(2, &e.0)? {
            Reply::Spawned(s) => s,
            Reply::Failed(msg) => return Err(io::Error::other(NotStarted(msg))),
            _ => return Err(io::Error::other("unexpected spawned reply")),
        };
        let pty = self.attach(&summary.id, Role::Writer, 0, false, false)?;
        let bridge = self
            .sessions
            .lock()
            .get(&summary.id)
            .and_then(Weak::upgrade);
        if let Some(bridge) = bridge {
            let mut st = bridge.state.lock();
            st.foreground = summary.foreground_process;
            st.cwd = summary.cwd;
        }
        Ok((summary.id, pty))
    }

    /// Attach to an existing session on this host.
    pub fn attach(
        self: &Arc<Self>,
        session_id: &str,
        role: Role,
        from_offset: u64,
        force_writer: bool,
        want_snapshot: bool,
    ) -> io::Result<Pty> {
        if self.reconnects()
            && !self.is_connected()
            && let Some(pty) = self.attach_later(session_id, role)
        {
            return Ok(pty);
        }
        let mut e = Enc::new();
        e.str(session_id);
        e.u8(role.to_u8());
        e.u64(from_offset);
        e.bool(force_writer);
        e.bool(want_snapshot);
        e.str(&self.client_key);

        self.attaching.fetch_add(1, Ordering::AcqRel);
        let _attach_guard = AttachGuard(self);

        let (id, eff_role, offset, snapshot, replay, echo_enabled, size, last_input_ack, child_pid) =
            match self.call(4, &e.0)? {
                Reply::Attached {
                    session,
                    role,
                    offset,
                    snapshot,
                    replay,
                    echo_enabled,
                    size,
                    last_input_ack,
                    child_pid,
                } => (
                    session,
                    role,
                    offset,
                    snapshot,
                    replay,
                    echo_enabled,
                    size,
                    last_input_ack,
                    child_pid,
                ),
                // The same as when the answer comes after a reconnect.
                Reply::Failed(msg)
                    if self.reconnects() && self.keeps_ended.load(Ordering::Acquire) =>
                {
                    let bridge = self.empty_bridge(session_id, role);
                    Self::session_is_gone(&bridge, &msg);
                    return Ok(Self::pty(bridge));
                }
                Reply::Failed(msg) => return Err(io::Error::other(msg)),
                _ => return Err(io::Error::other("unexpected attach reply")),
            };

        let initial_replay_bytes =
            snapshot.as_ref().map_or(0, Vec::len) as u64 + replay.len() as u64;
        let mut initial_replay = VecDeque::new();
        if let Some(snap) = snapshot
            && !snap.is_empty()
        {
            initial_replay.push_back(snap);
        }
        if !replay.is_empty() {
            initial_replay.push_back(replay);
        }

        let bridge = Arc::new(SessionBridge {
            id: id.clone(),
            host: self.host.clone(),
            conn: self.clone(),
            child_pid: AtomicU32::new(child_pid),
            proc_info_unsupported: AtomicBool::new(false),
            next_seq: AtomicU64::new(last_input_ack.saturating_add(1)),
            state: Mutex::new(SessionStreamState {
                initial_replay,
                chunks: VecDeque::new(),
                eof: false,
                offset,
                echo_enabled,
                last_input_ack,
                role: eff_role,
                unacked_inputs: VecDeque::new(),
                written_bytes: 0,
                exit_status: None,
                foreground: None,
                foreground_pid: 0,
                foreground_names: Vec::new(),
                cwd: None,
                size,
                server_size: size,
                push_size: None,
                last_proc_refresh: None,
            }),
            cv: Condvar::new(),
            exit_once: OnceLock::new(),
            detached: AtomicBool::new(false),
            initial_replay_bytes,
            proc_info_asked: AtomicBool::new(false),
        });
        let mut buffered = Vec::new();
        {
            let mut sessions = self.sessions.lock();
            sessions.insert(id.clone(), Arc::downgrade(&bridge));
            let mut early = self.early_unsolicited.lock();
            let mut i = 0;
            while i < early.len() {
                if Self::reply_session(&early[i]) == Some(id.as_str()) {
                    buffered.push(early.remove(i));
                } else {
                    i += 1;
                }
            }
        }
        for msg in buffered {
            if let Reply::Output {
                offset: msg_off, ..
            } = &msg
                && *msg_off <= offset
            {
                continue;
            }
            self.apply_unsolicited(&bridge, msg);
        }

        Ok(Self::pty(bridge))
    }

    /// The terminal of a session while there is no connection: [`Self::reconnect`] attaches
    /// it. `None` when the connection came up in between.
    fn attach_later(self: &Arc<Self>, session_id: &str, role: Role) -> Option<Pty> {
        let bridge = self.empty_bridge(session_id, role);
        {
            let mut sessions = self.sessions.lock();
            if self.is_connected() {
                return None;
            }
            sessions.insert(session_id.to_owned(), Arc::downgrade(&bridge));
        }
        bridge.note(&format!("Connecting to {}", self.host));
        if let Some(why) = self.last_error() {
            bridge.note(&format!("{}: {why}", self.host));
        }
        self.keep_connected();
        Some(Self::pty(bridge))
    }

    fn empty_bridge(self: &Arc<Self>, session_id: &str, role: Role) -> Arc<SessionBridge> {
        Arc::new(SessionBridge {
            id: session_id.to_owned(),
            host: self.host.clone(),
            conn: self.clone(),
            child_pid: AtomicU32::new(0),
            proc_info_unsupported: AtomicBool::new(false),
            next_seq: AtomicU64::new(1),
            state: Mutex::new(SessionStreamState {
                initial_replay: VecDeque::new(),
                chunks: VecDeque::new(),
                eof: false,
                offset: 0,
                echo_enabled: false,
                last_input_ack: 0,
                role,
                unacked_inputs: VecDeque::new(),
                written_bytes: 0,
                exit_status: None,
                foreground: None,
                foreground_pid: 0,
                foreground_names: Vec::new(),
                cwd: None,
                size: PtySize::default(),
                server_size: PtySize::default(),
                push_size: None,
                last_proc_refresh: None,
            }),
            cv: Condvar::new(),
            exit_once: OnceLock::new(),
            detached: AtomicBool::new(false),
            initial_replay_bytes: 0,
            proc_info_asked: AtomicBool::new(false),
        })
    }

    fn pty(bridge: Arc<SessionBridge>) -> Pty {
        Pty {
            reader: PtyReader::tyttyy(TyttyyReader {
                bridge: bridge.clone(),
                current: Vec::new(),
                pos: 0,
            }),
            writer: PtyWriter::tyttyy(TyttyyWriter {
                bridge: bridge.clone(),
            }),
            master: PtyMaster(crate::MasterImpl::Tyttyy(TyttyyMaster {
                bridge: bridge.clone(),
            })),
            child: crate::Child(crate::ChildImpl::Tyttyy(TyttyyChild { bridge })),
        }
    }

    pub fn kill(self: &Arc<Self>, session_id: &str, signal: i32) -> io::Result<()> {
        let mut e = Enc::new();
        e.str(session_id);
        e.i32(signal);
        match self.call(12, &e.0)? {
            Reply::Ok => Ok(()),
            Reply::Failed(msg) => Err(io::Error::other(msg)),
            _ => Ok(()),
        }
    }

    pub fn forget(self: &Arc<Self>, session_id: &str) -> io::Result<()> {
        let mut e = Enc::new();
        e.str(session_id);
        match self.call(13, &e.0)? {
            Reply::Ok => Ok(()),
            Reply::Failed(msg) => Err(io::Error::other(msg)),
            _ => Ok(()),
        }
    }
}

pub(crate) struct TyttyyReader {
    bridge: Arc<SessionBridge>,
    current: Vec<u8>,
    pos: usize,
}

impl TyttyyReader {
    pub(crate) fn read_or_resize(&mut self, buf: &mut [u8]) -> io::Result<crate::ReadEvent> {
        if self.pos < self.current.len() {
            let n = (self.current.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.current[self.pos..self.pos + n]);
            self.pos += n;
            if self.pos >= self.current.len() {
                self.current = Vec::new();
                self.pos = 0;
            }
            return Ok(crate::ReadEvent::Data(n));
        }
        if !self.current.is_empty() {
            self.current = Vec::new();
            self.pos = 0;
        }
        let mut st = self.bridge.state.lock();
        loop {
            let item = st
                .initial_replay
                .pop_front()
                .map(StreamItem::Data)
                .or_else(|| st.chunks.pop_front());
            match item {
                Some(StreamItem::Resize(size)) => return Ok(crate::ReadEvent::Resize(size)),
                Some(StreamItem::Status(status, time)) => {
                    return Ok(crate::ReadEvent::Status(status, time));
                }
                Some(StreamItem::Data(chunk)) => {
                    drop(st);
                    let n = chunk.len().min(buf.len());
                    buf[..n].copy_from_slice(&chunk[..n]);
                    if n < chunk.len() {
                        self.current = chunk;
                        self.pos = n;
                    }
                    return Ok(crate::ReadEvent::Data(n));
                }
                None if st.eof => return Ok(crate::ReadEvent::Eof),
                None => self.bridge.cv.wait(&mut st),
            }
        }
    }
}

impl Read for TyttyyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.read_or_resize(buf)? {
                crate::ReadEvent::Data(n) => return Ok(n),
                crate::ReadEvent::Resize(_) | crate::ReadEvent::Status(..) => continue,
                crate::ReadEvent::Eof => return Ok(0),
            }
        }
    }
}

pub(crate) struct TyttyyWriter {
    bridge: Arc<SessionBridge>,
}

impl TyttyyWriter {
    pub(crate) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            bridge: self.bridge.clone(),
        })
    }

    pub(crate) fn send(&self, buf: &[u8], source: InputSource) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let seq = self.bridge.next_seq.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.bridge.state.lock();
            st.written_bytes += buf.len() as u64;
            if st.role != Role::Writer {
                return Ok(buf.len());
            }
            st.unacked_inputs.push_back(UnackedInput {
                seq,
                source,
                data: buf.to_vec(),
            });
            if st.unacked_inputs.len() > 512 {
                st.unacked_inputs.pop_front();
            }
        }
        match self
            .bridge
            .conn
            .send_input(&self.bridge.id, seq, source, buf)
        {
            // `reconnect` sends it again: an error here would end the writer of the pane.
            Err(err) if !self.bridge.conn.reconnects() => Err(err),
            _ => Ok(buf.len()),
        }
    }
}

pub(crate) struct TyttyyMaster {
    bridge: Arc<SessionBridge>,
}

impl TyttyyMaster {
    pub(crate) fn connection(&self) -> (Arc<TyttyyConnection>, String) {
        (self.bridge.conn.clone(), self.bridge.id.clone())
    }

    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        let seq = self.bridge.next_seq.fetch_add(1, Ordering::Relaxed);
        let mut st = self.bridge.state.lock();
        st.size = size;
        st.push_size = Some(size);
        if st.role == Role::Writer {
            st.server_size = size;
        }
        drop(st);
        let mut e = Enc::new();
        e.str(&self.bridge.id);
        e.u64(seq);
        e.size(size);
        self.bridge.conn.send_raw(7, 0, &e.0)
    }

    pub(crate) fn clear_size(&self) {
        let mut st = self.bridge.state.lock();
        st.push_size = None;
        if st.server_size.cols > 0 && st.server_size.rows > 0 {
            st.size = st.server_size;
        }
    }

    pub(crate) fn initial_replay_bytes(&self) -> u64 {
        self.bridge.initial_replay_bytes
    }

    pub(crate) fn size(&self) -> PtySize {
        self.bridge.state.lock().size
    }

    pub(crate) fn take_initial_replay(&self) -> Vec<Vec<u8>> {
        self.bridge.state.lock().initial_replay.drain(..).collect()
    }

    #[cfg(unix)]
    pub(crate) fn is_local(&self) -> bool {
        self.bridge.host == "local"
    }

    fn refresh_process_info_if_stale(&self) {
        if !self.bridge.conn.is_connected() {
            return;
        }
        if !self.bridge.conn.supports_process_info()
            || self.bridge.proc_info_unsupported.load(Ordering::Relaxed)
        {
            self.bridge.conn.refresh_summaries_if_stale();
            return;
        }
        {
            let mut st = self.bridge.state.lock();
            if st
                .last_proc_refresh
                .is_some_and(|at| at.elapsed() < PROC_INFO_TTL)
            {
                return;
            }
            st.last_proc_refresh = Some(Instant::now());
        }
        let mut e = Enc::new();
        e.str(&self.bridge.id);
        if self.bridge.conn.reconnects() {
            // Without a wait: this is the UI thread, and the network can be gone.
            if !self.bridge.proc_info_asked.swap(true, Ordering::AcqRel) {
                let waiter = Waiter::ProcessInfo(Arc::downgrade(&self.bridge));
                if self.bridge.conn.request(15, &e.0, UP, waiter).is_err() {
                    self.bridge.proc_info_asked.store(false, Ordering::Release);
                }
            }
            return;
        }
        if let Ok(reply) = self.bridge.conn.call(15, &e.0) {
            self.bridge.take_process_info(reply);
            if self.bridge.proc_info_unsupported.load(Ordering::Relaxed) {
                self.bridge.conn.refresh_summaries_if_stale();
            }
        }
    }

    pub(crate) fn foreground_process(&self) -> Option<ProcessInfo> {
        self.refresh_process_info_if_stale();
        let st = self.bridge.state.lock();
        st.foreground.as_ref().map(|name| ProcessInfo {
            pid: st.foreground_pid,
            name: name.clone(),
        })
    }

    pub(crate) fn foreground_command_names(&self) -> Option<Vec<String>> {
        self.refresh_process_info_if_stale();
        let st = self.bridge.state.lock();
        if !st.foreground_names.is_empty() {
            Some(st.foreground_names.clone())
        } else {
            st.foreground.as_ref().map(|name| vec![name.clone()])
        }
    }

    pub(crate) fn process_cwd(&self) -> Option<PathBuf> {
        self.refresh_process_info_if_stale();
        let st = self.bridge.state.lock();
        st.cwd.as_deref().map(PathBuf::from)
    }

    /// See [`TyttyyConnection::kept_status`].
    pub(crate) fn kept_status(&self) -> Option<KeptStatus> {
        let offset = self.bridge.state.lock().offset;
        self.bridge.conn.kept_status(&self.bridge.id, offset)
    }

    /// Replace the report that the session keeps. No wait for the reply: this is the UI
    /// thread.
    pub(crate) fn report_status(&self, report: &StatusReport) {
        let mut e = Enc::new();
        e.str(&self.bridge.id);
        e.opt_str(report.id.as_deref());
        e.u8(report.state);
        e.opt_u8(report.kind);
        e.opt_u8(report.progress);
        e.opt_str(report.app.as_deref());
        e.opt_str(report.title.as_deref());
        e.opt_str(report.msg.as_deref());
        self.bridge.conn.post(10, &e.0);
    }

    pub(crate) fn echo_state(&self) -> EchoState {
        let st = self.bridge.state.lock();
        EchoState {
            echo_enabled: st.echo_enabled,
            last_input_ack: st.last_input_ack,
            role: st.role,
            acked_bytes: {
                let waits = st
                    .unacked_inputs
                    .iter()
                    .map(|input| input.data.len() as u64);
                st.written_bytes.saturating_sub(waits.sum())
            },
            is_remote: self.bridge.conn.reconnects(),
        }
    }

    pub(crate) fn session_id(&self) -> String {
        self.bridge.id.clone()
    }

    pub(crate) fn host(&self) -> String {
        self.bridge.host.clone()
    }

    pub(crate) fn takeover_writer(&self) -> io::Result<()> {
        let from_offset = self.bridge.state.lock().offset;
        let mut e = Enc::new();
        e.str(&self.bridge.id);
        e.u8(Role::Writer.to_u8());
        e.u64(from_offset);
        e.bool(true); // force_writer
        e.bool(false); // want_snapshot
        e.str(&self.bridge.conn.client_key);
        match self.bridge.conn.call(4, &e.0)? {
            Reply::Attached {
                role,
                offset,
                last_input_ack,
                echo_enabled,
                ..
            } => {
                let mut st = self.bridge.state.lock();
                st.role = role;
                st.offset = st.offset.max(offset);
                st.last_input_ack = st.last_input_ack.max(last_input_ack);
                st.echo_enabled = echo_enabled;
                Ok(())
            }
            Reply::Failed(msg) => Err(io::Error::other(msg)),
            _ => Err(io::Error::other("unexpected takeover reply")),
        }
    }

    pub(crate) fn reconnect(&self) -> io::Result<()> {
        self.bridge.conn.reconnect()
    }
}

pub(crate) struct TyttyyChild {
    bridge: Arc<SessionBridge>,
}

impl TyttyyChild {
    pub(crate) fn pid(&self) -> u32 {
        self.bridge.child_pid.load(Ordering::Relaxed)
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        let mut st = self.bridge.state.lock();
        loop {
            if let Some(status) = st.exit_status {
                return Ok(status);
            }
            if st.eof {
                return Ok(ExitStatus {
                    code: Some(0),
                    signal: None,
                });
            }
            self.bridge.cv.wait(&mut st);
        }
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        self.bridge.exit_once.get().copied()
    }

    pub(crate) fn hangup(&self) -> io::Result<()> {
        if self.bridge.detached.load(Ordering::Relaxed) {
            return Ok(());
        }
        if self.bridge.conn.reconnects() {
            let mut e = Enc::new();
            e.str(&self.bridge.id);
            e.i32(SIGHUP);
            self.bridge.conn.post(12, &e.0);
        } else {
            let _ = self.bridge.conn.kill(&self.bridge.id, SIGHUP);
        }
        Ok(())
    }

    pub(crate) fn stop_reading(&self) {
        let mut st = self.bridge.state.lock();
        st.eof = true;
        self.bridge.cv.notify_all();
    }

    pub(crate) fn detach(&self) -> io::Result<()> {
        self.bridge.detached.store(true, Ordering::Relaxed);
        let mut e = Enc::new();
        e.str(&self.bridge.id);
        if self.bridge.conn.reconnects() {
            self.bridge.conn.post(5, &e.0);
        } else {
            let _ = self.bridge.conn.call(5, &e.0);
        }
        let mut sessions = self.bridge.conn.sessions.lock();
        if let Some(existing) = sessions.get(&self.bridge.id)
            && std::ptr::eq(existing.as_ptr(), Arc::as_ptr(&self.bridge))
        {
            sessions.remove(&self.bridge.id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Arc<TyttyyConnection> {
        TyttyyConnection::new("test".to_owned(), vec!["true".to_owned()]).unwrap()
    }

    #[test]
    fn stream_resize_preserves_fifo_order_and_resync_emits_resize_first() {
        let conn = test_conn();
        let bridge = conn.empty_bridge("sid-1", Role::Writer);
        let wide = PtySize {
            cols: 125,
            rows: 58,
            cell_width: 0,
            cell_height: 0,
        };
        let mut reader = TyttyyReader {
            bridge: bridge.clone(),
            current: Vec::new(),
            pos: 0,
        };

        {
            let mut st = bridge.state.lock();
            st.chunks.push_back(StreamItem::Data(b"before".to_vec()));
        }
        conn.apply_unsolicited(
            &bridge,
            Reply::Resync {
                session: "sid-1".to_owned(),
                offset: 10,
                snapshot: b"snap-125".to_vec(),
                echo_enabled: true,
                size: wide,
            },
        );
        bridge.state.lock().eof = true;

        let mut buf = [0u8; 64];
        assert_eq!(
            reader.read_or_resize(&mut buf).unwrap(),
            crate::ReadEvent::Data(6)
        );
        assert_eq!(&buf[..6], b"before");
        assert_eq!(
            reader.read_or_resize(&mut buf).unwrap(),
            crate::ReadEvent::Resize(wide)
        );
        assert_eq!(
            reader.read_or_resize(&mut buf).unwrap(),
            crate::ReadEvent::Data(8)
        );
        assert_eq!(&buf[..8], b"snap-125");
        assert_eq!(
            reader.read_or_resize(&mut buf).unwrap(),
            crate::ReadEvent::Eof
        );
    }

    /// A `StatusChanged` event comes between the output before it and the output after it.
    #[test]
    fn a_changed_status_keeps_its_place_in_the_output() {
        let conn = test_conn();
        let bridge = conn.empty_bridge("sid-1", Role::Writer);
        (conn.sessions.lock()).insert("sid-1".to_owned(), Arc::downgrade(&bridge));
        let output = |offset, data: &[u8]| Reply::Output {
            session: "sid-1".to_owned(),
            offset,
            input_ack: 0,
            echo_enabled: true,
            data: data.to_vec(),
        };
        let idle = StatusReport {
            id: None,
            state: 0,
            kind: None,
            progress: None,
            app: Some("claude".to_owned()),
            title: None,
            msg: None,
        };
        let mut event = Enc::new();
        event.u8(3);
        event.str("sid-1");
        event.u8(1);
        event.opt_str(None);
        event.u8(idle.state);
        event.opt_u8(None);
        event.opt_u8(None);
        event.opt_str(idle.app.as_deref());
        event.opt_str(None);
        event.opt_str(None);
        // Before 1.8 the message ends here.
        let old = decode_reply(103, &event.0).unwrap().unwrap();
        event.u64(7);

        conn.handle_unsolicited(output(1, b"a"));
        conn.handle_unsolicited(decode_reply(103, &event.0).unwrap().unwrap());
        conn.handle_unsolicited(output(2, b"b"));
        conn.handle_unsolicited(old);
        bridge.state.lock().eof = true;

        let mut reader = TyttyyReader {
            bridge,
            current: Vec::new(),
            pos: 0,
        };
        let mut buf = [0u8; 8];
        let mut next = || reader.read_or_resize(&mut buf).unwrap();
        assert_eq!(next(), crate::ReadEvent::Data(1));
        assert_eq!(next(), crate::ReadEvent::Status(Some(idle.clone()), 7));
        assert_eq!(next(), crate::ReadEvent::Data(1));
        assert_eq!(next(), crate::ReadEvent::Status(Some(idle), 0));
        assert_eq!(next(), crate::ReadEvent::Eof);
    }

    #[test]
    fn session_bridge_drops_without_cycle_and_preserves_reattached_entry() {
        let conn = test_conn();
        let conn_weak = Arc::downgrade(&conn);

        let first = conn.empty_bridge("sid-dup", Role::Writer);
        let first_weak = Arc::downgrade(&first);
        conn.sessions
            .lock()
            .insert("sid-dup".to_owned(), Arc::downgrade(&first));

        // Dropping the only strong ref removes the entry cleanly.
        drop(first);
        assert_eq!(first_weak.strong_count(), 0);
        assert!(!conn.sessions.lock().contains_key("sid-dup"));

        // Re-attaching under the same id must not be evicted when the old bridge drops.
        let old = conn.empty_bridge("sid-dup", Role::Writer);
        let newer = conn.empty_bridge("sid-dup", Role::Writer);
        conn.sessions
            .lock()
            .insert("sid-dup".to_owned(), Arc::downgrade(&newer));
        drop(old);
        assert!(
            conn.sessions
                .lock()
                .get("sid-dup")
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(&newer)))
        );

        drop(newer);
        assert!(conn.sessions.lock().is_empty());
        drop(conn);
        assert_eq!(conn_weak.strong_count(), 0);
    }
}
