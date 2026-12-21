//! Client for the standalone `tyttyy` daemon (local and remote over a transport command).
//!
//! Speaks `tyttyy` Client Protocol v1 over stdio (`tyttyy serve`, `ssh <host> tyttyy serve`,
//! or any configured transport command). Spawns the transport with `posix_spawn` on Unix
//! (ADR 0015), keeps zero async runtime (ADR 0019), supports reconnect with persistent
//! `client_key` + `seq` deduplication + output `offset`, and supports multi-attach
//! (`writer` / `viewer` roles).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use rustix::io::FdFlags;
use rustix::process::{Pid, Signal, WaitOptions};

use crate::{ExitStatus, ProcessInfo, Pty, PtyMaster, PtyReader, PtySize, PtyWriter};

pub const PROTOCOL_MAJOR: u16 = 1;
pub const PROTOCOL_MINOR: u16 = 2;
/// First minor version supporting live session migration (`adopt` / `handoff`).
pub const MIGRATE_MINOR: u16 = 1;
/// First minor version supporting `ProcessInfo` and `child_pid` on `Attached`.
pub const PROCESS_INFO_MINOR: u16 = 2;
const MAX_FRAME: usize = 64 << 20;

pub const EVENT_CREATED: u32 = 1 << 0;
pub const EVENT_EXITED: u32 = 1 << 1;
pub const EVENT_STATUS_CHANGED: u32 = 1 << 2;
pub const EVENT_ATTACHED_CHANGED: u32 = 1 << 3;
pub const EVENT_ALL: u32 =
    EVENT_CREATED | EVENT_EXITED | EVENT_STATUS_CHANGED | EVENT_ATTACHED_CHANGED;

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
    pub offset: u64,
    pub title: String,
    pub foreground_process: Option<String>,
    pub echo_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EchoState {
    pub echo_enabled: bool,
    pub last_input_ack: u64,
    pub role: Role,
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
    fn skip_status_report(&mut self) -> io::Result<()> {
        if self.u8()? == 0 {
            return Ok(());
        }
        let _ = self.opt_str()?; // id
        let _ = self.u8()?; // state
        let _ = self.opt_u8()?; // kind
        let _ = self.opt_u8()?; // progress
        let _ = self.opt_str()?; // app
        let _ = self.opt_str()?; // title
        let _ = self.opt_str()?; // msg
        Ok(())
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
        self.skip_status_report()?;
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

fn read_frame(r: &mut impl Read) -> io::Result<Option<(u8, u64, Vec<u8>)>> {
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
    let mut payload = vec![0u8; payload_len];
    r.read_exact(&mut payload)?;
    let tag = payload[0];
    let req_id = u64::from_le_bytes(payload[1..9].try_into().unwrap());
    Ok(Some((tag, req_id, payload[9..].to_vec())))
}

enum Reply {
    Hello {
        major: u16,
        minor: u16,
    },
    Ok,
    Failed(String),
    Spawned(SessionSummary),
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
    Exited {
        session: String,
        status: ExitStatus,
    },
    AttachedChanged,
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
        4 => Reply::Spawned(d.summary()?),
        5 => {
            let count = d.u32()? as usize;
            let mut items = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                items.push(d.summary()?);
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
            2 => Reply::Exited {
                session: d.str()?,
                status: d.exit_status()?,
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
    pid: Pid,
    writer: Mutex<Option<BufWriter<File>>>,
}

impl Drop for TransportProc {
    fn drop(&mut self) {
        // Close stdin first so `tyttyy serve` / bridge shuts down cleanly and sends UDP Close.
        drop(self.writer.lock().take());
        let deadline = std::time::Instant::now() + Duration::from_millis(150);
        while std::time::Instant::now() < deadline {
            if matches!(
                rustix::process::waitpid(Some(self.pid), WaitOptions::NOHANG),
                Ok(Some(_))
            ) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = rustix::process::kill_process(self.pid, Signal::TERM);
        let _ = rustix::process::waitpid(Some(self.pid), WaitOptions::NOHANG);
    }
}

const SUMMARY_REFRESH_TTL: Duration = Duration::from_millis(500);
const PROC_INFO_TTL: Duration = Duration::from_millis(250);

struct SessionStreamState {
    initial_replay: VecDeque<Vec<u8>>,
    chunks: VecDeque<Vec<u8>>,
    eof: bool,
    offset: u64,
    echo_enabled: bool,
    last_input_ack: u64,
    role: Role,
    unacked_inputs: VecDeque<(u64, Vec<u8>)>,
    exit_status: Option<ExitStatus>,
    foreground: Option<String>,
    foreground_pid: u32,
    foreground_names: Vec<String>,
    cwd: Option<String>,
    size: PtySize,
    last_proc_refresh: Option<Instant>,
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
}

/// Shared connection to one `tyttyy serve` instance (local or remote).
pub struct TyttyyConnection {
    host: String,
    transport: Vec<String>,
    client_key: String,
    next_req: AtomicU64,
    dead: AtomicBool,
    server_minor: AtomicU16,
    proc: Mutex<Option<Arc<TransportProc>>>,
    pending: Mutex<HashMap<u64, Sender<Reply>>>,
    sessions: Mutex<BTreeMap<String, Arc<SessionBridge>>>,
    attaching: AtomicU32,
    early_unsolicited: Mutex<Vec<Reply>>,
    last_summary_refresh: Mutex<Option<Instant>>,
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

fn make_client_key(host: &str) -> String {
    let pid = std::process::id();
    let n = CLIENT_KEY_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("pytty-{host}-{pid}-{n}")
}

impl TyttyyConnection {
    /// Launch `transport` (for example `["tyttyy", "serve"]` or `["ssh", host, "tyttyy", "serve"]`)
    /// and complete the `Hello` + `Subscribe` handshake.
    pub fn connect(host: impl Into<String>, transport: Vec<String>) -> io::Result<Arc<Self>> {
        let host = host.into();
        if transport.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty tyttyy transport command",
            ));
        }
        let client_key = make_client_key(&host);
        let conn = Arc::new(Self {
            host,
            transport,
            client_key,
            next_req: AtomicU64::new(1),
            dead: AtomicBool::new(false),
            server_minor: AtomicU16::new(0),
            proc: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(BTreeMap::new()),
            attaching: AtomicU32::new(0),
            early_unsolicited: Mutex::new(Vec::new()),
            last_summary_refresh: Mutex::new(None),
        });
        conn.start_transport()?;
        Ok(conn)
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn is_connected(&self) -> bool {
        !self.dead.load(Ordering::Acquire)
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

    fn start_transport(self: &Arc<Self>) -> io::Result<()> {
        let (pid, stdin_fd, stdout_fd) = spawn_transport(&self.transport)?;
        let proc = Arc::new(TransportProc {
            pid,
            writer: Mutex::new(Some(BufWriter::new(File::from(stdin_fd)))),
        });
        *self.proc.lock() = Some(proc);
        self.dead.store(false, Ordering::Relaxed);

        let shared = self.clone();
        thread::spawn(move || {
            let mut r = BufReader::new(File::from(stdout_fd));
            while let Ok(Some((tag, req_id, body))) = read_frame(&mut r) {
                let decoded = match decode_reply(tag, &body) {
                    Ok(Some(msg)) => msg,
                    Ok(None) => continue,
                    Err(_) => break,
                };
                if req_id != 0 {
                    if let Some(tx) = shared.pending.lock().remove(&req_id) {
                        let _ = tx.send(decoded);
                    }
                    continue;
                }
                shared.handle_unsolicited(decoded);
            }
            shared.dead.store(true, Ordering::Release);
            shared.pending.lock().clear();
        });

        let mut e = Enc::new();
        e.u16(PROTOCOL_MAJOR);
        e.u16(PROTOCOL_MINOR);
        match self.call(1, &e.0)? {
            Reply::Hello { major, minor } if major == PROTOCOL_MAJOR => {
                self.server_minor.store(minor, Ordering::Relaxed);
            }
            Reply::Hello { major, minor } => {
                return Err(io::Error::other(format!(
                    "tyttyy protocol mismatch: server {major}.{minor}, client {PROTOCOL_MAJOR}.{PROTOCOL_MINOR}"
                )));
            }
            Reply::Failed(msg) => return Err(io::Error::other(msg)),
            _ => return Err(io::Error::other("unexpected hello reply from tyttyy")),
        }

        let mut sub = Enc::new();
        sub.u32(EVENT_ALL);
        let _ = self.call(9, &sub.0);
        Ok(())
    }

    /// Re-run the transport command and re-attach all live sessions using their last
    /// `offset` and persistent `client_key`, replaying unacked inputs (`seq > last_input_ack`).
    pub fn reconnect(self: &Arc<Self>) -> io::Result<()> {
        self.start_transport()?;
        let bridges: Vec<Arc<SessionBridge>> = self.sessions.lock().values().cloned().collect();
        for bridge in bridges {
            if bridge.detached.load(Ordering::Relaxed) {
                continue;
            }
            let (from_offset, role, size) = {
                let st = bridge.state.lock();
                (st.offset, st.role, st.size)
            };
            let mut e = Enc::new();
            e.str(&bridge.id);
            e.u8(role.to_u8());
            e.u64(from_offset);
            e.bool(role == Role::Writer);
            e.bool(true);
            e.str(&self.client_key);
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
            }) = self.call(4, &e.0)
            {
                if child_pid != 0 {
                    bridge.child_pid.store(child_pid, Ordering::Relaxed);
                }
                let to_replay: Vec<(u64, Vec<u8>)> = {
                    let mut st = bridge.state.lock();
                    st.role = eff_role;
                    st.echo_enabled = echo_enabled;
                    let ack = st.last_input_ack.max(last_input_ack);
                    st.last_input_ack = ack;
                    bridge
                        .next_seq
                        .fetch_max(ack.saturating_add(1), Ordering::Relaxed);
                    st.offset = offset;
                    if let Some(snap) = snapshot {
                        st.chunks.push_back(snap);
                    }
                    if !replay.is_empty() {
                        st.chunks.push_back(replay);
                    }
                    st.unacked_inputs.retain(|(seq, _)| *seq > ack);
                    let replay_inputs = st.unacked_inputs.iter().cloned().collect();
                    st.size = size;
                    bridge.cv.notify_all();
                    replay_inputs
                };
                for (seq, data) in to_replay {
                    let _ = self.send_input(&bridge.id, seq, &data);
                }
                if eff_role == Role::Writer && size.cols > 0 && size.rows > 0 && server_size != size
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
        Ok(())
    }

    fn reply_session(msg: &Reply) -> Option<&str> {
        match msg {
            Reply::Output { session, .. }
            | Reply::EchoAck { session, .. }
            | Reply::Resync { session, .. }
            | Reply::Exited { session, .. } => Some(session.as_str()),
            _ => None,
        }
    }

    fn apply_unsolicited(&self, b: &Arc<SessionBridge>, msg: Reply) {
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
                    st.unacked_inputs.retain(|(s, _)| *s > input_ack);
                }
                if !data.is_empty() {
                    st.chunks.push_back(data);
                }
                b.cv.notify_all();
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
                    st.unacked_inputs.retain(|(s, _)| *s > input_ack);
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
                st.size = size;
                st.chunks.push_back(snapshot);
                b.cv.notify_all();
                let _ = self.send_ack(&session, offset);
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

    fn handle_unsolicited(&self, msg: Reply) {
        let Some(session) = Self::reply_session(&msg) else {
            return;
        };
        let bridge = {
            let sessions = self.sessions.lock();
            if let Some(b) = sessions.get(session).cloned() {
                Some(b)
            } else {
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

    fn send_raw(&self, tag: u8, req_id: u64, body: &[u8]) -> io::Result<()> {
        let proc =
            self.proc.lock().clone().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "tyttyy not connected")
            })?;
        let mut guard = proc.writer.lock();
        let Some(w) = guard.as_mut() else {
            self.dead.store(true, Ordering::Relaxed);
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "tyttyy transport closed",
            ));
        };
        if let Err(err) = write_frame(w, tag, req_id, body) {
            self.dead.store(true, Ordering::Relaxed);
            return Err(err);
        }
        Ok(())
    }

    fn call(&self, tag: u8, body: &[u8]) -> io::Result<Reply> {
        let req_id = self.next_req.fetch_add(1, Ordering::Relaxed);
        let (tx, rx): (Sender<Reply>, Receiver<Reply>) = mpsc::channel();
        {
            let mut pending = self.pending.lock();
            if self.dead.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "tyttyy transport closed",
                ));
            }
            pending.insert(req_id, tx);
        }
        if let Err(err) = self.send_raw(tag, req_id, body) {
            self.pending.lock().remove(&req_id);
            return Err(err);
        }
        rx.recv_timeout(Duration::from_secs(10)).map_err(|err| {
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

    fn refresh_summaries_if_stale(&self) {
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
        let bridges = self.sessions.lock();
        for summary in list {
            if let Some(bridge) = bridges.get(&summary.id) {
                let mut st = bridge.state.lock();
                st.foreground = summary.foreground_process;
                st.cwd = summary.cwd;
            }
        }
    }

    fn send_ack(&self, session: &str, offset: u64) -> io::Result<()> {
        let mut e = Enc::new();
        e.str(session);
        e.u64(offset);
        self.send_raw(8, 0, &e.0)
    }

    fn send_input(&self, session: &str, seq: u64, data: &[u8]) -> io::Result<()> {
        let mut e = Enc::new();
        e.str(session);
        e.u64(seq);
        e.bytes(data);
        self.send_raw(6, 0, &e.0)
    }

    pub fn sessions(&self) -> io::Result<Vec<SessionSummary>> {
        match self.call(3, &[])? {
            Reply::Sessions(list) => Ok(list),
            Reply::Failed(msg) => Err(io::Error::other(msg)),
            _ => Err(io::Error::other("unexpected sessions reply")),
        }
    }

    /// Spawn a new session on this host and attach to it as writer.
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
            Reply::Failed(msg) => return Err(io::Error::other(msg)),
            _ => return Err(io::Error::other("unexpected spawned reply")),
        };
        let pty = self.attach(&summary.id, Role::Writer, 0, false, false)?;
        if let Some(bridge) = self.sessions.lock().get(&summary.id) {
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
                exit_status: None,
                foreground: None,
                foreground_pid: 0,
                foreground_names: Vec::new(),
                cwd: None,
                size,
                last_proc_refresh: None,
            }),
            cv: Condvar::new(),
            exit_once: OnceLock::new(),
            detached: AtomicBool::new(false),
            initial_replay_bytes,
        });
        let mut buffered = Vec::new();
        {
            let mut sessions = self.sessions.lock();
            sessions.insert(id.clone(), bridge.clone());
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

        Ok(Pty {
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
        })
    }

    pub fn kill(&self, session_id: &str, signal: i32) -> io::Result<()> {
        let mut e = Enc::new();
        e.str(session_id);
        e.i32(signal);
        match self.call(12, &e.0)? {
            Reply::Ok => Ok(()),
            Reply::Failed(msg) => Err(io::Error::other(msg)),
            _ => Ok(()),
        }
    }

    pub fn forget(&self, session_id: &str) -> io::Result<()> {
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

impl Read for TyttyyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos < self.current.len() {
            let n = (self.current.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.current[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        let mut st = self.bridge.state.lock();
        loop {
            if let Some(chunk) = st
                .initial_replay
                .pop_front()
                .or_else(|| st.chunks.pop_front())
            {
                self.current = chunk;
                self.pos = 0;
                drop(st);
                let n = self.current.len().min(buf.len());
                buf[..n].copy_from_slice(&self.current[..n]);
                self.pos = n;
                return Ok(n);
            }
            if st.eof {
                return Ok(0);
            }
            self.bridge.cv.wait(&mut st);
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
}

impl Write for TyttyyWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let seq = self.bridge.next_seq.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.bridge.state.lock();
            if st.role != Role::Writer {
                return Ok(buf.len());
            }
            st.unacked_inputs.push_back((seq, buf.to_vec()));
            if st.unacked_inputs.len() > 512 {
                st.unacked_inputs.pop_front();
            }
        }
        self.bridge.conn.send_input(&self.bridge.id, seq, buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) struct TyttyyMaster {
    bridge: Arc<SessionBridge>,
}

impl TyttyyMaster {
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        let seq = self.bridge.next_seq.fetch_add(1, Ordering::Relaxed);
        self.bridge.state.lock().size = size;
        let mut e = Enc::new();
        e.str(&self.bridge.id);
        e.u64(seq);
        e.size(size);
        self.bridge.conn.send_raw(7, 0, &e.0)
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
        match self.bridge.conn.call(15, &e.0) {
            Ok(Reply::ProcessInfo {
                child_pid,
                foreground_pid,
                foreground_name,
                foreground_names,
                cwd,
                ..
            }) => {
                if child_pid != 0 {
                    self.bridge.child_pid.store(child_pid, Ordering::Relaxed);
                }
                let mut st = self.bridge.state.lock();
                st.foreground_pid = foreground_pid;
                st.foreground = foreground_name;
                st.foreground_names = foreground_names;
                st.cwd = cwd;
            }
            Ok(Reply::Failed(msg)) if msg == "unknown request" => {
                self.bridge
                    .proc_info_unsupported
                    .store(true, Ordering::Relaxed);
                self.bridge.conn.refresh_summaries_if_stale();
            }
            _ => {}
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

    #[cfg(target_os = "linux")]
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

    pub(crate) fn echo_state(&self) -> EchoState {
        let st = self.bridge.state.lock();
        EchoState {
            echo_enabled: st.echo_enabled,
            last_input_ack: st.last_input_ack,
            role: st.role,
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
        let _ = self.bridge.conn.kill(&self.bridge.id, libc::SIGHUP);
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
        let _ = self.bridge.conn.call(5, &e.0);
        self.bridge.conn.sessions.lock().remove(&self.bridge.id);
        Ok(())
    }
}

fn spawn_transport(args: &[String]) -> io::Result<(Pid, OwnedFd, OwnedFd)> {
    let (in_r, in_w) = rustix::pipe::pipe()?;
    let (out_r, out_w) = rustix::pipe::pipe()?;
    rustix::io::fcntl_setfd(&in_w, FdFlags::CLOEXEC)?;
    rustix::io::fcntl_setfd(&out_r, FdFlags::CLOEXEC)?;

    let prog_c = CString::new(OsStr::new(&args[0]).as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in program"))?;
    let mut argv_c = Vec::with_capacity(args.len());
    for a in args {
        argv_c.push(
            CString::new(OsStr::new(a).as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in arg"))?,
        );
    }
    let mut argv_ptrs: Vec<*mut libc::c_char> =
        argv_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
    argv_ptrs.push(ptr::null_mut());

    let env_c: Vec<CString> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let mut buf = Vec::with_capacity(k.len() + 1 + v.len());
            buf.extend_from_slice(k.as_bytes());
            buf.push(b'=');
            buf.extend_from_slice(v.as_bytes());
            CString::new(buf).ok()
        })
        .collect();
    let mut env_ptrs: Vec<*mut libc::c_char> =
        env_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
    env_ptrs.push(ptr::null_mut());

    let mut attrs: MaybeUninit<libc::posix_spawnattr_t> = MaybeUninit::uninit();
    let mut actions: MaybeUninit<libc::posix_spawn_file_actions_t> = MaybeUninit::uninit();
    unsafe {
        let rc = libc::posix_spawnattr_init(attrs.as_mut_ptr());
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let mut attrs = attrs.assume_init();
        let rc = libc::posix_spawn_file_actions_init(actions.as_mut_ptr());
        if rc != 0 {
            libc::posix_spawnattr_destroy(&mut attrs);
            return Err(io::Error::from_raw_os_error(rc));
        }
        let mut actions = actions.assume_init();

        libc::posix_spawn_file_actions_adddup2(&mut actions, in_r.as_raw_fd(), 0);
        libc::posix_spawn_file_actions_adddup2(&mut actions, out_w.as_raw_fd(), 1);
        libc::posix_spawn_file_actions_addclose(&mut actions, in_w.as_raw_fd());
        libc::posix_spawn_file_actions_addclose(&mut actions, out_r.as_raw_fd());

        let mut pid: libc::pid_t = 0;
        let rc = libc::posix_spawnp(
            &mut pid,
            prog_c.as_ptr(),
            &actions,
            &attrs,
            argv_ptrs.as_ptr(),
            env_ptrs.as_ptr(),
        );
        libc::posix_spawn_file_actions_destroy(&mut actions);
        libc::posix_spawnattr_destroy(&mut attrs);
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let pid = Pid::from_raw(pid).ok_or_else(|| io::Error::other("invalid transport pid"))?;
        Ok((pid, in_w, out_r))
    }
}

/// Convert `std::os::fd::OwnedFd` into `File` (re-export helper for internal tests).
#[allow(dead_code)]
fn _unused(_f: OwnedFd) -> File {
    unsafe { File::from_raw_fd(_f.as_raw_fd()) }
}

// ---- Live session migration (`adopt` / `handoff` via SCM_RIGHTS) ----------------------

#[derive(Clone, Debug)]
pub struct TyttyyAdoptRequest {
    pub child_pid: u32,
    pub size: PtySize,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub command: Vec<String>,
    pub tags: Vec<(String, String)>,
    pub seed: Vec<u8>,
}

#[derive(Debug)]
pub struct TyttyyHandedOff {
    pub master: OwnedFd,
    pub child_pid: u32,
    pub size: PtySize,
    pub snapshot: Vec<u8>,
    pub cwd: Option<String>,
    pub command: Vec<String>,
    pub name: Option<String>,
    pub tags: Vec<(String, String)>,
}

fn spawn_with_socket_fd3(
    args: &[String],
) -> io::Result<(std::process::Child, std::os::unix::net::UnixStream)> {
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    if args.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty tyttyy command",
        ));
    }
    let (ours, theirs) = UnixStream::pair()?;
    let fd = theirs.as_raw_fd();
    let mut cmd = std::process::Command::new(&args[0]);
    cmd.args(&args[1..]).stdin(std::process::Stdio::null());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if fd == 3 {
                let flags = libc::fcntl(3, libc::F_GETFD);
                libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            } else if libc::dup2(fd, 3) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    drop(theirs);
    Ok((child, ours))
}

fn scm_send_frame(
    stream: &std::os::unix::net::UnixStream,
    tag: u8,
    req_id: u64,
    body: &[u8],
    fd: Option<std::os::fd::BorrowedFd<'_>>,
) -> io::Result<()> {
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
    #[cfg(not(target_vendor = "apple"))]
    const SEND_FLAGS: SendFlags = SendFlags::NOSIGNAL;
    #[cfg(target_vendor = "apple")]
    const SEND_FLAGS: SendFlags = SendFlags::empty();
    #[cfg(target_vendor = "apple")]
    rustix::net::sockopt::set_socket_nosigpipe(stream, true)?;

    let payload_len = 9usize
        .checked_add(body.len())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    let mut frame = Vec::with_capacity(4 + payload_len);
    frame.extend_from_slice(&(payload_len as u32).to_le_bytes());
    frame.push(tag);
    frame.extend_from_slice(&req_id.to_le_bytes());
    frame.extend_from_slice(body);

    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut ancillary = SendAncillaryBuffer::new(&mut space);
    let fds;
    if let Some(fd) = fd {
        fds = [fd];
        ancillary.push(SendAncillaryMessage::ScmRights(&fds));
    }
    let mut sent = loop {
        match rustix::net::sendmsg(
            stream,
            &[std::io::IoSlice::new(&frame)],
            &mut ancillary,
            SEND_FLAGS,
        ) {
            Err(rustix::io::Errno::INTR) => continue,
            other => break other?,
        }
    };
    while sent < frame.len() {
        match rustix::net::send(stream, &frame[sent..], SEND_FLAGS) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "short write on unix socket",
                ));
            }
            Ok(n) => sent += n,
            Err(rustix::io::Errno::INTR) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

type ScmFrame = (u8, u64, Vec<u8>, Option<OwnedFd>);

fn scm_recv_frame(stream: &std::os::unix::net::UnixStream) -> io::Result<Option<ScmFrame>> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
    #[cfg(not(target_vendor = "apple"))]
    const RECV_FLAGS: RecvFlags = RecvFlags::CMSG_CLOEXEC;
    #[cfg(target_vendor = "apple")]
    const RECV_FLAGS: RecvFlags = RecvFlags::empty();

    let mut fds: Vec<OwnedFd> = Vec::new();
    let recv_exact =
        |dst: &mut [u8], fds: &mut Vec<OwnedFd>, allow_eof: bool| -> io::Result<bool> {
            let mut off = 0usize;
            while off < dst.len() {
                let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
                let mut ancillary = RecvAncillaryBuffer::new(&mut space);
                let res = match rustix::net::recvmsg(
                    stream,
                    &mut [std::io::IoSliceMut::new(&mut dst[off..])],
                    &mut ancillary,
                    RECV_FLAGS,
                ) {
                    Err(rustix::io::Errno::INTR) => continue,
                    other => other?,
                };
                for msg in ancillary.drain() {
                    if let RecvAncillaryMessage::ScmRights(iter) = msg {
                        for fd in iter {
                            #[cfg(target_vendor = "apple")]
                            rustix::io::fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
                            fds.push(fd);
                        }
                    }
                }
                if res.bytes == 0 {
                    if allow_eof && off == 0 {
                        return Ok(false);
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "unexpected EOF reading tyttyy scm frame",
                    ));
                }
                off += res.bytes;
            }
            Ok(true)
        };

    let mut len_buf = [0u8; 4];
    if !recv_exact(&mut len_buf, &mut fds, true)? {
        return Ok(None);
    }
    let payload_len = u32::from_le_bytes(len_buf) as usize;
    if !(9..=MAX_FRAME).contains(&payload_len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid tyttyy frame length {payload_len}"),
        ));
    }
    let mut payload = vec![0u8; payload_len];
    recv_exact(&mut payload, &mut fds, false)?;
    let tag = payload[0];
    let req_id = u64::from_le_bytes(payload[1..9].try_into().unwrap());
    let body = payload[9..].to_vec();
    Ok(Some((tag, req_id, body, fds.into_iter().next())))
}

