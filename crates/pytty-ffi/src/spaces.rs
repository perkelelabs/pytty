//! Spaces, the sidebar, the agents list and navigation mode (ADR 0030 to ADR 0032): the
//! reads of the sidebar rows and the calls of their clicks, menus and drags.

use std::ffi::{CString, c_char, c_void};
use std::sync::{Arc, LazyLock};

use pytty_core::{
    AgentIcon, AgentPaneRow, AgentPaneState, AgentsHeading, AgentsListRow, AgentsSort, MachineLink,
    PaneId, ProjectIcon, SidebarItem, SpaceId, TabId, Unavailable, WindowId,
};

use crate::app::{PyTTYApp, app, pane};
use crate::event::PyTTYProgramState;
use crate::lists::PyTTYListItemCallback;
use crate::snapshot::{PyTTYTabSnapshot, Tabs, tabs};
use crate::surface::rgb;
use crate::{c_string, owned_string, read_str};

/// The kind of a space's project favicon (`PyTTYSpaceSnapshot::icon_kind`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYProjectIconKind {
    /// No favicon for this space.
    None,
    /// An SVG file (`icon_bytes`..`icon_len` are UTF-8 SVG bytes).
    Svg,
    /// Unpremultiplied RGBA pixels (`icon_width` x `icon_height`, `icon_len == width * height * 4`).
    Pixels,
}

/// A space of a window (`pytty_app_spaces`).
#[repr(C)]
pub struct PyTTYSpaceSnapshot {
    pub id: u64,
    /// The name for people: the name that the user gave, else the directory of its first tab.
    pub name: *const c_char,
    /// The name that the user gave; NULL when `name` follows the directory.
    pub custom_name: *const c_char,
    /// Its machine (`pytty_app_machines`); NULL for this computer. The spaces list shows the
    /// spaces with the machine of the space on screen.
    pub machine: *const c_char,
    /// The index of its active tab in `tabs`.
    pub active_tab: usize,
    pub tabs: *const PyTTYTabSnapshot,
    pub tab_count: usize,
    /// The favicon of the project of the space, if all its tabs are in one git repository that
    /// has one. Valid until `pytty_spaces_free`.
    pub icon_kind: PyTTYProjectIconKind,
    pub icon_width: u32,
    pub icon_height: u32,
    pub icon_bytes: *const u8,
    pub icon_len: usize,
}

/// The kind, the width, the height and the bytes of the favicon of a space.
fn project_icon(icon: Option<&ProjectIcon>) -> (PyTTYProjectIconKind, u32, u32, Option<&[u8]>) {
    match icon {
        None => (PyTTYProjectIconKind::None, 0, 0, None),
        Some(ProjectIcon::Svg(bytes)) => (PyTTYProjectIconKind::Svg, 0, 0, Some(bytes)),
        Some(ProjectIcon::Pixels {
            width,
            height,
            rgba,
        }) => (PyTTYProjectIconKind::Pixels, *width, *height, Some(rgba)),
    }
}

/// All spaces of a window, in their order (`pytty_app_spaces`).
#[repr(C)]
pub struct PyTTYWindowSpaces {
    pub id: u64,
    /// The index of the space on screen: `pytty_app_snapshot` has its tabs.
    pub active_space: usize,
    pub spaces: *const PyTTYSpaceSnapshot,
    pub space_count: usize,
}

/// The C view plus the storage it points into. `c` must stay first: the pointer handed out
/// is a pointer to it.
#[repr(C)]
struct Owned {
    c: PyTTYWindowSpaces,
    spaces: Vec<PyTTYSpaceSnapshot>,
    names: Vec<(CString, Option<CString>)>,
    machines: Vec<Option<CString>>,
    icons: Vec<Option<Arc<ProjectIcon>>>,
    tabs: Vec<Tabs>,
}

/// All spaces of a window with their tabs and split trees, also the tabs of the spaces that
/// do not show (`Workspace::spaces`), or NULL for an unknown window. A frontend keeps the
/// views of the tabs and panes that it lists. Free with `pytty_spaces_free`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_spaces(
    app: *mut PyTTYApp,
    window: u64,
) -> *mut PyTTYWindowSpaces {
    let app = unsafe { self::app(app) };
    let Some(all) = app.ws.spaces(WindowId::from_raw(window)) else {
        return std::ptr::null_mut();
    };
    let names: Vec<(CString, Option<CString>)> = all
        .spaces
        .iter()
        .map(|s| (c_string(&s.name), s.custom_name.as_deref().map(c_string)))
        .collect();
    let machines: Vec<Option<CString>> = all
        .spaces
        .iter()
        .map(|s| s.machine.as_deref().map(c_string))
        .collect();
    let icons: Vec<Option<Arc<ProjectIcon>>> = all.spaces.iter().map(|s| s.icon.clone()).collect();
    let tabs: Vec<Tabs> = all.spaces.iter().map(|s| tabs(&s.tabs)).collect();
    let spaces: Vec<PyTTYSpaceSnapshot> = all
        .spaces
        .iter()
        .zip(&names)
        .zip(&machines)
        .zip(&icons)
        .zip(&tabs)
        .map(|((((space, (name, custom)), machine), icon), tabs)| {
            let (icon_kind, icon_width, icon_height, icon) = project_icon(icon.as_deref());
            PyTTYSpaceSnapshot {
                id: space.id.get(),
                name: name.as_ptr(),
                custom_name: custom.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                machine: machine.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                active_tab: space.active_tab,
                tabs: tabs.c.as_ptr(),
                tab_count: tabs.c.len(),
                icon_kind,
                icon_width,
                icon_height,
                icon_bytes: icon.map_or(std::ptr::null(), <[u8]>::as_ptr),
                icon_len: icon.map_or(0, <[u8]>::len),
            }
        })
        .collect();
    let owned = Box::new(Owned {
        c: PyTTYWindowSpaces {
            id: all.id.get(),
            active_space: all.active_space,
            spaces: spaces.as_ptr(),
            space_count: spaces.len(),
        },
        spaces,
        names,
        machines,
        icons,
        tabs,
    });
    Box::into_raw(owned).cast()
}

/// # Safety
/// `spaces` comes from `pytty_app_spaces` (or is NULL) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_spaces_free(spaces: *mut PyTTYWindowSpaces) {
    if !spaces.is_null() {
        // SAFETY: it points to the `c` field at offset 0 of a boxed `Owned`.
        drop(unsafe { Box::from_raw(spaces.cast::<Owned>()) });
    }
}

/// A number that changes each time a space changes: a space opens, closes, moves, gets a
/// name or shows, or a tab moves to another space. Compare it after
/// `pytty_app_poll_events` and the handling of its events, and read the spaces again when
/// it is different.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_spaces_revision(app: *mut PyTTYApp) -> u64 {
    unsafe { self::app(app) }.ws.spaces_revision()
}

/// Whether `window` shows its sidebar: while navigation mode is on there, else the override
/// of Show Sidebar (`toggle_sidebar`), else with two or more spaces. Never in the hotkey
/// window and before `pytty_app_set_shows_spaces`. Read it again at `LAYOUT_CHANGED`, at
/// `SIDEBAR_NAVIGATION` and when `pytty_app_spaces_revision` changes.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_shown(app: *mut PyTTYApp, window: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .sidebar_shown(WindowId::from_raw(window))
}

