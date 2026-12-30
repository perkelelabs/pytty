//! `PyTTYApp`: the core `Workspace` (windows, tabs, panes, sessions, config, actions).

use std::ffi::{c_char, c_void};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use pytty_core::{
    Action, Appearance, Direction, PaneId, PasteOutcome, SpawnOptions, SplitId, TabId, WindowId,
    Workspace,
};

use crate::{log_err, owned_string, read_bytes, read_str};

/// Called from any thread when there is work for the main thread: `pane` has new output
/// to draw (non-zero), or the app has events to poll (`pane` == 0). Must not call back into
/// the library; schedule `pytty_app_poll_events` / a redraw on the main thread instead.
pub type PyTTYNotifyCallback = Option<unsafe extern "C" fn(userdata: *mut c_void, pane: u64)>;

/// The app model. Opaque; main thread only.
pub struct PyTTYApp {
    pub(crate) ws: Workspace,
    /// Config problems found at startup, delivered with the first `pytty_app_poll_events`.
    pub(crate) startup_warnings: Vec<String>,
    /// The scripting socket (`pytty` CLI), once started.
    pub(crate) ipc: Option<pytty_ipc::Server>,
    /// The web page of `[web]` (docs/web.md); its files are in the resources of the app.
    pub(crate) web: pytty_web::Web,
    /// Ports of other machines on the loopback here, by the machine and its port.
    pub(crate) forwards: Vec<(String, u16, pytty_pty::tyttyy::PortForward)>,
    /// The conversations that a page shows (docs/read.md).
    pub(crate) readers: std::collections::HashMap<pytty_core::PaneId, pytty_read::Reader>,
    /// Close confirmations waiting for an answer, by the number Swift sees.
    pub(crate) close_requests: Vec<(u64, pytty_core::workspace::CloseRequestId)>,
    pub(crate) next_close_request: u64,
    /// The iTerm2 import the user is looking at, until applied.
    pub(crate) import_plan: Option<pytty_core::import::iterm2::ImportPlan>,
}

/// `userdata` is the caller's; it is only handed back to the callback.
pub(crate) struct SendPtr(pub(crate) *mut c_void);
// SAFETY: never dereferenced here; the caller promises the callback accepts it from any
// thread (documented on `PyTTYNotifyCallback`).
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

impl SendPtr {
    /// A method (not `.0`) so closures capture the whole `Send` wrapper.
    pub(crate) fn get(&self) -> *mut c_void {
        self.0
    }
}

/// Starts, on background threads, what the first window would otherwise wait for: the GPU
/// device and its pipelines (hundreds of ms with a cold shader cache) and the configured font
/// at `scale` (the display's backing scale factor). Call it right after `pytty_app_new`,
/// before any window exists.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_warm_up(app: *mut PyTTYApp, scale: f32) {
    let config = unsafe { self::app(app) }.ws.config();
    // The work goes on without the handle.
    drop(pytty_render::warm_up(
        &config.font_config(config.font.size),
        scale,
    ));
}

/// Immediately compresses scrollback for every session (e.g. on an OS memory warning).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_memory_pressure(app: *mut PyTTYApp) {
    unsafe { self::app(app) }.ws.compress_scrollback_now();
}

