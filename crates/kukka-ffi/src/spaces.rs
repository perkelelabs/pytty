//! Spaces, the sidebar, the agents list and navigation mode (ADR 0030 to ADR 0032): the
//! reads of the sidebar rows and the calls of their clicks, menus and drags.

use std::ffi::{CString, c_char, c_void};
use std::sync::LazyLock;

use kukka_core::{
    AgentPaneRow, AgentPaneState, AgentsHeading, AgentsListRow, AgentsSort, PaneId, SidebarItem,
    SpaceId, TabId, Unavailable, WindowId,
};

use crate::app::{KukkaApp, app, pane};
use crate::event::KukkaProgramState;
use crate::lists::KukkaListItemCallback;
use crate::snapshot::{KukkaTabSnapshot, Tabs, tabs};
use crate::surface::rgb;
use crate::{c_string, owned_string, read_str};

/// A space of a window (`kukka_app_spaces`).
#[repr(C)]
pub struct KukkaSpaceSnapshot {
    pub id: u64,
    /// The name for people: the name that the user gave, else the directory of its first tab.
    pub name: *const c_char,
    /// The name that the user gave; NULL when `name` follows the directory.
    pub custom_name: *const c_char,
    /// The index of its active tab in `tabs`.
    pub active_tab: usize,
    pub tabs: *const KukkaTabSnapshot,
    pub tab_count: usize,
}

/// All spaces of a window, in their order (`kukka_app_spaces`).
#[repr(C)]
pub struct KukkaWindowSpaces {
    pub id: u64,
    /// The index of the space on screen: `kukka_app_snapshot` has its tabs.
    pub active_space: usize,
    pub spaces: *const KukkaSpaceSnapshot,
    pub space_count: usize,
}

/// The C view plus the storage it points into. `c` must stay first: the pointer handed out
/// is a pointer to it.
#[repr(C)]
struct Owned {
    c: KukkaWindowSpaces,
    spaces: Vec<KukkaSpaceSnapshot>,
    names: Vec<(CString, Option<CString>)>,
    tabs: Vec<Tabs>,
}

/// All spaces of a window with their tabs and split trees, also the tabs of the spaces that
/// do not show (`Workspace::spaces`), or NULL for an unknown window. A frontend keeps the
/// views of the tabs and panes that it lists. Free with `kukka_spaces_free`.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_spaces(
    app: *mut KukkaApp,
    window: u64,
) -> *mut KukkaWindowSpaces {
    let app = unsafe { self::app(app) };
    let Some(all) = app.ws.spaces(WindowId::from_raw(window)) else {
        return std::ptr::null_mut();
    };
    let names: Vec<(CString, Option<CString>)> = all
        .spaces
        .iter()
        .map(|s| (c_string(&s.name), s.custom_name.as_deref().map(c_string)))
        .collect();
    let tabs: Vec<Tabs> = all.spaces.iter().map(|s| tabs(&s.tabs)).collect();
    let spaces: Vec<KukkaSpaceSnapshot> = all
        .spaces
        .iter()
        .zip(&names)
        .zip(&tabs)
        .map(|((space, (name, custom)), tabs)| KukkaSpaceSnapshot {
            id: space.id.get(),
            name: name.as_ptr(),
            custom_name: custom.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            active_tab: space.active_tab,
            tabs: tabs.c.as_ptr(),
            tab_count: tabs.c.len(),
        })
        .collect();
    let owned = Box::new(Owned {
        c: KukkaWindowSpaces {
            id: all.id.get(),
            active_space: all.active_space,
            spaces: spaces.as_ptr(),
            space_count: spaces.len(),
        },
        spaces,
        names,
        tabs,
    });
    Box::into_raw(owned).cast()
}

/// # Safety
/// `spaces` comes from `kukka_app_spaces` (or is NULL) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_spaces_free(spaces: *mut KukkaWindowSpaces) {
    if !spaces.is_null() {
        // SAFETY: it points to the `c` field at offset 0 of a boxed `Owned`.
        drop(unsafe { Box::from_raw(spaces.cast::<Owned>()) });
    }
}

/// A number that changes each time a space changes: a space opens, closes, moves, gets a
/// name or shows, or a tab moves to another space. Compare it after
/// `kukka_app_poll_events` and the handling of its events, and read the spaces again when
/// it is different.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_spaces_revision(app: *mut KukkaApp) -> u64 {
    unsafe { self::app(app) }.ws.spaces_revision()
}

