//! Links, IME preedit, OSC 52 reads, accessibility text, session restore, the frame of the
//! hotkey window, Find in All Panes, the command palette and close confirmation.

use std::ffi::{CString, c_char, c_void};

use pytty_core::shell_quote::QuotedPaste;
use pytty_core::window_placement::PlaceReport;
use pytty_core::workspace::{WindowFrame, WindowState};
use pytty_core::{
    Action, ClipboardTarget, FileToSend, LinkTarget, MouseShape, SearchCase, SearchQuery, TabId,
    WindowId,
};
use pytty_core::{PathCompletion, PathItemKind, PathList};

use crate::app::{PyTTYApp, app, pane};
use crate::search::PyTTYSearchCase;
use crate::{c_string, log_err, read_bytes, read_str};

// ---- links --------------------------------------------------------------------------

/// The pointer the pane wants (`NSCursor`): a hand over a link, what the program asked for
/// (OSC 22), the arrow while the program has mouse reporting on, else the I-beam.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYMouseShape {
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
}

/// Pointer motion over a pane: with the link modifier (Cmd) held, underlines the link at
/// surface pixel (`x`, `y`); without it, removes the underline. Returns whether there is a
/// link there.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_hover(
    app: *mut PyTTYApp,
    pane: u64,
    x: f32,
    y: f32,
    held: bool,
) -> bool {
    let app = unsafe { self::app(app) };
    let pane = self::pane(pane);
    let cell = held
        .then(|| app.ws.session(pane).map(|s| s.cell_at(x, y)))
        .flatten();
    app.ws
        .set_hover(pane, cell)
        .is_some_and(|hit| hit.target.is_some())
}

/// The address of the link at (`x`, `y`), for a menu. NULL without a link, and for a file.
/// Owned (free with `pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_link_at(
    app: *mut PyTTYApp,
    pane: u64,
    x: f32,
    y: f32,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let pane = self::pane(pane);
    let cell = app.ws.session(pane).map(|s| s.cell_at(x, y));
    let hit = cell.and_then(|cell| app.ws.set_hover(pane, Some(cell)));
    app.ws.set_hover(pane, None);
    match hit.and_then(|hit| hit.target) {
        Some(LinkTarget::Url(url)) => crate::owned_string(&url),
        _ => std::ptr::null_mut(),
    }
}

/// A click with the link modifier held: opens the link at (`x`, `y`). The core starts the
/// program of a rule or the editor, or `OPEN_URL`, `OPEN_FILE` or `SHOW_IN_FILE_MANAGER`
/// follows. Returns false when there is no link; then the click is a normal one.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_open_link(
    app: *mut PyTTYApp,
    pane: u64,
    x: f32,
    y: f32,
) -> bool {
    let app = unsafe { self::app(app) };
    let pane = self::pane(pane);
    let Some(cell) = app.ws.session(pane).map(|s| s.cell_at(x, y)) else {
        return false;
    };
    app.ws.open_link(pane, Some(cell))
}

/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_mouse_shape(app: *mut PyTTYApp, pane: u64) -> PyTTYMouseShape {
    let shape = unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .map(|s| s.mouse_shape());
    match shape {
        Some(MouseShape::Default) | Some(MouseShape::Other) => PyTTYMouseShape::Default,
        Some(MouseShape::Pointer) => PyTTYMouseShape::Pointer,
        Some(MouseShape::Crosshair) => PyTTYMouseShape::Crosshair,
        Some(MouseShape::Wait) => PyTTYMouseShape::Wait,
        Some(MouseShape::Progress) => PyTTYMouseShape::Progress,
        Some(MouseShape::Help) => PyTTYMouseShape::Help,
        Some(MouseShape::NotAllowed) => PyTTYMouseShape::NotAllowed,
        Some(MouseShape::Grab) => PyTTYMouseShape::Grab,
        Some(MouseShape::Grabbing) => PyTTYMouseShape::Grabbing,
        Some(MouseShape::Move) => PyTTYMouseShape::Move,
        Some(MouseShape::ColResize) => PyTTYMouseShape::ColResize,
        Some(MouseShape::RowResize) => PyTTYMouseShape::RowResize,
        _ => PyTTYMouseShape::Text,
    }
}

/// Returns false and does nothing. The core starts the editor, and `OPEN_FILE` is only for
/// the system's default application: the function stays for a frontend that still calls it and
/// opens the file itself on false.
///
/// # Safety
/// Always safe: no argument is read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_open_file(
    app: *mut PyTTYApp,
    pane: u64,
    path: *const c_char,
    line: u32,
    column: u32,
) -> bool {
    let _ = (app, pane, path, line, column);
    false
}

// ---- input method -------------------------------------------------------------------

/// The IME composition, drawn by the renderer at the cursor: `text` with the caret at byte
/// `caret`; NULL ends it.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `text` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_preedit(
    app: *mut PyTTYApp,
    pane: u64,
    text: *const c_char,
    caret: usize,
) {
    let app = unsafe { self::app(app) };
    if let Some(session) = app.ws.session(self::pane(pane)) {
        let text = unsafe { read_str(text) }.filter(|t| !t.is_empty());
        session.set_preedit(text.map(|t| (t, caret.min(t.len()))));
    }
}

// ---- OSC 52 reads -------------------------------------------------------------------

/// Answers a `CLIPBOARD_READ` request: the clipboard's text, or NULL to refuse.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `text` is NULL or points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_answer_clipboard_read(
    app: *mut PyTTYApp,
    pane: u64,
    primary: bool,
    text: *const c_char,
    len: usize,
) {
    let app = unsafe { self::app(app) };
    let target = if primary {
        ClipboardTarget::Primary
    } else {
        ClipboardTarget::Standard
    };
    let text = (!text.is_null()).then(|| unsafe { read_bytes(text, len) });
    if let Some(session) = app.ws.session(self::pane(pane)) {
        session.answer_clipboard_read(target, text.as_deref());
    }
}

