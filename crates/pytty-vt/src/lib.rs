//! The terminal emulation engine behind pytty's own API.
//!
//! Wraps libghostty-vt (Ghostty pinned in `third_party/libghostty-vt-sys`). Nothing else in
//! pytty touches the engine, and no engine type appears in this API, so the engine can be
//! replaced by reimplementing this crate.
//!
//! A [`Vt`] is the terminal state: feed it the child's output, then drain the bytes it
//! wants to send back ([`Vt::take_replies`]) and the side effects it observed
//! ([`Vt::take_events`]). Rendering goes through a [`RenderView`] in two phases so the
//! caller only needs exclusive access to the `Vt` for the first one; see
//! [`Vt::begin_render`].
//!
//! `Vt` is `Send` but not `Sync`: keep it behind a mutex to share it between the reader
//! thread and the UI thread.

mod accessibility;
mod copy_mode;
mod event;
mod images;
mod input;
mod keycode;
mod line_times;
mod modes;
mod osc;
mod render;
mod row_tracker;
mod search;
mod status;
mod text;
mod triggers;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::selection::gesture::{
    Autoscroll, AutoscrollTickEvent, DragEvent, Gesture, PressEvent, ReleaseEvent,
};
use libghostty_vt::selection::{FormatOptions, Selection};
use libghostty_vt::terminal::{
    ClipboardLocation, ClipboardMime, ColorScheme as GhosttyColorScheme, CompressionActivity,
    CompressionMode, CompressionResult, ConformanceLevel, DeviceAttributeFeature, DeviceAttributes,
    DeviceType, Mode, Point, PointCoordinate, PointSpace, PrimaryDeviceAttributes, ProgressState,
    ScrollViewport, SecondaryDeviceAttributes, SizeReportSize, TertiaryDeviceAttributes,
};
use libghostty_vt::{Terminal, focus, key, mouse, paste, style};

pub use accessibility::AccessibilityText;
pub use copy_mode::{CopyModeKey, is_copy_mode_command};
pub use event::{ClipboardTarget, Progress, SemanticMark, VtEvent};
pub use images::{DEFAULT_IMAGE_MEMORY, InlineImage, PreparedImage, decode_picture};
pub use input::{KeyAction, KeyEvent, Mods, MouseAction, MouseButton, MouseEvent, OptionAsAlt};
pub use keycode::KeyCode;
pub use modes::Modes;
pub use pytty_frame::Rgb;
pub use render::{
    CellFlags, CursorState, Dirty, FrameImages, Highlight, PendingRender, RenderFrame, RenderView,
    RowPrompt, RowView, TriggerHighlight, VtCell, VtColor,
};
pub use search::{MatchPreview, SearchCase, SearchCover, SearchQuery, SearchStatus};
pub use status::{BlockedKind, ProgramState, ProgramStatusReport, SessionStatusReport};
pub use text::{LineText, ScreenPoint};
pub use triggers::ScreenLine;

use images::{Geometry, InlineImages, Prepared};
use osc::{OscSniffer, Sniffed};

pub type Result<T> = std::result::Result<T, Error>;

/// An error of the engine. Opaque: only its text is part of this API.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct EngineError(libghostty_vt::Error);

impl From<libghostty_vt::Error> for Error {
    fn from(err: libghostty_vt::Error) -> Self {
        Self::Engine(EngineError(err))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("terminal engine error: {0}")]
    Engine(EngineError),
    /// The pasted text could run commands (a newline outside bracketed paste, or the
    /// bracketed-paste terminator). Confirm with the user, then paste with `allow_unsafe`.
    #[error("paste could run commands and needs confirmation")]
    UnsafePaste,
    /// A search pattern that is not a valid regular expression.
    #[error("invalid search pattern: {0}")]
    InvalidPattern(String),
}

/// Grid size plus the pixel geometry of the surface it is drawn on. Pixel values may be
/// zero before the frontend knows its font metrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u32,
    pub cell_height: u32,
    /// Space between the surface edge and the grid, on each side.
    pub padding_x: u32,
    pub padding_y: u32,
}

impl GridSize {
    pub const fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            cell_width: 0,
            cell_height: 0,
            padding_x: 0,
            padding_y: 0,
        }
    }

    pub fn surface_width(&self) -> u32 {
        u32::from(self.cols) * self.cell_width + 2 * self.padding_x
    }

    /// The surface's height in pixels: the rows and the padding above and below them.
    pub fn surface_height(&self) -> u32 {
        u32::from(self.rows) * self.cell_height + 2 * self.padding_y
    }
}

/// The colours the terminal starts from. Programs may override them (OSC 4/10/11/12);
/// [`RenderFrame::colors`] reports the effective ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermColors {
    pub foreground: Rgb,
    pub background: Rgb,
    /// `None` uses the cell colours under the cursor.
    pub cursor: Option<Rgb>,
    pub palette: [Rgb; 256],
}

impl Default for TermColors {
    fn default() -> Self {
        let palette = default_palette();
        Self {
            foreground: palette[7],
            background: palette[0],
            cursor: None,
            palette,
        }
    }
}

/// Ghostty's default 256-colour palette: base16 defaults, the xterm 6x6x6 cube and the
/// grey ramp.
pub fn default_palette() -> [Rgb; 256] {
    style::Palette::default().0.map(from_rgb)
}

/// Parse a colour as Ghostty does: `#rgb`, `#rrggbb`, `rgb:r/g/b` or an X11 name.
/// The answer to an OSC 52 clipboard read ([`VtEvent::ClipboardRead`]): `text` for the
/// clipboard the program asked about, to write to the PTY.
pub fn clipboard_reply(target: ClipboardTarget, text: &str) -> Vec<u8> {
    use base64::Engine;
    let selection = match target {
        ClipboardTarget::Standard => 'c',
        ClipboardTarget::Primary => 'p',
    };
    let data = base64::engine::general_purpose::STANDARD.encode(text);
    format!("\x1b]52;{selection};{data}\x1b\\").into_bytes()
}

pub fn parse_color(text: &str) -> Option<Rgb> {
    style::RgbColor::parse(text).ok().map(from_rgb)
}

fn from_rgb(c: style::RgbColor) -> Rgb {
    Rgb::new(c.r, c.g, c.b)
}

fn to_rgb(c: Rgb) -> style::RgbColor {
    style::RgbColor {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

/// Whether the UI is light or dark, reported to programs that ask (`CSI ? 996 n`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorScheme {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorStyle {
    #[default]
    Block,
    Bar,
    Underline,
    BlockHollow,
}

/// A cell position in the viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellPoint {
    pub col: u16,
    pub row: u16,
}

/// Viewport scrolling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scroll {
    /// Lines; negative scrolls up into history.
    Lines(isize),
    /// Pages of the current height; negative scrolls up.
    Pages(isize),
    Top,
    Bottom,
    /// Jump to the `n`th shell prompt above (negative) or below (positive) the top of the
    /// viewport. Needs shell integration (OSC 133).
    Prompt(isize),
}

/// Where the viewport is within the scrollback, in rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Scrollbar {
    pub total: u64,
    pub offset: u64,
    pub visible: u64,
}

/// Mouse pointer shape requested by the program (OSC 22), as W3C cursor names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseShape {
    #[default]
    Text,
    Default,
    Pointer,
    Crosshair,
    Wait,
    Progress,
    Help,
    NotAllowed,
    Grab,
    Grabbing,
    Move,
    ColResize,
    RowResize,
    /// A shape pytty maps to the platform default.
    Other,
}

/// State shared with the engine's callbacks. All clones of the `Rc` live inside the `Vt`.
#[derive(Default)]
struct Effects {
    // A following OSC 1337 CurrentDir can update the path without naming a host.
    pwd_host: Option<String>,
    replies: Vec<u8>,
    events: Vec<VtEvent>,
    render_held: bool,
    color_scheme: ColorScheme,
    /// Sixel images are shown, so DA1 says so.
    sixel: bool,
}

/// Lightweight resource counters for a [`Vt`] (for runtime diagnostics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtStats {
    pub scrollback_rows: u64,
    pub total_rows: u64,
    pub line_times_runs: usize,
    pub prompt_marks: usize,
    pub trigger_highlights: usize,
    pub alt_screen: bool,
}

/// An OSC 133 prompt, tracked as the content scrolls.
struct PromptMark {
    /// Primary screen: virtual row index (`primary_rows.base() + screen_row`).
    /// Alternate screen: active row `y`.
    row: u64,
    exit_code: Option<i32>,
}

/// Where a [`LastCommand`]'s output lives.
enum LastCommandOutput {
    /// An OSC 133 `C` command whose output bounds are tracked by the engine.
    Semantic(TrackedGridRef),
    /// A direct program without OSC 133 marks: output between `start` (or screen top if
    /// evicted) and `end`, recorded before any `[pytty]` exit notice.
    Range {
        start: Option<TrackedGridRef>,
        end: Option<TrackedGridRef>,
    },
    /// Command and output text carried over when a replacement shell started in the pane.
    Carried(String),
}

/// The last command executed in this terminal (OSC 133 or a direct pane program), so its
/// command line and output can be copied together.
struct LastCommand {
    /// The prompt and command line as shown when execution started (OSC 133 `A`..`C`),
    /// without any right prompt, or the displayed command name for a direct program.
    header: Option<String>,
    /// The command's output (or carried command+output text).
    output: LastCommandOutput,
    /// Which screen the command ran on; tracked refs belong to that screen.
    alt_screen: bool,
}

/// Back to defaults for a new program, contents kept: soft reset (DECSTR), mouse reporting
/// and focus events off, no bracketed paste or synchronized output, normal cursor keys and
/// keypad, kitty keyboard flags cleared.
const FRESH_START: &[u8] = b"\x1b[!p\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l\x1b[?2004l\x1b[?2026l\x1b[?1l\x1b>\x1b[=0;1u";

/// Prompt marks kept per terminal; the oldest are dropped first.
const MAX_PROMPT_MARKS: usize = 10_000;

/// Why [`Vt::feed_until`] returned before using all of its output.
#[derive(Debug)]
pub enum Stop {
    /// An iTerm2 file or sixel image: decode it with [`InlineImage::prepare`] (no `Vt`
    /// needed, so without the lock) and give the result to [`Vt::place_image`], then feed
    /// the rest.
    Image(InlineImage),
    /// The program started tmux control mode (`tmux -CC`, `DCS 1000 p`): what follows is
    /// tmux's control protocol, not terminal output, until the ST that ends it (feed that
    /// ST and everything after it to the terminal again).
    TmuxControl,
}

