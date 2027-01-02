//! A terminal session: a child process on a PTY, its terminal state, and the threads that
//! connect them.
//!
//! Threads per session: a reader (blocking `read` on the PTY, then a short lock to parse),
//! a writer (for input the PTY does not take at once, so the UI never blocks on a full
//! PTY), and a waiter (reports the child's exit); while output floods in, a parser (the
//! reader then only reads, see [`Pipeline`]); while a search still has history to go
//! through, a search worker. The UI thread only takes the terminal lock briefly: to encode
//! input and to capture render state in [`Session::fill_frame`].

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use crate::config::{BackgroundImage as BackgroundImageConfig, DownloadPolicy};
use crate::diagnostics::{self, Op};
use crate::layout::PaneId;
use crate::tmux::{self, Gateway};
use parking_lot::{Condvar, Mutex, MutexGuard, RwLock};
use pytty_frame::Frame;
use pytty_frame::{BackgroundImage, ImageData, TIMESTAMP_COLUMNS};
use pytty_pty::tyttyy::StatusReport;
use pytty_pty::{
    Child, ExitStatus, InputSource, ProcessInfo, PtyMaster, PtyReader, PtySize, PtyWriter,
};
use pytty_vt::{
    AccessibilityText, CellPoint, ClipboardTarget, CopyModeKey, CursorStyle, GridSize, KeyAction,
    KeyCode, KeyEvent, MatchPreview, Modes, Mods, MouseAction, MouseButton, MouseEvent, MouseShape,
    OptionAsAlt, ProgramStatusReport, Progress, RenderView, ScreenPoint, Scroll, Scrollbar,
    SearchCover, SearchQuery, SearchStatus, SemanticMark, Stop, TermColors, Vt, VtEvent,
};
use pytty_vt::{BlockedKind, ProgramState};

use crate::config::Osc52Read;
use crate::frame::{self, FrameInputs, HoverSpan};
use crate::links::{self, Hit, LinkRules, LinkTarget};
use crate::message_jump::{MessageJump, Step, is_message};
use crate::predictive_echo::{EchoOverlay, PredictiveEcho};
use crate::scroll_glide::ScrollGlide;
use crate::status::{PaneStatus, StatusTracker};
use crate::theme::Theme;

/// Called from a session thread when there is something new to render or poll: for new
/// content at most once until the frontend renders it ([`Session::fill_frame`]), for new
/// events at most once until it polls them ([`Session::poll_events`] or `fill_frame`), and
/// never after the session is dropped. So a pane wakes its frontend at most once per frame
/// however much output arrives, and a pane that is not drawn only for events. Must not
/// block; typically it schedules a redraw on the UI thread.
pub type Wakeup = Arc<dyn Fn() + Send + Sync>;

/// Rendering stays paused for synchronized output (DECSET 2026) at most this long.
const RENDER_HOLD_TIMEOUT: Duration = Duration::from_secs(1);
/// Bytes per PTY read: more than PTYs hand out at once (1 KiB on macOS, 4 KiB on Linux).
const READ_BUFFER: usize = 16 * 1024;
/// A read this large means output floods in (a full read on macOS): the parser thread
/// takes over parsing ([`Pipeline`]).
const FLOOD_READ: usize = 1024;
/// While output floods in, the parser takes it this much at a time, or after this long.
const BATCH: usize = 16 * 1024;
const BATCH_WAIT: Duration = Duration::from_millis(1);
/// Output waiting for the parser, at most; past it the reader waits too.
const MAX_BACKLOG: usize = 1 << 20;
/// The parser parses this much per terminal lock, so frames and input get in between.
const PARSE_PIECE: usize = 64 * 1024;
/// After output paused this long the reader parses again itself, and after this long
/// without a flood the parser thread ends.
const HANDBACK: Duration = Duration::from_millis(5);
const PARSER_LINGER: Duration = Duration::from_secs(10);
const WHEEL_LINES: isize = 3;

/// How often a frontend calls [`Session::selection_autoscroll_tick`] while
/// [`Session::selection_autoscrolling`] says so.
pub const SELECTION_AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(20);
/// Lines a selection autoscroll tick scrolls per row the pointer is outside the pane
/// (20 lines a second per row: the farther out, the faster, like iTerm2).
const AUTOSCROLL_LINES_PER_ROW: f64 = 0.4;
/// How long the exit report waits for the child's remaining output.
const EXIT_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
/// How long leaving a daemon session waits for the reader to parse what it has read.
const DETACH_READ_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a tmux client that was asked to detach has before it is hung up.
const DETACH_GRACE: Duration = Duration::from_secs(3);

/// How long the visual bell's flash takes to fade.
const FLASH_DURATION: Duration = Duration::from_millis(200);

/// Narrower panes show no timestamps: the terminal keeps at least as many columns as the
/// timestamp column takes.
const MIN_COLUMNS_WITH_TIMESTAMPS: u16 = 2 * TIMESTAMP_COLUMNS;

#[derive(Clone, Debug)]
pub struct SessionConfig {
    /// Program and arguments; empty runs the user's default shell as a login shell.
    pub command: Vec<String>,
    /// Defaults to the home directory.
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Environment variables to unset for this session (applied before `env`).
    pub env_remove: Vec<String>,
    /// The pane's size, as in [`Session::resize`].
    pub size: GridSize,
    pub theme: Theme,
    /// Scrollback memory budget; `None` is unbounded.
    pub scrollback_bytes: Option<usize>,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    pub option_as_alt: OptionAsAlt,
    /// Presses closer together than this extend to word, then line selection.
    pub double_click: Duration,
    /// Grapheme clustering (mode 2027) by default, also after resets: emoji sequences and
    /// flags take one cell of their cluster width. Matches ConPTY's grapheme widths.
    pub grapheme_clustering: bool,
    /// Smart selection and link rules (hovering, opening, quadruple click).
    pub link_rules: Arc<LinkRules>,
    /// Commands (OSC 133) running at least this long post a [`Event::Notification`] when
    /// they finish; `None` never does.
    pub notify_long_commands: Option<Duration>,
    /// Agents reporting OSC 7501 `done` post a [`Event::Notification`].
    pub notify_agent_finished: bool,
    /// ... only while the pane does not have keyboard focus.
    pub notify_only_unfocused: bool,
    /// Whether programs may read the clipboard (OSC 52).
    pub clipboard_read: Osc52Read,
    /// Whether programs may write the clipboard (OSC 52); when not, no
    /// [`Event::ClipboardWrite`] is sent.
    pub clipboard_write: bool,
    /// Memory for inline images (kitty graphics, iTerm2 files, sixel) in bytes, per screen
    /// (primary and alternate); the oldest images go when it runs out. 0 turns them off.
    pub image_memory: u64,
    /// Files programs send (OSC 1337 File, `inline=0`): with `Deny`, no [`Event::Download`].
    pub downloads: DownloadPolicy,
    /// Flash the pane on a bell ([`pytty_frame::Frame::flash`]).
    pub visual_bell: bool,
    /// Show when rows were written from the start ([`Session::set_timestamps`]).
    pub timestamps: bool,
    /// Mark the rows that repeat the time above ([`Session::set_timestamp_repeat_mark`]).
    pub timestamp_repeat_mark: bool,
    /// Regexes matched against output, with actions ([`crate::triggers`]).
    pub triggers: Arc<[crate::config::Trigger]>,
    /// Run the program as a session of this daemon, so it can outlive the app
    /// ([`Session::detach`], [`Session::attach`]); `None` runs it as a child of the app.
    /// When the daemon cannot start it, it runs as a child of the app after all.
    pub daemon: Option<pytty_pty::Daemon>,
    /// What the daemon keeps with the session for the app that shows it next
    /// ([`pytty_pty::Daemon::sessions`]): the pane id the program was told (`PYTTY_PANE`).
    pub daemon_tag: u64,
    /// Optional `tyttyy serve` connection (local or remote). When set, the session runs
    /// through `tyttyy` instead of `pytty-ptyd` or a direct PTY.
    pub tyttyy: Option<Arc<pytty_pty::tyttyy::TyttyyConnection>>,
    /// Existing `tyttyy` session id or name to attach to when `tyttyy` is set.
    pub tyttyy_session: Option<String>,
    /// Attach as a read-only viewer when `tyttyy` is set.
    pub tyttyy_viewer: bool,
    /// Predictive echo latency threshold in milliseconds (Phase 3).
    pub predictive_echo_ms: u32,
    /// Initial IPC/script-reported pane title, set before the PTY reader starts.
    pub reported_title: Option<String>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            cwd: None,
            env: Vec::new(),
            env_remove: Vec::new(),
            size: GridSize::new(80, 24),
            theme: Theme::default(),
            scrollback_bytes: Some(64 << 20),
            cursor_style: CursorStyle::Block,
            cursor_blink: false,
            option_as_alt: OptionAsAlt::None,
            double_click: Duration::from_millis(500),
            grapheme_clustering: true,
            link_rules: Arc::default(),
            notify_long_commands: Some(Duration::from_secs(10)),
            notify_agent_finished: false,
            notify_only_unfocused: true,
            clipboard_read: Osc52Read::Ask,
            clipboard_write: true,
            image_memory: pytty_vt::DEFAULT_IMAGE_MEMORY,
            downloads: DownloadPolicy::Ask,
            visual_bell: false,
            timestamps: false,
            timestamp_repeat_mark: true,
            triggers: Arc::from(Vec::new()),
            daemon: None,
            daemon_tag: 0,
            tyttyy: None,
            tyttyy_session: None,
            tyttyy_viewer: false,
            predictive_echo_ms: 50,
            reported_title: None,
        }
    }
}

/// Something the frontend may want to react to. Drained with [`Session::poll_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    TitleChanged(String),
    /// Working directory reported by the shell (OSC 7 and friends).
    CwdChanged(Cwd),
    Bell,
    /// Desktop notification (OSC 9, OSC 777).
    Notification {
        title: String,
        body: String,
    },
    /// Progress report (OSC 9;4), e.g. for a dock or taskbar badge.
    Progress(Progress),
    /// The program put text on the clipboard (OSC 52). Empty text clears it.
    ClipboardWrite {
        target: ClipboardTarget,
        text: String,
    },
    /// The program asks for the clipboard's contents (OSC 52 read). With `confirm`, ask the
    /// user first. Answer with [`Session::answer_clipboard_read`]: the text, or `None` to
    /// refuse. Not sent when reads are denied.
    ClipboardReadRequest {
        target: ClipboardTarget,
        confirm: bool,
    },
    /// Shell-integration mark (OSC 133): prompt start, command start/executed/finished.
    Semantic(SemanticMark),
    /// What the pane's programs report about their state changed (OSC 7501, OSC 21337,
    /// OSC 9;4): the whole status, for tab indicators. Only the latest is queued.
    StatusChanged(PaneStatus),
    /// A command finished (OSC 133 `C` to `D`): its exit code, how long it ran and, when
    /// the shell marks where it starts (`B`), the command line.
    CommandFinished {
        exit_code: Option<i32>,
        duration: Duration,
        command_line: Option<String>,
    },
    /// OSC 1337 `Key=Value` (iTerm2 extensions) not handled by the core yet. RemoteHost
    /// also updates [`Session::remote_host`].
    ITerm2 {
        key: String,
        value: Option<String>,
    },
    /// The program set the pane's badge (OSC 1337 SetBadgeFormat, iTerm2's format with
    /// `\(...)` interpolations as sent); empty removes it.
    BadgeFormat(String),
    /// The host (and user) the shell runs on changed: OSC 1337 RemoteHost, or an OSC 7
    /// directory on another machine. `None`: back on this machine (OSC 7 only).
    RemoteHostChanged(Option<RemoteHost>),
    /// The search's match count, selection or completeness changed: new output, the
    /// history search in the background, find next/previous. Only the latest is queued.
    SearchUpdated(SearchStatus),
    /// Open a URL with the system's default application, for example the browser. (From a
    /// session: a link was opened. The workspace asks the rules first, and a frontend gets
    /// this only when the system opens it.)
    OpenUrl(String),
    /// Open a file or a folder with the system's default application for it. (From a session
    /// and to a frontend as [`Event::OpenUrl`].)
    OpenFile {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
        /// The path is a folder.
        directory: bool,
    },
    /// Show a folder in the file manager, or the folder of a file with the file selected.
    /// Only from the workspace.
    ShowInFileManager {
        path: PathBuf,
        /// The path is a folder.
        directory: bool,
    },
    /// A program for a link or an editor did not start, or ended with an error in the first 3 s
    /// after [`Session::start_program`] (that is not reported on Windows): tell the user.
    ProgramFailed {
        program: String,
        error: String,
    },
    /// The program sent a file to be saved (OSC 1337 File with `inline=0`, iTerm2's
    /// `it2dl`). Ask the user before writing it anywhere, e.g. to the downloads folder.
    Download {
        name: String,
        data: Vec<u8>,
    },
    /// The child process exited. The terminal stays readable.
    ChildExited(ExitStatus),
}

/// The machine (and user) a shell reports it runs on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemoteHost {
    pub user: Option<String>,
    pub host: String,
}

impl RemoteHost {
    /// `user@host` or `host`, as OSC 1337 RemoteHost sends it.
    pub fn parse(text: &str) -> Option<Self> {
        let (user, host) = match text.rsplit_once('@') {
            Some((user, host)) => (Some(user).filter(|u| !u.is_empty()), host),
            None => (None, text),
        };
        (!host.is_empty()).then(|| Self {
            user: user.map(str::to_owned),
            host: host.to_owned(),
        })
    }

    /// The host is this machine (empty, `localhost` or this host's name).
    pub fn is_local(&self) -> bool {
        is_local_host(&self.host)
    }
}

/// Where the current [`RemoteHost`] came from: OSC 1337 RemoteHost names the user too and
/// wins over OSC 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostSource {
    ITerm2,
    Osc7,
}

#[derive(Default)]
struct HostTracker {
    current: Option<(RemoteHost, HostSource)>,
}

impl HostTracker {
    /// Take in what the shell reported; the new host when it changed.
    fn reported(
        &mut self,
        host: Option<RemoteHost>,
        source: HostSource,
    ) -> Option<Option<RemoteHost>> {
        let next = match source {
            HostSource::ITerm2 => Some((host?, source)),
            HostSource::Osc7 => match host.filter(|host| !host.is_local()) {
                // A local OSC 7 directory: back home, unless RemoteHost said where we are.
                None => match &self.current {
                    Some((_, HostSource::ITerm2)) => return None,
                    _ => None,
                },
                // OSC 7 does not name the user; keep the one RemoteHost gave.
                Some(host) => match &self.current {
                    Some((current, HostSource::ITerm2)) if current.host == host.host => {
                        return None;
                    }
                    _ => Some((host, source)),
                },
            },
        };
        let changed = next.as_ref().map(|(h, _)| h) != self.current.as_ref().map(|(h, _)| h);
        self.current = next;
        changed.then(|| self.current.as_ref().map(|(h, _)| h.clone()))
    }
}

/// A working directory as a terminal reports it: possibly on another host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cwd {
    pub path: PathBuf,
    /// Set when the URL names a host (which may be this machine).
    pub host: Option<String>,
}

impl Cwd {
    /// A plain CurrentDir can follow OSC 7 in the same prompt. Keep the URI's host.
    pub(crate) fn reported(vt: &Vt) -> Option<Self> {
        let mut cwd = Self::parse(&vt.pwd())?;
        cwd.host = cwd.host.or_else(|| vt.pwd_host());
        Some(cwd)
    }

    pub(crate) fn is_local(&self) -> bool {
        self.host.as_deref().is_none_or(is_local_host)
    }

    /// Parse `file://host/path` (percent-encoded, as OSC 7 sends it), other
    /// `scheme://host/path` URLs, or a plain path.
    pub fn parse(raw: &str) -> Option<Self> {
        let (host, path) = match raw.split_once("://") {
            Some((_, rest)) => {
                let slash = rest.find('/')?;
                (Some(&rest[..slash]), &rest[slash..])
            }
            None => (None, raw),
        };
        if path.is_empty() {
            return None;
        }
        let path = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
        Some(Self {
            path: PathBuf::from(path.as_ref()),
            host: host.filter(|h| !h.is_empty()).map(str::to_owned),
        })
    }
}