// ---- accessibility ------------------------------------------------------------------

/// The viewport as text for VoiceOver, offsets in UTF-16 units. Free with
/// `pytty_accessibility_text_free`.
#[repr(C)]
pub struct PyTTYAccessibilityText {
    /// UTF-8, one line per row.
    pub text: *const c_char,
    pub line_starts: *const usize,
    pub line_count: usize,
    /// -1 when the cursor is not in view.
    pub cursor: i64,
    /// -1 without a visible selection.
    pub selection_start: i64,
    pub selection_length: i64,
}

#[repr(C)]
struct OwnedText {
    c: PyTTYAccessibilityText,
    text: CString,
    line_starts: Vec<usize>,
}

/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_accessibility_text(
    app: *mut PyTTYApp,
    pane: u64,
) -> *mut PyTTYAccessibilityText {
    let app = unsafe { self::app(app) };
    let Some(session) = app.ws.session(self::pane(pane)) else {
        return std::ptr::null_mut();
    };
    let a = session.accessibility_text();
    let text = c_string(&a.text);
    let line_starts = a.line_starts_utf16;
    let (selection_start, selection_length) = a
        .selection_utf16
        .map_or((-1, -1), |r| (r.start as i64, (r.end - r.start) as i64));
    let mut owned = Box::new(OwnedText {
        c: PyTTYAccessibilityText {
            text: std::ptr::null(),
            line_starts: std::ptr::null(),
            line_count: line_starts.len(),
            cursor: a.cursor_utf16.map_or(-1, |c| c as i64),
            selection_start,
            selection_length,
        },
        text,
        line_starts,
    });
    owned.c.text = owned.text.as_ptr();
    owned.c.line_starts = owned.line_starts.as_ptr();
    Box::into_raw(owned).cast()
}

/// # Safety
/// `text` comes from `pytty_app_accessibility_text` (or is NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_accessibility_text_free(text: *mut PyTTYAccessibilityText) {
    if !text.is_null() {
        // SAFETY: `c` is the first field of a boxed `OwnedText`.
        drop(unsafe { Box::from_raw(text.cast::<OwnedText>()) });
    }
}

/// Changes whenever the visible text may have changed: compare after frames to post
/// accessibility value-changed notifications.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_content_generation(app: *mut PyTTYApp, pane: u64) -> u64 {
    unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .map_or(0, |s| s.content_generation())
}

// ---- session restore ---------------------------------------------------------------

/// Remembers where a window is (points, screen coordinates) for session restore.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_window_frame(
    app: *mut PyTTYApp,
    window: u64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) {
    unsafe { self::app(app) }.ws.set_window_frame(
        WindowId::from_raw(window),
        WindowFrame {
            x,
            y,
            width,
            height,
        },
    );
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PyTTYWindowFrame {
    pub valid: bool,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Where a restored window was.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_frame(
    app: *mut PyTTYApp,
    window: u64,
) -> PyTTYWindowFrame {
    unsafe { self::app(app) }
        .ws
        .window_frame(WindowId::from_raw(window))
        .map_or(PyTTYWindowFrame::default(), |f| PyTTYWindowFrame {
            valid: true,
            x: f.x,
            y: f.y,
            width: f.width,
            height: f.height,
        })
}

/// The frame of the hotkey window `window` (0: before it exists) on a screen: `[hotkey]`
/// `position`, `height` and `width` (their defaults follow the position) by the core's rule
/// (`pytty_core::hotkey_frame`). Rows and columns are the cells of the window's font (the
/// font of `hotkey.profile` at the window's zoom) at `scale` device pixels per point, with
/// the padding. `work` is the visible part of the screen (without the menu bar and the
/// Dock) and `screen` the whole screen, in points with the origin at the top left (y grows
/// down): flip AppKit rectangles before and after the call. The result is in the same
/// coordinates; `valid` is always true.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_hotkey_frame(
    app: *mut PyTTYApp,
    window: u64,
    work: PyTTYWindowFrame,
    screen: PyTTYWindowFrame,
    scale: f32,
) -> PyTTYWindowFrame {
    use pytty_core::hotkey_frame::{Cells, Frame, hotkey_frame, hotkey_lengths};

    let ws = &unsafe { self::app(app) }.ws;
    let window = (window != 0).then(|| WindowId::from_raw(window));
    let font = ws.hotkey_font_config(window);
    let (width, height) = log_err("fonts", pytty_render::cell_metrics(&font, scale))
        .map_or((8, 16), |m| (m.cell_width, m.cell_height));
    // The renderer rounds the padding to device pixels on each side.
    let padding = 2 * (f32::from(ws.config().window.padding) * scale).round() as u32;
    let cells = Cells {
        width,
        height,
        extra_width: padding,
        extra_height: padding,
        scale: f64::from(scale),
    };
    let config = &ws.config().hotkey;
    let (height, width) = hotkey_lengths(config, cells);
    let frame = |f: PyTTYWindowFrame| Frame::new(f.x, f.y, f.width, f.height);
    let f = hotkey_frame(config.position, height, width, frame(work), frame(screen));
    PyTTYWindowFrame {
        valid: true,
        x: f.x,
        y: f.y,
        width: f.width,
        height: f.height,
    }
}

/// A window shown normally (`pytty_app_set_window_state`, `pytty_app_window_state`).
pub const PYTTY_WINDOW_NORMAL: u32 = 0;
/// A maximized window.
pub const PYTTY_WINDOW_MAXIMIZED: u32 = 1;
/// A full screen window.
pub const PYTTY_WINDOW_FULLSCREEN: u32 = 2;

/// Remembers how a window is shown (`PYTTY_WINDOW_*`) for session restore. Full screen and
/// maximized are states: the frame (`pytty_app_set_window_frame`) keeps the normal size.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_window_state(app: *mut PyTTYApp, window: u64, state: u32) {
    let state = match state {
        PYTTY_WINDOW_MAXIMIZED => WindowState::Maximized,
        PYTTY_WINDOW_FULLSCREEN => WindowState::Fullscreen,
        _ => WindowState::Normal,
    };
    unsafe { self::app(app) }
        .ws
        .set_window_state(WindowId::from_raw(window), state);
}