/// Whether `window` shows its sidebar: while navigation mode is on there, else the override
/// of Show Sidebar (`toggle_sidebar`), else with two or more spaces. Never in the hotkey
/// window and before `kukka_app_set_shows_spaces`. Read it again at `LAYOUT_CHANGED`, at
/// `SIDEBAR_NAVIGATION` and when `kukka_app_spaces_revision` changes.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_sidebar_shown(app: *mut KukkaApp, window: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .sidebar_shown(WindowId::from_raw(window))
}

fn program_state(state: Option<AgentPaneState>) -> KukkaProgramState {
    match state {
        None => KukkaProgramState::None,
        Some(AgentPaneState::Blocked) => KukkaProgramState::Blocked,
        Some(AgentPaneState::Error) => KukkaProgramState::Error,
        Some(AgentPaneState::Done) => KukkaProgramState::Done,
        Some(AgentPaneState::Working) => KukkaProgramState::Working,
        Some(AgentPaneState::Idle) => KukkaProgramState::Idle,
        Some(AgentPaneState::Unknown) => KukkaProgramState::Unknown,
    }
}

/// The status icon of the row of `space` in `window`: the most urgent state of the panes of
/// its tabs (not the pinned panes). `KUKKA_PROGRAM_STATE_NONE` when no pane reports a state.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_space_state(
    app: *mut KukkaApp,
    window: u64,
    space: u64,
) -> KukkaProgramState {
    let ws = &unsafe { self::app(app) }.ws;
    program_state(ws.space_state(WindowId::from_raw(window), SpaceId::from_raw(space)))
}

/// The state in words for people ("Needs you", "Working", "Idle"), as the activity list and
/// the agents list say it (`AgentPaneState::title`); static, never free it. NULL for
/// `KUKKA_PROGRAM_STATE_NONE`.
#[unsafe(no_mangle)]
pub extern "C" fn kukka_program_state_title(state: KukkaProgramState) -> *const c_char {
    static TITLES: LazyLock<[CString; 6]> = LazyLock::new(|| STATES.map(|s| c_string(s.title())));
    state_index(state).map_or(std::ptr::null(), |i| TITLES[i].as_ptr())
}

/// The symbol at the left edge of a row, as in herdr (`AgentPaneState::symbol`): `×`
/// Blocked, `!` Error, `✓` Done, `●` Working, `○` Idle, `·` Unknown. Static, never free
/// it. NULL for `KUKKA_PROGRAM_STATE_NONE`.
#[unsafe(no_mangle)]
pub extern "C" fn kukka_program_state_symbol(state: KukkaProgramState) -> *const c_char {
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

/// The index of `state` in `STATES`; `None` for `KUKKA_PROGRAM_STATE_NONE`.
fn state_index(state: KukkaProgramState) -> Option<usize> {
    STATES.iter().position(|&s| program_state(Some(s)) == state)
}

pub type KukkaPaneIdCallback = Option<unsafe extern "C" fn(userdata: *mut c_void, pane: u64)>;

/// Calls `callback` with each pane of the tabs of `space`, tab by tab, without the pinned
/// panes. Nothing when the space is gone.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_panes_of_space(
    app: *mut KukkaApp,
    space: u64,
    callback: KukkaPaneIdCallback,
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
/// text. Owned (`kukka_string_free`); NULL when the pane is gone.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_pane_place(app: *mut KukkaApp, pane: u64) -> *mut c_char {
    unsafe { self::app(app) }
        .ws
        .pane_place(self::pane(pane))
        .map_or(std::ptr::null_mut(), |place| owned_string(&place))
}

/// A reason as its text for people (owned, `kukka_string_free`), NULL for none.
fn reason(why: Option<Unavailable>) -> *mut c_char {
    why.map_or(std::ptr::null_mut(), |why| owned_string(&why.to_string()))
}

/// A click on a space row: the space shows in its window (`LAYOUT_CHANGED`). Call
/// `kukka_app_end_sidebar_navigation` first. False when it showed already or is gone.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_select_space(app: *mut KukkaApp, space: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .select_space(SpaceId::from_raw(space))
}

/// The answer of the rename field (`KUKKA_UI_RENAME_SPACE`): the name of `space`. NULL or
/// an empty name follows the directory of its first tab again. False when nothing changed.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `name` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_rename_space(
    app: *mut KukkaApp,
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
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_space_pane(app: *mut KukkaApp, space: u64) -> u64 {
    unsafe { self::app(app) }
        .ws
        .space_pane(SpaceId::from_raw(space))
        .map_or(0, PaneId::get)
}