impl Event {
    fn from_vt(event: VtEvent) -> Option<Self> {
        Some(match event {
            VtEvent::TitleChanged(title) => Self::TitleChanged(title),
            VtEvent::PwdChanged(raw) => Self::CwdChanged(Cwd::parse(&raw)?),
            VtEvent::Bell => Self::Bell,
            VtEvent::Notification { title, body } => Self::Notification { title, body },
            VtEvent::Progress(progress) => Self::Progress(progress),
            VtEvent::ClipboardWrite { target, text } => Self::ClipboardWrite { target, text },
            VtEvent::Semantic(mark) => Self::Semantic(mark),
            // Part of `CommandFinished` and `StatusChanged`; reads go by the policy.
            VtEvent::CommandLine(_)
            | VtEvent::ClipboardRead { .. }
            | VtEvent::ProgramStatus(_)
            | VtEvent::SessionStatus(_)
            | VtEvent::FullReset => return None,
            VtEvent::ITerm2 { key, value } => Self::ITerm2 { key, value },
            VtEvent::BadgeFormat(format) => Self::BadgeFormat(format),
            VtEvent::Download { name, data } => Self::Download { name, data },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PasteOutcome {
    Pasted,
    /// The text could run commands; ask the user, then call [`Session::paste_unchecked`].
    NeedsConfirmation,
}

/// A selection in viewport cells: reading order, or a block's corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SelectionRange {
    pub start: CellPoint,
    pub end: CellPoint,
    pub block: bool,
}

/// What [`Session::mouse`] did with an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseOutcome {
    /// Sent to the program, which enabled mouse reporting.
    Reported,
    /// Started, extended or finished a selection.
    Selection,
    Scrolled,
    /// Not handled by the core (e.g. right or middle click); the frontend may act on it.
    Ignored,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("failed to start the shell: {0}")]
    Spawn(#[from] std::io::Error),
    #[error(transparent)]
    Vt(#[from] pytty_vt::Error),
    #[error("unknown action `{0}`")]
    UnknownAction(String),
    /// A new terminal could not start on another machine.
    #[error("{0} does not answer")]
    Machine(String),
    /// The space is a space of the named machine, and the request names another one.
    #[error("the space is on {0}")]
    OtherMachine(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Lightweight resource counters for a [`Session`] (for runtime diagnostics).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SessionStats {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) timestamps: bool,
    pub(crate) vt: pytty_vt::VtStats,
    pub(crate) output_bytes: u64,
    pub(crate) output_chunks: u64,
    pub(crate) wakeups: u64,
    pub(crate) last_resize_us: u64,
    pub(crate) max_resize_us: u64,
}

/// State shared with the session threads.
struct Shared {
    vt: Mutex<Vt>,
    events: Mutex<Vec<Event>>,
    /// `None` once the session is dropped; the lock makes drop wait for running calls.
    wakeup: RwLock<Option<Wakeup>>,
    wakeup_pending: AtomicBool,
    /// Something visible changed since the last `fill_frame`.
    render_dirty: AtomicBool,
    /// The same for [`Session::fill_watched`].
    watch_dirty: AtomicBool,
    /// The frontend was woken for `render_dirty` since the last `fill_frame`: more output
    /// before that frame wakes nobody (one wakeup per frame, not per read).
    dirty_notified: AtomicBool,
    /// When the current render hold began.
    hold_since: Mutex<Option<Instant>>,
    /// `hold_since` is set: reads check this instead of taking its lock.
    holding: AtomicBool,
    /// Set when the reader hit end of file: everything the child wrote has been parsed.
    reader_done: Mutex<bool>,
    reader_done_cv: Condvar,
    /// A search worker thread is running.
    searching: AtomicBool,
    /// The session's view has keyboard focus.
    focused: AtomicBool,
    commands: Mutex<CommandTracker>,
    status: Mutex<StatusTracker>,
    /// See [`Session::work_time`].
    work_time: AtomicU64,
    clipboard: Mutex<ClipboardReads>,
    remote: Mutex<HostTracker>,
    /// Reads of output so far, for telling idle sessions ([`Compressor`]).
    output_count: AtomicU64,
    /// Total output bytes read from the child (for diagnostics).
    output_bytes: AtomicU64,
    /// Total frontend wakeups triggered by this session (for diagnostics).
    wakeups: AtomicU64,
    /// Duration of the last and slowest `vt.resize` in microseconds (for diagnostics).
    last_resize_us: AtomicU64,
    max_resize_us: AtomicU64,
    /// Pane id for diagnostics attribution (0 when unset).
    pane_id: AtomicU64,
    /// When the child process ended.
    ended_at: Mutex<Option<Instant>>,
    /// Output arrived since the scrollback was last compressed.
    compress_due: AtomicBool,
    /// tmux control mode runs on this session's PTY ([`crate::tmux`]).
    tmux: Mutex<Option<Arc<Gateway>>>,
    downloads_denied: AtomicBool,
    visual_bell: AtomicBool,
    /// Copy mode is on: typing checks it without taking the terminal lock.
    copy_mode: AtomicBool,
    /// In its window's broadcast group, for the frame.
    broadcast: AtomicBool,
    /// Timestamps are shown beside the rows.
    timestamps: AtomicBool,
    /// Rows that repeat the time above get a mark.
    timestamp_repeat_mark: AtomicBool,
    /// Prompt marks are shown in the left gutter.
    prompt_marks: AtomicBool,
    /// When the last visual bell rang, while its flash fades.
    flash_since: Mutex<Option<Instant>>,
    /// Variables the program set (OSC 1337 SetUserVar), for badges and scripting.
    user_vars: Mutex<std::collections::BTreeMap<String, String>>,
    /// Triggers matched against the output on their own thread.
    triggers: Arc<crate::triggers::Triggers>,
    /// The configured background image, and its pixels once decoded.
    background: Mutex<Option<(BackgroundImageConfig, Option<Arc<ImageData>>)>>,
    /// Cached underlying VT OSC title (keeps `Session::title` lock-free with respect to `vt`).
    vt_title: Mutex<String>,
    /// Cached working directory reported by the shell (keeps `Session::cwd` off `vt.lock()`).
    cwd: Mutex<Option<Cwd>>,
    /// Cached alternate-screen state (keeps `render_into` off an extra `vt.lock()`).
    alt_screen: AtomicBool,
    /// Per-pane title reported via IPC/scripting, overriding the VT OSC title until cleared
    /// or superseded by a new OSC title, prompt mark, reset, or program exit.
    reported_title: Mutex<Option<String>>,
    /// Remaining leading bytes from an attach snapshot/replay whose historical VT title
    /// and prompt marks must not clear a restored `reported_title`.
    initial_replay_remaining: AtomicU64,
}

/// What programs may do with the clipboard (OSC 52), and reads waiting for the frontend.
struct ClipboardReads {
    policy: Osc52Read,
    /// Writes are passed on.
    writes: bool,
    /// Requests not answered yet, oldest first.
    pending: Vec<ClipboardTarget>,
}

/// Unanswered clipboard reads kept per session; a program asking more often is ignored.
const MAX_PENDING_CLIPBOARD_READS: usize = 4;

/// Times commands from OSC 133 `C` to `D`.
struct CommandTracker {
    /// The running command: when it started and its command line.
    running: Option<(Instant, Option<String>)>,
    notify_after: Option<Duration>,
    notify_agent_finished: bool,
    notify_only_unfocused: bool,
}

impl Shared {
    fn new(vt: Vt, wakeup: Option<Wakeup>) -> Self {
        let vt_title = vt.title();
        let cwd = Cwd::reported(&vt);
        let alt_screen = vt.alt_screen();
        Self {
            vt: Mutex::new(vt),
            events: Mutex::new(Vec::new()),
            wakeup: RwLock::new(wakeup),
            wakeup_pending: AtomicBool::new(false),
            render_dirty: AtomicBool::new(true),
            watch_dirty: AtomicBool::new(true),
            dirty_notified: AtomicBool::new(false),
            hold_since: Mutex::new(None),
            holding: AtomicBool::new(false),
            reader_done: Mutex::new(false),
            reader_done_cv: Condvar::new(),
            searching: AtomicBool::new(false),
            focused: AtomicBool::new(true),
            commands: Mutex::new(CommandTracker {
                running: None,
                notify_after: None,
                notify_agent_finished: false,
                notify_only_unfocused: true,
            }),
            status: Mutex::new(StatusTracker::default()),
            work_time: AtomicU64::new(0),
            clipboard: Mutex::new(ClipboardReads {
                policy: Osc52Read::Ask,
                writes: true,
                pending: Vec::new(),
            }),
            output_count: AtomicU64::new(0),
            output_bytes: AtomicU64::new(0),
            wakeups: AtomicU64::new(0),
            last_resize_us: AtomicU64::new(0),
            max_resize_us: AtomicU64::new(0),
            pane_id: AtomicU64::new(0),
            ended_at: Mutex::new(None),
            // A new session's first pass finds what a restored snapshot brought.
            compress_due: AtomicBool::new(true),
            remote: Mutex::new(HostTracker::default()),
            tmux: Mutex::new(None),
            downloads_denied: AtomicBool::new(false),
            visual_bell: AtomicBool::new(false),
            copy_mode: AtomicBool::new(false),
            broadcast: AtomicBool::new(false),
            timestamps: AtomicBool::new(false),
            timestamp_repeat_mark: AtomicBool::new(true),
            prompt_marks: AtomicBool::new(true),
            flash_since: Mutex::new(None),
            user_vars: Mutex::new(std::collections::BTreeMap::new()),
            triggers: Arc::default(),
            background: Mutex::new(None),
            vt_title: Mutex::new(vt_title),
            cwd: Mutex::new(cwd),
            alt_screen: AtomicBool::new(alt_screen),
            reported_title: Mutex::new(None),
            initial_replay_remaining: AtomicU64::new(0),
        }
    }

    fn sync_vt_cache(&self, vt: &Vt) {
        *self.vt_title.lock() = vt.title();
        *self.cwd.lock() = Cwd::reported(vt);
        self.alt_screen.store(vt.alt_screen(), Ordering::Release);
    }

    fn title(&self) -> String {
        if let Some(reported) = self.reported_title.lock().clone() {
            return reported;
        }
        self.vt_title.lock().clone()
    }

    fn reported_title(&self) -> Option<String> {
        self.reported_title.lock().clone()
    }

    fn set_reported_title(&self, title: Option<String>) -> bool {
        let next = title.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
        let prev = {
            let mut slot = self.reported_title.lock();
            if *slot == next {
                return false;
            }
            std::mem::replace(&mut *slot, next.clone())
        };
        let vt_title = (prev.is_none() || next.is_none()).then(|| self.vt_title.lock().clone());
        let prev_effective = prev.or_else(|| vt_title.clone()).unwrap_or_default();
        let effective = next.or(vt_title).unwrap_or_default();
        if effective != prev_effective {
            self.push_events([Event::TitleChanged(effective)]);
        }
        true
    }

    /// How strongly the visual bell still flashes: 1.0 when it rang, easing out to 0 over
    /// [`FLASH_DURATION`].
    fn flash(&self) -> f32 {
        let mut since = self.flash_since.lock();
        let Some(rang) = *since else {
            return 0.0;
        };
        let t = rang.elapsed().as_secs_f32() / FLASH_DURATION.as_secs_f32();
        if t >= 1.0 {
            *since = None;
            return 0.0;
        }
        (1.0 - t) * (1.0 - t)
    }

    /// Compress the scrollback a bounded step at a time, handing the terminal to the reader
    /// and renderer in between, until done or, with `until_output` (the output count when
    /// it started), more output arrives.
    fn compress_scrollback(&self, until_output: Option<u64>) {
        loop {
            let more = {
                let mut vt = self.vt.lock();
                let more = vt.compress_scrollback();
                MutexGuard::unlock_fair(vt);
                more
            };
            let output =
                until_output.is_some_and(|seen| self.output_count.load(Ordering::Acquire) != seen);
            if !more || output {
                return;
            }
        }
    }

    /// Output arrived: counted, and the compressor told the first time since it last
    /// looked. A couple of atomics: this runs for every read.
    fn output_arrived(&self, bytes: usize) {
        self.output_count.fetch_add(1, Ordering::AcqRel);
        self.output_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
        if !self.compress_due.load(Ordering::Acquire)
            && !self.compress_due.swap(true, Ordering::AcqRel)
        {
            Compressor::wake();
        }
    }

    fn pane_id(&self) -> Option<PaneId> {
        let raw = self.pane_id.load(Ordering::Relaxed);
        (raw != 0).then(|| PaneId::from_raw(raw))
    }

    /// Lock `vt` on the UI thread while measuring contention for diagnostics.
    fn lock_vt_timed(&self) -> MutexGuard<'_, Vt> {
        let start = Instant::now();
        let guard = self.vt.lock();
        let waited = start.elapsed();
        diagnostics::record_op(Op::VtLockWait, waited, self.pane_id(), || {
            "contended terminal mutex".to_owned()
        });
        guard
    }

    /// Turn the engine's events into session events: command timing, long-command
    /// notifications.
    #[cfg(test)]
    fn vt_events(&self, events: Vec<VtEvent>) {
        self.vt_events_inner(events, false);
    }

    fn vt_events_inner(&self, events: Vec<VtEvent>, is_replay: bool) {
        if events.is_empty() {
            return;
        }
        let mut out = Vec::new();
        let mut done_reports = Vec::new();
        let mut status_changed = false;
        let mut clear_reported_title = false;
        let mut commands = self.commands.lock();
        for event in events {
            let was_done = match &event {
                VtEvent::ProgramStatus(report) if report.state == ProgramState::Done => {
                    self.status.lock().has_done(report.id.as_deref())
                }
                _ => false,
            };
            status_changed |= self.status.lock().apply(&event);
            if let VtEvent::ProgramStatus(report) = &event
                && report.state == ProgramState::Done
                && !is_replay
                && !was_done
                && commands.notify_agent_finished
                && !(commands.notify_only_unfocused && self.focused.load(Ordering::Acquire))
            {
                done_reports.push(report.clone());
            }
            match &event {
                VtEvent::TitleChanged(title) => {
                    *self.vt_title.lock() = title.clone();
                    if is_replay {
                        if self.reported_title.lock().is_some() {
                            continue;
                        }
                    } else {
                        *self.reported_title.lock() = None;
                        clear_reported_title = false;
                    }
                }
                VtEvent::Semantic(SemanticMark::PromptStart { .. }) => {
                    if !is_replay {
                        clear_reported_title = true;
                    }
                }
                VtEvent::FullReset => {
                    if !is_replay {
                        clear_reported_title = true;
                    }
                }
                VtEvent::Semantic(SemanticMark::CommandExecuted) => {
                    commands.running = Some((Instant::now(), None));
                }
                VtEvent::ClipboardWrite { .. } if !self.clipboard.lock().writes => continue,
                VtEvent::Download { .. } if self.downloads_denied.load(Ordering::Acquire) => {
                    continue;
                }
                VtEvent::Bell if self.visual_bell.load(Ordering::Acquire) => {
                    *self.flash_since.lock() = Some(Instant::now());
                    self.mark_dirty();
                }
                VtEvent::ITerm2 { key, value } if key == "SetUserVar" => {
                    if let Some((name, value)) = value.as_deref().and_then(decode_user_var) {
                        self.user_vars.lock().insert(name, value);
                    }
                }
                VtEvent::ITerm2 { key, value } if key == "RemoteHost" => {
                    let reported = value.as_deref().and_then(RemoteHost::parse);
                    if let Some(host) = self.remote.lock().reported(reported, HostSource::ITerm2) {
                        out.push(Event::RemoteHostChanged(host));
                    }
                }
                VtEvent::PwdChanged(raw) => {
                    if let Some(mut cwd) = Cwd::parse(raw) {
                        let host = cwd.host.clone().map(|host| RemoteHost { user: None, host });
                        if let Some(host) = self.remote.lock().reported(host, HostSource::Osc7) {
                            out.push(Event::RemoteHostChanged(host));
                        }
                        let mut cached = self.cwd.lock();
                        if cwd.host.is_none() {
                            cwd.host = cached.as_ref().and_then(|c| c.host.clone());
                        }
                        *cached = Some(cwd);
                    }
                }
                VtEvent::ClipboardRead { target } => {
                    let mut clipboard = self.clipboard.lock();
                    let confirm = match clipboard.policy {
                        Osc52Read::Deny => None,
                        Osc52Read::Ask => Some(true),
                        Osc52Read::Allow => Some(false),
                    };
                    if let Some(confirm) = confirm
                        && clipboard.pending.len() < MAX_PENDING_CLIPBOARD_READS
                    {
                        clipboard.pending.push(*target);
                        out.push(Event::ClipboardReadRequest {
                            target: *target,
                            confirm,
                        });
                    }
                }
                VtEvent::CommandLine(line) => {
                    if let Some((_, command_line)) = &mut commands.running {
                        *command_line = Some(line.clone());
                    }
                }
                VtEvent::Semantic(SemanticMark::CommandFinished { exit_code, .. }) => {
                    if let Some((started, command_line)) = commands.running.take() {
                        let duration = started.elapsed();
                        let notify = commands.notify_after.is_some_and(|after| duration >= after)
                            && !(commands.notify_only_unfocused
                                && self.focused.load(Ordering::Acquire));
                        if notify {
                            out.push(command_notification(
                                *exit_code,
                                duration,
                                command_line.as_deref(),
                            ));
                        }
                        out.push(Event::CommandFinished {
                            exit_code: *exit_code,
                            duration,
                            command_line,
                        });
                    }
                }
                _ => {}
            }
            out.extend(Event::from_vt(event));
        }
        drop(commands);
        if clear_reported_title && self.reported_title.lock().take().is_some() {
            let vt_title = self.vt_title.lock().clone();
            out.push(Event::TitleChanged(vt_title));
        }
        if !done_reports.is_empty() {
            let pane_title = self.title();
            for report in &done_reports {
                out.push(agent_finished_notification(report, &pane_title));
            }
        }
        self.push_events(out);
        if status_changed {
            self.update_status(|_| true);
        }
    }

    fn finish_reading(&self) {
        *self.reader_done.lock() = true;
        self.reader_done_cv.notify_all();
    }

    /// Wait until the reader has parsed all output, at most `timeout`: processes the child
    /// left running in the background may keep the terminal open.
    fn wait_reader_done(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut done = self.reader_done.lock();
        while !*done {
            if self
                .reader_done_cv
                .wait_until(&mut done, deadline)
                .timed_out()
            {
                break;
            }
        }
    }

    fn fire_wakeup(&self) {
        if let Some(wakeup) = &*self.wakeup.read() {
            self.wakeups.fetch_add(1, Ordering::Relaxed);
            wakeup();
        }
    }

    /// Wake the frontend for queued events, coalesced until [`Session::poll_events`].
    fn notify(&self) {
        if !self.wakeup_pending.swap(true, Ordering::AcqRel) {
            self.fire_wakeup();
        }
    }

    /// Something visible changed: render again, and tell the frontend unless it was told
    /// since its last frame. Uses its own coalescing flag (`dirty_notified`) independent of
    /// `wakeup_pending`, so an event wakeup whose render pass already saw `render_dirty == false`
    /// cannot swallow the wakeup for subsequent output and leave `dirty_notified` stuck true.
    /// (`fill_frame` clears the flags in the same order before it looks: a change either makes
    /// that frame or wakes the frontend again.)
    fn mark_dirty(&self) {
        self.set_dirty();
        if !self.dirty_notified.swap(true, Ordering::SeqCst) {
            self.fire_wakeup();
        }
    }

    fn expect_output(&self) {
        self.dirty_notified.store(false, Ordering::SeqCst);
    }

    /// Both readers of the frames have something to draw. Wakes nobody.
    fn set_dirty(&self) {
        self.render_dirty.store(true, Ordering::SeqCst);
        self.watch_dirty.store(true, Ordering::SeqCst);
    }

    /// Queue an event that replaces one of its kind the frontend has not picked up yet
    /// (status snapshots, where only the latest matters).
    fn push_latest(&self, event: Event) {
        let kind = std::mem::discriminant(&event);
        let mut queue = self.events.lock();
        queue.retain(|queued| std::mem::discriminant(queued) != kind);
        queue.push(event);
        drop(queue);
        self.notify();
    }

    /// Report the pane status after `change` if it changed anything.
    fn update_status(&self, change: impl FnOnce(&mut StatusTracker) -> bool) -> bool {
        let mut status = self.status.lock();
        let changed = change(&mut status);
        if changed {
            let snapshot = status.snapshot();
            drop(status);
            self.push_latest(Event::StatusChanged(snapshot));
        }
        changed
    }

    /// The session was closed: nobody is listening any more.
    fn closed(&self) -> bool {
        self.wakeup.read().is_none()
    }

    fn push_events(&self, events: impl IntoIterator<Item = Event>) {
        let mut queue = self.events.lock();
        let before = queue.len();
        queue.extend(events);
        let added = queue.len() > before;
        drop(queue);
        if added {
            self.notify();
        }
    }

    /// Record the render-hold state after parsing; returns whether to render now.
    fn update_hold(&self, held: bool) -> bool {
        if !held && !self.holding.load(Ordering::Acquire) {
            return true;
        }
        let mut since = self.hold_since.lock();
        let render = match (held, *since) {
            (false, _) => {
                *since = None;
                true
            }
            (true, None) => {
                *since = Some(Instant::now());
                false
            }
            (true, Some(start)) => start.elapsed() >= RENDER_HOLD_TIMEOUT,
        };
        self.holding.store(since.is_some(), Ordering::Release);
        render
    }

    /// Whether a frame must wait: the program holds rendering (`held`, read under the
    /// terminal lock) and the hold has not timed out. A hold whose start is not recorded
    /// yet counts: a render thread that waited for the terminal lock gets it right after the
    /// first bytes of a repaint are parsed, and a frame built then shows the cleared,
    /// partly painted screen until the program releases the hold.
    fn frame_held(&self, held: bool) -> bool {
        held && self
            .hold_since
            .lock()
            .is_none_or(|start| start.elapsed() < RENDER_HOLD_TIMEOUT)
    }
}

/// What `fill_frame` needs. Locked only while rendering or changing the theme, so a render
/// thread never waits for input handling.
struct RenderSide {
    view: Option<RenderView>,
    theme: Theme,
    theme_dirty: bool,
    /// The link underline in the frame now, so it can be taken off again.
    hover_drawn: Option<HoverSpan>,
    /// The badge text, interpolated ([`Session::set_badge`]).
    badge: Option<String>,
    /// The background image the renderer was given.
    background_sent: Option<u64>,
    /// Last visible cursor cell, so cursor movement keeps a blinking cursor visible.
    last_cursor: Option<CellPoint>,
    /// With a second reader of the frames ([`Session::fill_watched`]).
    watched: Option<SharedFrame>,
}

impl RenderSide {
    /// The next frame has everything: it goes to a renderer that has nothing.
    fn start_again(&mut self) {
        if let Some(view) = &mut self.view {
            view.forget_images();
        }
        self.background_sent = None;
        self.theme_dirty = true;
    }
}

/// What one reader of a [`SharedFrame`] has: the last version, and the images.
#[derive(Default)]
pub struct FrameReader {
    version: u64,
    images: HashSet<u64>,
}

/// One frame for two readers: rendering takes the changes out of the terminal, so only one of
/// them can do it, and each one gets here what it does not have.
#[derive(Default)]
struct SharedFrame {
    frame: Frame,
    version: u64,
    /// The version that changed each row, and the last one that changed all.
    rows: Vec<u64>,
    all: u64,
    images: HashMap<u64, ImageData>,
    /// The reader of [`Session::fill_frame`].
    main: FrameReader,
}

impl SharedFrame {
    /// Takes over what the last rendering changed in `frame`.
    fn changed(&mut self) {
        self.version += 1;
        if self.frame.full_redraw {
            self.all = self.version;
        }
        self.rows.resize(self.frame.rows.len(), self.version);
        for (version, row) in self.rows.iter_mut().zip(&self.frame.rows) {
            if row.dirty {
                *version = self.version;
            }
        }
        for image in self.frame.new_images.drain(..) {
            self.images.insert(image.id, image);
        }
        for id in self.frame.dropped_images.drain(..) {
            self.images.remove(&id);
        }
    }

    /// Brings the frame of a reader (`None`: the first one) up to date. Returns whether it
    /// changed.
    fn give(&mut self, to: &mut Frame, reader: Option<&mut FrameReader>) -> bool {
        let reader = reader.unwrap_or(&mut self.main);
        if to.rows.is_empty() {
            *reader = FrameReader::default();
        }
        if reader.version == self.version {
            to.full_redraw = false;
            to.rows.iter_mut().for_each(|row| row.dirty = false);
            to.new_images.clear();
            to.dropped_images.clear();
            return false;
        }
        let from = &self.frame;
        let full = reader.version < self.all || to.rows.len() != from.rows.len();
        let mut rows = std::mem::take(&mut to.rows);
        rows.resize_with(from.rows.len(), Default::default);
        for ((to, from), version) in rows.iter_mut().zip(&from.rows).zip(&self.rows) {
            let dirty = full || *version > reader.version;
            if dirty {
                to.clone_from(from);
            }
            to.dirty = dirty;
        }
        *to = Frame {
            rows,
            cols: from.cols,
            cursor: from.cursor,
            background: from.background,
            background_opacity: from.background_opacity,
            overlays: from.overlays.clone(),
            images: from.images.clone(),
            new_images: (self.images.iter())
                .filter(|(id, _)| !reader.images.contains(id))
                .map(|(_, image)| image.clone())
                .collect(),
            dropped_images: (reader.images.iter())
                .filter(|id| !self.images.contains_key(id))
                .copied()
                .collect(),
            full_redraw: full,
            preedit: from.preedit.clone(),
            badge: from.badge.clone(),
            flash: from.flash,
            background_image: from.background_image,
            broadcast: from.broadcast,
            timestamps: from.timestamps.clone(),
        };
        reader.version = self.version;
        reader.images = self.images.keys().copied().collect();
        true
    }
}

/// Pointer and focus state, touched by input calls.
struct InputSide {
    focused: bool,
    /// Left button held for a selection gesture.
    selecting: bool,
    buttons_down: u8,
    /// Last pointer position, where precise scrolling reports its wheel events.
    pointer: (f32, f32),
    /// Fraction of a line left over from precise scrolling.
    scroll_remainder: f64,
    /// The view glides on after the fingers lifted ([`Session::scroll_glide_start`]).
    glide: Option<ScrollGlide>,
    /// Mouse reporting was on when the glide started. The glide ends when this changes.
    glide_reported: bool,
    /// Advances when the user scrolls, clicks or types: a [`Session::jump_to_message`] ends.
    moves: u64,
    links: Arc<LinkRules>,
    /// The link under the pointer, drawn underlined.
    hover: Option<Hit>,
    /// Clicks in a row (1 to 4), the last one's time and place.
    clicks: u8,
    last_click: Option<(Duration, CellPoint)>,
    /// A quadruple click selected a smart selection match; the rest of the gesture is
    /// ignored.
    smart_selected: bool,
    /// The selection drag asked for a block (Alt held).
    rectangle: bool,
    /// Fraction of a line left over from selection autoscroll ticks.
    autoscroll_remainder: f64,
    /// Text the input method is composing, with the caret as a byte offset.
    preedit: Option<(String, usize)>,
}

impl InputSide {
    fn end_glide(&mut self) {
        self.glide = None;
        self.moves += 1;
    }
}

/// A running terminal session. All methods take `&self`; it is `Send + Sync`, so it can be
/// shared (`Arc<Session>`) between the UI thread and a render thread.
pub struct Session {
    shared: Arc<Shared>,
    render: Mutex<RenderSide>,
    pointer: Mutex<InputSide>,
    cursor_blinking: AtomicBool,
    blink_on: AtomicBool,
    /// Advances when typing, focus or cursor movement forces a blinking cursor visible.
    blink_epoch: AtomicU64,
    input: Input,
    program: Program,
    /// The pane's size ([`Session::resize`]): the terminal grid and, while the pane shows
    /// timestamps, their column. Locked after the terminal, never before it.
    pane: Mutex<GridSize>,
    /// A tmux pane's view size: what its tmux client should make room for.
    tmux_view: Mutex<Option<(u16, u16)>>,
    epoch: Instant,
    double_click: Duration,
    /// Input went to the program (typing, a paste, [`Session::write`]).
    input_sent: AtomicBool,
    /// When that was last, in milliseconds since `epoch`.
    last_input: AtomicU64,
    /// The last size that [`Session::resize_pty`] gave to the PTY.
    sent_size: Mutex<Option<GridSize>>,
    /// Predictive echo overlay tracker for `tyttyy` sessions (Phase 3).
    predictive_echo: Mutex<PredictiveEcho>,
}

/// Where a session's program runs.
enum Program {
    /// Its own process on a PTY.
    Pty {
        master: PtyMaster,
        child: Arc<Child>,
    },
    /// A tmux pane, reached through the session running `tmux -CC` ([`crate::tmux`]).
    Tmux,
}

/// Feeds output into a session's terminal from another thread: a tmux pane's output,
/// arriving through its gateway.
#[derive(Clone)]
pub(crate) struct OutputSink(Weak<Shared>);

impl OutputSink {
    /// Parse `bytes` as the session's own reader would. Queries are not answered: tmux
    /// answers its panes'.
    pub(crate) fn feed(&self, mut bytes: &[u8]) {
        let Some(shared) = self.0.upgrade() else {
            return;
        };
        shared.output_arrived(bytes.len());
        while !bytes.is_empty() {
            let (used, _) = process_output(&shared, bytes, None, None);
            bytes = &bytes[used..];
        }
    }
}

impl Session {
    /// Start `config.command` (or the login shell) on a new PTY.
    pub fn spawn(config: SessionConfig, wakeup: Wakeup) -> Result<Self> {
        Self::spawn_inner(config, wakeup, None)
    }

    /// [`Session::spawn`] with the terminal contents of a [`Session::snapshot`] above the new
    /// program (restoring a session after a restart). A snapshot that does not decode
    /// (another engine version) is left out.
    pub fn spawn_restored(config: SessionConfig, wakeup: Wakeup, snapshot: &[u8]) -> Result<Self> {
        Self::spawn_inner(config, wakeup, Some(snapshot))
    }

    fn spawn_inner(config: SessionConfig, wakeup: Wakeup, snapshot: Option<&[u8]>) -> Result<Self> {
        if let (Some(conn), Some(sid)) = (config.tyttyy.clone(), config.tyttyy_session.clone()) {
            let role = if config.tyttyy_viewer {
                pytty_pty::tyttyy::Role::Viewer
            } else {
                pytty_pty::tyttyy::Role::Writer
            };
            let want_snapshot = snapshot.is_none();
            let pty = conn.attach(&sid, role, 0, false, want_snapshot)?;
            let grid = match pty
                .master
                .tyttyy_size()
                .filter(|s| s.cols > 0 && s.rows > 0)
            {
                Some(attached) => GridSize {
                    cols: attached.cols.max(1),
                    rows: attached.rows.max(1),
                    ..config.size
                },
                None => grid_in_pane(grid_size(&config), config.timestamps).0,
            };
            let resumed = snapshot.and_then(|snapshot| Vt::resume(snapshot).ok());
            let vt = configured_vt(&config, grid, resumed)?;
            let initial_replay = pty.master.take_initial_replay();
            return Self::on_pty_with_replay(config, wakeup, vt, pty, initial_replay, Some(grid));
        }

        let (size, _) = grid_in_pane(grid_size(&config), config.timestamps);
        let restored = snapshot.and_then(|snapshot| Vt::restore(snapshot).ok());
        let vt = configured_vt(&config, size, restored)?;
        let command = pty_command(&config);
        if let Some(conn) = &config.tyttyy {
            let cwd = config
                .cwd
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned());
            let mut tags = Vec::new();
            if config.daemon_tag != 0 {
                tags.push(("pytty_pane".to_owned(), config.daemon_tag.to_string()));
            }
            // Pass `config.command` directly so an empty command asks `tyttyy` to launch
            // the target host's own login shell rather than the client's local shell.
            let (_sid, pty) = conn.spawn_and_attach(
                None,
                &config.command,
                cwd.as_deref(),
                &config.env,
                pty_size(size),
                &tags,
            )?;
            return Self::on_pty(config, wakeup, vt, pty);
        }
        let through_daemon = config.daemon.as_ref().and_then(|daemon| {
            let spawned = daemon.spawn(&command, pty_size(size), config.daemon_tag);
            spawned
                .inspect_err(|err| {
                    log::warn!("the pty daemon could not start the program ({err}); it runs in the app and ends with it");
                })
                .ok()
        });
        let pty = match through_daemon {
            Some(pty) => pty,
            None => pytty_pty::spawn(&command, pty_size(size))?,
        };
        Self::on_pty(config, wakeup, vt, pty)
    }

    /// Show a session of `config.daemon` that runs without an app again (restoring after a
    /// restart): its program carries on where it was. The terminal has the contents the
    /// app that left gave the daemon ([`Session::detach`]) with the screen and the modes
    /// the program set ([`Vt::resume`]), then what the program wrote meanwhile. The grid
    /// keeps the size the program has (`config.size` only gives the cell size), and the
    /// pane adds the timestamp column only when the program is not on the alternate screen.
    /// After a crash, or when the contents do not decode, there are no contents: the
    /// terminal gets the screen and the modes that the last app reported
    /// ([`Child::report_modes`]), and the program is asked to redraw. Fails when the daemon
    /// does not have the session (any more) or it is attached elsewhere.
    pub fn attach(
        mut config: SessionConfig,
        wakeup: Wakeup,
        id: pytty_pty::SessionId,
    ) -> Result<Self> {
        let Some(daemon) = &config.daemon else {
            return Err(std::io::Error::other("no pty daemon to attach to").into());
        };
        let attached = daemon.attach(id)?;
        let size = attached.size;
        let grid = GridSize {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            ..config.size
        };
        let resumed = attached.snapshot.as_deref().and_then(|snapshot| {
            Vt::resume(snapshot)
                .inspect_err(|err| log::warn!("the screen of session {id} does not decode ({err}); the program is asked to repaint"))
                .ok()
        });
        let repaint = resumed.is_none();
        let mut vt = configured_vt(&config, grid, resumed)?;
        // Not for a resumed terminal: its snapshot is as new as the report or newer, and
        // the `ESC[?1049h` of the report would clear its alternate screen.
        if repaint && let Some(modes) = &attached.modes {
            vt.apply_modes(modes);
        }
        // The pane around the grid: with the timestamp column when `fit` shows it.
        let times = config.timestamps
            && !vt.alt_screen()
            && grid.cols.saturating_add(TIMESTAMP_COLUMNS) >= MIN_COLUMNS_WITH_TIMESTAMPS;
        config.size = GridSize {
            cols: grid.cols + if times { TIMESTAMP_COLUMNS } else { 0 },
            ..grid
        };
        if attached.truncated {
            log::info!(
                "session {id} wrote more while detached than the daemon keeps; the oldest of it is missing"
            );
        }
        let session = Self::on_pty(config, wakeup, vt, attached.pty)?;
        if repaint {
            session.nudge_size(size);
        }
        Ok(session)
    }

    /// Ask the program of a `tyttyy` session to repaint: `tyttyy` does not have the screen
    /// of a program that moved to it, and the next launch shows what `tyttyy` has.
    pub(crate) fn ask_repaint(&self) {
        if let Program::Pty { master, .. } = &self.program
            && let Some(size) = master.tyttyy_size()
        {
            self.nudge_size(size);
        }
    }

    /// A size change and back to `size` makes full-screen programs repaint (SIGWINCH).
    fn nudge_size(&self, size: PtySize) {
        if let Program::Pty { master, .. } = &self.program {
            let nudged = PtySize {
                rows: if size.rows > 1 { size.rows - 1 } else { 2 },
                ..size
            };
            let _ = master.resize(nudged).and_then(|()| master.resize(size));
        }
    }

    /// A session around a terminal with its program running.
    fn on_pty(config: SessionConfig, wakeup: Wakeup, vt: Vt, pty: pytty_pty::Pty) -> Result<Self> {
        Self::on_pty_with_replay(config, wakeup, vt, pty, Vec::new(), None)
    }

    fn on_pty_with_replay(
        mut config: SessionConfig,
        wakeup: Wakeup,
        vt: Vt,
        pty: pytty_pty::Pty,
        initial_replay: Vec<Vec<u8>>,
        attached_grid: Option<GridSize>,
    ) -> Result<Self> {
        let shared = if !initial_replay.is_empty() {
            let total_bytes: u64 = initial_replay.iter().map(|c| c.len() as u64).sum();
            let shared = configured_shared(vt, None, &config);
            shared
                .initial_replay_remaining
                .store(total_bytes, Ordering::Release);
            for chunk in &initial_replay {
                if !chunk.is_empty() {
                    let _ = process_output(&shared, chunk, None, None);
                }
            }
            shared.initial_replay_remaining.store(0, Ordering::Release);
            // Also without a record: the program can be idle after work that no client saw.
            if let Some((kept, time)) = pty.master.tyttyy_kept_status() {
                shared.work_time.store(time, Ordering::Release);
                let kept = kept.and_then(from_tyttyy_report);
                shared.update_status(|status| status.resume(kept.as_ref()));
            }
            *shared.wakeup.write() = Some(wakeup);
            shared
        } else {
            let shared = configured_shared(vt, Some(wakeup), &config);
            shared
                .initial_replay_remaining
                .store(pty.master.initial_replay_bytes(), Ordering::Release);
            shared
        };
        if let Some(grid) = attached_grid {
            let alt = shared.alt_screen.load(Ordering::Acquire);
            let times = config.timestamps
                && !alt
                && grid.cols.saturating_add(TIMESTAMP_COLUMNS) >= MIN_COLUMNS_WITH_TIMESTAMPS;
            config.size = GridSize {
                cols: grid.cols + if times { TIMESTAMP_COLUMNS } else { 0 },
                ..grid
            };
        }
        let input = Input::pty(pty.writer)?;
        let child = Arc::new(pty.child);
        let modes = child.session().is_some().then(|| ModeReporter {
            child: child.clone(),
            sent: None,
        });
        let pipeline = Arc::new(Pipeline::new(shared.clone(), input.clone(), modes));
        spawn_thread("pytty-pty-reader", move || pipeline.read_loop(pty.reader))?;
        spawn_thread("pytty-child-wait", {
            let shared = shared.clone();
            let child = child.clone();
            move || {
                if let Ok(status) = child.wait() {
                    *shared.ended_at.lock() = Some(Instant::now());
                    // Report the exit after the child's last output, so its final title,
                    // notifications and text arrive first.
                    shared.wait_reader_done(EXIT_DRAIN_TIMEOUT);
                    shared.update_status(StatusTracker::program_ended);
                    if shared.reported_title.lock().take().is_some() {
                        let vt_title = shared.vt_title.lock().clone();
                        shared.push_events([Event::TitleChanged(vt_title)]);
                    }
                    shared.push_events([Event::ChildExited(status)]);
                }
            }
        })?;

        let program = Program::Pty {
            master: pty.master,
            child,
        };
        Self::assemble(config, shared, input, program)
    }

    /// A session showing tmux pane `pane` of the client behind `gateway`: no process of its
    /// own. Output arrives through the gateway ([`Session::output_sink`]), keys go to tmux
    /// as `send-keys`, and tmux decides its size ([`Session::set_tmux_size`]).
    pub(crate) fn spawn_tmux_pane(
        config: SessionConfig,
        wakeup: Wakeup,
        gateway: Arc<Gateway>,
        pane: u32,
    ) -> Result<Self> {
        let vt = configured_vt(&config, grid_size(&config), None)?;
        let shared = configured_shared(vt, Some(wakeup), &config);
        // Nothing to wait for: output comes from the gateway.
        shared.finish_reading();
        let (input, keys) = Input::queued();
        spawn_thread("pytty-tmux-keys", move || {
            for chunk in keys {
                if let Some(delay) = chunk.delay {
                    std::thread::sleep(delay);
                }
                gateway.send_keys(pane, &chunk.bytes);
            }
        })?;
        Self::assemble(config, shared, input, Program::Tmux)
    }

    fn assemble(
        config: SessionConfig,
        shared: Arc<Shared>,
        input: Input,
        program: Program,
    ) -> Result<Self> {
        shared
            .triggers
            .set(config.triggers.clone(), Arc::downgrade(&shared), &input);
        let pane = grid_size(&config);
        Ok(Self {
            render: Mutex::new(RenderSide {
                view: None,
                theme: config.theme,
                theme_dirty: true,
                hover_drawn: None,
                badge: None,
                background_sent: None,
                watched: None,
                last_cursor: None,
            }),
            pointer: Mutex::new(InputSide {
                focused: true,
                selecting: false,
                buttons_down: 0,
                pointer: (0.0, 0.0),
                scroll_remainder: 0.0,
                glide: None,
                glide_reported: false,
                moves: 0,
                links: config.link_rules,
                hover: None,
                clicks: 0,
                last_click: None,
                smart_selected: false,
                rectangle: false,
                autoscroll_remainder: 0.0,
                preedit: None,
            }),
            cursor_blinking: AtomicBool::new(false),
            blink_on: AtomicBool::new(true),
            blink_epoch: AtomicU64::new(0),
            shared,
            input,
            program,
            pane: Mutex::new(pane),
            tmux_view: Mutex::new(None),
            epoch: Instant::now(),
            double_click: config.double_click,
            input_sent: AtomicBool::new(false),
            last_input: AtomicU64::new(0),
            sent_size: Mutex::new(None),
            predictive_echo: Mutex::new(PredictiveEcho::new(config.predictive_echo_ms)),
        })
    }

    /// Where a tmux pane's output goes ([`crate::tmux::Gateway::open_pane`]).
    pub(crate) fn output_sink(&self) -> OutputSink {
        OutputSink(Arc::downgrade(&self.shared))
    }

    /// The tmux client running on this session's PTY, while control mode is on.
    pub(crate) fn tmux_gateway(&self) -> Option<Arc<Gateway>> {
        self.shared.tmux.lock().clone()
    }

    /// A tmux pane's view size, once the frontend sized it.
    pub(crate) fn tmux_view_size(&self) -> Option<(u16, u16)> {
        *self.tmux_view.lock()
    }

    /// A tmux pane's grid, as tmux lays it out.
    pub(crate) fn set_tmux_size(&self, cols: u16, rows: u16) {
        let mut vt = self.shared.vt.lock();
        let size = vt.size();
        if (size.cols, size.rows) == (cols.max(1), rows.max(1)) {
            return;
        }
        let _ = vt.resize(GridSize {
            cols: cols.max(1),
            rows: rows.max(1),
            ..size
        });
        drop(vt);
        self.shared.mark_dirty();
    }

    /// Release this client's ownership of the shared PTY size (for example, while showing
    /// a preview or conversation view, or when the surface is dropped). For `tyttyy`
    /// sessions, align the local VT grid with the server size without sending a resize.
    pub fn release_size(&self) {
        *self.sent_size.lock() = None;
        let server = match &self.program {
            Program::Pty { master, .. } => {
                master.clear_tyttyy_size();
                master.tyttyy_size().filter(|s| s.cols > 0 && s.rows > 0)
            }
            Program::Tmux => None,
        };
        if let Some(server) = server {
            let mut vt = self.shared.vt.lock();
            let cur = vt.size();
            let target = GridSize {
                cols: server.cols.max(1),
                rows: server.rows.max(1),
                ..cur
            };
            let changed = cur.cols != target.cols || cur.rows != target.rows;
            if changed {
                let _ = vt.resize(target);
            }
            drop(vt);
            if changed {
                self.shared.mark_dirty();
            }
        }
    }

    /// Reclaim the shared PTY size using the last size pushed by this client, if any.
    pub fn reclaim_size(&self) {
        // Drop the lock before calling `take_size` to avoid re-locking `sent_size`.
        let size = *self.sent_size.lock();
        if let Some(size) = size {
            self.take_size(size);
        }
    }

    /// Another program can show the same tyttyy session, in its own size: the program has the
    /// size of the one that the user uses.
    fn take_size(&self, size: GridSize) {
        if self.tyttyy_running_identity().is_some()
            && let Err(err) = self.resize_pty(Some(size))
        {
            log::debug!("the size of the session: {err}");
        }
    }

    /// Before input of the user goes to the program. The server does not tell when another
    /// client changes the size. The user cannot be at two devices at once, so the first input
    /// after a pause takes the size back; the size it has already changes nothing there.
    fn user_input(&self) {
        const PAUSE: u64 = 1000;
        self.input_sent.store(true, Ordering::Release);
        let now = self.epoch.elapsed().as_millis() as u64;
        let last = self.last_input.swap(now, Ordering::Relaxed);
        if now.saturating_sub(last) >= PAUSE {
            // Reclaim even if the window is unfocused (e.g. scrolling an unfocused desktop
            // window): preview and conversation views clear `sent_size`.
            self.reclaim_size();
        }
    }

    /// Send raw bytes to the child. Not while it runs tmux control mode, where input is
    /// tmux commands.
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.user_input();
            self.send(bytes.to_vec(), InputSource::User);
        }
    }