/// How a restored window was shown (`PYTTY_WINDOW_*`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_state(app: *mut PyTTYApp, window: u64) -> u32 {
    match unsafe { self::app(app) }
        .ws
        .window_state(WindowId::from_raw(window))
    {
        WindowState::Normal => PYTTY_WINDOW_NORMAL,
        WindowState::Maximized => PYTTY_WINDOW_MAXIMIZED,
        WindowState::Fullscreen => PYTTY_WINDOW_FULLSCREEN,
    }
}

/// Remembers that a window is minimized (`true`) or not, for session restore. Call it when
/// the state changes (`NSWindow.isMiniaturized`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_window_minimized(
    app: *mut PyTTYApp,
    window: u64,
    minimized: bool,
) {
    unsafe { self::app(app) }.ws.report_window_place(
        WindowId::from_raw(window),
        PlaceReport::Minimized(minimized),
    );
}

/// A restored window was minimized: minimize it again at its first show.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_minimized(app: *mut PyTTYApp, window: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .window_home(WindowId::from_raw(window))
        .is_some_and(|home| home.minimized)
}

/// Remembers the Space / workspace number of a window for relaunch restore (ADR 0028).
/// Pass a negative number to clear it (full screen, all Spaces, or unavailable).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_window_workspace(
    app: *mut PyTTYApp,
    window: u64,
    workspace: i64,
) {
    let workspace = u32::try_from(workspace).ok();
    unsafe { self::app(app) }.ws.report_window_place(
        WindowId::from_raw(window),
        PlaceReport::Workspace(workspace),
    );
}

/// The saved Space / workspace number of a restored window (only present after a relaunch,
/// ADR 0028); -1 when none.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_workspace(app: *mut PyTTYApp, window: u64) -> i64 {
    unsafe { self::app(app) }
        .ws
        .window_home(WindowId::from_raw(window))
        .and_then(|home| home.workspace)
        .map_or(-1, i64::from)
}

/// The frontend shows the spaces of a window: it has a control that selects a space. Call
/// it one time at start, before `pytty_app_restore_on_launch`. Without it, each window has
/// one space: the space actions are not available, their shortcuts go to the program, and
/// a restore puts all tabs of a window into one space.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_shows_spaces(app: *mut PyTTYApp, shows: bool) {
    unsafe { self::app(app) }.ws.set_shows_spaces(shows);
}

/// The frontend shows the machines above the spaces (`pytty_app_machines`, ADR 0037). Call it
/// one time at start, after `pytty_app_set_shows_spaces` and before a restore. It starts the
/// connections to the `[[hosts]]`. Without it all spaces are spaces of this computer.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_shows_machines(app: *mut PyTTYApp, shows: bool) {
    unsafe { self::app(app) }.ws.set_shows_machines(shows);
}

/// The width of the sidebar of a window in points: the width that the user set
/// (`pytty_app_set_sidebar_width`, also from a restore), else `[sidebar] width` (default 200).
/// Read it when the sidebar shows.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_width(app: *mut PyTTYApp, window: u64) -> u32 {
    unsafe { self::app(app) }
        .ws
        .sidebar_width(WindowId::from_raw(window))
}

/// Remembers the width of the sidebar of a window, in points, after the user dragged its
/// edge; the session saves it with the window. The core puts it in its limits (140 to 960):
/// read `pytty_app_sidebar_width` for the width to show. Returns false when nothing changed.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_sidebar_width(
    app: *mut PyTTYApp,
    window: u64,
    width: u32,
) -> bool {
    unsafe { self::app(app) }
        .ws
        .set_sidebar_width(WindowId::from_raw(window), width)
}

/// Where the divider between the spaces list and the agents list of the sidebar of a window
/// is: the share of the spaces list in the height of the sidebar, in parts of 1000 (100 to
/// 900). 0 until the user drags the divider: then put it below the last row of the
/// spaces list, with some empty room between them (Linux: five rows).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_split(app: *mut PyTTYApp, window: u64) -> u32 {
    unsafe { self::app(app) }
        .ws
        .sidebar_split(WindowId::from_raw(window))
        .unwrap_or(0)
}

/// Remembers the divider of the sidebar of a window after the user dragged it: the share of
/// the spaces list in parts of 1000. The core puts it in its limits (100 to 900): read
/// `pytty_app_sidebar_split` for the place to show. 0 puts the divider back to its place
/// with no drag. The session saves it with the window. Returns false when nothing changed.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_sidebar_split(
    app: *mut PyTTYApp,
    window: u64,
    share: u32,
) -> bool {
    unsafe { self::app(app) }
        .ws
        .set_sidebar_split(WindowId::from_raw(window), (share != 0).then_some(share))
}

/// At launch: reopens the last session from the state directory (`$XDG_STATE_HOME/pytty`)
/// when `[restore] enabled`. Returns how many windows came back (`WINDOW_OPENED` follows
/// for each); 0 means open a fresh window.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_restore_on_launch(app: *mut PyTTYApp) -> u32 {
    let app = unsafe { self::app(app) };
    log_err("restore session", app.ws.restore_on_launch()).map_or(0, |w| w.len() as u32)
}