/// The terminal state machine. See the [crate docs](crate).
pub struct Vt {
    effects: Rc<RefCell<Effects>>,
    osc: OscSniffer,
    size: GridSize,
    option_as_alt: OptionAsAlt,
    key_encoder: key::Encoder<'static>,
    key_event: key::Event<'static>,
    mouse_encoder: mouse::Encoder<'static>,
    mouse_event: mouse::Event<'static>,
    gesture: Gesture<'static>,
    press: PressEvent<'static>,
    drag: DragEvent<'static>,
    autoscroll_tick: AutoscrollTickEvent<'static>,
    release: ReleaseEvent<'static>,
    search: Option<search::SearchState>,
    /// The search status last handed out by `take_search_update`.
    search_reported: SearchStatus,
    /// The find panel over the pane ([`Vt::set_search_cover`]).
    search_cover: Option<SearchCover>,
    /// The engine's compression activity when a compression pass last finished.
    compressed_at: Option<CompressionActivity>,
    /// The generation and viewport top `content_counter` was counted for.
    content_seen: (u64, u64),
    content_counter: u64,
    /// Bumped whenever the screen contents may have changed, so searches know to catch up.
    generation: u64,
    primary_marks: VecDeque<PromptMark>,
    alt_marks: Vec<PromptMark>,
    /// Last primary-screen floor seen by `sync_primary_rows`.
    last_base: u64,
    /// Where the current program started writing on the primary screen (for non-OSC-133
    /// direct commands).
    program_start: Option<TrackedGridRef>,
    /// Where the current prompt starts (OSC 133 `A`).
    prompt_start: Option<TrackedGridRef>,
    /// Where the user started typing the current command (OSC 133 `B`).
    command_start: Option<TrackedGridRef>,
    /// Where the last command's output starts (OSC 133 `C`).
    last_output: Option<TrackedGridRef>,
    /// The last executed command's header and output start (OSC 133).
    last_command: Option<LastCommand>,
    /// Where the current prompt's right prompt starts (OSC 133 `P;k=r`).
    right_prompt: Option<TrackedGridRef>,
    /// Keyboard selection ([`Vt::enter_copy_mode`]).
    copy_mode: Option<copy_mode::CopyMode>,
    /// Tracks primary-screen virtual row indices with a single anchor pin.
    primary_rows: row_tracker::RowTracker,
    /// When rows were last written ([`Vt::row_times`]).
    line_times: line_times::LineTimes,
    images: InlineImages,
    /// Output lines handed to triggers, and the highlights they left.
    triggers: triggers::TriggerState,
    // Declared last so it is dropped after everything that refers into it.
    term: Terminal<'static, 'static>,
}

// SAFETY: libghostty-vt keeps no thread-local state (its C header documents using a
// terminal from several threads under the embedder's own lock), and every engine handle
// here, including the `Rc` clones captured by callbacks, is owned by this `Vt` and only
// reachable through `&mut self` or `&self`. Moving the whole `Vt` to another thread moves
// all of them together. `Vt` is not `Sync`.
unsafe impl Send for Vt {}

impl Vt {
    pub fn new(cols: u16, rows: u16) -> Result<Self> {
        let mut vt = Self::with_terminal(Terminal::new(cols.max(1), rows.max(1))?)?;
        vt.program_start = vt.track_cursor();
        Ok(vt)
    }

    /// A terminal restored from a [`Vt::snapshot`]: screen and scrollback as they were,
    /// ready for a new program. The modes a program set are back to their defaults (it
    /// left the alternate screen, reports no mouse, takes plain keys) and the cursor starts
    /// a fresh line. The restored rows have no [`Vt::row_times`]: the snapshot does not keep
    /// them. Snapshots from another engine version may not decode; start without
    /// the contents then. For the program that made the snapshot, see [`Vt::resume`].
    pub fn restore(snapshot: &[u8]) -> Result<Self> {
        let term = libghostty_vt::snapshot::Decoder::new_buf(snapshot)?.decode()?;
        let mut vt = Self::with_terminal(term)?;
        // Not unconditionally: on the primary screen 1049 would restore a saved cursor.
        if vt.alt_screen() {
            vt.term.vt_write(b"\x1b[?1049l");
        }
        vt.term.vt_write(FRESH_START);
        if vt.term.cursor_x().unwrap_or(0) > 0 {
            vt.term.vt_write(b"\r\n");
        }
        vt.start_line_times_at_cursor();
        vt.program_start = vt.track_cursor();
        Ok(vt)
    }

    /// A terminal restored from a [`Vt::snapshot`] for the program that made it and still
    /// runs: the screen it is on, the cursor and the modes it set stay, as the program
    /// continues where it was and does not set them again. The restored rows have no
    /// [`Vt::row_times`]. Snapshots from another engine version may not decode.
    pub fn resume(snapshot: &[u8]) -> Result<Self> {
        let term = libghostty_vt::snapshot::Decoder::new_buf(snapshot)?.decode()?;
        let mut vt = Self::with_terminal(term)?;
        if vt.alt_screen() {
            vt.line_times.start_at_next_record();
        } else {
            vt.start_line_times_at_cursor();
        }
        Ok(vt)
    }

    /// Compress the scrollback, one bounded step: the engine's storage only, contents and
    /// the byte budget stay. For when the terminal is idle. Returns whether more work
    /// remains; once a pass finished, nothing more is done until the terminal changes.
    pub fn compress_scrollback(&mut self) -> bool {
        let activity = self.term.compression_activity().ok();
        if activity.is_some() && activity == self.compressed_at {
            return false;
        }
        match self.term.compress(CompressionMode::Incremental) {
            Ok(CompressionResult::Pending) => true,
            // Done, unsupported on this platform or failed: not again before a change.
            _ => {
                self.compressed_at = self.term.compression_activity().ok();
                false
            }
        }
    }

    /// The whole terminal (screen, scrollback, modes) as an engine snapshot, for
    /// [`Vt::restore`] or [`Vt::resume`] after a restart.
    pub fn snapshot(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.term.encode_snapshot(&mut out)?;
        Ok(out)
    }

    fn with_terminal(mut term: Terminal<'static, 'static>) -> Result<Self> {
        let (cols, rows) = (term.cols()?, term.rows()?);
        let effects = Rc::new(RefCell::new(Effects::default()));
        install_effects(&mut term, &effects)?;
        term.set_terminfo_name("xterm-256color")?;
        let mut vt = Self {
            effects,
            osc: OscSniffer::default(),
            size: GridSize::new(cols, rows),
            option_as_alt: OptionAsAlt::None,
            key_encoder: key::Encoder::new()?,
            key_event: key::Event::new()?,
            mouse_encoder: mouse::Encoder::new()?,
            mouse_event: mouse::Event::new()?,
            gesture: Gesture::new()?,
            press: PressEvent::new()?,
            drag: DragEvent::new()?,
            autoscroll_tick: AutoscrollTickEvent::new()?,
            release: ReleaseEvent::new()?,
            search: None,
            search_reported: SearchStatus::default(),
            search_cover: None,
            compressed_at: None,
            content_seen: (u64::MAX, 0),
            content_counter: 0,
            generation: 0,
            primary_marks: VecDeque::new(),
            alt_marks: Vec::new(),
            last_base: 0,
            program_start: None,
            prompt_start: None,
            command_start: None,
            last_output: None,
            last_command: None,
            right_prompt: None,
            copy_mode: None,
            primary_rows: row_tracker::RowTracker::default(),
            line_times: line_times::LineTimes::default(),
            images: InlineImages::new(0),
            triggers: triggers::TriggerState::default(),
            term,
        };
        vt.set_image_memory(DEFAULT_IMAGE_MEMORY)?;
        Ok(vt)
    }

    /// Memory for inline images (kitty graphics, iTerm2 files, sixel), in bytes per screen
    /// (primary and alternate); the oldest images go when it runs out. 0 turns inline
    /// images off: kitty commands are refused, files and sixel data are ignored and DA1
    /// stops reporting sixel support. [`DEFAULT_IMAGE_MEMORY`] unless set.
    pub fn set_image_memory(&mut self, bytes: u64) -> Result<()> {
        images::configure(&mut self.term, bytes)?;
        self.images.limit = bytes;
        self.osc
            .set_image_limit(usize::try_from(bytes).unwrap_or(usize::MAX));
        self.effects.borrow_mut().sixel = bytes > 0;
        Ok(())
    }