    /// Send composed multi-line text from the Composer panel. When `submit` is true and
    /// `text` is sent as a bracketed paste, the Enter key is queued with a short pause on the
    /// writer thread so TUI editors finish handling the paste burst before submitting.
    pub fn send_composer(&self, text: &str, submit: bool) -> Result<()> {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.exit_copy_mode();
        // Before the bytes: the program can answer them at once, and that result is new.
        if submit || !normalized.is_empty() {
            self.end_seen(StatusTracker::seen);
        }
        let bracketed = { self.shared.vt.lock().bracketed_paste() };
        if !normalized.is_empty() {
            self.paste_inner(&normalized, true)?;
        }
        if submit {
            if self.tmux_gateway().is_some() {
                return Ok(());
            }
            let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
            let mut enter_bytes = Vec::new();
            let changed = {
                let mut vt = self.shared.vt.lock();
                vt.encode_key(&enter, &mut enter_bytes)?;
                if enter_bytes.is_empty() {
                    enter_bytes.push(b'\r');
                }
                let scrolled = normalized.is_empty() && vt.scroll_to_bottom();
                let deselected = end_selection(&mut vt);
                scrolled || deselected
            };
            if normalized.is_empty() {
                self.scroll_glide_stop();
            }
            self.user_input();
            if bracketed && !normalized.is_empty() {
                if self.shared.tmux.lock().is_none() {
                    self.input
                        .send_after(enter_bytes, Duration::from_millis(50));
                }
            } else {
                self.send(enter_bytes, InputSource::User);
            }
            if changed || !normalized.is_empty() {
                self.shared.mark_dirty();
            }
        }
        Ok(())
    }