/// Run the configured startup command once the initial windows are ready.
///
/// # Safety
/// `app` is a live `PyTTYApp` on the main thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_finish_startup(app: *mut PyTTYApp) {
    let app = unsafe { self::app(app) };
    log_err("startup command", app.ws.finish_startup());
}

/// On quit: saves the session for the next launch per `[restore]` (or removes the saved
/// one when restoring is off).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_save_on_quit(app: *mut PyTTYApp) {
    let app = unsafe { self::app(app) };
    log_err("save session", app.ws.save_on_quit());
}

/// Marks the hotkey window: it is not saved with the session (the hotkey opens a new one).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_hotkey_window(app: *mut PyTTYApp, window: u64) {
    unsafe { self::app(app) }
        .ws
        .set_hotkey_window(WindowId::from_raw(window));
}

/// Opens the hotkey window, marked as with `pytty_app_set_hotkey_window`: its session uses
/// `hotkey.profile`, and so do its later tabs. Returns its id, or 0 when the shell could not
/// start. `WINDOW_OPENED` and `LAYOUT_CHANGED` events follow.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_open_hotkey_window(app: *mut PyTTYApp) -> u64 {
    let app = unsafe { self::app(app) };
    log_err("open hotkey window", app.ws.open_hotkey_window()).map_or(0, WindowId::get)
}

// ---- Find in All Panes --------------------------------------------------------------

/// One pane's matches. Strings valid during the callback.
#[repr(C)]
pub struct PyTTYPaneMatches {
    pub pane: u64,
    pub tab: u64,
    pub window: u64,
    pub match_count: u64,
    /// The pane's whole history has been searched.
    pub complete: bool,
    /// The newest match's line (cut to some context), NULL without matches.
    pub preview: *const c_char,
    /// The match within `preview`, byte offsets.
    pub preview_start: usize,
    pub preview_end: usize,
}

pub type PyTTYPaneMatchesCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, matches: *const PyTTYPaneMatches)>;

fn emit_matches(
    results: Vec<pytty_core::workspace::PaneMatches>,
    callback: PyTTYPaneMatchesCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    for m in results {
        let preview = m.first_match_preview.as_ref().map(|p| c_string(&p.text));
        let (start, end) = m
            .first_match_preview
            .as_ref()
            .map_or((0, 0), |p| (p.range.start, p.range.end));
        let c = PyTTYPaneMatches {
            pane: m.pane.get(),
            tab: m.tab.get(),
            window: m.window.get(),
            match_count: m.match_count as u64,
            complete: m.complete,
            preview: preview.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            preview_start: start,
            preview_end: end,
        };
        // SAFETY: guaranteed by the callers' callers.
        unsafe { callback(userdata, &c) };
    }
}

/// Starts `pattern` in every pane (empty ends every search) and reports each pane's
/// matches so far; histories keep being searched in the background (`SEARCH_UPDATED`, then
/// `pytty_app_search_results`). An invalid regex returns false with an owned message.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `pattern` is a valid string; `callback` valid;
/// `error` NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_search_all(
    app: *mut PyTTYApp,
    pattern: *const c_char,
    regex: bool,
    case: PyTTYSearchCase,
    callback: PyTTYPaneMatchesCallback,
    userdata: *mut c_void,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let query = SearchQuery {
        pattern: unsafe { read_str(pattern) }.unwrap_or_default().to_owned(),
        regex,
        case: match case {
            PyTTYSearchCase::Smart => SearchCase::Smart,
            PyTTYSearchCase::Sensitive => SearchCase::Sensitive,
            PyTTYSearchCase::Insensitive => SearchCase::Insensitive,
        },
    };
    match app.ws.search_all(&query) {
        Ok(results) => {
            emit_matches(results, callback, userdata);
            true
        }
        // SAFETY: guaranteed by the caller.
        Err(err) => unsafe { crate::fail(error, &err.to_string()) },
    }
}

/// Every pane with an active search, as `pytty_app_search_all` reports them.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_search_results(
    app: *mut PyTTYApp,
    callback: PyTTYPaneMatchesCallback,
    userdata: *mut c_void,
) {
    emit_matches(
        unsafe { self::app(app) }.ws.search_results(),
        callback,
        userdata,
    );
}

/// Jumps to match `index` (0 is the newest) of a pane: selects its tab, focuses it,
/// `ACTIVATE_WINDOW` follows.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_reveal_match(
    app: *mut PyTTYApp,
    pane: u64,
    index: usize,
) -> bool {
    log_err(
        "reveal match",
        unsafe { self::app(app) }
            .ws
            .reveal_match(self::pane(pane), index),
    )
    .is_some()
}

// ---- quoting of dropped paths -------------------------------------------------------

/// The text to type for `count` files dropped on `pane` (`Workspace::dropped_paths`), owned
/// (free with `pytty_string_free`), without a trailing space. `*confirm` tells to show the
/// text and ask, then `pytty_app_paste_unchecked`; otherwise `pytty_app_paste`. Paths that
/// are NULL or not UTF-8 are skipped; NULL when none is left.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `paths` points to `count` strings (each NULL or
/// NUL-terminated); `confirm` is a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_dropped_paths(
    app: *mut PyTTYApp,
    pane: u64,
    paths: *const *const c_char,
    count: usize,
    confirm: *mut bool,
) -> *mut c_char {
    unsafe { *confirm = false };
    let app = unsafe { self::app(app) };
    let paths: Vec<&str> = (0..count)
        .filter_map(|i| unsafe { read_str(*paths.add(i)) })
        .collect();
    if paths.is_empty() {
        return std::ptr::null_mut();
    }
    let dropped = app.ws.dropped_paths(self::pane(pane), paths);
    unsafe { *confirm = dropped.confirm };
    crate::owned_string(&dropped.text)
}