    /// Process output from the child, images included. Decoding a large image takes a
    /// while; to do that without holding the terminal, use [`Vt::feed_until`]. tmux
    /// control mode is not acted on here.
    pub fn feed(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let (used, stop) = self.feed_until(bytes);
            bytes = &bytes[used..];
            if let Some(Stop::Image(image)) = stop {
                self.place_image(image.prepare());
            }
        }
    }

    /// Process output from the child up to the next point that needs the caller (see
    /// [`Stop`]). Returns how many bytes were used and why it stopped early, if it did.
    pub fn feed_until(&mut self, bytes: &[u8]) -> (usize, Option<Stop>) {
        let fed = self.feed_sequences(bytes);
        self.record_line_times();
        fed
    }

    /// Lightweight counters of scrollback and tracked metadata (for diagnostics).
    pub fn stats(&self) -> VtStats {
        let scrollback_rows = self
            .term
            .scrollback_rows()
            .ok()
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
        let total_rows = self
            .term
            .total_rows()
            .ok()
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
        VtStats {
            scrollback_rows,
            total_rows,
            line_times_runs: self.line_times.run_count(),
            prompt_marks: self.primary_marks.len() + self.alt_marks.len(),
            trigger_highlights: self.triggers.highlight_count(),
            alt_screen: self.alt_screen(),
        }
    }

    /// Sync the primary-screen virtual row tracker with any scrollback pruning,
    /// evicting line times and primary prompt marks above the new floor.
    fn sync_primary_rows(&mut self) -> u64 {
        let scrollback = self
            .term
            .scrollback_rows()
            .ok()
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
        match self
            .primary_rows
            .sync_with_scrollback(&mut self.term, scrollback)
        {
            row_tracker::SyncOutcome::EvictedTo(base) => {
                if base > self.last_base {
                    self.line_times.evict_before(base);
                    while self.primary_marks.front().is_some_and(|m| m.row < base) {
                        self.primary_marks.pop_front();
                    }
                    self.last_base = base;
                }
            }
            row_tracker::SyncOutcome::LostAll { base } => {
                self.line_times.clear();
                self.primary_marks.clear();
                self.last_base = base;
            }
        }
        scrollback
    }

    fn start_line_times_at_cursor(&mut self) {
        let scrollback = self.sync_primary_rows();
        let Ok(y) = self.term.cursor_y() else {
            return;
        };
        let vrow = self.primary_rows.to_vrow(scrollback + u64::from(y));
        self.line_times.start_at_row(vrow);
    }

    /// Note when the rows the output went over were written. Not on the alternate screen,
    /// whose contents are a program's display rather than output.
    fn record_line_times(&mut self) {
        if self.alt_screen() {
            return;
        }
        let scrollback = self.sync_primary_rows();
        let Ok(y) = self.term.cursor_y() else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
            });
        self.line_times
            .record(self.primary_rows.base(), scrollback, y, now);
    }

    /// When the viewport's rows were last written, for timestamps (unix seconds): (viewport
    /// row, time) for the rows output went over. None on the alternate screen.
    pub fn row_times(&self) -> Vec<(u16, i64)> {
        if self.alt_screen() {
            return Vec::new();
        }
        self.line_times.visible(
            self.primary_rows.base(),
            self.viewport_top(),
            self.size.rows,
        )
    }

    fn feed_sequences(&mut self, bytes: &[u8]) -> (usize, Option<Stop>) {
        images::install_png_decoder();
        self.touch();
        let mut used = 0;
        while used < bytes.len() {
            // Feed up to the end of each reported sequence before recording it, so events
            // stay in stream order and the terminal state (cursor) matches the sequence.
            let rest = &bytes[used..];
            let (n, found) = self.osc.next(rest);
            self.term.vt_write(&rest[..n]);
            used += n;
            if let Some(reply) = self.osc.take_reply() {
                self.effects.borrow_mut().replies.extend_from_slice(reply);
            }
            match found {
                Some(Sniffed::Event(event)) => {
                    let command_line = self.on_sniffed(&event);
                    let mut effects = self.effects.borrow_mut();
                    effects.events.push(event);
                    effects
                        .events
                        .extend(command_line.map(VtEvent::CommandLine));
                }
                Some(Sniffed::Image(capture)) if self.images.limit > 0 => {
                    let at = Geometry {
                        cell_width: self.size.cell_width,
                        cell_height: self.size.cell_height,
                        cols: self.size.cols,
                        rows: self.size.rows,
                        col: self.term.cursor_x().unwrap_or(0),
                    };
                    let id = self.images.next_id();
                    let image = InlineImage::new(capture, at, id, self.images.limit);
                    return (used, Some(Stop::Image(image)));
                }
                Some(Sniffed::TmuxControl) => return (used, Some(Stop::TmuxControl)),
                Some(Sniffed::GraphicsQuery { item, action }) => {
                    let reply = self.graphics_reply(item, action);
                    self.effects
                        .borrow_mut()
                        .replies
                        .extend_from_slice(reply.as_bytes());
                }
                Some(Sniffed::RightPrompt) => self.right_prompt = self.track_cursor(),
                Some(Sniffed::Image(_)) | None => {}
            }
        }
        (used, None)
    }

    /// The answer to XTSMGRAPHICS: sixel colour registers and geometry (the screen, at
    /// most the largest image stored) while images are on. Nothing can be changed, so
    /// setting and resetting answer what is.
    fn graphics_reply(&self, item: u16, action: u16) -> String {
        let on = self.images.limit > 0;
        let size = self.size;
        let screen = |cells: u16, cell: u32| (u32::from(cells) * cell).min(images::MAX_DIMENSION);
        match (item, action) {
            (1, 1..=4) if on => format!("\x1b[?1;0;{}S", images::SIXEL_REGISTERS),
            (2, 1..=3) if on => format!(
                "\x1b[?2;0;{};{}S",
                screen(size.cols, size.cell_width),
                screen(size.rows, size.cell_height)
            ),
            (2, 4) if on => format!("\x1b[?2;0;{0};{0}S", images::MAX_DIMENSION),
            // Failure, error in the action, error in the item (ReGIS and others).
            (1 | 2, 1..=4) => format!("\x1b[?{item};3;0S"),
            (1 | 2, _) => format!("\x1b[?{item};2;0S"),
            _ => format!("\x1b[?{item};1;0S"),
        }
    }

    /// Put a decoded image at the cursor and move the cursor past it, as its protocol
    /// does. Earlier iTerm2 or sixel images it covers are deleted: in those protocols an
    /// image replaces what was in its cells.
    pub fn place_image(&mut self, image: PreparedImage) {
        match image.0 {
            Prepared::Place {
                id,
                cols,
                rows,
                commands,
            } => {
                if self.images.limit == 0 {
                    return;
                }
                let alt = self.alt_screen();
                self.images
                    .place(&mut self.term, alt, (id, cols, rows), &commands);
                self.touch();
            }
            Prepared::Download { name, data } => {
                let mut effects = self.effects.borrow_mut();
                effects.events.push(VtEvent::Download { name, data });
            }
            Prepared::Nothing => {}
        }
    }

    /// Note that the screen contents may have changed.
    fn touch(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Track what a shell integration mark says; returns the command line when a command
    /// starts.
    fn on_sniffed(&mut self, event: &VtEvent) -> Option<String> {
        match event {
            VtEvent::Semantic(SemanticMark::PromptStart { .. }) => {
                self.right_prompt = None;
                self.prompt_start = self.track_cursor();
                self.add_prompt_mark();
            }
            VtEvent::Semantic(SemanticMark::CommandStart) => {
                self.command_start = self.track_cursor();
            }
            VtEvent::Semantic(SemanticMark::CommandExecuted) => {
                // As the shell reports it, else read off the screen. fish 4 reports it, and
                // draws its right prompt without the mark that would keep it out.
                let reported = self
                    .osc
                    .take_command_line()
                    .map(|line| line.trim().to_owned())
                    .filter(|line| !line.is_empty());
                let command_line = reported.clone().or_else(|| self.command_line());
                let empty_input = self.command_start.is_some() && command_line.is_none();
                let header = if empty_input {
                    None
                } else {
                    self.prompt_and_command(reported.as_deref())
                };
                self.prompt_start = None;
                self.command_start = None;
                self.right_prompt = None;
                let output_start = self.track_cursor();
                self.last_output = output_start;
                if !empty_input && let Some(output_start) = self.track_cursor() {
                    self.last_command = Some(LastCommand {
                        header,
                        output: LastCommandOutput::Semantic(output_start),
                        alt_screen: self.alt_screen(),
                    });
                }
                return command_line;
            }
            VtEvent::Semantic(SemanticMark::CommandFinished { exit_code, .. }) => {
                let last = if self.alt_screen() {
                    self.alt_marks.last_mut()
                } else {
                    self.primary_marks.back_mut()
                };
                if let Some(mark) = last {
                    mark.exit_code = *exit_code;
                }
            }
            VtEvent::FullReset => {
                self.primary_rows.reset();
                self.last_base = 0;
                self.line_times.clear();
                self.primary_marks.clear();
                self.alt_marks.clear();
                self.program_start = self.track_cursor();
                self.prompt_start = None;
                self.command_start = None;
                self.last_output = None;
                self.last_command = None;
                self.right_prompt = None;
            }
            _ => {}
        }
        None
    }

    fn track_cursor(&self) -> Option<TrackedGridRef> {
        let (x, y) = (self.term.cursor_x().ok()?, self.term.cursor_y().ok()?);
        let point = Point::Active(PointCoordinate { x, y: y.into() });
        self.term.track_grid_ref(point).ok()
    }

    /// The cell right before the cursor (on the row above when the cursor is at column 0).
    fn cursor_prev(&self) -> Option<PointCoordinate> {
        let (x, y) = (self.term.cursor_x().ok()?, self.term.cursor_y().ok()?);
        match x.checked_sub(1) {
            Some(x) => Some(PointCoordinate { x, y: y.into() }),
            None => Some(PointCoordinate {
                x: self.size.cols - 1,
                y: u32::from(y.checked_sub(1)?),
            }),
        }
    }

    /// The cell right before the cursor (on the row above when the cursor is at column 0),
    /// stopped before any right prompt on that row after `after`.
    fn command_end(&self, after: &TrackedGridRef) -> Option<PointCoordinate> {
        let mut end = self.cursor_prev()?;
        // A right prompt drawn after the input is not part of the command.
        let active = |r: &TrackedGridRef| r.point(PointSpace::Active).ok().flatten();
        if let Some(right) = self.right_prompt.as_ref().and_then(active) {
            let after_before_right = match active(after) {
                Some(begin) => (begin.y, begin.x) < (right.y, right.x),
                None => after.has_value(),
            };
            if after_before_right && right.y == end.y && right.x <= end.x && right.x > 0 {
                end = PointCoordinate {
                    x: right.x - 1,
                    y: right.y,
                };
            }
        }
        Some(end)
    }

    /// The text from the end of the prompt to the cursor, where the output starts.
    fn command_line(&self) -> Option<String> {
        let start_ref = self.command_start.as_ref()?;
        let start = start_ref.snapshot(&self.term).ok()??;
        let end = self
            .term
            .grid_ref(Point::Active(self.command_end(start_ref)?))
            .ok()?;
        let selection = Selection::new(start, end, false);
        let options = FormatOptions::new()
            .with_unwrap(true)
            .with_trim(true)
            .with_selection(&selection);
        let bytes = self.term.format_selection_alloc(None, options).ok()??;
        let text = String::from_utf8_lossy(&bytes).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// The prompt text before `command_start` (OSC 133 `A`..`B`), keeping trailing spaces on
    /// its last line so appending a reported command line matches what was on screen.
    fn prompt_prefix(&self) -> Option<String> {
        let start_ref = self.prompt_start.as_ref()?;
        let cmd_ref = self.command_start.as_ref()?;
        let start = start_ref.snapshot(&self.term).ok()??;
        let start_pos = start_ref.point(PointSpace::Screen).ok()??;
        let cmd_pos = cmd_ref.point(PointSpace::Screen).ok()??;
        if (start_pos.y, start_pos.x) >= (cmd_pos.y, cmd_pos.x) {
            return Some(String::new());
        }
        let (end_pos, ended_with_newline) = match cmd_pos.x.checked_sub(1) {
            Some(x) => (PointCoordinate { x, y: cmd_pos.y }, false),
            None => (
                PointCoordinate {
                    x: self.size.cols - 1,
                    y: cmd_pos.y.checked_sub(1)?,
                },
                true,
            ),
        };
        let end = self.term.grid_ref(Point::Screen(end_pos)).ok()?;
        let selection = Selection::new(start, end, false);
        let options = FormatOptions::new()
            .with_unwrap(true)
            .with_trim(ended_with_newline)
            .with_selection(&selection);
        let bytes = self.term.format_selection_alloc(None, options).ok()??;
        let raw = String::from_utf8_lossy(&bytes);
        let raw = raw.trim_start_matches('\n');
        if ended_with_newline {
            let trimmed = raw.trim_end();
            return Some(if trimmed.is_empty() {
                String::new()
            } else {
                format!("{trimmed}\n")
            });
        }
        let mut out = String::with_capacity(raw.len());
        let mut parts = raw.split('\n').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                out.push_str(part.trim_end());
                out.push('\n');
            } else {
                out.push_str(part);
            }
        }
        Some(out)
    }

    /// The prompt and command line (OSC 133 `A`..`C`), without any right prompt. Falls back to
    /// the logical line ending before `C` when `A`/`B` were not seen (for example the first
    /// command run in a tab resumed from a snapshot).
    fn prompt_and_command(&self, reported_cmdline: Option<&str>) -> Option<String> {
        if let Some(cmd) = reported_cmdline {
            if let Some(prefix) = self.prompt_prefix() {
                return Some(format!("{prefix}{cmd}"));
            }
            if self.prompt_start.is_none() {
                return Some(cmd.to_owned());
            }
        }
        let end_coord = match self.command_start.as_ref().or(self.prompt_start.as_ref()) {
            Some(after) => self.command_end(after)?,
            None => self.cursor_prev()?,
        };
        let end = self.term.grid_ref(Point::Active(end_coord)).ok()?;
        let start = self
            .prompt_start
            .as_ref()
            .or(self.command_start.as_ref())
            .and_then(|r| r.snapshot(&self.term).ok().flatten())
            .or_else(|| {
                let end_screen = self
                    .term
                    .point_from_grid_ref(&end, PointSpace::Screen)
                    .ok()??;
                let start_row = text::line_start(&self.term, u64::from(end_screen.y));
                self.term
                    .grid_ref(text::point(&self.term, 0, start_row)?)
                    .ok()
            })?;
        let selection = Selection::new(start, end, false);
        let options = FormatOptions::new()
            .with_unwrap(true)
            .with_trim(true)
            .with_selection(&selection);
        let bytes = self.term.format_selection_alloc(None, options).ok()??;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_start_matches('\n').trim_end();
        (!text.trim().is_empty()).then(|| text.to_owned())
    }

    fn range_selection(
        &self,
        start: Option<&TrackedGridRef>,
        end: &TrackedGridRef,
    ) -> Result<Option<Selection<'_>>> {
        let Some(end_ref) = end.snapshot(&self.term)? else {
            return Ok(None);
        };
        let start_ref = match start.and_then(|r| r.snapshot(&self.term).ok().flatten()) {
            Some(start_ref) => start_ref,
            None => self
                .term
                .grid_ref(Point::Screen(PointCoordinate { x: 0, y: 0 }))?,
        };
        let Some(start_pos) = self
            .term
            .point_from_grid_ref(&start_ref, PointSpace::Screen)?
        else {
            return Ok(None);
        };
        let Some(end_pos) = self
            .term
            .point_from_grid_ref(&end_ref, PointSpace::Screen)?
        else {
            return Ok(None);
        };
        if (start_pos.y, start_pos.x) > (end_pos.y, end_pos.x) {
            return Ok(None);
        }
        Ok(Some(Selection::new(start_ref, end_ref, false)))
    }

    fn format_range(
        &self,
        start: Option<&TrackedGridRef>,
        end: &TrackedGridRef,
    ) -> Result<Option<String>> {
        let Some(selection) = self.range_selection(start, end)? else {
            return Ok(None);
        };
        let options = FormatOptions::new()
            .with_unwrap(true)
            .with_trim(true)
            .with_selection(&selection);
        let Some(bytes) = self.term.format_selection_alloc(None, options)? else {
            return Ok(None);
        };
        let raw = String::from_utf8_lossy(&bytes);
        let text = raw.trim_end_matches(['\n', '\r']);
        Ok((!text.trim().is_empty()).then(|| text.to_owned()))
    }

    /// Record a direct pane program's command line and output range when it ends without
    /// emitting OSC 133 marks, before any `[pytty]` exit notice is written.
    pub fn record_program_command(&mut self, header: Option<String>) {
        if self.alt_screen() {
            self.feed(b"\x1b[?1049l");
        }
        if self.has_last_command() {
            return;
        }
        let cursor = self
            .track_cursor()
            .and_then(|r| r.point(PointSpace::Screen).ok().flatten());
        let end_screen = cursor.and_then(|c| {
            let last_col = self.size.cols.saturating_sub(1);
            if c.x > 0 {
                Some(PointCoordinate {
                    x: last_col,
                    y: c.y,
                })
            } else {
                c.y.checked_sub(1)
                    .map(|y| PointCoordinate { x: last_col, y })
            }
        });
        let end_tracked =
            end_screen.and_then(|coord| self.term.track_grid_ref(Point::Screen(coord)).ok());
        let start_before_end = match (
            self.program_start
                .as_ref()
                .and_then(|r| r.point(PointSpace::Screen).ok().flatten()),
            end_screen,
        ) {
            (Some(s), Some(e)) => (s.y, s.x) <= (e.y, e.x),
            (None, Some(_)) => true,
            _ => false,
        };
        let end = end_tracked.filter(|end_ref| {
            start_before_end
                && matches!(
                    self.format_range(self.program_start.as_ref(), end_ref),
                    Ok(Some(_))
                )
        });
        let start = self.program_start.take().filter(|_| end.is_some());
        if header.is_none() && end.is_none() {
            return;
        }
        self.last_command = Some(LastCommand {
            header,
            output: LastCommandOutput::Range { start, end },
            alt_screen: false,
        });
    }

    /// Carry `text` as the last command into a replacement pane until an OSC 133 command
    /// supersedes it.
    pub fn set_carried_last_command(&mut self, text: String) {
        if text.is_empty() || self.has_last_command() {
            return;
        }
        self.last_command = Some(LastCommand {
            header: None,
            output: LastCommandOutput::Carried(text),
            alt_screen: false,
        });
    }

    /// Select the output of the command at viewport cell `at` (OSC 133 marks), or with
    /// `None` of the last command run. Returns whether there was one.
    pub fn select_command_output(&mut self, at: Option<CellPoint>) -> Result<bool> {
        let selection = match at {
            Some(at) => {
                let grid_ref = viewport_ref(&self.term, self.size, at)?;
                self.term.select_output(grid_ref)?
            }
            None => match self.last_output.as_ref().map(|r| r.snapshot(&self.term)) {
                Some(Ok(Some(grid_ref))) => self.term.select_output(grid_ref)?,
                _ => match self.last_command.as_ref() {
                    Some(last) if last.alt_screen == self.alt_screen() => match &last.output {
                        LastCommandOutput::Range {
                            start,
                            end: Some(end),
                        } => self.range_selection(start.as_ref(), end)?,
                        _ => None,
                    },
                    _ => None,
                },
            },
        };
        let Some(selection) = selection else {
            return Ok(false);
        };
        self.term.set_selection(Some(&selection))?;
        Ok(true)
    }

    /// Whether a previous command (OSC 133 or ended program) is available to copy on the
    /// active screen.
    pub fn has_last_command(&self) -> bool {
        let Some(last) = self.last_command.as_ref() else {
            return false;
        };
        if last.alt_screen != self.alt_screen() {
            return false;
        }
        match &last.output {
            LastCommandOutput::Semantic(output_start) => output_start.has_value(),
            LastCommandOutput::Range { end, .. } => {
                last.header.is_some() || end.as_ref().is_some_and(TrackedGridRef::has_value)
            }
            LastCommandOutput::Carried(text) => !text.is_empty(),
        }
    }

    /// The last command's prompt, command line and output (OSC 133 or ended program) as plain
    /// text, without changing the selection. `None` when no command has been run on the
    /// active screen or its marks were cleared.
    pub fn last_command_text(&self) -> Result<Option<String>> {
        let Some(last) = self.last_command.as_ref() else {
            return Ok(None);
        };
        if last.alt_screen != self.alt_screen() {
            return Ok(None);
        }
        let output = match &last.output {
            LastCommandOutput::Semantic(output_start) => {
                let Some(grid_ref) = output_start.snapshot(&self.term)? else {
                    return Ok(None);
                };
                match self.term.select_output(grid_ref)? {
                    Some(selection) => {
                        let options = FormatOptions::new()
                            .with_unwrap(true)
                            .with_trim(true)
                            .with_selection(&selection);
                        self.term
                            .format_selection_alloc(None, options)?
                            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                            .filter(|s| !s.is_empty())
                    }
                    None => None,
                }
            }
            LastCommandOutput::Range { start, end } => match end {
                Some(end) => self.format_range(start.as_ref(), end)?,
                None => None,
            },
            LastCommandOutput::Carried(text) => {
                return Ok((!text.is_empty()).then(|| text.clone()));
            }
        };
        Ok(match (last.header.as_deref(), output) {
            (Some(header), Some(output)) => Some(format!("{header}\n{output}")),
            (Some(header), None) => Some(header.to_owned()),
            (None, Some(output)) => Some(output),
            (None, None) => None,
        })
    }

    fn add_prompt_mark(&mut self) {
        let Ok(y) = self.term.cursor_y() else {
            return;
        };
        let alt_screen = self.alt_screen();
        let row = if alt_screen {
            u64::from(y)
        } else {
            let scrollback = self.sync_primary_rows();
            self.primary_rows.to_vrow(scrollback + u64::from(y))
        };
        self.push_mark(row, alt_screen);
    }

    fn push_mark(&mut self, row: u64, alt_screen: bool) {
        if alt_screen {
            if self.alt_marks.len() >= MAX_PROMPT_MARKS {
                self.alt_marks.remove(0);
            }
            self.alt_marks.push(PromptMark {
                row,
                exit_code: None,
            });
        } else {
            if self.primary_marks.len() >= MAX_PROMPT_MARKS {
                self.primary_marks.pop_front();
            }
            let mark = PromptMark {
                row,
                exit_code: None,
            };
            if self.primary_marks.back().is_none_or(|m| m.row <= row) {
                self.primary_marks.push_back(mark);
            } else {
                let idx = self.primary_marks.partition_point(|m| m.row <= row);
                self.primary_marks.insert(idx, mark);
            }
        }
    }

    /// Bytes the terminal wants written back to the child (query responses, encoded
    /// pastes).
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.effects.borrow_mut().replies)
    }

    pub fn take_events(&mut self) -> Vec<VtEvent> {
        std::mem::take(&mut self.effects.borrow_mut().events)
    }

    /// The program asked to hold rendering (synchronized output, DECSET 2026) and has not
    /// released it yet.
    pub fn render_held(&self) -> bool {
        self.effects.borrow().render_held
    }

    /// Resize the grid; the primary screen reflows. The size it has already changes
    /// nothing (the engine would end synchronized output).
    pub fn resize(&mut self, size: GridSize) -> Result<()> {
        let size = GridSize {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            ..size
        };
        if size == self.size {
            return Ok(());
        }
        if (size.cols, size.rows, size.cell_width, size.cell_height)
            == (
                self.size.cols,
                self.size.rows,
                self.size.cell_width,
                self.size.cell_height,
            )
        {
            self.size = size;
            return Ok(());
        }
        let alt = self.alt_screen();
        let has_primary_meta = self.line_times.run_count() > 0 || !self.primary_marks.is_empty();
        let reflow = if !alt && size.cols != self.size.cols && has_primary_meta {
            self.primary_rows
                .begin_reflow(&mut self.term, self.size.cols)
        } else {
            if !alt {
                self.sync_primary_rows();
            }
            None
        };
        self.term
            .resize(size.cols, size.rows, size.cell_width, size.cell_height)?;
        if let Some(before) = reflow {
            let map = self
                .primary_rows
                .finish_reflow(&self.term, size.cols, before);
            self.last_base = self.primary_rows.base();
            self.line_times.remap(&map);
            self.primary_marks
                .retain_mut(|mark| match map.map(mark.row, false) {
                    Some(row) => {
                        mark.row = row;
                        true
                    }
                    None => false,
                });
        } else if !alt {
            self.sync_primary_rows();
        }
        self.size = size;
        self.touch();
        Ok(())
    }

    pub fn size(&self) -> GridSize {
        self.size
    }

    /// Drop the scrollback. At a shell prompt (OSC 133 shell integration) the screen is
    /// cleared too, and this returns `true` so the caller can ask the shell to redraw its
    /// prompt (Ctrl+L). Does nothing while the output stream is mid-sequence.
    pub fn clear_scrollback(&mut self) -> bool {
        if !self.term.is_vt_ground().unwrap_or(false) {
            return false;
        }
        self.touch();
        let alt = self.alt_screen();
        if !alt {
            self.sync_primary_rows();
        }
        let at_prompt = !alt && self.term.is_cursor_at_prompt().unwrap_or(false);
        if at_prompt {
            self.term.vt_write(b"\x1b[H\x1b[2J");
        }
        self.term.vt_write(b"\x1b[3J");
        if !alt {
            self.sync_primary_rows();
        }
        if at_prompt
            || self
                .last_command
                .as_ref()
                .is_some_and(|last| match &last.output {
                    LastCommandOutput::Semantic(output_start) => !output_start.has_value(),
                    LastCommandOutput::Range { end, .. } => {
                        last.header.is_none()
                            && end
                                .as_ref()
                                .is_none_or(|output_end| !output_end.has_value())
                    }
                    LastCommandOutput::Carried(_) => false,
                })
        {
            self.last_command = None;
        }
        if self
            .program_start
            .as_ref()
            .is_some_and(|start| !start.has_value())
        {
            self.program_start = None;
        }
        if at_prompt
            || self
                .last_output
                .as_ref()
                .is_some_and(|output| !output.has_value())
        {
            self.last_output = None;
        }
        at_prompt
    }

    /// The screen row of the cursor, unless the alternate screen is shown: where trigger
    /// matches seen in the output stream are placed from.
    pub fn trigger_cursor_row(&self) -> Option<u64> {
        if self.alt_screen() {
            return None;
        }
        triggers::cursor_row(&self.term)
    }

    /// The logical lines in screen rows `rows` up to the cursor's line, oldest
    /// first, for placing trigger matches. Valid under this lock only.
    pub fn trigger_screen_lines(&self, rows: Range<u64>) -> Vec<ScreenLine> {
        if self.alt_screen() {
            return Vec::new();
        }
        triggers::lines_in(&self.term, rows)
    }

    /// Highlight bytes `bytes` of `line` (from [`Vt::trigger_screen_lines`] under the same
    /// lock) in `color`, its text in `text` if set.
    pub fn add_trigger_highlight(
        &mut self,
        line: &ScreenLine,
        bytes: Range<usize>,
        color: Rgb,
        text: Option<Rgb>,
    ) -> bool {
        let added = self
            .triggers
            .add_highlight(&self.term, line, bytes, color, text);
        if added {
            self.touch();
        }
        added
    }

    /// Put a mark (like a prompt mark, without an exit status) on the first row of `line`.
    pub fn add_trigger_mark(&mut self, line: &ScreenLine) -> bool {
        if self.alt_screen() {
            return false;
        }
        let Some(row) = line.first_row() else {
            return false;
        };
        self.sync_primary_rows();
        let vrow = self.primary_rows.to_vrow(row);
        self.push_mark(vrow, false);
        self.touch();
        true
    }

    /// Full reset (RIS).
    pub fn reset(&mut self) {
        self.term.reset();
        self.primary_rows.reset();
        self.last_base = 0;
        self.line_times.clear();
        self.primary_marks.clear();
        self.alt_marks.clear();
        self.program_start = self.track_cursor();
        self.prompt_start = None;
        self.command_start = None;
        self.last_output = None;
        self.last_command = None;
        self.right_prompt = None;
        self.triggers.clear_highlights();
        self.touch();
    }

    /// The colours in effect: the defaults set with [`Vt::set_colors`] unless the program
    /// changed them (OSC 4, 10, 11, 12).
    pub fn colors(&self) -> TermColors {
        let defaults = TermColors::default();
        let rgb = |color: std::result::Result<Option<style::RgbColor>, libghostty_vt::Error>| {
            color.ok().flatten().map(from_rgb)
        };
        TermColors {
            foreground: rgb(self.term.fg_color()).unwrap_or(defaults.foreground),
            background: rgb(self.term.bg_color()).unwrap_or(defaults.background),
            cursor: rgb(self.term.cursor_color()),
            palette: self
                .term
                .color_palette()
                .map_or(defaults.palette, |palette| palette.0.map(from_rgb)),
        }
    }

    pub fn set_colors(&mut self, colors: &TermColors) -> Result<()> {
        self.term
            .set_default_fg_color(Some(to_rgb(colors.foreground)))?
            .set_default_bg_color(Some(to_rgb(colors.background)))?
            .set_default_cursor_color(colors.cursor.map(to_rgb))?
            .set_default_color_palette(Some(style::Palette(colors.palette.map(to_rgb))))?;
        Ok(())
    }

    pub fn set_color_scheme(&mut self, scheme: ColorScheme) {
        self.effects.borrow_mut().color_scheme = scheme;
    }

    /// Bound scrollback memory; `None` removes the limit.
    pub fn set_scrollback_limit(&mut self, bytes: Option<usize>) -> Result<()> {
        self.term.set_scrollback_max_bytes(bytes)?;
        Ok(())
    }

    /// Whether growing the window pulls lines back out of scrollback. Turn off when the
    /// PTY keeps its own screen buffer without scrollback (Windows ConPTY), or the two
    /// disagree about the screen after a resize.
    pub fn set_resize_pulls_scrollback(&mut self, pull: bool) -> Result<()> {
        self.term.set_resize_pull_scrollback(Some(pull))?;
        Ok(())
    }

    /// The cursor style and blink programs get back with `CSI 0 q`.
    pub fn set_cursor_defaults(&mut self, style: CursorStyle, blink: bool) -> Result<()> {
        let style = match style {
            CursorStyle::Block => libghostty_vt::terminal::CursorStyle::Block,
            CursorStyle::Bar => libghostty_vt::terminal::CursorStyle::Bar,
            CursorStyle::Underline => libghostty_vt::terminal::CursorStyle::Underline,
            CursorStyle::BlockHollow => libghostty_vt::terminal::CursorStyle::BlockHollow,
        };
        self.term
            .set_default_cursor_style(Some(style))?
            .set_default_cursor_blink(Some(blink))?;
        Ok(())
    }

    /// Grapheme clustering (mode 2027) now and after resets: a cluster such as an emoji
    /// ZWJ sequence or a flag takes one cell of its cluster width instead of one per
    /// codepoint. Off until set, as in the engine.
    pub fn set_grapheme_clustering(&mut self, on: bool) -> Result<()> {
        self.term.set_default_mode(Mode::GRAPHEME_CLUSTER, on)?;
        Ok(())
    }

    pub fn set_option_as_alt(&mut self, value: OptionAsAlt) {
        self.option_as_alt = value;
    }

    pub fn title(&self) -> String {
        self.term.title().unwrap_or_default().to_owned()
    }

    pub fn pwd(&self) -> String {
        self.term.pwd().unwrap_or_default().to_owned()
    }

    /// The host from the last directory URI, even after a plain directory report.
    pub fn pwd_host(&self) -> Option<String> {
        self.effects.borrow().pwd_host.clone()
    }

    /// Cursor position in the active area.
    pub fn cursor(&self) -> CellPoint {
        CellPoint {
            col: self.term.cursor_x().unwrap_or(0),
            row: self.term.cursor_y().unwrap_or(0),
        }
    }

    fn mode(&self, mode: Mode) -> bool {
        self.term.mode(mode).unwrap_or(false)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.mode(Mode::BRACKETED_PASTE)
    }

    /// A program enabled mouse reporting; mouse events should go to [`Vt::encode_mouse`].
    pub fn mouse_tracking(&self) -> bool {
        self.term.is_mouse_tracking().unwrap_or(false)
    }

    /// Wheel events on the alternate screen should become arrow keys (DECSET 1007).
    pub fn alternate_scroll(&self) -> bool {
        self.mode(Mode::ALT_SCROLL) && self.alt_screen()
    }

    pub fn alt_screen(&self) -> bool {
        matches!(
            self.term.active_screen(),
            Ok(libghostty_vt::screen::Screen::Alternate)
        )
    }

    /// Whether the active screen has any kitty keyboard protocol flags enabled.
    pub fn kitty_keyboard_active(&self) -> bool {
        self.term
            .kitty_keyboard_flags()
            .is_ok_and(|flags| flags.bits() != 0)
    }

    pub fn mouse_shape(&self) -> MouseShape {
        use libghostty_vt::mouse::Shape;
        match self.term.mouse_shape() {
            Ok(Shape::Text | Shape::VerticalText) | Err(_) => MouseShape::Text,
            Ok(Shape::Default) => MouseShape::Default,
            Ok(Shape::Pointer | Shape::Alias) => MouseShape::Pointer,
            Ok(Shape::Crosshair | Shape::Cell) => MouseShape::Crosshair,
            Ok(Shape::Wait) => MouseShape::Wait,
            Ok(Shape::Progress) => MouseShape::Progress,
            Ok(Shape::Help) => MouseShape::Help,
            Ok(Shape::NotAllowed | Shape::NoDrop) => MouseShape::NotAllowed,
            Ok(Shape::Grab) => MouseShape::Grab,
            Ok(Shape::Grabbing) => MouseShape::Grabbing,
            Ok(Shape::Move | Shape::AllScroll) => MouseShape::Move,
            Ok(Shape::ColResize | Shape::EResize | Shape::WResize | Shape::EwResize) => {
                MouseShape::ColResize
            }
            Ok(Shape::RowResize | Shape::NResize | Shape::SResize | Shape::NsResize) => {
                MouseShape::RowResize
            }
            Ok(_) => MouseShape::Other,
        }
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        let viewport = match scroll {
            Scroll::Lines(n) => ScrollViewport::Delta(n),
            Scroll::Pages(n) => ScrollViewport::Delta(
                n.saturating_mul(isize::try_from(self.size.rows).unwrap_or(isize::MAX)),
            ),
            Scroll::Top => ScrollViewport::Top,
            Scroll::Bottom => ScrollViewport::Bottom,
            Scroll::Prompt(n) => match self.prompt_row(n) {
                Some(row) => ScrollViewport::Row(row),
                None => return,
            },
        };
        self.term.scroll_viewport(viewport);
    }

    /// Scroll back to the bottom, where output goes; returns whether the view moved (it
    /// was scrolled back into the history).
    pub fn scroll_to_bottom(&mut self) -> bool {
        if self.term.viewport_active().unwrap_or(false) {
            return false;
        }
        self.term.scroll_viewport(ScrollViewport::Bottom);
        true
    }

    /// Screen row of the `n`th prompt above (negative) or below (positive) the viewport top.
    fn prompt_row(&self, n: isize) -> Option<usize> {
        let top = self.scrollbar().offset;
        let mut rows: Vec<u64> = if self.alt_screen() {
            self.alt_marks.iter().map(|m| m.row).collect()
        } else {
            self.primary_marks
                .iter()
                .filter_map(|m| self.primary_rows.to_screen(m.row))
                .collect()
        };
        rows.sort_unstable();
        rows.dedup();
        let row = if n < 0 {
            let above: Vec<u64> = rows.iter().copied().filter(|&row| row < top).collect();
            above.len().checked_sub(n.unsigned_abs()).map(|i| above[i])
        } else {
            rows.iter()
                .copied()
                .filter(|&row| row > top)
                .nth(n.unsigned_abs().saturating_sub(1))
        }?;
        usize::try_from(row).ok()
    }

    pub fn scrollbar(&self) -> Scrollbar {
        self.term
            .scrollbar()
            .map(|s| Scrollbar {
                total: s.total,
                offset: s.offset,
                visible: s.len,
            })
            .unwrap_or_default()
    }

    /// Encode a key event for the child according to the current terminal modes (cursor
    /// keys, keypad, modifyOtherKeys, kitty keyboard protocol). Appends to `out`; many
    /// events (modifier presses, releases without kitty flags) encode to nothing.
    pub fn encode_key(&mut self, event: &KeyEvent, out: &mut Vec<u8>) -> Result<()> {
        self.key_encoder
            .set_options_from_terminal(&self.term)
            .set_macos_option_as_alt(self.option_as_alt.into());
        let ev = &mut self.key_event;
        ev.set_action(event.action.into())
            .set_key(event.code.into())
            .set_mods(event.mods.into())
            .set_consumed_mods(event.consumed_mods.into())
            .set_composing(event.composing)
            .set_utf8(event.text.as_deref().filter(|text| !text.is_empty()));
        ev.set_unshifted_codepoint(event.unshifted.unwrap_or('\0'));
        self.key_encoder.encode_to_vec(ev, out)?;
        Ok(())
    }

    /// Encode a mouse event for a program that enabled mouse reporting. `any_button_pressed`
    /// is whether any button is held after this event (for motion reporting modes).
    pub fn encode_mouse(
        &mut self,
        event: &MouseEvent,
        any_button_pressed: bool,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let size = self.size;
        if size.cell_width == 0 || size.cell_height == 0 {
            return Ok(());
        }
        self.mouse_encoder
            .set_options_from_terminal(&self.term)
            .set_size(mouse::EncoderSize {
                screen_width: size.surface_width(),
                screen_height: size.surface_height(),
                cell_width: size.cell_width,
                cell_height: size.cell_height,
                padding_top: size.padding_y,
                padding_bottom: size.padding_y,
                padding_right: size.padding_x,
                padding_left: size.padding_x,
            })
            .set_any_button_pressed(any_button_pressed);
        self.mouse_event
            .set_action(event.action.into())
            .set_button(event.button.map(Into::into))
            .set_mods(event.mods.into())
            .set_position(mouse::Position {
                x: event.x,
                y: event.y,
            });
        // The retry of `encode_to_vec` reserves too little when `out` already has some spare
        // room, and fails. Room for the longest report (SGR pixels) avoids the retry.
        out.reserve(32);
        self.mouse_encoder.encode_to_vec(&self.mouse_event, out)?;
        Ok(())
    }

    /// Focus in/out report, if the program asked for them (DECSET 1004).
    pub fn encode_focus(&self, focused: bool, out: &mut Vec<u8>) {
        if !self.mode(Mode::FOCUS_EVENT) {
            return;
        }
        let event = if focused {
            focus::Event::Gained
        } else {
            focus::Event::Lost
        };
        let mut buf = [0u8; 8];
        if let Ok(n) = event.encode(&mut buf) {
            out.extend_from_slice(&buf[..n]);
        }
    }

    /// Paste text, bracketed if the program enabled it, with unsafe control bytes removed.
    /// The encoded bytes are queued in [`Vt::take_replies`]. Text that could run commands
    /// is refused with [`Error::UnsafePaste`] unless `allow_unsafe` is set (see
    /// [`Vt::paste_is_safe`]).
    pub fn paste(&mut self, text: &str, allow_unsafe: bool) -> Result<()> {
        if !allow_unsafe && !self.paste_is_safe(text) {
            return Err(Error::UnsafePaste);
        }
        let mimes = [ClipboardMime::new("text/plain")];
        // The check above is stricter than the engine's, which only knows newlines.
        let options = paste::Options::new().with_allow_unsafe(true);
        match self
            .term
            .paste(options, &mimes, |_, out| out.write_all(text.as_bytes()))
        {
            Ok(_) => Ok(()),
            Err(libghostty_vt::Error::Rejected) => Err(Error::UnsafePaste),
            Err(err) => Err(err.into()),
        }
    }

    /// Whether [`Vt::paste`] takes `text` without `allow_unsafe`. Text is unsafe when it holds
    /// the bracket terminator, or, without bracketed paste, any control character except
    /// tab: a newline or CR runs the line, and Ctrl-A and Ctrl-K edit it first (a file name
    /// `a^A^Kecho x^M` runs `echo x`). DEL counts as a control character.
    pub fn paste_is_safe(&self, text: &str) -> bool {
        !text.contains("\x1b[201~")
            && (self.bracketed_paste() || !text.chars().any(|c| c.is_ascii_control() && c != '\t'))
    }

    /// Start a selection gesture with the left button at `at`. `pos` is the pointer in
    /// surface pixels and `time` a monotonic timestamp; presses within `repeat_interval`
    /// select words, then lines. Returns the click count (1, 2, 3).
    pub fn selection_press(
        &mut self,
        at: CellPoint,
        pos: (f64, f64),
        time: Duration,
        repeat_interval: Duration,
    ) -> Result<u8> {
        let grid_ref = viewport_ref(&self.term, self.size, at)?;
        self.press
            .set_position(pos.0, pos.1)?
            .set_time(time)?
            .set_repeat_interval(repeat_interval)?
            .set_repeat_distance(f64::from(self.size.cell_width.max(4)))?;
        let selection = self.press.apply(&mut self.gesture, &self.term, grid_ref)?;
        self.term.set_selection(selection.as_ref())?;
        Ok(self.gesture.click_count(&self.term)?)
    }

    /// Extend the selection gesture to `at`. `rectangle` makes a block selection.
    pub fn selection_drag(
        &mut self,
        at: CellPoint,
        pos: (f64, f64),
        rectangle: bool,
    ) -> Result<()> {
        let grid_ref = viewport_ref(&self.term, self.size, at)?;
        self.drag
            .set_position(pos.0, pos.1)?
            .set_rectangle(rectangle)?;
        let geometry = self.gesture_geometry();
        if let Some(selection) =
            self.drag
                .apply(&mut self.gesture, &self.term, grid_ref, geometry)?
        {
            self.term.set_selection(Some(&selection))?;
        }
        Ok(())
    }

    /// Where the selection gesture wants the viewport to scroll: the last drag left the
    /// pointer above (`Some(true)`, up into history) or below (`Some(false)`) the surface.
    /// `None` when it is inside, or no drag is under way.
    pub fn selection_autoscroll(&self) -> Option<bool> {
        match self.gesture.autoscroll(&self.term) {
            Ok(Autoscroll::Up) => Some(true),
            Ok(Autoscroll::Down) => Some(false),
            _ => None,
        }
    }

    /// One step of selection autoscroll: scroll the viewport `lines` (at least one) the way
    /// [`Vt::selection_autoscroll`] says, then extend the selection to `at` (the pointer's
    /// cell, clamped to the viewport) in the scrolled view. Returns whether the gesture
    /// still wants to scroll.
    pub fn selection_autoscroll_tick(
        &mut self,
        at: CellPoint,
        pos: (f64, f64),
        rectangle: bool,
        lines: usize,
    ) -> Result<bool> {
        let Some(up) = self.selection_autoscroll() else {
            return Ok(false);
        };
        // The engine's tick scrolls one row; the rest first.
        let extra = isize::try_from(lines.saturating_sub(1)).unwrap_or(isize::MAX);
        if extra > 0 {
            self.term
                .scroll_viewport(ScrollViewport::Delta(if up { -extra } else { extra }));
        }
        let point = PointCoordinate {
            x: at.col.min(self.size.cols.saturating_sub(1)),
            y: u32::from(at.row.min(self.size.rows.saturating_sub(1))),
        };
        self.autoscroll_tick
            .set_position(pos.0, pos.1)?
            .set_rectangle(rectangle)?;
        let geometry = self.gesture_geometry();
        if let Some(selection) =
            self.autoscroll_tick
                .apply(&mut self.gesture, &self.term, point, geometry)?
        {
            self.term.set_selection(Some(&selection))?;
        }
        Ok(self.selection_autoscroll().is_some())
    }

    fn gesture_geometry(&self) -> libghostty_vt::selection::gesture::Geometry {
        let size = self.size;
        libghostty_vt::selection::gesture::Geometry {
            columns: u32::from(size.cols),
            cell_width: size.cell_width.max(1),
            padding_left: size.padding_x,
            screen_height: size.surface_height().max(1),
        }
    }

    /// End the selection gesture.
    pub fn selection_release(&mut self, at: Option<CellPoint>) -> Result<()> {
        let grid_ref = at
            .map(|at| viewport_ref(&self.term, self.size, at))
            .transpose()?;
        self.release
            .apply(&mut self.gesture, &self.term, grid_ref)?;
        Ok(())
    }

    pub fn select_all(&mut self) -> Result<()> {
        let selection = self.term.select_all()?;
        self.term.set_selection(selection.as_ref())?;
        Ok(())
    }

    pub fn clear_selection(&mut self) -> Result<()> {
        self.term.set_selection(None)?;
        Ok(())
    }

    pub fn has_selection(&self) -> bool {
        matches!(self.term.selection(), Ok(Some(_)))
    }

    /// The selected text as it should be copied: soft wraps joined, trailing spaces trimmed.
    pub fn selection_text(&self) -> Option<String> {
        let options = FormatOptions::new().with_unwrap(true).with_trim(true);
        let bytes = self.term.format_selection_alloc(None, options).ok()??;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The text of the viewport, or with `scrollback` of the whole history and screen:
    /// soft wraps joined, trailing spaces trimmed (like copied text).
    pub fn text(&self, scrollback: bool) -> Result<String> {
        let selection = if scrollback {
            self.term.select_all()?
        } else {
            let last = CellPoint {
                col: self.size.cols.saturating_sub(1),
                row: self.size.rows.saturating_sub(1),
            };
            let start = viewport_ref(&self.term, self.size, CellPoint { col: 0, row: 0 })?;
            Some(Selection::new(
                start,
                viewport_ref(&self.term, self.size, last)?,
                false,
            ))
        };
        let Some(selection) = selection else {
            return Ok(String::new());
        };
        let options = FormatOptions::new()
            .with_unwrap(true)
            .with_trim(true)
            .with_selection(&selection);
        let bytes = self.term.format_selection_alloc(None, options)?;
        Ok(bytes.map_or_else(String::new, |b| String::from_utf8_lossy(&b).into_owned()))
    }

    /// The tail of the screen and scrollback covering at least `max_bytes` (or the whole
    /// buffer if shorter), selecting only the bottom rows needed: soft wraps joined,
    /// trailing spaces trimmed.
    pub fn text_tail(&self, max_bytes: usize) -> Result<String> {
        if max_bytes == 0 {
            return Ok(String::new());
        }
        let total = u64::try_from(self.term.total_rows()?).unwrap_or(0);
        let cols = self.size.cols;
        if total == 0 || cols == 0 {
            return Ok(String::new());
        }
        let Some(end_pt) = text::point(&self.term, cols - 1, total - 1) else {
            return Ok(String::new());
        };
        let mut span = u64::try_from(max_bytes / usize::from(cols) + 1)
            .unwrap_or(total)
            .max(1)
            .min(total);
        loop {
            let start_row = total.saturating_sub(span);
            let Some(start_pt) = text::point(&self.term, 0, start_row) else {
                return Ok(String::new());
            };
            let start = self.term.grid_ref(start_pt)?;
            let end = self.term.grid_ref(end_pt)?;
            let selection = Selection::new(start, end, false);
            let options = FormatOptions::new()
                .with_unwrap(true)
                .with_trim(true)
                .with_selection(&selection);
            let bytes = self.term.format_selection_alloc(None, options)?;
            let len = bytes.as_ref().map_or(0, |b| b.len());
            if len >= max_bytes || start_row == 0 {
                return Ok(
                    bytes.map_or_else(String::new, |b| String::from_utf8_lossy(&b).into_owned())
                );
            }
            span = span.saturating_mul(2).min(total);
        }
    }

    /// The OSC 8 hyperlink under `at`, if any.
    pub fn hyperlink_at(&self, at: CellPoint) -> Option<String> {
        let grid_ref = viewport_ref(&self.term, self.size, at).ok()?;
        let mut buf = vec![0u8; 256];
        let len = match grid_ref.hyperlink_uri(&mut buf) {
            Ok(len) => len,
            Err(libghostty_vt::Error::OutOfSpace { required }) => {
                buf.resize(required.max(buf.len() * 2), 0);
                grid_ref.hyperlink_uri(&mut buf).ok()?
            }
            Err(_) => return None,
        };
        (len > 0).then(|| String::from_utf8_lossy(&buf[..len]).into_owned())
    }

    /// The OSC 8 hyperlink under `at` and the run of cells with it on that row.
    pub fn hyperlink_span(&self, at: CellPoint) -> Option<(String, ScreenPoint, ScreenPoint)> {
        let uri = self.hyperlink_at(at)?;
        let same = |col| self.hyperlink_at(CellPoint { col, row: at.row }).as_ref() == Some(&uri);
        let (mut first, mut last) = (at.col, at.col);
        while first > 0 && same(first - 1) {
            first -= 1;
        }
        while last + 1 < self.size.cols && same(last + 1) {
            last += 1;
        }
        let row = self.viewport_top() + u64::from(at.row);
        Some((
            uri,
            ScreenPoint::new(first, row),
            ScreenPoint::new(last, row),
        ))
    }

    /// Screen row at the top of the viewport.
    pub fn viewport_top(&self) -> u64 {
        self.scrollbar().offset
    }

    /// The viewport as text for screen readers, with the cursor and the selection as
    /// offsets into it.
    pub fn accessibility_text(&self) -> AccessibilityText {
        let cursor = self.term.scrollback_rows().ok().map(|scrollback| {
            let at = self.cursor();
            let scrollback = u64::try_from(scrollback).unwrap_or(u64::MAX);
            ScreenPoint::new(at.col, scrollback + u64::from(at.row))
        });
        let selection = self.selection_range().map(|(start, end, _)| (start, end));
        accessibility::accessibility_text(
            &self.term,
            self.viewport_top(),
            self.size.rows,
            cursor,
            selection,
        )
    }

    /// The text of each row in `rows` (screen coordinates, the scrollback too).
    pub fn row_texts(&self, rows: std::ops::Range<u64>) -> Vec<String> {
        let text = text::rows_text(&self.term, rows).unwrap_or_default();
        text.split('\n').map(str::to_owned).collect()
    }

    /// The selection's ends in screen coordinates, in reading order (a block: its top-left
    /// and bottom-right corners), and whether it is a block.
    pub fn selection_range(&self) -> Option<(ScreenPoint, ScreenPoint, bool)> {
        let selection = self.term.selection().ok()??;
        let point = |grid_ref| {
            let p = self
                .term
                .point_from_grid_ref(&grid_ref, PointSpace::Screen)
                .ok()??;
            Some(ScreenPoint::new(p.x, u64::from(p.y)))
        };
        let (a, b) = (point(selection.start())?, point(selection.end())?);
        Some(if selection.is_rectangle() {
            (
                ScreenPoint::new(a.col.min(b.col), a.row.min(b.row)),
                ScreenPoint::new(a.col.max(b.col), a.row.max(b.row)),
                true,
            )
        } else {
            (a.min(b), a.max(b), false)
        })
    }

    /// A number that changes whenever the visible text may have: output, resizes, resets,
    /// scrolling. For accessibility change notifications.
    pub fn content_generation(&mut self) -> u64 {
        let now = (self.generation, self.viewport_top());
        if self.content_seen != now {
            self.content_seen = now;
            self.content_counter += 1;
        }
        self.content_counter
    }

    /// Where a screen cell is in the viewport, if it is visible.
    pub fn to_viewport(&self, at: ScreenPoint) -> Option<CellPoint> {
        let row = at.row.checked_sub(self.viewport_top())?;
        let row = u16::try_from(row)
            .ok()
            .filter(|&row| row < self.size.rows)?;
        Some(CellPoint { col: at.col, row })
    }

    /// The logical line (soft wraps joined) through viewport cell `at`, and the byte offset
    /// of that cell's text in it. `None` for a blank cell past the end of its row's text.
    pub fn line_at(&self, at: CellPoint) -> Option<(LineText, usize)> {
        let y = self.viewport_top() + u64::from(at.row.min(self.size.rows - 1));
        let line = text::line_through(&self.term, y)?;
        let col = at.col.min(self.size.cols - 1);
        let byte = line.byte_at(&self.term, y, col, &mut text::row_cells(&self.term))?;
        Some((line, byte))
    }

    /// The logical line of the cursor (soft wraps joined) up to the cursor, with a blank for each
    /// empty cell before it.
    pub fn text_before_cursor(&self) -> Option<String> {
        let y = triggers::cursor_row(&self.term)?;
        let cursor = self.cursor().col;
        let Some(line) = text::line_through(&self.term, y) else {
            return Some(" ".repeat(cursor.into()));
        };
        let mut cells = text::row_cells(&self.term);
        let mut blanks = 0;
        for col in (0..cursor).rev() {
            if let Some(byte) = line.byte_at(&self.term, y, col, &mut cells) {
                let next = line.text()[byte..].chars().next()?;
                let text = &line.text()[..byte + next.len_utf8()];
                return Some(text.to_owned() + &" ".repeat(blanks));
            }
            blanks += 1;
        }
        // Only the rows above have text.
        let above: String = (line.rows().take_while(|(row, _)| *row < y))
            .map(|(_, text)| text)
            .collect();
        Some(above + &" ".repeat(blanks))
    }

    /// The cells bytes `range` of `line` cover: the first and the last. `None` for an empty
    /// range or one outside the text.
    pub fn line_cells(
        &self,
        line: &LineText,
        range: Range<usize>,
    ) -> Option<(ScreenPoint, ScreenPoint)> {
        let text = line.text();
        let valid = !range.is_empty()
            && range.end <= text.len()
            && text.is_char_boundary(range.start)
            && text.is_char_boundary(range.end);
        valid.then(|| line.span(&self.term, range, &mut text::row_cells(&self.term)))
    }

    /// Select the cells from `start` to `end` (inclusive); `block` selects the rectangle.
    pub fn select_cells(
        &mut self,
        start: ScreenPoint,
        end: ScreenPoint,
        block: bool,
    ) -> Result<()> {
        let at = |p: ScreenPoint| {
            text::point(&self.term, p.col.min(self.size.cols - 1), p.row)
                .ok_or(Error::from(libghostty_vt::Error::InvalidValue))
        };
        let (start, end) = (at(start)?, at(end)?);
        let selection = Selection::new(self.term.grid_ref(start)?, self.term.grid_ref(end)?, block);
        self.term.set_selection(Some(&selection))?;
        Ok(())
    }

    /// Start (or change) a search of the screen and scrollback: literal or regex, smart
    /// case by default, matching across soft wraps. An empty pattern clears the search.
    /// The screen and the newest history are searched now (a short scrollback entirely),
    /// the rest by [`Vt::search_step`]; later output is searched as it arrives.
    pub fn search(&mut self, query: &SearchQuery) -> Result<SearchStatus> {
        if query.pattern.is_empty() {
            self.search = None;
            return Ok(SearchStatus::default());
        }
        self.search = Some(search::SearchState::new(query)?);
        self.search_step();
        Ok(self.search_progress())
    }

    pub fn search_active(&self) -> bool {
        self.search.is_some()
    }

    /// Catch the search up with output that arrived since the last call.
    pub fn search_progress(&mut self) -> SearchStatus {
        let Some(search) = &mut self.search else {
            return SearchStatus::default();
        };
        search.sync(&self.term, self.generation, self.size.cols);
        search.status()
    }

    /// History is left to search: keep calling [`Vt::search_step`], off the UI and render
    /// threads.
    pub fn search_pending(&self) -> bool {
        self.search
            .as_ref()
            .is_some_and(search::SearchState::pending)
    }

    /// Search the next part of the history, a bounded amount of work (about a millisecond).
    /// Returns whether more remains.
    pub fn search_step(&mut self) -> bool {
        let Some(search) = &mut self.search else {
            return false;
        };
        search.sync(&self.term, self.generation, self.size.cols);
        search.step(&self.term, search::HISTORY_CHUNK_ROWS)
    }

    /// The search status if it changed since the last call (also when the search was
    /// cleared), for change notifications. Does not search itself.
    pub fn take_search_update(&mut self) -> Option<SearchStatus> {
        let status = self
            .search
            .as_ref()
            .map(search::SearchState::status)
            .unwrap_or_default();
        (status != self.search_reported).then(|| {
            self.search_reported = status;
            status
        })
    }

    /// Select the next match towards older output (`older`) or newer output, scrolling it
    /// into view. Wraps around; history not searched yet is searched first.
    pub fn search_select(&mut self, older: bool) -> SearchStatus {
        let top = self.scrollbar().offset;
        let rows = self.size.rows;
        self.search_progress();
        let found = self
            .search
            .as_mut()
            .and_then(|search| search.select(&self.term, older, top, rows));
        self.reveal_match(found)
    }

    /// Select match `index` (0 is the newest, as in [`SearchStatus::selected`]) and scroll
    /// it into view.
    pub fn search_select_index(&mut self, index: usize) -> SearchStatus {
        self.search_progress();
        let found = self
            .search
            .as_mut()
            .and_then(|search| search.select_index(index));
        self.reveal_match(found)
    }

    /// The find panel covers the top right corner of the pane (`None`: it is closed).
    /// Selecting a match then scrolls it clear of the panel where the scrollback permits.
    pub fn set_search_cover(&mut self, cover: Option<SearchCover>) {
        self.search_cover = cover;
    }

    /// The selected match shows under the find panel ([`Vt::set_search_cover`]): the
    /// scrollback did not permit to scroll it clear (a first screen, the alternate screen),
    /// or the view moved since. The frontend makes the panel translucent meanwhile.
    pub fn search_match_covered(&self) -> bool {
        let Some(found) = self.search.as_ref().and_then(|s| s.selected_match()) else {
            return false;
        };
        let top = self.scrollbar().offset;
        let in_view = found.start.row >= top && found.end.row < top + u64::from(self.size.rows);
        in_view && self.covered_cells().hides(found, top, self.size.cols)
    }

    fn covered_cells(&self) -> search::CoveredCells {
        self.search_cover
            .map(|cover| cover.cells(self.size))
            .unwrap_or_default()
    }

    fn reveal_match(&mut self, found: Option<search::MatchSpan>) -> SearchStatus {
        if let Some(found) = found {
            let top = self.scrollbar().offset;
            let (rows, cols) = (self.size.rows, self.size.cols);
            if let Some(target) = search::reveal_top(found, top, rows, cols, self.covered_cells()) {
                self.term
                    .scroll_viewport(ScrollViewport::Row(usize::try_from(target).unwrap_or(0)));
            }
        }
        self.search_progress()
    }

    /// Match `index` (0 is the newest) in its line, for a list of results.
    pub fn search_preview(&mut self, index: usize) -> Option<MatchPreview> {
        self.search_progress();
        self.search.as_ref()?.preview(&self.term, index)
    }

    /// Start rendering: copies what changed into `view` and collects overlays. Only this
    /// phase needs the `Vt`; finish the returned [`PendingRender`] after releasing it.
    pub fn begin_render<'a>(&mut self, view: &'a mut RenderView) -> Result<PendingRender<'a>> {
        let scrollbar = self.scrollbar();
        let overlays = self.overlays(scrollbar);
        render::begin(view, &self.term, overlays)
    }

    fn overlays(&mut self, scrollbar: Scrollbar) -> render::Overlays {
        let rows = self.size.rows;
        let to_viewport = |y: u32| -> Option<u16> {
            let y = u64::from(y).checked_sub(scrollbar.offset)?;
            u16::try_from(y).ok().filter(|&y| y < rows)
        };
        let prompts = if self.alt_screen() {
            self.alt_marks
                .iter()
                .filter_map(|mark| {
                    let row = u32::try_from(mark.row).ok()?;
                    Some((to_viewport(row)?, mark.exit_code))
                })
                .collect()
        } else {
            let base = self.primary_rows.base();
            let v_start = base.saturating_add(scrollbar.offset);
            let v_end = v_start.saturating_add(u64::from(rows));
            let start_idx = self.primary_marks.partition_point(|m| m.row < v_start);
            let mut out = Vec::new();
            for mark in self.primary_marks.range(start_idx..) {
                if mark.row >= v_end {
                    break;
                }
                if let Ok(vp_row) = u16::try_from(mark.row - v_start) {
                    out.push((vp_row, mark.exit_code));
                }
            }
            out
        };
        // Triggers leave highlights on the primary screen only.
        let triggers = if self.alt_screen() {
            Vec::new()
        } else {
            self.triggers.visible(scrollbar.offset, rows)
        };
        let (matches, active_match) = match &mut self.search {
            Some(search) => {
                search.sync(&self.term, self.generation, self.size.cols);
                (
                    search.visible(scrollbar.offset, rows).collect(),
                    search.selected_match(),
                )
            }
            None => (Vec::new(), None),
        };
        // A copy mode whose cursor is gone (another screen, a reset) shows the program's.
        let copy = self.copy_mode_cursor();
        let copy_cursor = copy.and_then(|at| {
            Some(CellPoint {
                col: at.col,
                row: to_viewport(u32::try_from(at.row).ok()?)?,
            })
        });
        render::Overlays {
            scrollbar,
            prompts,
            matches,
            active_match,
            copy_mode: copy.is_some(),
            copy_cursor,
            triggers,
        }
    }
}