/// Creates the app: loads the config file (`config_path`, or the platform default when
/// NULL) and watches it for changes. Problems arrive as `PYTTY_EVENT_KIND_CONFIG_WARNING`
/// events. Free with `pytty_app_free`.
///
/// # Safety
/// `config_path` is NULL or a valid string; `notify` must be callable from any thread with
/// `userdata` until `pytty_app_free` returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_new(
    config_path: *const c_char,
    notify: PyTTYNotifyCallback,
    userdata: *mut c_void,
) -> *mut PyTTYApp {
    // SAFETY: guaranteed by the caller.
    let path = unsafe { read_str(config_path) }.map(PathBuf::from);
    let userdata = SendPtr(userdata);
    let notifier = Arc::new(move |what: pytty_core::Notify| {
        let pane = match what {
            pytty_core::Notify::Pane(pane) => pane.get(),
            pytty_core::Notify::Workspace => 0,
        };
        if let Some(notify) = notify {
            // SAFETY: guaranteed by the caller of `pytty_app_new`.
            unsafe { notify(userdata.get(), pane) };
        }
    });
    let mut helper_warning = install_ctty_helper();
    #[cfg_attr(target_os = "ios", allow(unused_mut))]
    let (mut ws, startup_warnings) = Workspace::load(path, notifier);
    #[cfg(not(target_os = "ios"))]
    {
        // Programs outlive the app in `tyttyy` when installed, falling back to `pytty-ptyd`.
        if let Some(daemon) = Workspace::find_process_daemon() {
            ws.enable_process_daemon(daemon);
        }
        ws.enable_local_tyttyy();
    }
    let startup_warnings = helper_warning
        .take()
        .into_iter()
        .chain(startup_warnings.iter().map(ToString::to_string))
        .collect();
    Box::into_raw(Box::new(PyTTYApp {
        ws,
        startup_warnings,
        ipc: None,
        web: pytty_web::Web::new(pytty_web::Options::default()),
        forwards: Vec::new(),
        readers: std::collections::HashMap::new(),
        close_requests: Vec::new(),
        next_close_request: 1,
        import_plan: None,
    }))
}

/// Inside `PyTTY.app`, every program starts through the bundled, signed exec helper
/// (`Contents/Helpers/pytty-ctty-exec`) that gives it its terminal as controlling terminal;
/// pytty-pty never writes its own copy to the temporary directory then. Outside a bundle
/// (`swift run`, tests) pytty-pty's copy is used. Done once per process; a problem comes back
/// as a startup warning.
#[cfg(target_os = "macos")]
fn install_ctty_helper() -> Option<String> {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    let mut warning = None;
    INSTALLED.call_once(|| {
        let exe = std::env::current_exe().ok();
        let contents = exe.as_deref().and_then(Path::parent).and_then(Path::parent);
        let Some(contents) = contents.filter(|c| c.file_name().is_some_and(|n| n == "Contents"))
        else {
            return;
        };
        let helper = contents.join("Helpers/pytty-ctty-exec");
        if let Err(err) = pytty_pty::set_ctty_helper(&helper) {
            warning = Some(format!(
                "{}: {err}. Ctrl-C and job control may not reach programs; reinstall PyTTY.",
                helper.display()
            ));
        }
    });
    warning
}

/// An app on iOS starts no programs: its terminals are of another machine.
#[cfg(not(target_os = "macos"))]
fn install_ctty_helper() -> Option<String> {
    None
}

/// Starts the scripting server for the `pytty` CLI (docs/scripting.md) at `socket_path`,
/// or the default location (`~/.local/state/pytty/ipc.sock`, `PYTTY_SOCKET`) when NULL.
/// Sessions started afterwards get `PYTTY_SOCKET`. Requests run in `pytty_app_poll_events`.
/// Returns false (logged) when the socket cannot be bound, e.g. another instance owns it.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `socket_path` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_start_ipc(
    app: *mut PyTTYApp,
    socket_path: *const c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let path = unsafe { read_str(socket_path) }.map(PathBuf::from);
    let server = match path {
        Some(path) => pytty_ipc::Server::start_at(path, &mut app.ws),
        None => pytty_ipc::Server::start(&mut app.ws),
    };
    match log_err("scripting socket", server) {
        Some(server) => {
            app.ipc = Some(server);
            true
        }
        None => false,
    }
}

/// Closes every window and hangs up every session. No notify calls after it returns.
///
/// # Safety
/// `app` comes from `pytty_app_new` and is not used afterwards. Free its surfaces first.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_free(app: *mut PyTTYApp) {
    if !app.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(app) });
    }
}

