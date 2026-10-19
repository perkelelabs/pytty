//! The terminal emulation engine behind kukka's own API.
//!
//! Wraps libghostty-vt (Ghostty pinned in `third_party/libghostty-vt-sys`). Nothing else in
//! kukka touches the engine, and no engine type appears in this API, so the engine can be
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

mod event;
mod input;
mod keycode;
mod osc;
mod render;
mod search;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::selection::FormatOptions;
use libghostty_vt::selection::gesture::{DragEvent, Gesture, PressEvent, ReleaseEvent};
use libghostty_vt::terminal::{
    ClipboardLocation, ClipboardMime, ColorScheme as GhosttyColorScheme, ConformanceLevel,
    DeviceAttributeFeature, DeviceAttributes, DeviceType, Mode, Point, PointCoordinate, PointSpace,
    PrimaryDeviceAttributes, ProgressState, ScrollViewport, SecondaryDeviceAttributes,
    SizeReportSize, TertiaryDeviceAttributes,
};
use libghostty_vt::{Terminal, focus, key, mouse, paste, style};

pub use event::{ClipboardTarget, Progress, SemanticMark, VtEvent};
pub use input::{KeyAction, KeyEvent, Mods, MouseAction, MouseButton, MouseEvent, OptionAsAlt};
pub use keycode::KeyCode;
pub use kukka_frame::Rgb;
pub use render::{
    CellFlags, CursorState, Dirty, Highlight, PendingRender, RenderFrame, RenderView, RowPrompt,
    RowView, VtCell, VtColor,
};
pub use search::{SearchCase, SearchQuery};