/// The grid reference for a viewport cell, clamped to the grid.
fn viewport_ref<'t>(
    term: &'t Terminal<'static, 'static>,
    size: GridSize,
    at: CellPoint,
) -> Result<libghostty_vt::screen::GridRef<'t>> {
    let point = PointCoordinate {
        x: at.col.min(size.cols - 1),
        y: u32::from(at.row.min(size.rows - 1)),
    };
    Ok(term.grid_ref(Point::Viewport(point))?)
}

/// Wire the engine's callbacks into `effects`.
fn install_effects(
    term: &mut Terminal<'static, 'static>,
    effects: &Rc<RefCell<Effects>>,
) -> Result<()> {
    let push = |effects: &Rc<RefCell<Effects>>| {
        let effects = effects.clone();
        move |event: VtEvent| effects.borrow_mut().events.push(event)
    };
    {
        let effects = effects.clone();
        term.on_pty_write(move |_, data| effects.borrow_mut().replies.extend_from_slice(data))?;
    }
    {
        let effects = effects.clone();
        term.on_render_hold(move |_, held| effects.borrow_mut().render_held = held)?;
    }
    {
        let push = push(effects);
        term.on_bell(move |_| push(VtEvent::Bell))?;
    }
    {
        let push = push(effects);
        term.on_title_changed(move |term| {
            push(VtEvent::TitleChanged(
                term.title().unwrap_or_default().to_owned(),
            ));
        })?;
    }
    {
        let effects = effects.clone();
        term.on_pwd_changed(move |term| {
            let pwd = term.pwd().unwrap_or_default();
            let mut effects = effects.borrow_mut();
            if let Some((_, rest)) = pwd.split_once("://")
                && let Some((host, _)) = rest.split_once('/')
            {
                effects.pwd_host = (!host.is_empty()).then(|| host.to_owned());
            }
            effects.events.push(VtEvent::PwdChanged(pwd.to_owned()));
        })?;
    }
    {
        let push = push(effects);
        term.on_desktop_notification(move |_, notification| {
            push(VtEvent::Notification {
                title: String::from_utf8_lossy(notification.title()).into_owned(),
                body: String::from_utf8_lossy(notification.body()).into_owned(),
            });
        })?;
    }
    {
        let push = push(effects);
        term.on_progress_report(move |_, report| {
            let percent = report.progress();
            let progress = match report.state() {
                Ok(ProgressState::Remove) => Progress::Remove,
                Ok(ProgressState::Set) => Progress::Set(percent.unwrap_or(0).min(100)),
                Ok(ProgressState::Error) => Progress::Error(percent),
                Ok(ProgressState::Indeterminate) => Progress::Indeterminate,
                Ok(ProgressState::Pause) => Progress::Paused(percent),
                _ => return,
            };
            push(VtEvent::Progress(progress));
        })?;
    }
    {
        let push = push(effects);
        term.on_clipboard_write(move |_, write| {
            let target = match write.location() {
                ClipboardLocation::Standard => ClipboardTarget::Standard,
                _ => ClipboardTarget::Primary,
            };
            let text = write
                .contents()
                .find(|content| content.mime.starts_with("text/"))
                .map(|content| String::from_utf8_lossy(content.data).into_owned());
            let empty = write.contents().len() == 0;
            match text {
                Some(text) => {
                    push(VtEvent::ClipboardWrite { target, text });
                    write.reply(Ok(()), false);
                }
                None if empty => {
                    push(VtEvent::ClipboardWrite {
                        target,
                        text: String::new(),
                    });
                    write.reply(Ok(()), false);
                }
                None => write.reply(
                    Err(libghostty_vt::terminal::ClipboardWriteError::Unsupported),
                    false,
                ),
            }
        })?;
    }
    {
        let effects = effects.clone();
        term.on_color_scheme(move |_| {
            Some(match effects.borrow().color_scheme {
                ColorScheme::Dark => GhosttyColorScheme::Dark,
                ColorScheme::Light => GhosttyColorScheme::Light,
            })
        })?;
    }
    term.on_size(|term| {
        let cols = term.cols().ok()?;
        let rows = term.rows().ok()?;
        Some(SizeReportSize {
            rows,
            columns: cols,
            cell_width: term.width_px().ok()? / u32::from(cols.max(1)),
            cell_height: term.height_px().ok()? / u32::from(rows.max(1)),
        })
    })?;
    {
        let effects = effects.clone();
        term.on_device_attributes(move |_| {
            Some(if effects.borrow().sixel {
                DEVICE_ATTRIBUTES_SIXEL
            } else {
                DEVICE_ATTRIBUTES
            })
        })?;
    }
    term.on_xtversion(|_| Some(concat!("pytty ", env!("CARGO_PKG_VERSION"))))?;
    Ok(())
}