/// The connection to a machine (`PyTTYMachineRow`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYMachineLink {
    /// This computer: no connection.
    Here,
    Connected,
    /// The first attempt did not end yet.
    Connecting,
    /// The machine does not answer. The core tries again until it does.
    Offline,
    /// The machine is there, but refuses the connection. The core tries again.
    Refused,
}

/// A row of the machines list (`pytty_app_machines`). Strings valid during the callback.
#[repr(C)]
pub struct PyTTYMachineRow {
    /// The name for `pytty_app_select_machine`; NULL for this computer.
    pub machine: *const c_char,
    /// The name for people: for this computer its host name.
    pub name: *const c_char,
    /// The space on screen is a space of this machine.
    pub active: bool,
    pub link: PyTTYMachineLink,
    /// Why the last connection attempt failed, while disconnected; NULL when none.
    pub error: *const c_char,
    /// The most urgent state of its spaces in the window.
    pub state: PyTTYProgramState,
}

pub type PyTTYMachineCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, row: *const PyTTYMachineRow)>;

/// Calls `callback` for each row of the machines list of `window` (`Workspace::machines`,
/// ADR 0037): this computer first. No row when there is only this computer, in the hotkey
/// window and before `pytty_app_set_shows_machines`: hide the list then. Read it again when
/// `pytty_app_agent_panes_revision` changes.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_machines(
    app: *mut PyTTYApp,
    window: u64,
    callback: PyTTYMachineCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    for row in app.ws.machines(WindowId::from_raw(window)) {
        let machine = row.machine.as_deref().map(c_string);
        let name = c_string(&row.name);
        let error = row.error.as_deref().map(c_string);
        let raw = PyTTYMachineRow {
            machine: machine.as_ref().map_or(std::ptr::null(), |m| m.as_ptr()),
            name: name.as_ptr(),
            active: row.active,
            link: match row.link {
                MachineLink::Here => PyTTYMachineLink::Here,
                MachineLink::Connected => PyTTYMachineLink::Connected,
                MachineLink::Connecting => PyTTYMachineLink::Connecting,
                MachineLink::Offline => PyTTYMachineLink::Offline,
                MachineLink::Refused => PyTTYMachineLink::Refused,
            },
            error: error.as_ref().map_or(std::ptr::null(), |e| e.as_ptr()),
            state: program_state(row.state),
        };
        // SAFETY: guaranteed by the caller; the strings live until the callback returns.
        unsafe { callback(userdata, &raw) };
    }
}

/// A click on a row of the machines list (`Workspace::select_machine`): `window` shows the
/// space of `machine` (NULL: this computer) that it showed last, or a new one. Call
/// `pytty_app_end_sidebar_navigation` first. False when it showed already, and when the
/// machine needs a new tab and does not answer (`PYTTY_EVENT_KIND_MACHINE_UNREACHABLE`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `machine` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_select_machine(
    app: *mut PyTTYApp,
    window: u64,
    machine: *const c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let machine = unsafe { read_str(machine) };
    app.ws
        .select_machine(WindowId::from_raw(window), machine)
        .unwrap_or(false)
}

fn program_state(state: Option<AgentPaneState>) -> PyTTYProgramState {
    match state {
        None => PyTTYProgramState::None,
        Some(AgentPaneState::Blocked) => PyTTYProgramState::Blocked,
        Some(AgentPaneState::Error) => PyTTYProgramState::Error,
        Some(AgentPaneState::Done) => PyTTYProgramState::Done,
        Some(AgentPaneState::Working) => PyTTYProgramState::Working,
        Some(AgentPaneState::Idle) => PyTTYProgramState::Idle,
        Some(AgentPaneState::Unknown) => PyTTYProgramState::Unknown,
    }
}

/// The status icon of the row of `space` in `window`: the most urgent state of the panes of
/// its tabs (not the pinned panes). `PYTTY_PROGRAM_STATE_NONE` when no pane reports a state.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_space_state(
    app: *mut PyTTYApp,
    window: u64,
    space: u64,
) -> PyTTYProgramState {
    let ws = &unsafe { self::app(app) }.ws;
    program_state(ws.space_state(WindowId::from_raw(window), SpaceId::from_raw(space)))
}

/// The state in words for people ("Needs you", "Working", "Idle"), as the activity list and
/// the agents list say it (`AgentPaneState::title`); static, never free it. NULL for
/// `PYTTY_PROGRAM_STATE_NONE`.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_program_state_title(state: PyTTYProgramState) -> *const c_char {
    static TITLES: LazyLock<[CString; 6]> = LazyLock::new(|| STATES.map(|s| c_string(s.title())));
    state_index(state).map_or(std::ptr::null(), |i| TITLES[i].as_ptr())
}

/// The symbol at the left edge of a row, as in herdr (`AgentPaneState::symbol`): `×`
/// Blocked, `!` Error, `✓` Done, `●` Working, `○` Idle, `·` Unknown. Static, never free
/// it. NULL for `PYTTY_PROGRAM_STATE_NONE`.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_program_state_symbol(state: PyTTYProgramState) -> *const c_char {
    static SYMBOLS: LazyLock<[CString; 6]> = LazyLock::new(|| STATES.map(|s| c_string(s.symbol())));
    state_index(state).map_or(std::ptr::null(), |i| SYMBOLS[i].as_ptr())
}

const STATES: [AgentPaneState; 6] = [
    AgentPaneState::Blocked,
    AgentPaneState::Error,
    AgentPaneState::Done,
    AgentPaneState::Working,
    AgentPaneState::Idle,
    AgentPaneState::Unknown,
];

/// The index of `state` in `STATES`; `None` for `PYTTY_PROGRAM_STATE_NONE`.
fn state_index(state: PyTTYProgramState) -> Option<usize> {
    STATES.iter().position(|&s| program_state(Some(s)) == state)
}

pub type PyTTYPaneIdCallback = Option<unsafe extern "C" fn(userdata: *mut c_void, pane: u64)>;

/// Calls `callback` with each pane of the tabs of `space`, tab by tab, without the pinned
/// panes. Nothing when the space is gone.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_panes_of_space(
    app: *mut PyTTYApp,
    space: u64,
    callback: PyTTYPaneIdCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    for pane in unsafe { self::app(app) }
        .ws
        .panes_of_space(SpaceId::from_raw(space))
    {
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, pane.get()) };
    }
}

/// The place of `pane` for people: "Tab 3", "Tab 1 of logs" when its window has two or more
/// spaces, with " in window 2" when two or more windows are open, "Pinned" for a pinned
/// pane. A question about a pane in a space or a tab that does not show names it with this
/// text. Owned (`pytty_string_free`); NULL when the pane is gone.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_pane_place(app: *mut PyTTYApp, pane: u64) -> *mut c_char {
    unsafe { self::app(app) }
        .ws
        .pane_place(self::pane(pane))
        .map_or(std::ptr::null_mut(), |place| owned_string(&place))
}

/// The title of `pane` as that of a tab, for a frontend that shows each pane of a split tab
/// as a tab of its own (iOS). Owned (`pytty_string_free`); NULL when the pane is gone.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_pane_tab_title(app: *mut PyTTYApp, pane: u64) -> *mut c_char {
    unsafe { self::app(app) }
        .ws
        .pane_tab_title(self::pane(pane))
        .map_or(std::ptr::null_mut(), |title| owned_string(&title))
}