/// Puts `count` files where the program in `pane` can read them, when the pane is on another
/// machine (`Workspace::send_files`). `PYTTY_EVENT_KIND_FILES_READY` or
/// `PYTTY_EVENT_KIND_FILES_FAILED` follows. False when there is nothing to send, because the
/// pane is on this computer: use `pytty_app_dropped_paths`. Paths that are NULL or not UTF-8
/// are skipped.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `paths` points to `count` strings (each NULL or
/// NUL-terminated).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_send_files(
    app: *mut PyTTYApp,
    pane: u64,
    paths: *const *const c_char,
    count: usize,
) -> bool {
    let app = unsafe { self::app(app) };
    let files = (0..count)
        .filter_map(|i| unsafe { read_str(*paths.add(i)) })
        .map(|path| FileToSend::Path(path.into()))
        .collect();
    app.ws.send_files(self::pane(pane), files)
}

/// Saves `len` bytes, such as an image on the clipboard, as a file `name` on the machine of
/// `pane`. The events of `pytty_app_send_files` follow.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `name` is a valid NUL-terminated string without a
/// `/`; `data` points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_send_data(
    app: *mut PyTTYApp,
    pane: u64,
    name: *const c_char,
    data: *const u8,
    len: usize,
) {
    let app = unsafe { self::app(app) };
    let Some(name) = unsafe { read_str(name) }.filter(|_| !data.is_null()) else {
        return;
    };
    let file = FileToSend::Data {
        name: name.to_owned(),
        data: unsafe { std::slice::from_raw_parts(data, len) }.to_vec(),
    };
    app.ws.send_files(self::pane(pane), vec![file]);
}

/// Paste Escaped (`PYTTY_EVENT_KIND_PASTE_ESCAPED_REQUESTED`): pastes `len` bytes of
/// clipboard text into `pane` as one argument, quoted for the shell as dropped paths are
/// (`Workspace::paste_escaped`). NULL when it pasted, or when the text is empty. Otherwise
/// nothing was typed: the result is the quoted text, owned (free with `pytty_string_free`).
/// Show `pytty_dropped_paths_warning` and `pytty_text_preview` of it, and when the user says
/// yes, give it to `pytty_app_paste_unchecked`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `text` points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_paste_escaped(
    app: *mut PyTTYApp,
    pane: u64,
    text: *const c_char,
    len: usize,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let text = unsafe { read_bytes(text, len) };
    match log_err("paste", app.ws.paste_escaped(self::pane(pane), &text)) {
        Some(QuotedPaste::NeedsConfirmation(quoted)) => crate::owned_string(&quoted),
        _ => std::ptr::null_mut(),
    }
}

// ---- insert path --------------------------------------------------------------------

/// What `pytty_app_insert_path_complete` gives for Tab or Right in the Insert Path list.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYPathCompletion {
    /// Nothing changes (`*text` is NULL).
    None,
    /// Set the filter text to `*text` (owned) and keep the list open.
    Query,
    /// Go into the folder `*text` (owned) with an empty filter.
    Folder,
}
/// What `pytty_app_insert_path_items` has for a folder.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYPathList {
    /// The folder is being read: call again after `PYTTY_EVENT_KIND_INSERT_PATH_READY`.
    Loading,
    /// The items went to the callback; none when nothing matches or the folder is empty.
    Ready,
    /// The folder cannot be listed: `*failure` has the text to show.
    Failed,
}

/// One row of the Insert Path list. `name` and `matched` valid during the callback.
#[repr(C)]
pub struct PyTTYPathItem {
    pub name: *const c_char,
    /// Tab or Right goes into it (a link to a folder is a folder).
    pub folder: bool,
    /// Character (Unicode scalar) indices of `name` that matched, ascending.
    pub matched: *const u32,
    pub matched_count: usize,
}

pub type PyTTYPathItemCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, item: *const PyTTYPathItem)>;

/// Insert Path (`PYTTY_UI_INSERT_PATH` for `pane`): the folder of the shell in `pane`, to
/// give to `pytty_app_insert_path_items`, owned (free with `pytty_string_free`). NULL when
/// there is no list: then `*reason` is the text to show at the cursor, owned (for example
/// "Needs a shell on this machine"), unless `reason` is NULL. Each start reads the folders
/// again. Call `pytty_app_insert_path_end` when the list closes.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `reason` is NULL or a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_insert_path_start(
    app: *mut PyTTYApp,
    pane: u64,
    reason: *mut *mut c_char,
) -> *mut c_char {
    if !reason.is_null() {
        unsafe { *reason = std::ptr::null_mut() };
    }
    let app = unsafe { self::app(app) };
    match app.ws.insert_path_start(self::pane(pane)) {
        // ponytail: lossy; a folder name that is not UTF-8 then fails to list.
        Ok(start) => crate::owned_string(&start.directory.to_string_lossy()),
        Err(why) => {
            if !reason.is_null() {
                unsafe { *reason = crate::owned_string(&why.to_string()) };
            }
            std::ptr::null_mut()
        }
    }
}

/// The Insert Path list of `pane` closed: the core forgets its folder
/// (`Workspace::insert_path_end`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_insert_path_end(app: *mut PyTTYApp, pane: u64) {
    unsafe { self::app(app) }
        .ws
        .insert_path_end(self::pane(pane));
}