    /// Bytes that answer the program (focus reports, clipboard reads): not input of the
    /// user ([`Session::had_input`]), and only one of the clients of a `tyttyy` session sends it.
    /// Not mouse reports: those are what the user does.
    fn reply(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.send(bytes.to_vec(), InputSource::Terminal);
        }
    }

    /// [`Session::write`] without a copy.
    fn send(&self, bytes: Vec<u8>, source: InputSource) {
        if self.shared.tmux.lock().is_none() {
            if let Program::Pty { master, .. } = &self.program
                && let Some(echo) = master.tyttyy_echo_state()
            {
                // Held while the bytes go out, so the places are in the order of the bytes.
                let mut pe = self.predictive_echo.lock();
                pe.set_echo_enabled(echo.echo_enabled);
                let end = self.input.sent() + bytes.len() as u64;
                pe.on_input(end, &bytes, source == InputSource::User, Instant::now());
                self.input.send_from(bytes, source);
                let shows = pe.wants_line();
                drop(pe);
                if shows {
                    // No output comes soon that would wake the renderer.
                    self.shared.mark_dirty();
                }
                return;
            }
            self.input.send_from(bytes, source);
        }
    }

    /// If backed by `tyttyy`, return `(host, session_id)`.
    pub fn tyttyy_identity(&self) -> Option<(String, String)> {
        let Program::Pty { master, .. } = &self.program else {
            return None;
        };
        master.tyttyy_identity()
    }

    /// The connection to the `tyttyy` that has the session, and its id there: for requests about
    /// the session, which wait and so are not for the UI thread.
    pub fn tyttyy_connection(&self) -> Option<(Arc<pytty_pty::tyttyy::TyttyyConnection>, String)> {
        let Program::Pty { master, .. } = &self.program else {
            return None;
        };
        master.tyttyy_connection()
    }

    /// If backed by a live (not yet exited) `tyttyy` session, return `(host, session_id)`.
    pub fn tyttyy_running_identity(&self) -> Option<(String, String)> {
        let Program::Pty { master, child, .. } = &self.program else {
            return None;
        };
        if child.exit_status().is_some() {
            return None;
        }
        master.tyttyy_identity()
    }

    /// The `(host, session_id)` that a save writes: of a live `tyttyy` session, and also of an
    /// ended one on another machine. Without it a restore would not know the machine, and
    /// would open a shell of this computer in the place of the pane.
    pub(crate) fn tyttyy_saved_identity(&self) -> Option<(String, String)> {
        let ended = || self.tyttyy_identity().filter(|(host, _)| host != "local");
        self.tyttyy_running_identity().or_else(ended)
    }

    /// Leave a running `tyttyy` session alive and detach this client pane from it.
    pub(crate) fn detach_tyttyy(&self) -> Option<(String, String)> {
        let identity = self.tyttyy_running_identity()?;
        let Program::Pty { child, .. } = &self.program else {
            return None;
        };
        child.stop_reading();
        self.shared.wait_reader_done(DETACH_READ_TIMEOUT);
        *self.shared.wakeup.write() = None;
        self.shared.triggers.stop();
        match child.detach(None) {
            Ok(()) => Some(identity),
            Err(err) => {
                log::warn!(
                    "tyttyy session {}/{} could not be detached ({err}); closing it",
                    identity.0,
                    identity.1
                );
                None
            }
        }
    }

    /// Override measured RTT (in ms) for predictive echo tests.
    pub fn set_simulated_rtt_ms(&self, rtt_ms: u32) {
        self.predictive_echo.lock().set_rtt_ms(rtt_ms);
        self.shared.set_dirty();
    }

    /// Return current predictive echo overlay text, if active.
    pub fn predictive_echo_text(&self) -> Option<String> {
        let line = self.shared.vt.lock().text_before_cursor();
        let mut echo = self.predictive_echo.lock();
        let overlay = echo.overlay(line.as_deref(), Instant::now())?;
        Some(overlay.text[..overlay.caret].to_owned())
    }

    /// If backed by `tyttyy`, whether this client types (`Writer`) or only watches.
    pub fn tyttyy_role(&self) -> Option<pytty_pty::tyttyy::Role> {
        let Program::Pty { master, .. } = &self.program else {
            return None;
        };
        master.tyttyy_echo_state().map(|state| state.role)
    }

    /// Take over writer role on a `tyttyy` session.
    pub fn tyttyy_takeover_writer(&self) -> std::io::Result<()> {
        let Program::Pty { master, .. } = &self.program else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "not a tyttyy session",
            ));
        };
        master.tyttyy_takeover_writer()
    }

    /// Reconnect the underlying `tyttyy` transport and resume active sessions.
    pub fn tyttyy_reconnect(&self) -> std::io::Result<()> {
        let Program::Pty { master, .. } = &self.program else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "not a tyttyy session",
            ));
        };
        master.tyttyy_reconnect()
    }

    /// Whether the terminal is on the primary screen with kitty keyboard flags off.
    pub fn is_primary_legacy_keys(&self) -> bool {
        let vt = self.shared.vt.lock();
        !vt.alt_screen() && !vt.kitty_keyboard_active()
    }

    /// Send bytes from a send-to-terminal keybinding as user-typed input. Ignores tmux
    /// control-mode gateway panes, scrolls the viewport to the bottom, stops scroll glide,
    /// clears any active selection, marks input sent, and marks the session dirty when the
    /// viewport or selection changed.
    pub fn send_typed_bytes(&self, bytes: &[u8]) -> bool {
        if self.tmux_gateway().is_some() || bytes.is_empty() {
            return false;
        }
        let changed = {
            let mut vt = self.shared.vt.lock();
            let scrolled = vt.scroll_to_bottom();
            let deselected = end_selection(&mut vt);
            scrolled || deselected
        };
        self.scroll_glide_stop();
        self.user_input();
        // Before the bytes: the program can answer them at once, and that result is new.
        self.end_seen(StatusTracker::seen);
        self.send(bytes.to_vec(), InputSource::User);
        if changed {
            self.shared.mark_dirty();
        }
        true
    }

    /// Encode and send a key event (when no keybinding claimed it). Returns whether
    /// anything was sent. Typing scrolls the viewport back to the bottom and ends the
    /// selection.
    pub fn key(&self, event: &KeyEvent) -> Result<bool> {
        // In tmux control mode the pane takes no typing; Escape detaches, as in iTerm2.
        if let Some(gateway) = self.tmux_gateway() {
            if event.code == KeyCode::Escape && event.action == KeyAction::Press {
                self.user_input();
                gateway.send("detach-client", crate::tmux::Request::Ignore);
            }
            return Ok(true);
        }
        let mut bytes = Vec::new();
        let (pressed, changed) = {
            let mut vt = self.shared.vt.lock();
            vt.encode_key(event, &mut bytes)?;
            let pressed = !bytes.is_empty() && event.action != KeyAction::Release;
            let scrolled = pressed && vt.scroll_to_bottom();
            // A modifier alone can send bytes (kitty keyboard protocol), but it also starts
            // the chord that copies the selection.
            let deselected = pressed && !event.code.is_modifier() && end_selection(&mut vt);
            (pressed, scrolled || deselected)
        };
        if bytes.is_empty() {
            return Ok(false);
        }
        if pressed {
            self.scroll_glide_stop();
            if !event.code.is_modifier() {
                self.reset_cursor_blink();
            }
        }
        self.user_input();
        // Before the bytes: the program can answer them at once, and that result is new. A
        // modifier alone or a release is no typing: Alt+Tab to another application sends it.
        if pressed && !event.code.is_modifier() {
            self.end_seen(StatusTracker::seen);
        }
        self.send(bytes, InputSource::User);
        // The echo renders when it arrives; only a moved view or an ended selection needs a
        // frame now.
        if changed {
            self.shared.mark_dirty();
        }
        Ok(true)
    }

    /// Paste text: bracketed if the program asked for it, newlines as carriage returns
    /// otherwise, unsafe control bytes stripped. Text that could run commands is not sent.
    pub fn paste(&self, text: &str) -> Result<PasteOutcome> {
        self.paste_inner(text, false)
    }

    /// Start copy mode: keys move a cursor over the screen and history and select, vim
    /// style ([`pytty_vt::Vt::copy_mode_key`]), until `y` copies or Escape ends it. Returns
    /// whether it started.
    pub fn enter_copy_mode(&self) -> bool {
        let started = self.shared.vt.lock().enter_copy_mode();
        if started {
            self.shared.copy_mode.store(true, Ordering::Release);
            self.shared.mark_dirty();
        }
        started
    }

    pub fn copy_mode(&self) -> bool {
        self.shared.copy_mode.load(Ordering::Acquire)
    }

    pub fn exit_copy_mode(&self) {
        if self.shared.copy_mode.swap(false, Ordering::AcqRel) {
            self.shared.vt.lock().exit_copy_mode();
            self.shared.mark_dirty();
        }
    }

    /// What a key does in copy mode; `None` when it is off and the key is the program's.
    pub fn copy_mode_key(&self, event: &KeyEvent) -> Option<CopyModeKey> {
        if !self.copy_mode() {
            return None;
        }
        let outcome = {
            let mut vt = self.shared.vt.lock();
            let outcome = vt.copy_mode_key(event);
            self.shared
                .copy_mode
                .store(vt.copy_mode(), Ordering::Release);
            outcome
        };
        self.shared.mark_dirty();
        Some(outcome)
    }

    /// Mark the pane as getting broadcast input ([`pytty_frame::Frame::broadcast`]); the
    /// workspace keeps it current.
    pub fn set_broadcasting(&self, on: bool) {
        if self.shared.broadcast.swap(on, Ordering::AcqRel) != on {
            self.shared.mark_dirty();
        }
    }

    /// Show when each row was written, in a column beside it (iTerm2's Show Timestamps).
    /// The next [`Session::fill_frame`] gives the grid its new width.
    pub fn set_timestamps(&self, on: bool) {
        if self.shared.timestamps.swap(on, Ordering::AcqRel) != on {
            self.shared.mark_dirty();
        }
    }

    pub fn timestamps(&self) -> bool {
        self.shared.timestamps.load(Ordering::Acquire)
    }

    /// Show or hide prompt marks in the left gutter (`OverlayKind::PromptMark`).
    pub fn set_prompt_marks(&self, on: bool) {
        if self.shared.prompt_marks.swap(on, Ordering::AcqRel) != on {
            self.shared.mark_dirty();
        }
    }

    pub fn prompt_marks(&self) -> bool {
        self.shared.prompt_marks.load(Ordering::Acquire)
    }

    /// Mark the rows that repeat the time of the row above (`terminal.timestamp_repeat_mark`;
    /// [`pytty_frame::Timestamps::repeat_mark`]).
    pub fn set_timestamp_repeat_mark(&self, on: bool) {
        if self.shared.timestamp_repeat_mark.swap(on, Ordering::AcqRel) != on {
            self.shared.mark_dirty();
        }
    }

    /// When the visible rows were written, formatted in local time: (viewport row, text)
    /// for the rows output went over. Times are kept whether or not they are shown.
    pub fn row_timestamps(&self) -> Vec<(u16, String)> {
        let times = self.shared.vt.lock().row_times();
        crate::timestamps::format_rows(times)
    }

    /// Whether [`Session::paste`] would take `text` without asking.
    pub fn paste_is_safe(&self, text: &str) -> bool {
        self.shared.vt.lock().paste_is_safe(text)
    }

    /// Paste after the user confirmed a [`PasteOutcome::NeedsConfirmation`].
    pub fn paste_unchecked(&self, text: &str) -> Result<()> {
        self.paste_inner(text, true).map(|_| ())
    }

    fn paste_inner(&self, text: &str, allow_unsafe: bool) -> Result<PasteOutcome> {
        let bytes = {
            let mut vt = self.shared.vt.lock();
            match vt.paste(text, allow_unsafe) {
                Ok(()) => {}
                Err(pytty_vt::Error::UnsafePaste) => return Ok(PasteOutcome::NeedsConfirmation),
                Err(err) => return Err(err.into()),
            }
            vt.scroll(Scroll::Bottom);
            vt.take_replies()
        };
        self.scroll_glide_stop();
        self.reset_cursor_blink();
        self.write(&bytes);
        self.shared.mark_dirty();
        Ok(PasteOutcome::Pasted)
    }

    /// Route a mouse event: to the program if it enabled mouse reporting (Shift overrides),
    /// otherwise to selection (left button) and scrollback (wheel). A button press that goes
    /// to the program ends the selection.
    pub fn mouse(&self, event: &MouseEvent) -> Result<MouseOutcome> {
        let mut input = self.pointer.lock();
        input.pointer = (event.x, event.y);
        if let Some(bit) = event.button.and_then(button_bit) {
            match event.action {
                MouseAction::Press => {
                    input.buttons_down |= bit;
                    input.end_glide();
                }
                MouseAction::Release => input.buttons_down &= !bit,
                MouseAction::Motion => {}
            }
        }
        let mut vt = self.shared.vt.lock();
        let mut deselected = false;
        let outcome = if vt.mouse_tracking() && !event.mods.contains(Mods::SHIFT) {
            let mut bytes = Vec::new();
            vt.encode_mouse(event, input.buttons_down != 0, &mut bytes)?;
            self.write(&bytes);
            let button_press =
                event.action == MouseAction::Press && event.button.and_then(button_bit).is_some();
            deselected = button_press && end_selection(&mut vt);
            MouseOutcome::Reported
        } else {
            self.local_mouse(&mut vt, &mut input, event)?
        };
        drop(vt);
        drop(input);
        if deselected || matches!(outcome, MouseOutcome::Selection | MouseOutcome::Scrolled) {
            self.shared.mark_dirty();
        }
        Ok(outcome)
    }

    /// Scroll by `lines` (negative scrolls up into history), fractions allowed for precise
    /// trackpad scrolling; they accumulate until a whole line is reached. Routed like wheel
    /// events: wheel reports at the last pointer position when the program enabled mouse
    /// reporting, arrow keys on the alternate screen with DECSET 1007, otherwise the
    /// viewport scrolls. Ends a glide.
    pub fn scroll_lines(&self, lines: f64) -> Result<MouseOutcome> {
        if !lines.is_finite() {
            return Ok(MouseOutcome::Ignored);
        }
        let mut input = self.pointer.lock();
        input.end_glide();
        let mut vt = self.shared.vt.lock();
        let (outcome, _) = self.scroll_precise(&mut input, &mut vt, lines)?;
        drop(vt);
        drop(input);
        if outcome == MouseOutcome::Scrolled {
            self.shared.mark_dirty();
        }
        Ok(outcome)
    }

    /// [`Session::scroll_lines`] after its checks. Also tells whether whole lines were due
    /// but the view did not move: the top or the bottom of the scrollback.
    fn scroll_precise(
        &self,
        input: &mut InputSide,
        vt: &mut Vt,
        lines: f64,
    ) -> Result<(MouseOutcome, bool)> {
        let total = input.scroll_remainder + lines;
        let whole = total.trunc();
        input.scroll_remainder = total - whole;
        // Far more lines than any screen; also keeps the cast exact.
        let whole = whole.clamp(-1e6, 1e6) as isize;
        if whole == 0 {
            return Ok((MouseOutcome::Ignored, false));
        }
        if vt.mouse_tracking() {
            // The terminal can be smaller now than where the pointer was, for example above the
            // keyboard of a phone. A report from outside of it is not sent.
            let size = vt.size();
            let inside = |at: f32, padding: u32, cells: u16, cell: u32| {
                let start = padding as f32;
                at.clamp(start, start + (u32::from(cells) * cell).max(1) as f32 - 1.0)
            };
            let x = inside(input.pointer.0, size.padding_x, size.cols, size.cell_width);
            let y = inside(input.pointer.1, size.padding_y, size.rows, size.cell_height);
            let wheel = MouseEvent {
                action: MouseAction::Press,
                button: Some(if whole < 0 {
                    MouseButton::WheelUp
                } else {
                    MouseButton::WheelDown
                }),
                mods: Mods::empty(),
                x,
                y,
            };
            let mut bytes = Vec::new();
            for _ in 0..whole.unsigned_abs() {
                vt.encode_mouse(&wheel, input.buttons_down != 0, &mut bytes)?;
            }
            self.write(&bytes);
            return Ok((MouseOutcome::Reported, false));
        }
        let top = vt.viewport_top();
        let outcome = self.wheel(vt, whole)?;
        Ok((
            outcome,
            outcome == MouseOutcome::Scrolled && vt.viewport_top() == top,
        ))
    }

    /// The program gets wheel scrolling as mouse reports: a frontend scales touchpad
    /// motion for the scrollback only, as the program chooses its own speed.
    pub fn wheel_reported(&self) -> bool {
        self.shared.vt.lock().mouse_tracking()
    }

    /// The program has the whole screen (the alternate screen), as an editor or a pager.
    pub fn is_full_screen(&self) -> bool {
        self.shared.alt_screen.load(Ordering::Acquire)
    }

    /// Start a glide after the fingers lifted from a touchpad, from their velocity in lines
    /// per second (negative: up). The view then slows down as in GTK. Returns whether a
    /// glide started: not below 4 lines per second. Call [`Session::scroll_glide_tick`] on
    /// each frame until it returns `false`.
    pub fn scroll_glide_start(&self, lines_per_second: f64) -> bool {
        let mut input = self.pointer.lock();
        input.glide_reported = self.shared.vt.lock().mouse_tracking();
        input.glide = ScrollGlide::start(lines_per_second);
        input.glide.is_some()
    }

    /// Scroll for the `dt` since the last frame of the glide, routed as
    /// [`Session::scroll_lines`]: with mouse reporting, one wheel report for each whole
    /// line. Returns whether to keep ticking: `false` when the glide slowed down, reached
    /// the top or the bottom of the scrollback, mouse reporting turned on or off, `dt` was
    /// longer than 250 ms (the frame clock had stopped), or input ended it (a precise
    /// scroll, a button press, a key press that sends bytes, a paste, a scroll).
    pub fn scroll_glide_tick(&self, dt: Duration) -> Result<bool> {
        let mut input = self.pointer.lock();
        let Some(mut glide) = input.glide.take() else {
            return Ok(false);
        };
        let mut vt = self.shared.vt.lock();
        if vt.mouse_tracking() != input.glide_reported {
            return Ok(false);
        }
        let lines = glide.advance(dt);
        let (outcome, at_edge) = self.scroll_precise(&mut input, &mut vt, lines)?;
        if at_edge {
            input.scroll_remainder = 0.0;
        }
        let keep = !at_edge && !glide.finished();
        if keep {
            input.glide = Some(glide);
        }
        drop(vt);
        drop(input);
        if outcome == MouseOutcome::Scrolled {
            self.shared.mark_dirty();
        }
        Ok(keep)
    }

    /// End a glide (the fingers touched the touchpad again).
    pub fn scroll_glide_stop(&self) {
        self.pointer.lock().end_glide();
    }

    /// A selection drag left the pointer above or below the pane, where the view should
    /// scroll (iTerm2, Ghostty): call [`Session::selection_autoscroll_tick`] every
    /// [`SELECTION_AUTOSCROLL_INTERVAL`] until it returns `false`. Check after each
    /// [`MouseOutcome::Selection`]; the pointer standing still outside sends no events.
    pub fn selection_autoscrolling(&self) -> bool {
        let input = self.pointer.lock();
        let vt = self.shared.vt.lock();
        autoscroll_wanted(&vt, &input).is_some()
    }

    /// Scroll the view toward the pointer outside the pane (faster the farther out it is)
    /// and extend the selection to the pointer's row in the scrolled view. Returns whether
    /// to keep ticking: `false` once the button is up, the pointer is back inside, or the
    /// screen has no scrollback (the alternate screen).
    pub fn selection_autoscroll_tick(&self) -> Result<bool> {
        let mut input = self.pointer.lock();
        let mut vt = self.shared.vt.lock();
        let Some(up) = autoscroll_wanted(&vt, &input) else {
            input.autoscroll_remainder = 0.0;
            return Ok(false);
        };
        let size = vt.size();
        let (x, y) = input.pointer;
        let outside = if up {
            -y
        } else {
            y - size.surface_height() as f32
        };
        let rows = (outside.max(0.0) / size.cell_height.max(1) as f32).floor() + 1.0;
        let total = input.autoscroll_remainder + f64::from(rows) * AUTOSCROLL_LINES_PER_ROW;
        let lines = total.trunc().min(f64::from(size.rows.max(1)));
        input.autoscroll_remainder = (total - lines).min(1.0);
        if lines < 1.0 {
            return Ok(true);
        }
        let before = (vt.viewport_top(), vt.selection_range());
        let keep = vt.selection_autoscroll_tick(
            cell_at(size, x, y),
            (f64::from(x), f64::from(y)),
            input.rectangle,
            // Whole lines, at most a screen.
            lines as usize,
        )?;
        let moved = before != (vt.viewport_top(), vt.selection_range());
        drop(vt);
        drop(input);
        if moved {
            self.shared.mark_dirty();
        }
        Ok(keep)
    }

    /// Wheel scrolling when the program does not report the mouse: arrow keys for
    /// full-screen programs that asked for them (DECSET 1007), else the viewport.
    fn wheel(&self, vt: &mut Vt, lines: isize) -> Result<MouseOutcome> {
        if vt.alternate_scroll() {
            let code = if lines < 0 {
                KeyCode::ArrowUp
            } else {
                KeyCode::ArrowDown
            };
            let mut bytes = Vec::new();
            for _ in 0..lines.unsigned_abs() {
                vt.encode_key(&KeyEvent::press(code, Mods::empty()), &mut bytes)?;
            }
            self.write(&bytes);
            Ok(MouseOutcome::Reported)
        } else {
            vt.scroll(Scroll::Lines(lines));
            Ok(MouseOutcome::Scrolled)
        }
    }

    fn local_mouse(
        &self,
        vt: &mut Vt,
        input: &mut InputSide,
        event: &MouseEvent,
    ) -> Result<MouseOutcome> {
        let at = cell_at(vt.size(), event.x, event.y);
        let pos = (f64::from(event.x), f64::from(event.y));
        Ok(match (event.action, event.button) {
            (MouseAction::Press, Some(MouseButton::WheelUp)) => self.wheel(vt, -WHEEL_LINES)?,
            (MouseAction::Press, Some(MouseButton::WheelDown)) => self.wheel(vt, WHEEL_LINES)?,
            (MouseAction::Press, Some(MouseButton::Left)) => {
                let now = self.epoch.elapsed();
                vt.selection_press(at, pos, now, self.double_click)?;
                input.selecting = true;
                input.smart_selected = false;
                input.rectangle = false;
                input.autoscroll_remainder = 0.0;
                // Word and line selection are the engine's; the fourth click in a row
                // selects the smart selection match under the pointer, or the surrounding
                // non-whitespace token when no rule matches.
                let repeated = input.last_click.is_some_and(|(time, cell)| {
                    now.saturating_sub(time) <= self.double_click && cell == at
                });
                input.clicks = if repeated { input.clicks % 4 + 1 } else { 1 };
                input.last_click = Some((now, at));
                if input.clicks == 4 {
                    let cwd = Cwd::reported(vt);
                    let span = links::hit_test(vt, at, &input.links, cwd.as_ref(), false)
                        .map(|hit| (hit.start, hit.end))
                        .or_else(|| links::non_whitespace_span(vt, at));
                    if let Some((start, end)) = span {
                        vt.select_cells(start, end, false)?;
                        input.smart_selected = true;
                    }
                }
                MouseOutcome::Selection
            }
            (MouseAction::Motion, _) if input.selecting => {
                if !input.smart_selected {
                    input.rectangle = event.mods.contains(Mods::ALT);
                    vt.selection_drag(at, pos, input.rectangle)?;
                }
                MouseOutcome::Selection
            }
            (MouseAction::Release, Some(MouseButton::Left)) if input.selecting => {
                vt.selection_release(Some(at))?;
                input.selecting = false;
                MouseOutcome::Selection
            }
            _ => MouseOutcome::Ignored,
        })
    }

    /// Tell the session whether its view has keyboard focus (reported to programs that
    /// asked; the cursor is drawn hollow while unfocused).
    pub fn focus(&self, focused: bool) {
        self.pointer.lock().focused = focused;
        self.shared.focused.store(focused, Ordering::Release);
        if focused {
            self.reset_cursor_blink();
            let size = *self.sent_size.lock();
            if let Some(size) = size {
                self.take_size(size);
            }
        }
        let mut bytes = Vec::new();
        self.shared.vt.lock().encode_focus(focused, &mut bytes);
        self.reply(&bytes);
        self.shared.mark_dirty();
    }

    #[cfg(test)]
    pub(crate) fn is_focused(&self) -> bool {
        self.shared.focused.load(Ordering::Acquire)
    }

    /// Show the text an input method is composing at the cursor (underlined, over the
    /// cells), with the caret at byte `caret` of it; `None` when the composition ends.
    /// Frames carry it as `Frame::preedit`.
    pub fn set_preedit(&self, preedit: Option<(&str, usize)>) {
        let preedit = preedit.map(|(text, caret)| (text.to_owned(), caret));
        let mut input = self.pointer.lock();
        if input.preedit != preedit {
            let active = preedit.is_some();
            input.preedit = preedit;
            drop(input);
            if active {
                self.reset_cursor_blink();
            }
            self.shared.mark_dirty();
        }
    }

    /// The colours in effect: the theme's, unless the program changed them (OSC 10, 11,
    /// 12, 4), e.g. to tint window chrome to match.
    pub fn colors(&self) -> TermColors {
        self.shared.vt.lock().colors()
    }

    /// Blink phase for a blinking cursor; the frontend drives it with a timer while
    /// [`Session::cursor_blinking`] is true.
    pub fn set_cursor_blink_on(&self, on: bool) {
        self.blink_on.store(on, Ordering::Release);
        self.shared.set_dirty();
    }

    /// The cursor currently blinks (as of the last frame).
    pub fn cursor_blinking(&self) -> bool {
        self.cursor_blinking.load(Ordering::Acquire)
    }

    /// Monotonic counter that advances when typing, focus or cursor movement forces a
    /// blinking cursor back to visible; frontends restart their blink timer when it changes.
    pub fn cursor_blink_epoch(&self) -> u64 {
        self.blink_epoch.load(Ordering::Acquire)
    }

    /// Show a blinking cursor now and advance [`Session::cursor_blink_epoch`] so frontends
    /// delay the next off-phase by a full blink interval.
    fn reset_cursor_blink(&self) {
        if !self.cursor_blinking.load(Ordering::Acquire) {
            return;
        }
        let was_off = !self.blink_on.swap(true, Ordering::AcqRel);
        self.blink_epoch.fetch_add(1, Ordering::Release);
        if was_off {
            self.shared.mark_dirty();
        }
    }

    /// Associate this session with its [`PaneId`] for diagnostics attribution.
    pub(crate) fn set_diagnostics_pane(&self, pane: PaneId) {
        self.shared.pane_id.store(pane.get(), Ordering::Relaxed);
    }

    /// Snapshot of terminal and session resource counters for diagnostics.
    pub(crate) fn diagnostics_stats(&self) -> SessionStats {
        let (grid, vt) = {
            let vt = self.shared.vt.lock();
            (vt.size(), vt.stats())
        };
        SessionStats {
            cols: grid.cols,
            rows: grid.rows,
            timestamps: self.timestamps(),
            vt,
            output_bytes: self.shared.output_bytes.load(Ordering::Relaxed),
            output_chunks: self.shared.output_count.load(Ordering::Relaxed),
            wakeups: self.shared.wakeups.load(Ordering::Relaxed),
            last_resize_us: self.shared.last_resize_us.load(Ordering::Relaxed),
            max_resize_us: self.shared.max_resize_us.load(Ordering::Relaxed),
        }
    }

    /// The pane is `size` large: resize the grid (the primary screen reflows) and the PTY.
    /// While the pane shows timestamps, the grid has [`TIMESTAMP_COLUMNS`] fewer columns
    /// for their column. The size it has already changes nothing.
    pub fn resize(&self, size: GridSize) -> Result<()> {
        let size = GridSize {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            ..size
        };
        match &self.program {
            Program::Pty { .. } => {
                let mut vt = self.shared.lock_vt_timed();
                *self.pane.lock() = size;
                let (_, grid, resized) = self.fit(&mut vt, true)?;
                drop(vt);
                if resized.is_some() {
                    self.resize_pty(resized)?;
                } else {
                    let had_size = self.sent_size.lock().replace(grid).is_some();
                    if !had_size {
                        // Reclaim the shared PTY size even when the local VT already matches.
                        self.take_size(grid);
                    }
                }
            }
            // tmux decides the grid: the view's size is for the tmux client to make room for,
            // the cell metrics apply here.
            Program::Tmux => {
                *self.pane.lock() = size;
                *self.tmux_view.lock() = Some((size.cols, size.rows));
                let mut vt = self.shared.lock_vt_timed();
                let grid = vt.size();
                vt.resize(GridSize {
                    cols: grid.cols,
                    rows: grid.rows,
                    ..size
                })?;
            }
        }
        self.shared.mark_dirty();
        Ok(())
    }

    /// The terminal grid: the size the program sees.
    pub fn size(&self) -> GridSize {
        self.shared.vt.lock().size()
    }

    /// The pane's size as last given to [`Session::resize`] (at first the configured one):
    /// the terminal grid ([`Session::size`]) and, while the pane shows timestamps, their
    /// column.
    pub fn pane_size(&self) -> GridSize {
        *self.pane.lock()
    }

    /// Fits the terminal grid to the pane, less the timestamp column while it shows:
    /// timestamps on, the primary screen, a program of its own (tmux sizes its panes).
    /// Called with the terminal locked. Returns whether the column shows, the target grid,
    /// and when the grid changed, the size for [`Session::resize_pty`] once the terminal is
    /// unlocked. Without `gives_size` ([`Session::gives_size`]) the grid stays as it is.
    fn fit(&self, vt: &mut Vt, gives_size: bool) -> Result<(bool, GridSize, Option<GridSize>)> {
        if matches!(self.program, Program::Tmux) {
            return Ok((false, vt.size(), None));
        }
        let times = self.timestamps() && !vt.alt_screen();
        if !gives_size {
            let grid = vt.size();
            let pane = grid.cols.saturating_add(TIMESTAMP_COLUMNS);
            return Ok((times && pane >= MIN_COLUMNS_WITH_TIMESTAMPS, grid, None));
        }
        let (grid, times) = grid_in_pane(*self.pane.lock(), times);
        let old = vt.size();
        if old == grid {
            return Ok((times, grid, None));
        }
        let pane = self.shared.pane_id();
        let _phase = diagnostics::enter_ui_phase(Op::VtResize, pane);
        let start = Instant::now();
        vt.resize(grid)?;
        let elapsed = start.elapsed();
        let us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        self.shared.last_resize_us.store(us, Ordering::Relaxed);
        let mut cur = self.shared.max_resize_us.load(Ordering::Relaxed);
        while us > cur {
            match self.shared.max_resize_us.compare_exchange_weak(
                cur,
                us,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        diagnostics::record_op(Op::VtResize, elapsed, pane, || {
            let stats = vt.stats();
            format!(
                "{}x{}->{}x{} rows={} runs={} marks={}",
                old.cols,
                old.rows,
                grid.cols,
                grid.rows,
                stats.total_rows,
                stats.line_times_runs,
                stats.prompt_marks,
            )
        });
        Ok((times, grid, Some(grid)))
    }

    /// Whether a view gave the session its size, and did not release it since.
    pub(crate) fn gave_size(&self) -> bool {
        self.sent_size.lock().is_some()
    }

    /// Whether the program has the size of this pane. A tyttyy session can be on the screen of
    /// another client at the same time: until a view here gives it a size
    /// ([`Session::resize`]), and after [`Session::release_size`], this one only shows it in
    /// the size that it has. `pane` is then no size of a view, but the default one or an old one.
    fn gives_size(&self) -> bool {
        match &self.program {
            Program::Pty { master, .. } => self.gave_size() || master.tyttyy_size().is_none(),
            Program::Tmux => false,
        }
    }

    /// The PTY follows a grid that [`Session::fit`] changed.
    fn resize_pty(&self, grid: Option<GridSize>) -> Result<()> {
        if let (Some(grid), Program::Pty { master, .. }) = (grid, &self.program) {
            *self.sent_size.lock() = Some(grid);
            master.resize(pty_size(grid))?;
        }
        Ok(())
    }

    pub fn scroll(&self, scroll: Scroll) {
        self.scroll_glide_stop();
        self.shared.vt.lock().scroll(scroll);
        self.shared.mark_dirty();
    }

    /// Where the view is in the scrollback.
    pub fn scrollbar(&self) -> Scrollbar {
        self.shared.vt.lock().scrollbar()
    }

    /// [`Session::jump_to_message`] for an agent that prints its conversation as a shell does.
    fn jump_in_scrollback(&self, up: bool) -> bool {
        /// Enough for a long day, and the user does not wait for it.
        const FAR: u64 = 50_000;
        const PART: u64 = 500;
        let vt = self.shared.vt.lock();
        if vt.alt_screen() {
            return false;
        }
        let Scrollbar { total, offset, .. } = vt.scrollbar();
        let find = |up: bool| {
            let mut at = if up { offset } else { offset + 1 };
            let end = if up {
                offset.saturating_sub(FAR)
            } else {
                total.min(offset + FAR)
            };
            while at != end {
                let part = if up {
                    at.saturating_sub(PART).max(end)..at
                } else {
                    at..(at + PART).min(end)
                };
                let rows = vt.row_texts(part.clone());
                let mut found = rows.iter().enumerate().filter(|(_, row)| is_message(row));
                let found = if up { found.next_back() } else { found.next() };
                if let Some((index, _)) = found {
                    return Some(part.start + index as u64);
                }
                at = if up { part.start } else { part.end };
            }
            None
        };
        let to = match find(up) {
            Some(row) => Scroll::Lines(row as isize - offset as isize),
            // After the last message: the end of the answer.
            None if !up && find(true).is_some() => Scroll::Bottom,
            None => return false,
        };
        drop(vt);
        self.scroll(to);
        true
    }

    /// Scroll to the message of the user above the view (`up`) or below its top, in the
    /// conversation of an agent. When the agent draws on the whole screen
    /// ([`crate::message_jump`]) it goes on in a thread, until it is there or the user scrolls,
    /// clicks or types. Returns `false` when there is no message, or when the program does not
    /// take the mouse wheel.
    pub(crate) fn jump_to_message(self: &Arc<Self>, up: bool) -> bool {
        if self.jump_in_scrollback(up) {
            return true;
        }
        const POLL: Duration = Duration::from_millis(12);
        let screen = |session: &Self| -> Option<Vec<String>> {
            let vt = session.shared.vt.lock();
            let text = (vt.alt_screen() && vt.mouse_tracking()).then(|| vt.accessibility_text());
            Some(text?.text.split('\n').map(str::to_owned).collect())
        };
        let turn = |session: &Self, notches: i32, moves: u64| -> bool {
            let input = session.pointer.lock();
            let mut vt = session.shared.vt.lock();
            let mut bytes = Vec::new();
            // In the middle, where the conversation is.
            let size = vt.size();
            let wheel = MouseEvent {
                action: MouseAction::Press,
                button: Some(if notches < 0 {
                    MouseButton::WheelUp
                } else {
                    MouseButton::WheelDown
                }),
                mods: Mods::empty(),
                x: size.surface_width() as f32 / 2.0,
                y: size.surface_height() as f32 / 3.0,
            };
            if input.moves != moves || !vt.mouse_tracking() {
                return false;
            }
            for _ in 0..notches.unsigned_abs() {
                if vt.encode_mouse(&wheel, false, &mut bytes).is_err() {
                    return false;
                }
            }
            drop(vt);
            drop(input);
            session.write(&bytes);
            true
        };
        let Some(rows) = screen(self) else {
            return false;
        };
        self.scroll_glide_stop();
        let moves = self.pointer.lock().moves;
        let (mut jump, first) = MessageJump::start(up, rows, Instant::now());
        if !turn(self, first, moves) {
            return false;
        }
        let session = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("pytty-message-jump".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(POLL);
                    let Some(session) = session.upgrade() else {
                        break;
                    };
                    let Some(rows) = screen(&session) else {
                        break;
                    };
                    if session.pointer.lock().moves != moves {
                        break;
                    }
                    match jump.step(rows, Instant::now()) {
                        Step::Wait => {}
                        Step::Wheel(notches) if turn(&session, notches, moves) => {}
                        Step::Wheel(_) | Step::Done => break,
                    }
                }
            })
            .is_ok()
    }

    /// Change colours; the next frame is redrawn in full.
    pub fn set_theme(&self, theme: Theme) -> Result<()> {
        {
            let mut vt = self.shared.vt.lock();
            vt.set_colors(&theme.term_colors())?;
            vt.set_color_scheme(theme.color_scheme());
        }
        let mut render = self.render.lock();
        render.theme = theme;
        render.theme_dirty = true;
        drop(render);
        self.shared.mark_dirty();
        Ok(())
    }

    /// Whether files programs send become [`Event::Download`]s (`Ask`) or are dropped
    /// (`Deny`); see [`SessionConfig::downloads`].
    pub fn set_downloads(&self, policy: DownloadPolicy) {
        self.shared
            .downloads_denied
            .store(policy == DownloadPolicy::Deny, Ordering::Release);
    }

    /// Flash the pane on a bell; see [`SessionConfig::visual_bell`].
    pub fn set_visual_bell(&self, on: bool) {
        self.shared.visual_bell.store(on, Ordering::Release);
    }

    /// The badge to draw in a corner of the pane, its `\(...)` already filled in
    /// (`Workspace` does that); `None` removes it. Colour, opacity and corner come from the
    /// theme.
    pub fn set_badge(&self, text: Option<String>) {
        let mut side = self.render.lock();
        if side.badge != text {
            side.badge = text;
            drop(side);
            self.shared.mark_dirty();
        }
    }

    /// The picture to draw under the text ([`crate::config::Config::background_image`]);
    /// `None` removes it. It is decoded once for all panes, off this thread; frames show it
    /// once it is ready.
    pub fn set_background(&self, background: Option<BackgroundImageConfig>) {
        let mut slot = self.shared.background.lock();
        if slot.as_ref().map(|(config, _)| config) == background.as_ref() {
            return;
        }
        let path = background.as_ref().map(|b| b.path.clone());
        *slot = background.map(|config| (config, None));
        drop(slot);
        self.shared.mark_dirty();
        let Some(path) = path else {
            return;
        };
        let shared = Arc::downgrade(&self.shared);
        crate::background::load(&path.clone(), move |image| {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            if let Some((config, pixels)) = shared.background.lock().as_mut()
                && config.path == path
            {
                *pixels = image;
            }
            shared.mark_dirty();
        });
    }

    /// Put the background image in `frame`, with its pixels the first time and the previous
    /// one's dropped. Returns whether that changed anything.
    fn fill_background(&self, frame: &mut Frame, sent: &mut Option<u64>) -> bool {
        let background = self
            .shared
            .background
            .lock()
            .as_ref()
            .and_then(|(config, image)| {
                let image = image.clone()?;
                Some((image, config.opacity, config.fit))
            });
        let shown = background
            .as_ref()
            .map(|(image, opacity, fit)| BackgroundImage {
                image_id: image.id,
                opacity: *opacity,
                fit: *fit,
            });
        let id = shown.map(|b| b.image_id);
        let mut changed = shown != frame.background_image;
        if *sent != id {
            frame.dropped_images.extend(sent.take());
            if let Some((image, ..)) = background {
                frame.new_images.push((*image).clone());
            }
            *sent = id;
            changed = true;
        }
        frame.background_image = shown;
        changed
    }

    /// Replace the triggers (config reload, profile change).
    pub fn set_triggers(&self, triggers: Arc<[crate::config::Trigger]>) {
        self.shared
            .triggers
            .set(triggers, Arc::downgrade(&self.shared), &self.input);
    }

    /// What the triggers did: lines matched, actions run, rows skipped during floods.
    pub fn trigger_stats(&self) -> &crate::triggers::TriggerStats {
        &self.shared.triggers.stats
    }

    /// A variable the program set with OSC 1337 SetUserVar.
    pub fn user_var(&self, name: &str) -> Option<String> {
        self.shared.user_vars.lock().get(name).cloned()
    }

    /// Memory for inline images in bytes per screen; 0 turns them off (see
    /// [`SessionConfig::image_memory`]). Shrinking it drops the oldest images.
    pub fn set_image_memory(&self, bytes: u64) -> Result<()> {
        self.shared.vt.lock().set_image_memory(bytes)?;
        self.shared.mark_dirty();
        Ok(())
    }

    /// Drop the scrollback; at a shell prompt also clear the screen and have the shell
    /// redraw its prompt.
    pub fn clear_scrollback(&self) {
        let screen = self.shared.vt.lock().clear_scrollback();
        if screen {
            self.write(b"\x0c");
        }
        self.shared.mark_dirty();
    }

    /// Full terminal reset (RIS): modes, colours, screen and scrollback.
    pub fn reset(&self) {
        let mut vt = self.shared.vt.lock();
        vt.reset();
        self.shared.sync_vt_cache(&vt);
        drop(vt);
        self.shared.update_status(StatusTracker::reset);
        self.shared.mark_dirty();
    }

    /// Compress the scrollback now, all of it (idle sessions are compressed in the
    /// background anyway): on a low-memory warning from the system.
    pub fn compress_scrollback(&self) {
        self.shared.compress_scrollback(None);
    }

    /// Immediately compress this session's scrollback (for OS memory warnings).
    pub fn compress_scrollback_now(&self) {
        self.shared.compress_due.store(false, Ordering::Release);
        self.shared.compress_scrollback(None);
    }

    /// Drop cached render state so off-screen or memory-pressured panes free renderer
    /// allocations. It is recreated lazily on the next frame.
    pub fn trim_render_state(&self) {
        let mut side = self.render.lock();
        side.view = None;
        side.background_sent = None;
        side.theme_dirty = true;
    }

    /// The terminal's contents (screen, scrollback) as an engine snapshot, for
    /// [`Session::spawn_restored`] after a restart. `None` if the engine cannot encode it.
    pub fn snapshot(&self) -> Option<Vec<u8>> {
        self.shared.vt.lock().snapshot().ok()
    }

    /// The machine (and user) the shell reports it runs on: OSC 1337 RemoteHost, or the
    /// host of an OSC 7 directory on another machine. `None` until reported (on this
    /// machine without shell integration).
    pub fn remote_host(&self) -> Option<RemoteHost> {
        self.shared
            .remote
            .lock()
            .current
            .as_ref()
            .map(|(host, _)| host.clone())
    }

    /// The user went to the pane or acted in it: its `done` records end, `error` records stay
    /// until a key press. Returns whether a `done` record ended.
    pub(crate) fn viewed(&self) -> bool {
        self.end_seen(StatusTracker::viewed)
    }

    /// End the records that the user saw. A `tyttyy` session gets to know it: it keeps the
    /// last report of the program, and would give a seen result as a new one at the next
    /// launch. Returns whether a record ended.
    fn end_seen(
        &self,
        end: impl FnOnce(&mut StatusTracker) -> Option<ProgramStatusReport>,
    ) -> bool {
        let mut left = None;
        self.shared.update_status(|status| {
            left = end(status);
            left.is_some()
        });
        if let (Some(report), Program::Pty { master, .. }) = (left.clone(), &self.program)
            && let Some(report) = to_tyttyy_report(report)
        {
            master.tyttyy_report_status(&report);
        }
        left.is_some()
    }

    /// A report from outside the terminal (`pytty report`): it changes the records as the
    /// same OSC 7501 report from a program in the pane does, with the same end rules.
    pub fn report_status(&self, report: ProgramStatusReport) {
        self.shared
            .update_status(|status| status.apply(&VtEvent::ProgramStatus(report)));
    }

    /// When the work of the agent in the pane last began, ended or began to need the user
    /// (Unix time in ms), as its `tyttyy` session keeps it for all devices. 0: not known.
    /// [`Event::StatusChanged`] tells of a change.
    pub(crate) fn work_time(&self) -> u64 {
        self.shared.work_time.load(Ordering::Acquire)
    }

    /// What the pane's programs report about their state (see [`Event::StatusChanged`]).
    pub fn status(&self) -> PaneStatus {
        self.shared.status.lock().snapshot()
    }

    pub fn select_all(&self) -> Result<()> {
        self.shared.vt.lock().select_all()?;
        self.shared.mark_dirty();
        Ok(())
    }

    pub fn clear_selection(&self) -> Result<()> {
        self.shared.vt.lock().clear_selection()?;
        self.shared.mark_dirty();
        Ok(())
    }

    /// Select the viewport cells from `start` to `end` (inclusive, reading order);
    /// `block` selects the rectangle between them instead.
    pub fn select(&self, start: CellPoint, end: CellPoint, block: bool) -> Result<()> {
        {
            let mut vt = self.shared.vt.lock();
            let top = vt.viewport_top();
            let screen = |p: CellPoint| ScreenPoint::new(p.col, top + u64::from(p.row));
            vt.select_cells(screen(start), screen(end), block)?;
        }
        self.shared.mark_dirty();
        Ok(())
    }

    /// The selection in viewport cells, cut to the viewport; `None` without one or when it
    /// is scrolled out of view.
    pub fn selection(&self) -> Option<SelectionRange> {
        let vt = self.shared.vt.lock();
        let (start, end, block) = vt.selection_range()?;
        let size = vt.size();
        let top = vt.viewport_top();
        let bottom = top + u64::from(size.rows);
        if end.row < top || start.row >= bottom {
            return None;
        }
        let row = |r: u64| u16::try_from(r - top).unwrap_or(u16::MAX);
        let start = if start.row < top {
            CellPoint {
                col: if block { start.col } else { 0 },
                row: 0,
            }
        } else {
            CellPoint {
                col: start.col,
                row: row(start.row),
            }
        };
        let end = if end.row >= bottom {
            CellPoint {
                col: if block { end.col } else { size.cols - 1 },
                row: size.rows - 1,
            }
        } else {
            CellPoint {
                col: end.col,
                row: row(end.row),
            }
        };
        Some(SelectionRange { start, end, block })
    }

    /// The viewport as text for screen readers (VoiceOver, UI Automation, AT-SPI): one line
    /// per row, with line starts, the cursor and the selection as offsets in scalar values
    /// and UTF-16 units. Computed on demand.
    pub fn accessibility_text(&self) -> AccessibilityText {
        self.shared.vt.lock().accessibility_text()
    }

    /// Changes whenever the visible text may have changed (output, resize, reset,
    /// scrolling): compare after frames to post text-changed notifications.
    pub fn content_generation(&self) -> u64 {
        self.shared.vt.lock().content_generation()
    }

    pub fn has_selection(&self) -> bool {
        self.shared.vt.lock().has_selection()
    }

    /// The selection as text to copy (soft wraps joined, trailing spaces trimmed).
    pub fn selected_text(&self) -> Option<String> {
        self.shared.vt.lock().selection_text()
    }

    /// The visible text, or with `scrollback` everything (scripting's `get-text`).
    pub fn text(&self, scrollback: bool) -> Result<String> {
        Ok(self.shared.vt.lock().text(scrollback)?)
    }

    /// The tail of the screen and scrollback covering at least `max_bytes`, selecting only
    /// the bottom rows needed (soft wraps joined, trailing spaces trimmed).
    pub fn text_tail(&self, max_bytes: usize) -> Result<String> {
        Ok(self.shared.vt.lock().text_tail(max_bytes)?)
    }

    /// Search screen and scrollback for literal text (smart case); empty clears.
    pub fn search(&self, needle: &str) -> Result<SearchStatus> {
        self.search_query(&SearchQuery::literal(needle))
    }

    /// Search screen and scrollback: literal or regex, smart or fixed case; all matches are
    /// highlighted and later output is searched as it arrives. The history is searched on
    /// a worker thread, reported with [`Event::SearchUpdated`]. An empty pattern clears the
    /// search; an invalid regex is an error.
    pub fn search_query(&self, query: &SearchQuery) -> Result<SearchStatus> {
        let mut vt = self.shared.vt.lock();
        let status = vt.search(query)?;
        self.follow_search(vt);
        self.shared.mark_dirty();
        Ok(status)
    }

    /// Select the next older (or newer) match and scroll to it.
    pub fn search_next(&self, older: bool) -> Result<SearchStatus> {
        let mut vt = self.shared.vt.lock();
        let status = vt.search_select(older);
        self.follow_search(vt);
        self.shared.mark_dirty();
        Ok(status)
    }

    /// Select match `index` (0 is the newest, as in [`SearchStatus::selected`]) and scroll
    /// to it.
    pub fn search_select(&self, index: usize) -> Result<SearchStatus> {
        let mut vt = self.shared.vt.lock();
        let status = vt.search_select_index(index);
        self.follow_search(vt);
        self.shared.mark_dirty();
        Ok(status)
    }

    pub fn search_active(&self) -> bool {
        self.shared.vt.lock().search_active()
    }

    /// The find panel shows over the top right corner of this pane (`None`: it closed), in
    /// device pixels of the pane's surface. Find next and previous then scroll the selected
    /// match clear of it where the scrollback permits (ADR 0003).
    pub fn set_search_cover(&self, cover: Option<SearchCover>) {
        self.shared.vt.lock().set_search_cover(cover);
    }

    /// The selected match is in view under the find panel: make the panel translucent.
    pub fn search_match_covered(&self) -> bool {
        self.shared.vt.lock().search_match_covered()
    }

    /// Catch the search up with new output.
    pub fn search_status(&self) -> Result<SearchStatus> {
        let mut vt = self.shared.vt.lock();
        let status = vt.search_progress();
        self.follow_search(vt);
        Ok(status)
    }

    /// Match `index` (0 is the newest) in its line, for a list of results.
    pub fn search_preview(&self, index: usize) -> Option<MatchPreview> {
        self.shared.vt.lock().search_preview(index)
    }

    /// After a search call: report a changed status and keep the history search going.
    fn follow_search(&self, mut vt: MutexGuard<'_, Vt>) {
        let news = search_news(&mut vt);
        drop(vt);
        self.report_search(news);
    }

    fn report_search(&self, (update, pending): (Option<SearchStatus>, bool)) {
        if let Some(status) = update {
            self.shared.push_latest(Event::SearchUpdated(status));
        }
        if pending {
            start_search_worker(&self.shared);
        }
    }

    /// The OSC 8 link under a surface position.
    pub fn hyperlink_at(&self, x: f32, y: f32) -> Option<String> {
        let vt = self.shared.vt.lock();
        vt.hyperlink_at(cell_at(vt.size(), x, y))
    }

    /// The viewport cell under a surface position (pixels, padding included).
    pub fn cell_at(&self, x: f32, y: f32) -> CellPoint {
        cell_at(self.shared.vt.lock().size(), x, y)
    }

    /// Where a screen cell (from a [`Hit`]) is in the viewport, if visible.
    pub fn to_viewport(&self, at: ScreenPoint) -> Option<CellPoint> {
        self.shared.vt.lock().to_viewport(at)
    }

    /// What is at a viewport cell: an OSC 8 hyperlink, else the first smart selection rule
    /// matching there (URL, email, existing file with `:line:column`, git hash, IP...).
    pub fn hit_test(&self, at: CellPoint) -> Option<Hit> {
        let links = self.pointer.lock().links.clone();
        let vt = self.shared.vt.lock();
        links::hit_test(&vt, at, &links, Cwd::reported(&vt).as_ref(), false)
    }

    /// Underline the link at a viewport cell (only links that can be opened), or the selection
    /// when `at` lies inside it, or nothing with `None`. Returns the hit: show a pointing hand
    /// while there is one.
    pub fn set_hover(&self, at: Option<CellPoint>) -> Option<Hit> {
        let mut input = self.pointer.lock();
        let hit = at.and_then(|at| {
            let vt = self.shared.vt.lock();
            let cwd = Cwd::reported(&vt);
            links::selection_hit(&vt, at, &input.links, cwd.as_ref())
                .or_else(|| links::hit_test(&vt, at, &input.links, cwd.as_ref(), true))
        });
        if hit != input.hover {
            input.hover.clone_from(&hit);
            drop(input);
            self.shared.mark_dirty();
        }
        hit
    }

    /// Open the link at a viewport cell; with `None` the underlined one, else the selection
    /// when it names a URL or an existing file. Runs an OSC 8 handler or emits [`Event::OpenUrl`] or
    /// [`Event::OpenFile`]; returns whether there was something to open.
    pub fn open_link(&self, at: Option<CellPoint>) -> bool {
        let Some(target) = self.link_target(at) else {
            return false;
        };
        self.shared.push_events([match target {
            LinkTarget::Handler(argv) => {
                self.start_program(&argv);
                return true;
            }
            LinkTarget::Url(url) => Event::OpenUrl(url),
            LinkTarget::File {
                path,
                line,
                column,
                directory,
            } => Event::OpenFile {
                path,
                line,
                column,
                directory,
            },
        }]);
        true
    }

    /// Start a program of the user for this pane, outside its terminal, and do not wait for
    /// it: on the host inside Flatpak ([`pytty_pty::spawn_on_host`]).
    /// [`Event::ProgramFailed`] says why it did not start, or that it ended with an error in the
    /// first 3 s (not on Windows).
    pub fn start_program(&self, argv: &[String]) {
        // The program can outlive the pane.
        let shared = Arc::downgrade(&self.shared);
        let program = argv.first().cloned().unwrap_or_default();
        let failed = move |error| {
            if let Some(shared) = shared.upgrade() {
                shared.push_events([Event::ProgramFailed { program, error }]);
            }
        };
        if let Err(err) = pytty_pty::spawn_on_host(argv, failed.clone()) {
            failed(err.to_string());
        }
    }

    /// What [`Session::open_link`] would open.
    pub fn link_target(&self, at: Option<CellPoint>) -> Option<LinkTarget> {
        let input = self.pointer.lock();
        let vt = self.shared.vt.lock();
        let cwd = Cwd::reported(&vt);
        match at {
            Some(at) => {
                if links::selection_contains(&vt, at) {
                    return links::selection_target(
                        &vt.selection_text()?,
                        &input.links,
                        cwd.as_ref(),
                    );
                }
                links::hit_test(&vt, at, &input.links, cwd.as_ref(), true)
                    .and_then(|hit| hit.target)
                    .or_else(|| {
                        let selected = vt.selection_text()?;
                        links::selection_target(&selected, &input.links, cwd.as_ref())
                    })
            }
            None => match &input.hover {
                Some(hit)
                    if matches!(hit.target, Some(LinkTarget::File { .. }))
                        && cwd.as_ref().is_some_and(|c| !c.is_local()) =>
                {
                    None
                }
                Some(hit) => hit.target.clone(),
                None => links::text_target(&vt.selection_text()?, &input.links, cwd.as_ref()),
            },
        }
    }

    /// When finished commands post notifications (config reload): after running at least
    /// `after` (`None`: never), and with `only_unfocused` only while the pane is unfocused.
    pub fn set_command_notifications(&self, after: Option<Duration>, only_unfocused: bool) {
        let mut commands = self.shared.commands.lock();
        commands.notify_after = after;
        commands.notify_only_unfocused = only_unfocused;
    }

    /// Whether agents reporting OSC 7501 `done` post notifications (config reload).
    pub fn set_agent_finished_notifications(&self, enabled: bool) {
        self.shared.commands.lock().notify_agent_finished = enabled;
    }

    /// Answer a [`Event::ClipboardReadRequest`]: `Some(text)` sends the clipboard's text
    /// to the program, `None` refuses (nothing is sent). Returns false when the program had
    /// not asked for that clipboard.
    pub fn answer_clipboard_read(&self, target: ClipboardTarget, text: Option<&str>) -> bool {
        let mut clipboard = self.shared.clipboard.lock();
        let Some(index) = clipboard.pending.iter().position(|&t| t == target) else {
            return false;
        };
        clipboard.pending.remove(index);
        drop(clipboard);
        if let Some(text) = text {
            self.reply(&pytty_vt::clipboard_reply(target, text));
        }
        true
    }

    /// Whether programs may read the clipboard (config reload).
    pub fn set_clipboard_read(&self, policy: Osc52Read) {
        self.shared.clipboard.lock().policy = policy;
    }

    /// Whether programs may write the clipboard (config reload).
    pub fn set_clipboard_write(&self, allowed: bool) {
        self.shared.clipboard.lock().writes = allowed;
    }

    /// Select the output of the command at a viewport cell (OSC 133 marks), or with `None`
    /// of the last command run. Returns whether there was one.
    pub fn select_command_output(&self, at: Option<CellPoint>) -> Result<bool> {
        let selected = self.shared.vt.lock().select_command_output(at)?;
        if selected {
            self.shared.mark_dirty();
        }
        Ok(selected)
    }

    /// Whether a previous command (OSC 133) is available to copy on the active screen.
    pub fn has_last_command(&self) -> bool {
        self.shared.vt.lock().has_last_command()
    }

    /// The last command's prompt, command line and output (OSC 133 or ended program) as plain
    /// text, without changing the selection.
    pub fn last_command_text(&self) -> Result<Option<String>> {
        Ok(self.shared.vt.lock().last_command_text()?)
    }

    /// Record a direct program's command line and output range before any `[pytty]` exit notice.
    pub(crate) fn record_program_command(&self, header: Option<String>) {
        let mut vt = self.shared.vt.lock();
        vt.record_program_command(header);
        self.shared
            .alt_screen
            .store(vt.alt_screen(), Ordering::Release);
    }

    /// Carry a finished program's command and output text into a replacement pane.
    pub(crate) fn set_carried_last_command(&self, text: String) {
        self.shared.vt.lock().set_carried_last_command(text);
    }

    /// Replace the smart selection and link rules (config reload).
    pub fn set_link_rules(&self, rules: Arc<LinkRules>) {
        let mut input = self.pointer.lock();
        input.links = rules;
        input.hover = None;
        drop(input);
        self.shared.mark_dirty();
    }

    /// The pointer shape to show over the terminal: a pointing hand over an underlined link,
    /// else what the program asked for (OSC 22), else the arrow while the program has mouse
    /// reporting on, else the text cursor.
    pub fn mouse_shape(&self) -> MouseShape {
        if self.pointer.lock().hover.is_some() {
            return MouseShape::Pointer;
        }
        let vt = self.shared.vt.lock();
        match vt.mouse_shape() {
            MouseShape::Text if vt.mouse_tracking() => MouseShape::Default,
            shape => shape,
        }
    }

    pub fn title(&self) -> String {
        self.shared.title()
    }

    pub fn reported_title(&self) -> Option<String> {
        self.shared.reported_title()
    }

    /// Override the title returned by [`Session::title`] until cleared, superseded by an OSC
    /// title, a prompt mark, a terminal reset, or program exit. Returns whether the stored
    /// override changed.
    pub fn set_reported_title(&self, title: Option<String>) -> bool {
        self.shared.set_reported_title(title)
    }

    pub fn cwd(&self) -> Option<Cwd> {
        self.shared.cwd.lock().clone()
    }

    /// The program in the foreground: the shell itself when nothing else runs. `None`
    /// when it cannot be told.
    pub fn foreground_process(&self) -> Option<ProcessInfo> {
        let pane = self.shared.pane_id();
        let _phase = diagnostics::enter_ui_phase(Op::PtyForeground, pane);
        let start = Instant::now();
        let result = match &self.program {
            Program::Pty { master, child } => master.foreground_process(child),
            Program::Tmux => None,
        };
        diagnostics::record_op(Op::PtyForeground, start.elapsed(), pane, || {
            "foreground_process query".to_owned()
        });
        result
    }

    /// Every program started under the pane's shell (Windows), or only the foreground one.
    pub fn descendants(&self) -> Vec<ProcessInfo> {
        match &self.program {
            Program::Pty { master, child } => master.descendants(child),
            Program::Tmux => Vec::new(),
        }
    }

    /// A program other than the shell runs in the pane (ask before closing it): one in the
    /// terminal's foreground, or a command the shell reported started (OSC 133 `C`) and
    /// not finished.
    pub fn is_busy(&self) -> bool {
        let running = self.shared.commands.lock().running.is_some();
        match &self.program {
            Program::Pty { child, .. } if child.exit_status().is_some() => false,
            Program::Pty { child, .. } => {
                running
                    || self
                        .foreground_process()
                        .is_some_and(|process| process.pid != child.pid())
            }
            Program::Tmux => running,
        }
    }

    /// The shell reported that a command started (OSC 133 `C`) and did not report its end.
    pub(crate) fn command_running(&self) -> bool {
        self.shared.commands.lock().running.is_some()
    }

    /// Where the pane is: the directory the shell reported (OSC 7) when it is on this
    /// machine, else the working directory of the foreground process or the shell (macOS,
    /// Linux). New tabs and splits start here.
    pub fn working_directory(&self) -> Option<PathBuf> {
        let reported = self
            .cwd()
            .filter(Cwd::is_local)
            .map(|cwd| cwd.path)
            .filter(|path| path.is_dir());
        reported.or_else(|| {
            let Program::Pty { child, .. } = &self.program else {
                return None;
            };
            self.foreground_process()
                .and_then(|process| pytty_pty::process_cwd(process.pid))
                .or_else(|| pytty_pty::process_cwd(child.pid()))
        })
    }

    /// The child's process id; 0 for a tmux pane, which has none here.
    pub fn child_pid(&self) -> u32 {
        match &self.program {
            Program::Pty { child, .. } => child.pid(),
            Program::Tmux => 0,
        }
    }

    pub fn exit_status(&self) -> Option<ExitStatus> {
        match &self.program {
            Program::Pty { child, .. } => child.exit_status(),
            Program::Tmux => None,
        }
    }

    /// The top-level foreground command started in this session: the foreground process
    /// group leader on Unix, or the shell's direct non-host child on Windows.
    pub(crate) fn foreground_command_process(&self) -> Option<ProcessInfo> {
        match &self.program {
            Program::Pty { master, child } => master.foreground_command_process(child),
            Program::Tmux => None,
        }
    }

    /// Names of the foreground command in this session (includes descendants in the
    /// foreground process group on Linux).
    pub(crate) fn foreground_command_names(&self) -> Option<Vec<String>> {
        match &self.program {
            Program::Pty { master, child } => master.foreground_command_names(child),
            Program::Tmux => None,
        }
    }

    /// How process `pid` of this session was started (its `argv`, `exe`, and host-baseline
    /// environment diff), bounded by `deadline` on remote/Flatpak host agents.
    pub(crate) fn process_command(
        &self,
        pid: u32,
        deadline: Instant,
    ) -> Option<pytty_pty::ProcessCommand> {
        match &self.program {
            Program::Pty { master, .. } => master.process_command(pid, deadline),
            Program::Tmux => None,
        }
    }

    /// Working directory of process `pid` of this session, bounded by `deadline` on
    /// remote/Flatpak host agents.
    pub(crate) fn process_cwd(&self, pid: u32, deadline: Instant) -> Option<PathBuf> {
        match &self.program {
            Program::Pty { master, .. } => master.process_cwd(pid, deadline),
            Program::Tmux => None,
        }
    }

    /// Whether `pid` is `ancestor` or a live non-zombie descendant of `ancestor` in this
    /// session, bounded by `deadline` on remote/Flatpak host agents. Returns `None` when
    /// the check could not be performed.
    pub(crate) fn process_is_descendant(
        &self,
        pid: u32,
        ancestor: u32,
        deadline: Instant,
    ) -> Option<bool> {
        match &self.program {
            Program::Pty { master, .. } => master.process_is_descendant(pid, ancestor, deadline),
            Program::Tmux => Some(false),
        }
    }

    /// How long the program ran, once it ended.
    pub fn lifetime(&self) -> Option<Duration> {
        let ended = (*self.shared.ended_at.lock())?;
        Some(ended.saturating_duration_since(self.epoch))
    }

    /// Whether input went to the program: typing, a paste, a mouse report,
    /// [`Session::write`]. Focus reports and clipboard replies are not input.
    pub fn had_input(&self) -> bool {
        self.input_sent.load(Ordering::Acquire)
    }

    /// The last line of text that the program printed, if it printed text. Restored
    /// contents are not output.
    pub(crate) fn last_output_line(&self) -> Option<String> {
        if self.shared.output_count.load(Ordering::Acquire) == 0 {
            return None;
        }
        let text = self.text(false).ok()?;
        let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
        Some(line.to_owned())
    }

    /// Write `text` (lines separated by `\n`) in bold below the output, from the start of a
    /// line, as pytty's own: for a program that ended. Leaves the alternate screen first, so
    /// the text stays (also in a snapshot).
    pub(crate) fn show_notice(&self, text: &str) {
        let mut vt = self.shared.vt.lock();
        if vt.alt_screen() {
            vt.feed(b"\x1b[?1049l");
        }
        if vt.cursor().col > 0 {
            vt.feed(b"\r\n");
        }
        for line in text.lines() {
            vt.feed(format!("\x1b[0;1m{line}\x1b[0m\r\n").as_bytes());
        }
        self.shared
            .alt_screen
            .store(vt.alt_screen(), Ordering::Release);
        drop(vt);
        self.shared.mark_dirty();
    }

    /// Hang up the child, as when its window is closed. Dropping the session does this too.
    /// A tmux pane is left to tmux.
    pub fn hangup(&self) {
        let Program::Pty { child, .. } = &self.program else {
            return;
        };
        let Some(gateway) = self.tmux_gateway() else {
            let _ = child.hangup();
            return;
        };
        // A tmux client in control mode leaves: hung up instead, it can leave the tmux server
        // stuck reading the terminal it handed over. It is hung up only if it is still there
        // a while later (tmux not answering).
        gateway.send("detach-client", crate::tmux::Request::Ignore);
        let (shared, child) = (self.shared.clone(), child.clone());
        let _ = spawn_thread("pytty-tmux-detach", move || {
            shared.wait_reader_done(DETACH_GRACE);
            if child.exit_status().is_none() {
                let _ = child.hangup();
            }
        });
    }

    /// The daemon session the program runs in ([`SessionConfig::daemon`]) while it can be
    /// left running there ([`Session::detach`]): not once the program ended, and not a
    /// tmux client in control mode, whose windows are tmux's to keep.
    pub fn daemon_session(&self) -> Option<pytty_pty::SessionId> {
        let Program::Pty { child, .. } = &self.program else {
            return None;
        };
        let leavable = child.exit_status().is_none() && self.tmux_gateway().is_none();
        child.session().filter(|_| leavable)
    }

    /// Leave the program running in its daemon session and give the session up (quitting
    /// with `[restore] processes`): the daemon gets the terminal's contents, to hand to
    /// the [`Session::attach`] that shows the session next, and reads the terminal from
    /// now on. This session is over afterwards: it reads and notifies no more, and hanging
    /// it up or dropping it leaves the program alone. Returns the session to attach to,
    /// `None` when the program does not run in one or the daemon did not take it (it is
    /// then hung up as usual).
    pub fn detach(&self) -> Option<pytty_pty::SessionId> {
        self.detach_with_snapshot(false).0
    }

    /// Like [`Session::detach`], and when `keep_snapshot` is true also returns the terminal
    /// snapshot that was sent to the daemon so session saving does not encode it a second time.
    pub(crate) fn detach_with_snapshot(
        &self,
        keep_snapshot: bool,
    ) -> (Option<pytty_pty::SessionId>, Option<Vec<u8>>) {
        let Some(id) = self.daemon_session() else {
            return (None, keep_snapshot.then(|| self.snapshot()).flatten());
        };
        let Program::Pty { child, .. } = &self.program else {
            return (None, keep_snapshot.then(|| self.snapshot()).flatten());
        };
        // The reader parses what it has read and stops; what the program writes from here
        // on stays in the terminal for the daemon.
        child.stop_reading();
        self.shared.wait_reader_done(DETACH_READ_TIMEOUT);
        *self.shared.wakeup.write() = None;
        self.shared.triggers.stop();
        let snapshot = self.snapshot();
        let kept = keep_snapshot.then(|| snapshot.clone()).flatten();
        match child.detach(snapshot) {
            Ok(()) => (Some(id), kept),
            Err(err) => {
                log::warn!("session {id} could not be left running ({err}); it ends with the app");
                (None, kept)
            }
        }
    }

    /// Detach a `tyttyy`-backed session without sending `SIGHUP`, returning
    /// `(host, session_id, snapshot)` so the caller can hand it off or re-attach it.
    pub(crate) fn detach_tyttyy_with_snapshot(&self) -> Option<(String, String, Option<Vec<u8>>)> {
        let (host, sid) = self.tyttyy_running_identity()?;
        let Program::Pty { child, .. } = &self.program else {
            return None;
        };
        child.stop_reading();
        self.shared.wait_reader_done(DETACH_READ_TIMEOUT);
        *self.shared.wakeup.write() = None;
        self.shared.triggers.stop();
        let snapshot = self.snapshot();
        match child.detach(None) {
            Ok(()) => Some((host, sid, snapshot)),
            Err(err) => {
                log::warn!("tyttyy session {host}/{sid} could not detach ({err})");
                None
            }
        }
    }

    /// Hang up and stop notifying, even while other `Arc`s (a render thread) still hold the
    /// session; they can keep drawing its last frame.
    pub fn close(&self) {
        // No wakeups once this returns: the frontend may free what the callback refers to.
        *self.shared.wakeup.write() = None;
        self.shared.triggers.stop();
        self.hangup();
    }

    /// Something visible changed since the last [`Session::fill_frame`]. A render thread can
    /// poll this every display refresh instead of waiting for the wakeup.
    pub fn needs_render(&self) -> bool {
        self.shared.render_dirty.load(Ordering::Acquire)
    }

    /// The next output wakes the frontend again. For a reader of the text of the screen, call it
    /// before the read: while a conversation covers the terminal, no frame does that.
    pub fn expect_output(&self) {
        self.shared.expect_output();
    }

    /// Drain pending events.
    pub fn poll_events(&self) -> Vec<Event> {
        self.shared.wakeup_pending.store(false, Ordering::Release);
        std::mem::take(&mut *self.shared.events.lock())
    }

    /// Bring `frame` up to date: changed rows are rewritten and flagged dirty, the rest are
    /// left as they were. Keep passing the same `Frame`. Returns whether anything visible
    /// changed. While the program holds rendering (synchronized output) the frame is left
    /// alone for up to a second.
    ///
    /// Thread-safe: call it from a render thread through an `Arc<Session>`, one thread and
    /// one `Frame` per session at a time. The terminal lock is held only while changes are
    /// captured; building the frame happens without it, and input calls do not wait for it.
    pub fn fill_frame(&self, frame: &mut Frame) -> Result<bool> {
        // In this order, the same as `mark_dirty`'s (see there). `wakeup_pending` belongs to
        // queued events (`poll_events`), not frame rendering.
        self.shared.render_dirty.store(false, Ordering::SeqCst);
        self.shared.dirty_notified.store(false, Ordering::SeqCst);
        let mut side = self.render.lock();
        let side = &mut *side;
        let Some(mut shared) = side.watched.take() else {
            return self.render_into(side, frame);
        };
        let result = self.render_shared(side, &mut shared);
        let changed = shared.give(frame, None);
        side.watched = Some(shared);
        result.map(|()| changed)
    }

    /// Something visible changed since the last [`Session::fill_watched`].
    pub fn watched_needs_render(&self) -> bool {
        self.shared.watch_dirty.load(Ordering::Acquire)
    }

    /// [`Session::fill_frame`] for a second reader that draws the same terminal at the same
    /// time, such as the web page next to the window. `reader` goes with `frame`. The two
    /// readers then share one frame, until [`Session::unwatch`].
    pub fn fill_watched(&self, frame: &mut Frame, reader: &mut FrameReader) -> Result<bool> {
        self.shared.watch_dirty.store(false, Ordering::SeqCst);
        self.shared.dirty_notified.store(false, Ordering::SeqCst);
        let mut side = self.render.lock();
        let side = &mut *side;
        let mut shared = side.watched.take().unwrap_or_else(|| {
            side.start_again();
            SharedFrame::default()
        });
        let result = self.render_shared(side, &mut shared);
        let changed = shared.give(frame, Some(reader));
        side.watched = Some(shared);
        result.map(|()| changed)
    }

    /// Nobody calls [`Session::fill_watched`] any more.
    pub fn unwatch(&self) {
        let mut side = self.render.lock();
        if side.watched.take().is_some() {
            side.start_again();
            drop(side);
            self.shared.mark_dirty();
        }
    }

    /// The text before the cursor when a predicted echo needs it, read with the frame that it is
    /// drawn over. `None`: nothing is predicted.
    fn echo_line(&self, vt: &Vt) -> Option<Option<String>> {
        let Program::Pty { master, .. } = &self.program else {
            return None;
        };
        let state = master.tyttyy_echo_state().filter(|echo| echo.is_remote)?;
        let mut echo = self.predictive_echo.lock();
        echo.set_alt_screen(self.shared.alt_screen.load(Ordering::Acquire));
        echo.set_echo_enabled(state.echo_enabled);
        echo.on_ack(state.acked_bytes, Instant::now());
        // The prompt before the first key, too: `overlay` remembers it.
        Some(vt.text_before_cursor())
    }

    fn echo_overlay(&self, line: Option<&str>) -> Option<EchoOverlay> {
        let now = Instant::now();
        let mut echo = self.predictive_echo.lock();
        let overlay = echo.overlay(line, now);
        if echo.wants_frame(now) {
            self.shared.set_dirty();
        }
        overlay
    }

    fn render_shared(&self, side: &mut RenderSide, shared: &mut SharedFrame) -> Result<()> {
        if self.render_into(side, &mut shared.frame)? {
            shared.changed();
        }
        Ok(())
    }

    fn render_into(&self, side: &mut RenderSide, frame: &mut Frame) -> Result<bool> {
        let pane = self.shared.pane_id();
        let _phase = diagnostics::enter_ui_phase(Op::SessionFillFrame, pane);
        let frame_start = Instant::now();
        let (focused, hover, ime_preedit) = {
            let input = self.pointer.lock();
            let hover = input.hover.as_ref().map(|hit| (hit.start, hit.end));
            (input.focused, hover, input.preedit.clone())
        };
        let mut echo_line = None;
        let mut cursor_blink_on = self.blink_on.load(Ordering::Acquire);
        if frame.rows.is_empty() {
            // A new frame, so maybe a new renderer: it has none of the images.
            if let Some(view) = &mut side.view {
                view.forget_images();
            }
            side.background_sent = None;
        }
        if side.view.is_none() && !self.shared.holding.load(Ordering::Acquire) {
            side.view = Some(RenderView::new()?);
        }
        let (pending, search, hover, times, resized) = {
            let mut vt = self.shared.lock_vt_timed();
            if self.shared.frame_held(vt.render_held()) {
                // Try again next refresh; the hold times out.
                self.shared.set_dirty();
                return Ok(false);
            }
            // The timestamp column comes and goes with timestamps and the alternate screen.
            let (shows_times, _, resized) = self.fit(&mut vt, self.gives_size())?;
            let view = match &mut side.view {
                Some(view) => view,
                None => side.view.insert(RenderView::new()?),
            };
            // Rendering brings the search up to date with new output.
            let pending = vt.begin_render(view)?;
            let hover = hover.and_then(|(start, end)| HoverSpan::visible(&vt, start, end));
            let times = shows_times.then(|| vt.row_times());
            if ime_preedit.is_none() {
                echo_line = self.echo_line(&vt);
            }
            (pending, search_news(&mut vt), hover, times, resized)
        };
        let mut preedit_back = 0;
        let preedit_echo = ime_preedit.is_none();
        let preedit = ime_preedit.or_else(|| {
            let overlay = self.echo_overlay(echo_line?.as_deref())?;
            preedit_back = overlay.back;
            Some((overlay.text, overlay.caret))
        });
        self.resize_pty(resized)?;
        let timestamps = times.map(crate::timestamps::format_rows);
        self.report_search(search);
        let mut render = pending.finish()?;
        let cursor_state = render.cursor();
        let visible_cursor = cursor_state
            .visible
            .then_some(cursor_state.position)
            .flatten();
        if let Some(pos) = visible_cursor
            && side.last_cursor != Some(pos)
        {
            side.last_cursor = Some(pos);
            if cursor_state.blinking {
                cursor_blink_on = true;
                self.blink_on.store(true, Ordering::Release);
                self.blink_epoch.fetch_add(1, Ordering::Release);
            }
        }
        let flash = self.shared.flash();
        let changed = frame::fill(
            frame,
            &mut render,
            &side.theme,
            FrameInputs {
                focused,
                cursor_blink_on,
                force_full: side.theme_dirty,
                hover,
                hover_drawn: side.hover_drawn,
                preedit: preedit
                    .as_ref()
                    .map(|(text, caret)| (text.as_str(), *caret)),
                preedit_back,
                preedit_echo,
                badge: side.badge.as_deref(),
                flash,
                broadcast: self.shared.broadcast.load(Ordering::Acquire),
                timestamps: timestamps.as_deref(),
                repeat_mark: self.shared.timestamp_repeat_mark.load(Ordering::Acquire),
                prompt_marks: self.shared.prompt_marks.load(Ordering::Acquire),
            },
        )?;
        if flash > 0.0 {
            // The next frame flashes less: keep rendering until it is over.
            self.shared.set_dirty();
        }
        let changed = self.fill_background(frame, &mut side.background_sent) || changed;
        side.hover_drawn = hover;
        self.cursor_blinking
            .store(cursor_state.blinking, Ordering::Release);
        side.theme_dirty = false;
        diagnostics::record_op(Op::SessionFillFrame, frame_start.elapsed(), pane, || {
            format!("{}x{}", frame.cols, frame.rows.len())
        });
        Ok(changed)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

/// Whether an OSC 7 host is this machine: empty, `localhost`, or this host's name (short
/// or full).
fn is_local_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
        || pytty_pty::hostname().is_some_and(|name| {
            let name = name.trim_end_matches('.');
            host.eq_ignore_ascii_case(name)
                || host.eq_ignore_ascii_case(name.split('.').next().unwrap_or(name))
                || (!name.contains('.') && host.eq_ignore_ascii_case(&format!("{name}.local")))
        })
}