/// Shorthand for the `&mut PyTTYApp` every entry point needs.
///
/// # Safety
/// `app` is a live `PyTTYApp` used only from the main thread.
pub(crate) unsafe fn app<'a>(app: *mut PyTTYApp) -> &'a mut PyTTYApp {
    // SAFETY: guaranteed by the caller.
    unsafe { &mut *app }
}

pub(crate) fn pane(id: u64) -> PaneId {
    PaneId::from_raw(id)
}

/// Opens a window with one tab running the default profile, sized from the config.
/// Returns its id, or 0 when the shell could not start. `WINDOW_OPENED` and
/// `LAYOUT_CHANGED` events follow.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_open_window(app: *mut PyTTYApp) -> u64 {
    let app = unsafe { self::app(app) };
    log_err("open window", app.ws.open_window(None)).map_or(0, WindowId::get)
}

/// [`pytty_app_open_window`] with a terminal of the machine `host`, a `[[hosts]]` entry. The
/// new tabs of the window start there too, when the frontend shows machines
/// ([`pytty_app_set_shows_machines`]). Returns 0 when the machine does not answer: a
/// machine that starts can answer a moment later, so try again.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `host` is a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_open_window_on(app: *mut PyTTYApp, host: *const c_char) -> u64 {
    let app = unsafe { self::app(app) };
    let Some(host) = (unsafe { read_str(host) }) else {
        return 0;
    };
    let spawn = SpawnOptions {
        host: Some(host.to_owned()),
        ..SpawnOptions::default()
    };
    log_err("open window", app.ws.open_window_with(None, &spawn)).map_or(0, WindowId::get)
}

/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_close_window(app: *mut PyTTYApp, window: u64) {
    unsafe { self::app(app) }
        .ws
        .close_window(WindowId::from_raw(window));
}

/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_close_pane(app: *mut PyTTYApp, pane: u64) {
    unsafe { self::app(app) }.ws.close_pane(self::pane(pane));
}

/// The window holding `pane`, or 0.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_of(app: *mut PyTTYApp, pane: u64) -> u64 {
    unsafe { self::app(app) }
        .ws
        .window_of(self::pane(pane))
        .map_or(0, WindowId::get)
}

/// The focused pane of a window's active tab, or 0.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_focused_pane(app: *mut PyTTYApp, window: u64) -> u64 {
    unsafe { self::app(app) }
        .ws
        .focused_pane(WindowId::from_raw(window))
        .map_or(0, PaneId::get)
}

/// Native window focus (focus reports, hollow cursor).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_window_focused(
    app: *mut PyTTYApp,
    window: u64,
    focused: bool,
) {
    unsafe { self::app(app) }
        .ws
        .set_window_focused(WindowId::from_raw(window), focused);
}

/// Whether the user looks at `pane`: its window has the keyboard focus, its tab is selected
/// and it is the focused pane. A notification of a pane in view needs no desktop
/// notification.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_pane_in_view(app: *mut PyTTYApp, pane: u64) -> bool {
    unsafe { self::app(app) }.ws.pane_in_view(self::pane(pane))
}

/// The id to show a desktop notification about `pane` with, or 0 when the pane is gone
/// (show nothing then). A `WITHDRAW_NOTIFICATION` event names it again when the pane comes
/// into view or closes; `pytty_app_take_notifications` at quit.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_register_notification(app: *mut PyTTYApp, pane: u64) -> u64 {
    unsafe { self::app(app) }
        .ws
        .register_notification(self::pane(pane))
        .map_or(0, |id| id.get())
}

/// Focus a pane, selecting its tab. Returns whether the layout changed.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_focus_pane(app: *mut PyTTYApp, pane: u64) -> bool {
    unsafe { self::app(app) }.ws.focus_pane(self::pane(pane))
}

/// A tab was selected in the native tab bar.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_select_tab(app: *mut PyTTYApp, window: u64, tab: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .select_tab(WindowId::from_raw(window), TabId::from_raw(tab))
}