/// What pytty reports for DA1/DA2/DA3: a VT220-class terminal with ANSI colour and
/// clipboard support, like Ghostty and kitty.
const DEVICE_ATTRIBUTES: DeviceAttributes = DeviceAttributes {
    primary: PrimaryDeviceAttributes::new(
        ConformanceLevel::VT220,
        &[
            DeviceAttributeFeature::ANSI_COLOR,
            DeviceAttributeFeature::CLIPBOARD,
        ],
    ),
    secondary: SecondaryDeviceAttributes {
        device_type: DeviceType::VT220,
        firmware_version: 1,
        rom_cartridge: 0,
    },
    tertiary: TertiaryDeviceAttributes { unit_id: 0 },
};

/// [`DEVICE_ATTRIBUTES`] with sixel graphics (feature 4), while images are on.
const DEVICE_ATTRIBUTES_SIXEL: DeviceAttributes = DeviceAttributes {
    primary: PrimaryDeviceAttributes::new(
        ConformanceLevel::VT220,
        &[
            DeviceAttributeFeature::SIXEL,
            DeviceAttributeFeature::ANSI_COLOR,
            DeviceAttributeFeature::CLIPBOARD,
        ],
    ),
    ..DEVICE_ATTRIBUTES
};

#[cfg(test)]
mod lib_tests {
    use super::*;