/// The notification for an agent reporting OSC 7501 `done`.
fn agent_finished_notification(report: &ProgramStatusReport, pane_title: &str) -> Event {
    fn non_empty(value: Option<&str>) -> Option<&str> {
        value.map(str::trim).filter(|s| !s.is_empty())
    }
    let app = non_empty(report.app.as_deref());
    let pane_title = non_empty(Some(pane_title));
    let title = non_empty(report.title.as_deref())
        .or(pane_title)
        .or(app)
        .unwrap_or("Agent");
    let body = match (non_empty(report.msg.as_deref()), app) {
        (Some(msg), _) => msg.to_owned(),
        (None, Some(app)) if !app.eq_ignore_ascii_case(title) => format!("{app} finished"),
        (None, Some(_)) => "Finished".to_owned(),
        (None, None) if title == "Agent" => "Finished".to_owned(),
        (None, None) => "Agent finished".to_owned(),
    };
    Event::Notification {
        title: title.to_owned(),
        body,
    }
}

/// The notification for a long command that finished.
fn command_notification(
    exit_code: Option<i32>,
    duration: Duration,
    command_line: Option<&str>,
) -> Event {
    let took = human_duration(duration);
    Event::Notification {
        title: command_line.unwrap_or("Command").to_owned(),
        body: match exit_code {
            Some(0) | None => format!("Finished after {took}"),
            Some(code) => format!("Failed with exit status {code} after {took}"),
        },
    }
}