/// Sets the custom title of `tab`. NULL or an empty/whitespace-only string resets the
/// tab to follow its focused pane's title again. Returns whether anything changed.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `title` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_tab_title(
    app: *mut PyTTYApp,
    tab: u64,
    title: *const c_char,
) -> bool {
    let title = unsafe { read_str(title) }
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    unsafe { self::app(app) }
        .ws
        .set_tab_title(TabId::from_raw(tab), title)
}

/// Hold automatic tab ordering until the native tab drag ends or is cancelled.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_tab_dragging(
    app: *mut PyTTYApp,
    window: u64,
    dragging: bool,
) {
    unsafe { self::app(app) }
        .ws
        .set_tab_dragging(WindowId::from_raw(window), dragging);
}

/// Moves a tab (native tab drag, "Move Tab to New Window", "Merge All Windows") to
/// `window` at `index` (clamped); `window` 0 creates a new window. The tab becomes the
/// destination's active tab except for a reorder within an attention-ordered window.
/// Returns the destination window, or 0 for an unknown tab or
/// window. `LAYOUT_CHANGED` follows for both windows, plus `WINDOW_OPENED` /
/// `WINDOW_CLOSED` as needed.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_tab(
    app: *mut PyTTYApp,
    tab: u64,
    window: u64,
    index: usize,
) -> u64 {
    let window = (window != 0).then(|| WindowId::from_raw(window));
    unsafe { self::app(app) }
        .ws
        .move_tab_to(TabId::from_raw(tab), window, index)
        .map_or(0, WindowId::get)
}

/// A side of a pane.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYDirection {
    Left,
    Right,
    Up,
    Down,
}

/// A pane dragged by its title bar and dropped on `target`: it moves to that side of
/// `target`, sharing its space (other tabs and windows included; a pinned pane is
/// unpinned). False when it cannot (same pane, a pinned target, tmux panes).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_pane(
    app: *mut PyTTYApp,
    pane: u64,
    target: u64,
    side: PyTTYDirection,
) -> bool {
    let side = match side {
        PyTTYDirection::Left => Direction::Left,
        PyTTYDirection::Right => Direction::Right,
        PyTTYDirection::Up => Direction::Up,
        PyTTYDirection::Down => Direction::Down,
    };
    unsafe { self::app(app) }
        .ws
        .move_pane(PaneId::from_raw(pane), PaneId::from_raw(target), side)
}

/// Divider drag: the first child's share of the split, clamped by the core.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_split_ratio(
    app: *mut PyTTYApp,
    split: u64,
    ratio: f32,
) -> bool {
    unsafe { self::app(app) }
        .ws
        .set_split_ratio(SplitId::from_raw(split), ratio)
}

/// Follow the system appearance (`[light_theme]` when light).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_appearance(app: *mut PyTTYApp, dark: bool) {
    let appearance = if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    unsafe { self::app(app) }.ws.set_appearance(appearance);
}

/// Window padding in points from the config.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_padding(app: *mut PyTTYApp) -> f32 {
    f32::from(unsafe { self::app(app) }.ws.config().window.padding)
}

/// Background opacity from `[window] opacity` (0.0 to 1.0). Below 1.0 the frontend makes
/// its windows translucent with a blur behind the terminal.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_opacity(app: *mut PyTTYApp) -> f32 {
    unsafe { self::app(app) }
        .ws
        .config()
        .window
        .opacity
        .clamp(0.0, 1.0)
}

/// `[window] blur`: blur what is behind translucent windows.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_window_blur(app: *mut PyTTYApp) -> bool {
    unsafe { self::app(app) }.ws.config().window.blur
}

// ---- actions ------------------------------------------------------------------------