/// Why `space` cannot move by `delta` places (Move Up with -1, Move Down with 1): owned text
/// for people ("The space is first"), or NULL when it can.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_move_space_unavailable(
    app: *mut KukkaApp,
    space: u64,
    delta: i32,
) -> *mut c_char {
    let ws = &unsafe { self::app(app) }.ws;
    reason(ws.move_space_unavailable(SpaceId::from_raw(space), delta as isize))
}

/// Move Up (-1) and Move Down (1) of a row: `space` moves by `delta` places, at most to an
/// end. The space on screen stays. False when `kukka_app_move_space_unavailable` gives a
/// reason.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_move_space_by(
    app: *mut KukkaApp,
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
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_move_space_to(
    app: *mut KukkaApp,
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
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_move_tab_to_space_unavailable(
    app: *mut KukkaApp,
    tab: u64,
    space: u64,
) -> *mut c_char {
    let ws = &unsafe { self::app(app) }.ws;
    reason(ws.move_tab_to_space_unavailable(TabId::from_raw(tab), SpaceId::from_raw(space)))
}

/// Moves `tab` to the end of `space`, also from another window, and makes it the active tab
/// there. The window of `space` shows the same space as before. A space left with no tabs
/// closes, and so does a window. False when `kukka_app_move_tab_to_space_unavailable` gives
/// a reason. `LAYOUT_CHANGED` follows for both windows.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_move_tab_to_space(
    app: *mut KukkaApp,
    tab: u64,
    space: u64,
) -> bool {
    unsafe { self::app(app) }
        .ws
        .move_tab_to_space(TabId::from_raw(tab), SpaceId::from_raw(space))
}

/// A click on an agent row: `pane` gets the focus, its space and its tab show, and
/// `ACTIVATE_WINDOW` brings its window to the front (also the hotkey window). Call
/// `kukka_app_end_sidebar_navigation` first. False when the pane is gone.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_activate_pane(app: *mut KukkaApp, pane: u64) -> bool {
    unsafe { self::app(app) }.ws.activate_pane(self::pane(pane))
}

// ---- agents list ----------------------------------------------------------------------

/// The kind of a row of the agents list (`KukkaAgentPaneRow::kind`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaAgentRowKind {
    /// An agent pane.
    Agent,
    /// In the grouped order of `kukka_app_agents_list` only: the name of a space above its
    /// agent panes. It is no agent pane: navigation mode skips it. A click on it shows its
    /// space: `kukka_app_activate_pane` with `kukka_app_space_pane(space)`. `pane` and `tab`
    /// are 0, `name` and `subtitle` are empty, `state` is `KUKKA_PROGRAM_STATE_NONE` (no
    /// icon), and `heading` and `accessible_label` are its title.
    Heading,
}

/// One row of the agents list. Strings valid during the callback.
#[repr(C)]
pub struct KukkaAgentPaneRow {
    pub pane: u64,
    pub window: u64,
    /// The space of its tab; 0 for a pinned pane, and for the heading of the pinned panes.
    pub space: u64,
    /// Its tab; 0 for a pinned pane, which shows in each tab of its window.
    pub tab: u64,
    /// The first line. From `kukka_app_agent_panes`: the place of the pane,
    /// `<tab number> <tab title>` or `Pinned`, with `<space> · ` before it when the window has
    /// two or more spaces, and `Window <number> · ` before that when the rows name their
    /// windows. In the priority order of `kukka_app_agents_list`: `<tab number> · <space>` or
    /// `Pinned`, with the space and the window under the same conditions; the agent or tab
    /// title is in `title`. In the grouped order of `kukka_app_agents_list` (and in priority
    /// with one window and one space), an agent row has `<tab number> <tab name>` (the
    /// user-set tab title or directory basename, or the title alone without a directory), or
    /// the title of a pinned pane; a heading row has its title.
    pub heading: *const c_char,
    /// A line of its own between `heading` and `subtitle`, from `kukka_app_agents_list`:
    /// the program title of the pane when it adds something beyond the tab name, or in the
    /// priority order with a window or a space the tab name (or the title of a pinned pane)
    /// when there is no separate program title. NULL when the row has no such line, and
    /// always from `kukka_app_agent_panes`.
    pub title: *const c_char,
    /// The name of the agent program.
    pub name: *const c_char,
    /// The icon; `KUKKA_PROGRAM_STATE_UNKNOWN` has none.
    pub state: KukkaProgramState,
    /// The OSC 21337 label, NULL without one.
    pub label: *const c_char,
    /// The last line: `name`, with ` · <label>` when there is a label.
    pub subtitle: *const c_char,
    /// The state in words (`kukka_program_state_title`; for an unknown state the label),
    /// NULL when there is none.
    pub state_text: *const c_char,
    /// The accessible label: `<name>, <state>, <place>`, with the whole place of the pane
    /// also under a heading row.
    pub accessible_label: *const c_char,
    /// The program needs the user (`AgentPaneState::needs_attention`: blocked, error or
    /// done): show the row in bold. `false` for a heading row.
    pub attention: bool,
    /// An agent row or a heading row.
    pub kind: KukkaAgentRowKind,
}

pub type KukkaAgentPaneRowCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, row: *const KukkaAgentPaneRow)>;

/// Calls `callback` with the agent row `row`, whose first line is `heading` and whose
/// second line is `title`.
///
/// # Safety
/// `callback` is valid.
unsafe fn call_agent_row(
    callback: unsafe extern "C" fn(*mut c_void, *const KukkaAgentPaneRow),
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
    let c = KukkaAgentPaneRow {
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
        kind: KukkaAgentRowKind::Agent,
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// Calls `callback` with the heading row `heading`.
///
/// # Safety
/// `callback` is valid.
unsafe fn call_heading_row(
    callback: unsafe extern "C" fn(*mut c_void, *const KukkaAgentPaneRow),
    userdata: *mut c_void,
    heading: &AgentsHeading,
) {
    let title = c_string(&heading.title);
    let empty = c_string("");
    let c = KukkaAgentPaneRow {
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
        kind: KukkaAgentRowKind::Heading,
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// Calls `callback` with each agent pane of the agents list of `window`, in the order of
/// the list (`[sidebar] agents_scope`, `kukka_app_agents_sort`), with no heading row. The
/// first line of each row is the whole place of its pane, so `title` is always NULL. It
/// never asks the PTY. Read the rows again when `kukka_app_agent_panes_revision` changes.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_agent_panes(
    app: *mut KukkaApp,
    window: u64,
    callback: KukkaAgentPaneRowCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    let ws = &unsafe { self::app(app) }.ws;
    for row in ws.agent_panes(WindowId::from_raw(window)) {
        // SAFETY: guaranteed by the caller.
        unsafe { call_agent_row(callback, userdata, &row, &row.place, None) };
    }
}

/// Calls `callback` with each row of the agents list of `window` as the sidebar shows it:
/// the rows of `kukka_app_agent_panes`, and in the grouped order a heading row
/// (`KUKKA_AGENT_ROW_KIND_HEADING`) before the rows of each space; the agent rows under it
/// do not repeat the space. The row of `kukka_app_sidebar_navigation` is an index in this
/// list. It never asks the PTY. Read the rows again when `kukka_app_agent_panes_revision`
/// changes.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_agents_list(
    app: *mut KukkaApp,
    window: u64,
    callback: KukkaAgentPaneRowCallback,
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

/// The order of the agents list of a window (`kukka_app_agents_sort`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaAgentsSort {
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
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_agents_sort(app: *mut KukkaApp, window: u64) -> KukkaAgentsSort {
    match unsafe { self::app(app) }
        .ws
        .agents_sort(WindowId::from_raw(window))
    {
        AgentsSort::Spaces => KukkaAgentsSort::Spaces,
        AgentsSort::Priority => KukkaAgentsSort::Priority,
    }
}

/// The text of the sort label of the agents list (`AgentsSort::label`): `grouped` or
/// `priority`. Static, never free it.
#[unsafe(no_mangle)]
pub extern "C" fn kukka_agents_sort_label(sort: KukkaAgentsSort) -> *const c_char {
    static GROUPED: LazyLock<CString> = LazyLock::new(|| c_string(AgentsSort::Spaces.label()));
    static PRIORITY: LazyLock<CString> = LazyLock::new(|| c_string(AgentsSort::Priority.label()));
    match sort {
        KukkaAgentsSort::Spaces => GROUPED.as_ptr(),
        KukkaAgentsSort::Priority => PRIORITY.as_ptr(),
    }
}

/// A number that changes each time the agents list can change, the spaces included
/// (`kukka_app_spaces_revision`). Compare it after `kukka_app_poll_events` and the handling
/// of its events, and read the rows again when it is different. It changes at each title
/// change of a pane: set only what changed in a row.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_agent_panes_revision(app: *mut KukkaApp) -> u64 {
    unsafe { self::app(app) }.ws.agent_panes_revision()
}

// ---- navigation mode ------------------------------------------------------------------

/// The list of the row that navigation mode selects.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaSidebarItemKind {
    /// A row of the spaces list: `id` is a space.
    Space,
    /// A row of the agents list: `id` is a pane.
    AgentPane,
}

/// The selection of navigation mode in a window (`kukka_app_sidebar_navigation`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KukkaSidebarNavigation {
    /// The mode is on in the window; the other fields are 0 when it is off.
    pub on: bool,
    pub kind: KukkaSidebarItemKind,
    /// The space or the pane of the selected row.
    pub id: u64,
    /// The index of the selected row in its list: in the spaces of `kukka_app_spaces`, or
    /// in the rows of `kukka_app_agents_list` (heading rows included).
    pub row: usize,
}