/// `45 s`, `2 min 13 s`, `1 h 5 min`.
fn human_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (h, m) {
        (0, 0) => format!("{s} s"),
        (0, _) => format!("{m} min {s} s"),
        _ => format!("{h} h {m} min"),
    }
}

/// Scrollback is compressed once a session has had no output for this long.
const COMPRESS_AFTER_IDLE: Duration = Duration::from_secs(10);

/// One thread for the whole process compresses the scrollback of sessions that went idle,
/// a bounded step at a time (the byte budget bounds memory either way; compressed history
/// takes less of it). It sleeps until a session has new output, then until that session can
/// have been idle for [`COMPRESS_AFTER_IDLE`]: nothing wakes it while nothing happens.
struct Compressor {
    sessions: Mutex<Vec<Weak<Shared>>>,
    wake: Condvar,
}

static COMPRESSOR: OnceLock<Compressor> = OnceLock::new();

impl Compressor {
    /// Look after `shared`'s scrollback; the first session starts the thread.
    fn watch(shared: &Arc<Shared>) {
        let mut started = false;
        let compressor = COMPRESSOR.get_or_init(|| {
            started = true;
            Self {
                sessions: Mutex::new(Vec::new()),
                wake: Condvar::new(),
            }
        });
        compressor.sessions.lock().push(Arc::downgrade(shared));
        if started {
            let _ = spawn_thread("pytty-compress", || compressor.run());
        }
    }

    /// A session has output to compress once it is idle ([`Shared::output_arrived`]).
    fn wake() {
        if let Some(compressor) = COMPRESSOR.get() {
            // Under the lock the thread looks and waits under: the wakeup is not missed.
            let _sessions = compressor.sessions.lock();
            compressor.wake.notify_one();
        }
    }

    fn run(&self) {
        let mut sessions = self.sessions.lock();
        loop {
            sessions.retain(|session| session.strong_count() > 0);
            // Sessions with new output, and their output count now.
            let due: Vec<(Arc<Shared>, u64)> = sessions
                .iter()
                .filter_map(Weak::upgrade)
                .filter(|s| s.compress_due.load(Ordering::Acquire) && !s.closed())
                .map(|s| {
                    let count = s.output_count.load(Ordering::Acquire);
                    (s, count)
                })
                .collect();
            if due.is_empty() {
                self.wake.wait(&mut sessions);
                continue;
            }
            // The whole idle period, whatever else wakes it meanwhile.
            let deadline = Instant::now() + COMPRESS_AFTER_IDLE;
            while !self.wake.wait_until(&mut sessions, deadline).timed_out() {}
            MutexGuard::unlocked(&mut sessions, || {
                for (shared, seen) in due {
                    if shared.output_count.load(Ordering::Acquire) == seen {
                        // Cleared first: output arriving meanwhile makes it due again.
                        shared.compress_due.store(false, Ordering::Release);
                        shared.compress_scrollback(Some(seen));
                    }
                }
            });
        }
    }
}

/// The search status if it changed, and whether history is left to search.
fn search_news(vt: &mut Vt) -> (Option<SearchStatus>, bool) {
    (vt.take_search_update(), vt.search_pending())
}

impl crate::triggers::Host for Shared {
    fn vt(&self) -> &Mutex<Vt> {
        &self.vt
    }

    fn apply(&self, effects: Vec<crate::triggers::Effect>) {
        use crate::triggers::Effect;
        let mut events = Vec::new();
        for effect in effects {
            match effect {
                Effect::Notify { body } => events.push(Event::Notification {
                    title: String::new(),
                    body,
                }),
                Effect::UserVar { name, value } => {
                    self.user_vars.lock().insert(name, value);
                }
                Effect::Redraw => self.mark_dirty(),
                // The worker writes these itself.
                Effect::Send(_) => {}
            }
        }
        if !events.is_empty() {
            self.push_events(events);
        }
    }

    fn closed(&self) -> bool {
        Shared::closed(self)
    }
}

/// Search the history on a worker thread, one bounded step per lock (handed fairly to the
/// reader and renderer in between), until done. At most one worker per session.
fn start_search_worker(shared: &Arc<Shared>) {
    if shared.searching.swap(true, Ordering::AcqRel) {
        return;
    }
    let worker = shared.clone();
    let spawned = spawn_thread("pytty-search", move || {
        loop {
            let (more, update) = {
                let mut vt = worker.vt.lock();
                let more = vt.search_step();
                let update = vt.take_search_update();
                MutexGuard::unlock_fair(vt);
                (more, update)
            };
            if let Some(status) = update {
                worker.push_latest(Event::SearchUpdated(status));
                // Matches found in the history may be on screen.
                worker.set_dirty();
            }
            if more && !worker.closed() {
                continue;
            }
            worker.searching.store(false, Ordering::Release);
            // A search started between the last step and clearing the flag saw it set.
            if worker.closed()
                || !worker.vt.lock().search_pending()
                || worker.searching.swap(true, Ordering::AcqRel)
            {
                break;
            }
        }
    });
    if spawned.is_err() {
        shared.searching.store(false, Ordering::Release);
    }
}

fn spawn_thread(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(drop)
}