/// Transfer an existing PTY master fd and child PID into a local `tyttyy` holder.
/// `adopt_cmd` should invoke `tyttyy adopt --socket-fd 3` (optionally via `flatpak-spawn`).
pub fn adopt_into_tyttyy(
    adopt_cmd: &[String],
    req: &TyttyyAdoptRequest,
    master: OwnedFd,
) -> io::Result<String> {
    use std::os::fd::AsFd;

    let (mut child, sock) = spawn_with_socket_fd3(adopt_cmd)?;
    let mut e = Enc::new();
    e.u32(req.child_pid);
    e.size(req.size);
    e.opt_str(req.name.as_deref());
    e.opt_str(req.cwd.as_deref());
    e.str_vec(&req.command);
    e.kv_vec(&req.tags);
    e.bytes(&req.seed);

    scm_send_frame(&sock, 1, 1, &e.0, Some(master.as_fd()))?;
    drop(master);

    let reply = scm_recv_frame(&sock)?;
    drop(sock);
    let _ = child.wait();

    let Some((tag, _, body, _)) = reply else {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "tyttyy adopt closed without reply",
        ));
    };
    let mut d = Dec::new(&body);
    match tag {
        1 => d.str(),
        2 => Err(io::Error::other(d.str()?)),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected tyttyy adopt reply tag {other}"),
        )),
    }
}