/// The items of `directory` that match `query` for the Insert Path list of `pane`, best
/// first, to `callback` (`Workspace::insert_path_items`: folders first, names with a dot
/// only for a query with a dot, 500 at most). The first call for a folder starts to read it
/// on a worker thread and gives `PYTTY_PATH_LIST_LOADING`; call again after
/// `PYTTY_EVENT_KIND_INSERT_PATH_READY`. After that it only filters: call it on every
/// keystroke. For `PYTTY_PATH_LIST_FAILED`, `*failure` (when `failure` is not NULL) is the
/// text to show, owned. Tab or Right completes a file or enters a folder
/// (`pytty_app_insert_path_complete`), Left goes up (its parent).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `directory` and `query` are NULL or
/// NUL-terminated strings; `callback` valid; `failure` NULL or a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_insert_path_items(
    app: *mut PyTTYApp,
    pane: u64,
    directory: *const c_char,
    query: *const c_char,
    callback: PyTTYPathItemCallback,
    userdata: *mut c_void,
    failure: *mut *mut c_char,
) -> PyTTYPathList {
    if !failure.is_null() {
        unsafe { *failure = std::ptr::null_mut() };
    }
    let app = unsafe { self::app(app) };
    let directory = std::path::Path::new(unsafe { read_str(directory) }.unwrap_or_default());
    let query = unsafe { read_str(query) }.unwrap_or_default();
    match app.ws.insert_path_items(self::pane(pane), directory, query) {
        PathList::Loading => PyTTYPathList::Loading,
        PathList::Failed(reason) => {
            if !failure.is_null() {
                unsafe { *failure = crate::owned_string(&reason) };
            }
            PyTTYPathList::Failed
        }
        PathList::Ready(items) => {
            if let Some(callback) = callback {
                for item in items {
                    let name = c_string(&item.name);
                    let c = PyTTYPathItem {
                        name: name.as_ptr(),
                        folder: item.kind == PathItemKind::Folder,
                        matched: item.matched.as_ptr(),
                        matched_count: item.matched.len(),
                    };
                    // SAFETY: guaranteed by the caller.
                    unsafe { callback(userdata, &c) };
                }
            }
            PyTTYPathList::Ready
        }
    }
}

/// What Tab or Right does in the Insert Path list (`Workspace::insert_path_complete`):
/// completes from the start of the name (shell style) into the filter or enters a folder,
/// never committing a path (only Enter inserts). When the result is not
/// `PYTTY_PATH_COMPLETION_NONE` and `text` is not NULL, `*text` receives the new filter text
/// or folder path, owned (free with `pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `directory` and `query` are NULL or
/// NUL-terminated strings; `text` is NULL or a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_insert_path_complete(
    app: *mut PyTTYApp,
    directory: *const c_char,
    query: *const c_char,
    selected: usize,
    text: *mut *mut c_char,
) -> PyTTYPathCompletion {
    if !text.is_null() {
        unsafe { *text = std::ptr::null_mut() };
    }
    let app = unsafe { self::app(app) };
    let directory = std::path::Path::new(unsafe { read_str(directory) }.unwrap_or_default());
    let query = unsafe { read_str(query) }.unwrap_or_default();
    match app.ws.insert_path_complete(directory, query, selected) {
        PathCompletion::None => PyTTYPathCompletion::None,
        PathCompletion::Query(next) => {
            if !text.is_null() {
                unsafe { *text = crate::owned_string(&next) };
            }
            PyTTYPathCompletion::Query
        }
        PathCompletion::Folder(folder) => {
            if !text.is_null() {
                unsafe { *text = crate::owned_string(&folder.to_string_lossy()) };
            }
            PyTTYPathCompletion::Folder
        }
    }
}

/// Types `path`, which the user picked in the Insert Path list (Enter), at the cursor of
/// `pane`: relative to the folder of the shell when it is in it, quoted for the shell
/// (`Workspace::insert_path_commit`). NULL when it typed the path. Otherwise nothing was
/// typed: the result is the quoted text, owned (free with `pytty_string_free`). Show
/// `pytty_dropped_paths_warning` and `pytty_text_preview` of it, and when the user says
/// yes, give it to `pytty_app_paste_unchecked`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `path` is NULL or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_insert_path_commit(
    app: *mut PyTTYApp,
    pane: u64,
    path: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let Some(path) = (unsafe { read_str(path) }) else {
        return std::ptr::null_mut();
    };
    let path = std::path::Path::new(path);
    match log_err(
        "insert path",
        app.ws.insert_path_commit(self::pane(pane), path),
    ) {
        Some(QuotedPaste::NeedsConfirmation(quoted)) => crate::owned_string(&quoted),
        _ => std::ptr::null_mut(),
    }
}

/// `text` for a confirmation dialog (`pytty_core::shell_quote::preview`): control characters
/// visible, a long text cut in the middle. Owned (free with `pytty_string_free`); NULL when
/// `text` is NULL or not UTF-8.
///
/// # Safety
/// `text` is NULL or a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_text_preview(text: *const c_char) -> *mut c_char {
    unsafe { read_str(text) }.map_or(std::ptr::null_mut(), |t| {
        crate::owned_string(&pytty_core::shell_quote::preview(t))
    })
}

/// What a dialog says when `pytty_app_dropped_paths` set `*confirm` or
/// `pytty_app_paste_escaped` gave text to confirm. Owned (free with `pytty_string_free`).
#[unsafe(no_mangle)]
pub extern "C" fn pytty_dropped_paths_warning() -> *mut c_char {
    crate::owned_string(pytty_core::shell_quote::WARNING)
}

// ---- command palette ----------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYPaletteKind {
    Action,
    /// Opens a new tab with the profile.
    Profile,
    /// Switches to an open tab.
    Tab,
    /// Makes it the scheme for its appearance.
    ColorScheme,
    /// Goes to a pane of the activity list (`pytty_app_activity_items`).
    Pane,
}

/// One palette row. Strings and `matched` valid during the callback.
#[repr(C)]
pub struct PyTTYPaletteItem {
    /// Pass to `pytty_app_run_palette_item`.
    pub id: *const c_char,
    pub title: *const c_char,
    pub subtitle: *const c_char,
    /// `⇧⌘T`, NULL without a shortcut.
    pub shortcut: *const c_char,
    pub kind: PyTTYPaletteKind,
    /// Character (Unicode scalar) indices of `title` that matched, ascending.
    pub matched: *const u32,
    pub matched_count: usize,
    /// False for an action that cannot run now (`subtitle` tells why): draw it dimmed, and
    /// keep the palette open when it is chosen (`pytty_app_run_palette_item` does nothing).
    pub enabled: bool,
}