/// A reason as its text for people (owned, `pytty_string_free`), NULL for none.
fn reason(why: Option<Unavailable>) -> *mut c_char {
    why.map_or(std::ptr::null_mut(), |why| owned_string(&why.to_string()))
}

/// A click on a space row: the space shows in its window (`LAYOUT_CHANGED`). Call
/// `pytty_app_end_sidebar_navigation` first. False when it showed already or is gone.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_select_space(app: *mut PyTTYApp, space: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .select_space(SpaceId::from_raw(space))
}

/// The answer of the rename field (`PYTTY_UI_RENAME_SPACE`): the name of `space`. NULL or
/// an empty name follows the directory of its first tab again. False when nothing changed.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `name` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_rename_space(
    app: *mut PyTTYApp,
    space: u64,
    name: *const c_char,
) -> bool {
    let name = unsafe { read_str(name) }.map(str::to_owned);
    unsafe { self::app(app) }
        .ws
        .rename_space(SpaceId::from_raw(space), name)
}

/// The pane that gets the focus when `space` shows (the focused pane of its active tab), or
/// 0 when it is gone. Perform an action of the context menu of a row on it, for example
/// `close_space` or `rename_space`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_space_pane(app: *mut PyTTYApp, space: u64) -> u64 {
    unsafe { self::app(app) }
        .ws
        .space_pane(SpaceId::from_raw(space))
        .map_or(0, PaneId::get)
}

/// Why `space` cannot move by `delta` places (Move Up with -1, Move Down with 1): owned text
/// for people ("The space is first"), or NULL when it can.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_space_unavailable(
    app: *mut PyTTYApp,
    space: u64,
    delta: i32,
) -> *mut c_char {
    let ws = &unsafe { self::app(app) }.ws;
    reason(ws.move_space_unavailable(SpaceId::from_raw(space), delta as isize))
}

/// Move Up (-1) and Move Down (1) of a row: `space` moves by `delta` places, at most to an
/// end. The space on screen stays. False when `pytty_app_move_space_unavailable` gives a
/// reason.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_space_by(
    app: *mut PyTTYApp,
    space: u64,
    delta: i32,
) -> bool {
    unsafe { self::app(app) }
        .ws
        .move_space_by(SpaceId::from_raw(space), delta as isize)
}

/// A drop of the row of `space` on the row `index` of the same window: the space takes that
/// place (clamped to the end). The space on screen stays. False when nothing changed.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_space_to(
    app: *mut PyTTYApp,
    space: u64,
    index: usize,
) -> bool {
    unsafe { self::app(app) }
        .ws
        .move_space_to(SpaceId::from_raw(space), index)
}

/// Why `tab` cannot move to `space` (owned text for people, for example "Not for a tmux
/// tab"), or NULL when it can. The tab can be in another window. A space row is a drop
/// target for a tab only when this is NULL.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_tab_to_space_unavailable(
    app: *mut PyTTYApp,
    tab: u64,
    space: u64,
) -> *mut c_char {
    let ws = &unsafe { self::app(app) }.ws;
    reason(ws.move_tab_to_space_unavailable(TabId::from_raw(tab), SpaceId::from_raw(space)))
}

/// Moves `tab` to the end of `space`, also from another window, and makes it the active tab
/// there. The window of `space` shows the same space as before. A space left with no tabs
/// closes, and so does a window. False when `pytty_app_move_tab_to_space_unavailable` gives
/// a reason. `LAYOUT_CHANGED` follows for both windows.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_tab_to_space(
    app: *mut PyTTYApp,
    tab: u64,
    space: u64,
) -> bool {
    unsafe { self::app(app) }
        .ws
        .move_tab_to_space(TabId::from_raw(tab), SpaceId::from_raw(space))
}

/// Marks `tab` as a favorite, on all computers of the cluster. False when the tab is gone.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_tab_favorite(
    app: *mut PyTTYApp,
    tab: u64,
    favorite: bool,
) -> bool {
    let ws = &mut unsafe { self::app(app) }.ws;
    ws.set_tab_favorite(TabId::from_raw(tab), favorite)
}

/// Why `tab` cannot move to `machine` (a name of `pytty_app_machines`, NULL for this computer) in
/// `window` (owned text for people), or NULL when it can. A tab with a program needs a move
/// command here or on another member of the cluster (ADR 0038).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `machine` is NULL or a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_tab_to_machine_unavailable(
    app: *mut PyTTYApp,
    tab: u64,
    window: u64,
    machine: *const c_char,
) -> *mut c_char {
    let ws = &unsafe { self::app(app) }.ws;
    let machine = unsafe { crate::read_str(machine) };
    let (tab, window) = (TabId::from_raw(tab), WindowId::from_raw(window));
    reason(ws.move_tab_to_machine_unavailable(tab, window, machine))
}

/// What to ask the user before the move of `tab` to `machine`, because it ends a program that
/// works (owned text), or NULL when there is nothing to ask.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `machine` is NULL or a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_tab_to_machine_question(
    app: *mut PyTTYApp,
    tab: u64,
    machine: *const c_char,
) -> *mut c_char {
    let ws = &unsafe { self::app(app) }.ws;
    let machine = unsafe { crate::read_str(machine) };
    ws.move_tab_to_machine_question(TabId::from_raw(tab), machine)
        .map_or(std::ptr::null_mut(), |text| c_string(&text).into_raw())
}

/// Moves `tab` to `machine`: to `space`, or with 0 to the space there with the name of its
/// space, which can be new. It takes some seconds: `PYTTY_EVENT_KIND_TAB_MOVE` says how it
/// goes. False when `pytty_app_move_tab_to_machine_unavailable` gives a reason.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `machine` is NULL or a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_tab_to_machine(
    app: *mut PyTTYApp,
    tab: u64,
    window: u64,
    machine: *const c_char,
    space: u64,
) -> bool {
    let ws = &mut unsafe { self::app(app) }.ws;
    let machine = unsafe { crate::read_str(machine) };
    let space = (space != 0).then(|| SpaceId::from_raw(space));
    let (tab, window) = (TabId::from_raw(tab), WindowId::from_raw(window));
    ws.move_tab_to_machine(tab, window, machine, space)
}

/// A click on an agent row: `pane` gets the focus, its space and its tab show, and
/// `ACTIVATE_WINDOW` brings its window to the front (also the hotkey window). Call
/// `pytty_app_end_sidebar_navigation` first. False when the pane is gone.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_activate_pane(app: *mut PyTTYApp, pane: u64) -> bool {
    unsafe { self::app(app) }.ws.activate_pane(self::pane(pane))
}

// ---- agents list ----------------------------------------------------------------------

/// The icon of an agent program (`AgentIcon`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYAgentIcon {
    Antigravity,
    Claude,
    Codex,
    Copilot,
    Cursor,
    Gemini,
    OpenCode,
    Pi,
    Other,
}

fn agent_icon(icon: AgentIcon) -> PyTTYAgentIcon {
    match icon {
        AgentIcon::Antigravity => PyTTYAgentIcon::Antigravity,
        AgentIcon::Claude => PyTTYAgentIcon::Claude,
        AgentIcon::Codex => PyTTYAgentIcon::Codex,
        AgentIcon::Copilot => PyTTYAgentIcon::Copilot,
        AgentIcon::Cursor => PyTTYAgentIcon::Cursor,
        AgentIcon::Gemini => PyTTYAgentIcon::Gemini,
        AgentIcon::OpenCode => PyTTYAgentIcon::OpenCode,
        AgentIcon::Pi => PyTTYAgentIcon::Pi,
        AgentIcon::Other => PyTTYAgentIcon::Other,
    }
}