/// A session's output on its way from the PTY into the terminal. The reader thread parses
/// what it reads itself, so an echo is on screen as soon as it is read. When output floods
/// in, a parser thread takes over and the reader only reads: PTYs buffer little (2 KiB on
/// macOS), and a program writing faster than a reader that also parses would keep waiting
/// for it. The parser thread starts with the first flood and ends after a while without.
struct Pipeline {
    shared: Arc<Shared>,
    replies: Input,
    /// Only one thread parses at a time (see [`Backlog::flooding`]); this keeps what
    /// parsing carries from one piece of output to the next.
    parser: Mutex<Parser>,
    backlog: Mutex<Backlog>,
    /// The parser waits here for output, the reader for room.
    more: Condvar,
    room: Condvar,
}

#[derive(Default)]
struct Backlog {
    /// Read and not parsed yet.
    data: Vec<u8>,
    /// The parser thread parses: output goes through `data` until it hands back.
    flooding: bool,
    /// The last read was a full one: more is on its way.
    flowing: bool,
    /// The parser thread runs.
    thread: bool,
    /// The PTY is closed: nothing more comes.
    closed: bool,
}

/// What parsing carries from one piece of output to the next.
struct Parser {
    /// While tmux control mode runs on the PTY: its protocol, and the link to its client.
    control: Option<(tmux::protocol::Reader, Arc<Gateway>)>,
    /// A session of the pty daemon tells the daemon its modes.
    modes: Option<ModeReporter>,
}

/// Tells the pty daemon the modes of a session when they change, for an attach after a
/// crash of the app.
struct ModeReporter {
    child: Arc<Child>,
    /// The modes of the last report.
    sent: Option<Modes>,
}

impl ModeReporter {
    fn report(&mut self, modes: Modes) {
        if self.sent != Some(modes) {
            self.child.report_modes(modes.to_sequences());
            self.sent = Some(modes);
        }
    }
}

impl Parser {
    /// Parse output: into the terminal, or as tmux's control protocol while that runs.
    fn feed(&mut self, shared: &Shared, replies: &Input, mut output: &[u8]) {
        while !output.is_empty() {
            if let Some((protocol, gateway)) = &mut self.control {
                let mut news = false;
                let used = protocol.feed(output, |message| news |= gateway.handle(message));
                output = &output[used..];
                if protocol.ended() {
                    self.control = None;
                    *shared.tmux.lock() = None;
                }
                if news {
                    shared.notify();
                }
                continue;
            }
            let (used, tmux) = process_output(shared, output, Some(replies), self.modes.as_mut());
            output = &output[used..];
            if tmux {
                let gateway = Arc::new(Gateway::new(replies.clone()));
                *shared.tmux.lock() = Some(gateway.clone());
                // End the DCS for the terminal (tmux's own ST comes at the end, harmlessly)
                // and say what happened in the pane.
                shared.vt.lock().feed(TMUX_BANNER);
                shared.mark_dirty();
                self.control = Some((tmux::protocol::Reader::default(), gateway));
            }
        }
    }
}

impl Pipeline {
    fn new(shared: Arc<Shared>, replies: Input, modes: Option<ModeReporter>) -> Self {
        Self {
            shared,
            replies,
            parser: Mutex::new(Parser {
                control: None,
                modes,
            }),
            backlog: Mutex::default(),
            more: Condvar::new(),
            room: Condvar::new(),
        }
    }

    /// The reader thread: read until the PTY closes.
    fn read_loop(self: Arc<Self>, mut reader: PtyReader) {
        let mut buf = vec![0u8; READ_BUFFER];
        loop {
            let n = match reader.read_or_resize(&mut buf) {
                Ok(pytty_pty::ReadEvent::Eof) => break,
                Ok(pytty_pty::ReadEvent::Resize(size)) => {
                    self.apply_stream_resize(size);
                    continue;
                }
                Ok(pytty_pty::ReadEvent::Status(kept, time)) => {
                    self.apply_stream_status(kept, time);
                    continue;
                }
                Ok(pytty_pty::ReadEvent::Data(n)) => n,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            self.shared.output_arrived(n);
            self.take(&buf[..n]);
        }
        let mut backlog = self.backlog.lock();
        backlog.closed = true;
        // The parser finishes what it has, then the reading.
        let parser_finishes = backlog.flooding;
        drop(backlog);
        self.more.notify_all();
        if !parser_finishes {
            self.shared.finish_reading();
        }
    }

    /// Wait until the buffered bytes are with the parser. The lock of the parser then waits
    /// for the end of the parsing.
    fn wait_for_backlog(&self) {
        let mut backlog = self.backlog.lock();
        while backlog.thread && !backlog.data.is_empty() {
            self.more.notify_one();
            self.room.wait(&mut backlog);
        }
    }

    /// A `tyttyy` session keeps another report now, in stream order. Reports of the program
    /// are in the output too: this is for a result that the user saw on another device.
    fn apply_stream_status(&self, kept: Option<StatusReport>, time: u64) {
        if self.shared.work_time.swap(time, Ordering::AcqRel) != time {
            // The order of the agents can change while their status stays.
            self.shared.update_status(|_| true);
        }
        let kept = match kept.map(from_tyttyy_report) {
            // A state that this version does not know.
            Some(None) => return,
            kept => kept.flatten(),
        };
        self.wait_for_backlog();
        let _parser = self.parser.lock();
        self.shared
            .update_status(|status| status.seen_elsewhere(kept.as_ref()));
    }

    /// Resize the local VT in stream order after any buffered bytes finish parsing.
    fn apply_stream_resize(&self, size: PtySize) {
        self.wait_for_backlog();
        let _parser = self.parser.lock();
        let mut vt = self.shared.vt.lock();
        let cur = vt.size();
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);
        if (cur.cols, cur.rows) != (cols, rows) {
            let _ = vt.resize(GridSize { cols, rows, ..cur });
            drop(vt);
            self.shared.mark_dirty();
        }
    }

    /// Parse what was read, or hand it to the parser thread while output floods in.
    fn take(self: &Arc<Self>, bytes: &[u8]) {
        let full = bytes.len() >= FLOOD_READ;
        let mut backlog = self.backlog.lock();
        if !backlog.flooding && !full {
            drop(backlog);
            self.parse(bytes);
            return;
        }
        while backlog.flooding && backlog.data.len() >= MAX_BACKLOG {
            self.room.wait(&mut backlog);
        }
        if !backlog.thread {
            let pipeline = self.clone();
            if spawn_thread("pytty-pty-parser", move || pipeline.parse_loop()).is_err() {
                // No thread to be had: parse here, as without floods.
                drop(backlog);
                self.parse(bytes);
                return;
            }
            backlog.thread = true;
        }
        let before = backlog.data.len();
        backlog.data.extend_from_slice(bytes);
        let started = !std::mem::replace(&mut backlog.flooding, true);
        backlog.flowing = full;
        // Woken for a batch, or when the output stops coming; else it takes what came
        // every BATCH_WAIT.
        let wake = started || !full || (before < BATCH && backlog.data.len() >= BATCH);
        drop(backlog);
        if wake {
            self.more.notify_one();
        }
    }

    fn parse(&self, bytes: &[u8]) {
        self.parser.lock().feed(&self.shared, &self.replies, bytes);
    }

    /// The parser thread: parse what the reader hands over, until it has been without a
    /// flood for a while or the PTY closed.
    fn parse_loop(&self) {
        let mut data = Vec::new();
        while self.next_batch(&mut data) {
            for piece in data.chunks(PARSE_PIECE) {
                self.parse(piece);
            }
            data.clear();
        }
    }

    /// Wait for output to parse and swap it into `data`; false when the thread should end.
    fn next_batch(&self, data: &mut Vec<u8>) -> bool {
        let mut backlog = self.backlog.lock();
        loop {
            if !backlog.data.is_empty() {
                if backlog.flowing && backlog.data.len() < BATCH {
                    self.more.wait_for(&mut backlog, BATCH_WAIT);
                }
                std::mem::swap(&mut backlog.data, data);
                drop(backlog);
                self.room.notify_one();
                return true;
            }
            if backlog.closed {
                let finish = std::mem::take(&mut backlog.flooding);
                backlog.thread = false;
                drop(backlog);
                if finish {
                    self.shared.finish_reading();
                }
                return false;
            }
            if backlog.flooding {
                // Output paused: once it stays paused, the reader parses again.
                if self.more.wait_for(&mut backlog, HANDBACK).timed_out()
                    && backlog.data.is_empty()
                    && !backlog.closed
                {
                    backlog.flooding = false;
                    backlog.data = Vec::new();
                    *data = Vec::new();
                }
                continue;
            }
            if self.more.wait_for(&mut backlog, PARSER_LINGER).timed_out()
                && !backlog.flooding
                && !backlog.closed
            {
                backlog.thread = false;
                return false;
            }
        }
    }
}

/// Shown in a pane that started tmux control mode.
const TMUX_BANNER: &[u8] =
    b"\x1b\\\r\n\x1b[2m[tmux control mode: its windows are open in a window of their own; Esc detaches]\x1b[0m\r\n";

/// Parse output into the terminal: images are decoded without the lock, then placed.
/// Replies (query answers) go to `replies`, or nowhere without it, and changed modes to
/// `reporter`. Returns how many bytes were used, all of them unless tmux control mode
/// started (`true`).
fn process_output(
    shared: &Shared,
    mut output: &[u8],
    replies: Option<&Input>,
    mut reporter: Option<&mut ModeReporter>,
) -> (usize, bool) {
    let total = output.len();
    let mut prepared = None;
    let mut replay_rem = shared.initial_replay_remaining.load(Ordering::Acquire);
    loop {
        let is_replay = replay_rem > 0;
        let chunk = if is_replay {
            let limit = usize::try_from(replay_rem)
                .unwrap_or(usize::MAX)
                .min(output.len());
            &output[..limit]
        } else {
            output
        };
        let (used, reply, events, render, stop, modes) = {
            let mut vt = shared.vt.lock();
            if let Some(prepared) = prepared.take() {
                vt.place_image(prepared);
            }
            let (used, stop) = vt.feed_until(chunk);
            // Under the terminal lock, so the trigger worker knows how far ahead it is.
            shared.triggers.output(&chunk[..used]);
            // Also under it: a frame never sees a hold whose start is not recorded.
            let render = shared.update_hold(vt.render_held());
            let modes = reporter.is_some().then(|| vt.modes());
            let events = vt.take_events();
            let has_pwd = events.iter().any(|e| matches!(e, VtEvent::PwdChanged(_)));
            let has_reset = events.iter().any(|e| matches!(e, VtEvent::FullReset));
            if has_pwd || has_reset {
                *shared.cwd.lock() = Cwd::reported(&vt);
            }
            if has_reset {
                *shared.vt_title.lock() = vt.title();
            }
            shared.alt_screen.store(vt.alt_screen(), Ordering::Release);
            (used, vt.take_replies(), events, render, stop, modes)
        };
        if is_replay {
            replay_rem = replay_rem.saturating_sub(used as u64);
            shared
                .initial_replay_remaining
                .store(replay_rem, Ordering::Release);
        }
        output = &output[used..];
        if let Some(replies) = replies
            && !reply.is_empty()
        {
            replies.send_from(reply, InputSource::Terminal);
        }
        if let (Some(reporter), Some(modes)) = (reporter.as_deref_mut(), modes) {
            reporter.report(modes);
        }
        shared.vt_events_inner(events, is_replay);
        if render {
            shared.mark_dirty();
        }
        match stop {
            // Decode the image without the lock, so frames and input carry on meanwhile,
            // then place it and feed the rest.
            Some(Stop::Image(image)) => prepared = Some(image.prepare()),
            Some(Stop::TmuxControl) => return (total - output.len(), true),
            None if !output.is_empty() && used > 0 => continue,
            None => return (total, false),
        }
    }
}

/// The states and the kinds of a report, each at its number in the `tyttyy` protocol.
const TYTTYY_STATES: [ProgramState; 6] = [
    ProgramState::Idle,
    ProgramState::Working,
    ProgramState::Done,
    ProgramState::Blocked,
    ProgramState::Error,
    ProgramState::Clear,
];
const TYTTYY_KINDS: [BlockedKind; 3] = [
    BlockedKind::Permission,
    BlockedKind::Question,
    BlockedKind::Auth,
];

fn to_tyttyy_report(report: ProgramStatusReport) -> Option<StatusReport> {
    let kind = |kind| TYTTYY_KINDS.iter().position(|&k| k == kind);
    Some(StatusReport {
        id: report.id,
        state: TYTTYY_STATES.iter().position(|&s| s == report.state)? as u8,
        kind: report.kind.and_then(kind).map(|kind| kind as u8),
        progress: report.progress,
        app: report.app,
        title: report.title,
        msg: report.msg,
    })
}

/// `None` for a state that this version does not know.
fn from_tyttyy_report(report: StatusReport) -> Option<ProgramStatusReport> {
    let kind = |kind| TYTTYY_KINDS.get(usize::from(kind)).copied();
    Some(ProgramStatusReport {
        id: report.id,
        state: *TYTTYY_STATES.get(usize::from(report.state))?,
        kind: report.kind.and_then(kind),
        progress: report.progress,
        app: report.app,
        title: report.title,
        msg: report.msg,
    })
}

/// The grid a session starts with.
fn grid_size(config: &SessionConfig) -> GridSize {
    GridSize {
        cols: config.size.cols.max(1),
        rows: config.size.rows.max(1),
        ..config.size
    }
}

/// The terminal grid in a pane of `pane` cells, and whether the pane shows its timestamp
/// column: with `times`, [`TIMESTAMP_COLUMNS`] fewer columns, if the pane has
/// [`MIN_COLUMNS_WITH_TIMESTAMPS`].
fn grid_in_pane(pane: GridSize, times: bool) -> (GridSize, bool) {
    if times && pane.cols >= MIN_COLUMNS_WITH_TIMESTAMPS {
        let cols = pane.cols - TIMESTAMP_COLUMNS;
        (GridSize { cols, ..pane }, true)
    } else {
        (pane, false)
    }
}

/// A terminal of `size` set up as `config` says: `restored` (from a snapshot) if there is
/// one, else a new one.
fn configured_vt(config: &SessionConfig, size: GridSize, restored: Option<Vt>) -> Result<Vt> {
    // Restored contents are not output: triggers only see what comes after.
    let mut vt = match restored {
        Some(vt) => vt,
        None => Vt::new(size.cols, size.rows)?,
    };
    vt.resize(size)?;
    vt.set_colors(&config.theme.term_colors())?;
    vt.set_color_scheme(config.theme.color_scheme());
    vt.set_scrollback_limit(config.scrollback_bytes)?;
    vt.set_cursor_defaults(config.cursor_style, config.cursor_blink)?;
    vt.set_option_as_alt(config.option_as_alt);
    vt.set_grapheme_clustering(config.grapheme_clustering)?;
    vt.set_image_memory(config.image_memory)?;
    // ConPTY keeps its own screen buffer without scrollback.
    vt.set_resize_pulls_scrollback(!cfg!(windows))?;
    Ok(vt)
}

/// The shared state around `vt`, with `config`'s notification and clipboard settings.
fn configured_shared(vt: Vt, wakeup: Option<Wakeup>, config: &SessionConfig) -> Arc<Shared> {
    let shared = Arc::new(Shared::new(vt, wakeup));
    Compressor::watch(&shared);
    {
        let mut commands = shared.commands.lock();
        commands.notify_after = config.notify_long_commands;
        commands.notify_agent_finished = config.notify_agent_finished;
        commands.notify_only_unfocused = config.notify_only_unfocused;
    }
    {
        let mut clipboard = shared.clipboard.lock();
        clipboard.policy = config.clipboard_read;
        clipboard.writes = config.clipboard_write;
    }
    shared
        .downloads_denied
        .store(config.downloads == DownloadPolicy::Deny, Ordering::Release);
    shared
        .visual_bell
        .store(config.visual_bell, Ordering::Release);
    shared
        .timestamps
        .store(config.timestamps, Ordering::Release);
    shared
        .timestamp_repeat_mark
        .store(config.timestamp_repeat_mark, Ordering::Release);
    if let Some(title) = config
        .reported_title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        *shared.reported_title.lock() = Some(title.to_owned());
    }
    shared
}

/// `name=base64` from OSC 1337 SetUserVar, decoded.
fn decode_user_var(value: &str) -> Option<(String, String)> {
    use base64::Engine as _;
    let (name, encoded) = value.split_once('=')?;
    let decoded = base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT
        .decode(encoded.trim())
        .ok()?;
    Some((
        name.to_owned(),
        String::from_utf8_lossy(&decoded).into_owned(),
    ))
}

/// Bytes on their way to the child: keys and pastes from the UI thread, answers to
/// queries from the reader, trigger texts, tmux commands. Written from the calling thread
/// at once when nothing is queued before them and the terminal takes them (it does unless
/// the program stopped reading its input): no hop to another thread, and the calling thread
/// never waits. What the terminal does not take goes to the writer thread, in order.
#[derive(Clone)]
pub(crate) struct Input {
    queue: Arc<Mutex<Queue>>,
    tx: Sender<WriteChunk>,
}

struct WriteChunk {
    delay: Option<Duration>,
    source: InputSource,
    bytes: Vec<u8>,
}

const WRITER_IDLE_TIMEOUT: Duration = Duration::from_secs(5);

struct Queue {
    /// The number of all bytes that were sent.
    sent: u64,
    /// Writes queued for the writer thread and not written yet, the one it is writing
    /// included. While there are any, new writes queue behind them.
    pending: usize,
    /// Writes straight to the terminal (Unix PTYs); `None` sends everything through the
    /// queue.
    direct: Option<PtyWriter>,
    /// Fallback writer kept while no `pytty-pty-writer` thread is running (Unix PTYs).
    idle_writer: Option<PtyWriter>,
    /// Receiver handed to the writer thread when spawned lazily (Unix PTYs).
    rx: Option<Receiver<WriteChunk>>,
    /// Whether a `pytty-pty-writer` thread is currently running.
    writer_active: bool,
    /// Idle timeout before a lazily spawned writer thread exits.
    idle_timeout: Duration,
}

impl Input {
    /// Input for a PTY. On Unix, the fallback writer thread is spawned lazily when a write
    /// queues and exits after [`WRITER_IDLE_TIMEOUT`] of idleness. On Windows, the writer
    /// thread stays eager because ConPTY has no non-blocking write.
    fn pty(writer: PtyWriter) -> std::io::Result<Self> {
        let direct = cfg!(unix).then(|| writer.try_clone()).transpose()?;
        let is_lazy = direct.is_some();
        let (input, rx) = Self::new(direct);
        if is_lazy {
            let mut q = input.queue.lock();
            q.idle_writer = Some(writer);
            q.rx = Some(rx);
        } else {
            let queue = input.queue.clone();
            queue.lock().writer_active = true;
            spawn_thread("pytty-pty-writer", move || {
                write_loop(writer, rx, &queue, None)
            })?;
        }
        Ok(input)
    }

    #[cfg(test)]
    fn pty_lazy_with_timeout(writer: PtyWriter, timeout: Duration) -> std::io::Result<Self> {
        let direct = writer.try_clone()?;
        let (input, rx) = Self::new(Some(direct));
        let mut q = input.queue.lock();
        q.idle_writer = Some(writer);
        q.rx = Some(rx);
        q.idle_timeout = timeout;
        drop(q);
        Ok(input)
    }

    /// Input that only queues, for a thread of the caller's to take from.
    fn queued() -> (Self, Receiver<WriteChunk>) {
        Self::new(None)
    }

    fn new(direct: Option<PtyWriter>) -> (Self, Receiver<WriteChunk>) {
        let (tx, rx) = mpsc::channel();
        let queue = Arc::new(Mutex::new(Queue {
            sent: 0,
            pending: 0,
            direct,
            idle_writer: None,
            rx: None,
            writer_active: false,
            idle_timeout: WRITER_IDLE_TIMEOUT,
        }));
        (Self { queue, tx }, rx)
    }

    /// Ensure the fallback writer thread is running for lazy Unix inputs.
    /// Must be called while holding `self.queue`.
    fn ensure_writer(&self, queue: &mut Queue) -> bool {
        if queue.writer_active {
            return true;
        }
        let (Some(writer), Some(rx)) = (queue.idle_writer.take(), queue.rx.take()) else {
            return false;
        };
        let q = self.queue.clone();
        let idle_timeout = queue.idle_timeout;
        if spawn_thread("pytty-pty-writer", move || {
            write_loop(writer, rx, &q, Some(idle_timeout))
        })
        .is_err()
        {
            return false;
        }
        queue.writer_active = true;
        true
    }

    /// Write `bytes`: at once where it can, else after what is queued.
    pub(crate) fn send(&self, bytes: Vec<u8>) {
        self.send_from(bytes, InputSource::User);
    }

    /// The number of all bytes that were sent, those that wait included.
    fn sent(&self) -> u64 {
        self.queue.lock().sent
    }

    fn send_from(&self, bytes: Vec<u8>, source: InputSource) {
        let mut queue = self.queue.lock();
        queue.sent += bytes.len() as u64;
        let mut written = 0;
        if queue.pending == 0
            && let Some(direct) = &mut queue.direct
        {
            while written < bytes.len() {
                match direct.try_write(&bytes[written..], source) {
                    Ok(0) => break,
                    Ok(n) => written += n,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    // Full (or gone): the writer thread waits for it.
                    Err(_) => break,
                }
            }
            if written == bytes.len() {
                return;
            }
        }
        // Queued under the lock, so whatever is sent after this goes after it.
        if queue.direct.is_some() && !self.ensure_writer(&mut queue) {
            return;
        }
        let rest = if written == 0 {
            bytes
        } else {
            bytes[written..].to_vec()
        };
        if self
            .tx
            .send(WriteChunk {
                delay: None,
                source,
                bytes: rest,
            })
            .is_ok()
        {
            queue.pending += 1;
        }
    }

    /// Queue `bytes` on the writer thread after sleeping `delay`, preserving FIFO order
    /// after everything already sent or queued without blocking the caller.
    pub(crate) fn send_after(&self, bytes: Vec<u8>, delay: Duration) {
        if bytes.is_empty() {
            return;
        }
        let mut queue = self.queue.lock();
        queue.sent += bytes.len() as u64;
        if queue.direct.is_some() && !self.ensure_writer(&mut queue) {
            return;
        }
        if self
            .tx
            .send(WriteChunk {
                delay: Some(delay),
                source: InputSource::User,
                bytes,
            })
            .is_ok()
        {
            queue.pending += 1;
        }
    }
}

fn write_loop(
    mut writer: PtyWriter,
    input: Receiver<WriteChunk>,
    queue: &Mutex<Queue>,
    idle_timeout: Option<Duration>,
) {
    loop {
        let chunk = match idle_timeout {
            Some(timeout) => match input.recv_timeout(timeout) {
                Ok(chunk) => chunk,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let mut q = queue.lock();
                    if q.pending == 0 {
                        q.idle_writer = Some(writer);
                        q.rx = Some(input);
                        q.writer_active = false;
                        return;
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    queue.lock().writer_active = false;
                    return;
                }
            },
            None => match input.recv() {
                Ok(chunk) => chunk,
                Err(_) => {
                    queue.lock().writer_active = false;
                    return;
                }
            },
        };
        if let Some(delay) = chunk.delay {
            std::thread::sleep(delay);
        }
        if writer.write_all_from(&chunk.bytes, chunk.source).is_err() {
            queue.lock().writer_active = false;
            return;
        }
        queue.lock().pending -= 1;
    }
}

fn pty_size(size: GridSize) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
        cell_width: u16::try_from(size.cell_width).unwrap_or(u16::MAX),
        cell_height: u16::try_from(size.cell_height).unwrap_or(u16::MAX),
    }
}

/// What a session of `config` starts: its command (a `~` that starts the program is the
/// home directory), else the login shell.
pub(crate) fn pty_command(config: &SessionConfig) -> pytty_pty::Command {
    let mut command = match config.command.split_first() {
        Some((program, args)) => {
            pytty_pty::Command::new(crate::config::expand_home(program)).args(args)
        }
        None => pytty_pty::Command::default_shell(),
    };
    if let Some(cwd) = &config.cwd {
        command = command.cwd(cwd);
    }
    for key in &config.env_remove {
        command = command.env_remove(key);
    }
    for (key, value) in &config.env {
        command = command.env(key, value);
    }
    command
}

/// The viewport cell under a surface position, clamped to the grid.
fn cell_at(size: GridSize, x: f32, y: f32) -> CellPoint {
    let axis = |pos: f32, padding: u32, cell: u32, count: u16| -> u16 {
        if cell == 0 {
            return 0;
        }
        // Truncation is the intent: pixel to cell index.
        let index = ((pos - padding as f32).max(0.0) / cell as f32) as u32;
        u16::try_from(index)
            .unwrap_or(u16::MAX)
            .min(count.saturating_sub(1))
    };
    CellPoint {
        col: axis(x, size.padding_x, size.cell_width, size.cols),
        row: axis(y, size.padding_y, size.cell_height, size.rows),
    }
}