/// An action as a menu shows it. Strings are valid only during the callback.
#[repr(C)]
pub struct PyTTYActionInfo {
    /// Stable id, e.g. "split:right".
    pub id: *const c_char,
    pub title: *const c_char,
    /// First bound shortcut: the character it types ("t", "]") or a W3C code name
    /// ("ArrowLeft", "F11", "Enter"); NULL when unbound.
    pub key: *const c_char,
    /// `PyTTYMods` bits of that shortcut.
    pub mods: u16,
    pub enabled: bool,
    pub checked: bool,
}

pub type PyTTYActionCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, info: *const PyTTYActionInfo)>;

/// Calls `callback` for every action, with its state for `pane` (0: no pane, everything
/// pane-related disabled). Used to build menus.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_actions(
    app: *mut PyTTYApp,
    pane: u64,
    callback: PyTTYActionCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    for info in app.ws.actions(self::pane(pane)) {
        // SAFETY: guaranteed by the caller.
        unsafe { emit_action(Some(&info), callback, userdata) };
    }
}

/// Calls `callback` for every row of the broadcast chooser of `pane`, top to bottom
/// (`PYTTY_UI_BROADCAST_CHOOSER`): actions with their titles and their state for the pane
/// (`checked`: in effect now). A row with a NULL `id` is a separator. Show them as a menu
/// and perform the pick on the pane (`pytty_app_perform`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_broadcast_choices(
    app: *mut PyTTYApp,
    pane: u64,
    callback: PyTTYActionCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    for choice in app.ws.broadcast_choices(self::pane(pane)) {
        // SAFETY: guaranteed by the caller.
        unsafe { emit_action(choice.as_ref(), callback, userdata) };
    }
}

/// Hands one action (`None`: a separator, all NULL) to `callback`.
///
/// # Safety
/// `callback` is valid for `userdata`.
unsafe fn emit_action(
    info: Option<&pytty_core::ActionInfo>,
    callback: unsafe extern "C" fn(userdata: *mut c_void, info: *const PyTTYActionInfo),
    userdata: *mut c_void,
) {
    let id = info.map(|i| crate::c_string(&i.id));
    let title = info.map(|i| crate::c_string(&i.title));
    let chord = info.and_then(|i| i.shortcuts.first());
    let key = chord.map(|c| crate::c_string(&c.key_name()));
    let ptr = |s: &Option<std::ffi::CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
    let c = PyTTYActionInfo {
        id: ptr(&id),
        title: ptr(&title),
        key: ptr(&key),
        mods: chord.map_or(0, |c| c.mods.bits()),
        enabled: info.is_some_and(|i| i.enabled),
        checked: info.is_some_and(|i| i.checked),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

#[repr(C)]
#[derive(Default)]
pub struct PyTTYActionState {
    /// False for an unknown id.
    pub known: bool,
    pub enabled: bool,
    pub checked: bool,
}

/// Enabled / checked state of one action for `pane` (menu validation).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `id` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_action_state(
    app: *mut PyTTYApp,
    id: *const c_char,
    pane: u64,
) -> PyTTYActionState {
    let app = unsafe { self::app(app) };
    let Some(action) = unsafe { read_str(id) }.and_then(|id| id.parse::<Action>().ok()) else {
        return PyTTYActionState::default();
    };
    let info = app.ws.action_info(action, self::pane(pane));
    PyTTYActionState {
        known: true,
        enabled: info.enabled,
        checked: info.checked,
    }
}

/// Performs an action by id with `pane` as the target. Returns whether it did anything;
/// results that need platform UI arrive as events.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `id` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_perform(
    app: *mut PyTTYApp,
    id: *const c_char,
    pane: u64,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(id) = (unsafe { read_str(id) }) else {
        return false;
    };
    log_err(id, app.ws.perform_id(id, self::pane(pane))).unwrap_or(false)
}

// ---- clipboard and selection -----------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYPasteOutcome {
    Pasted,
    /// The text could run commands: ask, then `pytty_app_paste_unchecked`.
    NeedsConfirmation,
}