fn core_agent_icon(icon: PyTTYAgentIcon) -> AgentIcon {
    match icon {
        PyTTYAgentIcon::Antigravity => AgentIcon::Antigravity,
        PyTTYAgentIcon::Claude => AgentIcon::Claude,
        PyTTYAgentIcon::Codex => AgentIcon::Codex,
        PyTTYAgentIcon::Copilot => AgentIcon::Copilot,
        PyTTYAgentIcon::Cursor => AgentIcon::Cursor,
        PyTTYAgentIcon::Gemini => AgentIcon::Gemini,
        PyTTYAgentIcon::OpenCode => AgentIcon::OpenCode,
        PyTTYAgentIcon::Pi => AgentIcon::Pi,
        PyTTYAgentIcon::Other => AgentIcon::Other,
    }
}

/// The 24x24 single-colour (`currentColor`) SVG of `icon`. Static, never free it.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_agent_icon_svg(icon: PyTTYAgentIcon) -> *const c_char {
    static SVGS: LazyLock<[CString; AgentIcon::ALL.len()]> =
        LazyLock::new(|| AgentIcon::ALL.map(|icon| c_string(icon.svg())));
    SVGS[core_agent_icon(icon) as usize].as_ptr()
}

/// The kind of a row of the agents list (`PyTTYAgentPaneRow::kind`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYAgentRowKind {
    /// An agent pane.
    Agent,
    /// In the grouped order of `pytty_app_agents_list` only: the name of a space above its
    /// agent panes. It is no agent pane: navigation mode skips it. A click on it shows its
    /// space: `pytty_app_activate_pane` with `pytty_app_space_pane(space)`. `pane` and `tab`
    /// are 0, `name` and `subtitle` are empty, `state` is `PYTTY_PROGRAM_STATE_NONE` (no
    /// icon), and `heading` and `accessible_label` are its title.
    Heading,
}

/// One row of the agents list. Strings valid during the callback.
#[repr(C)]
pub struct PyTTYAgentPaneRow {
    pub pane: u64,
    pub window: u64,
    /// The space of its tab; 0 for a pinned pane, and for the heading of the pinned panes.
    pub space: u64,
    /// Its tab; 0 for a pinned pane, which shows in each tab of its window.
    pub tab: u64,
    /// The location or tab label. In the priority order of `pytty_app_agents_list` with two
    /// or more spaces or another window: `<space> <tab number>` or `Pinned` in the current
    /// window, with `Win <number> - ` before it for another normal window (`Win <number> - Tab
    /// <tab number>` when that window has one space) and `Hotkey Window - ` for the hotkey
    /// window; the task title is in `title`. In the grouped order (and in priority with one
    /// space in the current window), an agent row has `<tab number> <tab name>` (the user-set
    /// tab title or directory basename, or the title alone without a directory; or `Tab <tab
    /// number>` in priority when `<tab name>` repeats the agent program name and a distinct
    /// `title` exists), or the title of a pinned pane in grouped; a heading row has its title.
    pub heading: *const c_char,
    /// The optional task title from `pytty_app_agents_list`: the program title of the pane
    /// when it adds information beyond the agent program name (empty titles, the agent program
    /// name, and `Claude Code` for `claude` are suppressed). In the priority order with a
    /// compact location, it falls back to the tab name (or the title of a pinned pane) when
    /// that differs from the shown space name and is not redundant with the agent program
    /// name. NULL when the row has no distinct task title.
    pub title: *const c_char,
    /// The name of the agent program.
    pub name: *const c_char,
    /// The icon; `PYTTY_PROGRAM_STATE_UNKNOWN` has none.
    pub state: PyTTYProgramState,
    /// The OSC 21337 label, NULL without one.
    pub label: *const c_char,
    /// The last line: `name`, with ` · <label>` when there is a label.
    pub subtitle: *const c_char,
    /// The state in words (`pytty_program_state_title`; for an unknown state the label),
    /// NULL when there is none.
    pub state_text: *const c_char,
    /// The accessible label: `<name>, <state>, <place>`, with the whole place of the pane
    /// also under a heading row.
    pub accessible_label: *const c_char,
    /// The program needs the user (`AgentPaneState::needs_attention`: blocked, error or
    /// done): show the row in bold. `false` for a heading row.
    pub attention: bool,
    /// An agent row or a heading row.
    pub kind: PyTTYAgentRowKind,
    /// The icon of the agent program (`PYTTY_AGENT_ICON_OTHER` for a heading row).
    pub icon: PyTTYAgentIcon,
}

pub type PyTTYAgentPaneRowCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, row: *const PyTTYAgentPaneRow)>;

/// Calls `callback` with the agent row `row`, whose first line is `heading` and whose
/// second line is `title`.
///
/// # Safety
/// `callback` is valid.
unsafe fn call_agent_row(
    callback: unsafe extern "C" fn(*mut c_void, *const PyTTYAgentPaneRow),
    userdata: *mut c_void,
    row: &AgentPaneRow,
    heading: &str,
    title: Option<&str>,
) {
    let ptr = |s: &Option<CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
    let agent = &row.agent;
    let heading = c_string(heading);
    let title = title.map(c_string);
    let name = c_string(&agent.name);
    let label = agent.label.as_deref().map(c_string);
    let subtitle = c_string(&agent.subtitle());
    let state_text = agent.state_text().map(c_string);
    let accessible = c_string(&row.accessible_label());
    let c = PyTTYAgentPaneRow {
        pane: row.pane.get(),
        window: row.window.get(),
        space: row.space.map_or(0, SpaceId::get),
        tab: row.tab.map_or(0, TabId::get),
        heading: heading.as_ptr(),
        title: ptr(&title),
        name: name.as_ptr(),
        state: program_state(Some(agent.state)),
        label: ptr(&label),
        subtitle: subtitle.as_ptr(),
        state_text: ptr(&state_text),
        accessible_label: accessible.as_ptr(),
        attention: agent.state.needs_attention(),
        kind: PyTTYAgentRowKind::Agent,
        icon: agent_icon(agent.icon()),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// Calls `callback` with the heading row `heading`.
///
/// # Safety
/// `callback` is valid.
unsafe fn call_heading_row(
    callback: unsafe extern "C" fn(*mut c_void, *const PyTTYAgentPaneRow),
    userdata: *mut c_void,
    heading: &AgentsHeading,
) {
    let title = c_string(&heading.title);
    let empty = c_string("");
    let c = PyTTYAgentPaneRow {
        pane: 0,
        window: heading.window.get(),
        space: heading.space.map_or(0, SpaceId::get),
        tab: 0,
        heading: title.as_ptr(),
        title: std::ptr::null(),
        name: empty.as_ptr(),
        state: program_state(None),
        label: std::ptr::null(),
        subtitle: empty.as_ptr(),
        state_text: std::ptr::null(),
        accessible_label: title.as_ptr(),
        attention: false,
        kind: PyTTYAgentRowKind::Heading,
        icon: PyTTYAgentIcon::Other,
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// Calls `callback` with each row of the agents list of `window` as the sidebar shows it:
/// the agent panes of `[sidebar] agents_scope` and `pytty_app_agents_sort`, and in the
/// grouped order a heading row (`PYTTY_AGENT_ROW_KIND_HEADING`) before the rows of each
/// space; the agent rows under it do not repeat the space. The row of
/// `pytty_app_sidebar_navigation` is an index in this list. It never asks the PTY. Read the
/// rows again when `pytty_app_agent_panes_revision` changes.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_agents_list(
    app: *mut PyTTYApp,
    window: u64,
    callback: PyTTYAgentPaneRowCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    let ws = &unsafe { self::app(app) }.ws;
    for row in ws.agents_list(WindowId::from_raw(window)) {
        match &row {
            // SAFETY: guaranteed by the caller.
            AgentsListRow::Agent(row) => unsafe {
                call_agent_row(callback, userdata, row, &row.heading, row.title.as_deref());
            },
            // SAFETY: guaranteed by the caller.
            AgentsListRow::Heading(heading) => unsafe {
                call_heading_row(callback, userdata, heading);
            },
        }
    }
}

/// The order of the agents list of a window (`pytty_app_agents_sort`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYAgentsSort {
    /// Grouped: the order of the windows, spaces and tabs.
    Spaces,
    /// Priority: the panes that need the user first.
    Priority,
}

/// The order of the agents list of `window`: the order that the user chose there with the
/// action `toggle_agents_sort`, else `[sidebar] agents_sort`. Read it with the rows, for a
/// label that shows the order.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_agents_sort(app: *mut PyTTYApp, window: u64) -> PyTTYAgentsSort {
    match unsafe { self::app(app) }
        .ws
        .agents_sort(WindowId::from_raw(window))
    {
        AgentsSort::Spaces => PyTTYAgentsSort::Spaces,
        AgentsSort::Priority => PyTTYAgentsSort::Priority,
    }
}

/// The text of the sort label of the agents list (`AgentsSort::label`): `grouped` or
/// `priority`. Static, never free it.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_agents_sort_label(sort: PyTTYAgentsSort) -> *const c_char {
    static GROUPED: LazyLock<CString> = LazyLock::new(|| c_string(AgentsSort::Spaces.label()));
    static PRIORITY: LazyLock<CString> = LazyLock::new(|| c_string(AgentsSort::Priority.label()));
    match sort {
        PyTTYAgentsSort::Spaces => GROUPED.as_ptr(),
        PyTTYAgentsSort::Priority => PRIORITY.as_ptr(),
    }
}