pub type PyTTYPaletteCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, item: *const PyTTYPaletteItem)>;

/// Every action, open tab, profile and colour scheme matching `query` (fuzzy, best first;
/// empty lists everything). Disabled actions come after every enabled item. Cheap: call it
/// on every keystroke.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `query` is a valid string; `callback` valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_palette_items(
    app: *mut PyTTYApp,
    query: *const c_char,
    callback: PyTTYPaletteCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let query = unsafe { read_str(query) }.unwrap_or_default();
    // SAFETY: guaranteed by the caller.
    unsafe { send_palette_items(app.ws.palette_items(query), callback, userdata) };
}

/// The activity list (`PYTTY_UI_ACTIVITY`): each pane that needs the user, failed, finished
/// or works, or that has desktop notifications that are still on the desktop, as palette
/// rows (kind `PYTTY_PALETTE_KIND_PANE`, id `pane:<id>` for `pytty_app_run_palette_item`,
/// which goes to the pane). Ordered by group, then by window, tab and pane; `query` filters
/// and ranks the titles as `pytty_app_palette_items` does. Without such panes: one disabled
/// row "No pane needs you" with an empty id. Call it again when
/// `pytty_app_activity_revision` changes.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `query` is a valid string; `callback` valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_activity_items(
    app: *mut PyTTYApp,
    query: *const c_char,
    callback: PyTTYPaletteCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let query = unsafe { read_str(query) }.unwrap_or_default();
    // SAFETY: guaranteed by the caller.
    unsafe { send_palette_items(app.ws.activity_items(query), callback, userdata) };
}

/// A number that changes each time the activity list can change. While the list shows,
/// compare it after `pytty_app_poll_events` and the handling of its events (which can
/// register notifications), and call `pytty_app_activity_items` again when it is different.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_activity_revision(app: *mut PyTTYApp) -> u64 {
    unsafe { self::app(app) }.ws.activity_revision()
}

/// Calls `callback` with each of `items`.
///
/// # Safety
/// `callback` is valid and accepts `userdata`.
unsafe fn send_palette_items(
    items: Vec<pytty_core::PaletteItem>,
    callback: unsafe extern "C" fn(userdata: *mut c_void, item: *const PyTTYPaletteItem),
    userdata: *mut c_void,
) {
    for item in items {
        let strings = [
            c_string(&item.id),
            c_string(&item.title),
            c_string(&item.subtitle),
        ];
        let shortcut = item.shortcut_label.as_deref().map(c_string);
        let c = PyTTYPaletteItem {
            id: strings[0].as_ptr(),
            title: strings[1].as_ptr(),
            subtitle: strings[2].as_ptr(),
            shortcut: shortcut.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            kind: match item.kind {
                pytty_core::palette::PaletteKind::Action => PyTTYPaletteKind::Action,
                pytty_core::palette::PaletteKind::Profile => PyTTYPaletteKind::Profile,
                pytty_core::palette::PaletteKind::Tab => PyTTYPaletteKind::Tab,
                pytty_core::palette::PaletteKind::ColorScheme => PyTTYPaletteKind::ColorScheme,
                pytty_core::palette::PaletteKind::Pane => PyTTYPaletteKind::Pane,
            },
            matched: item.matched.as_ptr(),
            matched_count: item.matched.len(),
            enabled: item.enabled,
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// Runs a palette item on the focused pane. False (logged) for an unknown id, and false
/// for a disabled action, which does nothing.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `id` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_run_palette_item(app: *mut PyTTYApp, id: *const c_char) -> bool {
    let app = unsafe { self::app(app) };
    let Some(id) = (unsafe { read_str(id) }) else {
        return false;
    };
    log_err("palette", app.ws.run_palette_item(id)).unwrap_or(false)
}

// ---- Close confirmation -----------------------------------------------------------------

/// What a confirmed close does.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYCloseAction {
    Pane,
    Tab,
    Window,
    Quit,
    QuitAndEndPrograms,
    /// Relaunch to Update.
    RelaunchToUpdate,
    /// Close Space: the space of the pane.
    Space,
}

/// A close waiting for the user (`SHOW_UI` with `PYTTY_UI_CONFIRM_CLOSE`). Strings valid
/// during the callback.
#[repr(C)]
pub struct PyTTYCloseRequest {
    pub action: PyTTYCloseAction,
    /// The pane the close was performed on.
    pub pane: u64,
    /// How many panes run programs that would end.
    pub busy_count: u32,
    /// Their foreground programs' names (`vim`), one per line, without duplicates; empty
    /// when none could be read.
    pub programs: *const c_char,
    /// Ready-to-show dialog heading, e.g. `"Close Window?"` or `"Quit and End Programs?"`.
    pub heading: *const c_char,
    /// Ready-to-show explanation naming the running programs and what happens to them.
    pub body: *const c_char,
    /// Ready-to-show destructive confirm button label, e.g. `"Close Window"` or `"Quit and End"`.
    pub confirm: *const c_char,
}

pub type PyTTYCloseRequestCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, request: *const PyTTYCloseRequest)>;

/// Whether quitting leaves programs running in the process daemon (`[restore] processes`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_keeps_programs(app: *mut PyTTYApp) -> bool {
    unsafe { self::app(app) }.ws.keeps_programs()
}

/// Remembers a core close request under a number for Swift (the core's id is opaque).
pub(crate) fn register_close_request(
    pending: &mut Vec<(u64, pytty_core::workspace::CloseRequestId)>,
    next: &mut u64,
    id: pytty_core::workspace::CloseRequestId,
) -> u64 {
    let number = *next;
    *next += 1;
    // The core forgets unanswered requests beyond 16; so do we.
    if pending.len() >= 16 {
        pending.remove(0);
    }
    pending.push((number, id));
    number
}