/// Where a selection drag wants the view to scroll (`Some(true)`: up into history), while
/// the left button is held for it and the screen has scrollback to show.
fn autoscroll_wanted(vt: &Vt, input: &InputSide) -> Option<bool> {
    if !input.selecting || input.smart_selected || vt.alt_screen() {
        return None;
    }
    vt.selection_autoscroll()
}

/// End the selection because input goes to the program; returns whether there was one.
/// Copy mode keeps its selection: its own keys end it.
fn end_selection(vt: &mut Vt) -> bool {
    !vt.copy_mode() && vt.has_selection() && vt.clear_selection().is_ok()
}

fn button_bit(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::Right => Some(4),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Session>();
    }

    #[test]
    fn wakeups_are_coalesced_until_the_frontend_catches_up() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakeup: Wakeup = Arc::new({
            let count = count.clone();
            move || {
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        let shared = Shared::new(Vt::new(10, 2).unwrap(), Some(wakeup));
        shared.notify();
        shared.notify();
        shared.push_events([Event::Bell]);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        // What fill_frame and poll_events do before reading state.
        shared.wakeup_pending.store(false, Ordering::Release);
        shared.notify();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        // After drop the callback is gone.
        shared.wakeup_pending.store(false, Ordering::Release);
        *shared.wakeup.write() = None;
        shared.notify();
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn dirty_wakeup_is_not_swallowed_by_a_pending_event_wakeup() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakeup: Wakeup = Arc::new({
            let count = count.clone();
            move || {
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        let shared = Shared::new(Vt::new(10, 2).unwrap(), Some(wakeup));
        // An event (e.g. OSC status/title) wakes the frontend before render_dirty is set.
        shared.push_events([Event::Bell]);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        // Output marks the frame dirty before poll_events clears wakeup_pending: must still wake
        // the frontend so dirty_notified cannot get stuck true with no pending render.
        shared.mark_dirty();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        // Subsequent dirty marks stay coalesced until fill_frame clears dirty_notified.
        shared.mark_dirty();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        // Clearing wakeup_pending (poll_events) does not clear dirty_notified, and clearing
        // render_dirty + dirty_notified (fill_frame) re-arms render wakeups.
        shared.wakeup_pending.store(false, Ordering::Release);
        shared.render_dirty.store(false, Ordering::SeqCst);
        shared.dirty_notified.store(false, Ordering::SeqCst);
        shared.mark_dirty();
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_reader_of_the_text_hears_of_each_output_without_frames() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakeup: Wakeup = Arc::new({
            let count = count.clone();
            move || {
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        let shared = Shared::new(Vt::new(10, 2).unwrap(), Some(wakeup));
        for n in 1..4 {
            shared.mark_dirty();
            shared.mark_dirty();
            assert_eq!(count.load(Ordering::SeqCst), n);
            shared.expect_output();
        }
        let waits = shared.render_dirty.load(Ordering::SeqCst);
        assert!(waits, "a frame still has it to draw");
    }

    #[test]
    fn long_commands_are_announced_only_in_the_background() {
        let shared = Shared::new(Vt::new(10, 2).unwrap(), None);
        shared.commands.lock().notify_after = Some(Duration::ZERO);
        let run = |shared: &Shared| {
            shared.vt_events(vec![
                VtEvent::Semantic(SemanticMark::CommandExecuted),
                VtEvent::CommandLine("cargo build".into()),
                VtEvent::Semantic(SemanticMark::CommandFinished {
                    exit_code: Some(0),
                    aid: None,
                }),
            ]);
            std::mem::take(&mut *shared.events.lock())
        };
        let focused = run(&shared);
        assert!(focused.iter().any(|e| matches!(
            e,
            Event::CommandFinished { command_line: Some(line), .. } if line == "cargo build"
        )));
        assert!(
            !focused
                .iter()
                .any(|e| matches!(e, Event::Notification { .. }))
        );
        shared.focused.store(false, Ordering::Release);
        assert!(run(&shared).contains(&Event::Notification {
            title: "cargo build".into(),
            body: "Finished after 0 s".into()
        }));
        // Without a `C` there is nothing to time.
        shared.vt_events(vec![VtEvent::Semantic(SemanticMark::CommandFinished {
            exit_code: Some(0),
            aid: None,
        })]);
        assert_eq!(shared.events.lock().len(), 1);
    }

    #[test]
    fn clipboard_reads_follow_the_policy() {
        let shared = Shared::new(Vt::new(10, 2).unwrap(), None);
        let read = VtEvent::ClipboardRead {
            target: ClipboardTarget::Standard,
        };
        let requests = |shared: &Shared| {
            std::mem::take(&mut *shared.events.lock())
                .into_iter()
                .filter_map(|e| match e {
                    Event::ClipboardReadRequest { confirm, .. } => Some(confirm),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        shared.vt_events(vec![read.clone()]);
        assert_eq!(requests(&shared), [true], "asks by default");
        shared.clipboard.lock().policy = Osc52Read::Allow;
        shared.vt_events(vec![read.clone()]);
        assert_eq!(requests(&shared), [false]);
        shared.clipboard.lock().policy = Osc52Read::Deny;
        shared.vt_events(vec![read.clone()]);
        assert!(requests(&shared).is_empty());
        // A program asking over and over is ignored once a few requests are pending.
        shared.clipboard.lock().policy = Osc52Read::Allow;
        shared.vt_events(vec![read; 10]);
        assert_eq!(requests(&shared).len(), MAX_PENDING_CLIPBOARD_READS - 2);
    }

    #[test]
    fn follows_the_host_the_shell_reports() {
        let mut tracker = HostTracker::default();
        let host = |text: &str| RemoteHost::parse(text);
        // OSC 7 from another machine, then RemoteHost naming the user there.
        let remote = host("build.example").unwrap();
        assert_eq!(
            tracker.reported(Some(remote.clone()), HostSource::Osc7),
            Some(Some(remote))
        );
        let with_user = host("ci@build.example").unwrap();
        assert_eq!(with_user.user.as_deref(), Some("ci"));
        assert_eq!(
            tracker.reported(Some(with_user.clone()), HostSource::ITerm2),
            Some(Some(with_user.clone()))
        );
        // OSC 7 on the same host keeps the user; a local one does not undo RemoteHost.
        assert_eq!(
            tracker.reported(host("build.example"), HostSource::Osc7),
            None
        );
        assert_eq!(tracker.reported(host("localhost"), HostSource::Osc7), None);
        // Without RemoteHost, a local OSC 7 directory means back home.
        let mut tracker = HostTracker::default();
        tracker.reported(host("far.example"), HostSource::Osc7);
        assert_eq!(tracker.reported(None, HostSource::Osc7), Some(None));
        assert_eq!(tracker.reported(None, HostSource::Osc7), None, "no change");
        assert_eq!(RemoteHost::parse(""), None);
        assert!(host("localhost").unwrap().is_local());
    }

    #[test]
    fn clipboard_writes_can_be_refused() {
        let shared = Shared::new(Vt::new(10, 2).unwrap(), None);
        let write = VtEvent::ClipboardWrite {
            target: ClipboardTarget::Standard,
            text: "hi".into(),
        };
        shared.clipboard.lock().writes = false;
        shared.vt_events(vec![write.clone()]);
        assert!(shared.events.lock().is_empty());
        shared.clipboard.lock().writes = true;
        shared.vt_events(vec![write]);
        assert_eq!(shared.events.lock().len(), 1);
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(human_duration(Duration::from_secs(45)), "45 s");
        assert_eq!(human_duration(Duration::from_secs(133)), "2 min 13 s");
        assert_eq!(human_duration(Duration::from_secs(3900)), "1 h 5 min");
    }

    #[test]
    fn render_hold_times_out() {
        let shared = Shared::new(Vt::new(10, 2).unwrap(), None);
        assert!(!shared.update_hold(true), "a new hold defers rendering");
        assert!(shared.frame_held(true));
        *shared.hold_since.lock() = Some(Instant::now() - RENDER_HOLD_TIMEOUT);
        assert!(shared.update_hold(true), "an expired hold renders anyway");
        assert!(!shared.frame_held(true));
        assert!(shared.update_hold(false));
        assert!(!shared.frame_held(false));
    }

    /// A full repaint (Claude Code: hold, clear, paint, release) never shows half done,
    /// also when a frame is built right after its first bytes are parsed.
    #[test]
    fn a_frame_waits_for_a_held_repaint() {
        let shared = Shared::new(Vt::new(10, 2).unwrap(), None);
        assert!(!shared.frame_held(false));
        assert!(
            shared.frame_held(true),
            "held before the start of the hold is recorded"
        );
        process_output(&shared, b"\x1b[?2026h\x1b[2J\x1b[Hhalf", None, None);
        assert!(shared.frame_held(shared.vt.lock().render_held()));
        // As a frame that found the hold leaves it.
        shared.render_dirty.store(false, Ordering::SeqCst);
        shared.dirty_notified.store(false, Ordering::SeqCst);
        process_output(&shared, b" done\x1b[?2026l", None, None);
        assert!(!shared.frame_held(shared.vt.lock().render_held()));
        assert!(
            shared.render_dirty.load(Ordering::SeqCst),
            "the finished repaint is drawn"
        );
        process_output(&shared, b"\x1b[?2026h", None, None);
        *shared.hold_since.lock() = Some(Instant::now() - RENDER_HOLD_TIMEOUT);
        assert!(
            !shared.frame_held(true),
            "a hold that timed out is drawn anyway"
        );
    }

    #[test]
    fn parses_cwd_urls() {
        assert_eq!(
            Cwd::parse("file://mac.local/Users/me/My%20Dir"),
            Some(Cwd {
                path: PathBuf::from("/Users/me/My Dir"),
                host: Some("mac.local".into())
            })
        );
        assert_eq!(
            Cwd::parse("/tmp"),
            Some(Cwd {
                path: PathBuf::from("/tmp"),
                host: None
            })
        );
        assert_eq!(
            Cwd::parse("kitty-shell-cwd:///srv").map(|c| c.path),
            Some(PathBuf::from("/srv"))
        );
        assert_eq!(Cwd::parse(""), None);
    }

    #[test]
    fn maps_pixels_to_cells() {
        let size = GridSize {
            cell_width: 10,
            cell_height: 20,
            padding_x: 5,
            padding_y: 5,
            ..GridSize::new(80, 24)
        };
        assert_eq!(cell_at(size, 0.0, 0.0), CellPoint { col: 0, row: 0 });
        assert_eq!(cell_at(size, 26.0, 46.0), CellPoint { col: 2, row: 2 });
        assert_eq!(cell_at(size, 1e6, 1e6), CellPoint { col: 79, row: 23 });
    }

    #[test]
    fn reported_title_overrides_and_clears_on_vt_events() {
        let shared = Shared::new(Vt::new(10, 2).unwrap(), None);
        let take_events = || std::mem::take(&mut *shared.events.lock());
        let set_and_events = |title: Option<&str>| {
            let changed = shared.set_reported_title(title.map(str::to_owned));
            let events = take_events();
            (changed, events)
        };

        assert_eq!(shared.title(), "");
        assert_eq!(shared.reported_title(), None);

        let (changed, events) = set_and_events(Some("  Investigate tab sync  "));
        assert!(changed);
        assert_eq!(shared.title(), "Investigate tab sync");
        assert_eq!(
            shared.reported_title().as_deref(),
            Some("Investigate tab sync")
        );
        assert_eq!(
            events,
            vec![Event::TitleChanged("Investigate tab sync".into())]
        );

        // Idempotent update returns false and emits no event.
        assert_eq!(
            set_and_events(Some("Investigate tab sync")),
            (false, vec![])
        );

        // Clearing restores the underlying VT title and emits TitleChanged.
        let (changed, events) = set_and_events(None);
        assert!(changed);
        assert_eq!(shared.title(), "");
        assert_eq!(shared.reported_title(), None);
        assert_eq!(events, vec![Event::TitleChanged(String::new())]);

        // OSC title supersedes reported_title.
        assert!(shared.set_reported_title(Some("Agent session".into())));
        let _ = take_events();
        process_output(&shared, b"\x1b]2;nvim\x07", None, None);
        assert_eq!(shared.reported_title(), None);
        assert_eq!(shared.title(), "nvim");
        assert_eq!(take_events(), vec![Event::TitleChanged("nvim".into())]);

        // PromptStart clears reported_title and restores VT title.
        assert!(shared.set_reported_title(Some("Agent session".into())));
        let _ = take_events();
        shared.vt_events(vec![VtEvent::Semantic(SemanticMark::PromptStart {
            aid: None,
        })]);
        assert_eq!(shared.reported_title(), None);
        assert_eq!(shared.title(), "nvim");
        let events = take_events();
        assert!(events.contains(&Event::TitleChanged("nvim".into())));

        // FullReset clears reported_title and restores VT title.
        assert!(shared.set_reported_title(Some("Agent session".into())));
        let _ = take_events();
        shared.vt_events(vec![VtEvent::FullReset]);
        assert_eq!(shared.reported_title(), None);
        let events = take_events();
        assert!(events.contains(&Event::TitleChanged("nvim".into())));
    }

    #[test]
    fn initial_replay_preserves_reported_title_until_live_output() {
        let shared = Shared::new(Vt::new(20, 4).unwrap(), None);
        assert!(shared.set_reported_title(Some("Agent Task Alpha".into())));
        let _ = std::mem::take(&mut *shared.events.lock());

        let replay = b"\x1b]2;old shell\x1b\\\x1b]133;A\x07history";
        let combined = [replay.as_slice(), b" live"].concat();
        shared
            .initial_replay_remaining
            .store(replay.len() as u64, Ordering::Release);

        let (used, stopped) = process_output(&shared, &combined, None, None);
        assert_eq!(used, combined.len());
        assert!(!stopped);
        assert_eq!(shared.initial_replay_remaining.load(Ordering::Acquire), 0);
        assert_eq!(shared.reported_title().as_deref(), Some("Agent Task Alpha"));
        assert_eq!(shared.title(), "Agent Task Alpha");
        let replay_events = std::mem::take(&mut *shared.events.lock());
        assert!(
            !replay_events
                .iter()
                .any(|e| matches!(e, Event::TitleChanged(_))),
            "unexpected TitleChanged during replay: {replay_events:?}"
        );

        // Live OSC title after replay clears reported_title normally.
        process_output(&shared, b"\x1b]2;new live\x1b\\", None, None);
        assert_eq!(shared.reported_title(), None);
        assert_eq!(shared.title(), "new live");
        assert_eq!(
            std::mem::take(&mut *shared.events.lock()),
            vec![Event::TitleChanged("new live".into())]
        );

        // Live PromptStart also clears reported_title once replay has ended.
        assert!(shared.set_reported_title(Some("Agent Task Beta".into())));
        let _ = std::mem::take(&mut *shared.events.lock());
        process_output(&shared, b"\x1b]133;A\x07", None, None);
        assert_eq!(shared.reported_title(), None);
        assert_eq!(shared.title(), "new live");
        assert!(
            std::mem::take(&mut *shared.events.lock())
                .contains(&Event::TitleChanged("new live".into()))
        );
    }

    #[test]
    fn agent_finished_notifications_respect_setting_focus_replay_and_dedup() {
        let done = |id: Option<&str>, app: Option<&str>, title: Option<&str>, msg: Option<&str>| {
            VtEvent::ProgramStatus(ProgramStatusReport {
                id: id.map(str::to_owned),
                state: ProgramState::Done,
                kind: None,
                progress: None,
                app: app.map(str::to_owned),
                title: title.map(str::to_owned),
                msg: msg.map(str::to_owned),
            })
        };
        let working = |id: Option<&str>| {
            VtEvent::ProgramStatus(ProgramStatusReport {
                id: id.map(str::to_owned),
                state: ProgramState::Working,
                kind: None,
                progress: None,
                app: Some("claude".into()),
                title: None,
                msg: None,
            })
        };
        let take_notifs = |shared: &Shared| -> Vec<(String, String)> {
            std::mem::take(&mut *shared.events.lock())
                .into_iter()
                .filter_map(|e| match e {
                    Event::Notification { title, body } => Some((title, body)),
                    _ => None,
                })
                .collect()
        };

        let shared = Shared::new(Vt::new(40, 10).unwrap(), None);
        shared.focused.store(false, Ordering::Release);

        // Disabled by default: no notification emitted.
        shared.vt_events(vec![done(None, Some("claude"), Some("Task A"), None)]);
        assert!(take_notifs(&shared).is_empty());

        // Clear and enable.
        shared.vt_events(vec![working(None)]);
        let _ = take_notifs(&shared);
        shared.commands.lock().notify_agent_finished = true;

        // Suppressed during initial replay.
        shared.vt_events_inner(vec![done(None, Some("claude"), Some("Replay"), None)], true);
        assert!(take_notifs(&shared).is_empty());

        // Clear after replay so live transition fires.
        shared.vt_events(vec![working(None)]);
        let _ = take_notifs(&shared);

        // Live done while unfocused emits notification.
        shared.vt_events(vec![done(None, Some("claude"), Some("Task B"), None)]);
        assert_eq!(
            take_notifs(&shared),
            vec![("Task B".into(), "claude finished".into())]
        );

        // Repeated done for the same record id is deduplicated.
        shared.vt_events(vec![done(None, Some("claude"), Some("Task B"), None)]);
        assert!(take_notifs(&shared).is_empty());

        // Transition working -> done fires again, and explicit msg overrides body.
        shared.vt_events(vec![working(None)]);
        shared.vt_events(vec![done(
            None,
            Some("codex"),
            None,
            Some("All tests passed"),
        )]);
        assert_eq!(
            take_notifs(&shared),
            vec![("codex".into(), "All tests passed".into())]
        );

        // Suppressed while focused when notify_only_unfocused is true.
        shared.focused.store(true, Ordering::Release);
        shared.vt_events(vec![working(Some("job1"))]);
        shared.vt_events(vec![done(
            Some("job1"),
            Some("claude"),
            Some("Job 1"),
            None,
        )]);
        assert!(take_notifs(&shared).is_empty());

        // Emitted while focused when notify_only_unfocused is false.
        shared.commands.lock().notify_only_unfocused = false;
        shared.vt_events(vec![working(Some("job2"))]);
        shared.vt_events(vec![done(
            Some("job2"),
            Some("claude"),
            Some("Job 2"),
            None,
        )]);
        assert_eq!(
            take_notifs(&shared),
            vec![("Job 2".into(), "claude finished".into())]
        );
    }

    #[cfg(unix)]
    #[test]
    fn release_size_clears_sent_size_and_resize_reclaims_it() {
        let config = SessionConfig {
            command: vec!["/bin/cat".into()],
            cwd: Some(std::path::PathBuf::from("/")),
            size: GridSize::new(80, 24),
            ..SessionConfig::default()
        };
        let session = Session::spawn(config, Arc::new(|| {})).unwrap();
        let grid = session.size();

        // First resize sets sent_size even when vt.size() already matches.
        assert_eq!(*session.sent_size.lock(), None);
        session.resize(grid).unwrap();
        assert_eq!(*session.sent_size.lock(), Some(grid));

        // release_size clears sent_size so focus(true) / user_input() / reclaim_size() do not
        // push a size or deadlock.
        session.release_size();
        assert_eq!(*session.sent_size.lock(), None);
        session.focus(true);
        session.reclaim_size();
        assert_eq!(*session.sent_size.lock(), None);

        // Subsequent resize with the same grid re-records sent_size; reclaim_size does not deadlock.
        session.resize(grid).unwrap();
        assert_eq!(*session.sent_size.lock(), Some(grid));
        session.reclaim_size();
        assert_eq!(*session.sent_size.lock(), Some(grid));
    }

    #[test]
    fn apply_stream_resize_updates_vt_before_wide_output() {
        let shared = Arc::new(Shared::new(Vt::new(100, 30).unwrap(), None));
        let (input, _rx) = Input::queued();
        let pipeline = Pipeline::new(shared.clone(), input, None);

        pipeline.apply_stream_resize(PtySize {
            cols: 125,
            rows: 58,
            cell_width: 0,
            cell_height: 0,
        });
        assert_eq!(shared.vt.lock().size().cols, 125);
        assert_eq!(shared.vt.lock().size().rows, 58);

        let line = "a".repeat(125);
        pipeline.parse(line.as_bytes());
        let text = shared.vt.lock().text(false).unwrap();
        let first_line = text.lines().next().unwrap_or("");
        assert_eq!(first_line.len(), 125);
    }

    #[test]
    fn shared_caches_title_cwd_and_alt_screen() {
        let shared = Shared::new(Vt::new(40, 10).unwrap(), None);
        assert_eq!(shared.title(), "");
        assert_eq!(*shared.cwd.lock(), None);
        assert!(!shared.alt_screen.load(Ordering::Acquire));

        process_output(&shared, b"\x1b]2;hello\x07", None, None);
        assert_eq!(shared.title(), "hello");

        process_output(&shared, b"\x1b]7;file://host.local/tmp/dir\x07", None, None);
        assert_eq!(
            *shared.cwd.lock(),
            Some(Cwd {
                path: PathBuf::from("/tmp/dir"),
                host: Some("host.local".into()),
            })
        );

        // Plain CurrentDir preserves host from previous OSC 7.
        process_output(&shared, b"\x1b]1337;CurrentDir=/tmp/other\x07", None, None);
        assert_eq!(
            *shared.cwd.lock(),
            Some(Cwd {
                path: PathBuf::from("/tmp/other"),
                host: Some("host.local".into()),
            })
        );

        process_output(&shared, b"\x1b[?1049h", None, None);
        assert!(shared.alt_screen.load(Ordering::Acquire));
        process_output(&shared, b"\x1b[?1049l", None, None);
        assert!(!shared.alt_screen.load(Ordering::Acquire));
    }

    #[cfg(unix)]
    #[test]
    fn lazy_writer_spawns_on_queue_exits_when_idle_and_respawns() {
        use std::io::Read as _;
        let mut pty = pytty_pty::spawn(
            &pytty_pty::Command::new("/bin/cat"),
            PtySize {
                cols: 80,
                rows: 24,
                cell_width: 0,
                cell_height: 0,
            },
        )
        .unwrap();
        let input = Input::pty_lazy_with_timeout(pty.writer, Duration::from_millis(80)).unwrap();
        // No writer thread spawned eagerly.
        assert!(!input.queue.lock().writer_active);
        assert!(input.queue.lock().idle_writer.is_some());

        // Queued writes spawn the thread and preserve FIFO order.
        input.send_after(b"first-".to_vec(), Duration::from_millis(10));
        input.send_from(b"second\n".to_vec(), InputSource::User);
        assert!(input.queue.lock().writer_active);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut collected = Vec::new();
        let mut buf = [0u8; 64];
        while !collected
            .windows(13)
            .any(|w| w == b"first-second\r" || w == b"first-second\n")
            && Instant::now() < deadline
        {
            if let Ok(n) = pty.reader.read(&mut buf)
                && n > 0
            {
                collected.extend_from_slice(&buf[..n]);
            }
        }
        let text = String::from_utf8_lossy(&collected);
        assert!(text.contains("first-second"), "got: {text:?}");

        // Wait for idle exit.
        let exit_deadline = Instant::now() + Duration::from_secs(2);
        while input.queue.lock().writer_active && Instant::now() < exit_deadline {
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(!input.queue.lock().writer_active);
        assert!(input.queue.lock().idle_writer.is_some());

        // Respawn on a subsequent queued write.
        input.send_after(b"third\n".to_vec(), Duration::from_millis(5));
        assert!(input.queue.lock().writer_active);
        let _ = pty.child.hangup();
    }

    #[cfg(unix)]
    #[test]
    fn render_state_is_lazy_and_trimmable() {
        let config = SessionConfig {
            command: vec!["/bin/cat".into()],
            cwd: Some(std::path::PathBuf::from("/")),
            size: GridSize::new(40, 10),
            ..SessionConfig::default()
        };
        let session = Session::spawn(config, Arc::new(|| {})).unwrap();
        assert!(session.render.lock().view.is_none());

        let mut frame = Frame::default();
        let _ = session.fill_frame(&mut frame).unwrap();
        assert!(session.render.lock().view.is_some());

        session.trim_render_state();
        assert!(session.render.lock().view.is_none());
        assert!(session.render.lock().theme_dirty);
        assert_eq!(session.render.lock().background_sent, None);

        // Recreates lazily on next frame.
        let _ = session.fill_frame(&mut frame).unwrap();
        assert!(session.render.lock().view.is_some());
        session.compress_scrollback_now();
    }
}