/// A number that changes each time the agents list can change, the spaces included
/// (`pytty_app_spaces_revision`). Compare it after `pytty_app_poll_events` and the handling
/// of its events, and read the rows again when it is different. It changes at each title
/// change of a pane: set only what changed in a row.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_agent_panes_revision(app: *mut PyTTYApp) -> u64 {
    unsafe { self::app(app) }.ws.agent_panes_revision()
}

// ---- navigation mode ------------------------------------------------------------------

/// The list of the row that navigation mode selects.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYSidebarItemKind {
    /// A row of the spaces list: `id` is a space.
    Space,
    /// A row of the agents list: `id` is a pane.
    AgentPane,
    /// A row of the machines list: `id` is its index in the rows of `pytty_app_machines`.
    Machine,
}

/// The selection of navigation mode in a window (`pytty_app_sidebar_navigation`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PyTTYSidebarNavigation {
    /// The mode is on in the window; the other fields are 0 when it is off.
    pub on: bool,
    pub kind: PyTTYSidebarItemKind,
    /// The space or the pane of the selected row, or the index of the machine.
    pub id: u64,
    /// The index of the selected row in its list: in the spaces of `pytty_app_spaces`, or
    /// in the rows of `pytty_app_agents_list` (heading rows included).
    pub row: usize,
}

/// The selection of navigation mode in `window`. Read it again at
/// `PYTTY_EVENT_KIND_SIDEBAR_NAVIGATION`: draw it, and tell it to the screen reader.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_navigation(
    app: *mut PyTTYApp,
    window: u64,
) -> PyTTYSidebarNavigation {
    let ws = &unsafe { self::app(app) }.ws;
    let off = PyTTYSidebarNavigation {
        on: false,
        kind: PyTTYSidebarItemKind::Space,
        id: 0,
        row: 0,
    };
    let Some(navigation) = ws.sidebar_navigation(WindowId::from_raw(window)) else {
        return off;
    };
    let (kind, id) = match navigation.item {
        SidebarItem::Machine(row) => (PyTTYSidebarItemKind::Machine, row as u64),
        SidebarItem::Space(space) => (PyTTYSidebarItemKind::Space, space.get()),
        SidebarItem::AgentPane(pane) => (PyTTYSidebarItemKind::AgentPane, pane.get()),
    };
    PyTTYSidebarNavigation {
        on: true,
        kind,
        id,
        row: navigation.row,
    }
}

/// Ends navigation mode where the window is now, if it is on: the space and the pane on
/// screen stay. Call it at a click on a row of the sidebar, before the click shows the row.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_end_sidebar_navigation(app: *mut PyTTYApp) {
    unsafe { self::app(app) }.ws.end_sidebar_navigation();
}

// ---- look -----------------------------------------------------------------------------

/// The colours (0xRRGGBB) and the font size of the sidebar (`pytty_app_sidebar_look`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PyTTYSidebarLook {
    pub background: u32,
    pub foreground: u32,
    /// Text of less importance.
    pub dim: u32,
    /// The background of a selected row.
    pub selected: u32,
    /// The text of a selected row.
    pub selected_foreground: u32,
    /// The colours of the state symbols.
    pub blocked: u32,
    pub error: u32,
    pub done: u32,
    pub working: u32,
    pub idle: u32,
    pub unknown: u32,
    /// `[font] size` in points.
    pub font_size: f32,
}

/// The look of the sidebar (`Workspace::sidebar_look`), as a new pane with no profile of its
/// own has it: the colours of the appearance and of `default_profile`, and the size of
/// `[font]`, with no window zoom. Each state colour and `dim` have a contrast ratio of 3:1
/// or more with `background`. The family is `pytty_app_sidebar_font_family`. Read both
/// again at `PYTTY_EVENT_KIND_CONFIG_RELOADED` and after `pytty_app_set_appearance`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_look(app: *mut PyTTYApp) -> PyTTYSidebarLook {
    let look = unsafe { self::app(app) }.ws.sidebar_look();
    PyTTYSidebarLook {
        background: rgb(look.background),
        foreground: rgb(look.foreground),
        dim: rgb(look.dim),
        selected: rgb(look.selected),
        selected_foreground: rgb(look.selected_foreground),
        blocked: rgb(look.blocked),
        error: rgb(look.error),
        done: rgb(look.done),
        working: rgb(look.working),
        idle: rgb(look.idle),
        unknown: rgb(look.unknown),
        font_size: look.font_size,
    }
}

/// The colour (0xRRGGBB) of `icon` in the sidebar (`SidebarLook::agent_icon_color`):
/// the brand colour of the program when it has one, else the foreground colour, both with
/// contrast against the sidebar background.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_agent_icon_color(
    app: *mut PyTTYApp,
    icon: PyTTYAgentIcon,
) -> u32 {
    let look = unsafe { self::app(app) }.ws.sidebar_look();
    rgb(look.agent_icon_color(core_agent_icon(icon)))
}