use osc::OscSniffer;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("terminal engine error: {0}")]
    Engine(#[from] libghostty_vt::Error),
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

    fn surface_width(&self) -> u32 {
        u32::from(self.cols) * self.cell_width + 2 * self.padding_x
    }

    fn surface_height(&self) -> u32 {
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
    /// A shape kukka maps to the platform default.
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchStatus {
    pub total_matches: usize,
    /// Index of the selected match, newest first (for "k of n").
    pub selected: Option<usize>,
    /// Caught up with the terminal as of now.
    pub complete: bool,
    /// More matches exist than are kept; `total_matches` is the cap.
    pub truncated: bool,
}

/// State shared with the engine's callbacks. All clones of the `Rc` live inside the `Vt`.
#[derive(Default)]
struct Effects {
    replies: Vec<u8>,
    events: Vec<VtEvent>,
    render_held: bool,
    color_scheme: ColorScheme,
}

/// An OSC 133 prompt, tracked as the content scrolls.
struct PromptMark {
    at: TrackedGridRef,
    exit_code: Option<i32>,
}

/// Prompt marks kept per terminal; the oldest are dropped first.
const MAX_PROMPT_MARKS: usize = 10_000;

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
    release: ReleaseEvent<'static>,
    search: Option<search::SearchState>,
    /// Bumped whenever the screen contents may have changed, so searches know to catch up.
    generation: u64,
    marks: Vec<PromptMark>,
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
        let cols = cols.max(1);
        let rows = rows.max(1);
        let mut term = Terminal::new(cols, rows)?;
        let effects = Rc::new(RefCell::new(Effects::default()));
        install_effects(&mut term, &effects)?;
        term.set_terminfo_name("xterm-256color")?;
        Ok(Self {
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
            release: ReleaseEvent::new()?,
            search: None,
            generation: 0,
            marks: Vec::new(),
            term,
        })
    }

    /// Process output from the child.
    pub fn feed(&mut self, mut bytes: &[u8]) {
        self.touch();
        while !bytes.is_empty() {
            // Feed up to the end of each reported OSC before recording it, so events stay
            // in stream order and the terminal state (cursor) matches the sequence.
            let (used, event) = self.osc.next(bytes);
            self.term.vt_write(&bytes[..used]);
            bytes = &bytes[used..];
            if let Some(event) = event {
                self.on_sniffed(&event);
                self.effects.borrow_mut().events.push(event);
            }
        }
    }

    /// Note that the screen contents may have changed.
    fn touch(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn on_sniffed(&mut self, event: &VtEvent) {
        match event {
            VtEvent::Semantic(SemanticMark::PromptStart { .. }) => self.add_prompt_mark(),
            VtEvent::Semantic(SemanticMark::CommandFinished { exit_code, .. }) => {
                if let Some(mark) = self.marks.last_mut() {
                    mark.exit_code = *exit_code;
                }
            }
            _ => {}
        }
    }

    fn add_prompt_mark(&mut self) {
        let (Ok(x), Ok(y)) = (self.term.cursor_x(), self.term.cursor_y()) else {
            return;
        };
        let point = Point::Active(PointCoordinate { x, y: y.into() });
        let Ok(at) = self.term.track_grid_ref(point) else {
            return;
        };
        self.marks.retain(|mark| mark.at.has_value());
        if self.marks.len() >= MAX_PROMPT_MARKS {
            self.marks.remove(0);
        }
        self.marks.push(PromptMark {
            at,
            exit_code: None,
        });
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

    /// Resize the grid; the primary screen reflows.
    pub fn resize(&mut self, size: GridSize) -> Result<()> {
        let size = GridSize {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            ..size
        };
        self.term
            .resize(size.cols, size.rows, size.cell_width, size.cell_height)?;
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
        let at_prompt = !self.alt_screen() && self.term.is_cursor_at_prompt().unwrap_or(false);
        if at_prompt {
            self.term.vt_write(b"\x1b[H\x1b[2J");
        }
        self.term.vt_write(b"\x1b[3J");
        self.marks.retain(|mark| mark.at.has_value());
        at_prompt
    }

    /// Full reset (RIS).
    pub fn reset(&mut self) {
        self.term.reset();
        self.marks.clear();
        self.touch();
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

    pub fn set_option_as_alt(&mut self, value: OptionAsAlt) {
        self.option_as_alt = value;
    }

    pub fn title(&self) -> String {
        self.term.title().unwrap_or_default().to_owned()
    }

    pub fn pwd(&self) -> String {
        self.term.pwd().unwrap_or_default().to_owned()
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

    /// Screen row of the `n`th prompt above (negative) or below (positive) the viewport top.
    fn prompt_row(&self, n: isize) -> Option<usize> {
        let top = self.scrollbar().offset;
        let mut rows: Vec<u64> = self
            .marks
            .iter()
            .filter_map(|mark| mark.at.point(PointSpace::Screen).ok().flatten())
            .map(|point| u64::from(point.y))
            .collect();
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
    /// is refused with [`Error::UnsafePaste`] unless `allow_unsafe` is set.
    pub fn paste(&mut self, text: &str, allow_unsafe: bool) -> Result<()> {
        let mimes = [ClipboardMime::new("text/plain")];
        let options = paste::Options::new().with_allow_unsafe(allow_unsafe);
        match self
            .term
            .paste(options, &mimes, |_, out| out.write_all(text.as_bytes()))
        {
            Ok(_) => Ok(()),
            Err(libghostty_vt::Error::Rejected) => Err(Error::UnsafePaste),
            Err(err) => Err(err.into()),
        }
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
        let size = self.size;
        let grid_ref = viewport_ref(&self.term, size, at)?;
        self.drag
            .set_position(pos.0, pos.1)?
            .set_rectangle(rectangle)?;
        let geometry = libghostty_vt::selection::gesture::Geometry {
            columns: u32::from(size.cols),
            cell_width: size.cell_width.max(1),
            padding_left: size.padding_x,
            screen_height: size.surface_height().max(1),
        };
        if let Some(selection) =
            self.drag
                .apply(&mut self.gesture, &self.term, grid_ref, geometry)?
        {
            self.term.set_selection(Some(&selection))?;
        }
        Ok(())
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

    /// Start (or change) a search of the screen and scrollback: literal or regex, smart
    /// case by default, matching across soft wraps. An empty pattern clears the search.
    /// Later output is searched as it arrives.
    pub fn search(&mut self, query: &SearchQuery) -> Result<SearchStatus> {
        if query.pattern.is_empty() {
            self.search = None;
            return Ok(SearchStatus::default());
        }
        let state = search::SearchState::new(query)
            .map_err(|err| Error::InvalidPattern(err.to_string()))?;
        self.search = Some(state);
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
        SearchStatus {
            total_matches: search.matches.len(),
            selected: search.selected.map(|i| search.matches.len() - 1 - i),
            complete: true,
            truncated: search.truncated,
        }
    }

    /// Select the next match towards older output (`older`) or newer output, scrolling it
    /// into view. Wraps around.
    pub fn search_select(&mut self, older: bool) -> SearchStatus {
        let top = self.scrollbar().offset;
        let rows = self.size.rows;
        let status = self.search_progress();
        let Some(found) = self
            .search
            .as_mut()
            .and_then(|search| search.select(older, top, rows))
        else {
            return status;
        };
        if found.start.1 < top || found.end.1 >= top + u64::from(rows) {
            let target = found.start.1.saturating_sub(u64::from(rows / 2));
            self.term
                .scroll_viewport(ScrollViewport::Row(usize::try_from(target).unwrap_or(0)));
        }
        self.search_progress()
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
        let prompts = self
            .marks
            .iter()
            .filter_map(|mark| {
                let point = mark.at.point(PointSpace::Screen).ok()??;
                Some((to_viewport(point.y)?, mark.exit_code))
            })
            .collect();
        let (matches, active_match) = match &mut self.search {
            Some(search) => {
                search.sync(&self.term, self.generation, self.size.cols);
                (
                    search.visible(scrollbar.offset, rows).copied().collect(),
                    search.selected_match(),
                )
            }
            None => (Vec::new(), None),
        };
        render::Overlays {
            scrollbar,
            prompts,
            matches,
            active_match,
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
        let push = push(effects);
        term.on_pwd_changed(move |term| {
            push(VtEvent::PwdChanged(
                term.pwd().unwrap_or_default().to_owned(),
            ));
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
    term.on_device_attributes(|_| Some(DEVICE_ATTRIBUTES))?;
    term.on_xtversion(|_| Some(concat!("kukka ", env!("CARGO_PKG_VERSION"))))?;
    Ok(())
}

/// What kukka reports for DA1/DA2/DA3: a VT220-class terminal with ANSI colour and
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