/// The selection of navigation mode in `window`. Read it again at
/// `KUKKA_EVENT_KIND_SIDEBAR_NAVIGATION`: draw it, and tell it to the screen reader.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_sidebar_navigation(
    app: *mut KukkaApp,
    window: u64,
) -> KukkaSidebarNavigation {
    let ws = &unsafe { self::app(app) }.ws;
    let Some(navigation) = ws.sidebar_navigation(WindowId::from_raw(window)) else {
        return KukkaSidebarNavigation {
            on: false,
            kind: KukkaSidebarItemKind::Space,
            id: 0,
            row: 0,
        };
    };
    let (kind, id) = match navigation.item {
        SidebarItem::Space(space) => (KukkaSidebarItemKind::Space, space.get()),
        SidebarItem::AgentPane(pane) => (KukkaSidebarItemKind::AgentPane, pane.get()),
    };
    KukkaSidebarNavigation {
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
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_end_sidebar_navigation(app: *mut KukkaApp) {
    unsafe { self::app(app) }.ws.end_sidebar_navigation();
}

// ---- look -----------------------------------------------------------------------------

/// The colours (0xRRGGBB) and the font size of the sidebar (`kukka_app_sidebar_look`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KukkaSidebarLook {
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
/// or more with `background`. The family is `kukka_app_sidebar_font_family`. Read both
/// again at `KUKKA_EVENT_KIND_CONFIG_RELOADED` and after `kukka_app_set_appearance`.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_sidebar_look(app: *mut KukkaApp) -> KukkaSidebarLook {
    let look = unsafe { self::app(app) }.ws.sidebar_look();
    KukkaSidebarLook {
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

/// The font family of the sidebar, `[font] family` (owned); NULL: the monospace font of the
/// platform.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_sidebar_font_family(app: *mut KukkaApp) -> *mut c_char {
    unsafe { self::app(app) }
        .ws
        .sidebar_look()
        .font_family
        .as_deref()
        .map_or(std::ptr::null_mut(), owned_string)
}

/// Calls `callback` with the path of each font file resolved from `[font] files` (expanding
/// directories via `kukka_text::font_files`), so the macOS frontend can register them for
/// the process before resolving the sidebar font. Strings are valid during the callback.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_sidebar_font_files(
    app: *mut KukkaApp,
    callback: KukkaListItemCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    let config = unsafe { self::app(app) }.ws.config();
    let paths = config.font_config(config.font.size).font_files;
    for file in kukka_text::font_files(&paths) {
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
    use crate::event::{KukkaEvent, KukkaEventKind, KukkaUi};

    fn text(s: *const c_char) -> Option<String> {
        (!s.is_null()).then(|| unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned())
    }

    /// Reads and frees an owned string.
    fn owned(s: *mut c_char) -> Option<String> {
        let found = text(s);
        unsafe { crate::kukka_string_free(s) };
        found
    }

    /// A space as the test reads it: id, name, custom name, tab ids.
    type Row = (u64, String, Option<String>, Vec<u64>);

    /// The spaces of `window`, and the space on screen.
    fn spaces(app: *mut KukkaApp, window: u64) -> (Vec<Row>, usize) {
        let raw = unsafe { kukka_app_spaces(app, window) };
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
        unsafe { kukka_spaces_free(raw) };
        (rows, active)
    }

    unsafe extern "C" fn collect_ui(userdata: *mut c_void, event: *const KukkaEvent) {
        let out = unsafe { &mut *userdata.cast::<Vec<(i32, u64)>>() };
        let e = unsafe { &*event };
        if e.kind == KukkaEventKind::ShowUi {
            out.push((e.code, e.count));
        }
    }

    fn poll_ui(app: *mut KukkaApp) -> Vec<(i32, u64)> {
        let mut out: Vec<(i32, u64)> = Vec::new();
        unsafe { crate::kukka_app_poll_events(app, Some(collect_ui), (&raw mut out).cast()) };
        out
    }

    unsafe extern "C" fn collect_pane(userdata: *mut c_void, pane: u64) {
        unsafe { &mut *userdata.cast::<Vec<u64>>() }.push(pane);
    }

    unsafe extern "C" fn collect_close(
        userdata: *mut c_void,
        request: *const crate::KukkaCloseRequest,
    ) {
        let out = unsafe { &mut *userdata.cast::<Option<crate::KukkaCloseAction>>() };
        *out = Some(unsafe { &*request }.action);
    }

    /// The reads and calls of the sidebar rows, from a frontend that shows spaces.
    #[test]
    fn the_rows_of_the_sidebar_read_and_change_the_spaces() {
        let dir = std::env::temp_dir().join(format!("kukka-ffi-rows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // A command that runs (OSC 133 C): Close Space asks first.
        let script = "printf '\\033]133;C\\007'; read x";
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::kukka_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        unsafe { crate::kukka_app_set_shows_spaces(app, true) };
        let window = unsafe { crate::kukka_app_open_window(app) };
        let first_pane = unsafe { crate::kukka_app_focused_pane(app, window) };
        assert!(
            !unsafe { kukka_app_sidebar_shown(app, window) },
            "one space"
        );
        poll_ui(app);
        let revision = unsafe { kukka_app_spaces_revision(app) };
        assert!(unsafe { crate::kukka_app_perform(app, c"new_space".as_ptr(), first_pane) });
        poll_ui(app);
        assert_ne!(unsafe { kukka_app_spaces_revision(app) }, revision);
        assert!(
            unsafe { kukka_app_sidebar_shown(app, window) },
            "two spaces"
        );

        let (rows, active) = spaces(app, window);
        assert_eq!((rows.len(), active), (2, 1), "the new space shows");
        let (first, second) = (rows[0].0, rows[1].0);
        assert_eq!(rows[0].2, None, "the name follows the directory");
        assert!(!rows[0].1.is_empty());
        let first_tab = rows[0].3[0];
        assert_eq!(unsafe { kukka_app_space_pane(app, first) }, first_pane);
        let mut panes: Vec<u64> = Vec::new();
        unsafe {
            kukka_app_panes_of_space(app, first, Some(collect_pane), (&raw mut panes).cast())
        };
        assert_eq!(panes, [first_pane]);
        let place = owned(unsafe { kukka_app_pane_place(app, first_pane) });
        assert_eq!(place, Some(format!("Tab 1 of {}", rows[0].1)));
        assert_eq!(
            unsafe { kukka_app_space_state(app, window, first) },
            KukkaProgramState::None
        );
        assert_eq!(
            text(kukka_program_state_title(KukkaProgramState::None)),
            None
        );
        let title = kukka_program_state_title(KukkaProgramState::Blocked);
        assert_eq!(text(title).as_deref(), Some("Needs you"));
        assert_eq!(
            text(kukka_program_state_symbol(KukkaProgramState::None)),
            None
        );
        let symbol = kukka_program_state_symbol(KukkaProgramState::Blocked);
        assert_eq!(text(symbol).as_deref(), Some("\u{d7}"));
        let symbol = kukka_program_state_symbol(KukkaProgramState::Idle);
        assert_eq!(text(symbol).as_deref(), Some("\u{25cb}"));
        let label = kukka_agents_sort_label(KukkaAgentsSort::Spaces);
        assert_eq!(text(label).as_deref(), Some("grouped"));
        let label = kukka_agents_sort_label(KukkaAgentsSort::Priority);
        assert_eq!(text(label).as_deref(), Some("priority"));

        // Move Up and Move Down of a row, and a drag.
        let up = owned(unsafe { kukka_app_move_space_unavailable(app, first, -1) });
        assert_eq!(up.as_deref(), Some("The space is first"));
        assert_eq!(
            owned(unsafe { kukka_app_move_space_unavailable(app, first, 1) }),
            None
        );
        assert!(unsafe { kukka_app_move_space_by(app, first, 1) });
        let (rows, active) = spaces(app, window);
        assert_eq!(
            (rows[0].0, rows[1].0, active),
            (second, first, 0),
            "the same space shows"
        );
        assert!(unsafe { kukka_app_move_space_to(app, first, 0) });
        assert!(
            !unsafe { kukka_app_move_space_to(app, first, 0) },
            "no change"
        );

        // A click on a row, and the rename field.
        assert!(unsafe { kukka_app_select_space(app, first) });
        assert_eq!(spaces(app, window).1, 0);
        poll_ui(app);
        assert!(unsafe { crate::kukka_app_perform(app, c"rename_space".as_ptr(), first_pane) });
        let ui = poll_ui(app);
        assert!(ui.contains(&(KukkaUi::RenameSpace as i32, first)), "{ui:?}");
        assert!(unsafe { kukka_app_rename_space(app, first, c"logs".as_ptr()) });
        assert_eq!(spaces(app, window).0[0].2.as_deref(), Some("logs"));
        assert!(unsafe { kukka_app_rename_space(app, first, c"".as_ptr()) });
        assert_eq!(
            spaces(app, window).0[0].2,
            None,
            "an empty name follows the directory"
        );

        // Navigation mode is off.
        let navigation = unsafe { kukka_app_sidebar_navigation(app, window) };
        assert!(!navigation.on);
        assert!(unsafe { crate::kukka_app_perform(app, c"navigate_sidebar".as_ptr(), first_pane) });
        let navigation = unsafe { kukka_app_sidebar_navigation(app, window) };
        assert!(navigation.on);
        assert_eq!(
            (navigation.kind, navigation.id, navigation.row),
            (KukkaSidebarItemKind::Space, first, 0)
        );
        unsafe { kukka_app_end_sidebar_navigation(app) };
        assert!(!unsafe { kukka_app_sidebar_navigation(app, window) }.on);

        // Close Space asks first while a command runs.
        let ws = &unsafe { crate::app::app(app) }.ws;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let scope = kukka_core::workspace::PaneScope::Space(SpaceId::from_raw(second));
        while ws.busy_panes(scope).is_empty() {
            assert!(std::time::Instant::now() < deadline, "no running command");
            poll_ui(app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let second_pane = unsafe { kukka_app_space_pane(app, second) };
        assert!(unsafe { crate::kukka_app_perform(app, c"close_space".as_ptr(), second_pane) });
        let ui = poll_ui(app);
        let &(_, request) = ui
            .iter()
            .find(|(code, _)| *code == KukkaUi::ConfirmClose as i32)
            .expect("a close question");
        let mut action = None;
        let found = unsafe {
            crate::kukka_app_close_request(
                app,
                request,
                Some(collect_close),
                (&raw mut action).cast(),
            )
        };
        assert!(found);
        assert_eq!(action, Some(crate::KukkaCloseAction::Space));
        unsafe { crate::kukka_app_confirm_close(app, request, false) };

        // Move Tab to Space: the space that loses its only tab closes.
        let same = owned(unsafe { kukka_app_move_tab_to_space_unavailable(app, first_tab, first) });
        assert_eq!(same.as_deref(), Some("The tab is in this space"));
        assert_eq!(
            owned(unsafe { kukka_app_move_tab_to_space_unavailable(app, first_tab, second) }),
            None
        );
        assert!(unsafe { kukka_app_move_tab_to_space(app, first_tab, second) });
        let (rows, _) = spaces(app, window);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, second);
        assert!(rows[0].3.contains(&first_tab));
        assert!(unsafe { kukka_app_activate_pane(app, first_pane) });

        unsafe { crate::kukka_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The texts of the agent rows; a heading row is `None`.
    type AgentRows = Vec<Option<[Option<String>; 6]>>;

    unsafe extern "C" fn collect_agents(userdata: *mut c_void, row: *const KukkaAgentPaneRow) {
        let out = unsafe { &mut *userdata.cast::<AgentRows>() };
        let row = unsafe { &*row };
        if row.kind == KukkaAgentRowKind::Heading {
            assert_eq!(
                (row.pane, row.state, row.attention),
                (0, KukkaProgramState::None, false)
            );
            assert!(row.title.is_null());
            out.push(None);
            return;
        }
        assert_eq!(row.state, KukkaProgramState::Working);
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
        let dir = std::env::temp_dir().join(format!("kukka-ffi-agents-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let script = "printf '\\033]7501;state=working:app=deploy\\007'; read x";
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::kukka_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::kukka_app_open_window(app) };
        let read = || {
            let mut rows: AgentRows = Vec::new();
            unsafe {
                kukka_app_agent_panes(app, window, Some(collect_agents), (&raw mut rows).cast())
            };
            rows
        };
        let list = || {
            let mut rows: AgentRows = Vec::new();
            unsafe {
                kukka_app_agents_list(app, window, Some(collect_agents), (&raw mut rows).cast())
            };
            rows
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let before = unsafe { kukka_app_agent_panes_revision(app) };
        // The row can be there before the first poll, and only a poll changes the revision.
        while read().is_empty() || unsafe { kukka_app_agent_panes_revision(app) } == before {
            assert!(std::time::Instant::now() < deadline, "no agent row");
            poll_ui(app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // `kukka_app_agent_panes` has no heading row. The list of the sidebar has the
        // heading row of the space first (the grouped order).
        let mut rows = read();
        assert_eq!(rows.len(), 1);
        let listed = list();
        assert_eq!(listed.len(), 2);
        assert!(listed[0].is_none(), "a heading row first");
        assert_eq!(listed[1], rows[0], "one space: the place is the first line");
        let [heading, name, subtitle, state, label, title] = rows.remove(0).unwrap();
        let heading = heading.unwrap();
        assert!(heading.starts_with("1 "), "{heading}");
        assert_eq!(name.as_deref(), Some("deploy"));
        assert_eq!(subtitle.as_deref(), Some("deploy"));
        assert_eq!(state.as_deref(), Some("Working"));
        assert_eq!(label, Some(format!("deploy, Working, {heading}")));
        assert_eq!(title, None);

        // The priority order with two windows: the title is a line of its own in the list of
        // the sidebar, and `kukka_app_agent_panes` keeps the whole place in the first line.
        unsafe { crate::kukka_app_open_window(app) };
        unsafe { crate::app::app(app) }
            .ws
            .set_config("sidebar.agents_sort", "priority")
            .unwrap();
        poll_ui(app);
        let [line, .., label, title] = list().remove(0).unwrap();
        let title = title.unwrap();
        let place = format!("Window 1 \u{b7} 1 {title}");
        assert_eq!(line.as_deref(), Some("Window 1 \u{b7} 1"));
        assert_eq!(label, Some(format!("deploy, Working, {place}")));
        let [whole, .., title] = read().remove(0).unwrap();
        assert_eq!(whole, Some(place));
        assert_eq!(title, None);
        unsafe { crate::kukka_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "C" fn collect_string(userdata: *mut c_void, item: *const c_char) {
        if let Some(s) = text(item) {
            unsafe { &mut *userdata.cast::<Vec<String>>() }.push(s);
        }
    }

    #[test]
    fn the_sidebar_look_has_the_colours_and_the_font_of_the_core() {
        let dir = std::env::temp_dir().join(format!("kukka-ffi-look-{}", std::process::id()));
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
        let app = unsafe { crate::kukka_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let core = unsafe { crate::app::app(app) }.ws.sidebar_look();

        let look = unsafe { kukka_app_sidebar_look(app) };
        assert_eq!(look.background, rgb(core.background));
        assert_eq!(look.working, rgb(core.foreground));
        assert_eq!(look.idle, rgb(core.idle));
        assert_eq!(look.selected_foreground, rgb(core.selected_foreground));
        assert_eq!(look.font_size, 15.0);
        let family = unsafe { kukka_app_sidebar_font_family(app) };
        assert_eq!(owned(family).as_deref(), Some("Iosevka"));
        let mut files: Vec<String> = Vec::new();
        unsafe { kukka_app_sidebar_font_files(app, Some(collect_string), (&raw mut files).cast()) };
        assert_eq!(files, [font_file.to_string_lossy().into_owned()]);
        unsafe { crate::kukka_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "C" fn collect_states(userdata: *mut c_void, row: *const KukkaAgentPaneRow) {
        let out = unsafe { &mut *userdata.cast::<Vec<(KukkaProgramState, bool)>>() };
        let row = unsafe { &*row };
        out.push((row.state, row.attention));
    }

    /// A program that waits for the user gives a row with `attention`, to show in bold.
    #[test]
    fn a_row_that_needs_the_user_has_attention() {
        let dir = std::env::temp_dir().join(format!("kukka-ffi-attention-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let script = "printf '\\033]7501;state=blocked:app=deploy\\007'; read x";
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::kukka_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::kukka_app_open_window(app) };
        let read = || {
            let mut rows: Vec<(KukkaProgramState, bool)> = Vec::new();
            unsafe {
                kukka_app_agent_panes(app, window, Some(collect_states), (&raw mut rows).cast())
            };
            rows
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while read().is_empty() {
            assert!(std::time::Instant::now() < deadline, "no agent row");
            poll_ui(app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(read(), [(KukkaProgramState::Blocked, true)]);
        unsafe { crate::kukka_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}