/// Pastes clipboard / dropped text (bracketed paste, unsafe control bytes stripped).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `text` points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_paste(
    app: *mut PyTTYApp,
    pane: u64,
    text: *const c_char,
    len: usize,
) -> PyTTYPasteOutcome {
    let app = unsafe { self::app(app) };
    let text = unsafe { read_bytes(text, len) };
    match log_err("paste", app.ws.paste(self::pane(pane), &text)) {
        Some(PasteOutcome::NeedsConfirmation) => PyTTYPasteOutcome::NeedsConfirmation,
        _ => PyTTYPasteOutcome::Pasted,
    }
}

/// Pastes without the safety check (after the user confirmed).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `text` points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_paste_unchecked(
    app: *mut PyTTYApp,
    pane: u64,
    text: *const c_char,
    len: usize,
) {
    let app = unsafe { self::app(app) };
    let text = unsafe { read_bytes(text, len) };
    log_err("paste", app.ws.paste_unchecked(self::pane(pane), &text));
}

/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_has_selection(app: *mut PyTTYApp, pane: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .is_some_and(|s| s.has_selection())
}

/// The selected text (owned, free with `pytty_string_free`), or NULL without a selection.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_selection_text(app: *mut PyTTYApp, pane: u64) -> *mut c_char {
    unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .and_then(|s| s.selected_text())
        .filter(|t| !t.is_empty())
        .map_or(std::ptr::null_mut(), |t| owned_string(&t))
}

/// Whether the pane's cursor blinks right now; run a blink timer only while true.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_cursor_blinking(app: *mut PyTTYApp, pane: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .is_some_and(|s| s.cursor_blinking())
}

/// Monotonic counter that advances when typing, focus or cursor movement forces a blinking
/// cursor back to visible; frontends restart their blink timer when it changes.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_cursor_blink_epoch(app: *mut PyTTYApp, pane: u64) -> u64 {
    unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .map_or(0, |s| s.cursor_blink_epoch())
}

/// Blink timer tick: show (`on`) or hide the cursor.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_cursor_blink_on(app: *mut PyTTYApp, pane: u64, on: bool) {
    if let Some(s) = unsafe { self::app(app) }.ws.session(self::pane(pane)) {
        s.set_cursor_blink_on(on);
    }
}

/// Whether the docked composer is open for `pane`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_composer_open(app: *mut PyTTYApp, pane: u64) -> bool {
    unsafe { self::app(app) }.ws.composer_open(self::pane(pane))
}

/// Set whether the docked composer is open for `pane` (keeping any non-empty draft).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_composer_open(app: *mut PyTTYApp, pane: u64, open: bool) {
    unsafe { self::app(app) }
        .ws
        .set_composer_open(self::pane(pane), open);
}

/// The unsent composer draft stored for `pane` (owned, free with `pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_composer_draft(app: *mut PyTTYApp, pane: u64) -> *mut c_char {
    owned_string(
        unsafe { self::app(app) }
            .ws
            .composer_draft(self::pane(pane)),
    )
}

/// Update the unsent composer draft stored for `pane`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `text` points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_composer_draft(
    app: *mut PyTTYApp,
    pane: u64,
    text: *const c_char,
    len: usize,
) {
    let app = unsafe { self::app(app) };
    let text = unsafe { read_bytes(text, len) };
    app.ws.set_composer_draft(self::pane(pane), text);
}

/// Sends composed multi-line text to `pane`, optionally submitting with Enter, then clears
/// its draft and closes the composer for `pane`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `text` points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_send_composer(
    app: *mut PyTTYApp,
    pane: u64,
    text: *const c_char,
    len: usize,
    submit: bool,
) -> bool {
    let app = unsafe { self::app(app) };
    let text = unsafe { read_bytes(text, len) };
    log_err(
        "send_composer",
        app.ws.send_composer(self::pane(pane), &text, submit),
    )
    .is_some()
}