/// The font family of the sidebar, `[font] family` (owned); NULL: the monospace font of the
/// platform.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_font_family(app: *mut PyTTYApp) -> *mut c_char {
    unsafe { self::app(app) }
        .ws
        .sidebar_look()
        .font_family
        .as_deref()
        .map_or(std::ptr::null_mut(), owned_string)
}

/// Calls `callback` with the path of each font file resolved from `[font] files` (expanding
/// directories via `pytty_text::font_files`), so the macOS frontend can register them for
/// the process before resolving the sidebar font. Strings are valid during the callback.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sidebar_font_files(
    app: *mut PyTTYApp,
    callback: PyTTYListItemCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    let config = unsafe { self::app(app) }.ws.config();
    let paths = config.font_config(config.font.size).font_files;
    for file in pytty_text::font_files(&paths) {
        let Some(s) = file.to_str() else { continue };
        let c = c_string(s);
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, c.as_ptr()) };
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::CStr;

    use super::*;
    use crate::event::{PyTTYEvent, PyTTYEventKind, PyTTYUi};

    fn text(s: *const c_char) -> Option<String> {
        (!s.is_null()).then(|| unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned())
    }

    /// Reads and frees an owned string.
    fn owned(s: *mut c_char) -> Option<String> {
        let found = text(s);
        unsafe { crate::pytty_string_free(s) };
        found
    }

    /// A space as the test reads it: id, name, custom name, tab ids.
    type Row = (u64, String, Option<String>, Vec<u64>);

    /// The spaces of `window`, and the space on screen.
    fn spaces(app: *mut PyTTYApp, window: u64) -> (Vec<Row>, usize) {
        let raw = unsafe { pytty_app_spaces(app, window) };
        let all = unsafe { &*raw };
        let spaces = unsafe { std::slice::from_raw_parts(all.spaces, all.space_count) };
        let rows = spaces
            .iter()
            .map(|s| {
                let tabs = unsafe { std::slice::from_raw_parts(s.tabs, s.tab_count) };
                assert!(s.active_tab < s.tab_count);
                let tabs = tabs.iter().map(|t| t.id).collect();
                (s.id, text(s.name).unwrap(), text(s.custom_name), tabs)
            })
            .collect();
        let active = all.active_space;
        unsafe { pytty_spaces_free(raw) };
        (rows, active)
    }

    unsafe extern "C" fn collect_ui(userdata: *mut c_void, event: *const PyTTYEvent) {
        let out = unsafe { &mut *userdata.cast::<Vec<(i32, u64)>>() };
        let e = unsafe { &*event };
        if e.kind == PyTTYEventKind::ShowUi {
            out.push((e.code, e.count));
        }
    }

    fn poll_ui(app: *mut PyTTYApp) -> Vec<(i32, u64)> {
        let mut out: Vec<(i32, u64)> = Vec::new();
        unsafe { crate::pytty_app_poll_events(app, Some(collect_ui), (&raw mut out).cast()) };
        out
    }

    unsafe extern "C" fn collect_pane(userdata: *mut c_void, pane: u64) {
        unsafe { &mut *userdata.cast::<Vec<u64>>() }.push(pane);
    }

    unsafe extern "C" fn collect_close(
        userdata: *mut c_void,
        request: *const crate::PyTTYCloseRequest,
    ) {
        let out = unsafe { &mut *userdata.cast::<Option<crate::PyTTYCloseAction>>() };
        *out = Some(unsafe { &*request }.action);
    }

    /// A machine as the test reads it: machine, name, active, link.
    type Machine = (Option<String>, String, bool, PyTTYMachineLink);

    unsafe extern "C" fn collect_machine(userdata: *mut c_void, row: *const PyTTYMachineRow) {
        let out = unsafe { &mut *userdata.cast::<Vec<Machine>>() };
        let row = unsafe { &*row };
        out.push((
            text(row.machine),
            text(row.name).unwrap(),
            row.active,
            row.link,
        ));
    }

    fn machines(app: *mut PyTTYApp, window: u64) -> Vec<Machine> {
        let mut out: Vec<Machine> = Vec::new();
        unsafe { pytty_app_machines(app, window, Some(collect_machine), (&raw mut out).cast()) };
        out
    }

    unsafe extern "C" fn collect_unreachable(userdata: *mut c_void, event: *const PyTTYEvent) {
        let out = unsafe { &mut *userdata.cast::<Vec<(u64, String)>>() };
        let e = unsafe { &*event };
        if e.kind == PyTTYEventKind::MachineUnreachable {
            out.push((e.window, text(e.text).unwrap()));
        }
    }

    /// The machines list of a frontend that shows machines, and a machine that does not answer.
    #[test]
    fn the_machines_list_shows_the_hosts_and_a_click_on_one_with_no_answer_tells_the_user() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-machines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let config = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n\
                      [restore]\nenabled = false\n\
                      [[hosts]]\nname = \"gone\"\ntransport = [\"/usr/bin/false\"]\n";
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        unsafe { crate::pytty_app_set_shows_spaces(app, true) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        assert!(machines(app, window).is_empty(), "no machines yet");

        unsafe { crate::pytty_app_set_shows_machines(app, true) };
        let rows = machines(app, window);
        assert_eq!(rows.len(), 2);
        assert_eq!((&rows[0].0, rows[0].2), (&None, true));
        assert_eq!(rows[0].3, PyTTYMachineLink::Here);
        assert_eq!(rows[1].0.as_deref(), Some("gone"));
        assert_eq!((rows[1].1.as_str(), rows[1].2), ("gone", false));
        assert!(unsafe { pytty_app_sidebar_shown(app, window) });

        // No terminal of this computer opens in its place.
        assert!(!unsafe { pytty_app_select_machine(app, window, c"gone".as_ptr()) });
        let mut told: Vec<(u64, String)> = Vec::new();
        unsafe {
            crate::pytty_app_poll_events(app, Some(collect_unreachable), (&raw mut told).cast())
        };
        assert_eq!(told, [(window, "gone".to_owned())]);
        assert_eq!(spaces(app, window).0.len(), 1);
        assert!(!unsafe { pytty_app_select_machine(app, window, std::ptr::null()) });
        unsafe { crate::pytty_app_free(app) };
        std::fs::remove_dir_all(&dir).ok();
    }

    unsafe extern "C" fn collect_notification(userdata: *mut c_void, event: *const PyTTYEvent) {
        let out = unsafe { &mut *userdata.cast::<Vec<(String, String)>>() };
        let e = unsafe { &*event };
        if e.kind == PyTTYEventKind::AppNotification {
            out.push((text(e.title).unwrap(), text(e.text).unwrap()));
        }
    }

    /// `pytty_app_poll_events` runs the web page. Beside a test there are no files for it.
    #[test]
    fn a_web_page_that_cannot_start_tells_the_user_one_time() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-web-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[web]\nenabled = true\n[restore]\nenabled = false\n").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let mut told: Vec<(String, String)> = Vec::new();
        for _ in 0..3 {
            let told = (&raw mut told).cast();
            unsafe { crate::pytty_app_poll_events(app, Some(collect_notification), told) };
        }
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0, "The web page is off");
        unsafe { crate::pytty_app_free(app) };
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The reads and calls of the sidebar rows, from a frontend that shows spaces.
    #[test]
    fn the_rows_of_the_sidebar_read_and_change_the_spaces() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-rows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // A command that runs (OSC 133 C): Close Space asks first.
        let script = "printf '\\033]133;C\\007'; read x";
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        unsafe { crate::pytty_app_set_shows_spaces(app, true) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let first_pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        assert!(
            !unsafe { pytty_app_sidebar_shown(app, window) },
            "one space"
        );
        poll_ui(app);
        let revision = unsafe { pytty_app_spaces_revision(app) };
        assert!(unsafe { crate::pytty_app_perform(app, c"new_space".as_ptr(), first_pane) });
        poll_ui(app);
        assert_ne!(unsafe { pytty_app_spaces_revision(app) }, revision);
        assert!(
            unsafe { pytty_app_sidebar_shown(app, window) },
            "two spaces"
        );

        let (rows, active) = spaces(app, window);
        assert_eq!((rows.len(), active), (2, 1), "the new space shows");
        let (first, second) = (rows[0].0, rows[1].0);
        assert_eq!(rows[0].2, None, "the name follows the directory");
        assert!(!rows[0].1.is_empty());
        let first_tab = rows[0].3[0];
        assert_eq!(unsafe { pytty_app_space_pane(app, first) }, first_pane);
        let mut panes: Vec<u64> = Vec::new();
        unsafe {
            pytty_app_panes_of_space(app, first, Some(collect_pane), (&raw mut panes).cast())
        };
        assert_eq!(panes, [first_pane]);
        let place = owned(unsafe { pytty_app_pane_place(app, first_pane) });
        assert_eq!(place, Some(format!("Tab 1 of {}", rows[0].1)));
        assert_eq!(
            unsafe { pytty_app_space_state(app, window, first) },
            PyTTYProgramState::None
        );
        assert_eq!(
            text(pytty_program_state_title(PyTTYProgramState::None)),
            None
        );
        let title = pytty_program_state_title(PyTTYProgramState::Blocked);
        assert_eq!(text(title).as_deref(), Some("Needs you"));
        assert_eq!(
            text(pytty_program_state_symbol(PyTTYProgramState::None)),
            None
        );
        let symbol = pytty_program_state_symbol(PyTTYProgramState::Blocked);
        assert_eq!(text(symbol).as_deref(), Some("\u{d7}"));
        let symbol = pytty_program_state_symbol(PyTTYProgramState::Idle);
        assert_eq!(text(symbol).as_deref(), Some("\u{25cb}"));
        let label = pytty_agents_sort_label(PyTTYAgentsSort::Spaces);
        assert_eq!(text(label).as_deref(), Some("grouped"));
        let label = pytty_agents_sort_label(PyTTYAgentsSort::Priority);
        assert_eq!(text(label).as_deref(), Some("priority"));

        // Move Up and Move Down of a row, and a drag.
        let up = owned(unsafe { pytty_app_move_space_unavailable(app, first, -1) });
        assert_eq!(up.as_deref(), Some("The space is first"));
        assert_eq!(
            owned(unsafe { pytty_app_move_space_unavailable(app, first, 1) }),
            None
        );
        assert!(unsafe { pytty_app_move_space_by(app, first, 1) });
        let (rows, active) = spaces(app, window);
        assert_eq!(
            (rows[0].0, rows[1].0, active),
            (second, first, 0),
            "the same space shows"
        );
        assert!(unsafe { pytty_app_move_space_to(app, first, 0) });
        assert!(
            !unsafe { pytty_app_move_space_to(app, first, 0) },
            "no change"
        );

        // A click on a row, and the rename field.
        assert!(unsafe { pytty_app_select_space(app, first) });
        assert_eq!(spaces(app, window).1, 0);
        poll_ui(app);
        assert!(unsafe { crate::pytty_app_perform(app, c"rename_space".as_ptr(), first_pane) });
        let ui = poll_ui(app);
        assert!(ui.contains(&(PyTTYUi::RenameSpace as i32, first)), "{ui:?}");
        assert!(unsafe { pytty_app_rename_space(app, first, c"logs".as_ptr()) });
        assert_eq!(spaces(app, window).0[0].2.as_deref(), Some("logs"));
        assert!(unsafe { pytty_app_rename_space(app, first, c"".as_ptr()) });
        assert_eq!(
            spaces(app, window).0[0].2,
            None,
            "an empty name follows the directory"
        );

        // Navigation mode is off.
        let navigation = unsafe { pytty_app_sidebar_navigation(app, window) };
        assert!(!navigation.on);
        assert!(unsafe { crate::pytty_app_perform(app, c"navigate_sidebar".as_ptr(), first_pane) });
        let navigation = unsafe { pytty_app_sidebar_navigation(app, window) };
        assert!(navigation.on);
        assert_eq!(
            (navigation.kind, navigation.id, navigation.row),
            (PyTTYSidebarItemKind::Space, first, 0)
        );
        unsafe { pytty_app_end_sidebar_navigation(app) };
        assert!(!unsafe { pytty_app_sidebar_navigation(app, window) }.on);

        // Close Space asks first while a command runs.
        let ws = &unsafe { crate::app::app(app) }.ws;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let scope = pytty_core::workspace::PaneScope::Space(SpaceId::from_raw(second));
        while ws.busy_panes(scope).is_empty() {
            assert!(std::time::Instant::now() < deadline, "no running command");
            poll_ui(app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let second_pane = unsafe { pytty_app_space_pane(app, second) };
        assert!(unsafe { crate::pytty_app_perform(app, c"close_space".as_ptr(), second_pane) });
        let ui = poll_ui(app);
        let &(_, request) = ui
            .iter()
            .find(|(code, _)| *code == PyTTYUi::ConfirmClose as i32)
            .expect("a close question");
        let mut action = None;
        let found = unsafe {
            crate::pytty_app_close_request(
                app,
                request,
                Some(collect_close),
                (&raw mut action).cast(),
            )
        };
        assert!(found);
        assert_eq!(action, Some(crate::PyTTYCloseAction::Space));
        unsafe { crate::pytty_app_confirm_close(app, request, false) };

        // Move Tab to Space: the space that loses its only tab closes.
        let same = owned(unsafe { pytty_app_move_tab_to_space_unavailable(app, first_tab, first) });
        assert_eq!(same.as_deref(), Some("The tab is in this space"));
        assert_eq!(
            owned(unsafe { pytty_app_move_tab_to_space_unavailable(app, first_tab, second) }),
            None
        );
        assert!(unsafe { pytty_app_move_tab_to_space(app, first_tab, second) });
        let (rows, _) = spaces(app, window);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, second);
        assert!(rows[0].3.contains(&first_tab));
        assert!(unsafe { pytty_app_activate_pane(app, first_pane) });

        // Rename Tab: set custom title and reset with empty string.
        assert!(unsafe { crate::pytty_app_set_tab_title(app, first_tab, c"Custom Tab".as_ptr()) });
        assert_eq!(
            unsafe { self::app(app) }
                .ws
                .tab_custom_title(TabId::from_raw(first_tab))
                .as_deref(),
            Some("Custom Tab")
        );
        assert!(unsafe { crate::pytty_app_set_tab_title(app, first_tab, c"   ".as_ptr()) });
        assert_eq!(
            unsafe { self::app(app) }
                .ws
                .tab_custom_title(TabId::from_raw(first_tab)),
            None
        );

        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The texts of the agent rows; a heading row is `None`.
    type AgentRows = Vec<Option<[Option<String>; 6]>>;

    unsafe extern "C" fn collect_agents(userdata: *mut c_void, row: *const PyTTYAgentPaneRow) {
        let out = unsafe { &mut *userdata.cast::<AgentRows>() };
        let row = unsafe { &*row };
        if row.kind == PyTTYAgentRowKind::Heading {
            assert_eq!(
                (row.pane, row.state, row.attention),
                (0, PyTTYProgramState::None, false)
            );
            assert!(row.title.is_null());
            out.push(None);
            return;
        }
        assert_eq!(row.state, PyTTYProgramState::Working);
        assert!(!row.attention, "a working program does not need the user");
        out.push(Some([
            text(row.heading),
            text(row.name),
            text(row.subtitle),
            text(row.state_text),
            text(row.accessible_label),
            text(row.title),
        ]));
    }

    /// A pane whose program reports its state (OSC 7501) is a row of the agents list.
    #[test]
    fn a_program_that_reports_its_state_is_a_row_of_the_agents_list() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-agents-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let script = "printf '\\033]7501;state=working:app=deploy\\007'; read x";
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let list = || {
            let mut rows: AgentRows = Vec::new();
            unsafe {
                pytty_app_agents_list(app, window, Some(collect_agents), (&raw mut rows).cast())
            };
            rows
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let before = unsafe { pytty_app_agent_panes_revision(app) };
        // The row can be there before the first poll, and only a poll changes the revision.
        while list().is_empty() || unsafe { pytty_app_agent_panes_revision(app) } == before {
            assert!(std::time::Instant::now() < deadline, "no agent row");
            poll_ui(app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // The list of the sidebar has the heading row of the space first (the grouped order).
        let mut listed = list();
        assert_eq!(listed.len(), 2);
        assert!(listed[0].is_none(), "a heading row first");
        let [heading, name, subtitle, state, label, title] = listed.remove(1).unwrap();
        let heading = heading.unwrap();
        assert!(heading.starts_with("1 "), "{heading}");
        assert_eq!(name.as_deref(), Some("deploy"));
        assert_eq!(subtitle.as_deref(), Some("deploy"));
        assert_eq!(state.as_deref(), Some("Working"));
        assert_eq!(label, Some(format!("deploy, Working, {heading}")));
        assert_eq!(title, None);

        // The priority order with two windows: the current window omits its window prefix,
        // while another window prefixes `Win <N> - ` and puts the tab name in `title`.
        let other = unsafe { crate::pytty_app_open_window(app) };
        unsafe { crate::app::app(app) }
            .ws
            .set_config("sidebar.agents_sort", "priority")
            .unwrap();
        poll_ui(app);
        let [own_line, .., own_label, own_title] = list().remove(0).unwrap();
        assert_eq!(own_line.as_deref(), Some(heading.as_str()));
        assert_eq!(own_title, None);
        let mut other_rows: AgentRows = Vec::new();
        unsafe {
            pytty_app_agents_list(
                app,
                other,
                Some(collect_agents),
                (&raw mut other_rows).cast(),
            );
        }
        let [line, .., label, title] = other_rows.remove(0).unwrap();
        let title = title.unwrap();
        let place = format!("Window 1 \u{b7} 1 {title}");
        assert_eq!(line.as_deref(), Some("Win 1 - Tab 1"));
        assert_eq!(label, Some(format!("deploy, Working, {place}")));
        assert_eq!(own_label, label);
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "C" fn collect_string(userdata: *mut c_void, item: *const c_char) {
        if let Some(s) = text(item) {
            unsafe { &mut *userdata.cast::<Vec<String>>() }.push(s);
        }
    }

    #[test]
    fn the_sidebar_look_has_the_colours_and_the_font_of_the_core() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-look-{}", std::process::id()));
        let fonts_dir = dir.join("fonts");
        std::fs::create_dir_all(&fonts_dir).unwrap();
        let font_file = fonts_dir.join("custom.ttf");
        std::fs::write(&font_file, b"").unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!(
                "[font]\nfamily = \"Iosevka\"\nsize = 15\nfiles = [{:?}]\n",
                fonts_dir.to_str().unwrap()
            ),
        )
        .unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let core = unsafe { crate::app::app(app) }.ws.sidebar_look();

        let look = unsafe { pytty_app_sidebar_look(app) };
        assert_eq!(look.background, rgb(core.background));
        assert_eq!(look.working, rgb(core.foreground));
        assert_eq!(look.idle, rgb(core.idle));
        assert_eq!(look.selected_foreground, rgb(core.selected_foreground));
        assert_eq!(look.font_size, 15.0);
        let family = unsafe { pytty_app_sidebar_font_family(app) };
        assert_eq!(owned(family).as_deref(), Some("Iosevka"));
        let mut files: Vec<String> = Vec::new();
        unsafe { pytty_app_sidebar_font_files(app, Some(collect_string), (&raw mut files).cast()) };
        assert_eq!(files, [font_file.to_string_lossy().into_owned()]);
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_agent_icon_has_the_picture_and_the_colour_of_the_core() {
        let app = unsafe { crate::pytty_app_new(std::ptr::null(), None, std::ptr::null_mut()) };
        let look = unsafe { crate::app::app(app) }.ws.sidebar_look();
        for icon in AgentIcon::ALL {
            let c = agent_icon(icon);
            assert_eq!(core_agent_icon(c), icon);
            assert_eq!(text(pytty_agent_icon_svg(c)).as_deref(), Some(icon.svg()));
            assert_eq!(
                unsafe { pytty_app_sidebar_agent_icon_color(app, c) },
                rgb(look.agent_icon_color(icon)),
                "{icon:?}"
            );
        }
        unsafe { crate::pytty_app_free(app) };
    }

    #[test]
    fn the_favicon_of_a_space_keeps_its_kind_size_and_bytes() {
        assert_eq!(project_icon(None), (PyTTYProjectIconKind::None, 0, 0, None));
        let svg = ProjectIcon::Svg(b"<svg/>".to_vec());
        assert_eq!(
            project_icon(Some(&svg)),
            (PyTTYProjectIconKind::Svg, 0, 0, Some(&b"<svg/>"[..]))
        );
        let pixels = ProjectIcon::Pixels {
            width: 1,
            height: 2,
            rgba: vec![7; 8],
        };
        assert_eq!(
            project_icon(Some(&pixels)),
            (PyTTYProjectIconKind::Pixels, 1, 2, Some(&[7; 8][..]))
        );
    }

    unsafe extern "C" fn collect_states(userdata: *mut c_void, row: *const PyTTYAgentPaneRow) {
        let out = unsafe { &mut *userdata.cast::<Vec<(PyTTYProgramState, bool)>>() };
        let row = unsafe { &*row };
        if row.kind == PyTTYAgentRowKind::Agent {
            out.push((row.state, row.attention));
        }
    }

    /// A program that waits for the user gives a row with `attention`, to show in bold.
    #[test]
    fn a_row_that_needs_the_user_has_attention() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-attention-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let script = "printf '\\033]7501;state=blocked:app=deploy\\007'; read x";
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let read = || {
            let mut rows: Vec<(PyTTYProgramState, bool)> = Vec::new();
            unsafe {
                pytty_app_agents_list(app, window, Some(collect_states), (&raw mut rows).cast())
            };
            rows
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while read().is_empty() {
            assert!(std::time::Instant::now() < deadline, "no agent row");
            poll_ui(app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(read(), [(PyTTYProgramState::Blocked, true)]);
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}