/// Request a live handoff from a local `tyttyy` holder, returning its PTY master fd and state.
/// `handoff_cmd` should invoke `tyttyy handoff --socket-fd 3 <id>` (optionally via `flatpak-spawn`).
pub fn handoff_from_tyttyy(handoff_cmd: &[String]) -> io::Result<TyttyyHandedOff> {
    let (mut child, sock) = spawn_with_socket_fd3(handoff_cmd)?;
    let reply = scm_recv_frame(&sock)?;
    drop(sock);
    let _ = child.wait();

    let Some((tag, _, body, maybe_fd)) = reply else {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "tyttyy handoff closed without reply",
        ));
    };
    let mut d = Dec::new(&body);
    match tag {
        7 => {
            let master = maybe_fd.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "tyttyy handoff reply missing PTY master fd",
                )
            })?;
            let child_pid = d.u32()?;
            let size = d.size()?;
            let snapshot = d.bytes()?;
            let cwd = d.opt_str()?;
            let command = (0..d.u32()?)
                .map(|_| d.str())
                .collect::<io::Result<Vec<_>>>()?;
            let name = d.opt_str()?;
            let tags = (0..d.u32()?)
                .map(|_| Ok((d.str()?, d.str()?)))
                .collect::<io::Result<Vec<_>>>()?;
            Ok(TyttyyHandedOff {
                master,
                child_pid,
                size,
                snapshot,
                cwd,
                command,
                name,
                tags,
            })
        }
        3 => Err(io::Error::other(d.str()?)),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected tyttyy handoff reply tag {other}"),
        )),
    }
}
