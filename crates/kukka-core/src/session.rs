//! A terminal session: a child process on a PTY, its terminal state, and the threads that
//! connect them.
//!
//! Threads per session: a reader (blocking `read` on the PTY, then a short lock to parse),
//! a writer (drains a channel so the UI never blocks on a full PTY), and a waiter (reports
//! the child's exit). The UI thread only takes the terminal lock briefly: to encode input
//! and to capture render state in [`Session::fill_frame`].

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use kukka_frame::Frame;
use kukka_pty::{Child, ExitStatus, PtyMaster, PtyReader, PtySize, PtyWriter};
use kukka_vt::{
    CellPoint, ClipboardTarget, CursorStyle, GridSize, KeyAction, KeyCode, KeyEvent, Mods,
    MouseAction, MouseButton, MouseEvent, OptionAsAlt, Progress, RenderView, Scroll, SearchQuery,
    SearchStatus, SemanticMark, Vt, VtEvent,
};
use parking_lot::{Condvar, Mutex, RwLock};

use crate::frame::{self, FrameInputs};
use crate::theme::Theme;

/// Called from a session thread when there is something new to render or poll. Fired at
/// most once until the frontend calls [`Session::fill_frame`] or [`Session::poll_events`],
/// and never after the session is dropped. Must not block; typically it schedules a
/// redraw on the UI thread.
pub type Wakeup = Arc<dyn Fn() + Send + Sync>;

/// Rendering stays paused for synchronized output (DECSET 2026) at most this long.
const RENDER_HOLD_TIMEOUT: Duration = Duration::from_secs(1);
const READ_BUFFER: usize = 64 * 1024;
const WHEEL_LINES: isize = 3;
/// How long the exit report waits for the child's remaining output.
const EXIT_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub struct SessionConfig {
    /// Program and arguments; empty runs the user's default shell as a login shell.
    pub command: Vec<String>,
    /// Defaults to the home directory.
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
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
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            cwd: None,
            env: Vec::new(),
            size: GridSize::new(80, 24),
            theme: Theme::default(),
            scrollback_bytes: Some(64 << 20),
            cursor_style: CursorStyle::Block,
            cursor_blink: false,
            option_as_alt: OptionAsAlt::None,
            double_click: Duration::from_millis(500),
            grapheme_clustering: true,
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
    /// Shell-integration mark (OSC 133): prompt start, command start/executed/finished.
    Semantic(SemanticMark),
    /// OSC 1337 `Key=Value` (iTerm2 extensions) not handled by the core yet.
    ITerm2 {
        key: String,
        value: Option<String>,
    },
    /// The child process exited. The terminal stays readable.
    ChildExited(ExitStatus),
}

/// A working directory as a terminal reports it: possibly on another host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cwd {
    pub path: PathBuf,
    /// Set when the URL names a host (which may be this machine).
    pub host: Option<String>,
}