    #[test]
    fn text_tail_reads_only_bottom_rows_covering_max_bytes() {
        let mut vt = Vt::new(40, 10).unwrap();
        for i in 0..200 {
            vt.feed(format!("line {i:04} payload\r\n").as_bytes());
        }
        let tail = vt.text_tail(80).unwrap();
        assert!(tail.contains("line 0199 payload"));
        assert!(!tail.contains("line 0000 payload"));
        assert!(tail.len() >= 80);
        assert_eq!(vt.text_tail(0).unwrap(), "");
    }

    #[test]
    fn padding_only_resize_keeps_grid_and_metadata() {
        let mut vt = Vt::new(20, 5).unwrap();
        vt.feed(b"\x1b]133;A\x07hi\r\n");
        let before = vt.generation;
        vt.resize(GridSize {
            cols: 20,
            rows: 5,
            cell_width: 0,
            cell_height: 0,
            padding_x: 12,
            padding_y: 8,
        })
        .unwrap();
        assert_eq!(vt.size().padding_x, 12);
        assert_eq!(vt.size().padding_y, 8);
        assert_eq!(vt.generation, before);
        assert_eq!(vt.stats().prompt_marks, 1);
    }

    #[test]
    fn primary_marks_evict_from_front_and_slice_viewport_with_partition_point() {
        let mut vt = Vt::new(20, 4).unwrap();
        vt.set_scrollback_limit(Some(4096)).unwrap();
        for i in 0..6 {
            vt.feed(format!("\x1b]133;A\x07prompt {i}\x1b]133;D;0\x07\r\n").as_bytes());
        }
        let sb = vt.scrollbar();
        let overlays = vt.overlays(sb);
        assert!(!overlays.prompts.is_empty());
        assert!(
            overlays
                .prompts
                .iter()
                .all(|(row, code)| *row < 4 && *code == Some(0))
        );
        assert_eq!(vt.primary_marks.len(), 6);
        // Sorted monotonic invariant.
        for pair in vt.primary_marks.iter().collect::<Vec<_>>().windows(2) {
            assert!(pair[0].row <= pair[1].row);
        }
    }
}