fn close_request_id(app: &PyTTYApp, request: u64) -> Option<pytty_core::workspace::CloseRequestId> {
    app.close_requests
        .iter()
        .find(|(n, _)| *n == request)
        .map(|&(_, id)| id)
}

/// Calls `callback` with close request `request` while it waits for an answer; returns
/// false (no call) when it is unknown or answered.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_close_request(
    app: *mut PyTTYApp,
    request: u64,
    callback: PyTTYCloseRequestCallback,
    userdata: *mut c_void,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else {
        return false;
    };
    let Some(id) = close_request_id(app, request) else {
        return false;
    };
    let (Some(r), Some(prompt)) = (app.ws.close_request(id), app.ws.close_prompt(id)) else {
        return false;
    };
    let action = match r.action {
        Action::CloseTab => PyTTYCloseAction::Tab,
        Action::CloseWindow => PyTTYCloseAction::Window,
        Action::Quit => PyTTYCloseAction::Quit,
        Action::QuitAndEndPrograms => PyTTYCloseAction::QuitAndEndPrograms,
        Action::RelaunchToUpdate => PyTTYCloseAction::RelaunchToUpdate,
        Action::CloseSpace => PyTTYCloseAction::Space,
        _ => PyTTYCloseAction::Pane,
    };
    let mut names: Vec<String> = Vec::new();
    for pane in &r.busy {
        let name = app
            .ws
            .session(*pane)
            .and_then(|s| s.foreground_process())
            .map(|p| p.name);
        if let Some(name) = name.filter(|n| !names.contains(n)) {
            names.push(name);
        }
    }
    let programs = c_string(&names.join("\n"));
    let heading = c_string(&prompt.heading);
    let body = c_string(&prompt.body);
    let confirm = c_string(prompt.confirm);
    let c = PyTTYCloseRequest {
        action,
        pane: r.pane.get(),
        busy_count: r.busy.len() as u32,
        programs: programs.as_ptr(),
        heading: heading.as_ptr(),
        body: body.as_ptr(),
        confirm: confirm.as_ptr(),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
    true
}

/// Answers close request `request`: close after all (`proceed`) or keep everything. A
/// confirmed quit emits `QUIT`, which needs no more asking. False when it is unknown.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_confirm_close(
    app: *mut PyTTYApp,
    request: u64,
    proceed: bool,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(id) = close_request_id(app, request) else {
        return false;
    };
    app.close_requests.retain(|(n, _)| *n != request);
    app.ws.confirm_close(id, proceed)
}

// ---- tmux tabs ----------------------------------------------------------------------

/// A pane's place in a tmux tab, in cells (`pane` 0: the whole tab, borders included).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PyTTYPaneCells {
    pub pane: u64,
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
}

pub type PyTTYPaneCellsCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, cells: *const PyTTYPaneCells)>;

/// For a tab showing a tmux window: the whole tab's size (returned) and each pane's cells as
/// tmux lays them out, one call each; between panes are tmux's one-cell borders. Views laid
/// out from it match tmux exactly. All zero (and no calls) for other tabs.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_tmux_cells(
    app: *mut PyTTYApp,
    tab: u64,
    callback: PyTTYPaneCellsCallback,
    userdata: *mut c_void,
) -> PyTTYPaneCells {
    let app = unsafe { self::app(app) };
    let Some(cells) = app.ws.tmux_cells(TabId::from_raw(tab)) else {
        return PyTTYPaneCells::default();
    };
    if let Some(callback) = callback {
        for (pane, r) in &cells.panes {
            let c = PyTTYPaneCells {
                pane: pane.get(),
                col: r.col,
                row: r.row,
                cols: r.cols,
                rows: r.rows,
            };
            // SAFETY: guaranteed by the caller.
            unsafe { callback(userdata, &c) };
        }
    }
    PyTTYPaneCells {
        pane: 0,
        col: 0,
        row: 0,
        cols: cells.cols,
        rows: cells.rows,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_space_actions_need_the_flag_of_the_frontend() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-spaces-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let config = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n";
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let raw = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(raw) };
        let pane = unsafe { crate::pytty_app_focused_pane(raw, window) };
        let spaces = |raw: *mut PyTTYApp| -> usize {
            let ws = &unsafe { app(raw) }.ws;
            ws.spaces(WindowId::from_raw(window)).unwrap().spaces.len()
        };

        assert!(!unsafe { crate::pytty_app_perform(raw, c"new_space".as_ptr(), pane) });
        assert_eq!(spaces(raw), 1);
        unsafe { pytty_app_set_shows_spaces(raw, true) };
        assert!(unsafe { crate::pytty_app_perform(raw, c"new_space".as_ptr(), pane) });
        assert_eq!(spaces(raw), 2);

        unsafe { crate::pytty_app_free(raw) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 0 is "no divider yet" in both directions.
    #[test]
    fn a_divider_of_0_is_below_the_last_space_row() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-split-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let config = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n";
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let raw = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(raw) };

        assert_eq!(unsafe { pytty_app_sidebar_split(raw, window) }, 0);
        assert!(unsafe { pytty_app_set_sidebar_split(raw, window, 2000) });
        assert_eq!(unsafe { pytty_app_sidebar_split(raw, window) }, 900);
        assert!(unsafe { pytty_app_set_sidebar_split(raw, window, 0) });
        assert_eq!(unsafe { pytty_app_sidebar_split(raw, window) }, 0);
        assert!(!unsafe { pytty_app_set_sidebar_split(raw, window, 0) });

        unsafe { crate::pytty_app_free(raw) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}