impl Cwd {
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
            VtEvent::ITerm2 { key, value } => Self::ITerm2 { key, value },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PasteOutcome {
    Pasted,
    /// The text could run commands; ask the user, then call [`Session::paste_unchecked`].
    NeedsConfirmation,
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
    Vt(#[from] kukka_vt::Error),
    #[error("unknown action `{0}`")]
    UnknownAction(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// State shared with the session threads.
struct Shared {
    vt: Mutex<Vt>,
    events: Mutex<Vec<Event>>,
    /// `None` once the session is dropped; the lock makes drop wait for running calls.
    wakeup: RwLock<Option<Wakeup>>,
    wakeup_pending: AtomicBool,
    /// Something visible changed since the last `fill_frame`.
    render_dirty: AtomicBool,
    /// When the current render hold began.
    hold_since: Mutex<Option<Instant>>,
    /// Set when the reader hit end of file: everything the child wrote has been parsed.
    reader_done: Mutex<bool>,
    reader_done_cv: Condvar,
}

impl Shared {
    fn new(vt: Vt, wakeup: Option<Wakeup>) -> Self {
        Self {
            vt: Mutex::new(vt),
            events: Mutex::new(Vec::new()),
            wakeup: RwLock::new(wakeup),
            wakeup_pending: AtomicBool::new(false),
            render_dirty: AtomicBool::new(true),
            hold_since: Mutex::new(None),
            reader_done: Mutex::new(false),
            reader_done_cv: Condvar::new(),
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

    fn notify(&self) {
        if !self.wakeup_pending.swap(true, Ordering::AcqRel)
            && let Some(wakeup) = &*self.wakeup.read()
        {
            wakeup();
        }
    }

    /// Something visible changed: render again and tell the frontend.
    fn mark_dirty(&self) {
        self.render_dirty.store(true, Ordering::Release);
        self.notify();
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
        let mut since = self.hold_since.lock();
        match (held, *since) {
            (false, _) => {
                *since = None;
                true
            }
            (true, None) => {
                *since = Some(Instant::now());
                false
            }
            (true, Some(start)) => start.elapsed() >= RENDER_HOLD_TIMEOUT,
        }
    }

    fn hold_active(&self) -> bool {
        self.hold_since
            .lock()
            .is_some_and(|start| start.elapsed() < RENDER_HOLD_TIMEOUT)
    }
}

/// What `fill_frame` needs. Locked only while rendering or changing the theme, so a render
/// thread never waits for input handling.
struct RenderSide {
    view: RenderView,
    theme: Theme,
    theme_dirty: bool,
}

/// Pointer and focus state, touched by input calls.
struct InputSide {
    focused: bool,
    blink_on: bool,
    /// Left button held for a selection gesture.
    selecting: bool,
    buttons_down: u8,
    /// Last pointer position, where precise scrolling reports its wheel events.
    pointer: (f32, f32),
    /// Fraction of a line left over from precise scrolling.
    scroll_remainder: f64,
}

/// A running terminal session. All methods take `&self`; it is `Send + Sync`, so it can be
/// shared (`Arc<Session>`) between the UI thread and a render thread.
pub struct Session {
    shared: Arc<Shared>,
    render: Mutex<RenderSide>,
    pointer: Mutex<InputSide>,
    cursor_blinking: AtomicBool,
    input: Sender<Vec<u8>>,
    master: PtyMaster,
    child: Arc<Child>,
    epoch: Instant,
    double_click: Duration,
}

impl Session {
    /// Start `config.command` (or the login shell) on a new PTY.
    pub fn spawn(config: SessionConfig, wakeup: Wakeup) -> Result<Self> {
        let size = GridSize {
            cols: config.size.cols.max(1),
            rows: config.size.rows.max(1),
            ..config.size
        };
        let mut vt = Vt::new(size.cols, size.rows)?;
        vt.resize(size)?;
        vt.set_colors(&config.theme.term_colors())?;
        vt.set_color_scheme(config.theme.color_scheme());
        vt.set_scrollback_limit(config.scrollback_bytes)?;
        vt.set_cursor_defaults(config.cursor_style, config.cursor_blink)?;
        vt.set_option_as_alt(config.option_as_alt);
        vt.set_grapheme_clustering(config.grapheme_clustering)?;
        // ConPTY keeps its own screen buffer without scrollback.
        vt.set_resize_pulls_scrollback(!cfg!(windows))?;

        let mut command = match config.command.split_first() {
            Some((program, args)) => kukka_pty::Command::new(program).args(args),
            None => kukka_pty::Command::default_shell(),
        };
        if let Some(cwd) = &config.cwd {
            command = command.cwd(cwd);
        }
        for (key, value) in &config.env {
            command = command.env(key, value);
        }
        let pty = kukka_pty::spawn(&command, pty_size(size))?;

        let shared = Arc::new(Shared::new(vt, Some(wakeup)));
        let (input, input_rx) = mpsc::channel::<Vec<u8>>();
        let child = Arc::new(pty.child);
        spawn_thread("kukka-pty-reader", {
            let shared = shared.clone();
            let replies = input.clone();
            move || {
                read_loop(pty.reader, &shared, &replies);
                shared.finish_reading();
            }
        })?;
        spawn_thread("kukka-pty-writer", move || {
            write_loop(pty.writer, &input_rx)
        })?;
        spawn_thread("kukka-child-wait", {
            let shared = shared.clone();
            let child = child.clone();
            move || {
                if let Ok(status) = child.wait() {
                    // Report the exit after the child's last output, so its final title,
                    // notifications and text arrive first.
                    shared.wait_reader_done(EXIT_DRAIN_TIMEOUT);
                    shared.push_events([Event::ChildExited(status)]);
                }
            }
        })?;

        Ok(Self {
            render: Mutex::new(RenderSide {
                view: RenderView::new()?,
                theme: config.theme,
                theme_dirty: true,
            }),
            pointer: Mutex::new(InputSide {
                focused: true,
                blink_on: true,
                selecting: false,
                buttons_down: 0,
                pointer: (0.0, 0.0),
                scroll_remainder: 0.0,
            }),
            cursor_blinking: AtomicBool::new(false),
            shared,
            input,
            master: pty.master,
            child,
            epoch: Instant::now(),
            double_click: config.double_click,
        })
    }

    /// Send raw bytes to the child.
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let _ = self.input.send(bytes.to_vec());
        }
    }

    /// Encode and send a key event (when no keybinding claimed it). Returns whether
    /// anything was sent. Typing scrolls the viewport back to the bottom.
    pub fn key(&self, event: &KeyEvent) -> Result<bool> {
        let mut bytes = Vec::new();
        {
            let mut vt = self.shared.vt.lock();
            vt.encode_key(event, &mut bytes)?;
            if !bytes.is_empty() && event.action != KeyAction::Release {
                vt.scroll(Scroll::Bottom);
            }
        }
        if bytes.is_empty() {
            return Ok(false);
        }
        let _ = self.input.send(bytes);
        self.shared.mark_dirty();
        Ok(true)
    }

    /// Paste text: bracketed if the program asked for it, newlines as carriage returns
    /// otherwise, unsafe control bytes stripped. Text that could run commands is not sent.
    pub fn paste(&self, text: &str) -> Result<PasteOutcome> {
        self.paste_inner(text, false)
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
                Err(kukka_vt::Error::UnsafePaste) => return Ok(PasteOutcome::NeedsConfirmation),
                Err(err) => return Err(err.into()),
            }
            vt.scroll(Scroll::Bottom);
            vt.take_replies()
        };
        self.write(&bytes);
        self.shared.mark_dirty();
        Ok(PasteOutcome::Pasted)
    }

    /// Route a mouse event: to the program if it enabled mouse reporting (Shift overrides),
    /// otherwise to selection (left button) and scrollback (wheel).
    pub fn mouse(&self, event: &MouseEvent) -> Result<MouseOutcome> {
        let mut input = self.pointer.lock();
        input.pointer = (event.x, event.y);
        if let Some(bit) = event.button.and_then(button_bit) {
            match event.action {
                MouseAction::Press => input.buttons_down |= bit,
                MouseAction::Release => input.buttons_down &= !bit,
                MouseAction::Motion => {}
            }
        }
        let mut vt = self.shared.vt.lock();
        let outcome = if vt.mouse_tracking() && !event.mods.contains(Mods::SHIFT) {
            let mut bytes = Vec::new();
            vt.encode_mouse(event, input.buttons_down != 0, &mut bytes)?;
            self.write(&bytes);
            MouseOutcome::Reported
        } else {
            self.local_mouse(&mut vt, &mut input, event)?
        };
        drop(vt);
        drop(input);
        if matches!(outcome, MouseOutcome::Selection | MouseOutcome::Scrolled) {
            self.shared.mark_dirty();
        }
        Ok(outcome)
    }

    /// Scroll by `lines` (negative scrolls up into history), fractions allowed for precise
    /// trackpad scrolling; they accumulate until a whole line is reached. Routed like wheel
    /// events: wheel reports at the last pointer position when the program enabled mouse
    /// reporting, arrow keys on the alternate screen with DECSET 1007, otherwise the
    /// viewport scrolls.
    pub fn scroll_lines(&self, lines: f64) -> Result<MouseOutcome> {
        if !lines.is_finite() {
            return Ok(MouseOutcome::Ignored);
        }
        let mut input = self.pointer.lock();
        let total = input.scroll_remainder + lines;
        let whole = total.trunc();
        input.scroll_remainder = total - whole;
        // Far more lines than any screen; also keeps the cast exact.
        let whole = whole.clamp(-1e6, 1e6) as isize;
        if whole == 0 {
            return Ok(MouseOutcome::Ignored);
        }
        let mut vt = self.shared.vt.lock();
        let outcome = if vt.mouse_tracking() {
            let (x, y) = input.pointer;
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
            MouseOutcome::Reported
        } else {
            self.wheel(&mut vt, whole)?
        };
        drop(vt);
        drop(input);
        if outcome == MouseOutcome::Scrolled {
            self.shared.mark_dirty();
        }
        Ok(outcome)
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
                vt.selection_press(at, pos, self.epoch.elapsed(), self.double_click)?;
                input.selecting = true;
                MouseOutcome::Selection
            }
            (MouseAction::Motion, _) if input.selecting => {
                vt.selection_drag(at, pos, event.mods.contains(Mods::ALT))?;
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
        let mut bytes = Vec::new();
        self.shared.vt.lock().encode_focus(focused, &mut bytes);
        self.write(&bytes);
        self.shared.mark_dirty();
    }

    /// Blink phase for a blinking cursor; the frontend drives it with a timer while
    /// [`Session::cursor_blinking`] is true.
    pub fn set_cursor_blink_on(&self, on: bool) {
        self.pointer.lock().blink_on = on;
        self.shared.render_dirty.store(true, Ordering::Release);
    }

    /// The cursor currently blinks (as of the last frame).
    pub fn cursor_blinking(&self) -> bool {
        self.cursor_blinking.load(Ordering::Acquire)
    }

    /// Resize the grid (the primary screen reflows) and the PTY.
    pub fn resize(&self, size: GridSize) -> Result<()> {
        let size = GridSize {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            ..size
        };
        self.shared.vt.lock().resize(size)?;
        self.master.resize(pty_size(size))?;
        self.shared.mark_dirty();
        Ok(())
    }

    pub fn size(&self) -> GridSize {
        self.shared.vt.lock().size()
    }

    pub fn scroll(&self, scroll: Scroll) {
        self.shared.vt.lock().scroll(scroll);
        self.shared.mark_dirty();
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

    /// Drop the scrollback; at a shell prompt also clear the screen and have the shell
    /// redraw its prompt.
    pub fn clear_scrollback(&self) {
        if self.shared.vt.lock().clear_scrollback() {
            self.write(b"\x0c");
        }
        self.shared.mark_dirty();
    }

    /// Full terminal reset (RIS): modes, colours, screen and scrollback.
    pub fn reset(&self) {
        self.shared.vt.lock().reset();
        self.shared.mark_dirty();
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

    pub fn has_selection(&self) -> bool {
        self.shared.vt.lock().has_selection()
    }

    /// The selection as text to copy (soft wraps joined, trailing spaces trimmed).
    pub fn selected_text(&self) -> Option<String> {
        self.shared.vt.lock().selection_text()
    }

    /// Search screen and scrollback for literal text (smart case); empty clears.
    pub fn search(&self, needle: &str) -> Result<SearchStatus> {
        self.search_query(&SearchQuery::literal(needle))
    }

    /// Search screen and scrollback: literal or regex, smart or fixed case; all matches are
    /// highlighted and later output is searched as it arrives. An empty pattern clears the
    /// search; an invalid regex is an error.
    pub fn search_query(&self, query: &SearchQuery) -> Result<SearchStatus> {
        let status = self.shared.vt.lock().search(query)?;
        self.shared.mark_dirty();
        Ok(status)
    }

    /// Select the next older (or newer) match and scroll to it.
    pub fn search_next(&self, older: bool) -> Result<SearchStatus> {
        let status = self.shared.vt.lock().search_select(older);
        self.shared.mark_dirty();
        Ok(status)
    }

    pub fn search_active(&self) -> bool {
        self.shared.vt.lock().search_active()
    }

    /// Catch the search up with new output.
    pub fn search_status(&self) -> Result<SearchStatus> {
        Ok(self.shared.vt.lock().search_progress())
    }

    /// The OSC 8 link under a surface position.
    pub fn hyperlink_at(&self, x: f32, y: f32) -> Option<String> {
        let vt = self.shared.vt.lock();
        vt.hyperlink_at(cell_at(vt.size(), x, y))
    }

    pub fn title(&self) -> String {
        self.shared.vt.lock().title()
    }

    pub fn cwd(&self) -> Option<Cwd> {
        Cwd::parse(&self.shared.vt.lock().pwd())
    }

    pub fn child_pid(&self) -> u32 {
        self.child.pid()
    }

    pub fn exit_status(&self) -> Option<ExitStatus> {
        self.child.exit_status()
    }

    /// Hang up the child, as when its window is closed. Dropping the session does this too.
    pub fn hangup(&self) {
        let _ = self.child.hangup();
    }

    /// Hang up and stop notifying, even while other `Arc`s (a render thread) still hold the
    /// session; they can keep drawing its last frame.
    pub fn close(&self) {
        // No wakeups once this returns: the frontend may free what the callback refers to.
        *self.shared.wakeup.write() = None;
        self.hangup();
    }

    /// Something visible changed since the last [`Session::fill_frame`]. A render thread can
    /// poll this every display refresh instead of waiting for the wakeup.
    pub fn needs_render(&self) -> bool {
        self.shared.render_dirty.load(Ordering::Acquire)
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
        self.shared.wakeup_pending.store(false, Ordering::Release);
        self.shared.render_dirty.store(false, Ordering::Release);
        let (focused, cursor_blink_on) = {
            let input = self.pointer.lock();
            (input.focused, input.blink_on)
        };
        let mut side = self.render.lock();
        let side = &mut *side;
        let pending = {
            let mut vt = self.shared.vt.lock();
            if vt.render_held() && self.shared.hold_active() {
                // Try again next refresh; the hold times out.
                self.shared.render_dirty.store(true, Ordering::Release);
                return Ok(false);
            }
            vt.begin_render(&mut side.view)?
        };
        let mut render = pending.finish()?;
        let changed = frame::fill(
            frame,
            &mut render,
            &side.theme,
            FrameInputs {
                focused,
                cursor_blink_on,
                force_full: side.theme_dirty,
            },
        )?;
        self.cursor_blinking
            .store(render.cursor().blinking, Ordering::Release);
        side.theme_dirty = false;
        Ok(changed)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

fn spawn_thread(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(drop)
}

fn read_loop(mut reader: PtyReader, shared: &Shared, replies: &Sender<Vec<u8>>) {
    let mut buf = vec![0u8; READ_BUFFER];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let (reply, events, held) = {
            let mut vt = shared.vt.lock();
            vt.feed(&buf[..n]);
            (vt.take_replies(), vt.take_events(), vt.render_held())
        };
        if !reply.is_empty() {
            let _ = replies.send(reply);
        }
        shared.push_events(events.into_iter().filter_map(Event::from_vt));
        if shared.update_hold(held) {
            shared.mark_dirty();
        }
    }
}

fn write_loop(mut writer: PtyWriter, input: &mpsc::Receiver<Vec<u8>>) {
    for bytes in input {
        if writer.write_all(&bytes).is_err() {
            break;
        }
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
    fn render_hold_times_out() {
        let shared = Shared::new(Vt::new(10, 2).unwrap(), None);
        assert!(!shared.update_hold(true), "a new hold defers rendering");
        assert!(shared.hold_active());
        *shared.hold_since.lock() = Some(Instant::now() - RENDER_HOLD_TIMEOUT);
        assert!(shared.update_hold(true), "an expired hold renders anyway");
        assert!(!shared.hold_active());
        assert!(shared.update_hold(false));
        assert!(!shared.hold_active());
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
}
