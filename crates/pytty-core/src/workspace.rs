//! The app model every frontend drives: windows, tabs and split panes, the session behind
//! each pane, the config (with hot reload), keyboard shortcuts and every action.
//! Frontends draw what it describes, forward input to it, and react to its
//! [`WorkspaceEvent`]s. All ids are plain integers and all snapshots plain data, so a C ABI
//! over it stays thin.
//!
//! Threading: a `Workspace` lives on the UI thread. Its [`Notifier`] is called from session
//! threads, the config watcher thread and the UI thread itself; it must only schedule work
//! on the UI thread (then call [`Workspace::poll_events`] and redraw), never call back into
//! the workspace directly.

mod activity;
mod agent_icon;
mod agents;
mod broadcast;
mod command_check;
mod ended;
mod focus_history;
mod insert_path;
mod link_opening;
mod machine_ports;
mod machines;
mod move_machine;
mod navigation;
mod new_sessions;
mod processes;
mod relaunch;
mod restore;
mod send_files;
mod servers;
mod shared;
mod sidebar_look;
mod space_icon;
mod space_name;
mod spaces;
mod tmux;
mod undo;
mod views;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use pytty_vt::{
    CellPoint, ClipboardTarget, CopyModeKey, GridSize, KeyAction, KeyCode, KeyEvent, MatchPreview,
    Mods, MouseAction, MouseButton, MouseEvent, ProgramState, Scroll, SearchQuery, SearchStatus,
};

use crate::action::{
    Action, Binding, Direction, KeyBindings, KeyChord, KeySequence, Platform, ProfileSendBindings,
    SendBinding, SendScope, Shortcut, is_modifier,
};
use crate::config::{
    AgentsSort, Appearance, AutoProfiles, Config, ConfigDiagnostic, ConfigError, ConfigFile,
    ConfigProblem, ConfigValue, ConfigWatcher, EntryKind, NewTabSplit, PaneContext, PaneTitleBars,
    ProblemFix, ProfileRule, TabOrder,
};
use crate::layout::{
    Axis, LayoutRects, PaneId, PinnedRects, Rect, Space, SpaceId, SplitId, Tab, TabId, TabPlace,
    TabSnapshot, WindowId, WindowLayout, ZoomRoot,
};
use crate::links::{self, Hit};
use crate::session::{Cwd, Error, Event, MouseOutcome, PasteOutcome, Result, Session};
use crate::shell_quote::QuotedPaste;
use crate::shortcuts::{self, SendBindingInfo, ShortcutInfo};
use crate::status::AttentionGroup;
use crate::window_placement::{PlaceReport, WindowPlace, WindowPlaces, WindowScreen, WindowTarget};

/// What a notification is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Notify {
    /// A pane has new output to draw (and maybe events to poll).
    Pane(PaneId),
    /// The workspace queued events (layout, clipboard, config...).
    Workspace,
}

/// Called whenever there is something to draw or poll. See the module docs for the rules.
pub type Notifier = Arc<dyn Fn(Notify) + Send + Sync>;

/// Something the frontend must act on. Drained with [`Workspace::poll_events`].
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceEvent {
    /// Create the native window for this id (also sent for windows the frontend opened).
    WindowOpened(WindowId),
    /// Its last tab closed: close the native window.
    WindowClosed(WindowId),
    /// Tabs, splits, ratios, zoom or focus changed: re-read [`Workspace::snapshot`].
    LayoutChanged(WindowId),
    /// A new terminal in `window` could not start, because `machine` does not answer. Tell the
    /// user.
    MachineUnreachable {
        window: WindowId,
        machine: String,
    },
    /// The move of a tab to another machine ([`Workspace::move_tab_to_machine`]) started or
    /// ended: tell the user. `title` is the title of the tab, `machine` the name of the target
    /// for people.
    TabMove {
        window: WindowId,
        tab: TabId,
        title: String,
        machine: String,
        state: TabMoveState,
    },
    /// An event from a pane's session (title, bell, notification, clipboard write, exit).
    Pane {
        pane: PaneId,
        event: Event,
    },
    /// Put text on a clipboard (copy, copy-on-select, primary selection on Linux).
    CopyToClipboard {
        text: String,
        target: ClipboardTarget,
    },
    /// Read a clipboard and pass the text to [`Workspace::paste`].
    PasteRequested {
        pane: PaneId,
        target: ClipboardTarget,
    },
    /// Read the clipboard (as for [`WorkspaceEvent::PasteRequested`] with
    /// [`ClipboardTarget::Standard`]) and pass the text to [`Workspace::paste_escaped`].
    PasteEscapedRequested {
        pane: PaneId,
    },
    /// Show the find bar for a pane; it calls [`Workspace::search_query`].
    ShowFind {
        pane: PaneId,
    },
    /// Toggle or focus the docked multi-line composer for a pane.
    ToggleComposer {
        pane: PaneId,
    },
    /// A pane's search changed: match count (new output, the history searched in the
    /// background), selection (find next/previous) or completeness. Refresh a find bar, or
    /// [`Workspace::search_results`] for Find Globally.
    SearchUpdated {
        pane: PaneId,
        status: SearchStatus,
    },
    /// Bring this window to the front and give it keyboard focus (jumping to a search
    /// match in it).
    ActivateWindow(WindowId),
    /// An action asks for platform UI: show it for `window` (the hotkey window: show or
    /// hide it).
    Ui {
        window: WindowId,
        ui: AppUi,
    },
    /// A window's font size changed (points); relayout its panes.
    FontSizeChanged {
        window: WindowId,
        points: f32,
    },
    ToggleFullscreen(WindowId),
    /// Open the config file with the system's handler (it exists; a template was written if
    /// not). Not sent with `links.editor` set: the core starts the editor.
    OpenConfig(PathBuf),
    /// The config file was (re)loaded; `warnings` lists entries that were ignored, with
    /// their line and column: first the entries that pytty skipped (unknown keys, values of
    /// the wrong type or out of range; their defaults apply), then the others. Clear a
    /// config problem banner when this has none. Also sent without a reload when the
    /// warnings change: the check of the programs of `terminal.command` and the profiles'
    /// commands finished, or a pane could not start its command (it runs the login shell
    /// instead). After a `ConfigFailed`, the problem of the file stays first in `warnings`
    /// until a load succeeds.
    ConfigReloaded {
        warnings: Vec<ConfigDiagnostic>,
    },
    /// The config file failed to load: it has a TOML syntax error (with its line and
    /// column) or cannot be read. The previous config stays in effect.
    ConfigFailed(ConfigDiagnostic),
    /// The user asked to quit.
    Quit,
    /// A pane's profile (automatic switching) or badge changed: re-read
    /// [`Workspace::pane_font_config`] and [`Workspace::pane_badge`]. Colours update by
    /// themselves.
    PaneAppearanceChanged {
        pane: PaneId,
    },
    /// Remove these desktop notifications from the desktop
    /// ([`Workspace::register_notification`]): their pane came into view or closed.
    WithdrawNotifications(Vec<NotificationId>),
    /// The folder that the Insert Path list of `pane` asked for is read: call
    /// [`Workspace::insert_path_items`] again.
    InsertPathReady {
        pane: PaneId,
    },
    /// The files of [`Workspace::send_files`] are where the program in `pane` can read them:
    /// type `text`, their quoted paths with a space at the end. With `confirm`, ask first, as
    /// for [`Workspace::dropped_paths`].
    FilesReady {
        pane: PaneId,
        text: String,
        confirm: bool,
    },
    /// [`Workspace::send_files`] did not work, and nothing was typed: tell the user.
    FilesFailed {
        pane: PaneId,
        error: String,
    },
    /// A newer build of pytty is installed, and its notice is to show: put the banner row of
    /// [`Workspace::update_notice`] in each terminal window, the hotkey window too. It comes
    /// again when one more build is installed. Never on Windows.
    UpdateInstalled,
    /// A key sequence (the prefix, or another first key of a sequence) waits for its second
    /// key in `pane` (`pending`), or the wait ended: show or hide the indicator of `window`,
    /// the window of `pane` when the wait started (the pane can be gone when it ends).
    /// [`Workspace::prefix_pending`] says the same.
    PrefixPending {
        window: WindowId,
        pane: PaneId,
        pending: bool,
    },
    /// Navigation mode of the window started, ended or moved its selection: read
    /// [`Workspace::sidebar_navigation`] and [`Workspace::sidebar_shown`] again. The sidebar
    /// shows while the mode is on.
    SidebarNavigation(WindowId),
}

/// Names a desktop notification of a pane ([`Workspace::register_notification`]). Ids
/// count from 1 in each process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotificationId(u64);

impl NotificationId {
    pub fn get(self) -> u64 {
        self.0
    }
}

/// How to start a new pane's program (scripting, IPC, session restore). Unset fields use the config.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnOptions {
    /// Starting directory; wins over the source pane's directory.
    pub cwd: Option<PathBuf>,
    /// Program and arguments instead of the profile's command or login shell.
    pub command: Option<Vec<String>>,
    /// Profile for the session. `None`: for a split the profile of its pane, for a tab that
    /// of its window, else `default_profile`.
    pub profile: Option<String>,
    /// Extra environment variables applied on top of the profile/config environment.
    pub env: Vec<(String, String)>,
    /// Environment variables to unset for this pane (applied before `env`).
    pub env_remove: Vec<String>,
    /// Target `tyttyy` host (`"local"` or a configured `[[hosts]]` / SSH host name).
    pub host: Option<String>,
    /// Existing `tyttyy` session id or name to attach to on `host`.
    pub session: Option<String>,
    /// Attach as a read-only viewer instead of writer.
    pub viewer: bool,
}

pub use activity::{ActivityEntry, ActivityGroup};
pub use agent_icon::AgentIcon;
pub use agents::{AgentPane, AgentPaneRow, AgentPaneState, AgentsHeading, AgentsListRow};
pub use broadcast::Broadcast;
pub use insert_path::{
    InsertPath, MAX_PATH_ITEMS, PathCompletion, PathItem, PathItemKind, PathList,
};
pub use link_opening::FileLink;
pub use machines::{MachineLink, MachineRow, OwnMachine};
pub use move_machine::TabMoveState;
pub use navigation::{SidebarItem, SidebarNavigation};
pub use processes::{MigrationReport, SessionBackend};
pub use restore::{
    SavedNode, SavedPane, SavedPinned, SavedSession, SavedSpace, SavedTab, SavedWindow,
    default_state_dir,
};
pub use send_files::FileToSend;
pub use servers::{ServerPick, ServerRow};
pub use sidebar_look::{STATE_CONTRAST, SidebarLook};
pub use space_icon::ProjectIcon;
pub use spaces::{
    OpenedTab, SIDEBAR_SPLIT_DEFAULT, SIDEBAR_SPLIT_MAX, SIDEBAR_SPLIT_MIN, SIDEBAR_WIDTH,
    SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN, SpaceSnapshot, WindowSpaces,
};
pub use tmux::TmuxCells;

/// Platform UI an action asks for ([`WorkspaceEvent::Ui`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AppUi {
    /// The settings window (`preferences`).
    Preferences,
    /// The keyboard shortcuts, as [`Workspace::actions`] lists them (`show_shortcuts`).
    Shortcuts,
    /// The multi-column keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`).
    ShortcutsOverlay,
    /// Search and run actions by name (`command_palette`).
    CommandPalette,
    /// A find field over every pane, driving [`Workspace::search_all`] (`find_globally`).
    FindGlobally,
    /// Show or hide the hotkey window (`toggle_hotkey_window`).
    ToggleHotkeyWindow,
    /// The importer of another terminal's settings (`import_settings`): iTerm2's on macOS,
    /// Windows Terminal's on Windows. Only asked for where there is something to import.
    ImportSettings,
    /// Ask before closing: `close_pane`, `close_tab`, `close_window` or `quit` would end
    /// programs that still run (`window.confirm_close`). [`Workspace::close_request`] says
    /// which; answer with [`Workspace::confirm_close`].
    ConfirmClose(CloseRequestId),
    /// A menu at this pane of what [`Workspace::broadcast_choices`] lists: the shortcut of
    /// `broadcast_toggle` is held down. Perform the pick on the pane.
    BroadcastChooser(PaneId),
    /// The activity list: the palette popup over [`Workspace::activity_items`]
    /// (`show_activity`). Read it again when [`Workspace::activity_revision`] changes.
    Activity,
    /// The Insert Path list at the cursor of this pane (`insert_path`): start it with
    /// [`Workspace::insert_path_start`], which can say why there is no list.
    InsertPath(PaneId),
    /// A text field for the name of this space (`rename_space`). [`Workspace::spaces`] has
    /// the name of now; answer with [`Workspace::rename_space`].
    RenameSpace(SpaceId),
}

/// A close waiting for the user's answer ([`AppUi::ConfirmClose`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloseRequest {
    /// `ClosePane`, `CloseTab`, `CloseSpace`, `CloseWindow`, `Quit` or `QuitAndEndPrograms`.
    pub action: Action,
    /// The pane it was performed on.
    pub pane: PaneId,
    /// The panes where programs would end, in layout order ([`Workspace::busy_panes`]);
    /// their [`Session::foreground_process`] names them.
    pub busy: Vec<PaneId>,
}

/// Ready-to-show copy for an [`AppUi::ConfirmClose`] confirmation dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosePrompt {
    /// The close action being confirmed (`ClosePane`, `CloseTab`, `CloseWindow`, `Quit` or
    /// `QuitAndEndPrograms`).
    pub action: Action,
    /// Dialog heading, e.g. `"Close Window?"`, `"Quit and End Programs?"`, `"Quit pytty?"`.
    pub heading: String,
    /// Explanation naming the running programs and what happens to them.
    pub body: String,
    /// Destructive confirm button label (without platform mnemonic), e.g. `"Close Window"`,
    /// `"Quit and End"`, `"Quit"`.
    pub confirm: &'static str,
}

/// Names a [`CloseRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CloseRequestId(u64);

/// Unanswered close requests kept; older ones are forgotten (not closed).
const MAX_CLOSE_REQUESTS: usize = 16;

/// Which panes [`Workspace::busy_panes`] looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaneScope {
    All,
    Window(WindowId),
    /// The tabs of one space, without the pinned pane of its window.
    Space(SpaceId),
    Tab(TabId),
}

/// One pane's matches in a search of all panes (Find Globally).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneMatches {
    pub pane: PaneId,
    pub tab: TabId,
    pub window: WindowId,
    /// Matches found so far.
    pub match_count: usize,
    /// The pane's whole history has been searched.
    pub complete: bool,
    /// The newest match in its line.
    pub first_match_preview: Option<MatchPreview>,
}

/// A window as plain data: the tabs that it shows, which are the tabs of its active space.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSnapshot {
    pub id: WindowId,
    pub active_tab: usize,
    pub font_size: f32,
    /// Pinned members in visual order. Their subtree is one child of every tab's root split.
    pub pinned: Vec<PaneId>,
    pub tabs: Vec<TabSnapshot>,
}

/// An action as a menu, palette or toolbar shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    pub action: Action,
    /// Stable id, e.g. `split:right`; pass it to [`Workspace::perform_id`].
    pub id: String,
    pub title: String,
    /// Bound shortcuts; render with [`KeyChord::label`] and [`KeyChord::key_name`].
    pub shortcuts: Vec<KeyChord>,
    /// Bound key sequences in effect; render with [`KeySequence::label`] and the prefix of
    /// [`Workspace::keybindings`]. A menu shows them as text, or not at all, when the action
    /// has no chord: a native menu key can be one chord only.
    pub sequences: Vec<KeySequence>,
    pub enabled: bool,
    /// Why `enabled` is false; `None` when it is true.
    pub unavailable: Option<Unavailable>,
    /// For toggles (zoom) and radio items (the selected tab).
    pub checked: bool,
}

/// What a chord does now ([`Workspace::chord_use`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChordUse {
    /// It is the shortcut of this action.
    Action(Action),
    /// It is a send-to-terminal binding.
    Send(SendBinding),
    /// It is the prefix key (`[keys] prefix`).
    Prefix,
    /// It starts a key sequence that is not of the prefix.
    SequenceStart,
}

/// Why an action cannot run now. `to_string` tells the user what it needs, for example
/// "Needs two or more panes".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// Copy: nothing is selected.
    NoSelection,
    /// Copy Last Command and Output: no previous command with shell integration.
    NoLastCommand,
    /// Find Next and Find Previous: no search is active.
    NoSearch,
    /// Open Link: no link under the pointer, and the selection is no link.
    NoLink,
    /// The tab has one pane.
    OnePane,
    /// The tab has no pane next to the focused one in this direction.
    NoPaneTowards(Direction),
    /// The window has one tab.
    OneTab,
    /// Select Tab n: the window has fewer than n tabs.
    FewerTabs(u8),
    /// pytty runs without a configuration file.
    NoConfigFile,
    /// No settings of another terminal to import.
    NothingToImport,
    /// No pane of the window broadcasts its input.
    NoBroadcast,
    /// Zoom: the pane is pinned, so it shows next to every tab.
    PinnedPane,
    /// Broadcast to the pinned panes: the window has none.
    NoPinnedPane,
    /// Pin Pane: tmux lays out its own panes.
    TmuxPane,
    /// Insert Path: the shell reports no folder, and the folder of its process is not known.
    NoFolder,
    /// Insert Path: the shell runs on another machine.
    RemoteFolder,
    /// Undo Close: no recently closed pane, tab or window is waiting.
    NothingToUndo,
    /// Relaunch to Update: no newer build of pytty is installed.
    NoNewerBuild,
    /// Last Focused Pane: no other open pane had the focus.
    NoLastPane,
    /// Next Agent, Previous Agent: no other pane is in the agents list. First Agent by
    /// Priority: also when the pane is the first one.
    NoAgentPane,
    /// The pane has no terminal, or the action never runs (`unbind`).
    NotNow,
    /// Send Prefix Key: `[keys] prefix` is empty, or a shortcut has its key.
    NoPrefix,
    /// The space actions: the frontend does not show spaces
    /// ([`Workspace::set_shows_spaces`]).
    NoSpaces,
    /// The space actions: the hotkey window has no spaces.
    HotkeyWindow,
    /// The window has one space.
    OneSpace,
    /// Select Space n and Move Tab to Space n: the window has fewer than n spaces.
    FewerSpaces(u8),
    /// Move Tab to Space n: the tab is in space n.
    SameSpace,
    /// Move Tab to Space: a tab of tmux stays in the space of its client.
    TmuxTab,
    /// Move Space Up: the space is the first one of its window.
    FirstSpace,
    /// Move Space Down: the space is the last one of its window.
    LastSpace,
    /// Next Machine, Previous Machine: the config names no other machine.
    NoMachines,
    /// Move Tab to Space: the space is on another machine
    /// ([`Workspace::move_tab_to_machine`] moves a tab there).
    OtherMachine,
    /// Move Tab to Machine: the tab is on this machine.
    SameMachine,
    /// Move Tab to Machine: a program runs in the tab, and the config has no
    /// `[[hosts]] move_command` for the machine.
    NoMoveCommand,
    /// Move Tab to Machine: the tab moves already.
    Moving,
}

impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::NoSelection => "Needs a selection",
            Self::NoLastCommand => "Needs a previous command",
            Self::NoSearch => "Needs an active search",
            Self::NoLink => "Needs a hovered or selected link",
            Self::OnePane => "Needs two or more panes",
            Self::NoPaneTowards(Direction::Left) => "Needs a pane to the left",
            Self::NoPaneTowards(Direction::Right) => "Needs a pane to the right",
            Self::NoPaneTowards(Direction::Up) => "Needs a pane above",
            Self::NoPaneTowards(Direction::Down) => "Needs a pane below",
            Self::OneTab => "Needs two or more tabs",
            Self::FewerTabs(n) => return write!(f, "Needs {n} or more tabs"),
            Self::NoConfigFile => "Needs a configuration file",
            // As `import_available` decides.
            Self::NothingToImport if cfg!(target_os = "macos") => "Needs iTerm2 settings",
            Self::NothingToImport if cfg!(windows) => "Needs Windows Terminal settings",
            Self::NothingToImport => "Not available on this system",
            Self::NoBroadcast => "Needs an active broadcast",
            Self::PinnedPane => "Not for a pinned pane",
            Self::NoPinnedPane => "Needs a pinned pane",
            Self::TmuxPane => "Not for a tmux pane",
            Self::NoFolder => "Needs the folder of the shell",
            Self::RemoteFolder => "Needs a shell on this machine",
            Self::NothingToUndo => "Nothing recently closed",
            Self::NoNewerBuild => "Needs a newer installed build",
            Self::NoPrefix => "Needs a prefix key",
            Self::NoLastPane => "Needs a pane that had the focus before",
            Self::NoSpaces => "Not available yet",
            Self::HotkeyWindow => "Not for the hotkey window",
            Self::OneSpace => "Needs two or more spaces",
            Self::FewerSpaces(n) => return write!(f, "Needs {n} or more spaces"),
            Self::NoMachines => "Needs another machine",
            Self::OtherMachine => "The space is on another machine",
            Self::SameMachine => "The tab is on this machine",
            Self::NoMoveCommand => "Needs a move command for the machine",
            Self::Moving => "The tab moves to another machine",
            Self::SameSpace => "The tab is in this space",
            Self::TmuxTab => "Not for a tmux tab",
            Self::FirstSpace => "The space is first",
            Self::LastSpace => "The space is last",
            Self::NoAgentPane => "Needs another pane in the Agents list",
            Self::NotNow => "Not available now",
        };
        f.write_str(text)
    }
}

struct Pane {
    attention: AttentionGroup,
    /// Its `done` record came while the user was in the pane, and did not end yet: leaving the
    /// pane ends the result too, and `attention` does not count it, so that the tab of the
    /// user does not move.
    done_in_focus: bool,
    session: Arc<Session>,
    window: WindowId,
    /// The profile it was started with (`None`: the default profile).
    profile: Option<String>,
    /// Last known local working directory (spawn directory or OSC 7), cached so live
    /// session checkpoints never lock the VT or query the host agent.
    cwd: Option<PathBuf>,
    /// Set by scripting; wins over the profile's badge.
    badge: Option<String>,
    /// Set by `toggle_timestamps`; wins over [`Config::timestamps`].
    timestamps: Option<bool>,
    /// Per-pane font zoom (`IncreaseFontSize` / `DecreaseFontSize`), in points relative to
    /// `config.font.size`; `None` uses the window/config default.
    font_size: Option<f32>,
    /// The tmux pane it shows, for panes of a tmux client.
    tmux: Option<tmux::TmuxPane>,
    /// How its program started; `None` for a tmux pane, which has no program here.
    start: Option<ended::Start>,
    /// Explicit per-pane command it was launched with (`None` for profile/default shell).
    /// When running a restored foreground command, holds the underlying usual command.
    launch_command: Option<Vec<String>>,
    /// Explicit per-pane environment overrides it was launched with (before shell integration).
    launch_env: Vec<(String, String)>,
    /// Explicit per-pane environment variables unset on launch.
    launch_env_remove: Vec<String>,
    /// Saved foreground command currently running as this pane's root process after restore.
    restored_foreground: Option<restore::RestoredCommand>,
    /// Explicit restore command registered via scripting/IPC (`set-restore-command`).
    restore_override: Option<restore::RestoreCommandOverride>,
    /// True when this pane was adopted from an orphaned daemon session without saved launch metadata.
    adopted: bool,
}

struct Window {
    tab_dragging: bool,
    id: WindowId,
    layout: WindowLayout,
    font_size: f32,
    /// The profile of its new tabs: the one it was opened with (`None`: `default_profile`).
    /// The open tabs keep their own. Not for the hotkey window, which has `hotkey.profile`.
    /// Saved with the session.
    profile: Option<String>,
    focused: bool,
    /// When it last got the focus ([`Workspace::set_window_focused`]); 0: never. A save
    /// writes the windows in this order.
    focused_at: u64,
    /// Where it belongs and where it was, for restoring, and the target it waits for.
    places: WindowPlaces,
    /// Panes that type together ([`Workspace::set_broadcast`]).
    broadcast: Option<Broadcast>,
    /// The sidebar is shown (`true`) or hidden (`false`) whatever the number of spaces;
    /// none: it follows the number of spaces. Saved with the session.
    sidebar: Option<bool>,
    /// The width of the sidebar that the user set ([`Workspace::set_sidebar_width`]); none:
    /// [`SIDEBAR_WIDTH`]. Saved with the session.
    sidebar_width: Option<u32>,
    /// The divider of the sidebar that the user set ([`Workspace::set_sidebar_split`]).
    /// Saved with the session.
    sidebar_split: Option<u32>,
    /// The order of the agents list that the user chose in this window
    /// (`toggle_agents_sort`), never the same as `[sidebar] agents_sort`; none: the setting.
    /// Saved with the session.
    agents_sort: Option<AgentsSort>,
    /// The space that the window showed last on each machine (`None`: this computer).
    machine_spaces: BTreeMap<Option<String>, SpaceId>,
    kind: views::ViewKind,
    /// The last value of [`Workspace::used_count`] when the user used it; 0: never.
    used: u64,
    /// The room for the terminals in it ([`Workspace::set_view_size`]).
    sizes: HashMap<PaneId, GridSize>,
}

impl Window {
    /// A new window, not focused, at the place and in the state the frontend gives it.
    fn new(id: WindowId, layout: WindowLayout, font_size: f32) -> Self {
        Self {
            tab_dragging: false,
            id,
            layout,
            font_size,
            profile: None,
            focused: false,
            focused_at: 0,
            places: WindowPlaces::default(),
            broadcast: None,
            sidebar: None,
            sidebar_width: None,
            sidebar_split: None,
            agents_sort: None,
            machine_spaces: BTreeMap::new(),
            kind: views::ViewKind::Window,
            used: 0,
            sizes: HashMap::new(),
        }
    }
}

/// A window's position and size, saved with the session: in the frontend's units (points),
/// or in logical pixels from the top left corner of the screen of its place
/// ([`crate::window_placement::WindowPlace`]).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WindowFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// How a window is shown, saved with the session. Maximized and full screen are states, not
/// sizes: the [`WindowFrame`] keeps the normal size, which the window gets back when it
/// leaves the state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowState {
    #[default]
    Normal,
    Maximized,
    Fullscreen,
}

/// A key sequence that waits for its second key: in `pane` of `window`, after the chord
/// `first`.
#[derive(Clone, Copy, Debug)]
struct PendingSequence {
    window: WindowId,
    pane: PaneId,
    first: KeyChord,
    /// Physical key code of the first key press.
    first_code: KeyCode,
    /// Whether `first_code` is still held down (for single-key prefixes).
    first_held: bool,
}

/// Active held-prefix `first_agent` cycle: while the user keeps the prefix key (or its
/// modifier, such as `Ctrl` in `ctrl+f`) held down after `prefix+space`, further presses of
/// `second` repeat `Action::FirstAgent` and the prefix indicator stays on screen.
#[derive(Clone, Copy, Debug)]
struct HeldPrefixCycle {
    /// The window and pane currently showing the prefix indicator for the held cycle.
    window: WindowId,
    pane: PaneId,
    /// Prefix chord shown in the indicator (e.g. `ctrl+f` or `§`).
    prefix: KeyChord,
    /// Physical key code of the prefix key press (e.g. `KeyCode::KeyF` or `KeyCode::Section`).
    prefix_code: KeyCode,
    /// The second chord that runs `Action::FirstAgent` (e.g. `space`).
    second: KeyChord,
}

impl HeldPrefixCycle {
    /// Whether `event` is a `Press` of the cycle's second chord while the prefix (or its
    /// modifiers) stays held.
    fn matches_second(&self, event: &KeyEvent) -> bool {
        if event.action != KeyAction::Press || is_modifier(event.code) {
            return false;
        }
        if self.prefix.mods.is_empty() {
            return KeyBindings::event_chords(event).any(|chord| chord == self.second);
        }
        if !event.mods.binding_mods().contains(self.prefix.mods) {
            return false;
        }
        let strip = self.prefix.mods - self.second.mods;
        let normalized = KeyEvent {
            mods: event.mods & !strip,
            ..event.clone()
        };
        KeyBindings::event_chords(&normalized).any(|chord| chord == self.second)
    }

    /// Whether `event` is a repeat of the held prefix key itself.
    fn repeats_prefix(&self, event: &KeyEvent) -> bool {
        event.action == KeyAction::Repeat && event.code == self.prefix_code
    }

    /// Whether `key_is_bound` / `key_is_bound_in` claims `event` before the input method.
    fn claims(&self, event: &KeyEvent) -> bool {
        self.matches_second(event) || self.repeats_prefix(event)
    }

    /// Whether releasing `code` ends the prefix hold.
    fn released_by(&self, code: KeyCode) -> bool {
        if self.prefix.mods.is_empty() {
            code == self.prefix_code
        } else {
            modifier_of_key(code).intersects(self.prefix.mods)
        }
    }
}

/// The modifier bit that a modifier key toggles, or empty for non-modifier keys.
fn modifier_of_key(code: KeyCode) -> Mods {
    match code {
        KeyCode::ShiftLeft | KeyCode::ShiftRight => Mods::SHIFT,
        KeyCode::ControlLeft | KeyCode::ControlRight => Mods::CTRL,
        KeyCode::AltLeft | KeyCode::AltRight => Mods::ALT,
        KeyCode::MetaLeft | KeyCode::MetaRight => Mods::SUPER,
        _ => Mods::empty(),
    }
}

/// The second key of the last key sequence while it is held.
#[derive(Clone, Copy, Debug)]
struct HeldSequence {
    code: KeyCode,
    /// The action of the sequence: a repeat runs it again when it repeats. `None`: the two
    /// keys have no sequence, and the repeats go nowhere (ADR 0029).
    action: Option<Action>,
    /// The action gave the keyboard to another pane, also of another window. A frontend
    /// whose terminal views keep their own held keys (Linux) sends the first repeat to the
    /// new view as a press.
    other_pane: bool,
}

impl HeldSequence {
    /// Whether `event` is a repeat of the key, also as a press in the other pane.
    fn repeats(&self, event: &KeyEvent) -> bool {
        event.code == self.code
            && match event.action {
                KeyAction::Repeat => true,
                KeyAction::Press => self.other_pane,
                KeyAction::Release => false,
            }
    }
}

/// How far one `resize_pane` step moves a divider, as a share of the split.
const RESIZE_STEP: f32 = 0.05;
const FONT_SIZE_RANGE: (f32, f32) = (6.0, 72.0);

/// Per-pane state of the docked multi-line composer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ComposerState {
    open: bool,
    draft: String,
}

/// The app model; see the module docs.
pub struct Workspace {
    config: Config,
    config_file: Option<ConfigFile>,
    appearance: Appearance,
    platform: Platform,
    bindings: KeyBindings,
    profile_send_bindings: BTreeMap<String, ProfileSendBindings>,
    windows: Vec<Window>,
    /// All windows but the hotkey window show one set of spaces ([`Workspace::open_view`]).
    shares_windows: bool,
    /// [`Workspace::set_windows_unseen`].
    windows_unseen: bool,
    /// The part in a cluster (`[cluster]`).
    shared: shared::Shared,
    /// Counts [`Workspace::use_view`].
    used_count: u64,
    /// The frontend's hotkey window ([`Workspace::set_hotkey_window`]), never saved.
    hotkey_window: Option<WindowId>,
    /// The last saved window, as the user closed it ([`Workspace::save_session`]).
    closed_window: Option<restore::ClosedWindow>,
    panes: HashMap<PaneId, Pane>,
    /// Keys that the core took at their press and that have had no release yet: `key`
    /// swallows their release. Navigation mode takes a press of a key in the set as a repeat.
    consumed_keys: HashSet<KeyCode>,
    /// The key sequence that waits for its second key (ADR 0029).
    pending_sequence: Option<PendingSequence>,
    /// Active held-prefix `first_agent` cycle while the prefix key or its modifier stays down.
    held_prefix_cycle: Option<HeldPrefixCycle>,
    /// The second key of the last key sequence while it is held: a repeat of the key runs
    /// the action again when it repeats, and never goes to the program.
    held_sequence: Option<HeldSequence>,
    /// The key of the mode or the shortcut of `navigate_sidebar` that ended navigation mode,
    /// while it is held: its repeats and a new press of it (the first repeat in another
    /// terminal view of a frontend) never go to a program.
    navigation_end_key: Option<KeyCode>,
    /// The last press of the prefix key, for `send_prefix`.
    prefix_press: Option<(KeyChord, KeyEvent)>,
    /// The pane with an underlined link.
    hovered: Option<PaneId>,
    events: Vec<WorkspaceEvent>,
    notifier: Notifier,
    notify_pending: Arc<AtomicBool>,
    /// A config the watcher loaded, applied on the UI thread in `poll_events`.
    reloaded: Arc<Mutex<Option<std::result::Result<Config, ConfigError>>>>,
    _watcher: Option<ConfigWatcher>,
    /// Profiles applied by `[[profiles.<name>.when]]` rules.
    auto_profiles: AutoProfiles,
    /// Panes whose shell reported a prompt mark (OSC 133): shell integration is active.
    prompt_panes: HashSet<PaneId>,
    /// Extra environment for new sessions (e.g. `PYTTY_SOCKET`).
    session_env: Vec<(String, String)>,
    startup_finished: bool,
    close_requests: Vec<(CloseRequestId, CloseRequest)>,
    next_close_request: u64,
    /// The desktop notifications of each pane that are still on the desktop.
    notifications: HashMap<PaneId, Vec<NotificationId>>,
    next_notification: u64,
    /// Counts the changes of what the activity list can show ([`Workspace::activity_revision`]).
    activity_revision: u64,
    /// [`Workspace::spaces_revision`].
    spaces_revision: u64,
    /// tmux clients in control mode (`tmux -CC`).
    tmux: Vec<tmux::TmuxClient>,
    /// Every pane of every window types together ([`Workspace::set_broadcast_all`]).
    broadcast_all: bool,
    /// While set, only this pane's typing reaches its group ([`Workspace::set_broadcast_source`]).
    broadcast_source: Option<PaneId>,
    /// The last `broadcast_toggle`, while its key may still repeat.
    broadcast_press: Option<broadcast::BroadcastPress>,
    command_problems: command_check::CommandProblems,
    /// The folder that Insert Path reads.
    insert_path: insert_path::Listing,
    sending: send_files::Sending,
    machine_ports: machine_ports::MachinePorts,
    /// Why the last load of the config file failed, until a load succeeds: the first line
    /// of the config warnings.
    config_failure: Option<ConfigDiagnostic>,
    /// Why the config file is not watched (no hot reload): the last line of the config
    /// warnings.
    watch_failure: Option<ConfigDiagnostic>,
    /// A program that ends sooner than this after its start ended at once
    /// ([`ended::QUICK_EXIT`]; tests change it).
    quick_exit: std::time::Duration,
    /// The daemon that programs outlive the app in (`[restore] processes`).
    processes: processes::Processes,
    servers: servers::Servers,
    /// The connected screens ([`Workspace::set_screens`]).
    screens: Vec<WindowScreen>,
    /// The last value of `Window::focused_at`.
    focus_count: u64,
    /// The panes that had the keyboard focus, for `focus_last_pane`.
    focus_history: focus_history::FocusHistory,
    /// Navigation mode, while it is on in a window (`navigate_sidebar`).
    navigation: Option<navigation::Navigation>,
    repository_names: space_name::RepositoryNames,
    project_icons: space_icon::ProjectIcons,
    /// The frontend shows spaces ([`Workspace::set_shows_spaces`]).
    shows_spaces: bool,
    /// The frontend shows machines ([`Workspace::set_shows_machines`]).
    shows_machines: bool,
    own_machine: Option<machines::OwnMachine>,
    /// The connection to each other machine at the last look, for `spaces_revision`.
    machine_links: Vec<(String, MachineLink, Option<String>)>,
    /// The tabs on their way to another machine.
    moves: move_machine::TabMoves,
    /// The program names of the panes, for the agents list.
    agent_panes: agents::AgentPanes,
    /// Set when pane membership or `prompt_panes` changed so `Watcher::sync` rebuilds
    /// `inbox.panes`.
    agent_watcher_dirty: bool,
    /// Debounced background writer that keeps `session.toml` current while running.
    checkpoint: restore::Checkpointer,
    /// Set whenever saved session state changes; drained once at the end of `poll_events`
    /// so bursts and mid-mutation states never trigger redundant layout walks.
    checkpoint_dirty: bool,
    /// Recently closed panes, tabs and windows kept alive until `[window] undo_close_seconds`.
    undo: undo::UndoClose,
    /// A newer installed build ([`Workspace::watch_installed_build`]).
    updates: crate::update::Updates,
    /// Relaunch to Update, and the launch that follows it.
    restart: relaunch::Restart,
    /// Per-pane composer open state and unsent draft text.
    composer: HashMap<PaneId, ComposerState>,
    #[cfg(test)]
    undo_timeout_override: Option<std::time::Duration>,
}

/// How a new pane's terminal starts.
#[derive(Clone, Copy)]
enum PaneStart<'a> {
    /// A new program on an empty terminal.
    Fresh,
    /// A new program below the contents of a snapshot (restoring).
    Below(&'a [u8]),
    /// The program of a legacy `pytty-ptyd` daemon session, carrying on (restoring), in a
    /// pane with the id the program knows it by when that is free.
    Attach(pytty_pty::SessionId, PaneId),
    /// Re-attach to a local `tyttyy` session, reusing the pane id when non-zero and free,
    /// optionally restoring terminal contents from `session.toml`'s snapshot when present.
    AttachTyttyy(PaneId, Option<&'a [u8]>),
    /// Re-attach to a `tyttyy` session of a remote host (restoring). The pane opens at once
    /// and fills when the host answers.
    AttachLater,
}

impl<'a> PaneStart<'a> {
    /// A new program, below `contents` when there are any.
    fn below(contents: Option<&'a [u8]>) -> Self {
        contents.map_or(Self::Fresh, Self::Below)
    }
}

impl Workspace {
    /// A workspace with `config` and no config file. Returns config warnings.
    pub fn new(config: Config, notifier: Notifier) -> (Self, Vec<ConfigDiagnostic>) {
        let platform = Platform::current();
        let bindings = config.keybindings(platform).0;
        let profile_send_bindings = config.profile_send_bindings().0;
        let warnings = config.diagnostics(platform);
        let mut workspace = Self {
            config,
            config_file: None,
            appearance: Appearance::Dark,
            platform,
            bindings,
            profile_send_bindings,
            windows: Vec::new(),
            shares_windows: false,
            windows_unseen: false,
            used_count: 0,
            shared: Default::default(),
            hotkey_window: None,
            closed_window: None,
            panes: HashMap::new(),
            consumed_keys: HashSet::new(),
            pending_sequence: None,
            held_prefix_cycle: None,
            held_sequence: None,
            navigation_end_key: None,
            prefix_press: None,
            hovered: None,
            events: Vec::new(),
            notifier,
            notify_pending: Arc::new(AtomicBool::new(false)),
            reloaded: Arc::new(Mutex::new(None)),
            _watcher: None,
            auto_profiles: AutoProfiles::default(),
            prompt_panes: HashSet::new(),
            session_env: Vec::new(),
            startup_finished: false,
            close_requests: Vec::new(),
            next_close_request: 0,
            notifications: HashMap::new(),
            next_notification: 0,
            activity_revision: 0,
            spaces_revision: 0,
            tmux: Vec::new(),
            broadcast_all: false,
            broadcast_source: None,
            broadcast_press: None,
            processes: processes::Processes::default(),
            servers: servers::Servers::default(),
            command_problems: Default::default(),
            insert_path: Default::default(),
            sending: Default::default(),
            machine_ports: Default::default(),
            config_failure: None,
            watch_failure: None,
            quick_exit: ended::QUICK_EXIT,
            screens: Vec::new(),
            focus_count: 0,
            focus_history: Default::default(),
            navigation: None,
            repository_names: Default::default(),
            project_icons: Default::default(),
            shows_spaces: false,
            shows_machines: false,
            own_machine: None,
            machine_links: Vec::new(),
            moves: Default::default(),
            agent_panes: Default::default(),
            agent_watcher_dirty: true,
            checkpoint: restore::Checkpointer::default(),
            checkpoint_dirty: false,
            undo: undo::UndoClose::default(),
            updates: Default::default(),
            restart: Default::default(),
            composer: HashMap::new(),
            #[cfg(test)]
            undo_timeout_override: None,
        };
        workspace.set_reported_warnings(&warnings);
        workspace.check_commands();
        (workspace, warnings)
    }

    /// Load the config file (at `path`, or the platform location) and reload it whenever
    /// it changes. The entries that pytty cannot use are skipped; a file with a syntax error
    /// falls back to the defaults. Problems are returned.
    pub fn load(path: Option<PathBuf>, notifier: Notifier) -> (Self, Vec<ConfigDiagnostic>) {
        let file = path
            .map(ConfigFile::new)
            .or_else(ConfigFile::at_default_path);
        let mut failure = None;
        let config = file
            .as_ref()
            .map(ConfigFile::load)
            .transpose()
            .unwrap_or_else(|err| {
                failure = Some(err.diagnostic());
                None
            })
            .unwrap_or_default();
        let (mut workspace, _) = Self::new(config, notifier);
        workspace.config_failure = failure;
        if let Some(file) = file {
            let reloaded = workspace.reloaded.clone();
            let notifier = workspace.notifier.clone();
            let pending = workspace.notify_pending.clone();
            let watcher = file.watch(move |result| {
                *reloaded.lock() = Some(result);
                if !pending.swap(true, Ordering::AcqRel) {
                    notifier(Notify::Workspace);
                }
            });
            match watcher {
                Ok(watcher) => workspace._watcher = Some(watcher),
                Err(err) => {
                    workspace.watch_failure = Some(ConfigDiagnostic::new(format!(
                        "config hot reload is off: {err}"
                    )))
                }
            }
            workspace.config_file = Some(file);
        }
        let diagnostics = workspace.config_warnings();
        workspace.set_reported_warnings(&diagnostics);
        (workspace, diagnostics)
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn config_path(&self) -> Option<&Path> {
        self.config_file.as_ref().map(ConfigFile::path)
    }

    /// Set one option in the config file (`font.size`, `theme.dark`...), keeping the
    /// file's comments, and apply it now (`ConfigReloaded` follows). `ConfigValue::Unset`
    /// restores the default. Invalid keys and values are rejected without writing.
    pub fn set_config(
        &mut self,
        key: &str,
        value: impl Into<ConfigValue>,
    ) -> std::result::Result<(), ConfigError> {
        let file = self.config_file.as_ref().ok_or(ConfigError::NoFile)?;
        let config = file.set(key, value)?;
        self.apply_config(Ok(config));
        Ok(())
    }

    /// The config problems for the banner of each terminal window and for the problem list of
    /// the settings window, with what the user can do about each: the warnings of the last
    /// `ConfigReloaded` ([`Workspace::config_warnings_shown`]). While the file has a syntax
    /// error (after a `ConfigFailed`), only that problem: pytty reads none of the file, and
    /// the other warnings are of an older text. [`ProblemBanner::of`] gives the banner.
    ///
    /// [`ProblemBanner::of`]: crate::config::ProblemBanner::of
    pub fn config_problems(&self) -> Vec<ConfigProblem> {
        if let Some(failure) = &self.config_failure {
            return vec![ConfigProblem {
                diagnostic: failure.clone(),
                fix: None,
                option: None,
            }];
        }
        self.config_warnings_shown()
            .iter()
            .map(|warning| self.config.problem(warning))
            .collect()
    }

    /// Apply `fix` (of one of [`Workspace::config_problems`]) to the config file and apply
    /// the file (`ConfigReloaded` follows: the banner of every window and the problem list
    /// update). Only when the file as it is now still has that faulty entry at that place
    /// (another program or window can have changed it): else [`ConfigError::Changed`], the
    /// file stays as it is and pytty reads it again.
    pub fn fix_config_problem(&mut self, fix: &ProblemFix) -> std::result::Result<(), ConfigError> {
        let file = self.config_file.as_ref().ok_or(ConfigError::NoFile)?;
        match file.fix(fix) {
            Ok(config) => {
                self.apply_config(Ok(config));
                Ok(())
            }
            Err(ConfigError::Changed) => {
                self.reload_config();
                Err(ConfigError::Changed)
            }
            Err(err) => Err(err),
        }
    }

    /// Open a new tab after `target` (`Action::NewTab`) or a new window (`Action::NewWindow`)
    /// whose session uses profile `profile`: the profiles of the command palette and the
    /// menus "New Tab with Profile" and "New Window with Profile". Without `target` both open
    /// a window. `profile` can be the built-in one ([`Config::built_in_profile`]).
    /// `Ok(false)` for a profile that the config does not have (a menu from before a rename
    /// or a delete) and for other actions.
    pub fn open_with_profile(
        &mut self,
        action: Action,
        target: Option<PaneId>,
        profile: &str,
    ) -> Result<bool> {
        if !self.config.has_profile(profile)
            || !matches!(action, Action::NewTab | Action::NewWindow)
        {
            return Ok(false);
        }
        let spawn = SpawnOptions {
            profile: Some(profile.to_owned()),
            ..SpawnOptions::default()
        };
        match target {
            Some(pane) => self.perform_with(action, pane, &spawn),
            None => {
                self.open_window_with(None, &spawn)?;
                Ok(true)
            }
        }
    }

    /// Add an empty profile to the config file and apply it, like
    /// [`Workspace::set_config`]. See [`ConfigFile::create_profile`]; the fields of a profile
    /// are options (`Config::profile_options`), set with `set_config`.
    pub fn create_profile(&mut self, name: &str) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.create_profile(name), None, None)
    }

    /// Add a copy of profile `source` called `name` ([`ConfigFile::duplicate_profile`]).
    pub fn duplicate_profile(
        &mut self,
        source: &str,
        name: &str,
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.duplicate_profile(source, name), None, None)
    }

    /// Rename profile `old` in the config file and where it names the profile
    /// ([`ConfigFile::rename_profile`]); the open panes and windows of the profile keep it.
    pub fn rename_profile(&mut self, old: &str, new: &str) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.rename_profile(old, new), Some(old), Some(new))
    }

    /// Delete profile `name` and the references to it ([`ConfigFile::delete_profile`]);
    /// its open panes and windows use the default profile.
    pub fn delete_profile(&mut self, name: &str) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.delete_profile(name), Some(name), None)
    }

    /// Replace the `when` rules of profile `name` ([`ConfigFile::set_profile_rules`]).
    pub fn set_profile_rules(
        &mut self,
        name: &str,
        rules: &[ProfileRule],
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.set_profile_rules(name, rules), None, None)
    }

    /// Clear all overrides, `when` rules, and `keybindings` of profile `name`, keeping the
    /// profile table intact so it inherits every general setting ([`ConfigFile::reset_profile`]).
    pub fn reset_profile(&mut self, name: &str) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.reset_profile(name), None, None)
    }

    /// Replace `config.toml` with the default template and reload ([`ConfigFile::reset_to_defaults`]).
    /// Custom colour schemes in `themes/` are kept.
    pub fn reset_all_settings(&mut self) -> std::result::Result<(), ConfigError> {
        let file = self.config_file.as_ref().ok_or(ConfigError::NoFile)?;
        let config = file.reset_to_defaults()?;
        let mut profile_changed = false;
        for profile in self.stored_profiles() {
            profile_changed |= profile.take_if(|name| !config.has_profile(name)).is_some();
        }
        self.apply_config(Ok(config));
        if profile_changed {
            self.mark_checkpoint_dirty();
        }
        Ok(())
    }

    /// Add a trigger or a link rule at the end of its list in the config file and apply it
    /// ([`ConfigFile::add_entry`]); the values must have no problem
    /// ([`Config::check_entry`]).
    pub fn add_entry(
        &mut self,
        kind: EntryKind,
        values: &[Option<String>],
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.add_entry(kind, values), None, None)
    }

    /// Replace entry `index` of [`Config::entries`] ([`ConfigFile::set_entry`]).
    pub fn set_entry(
        &mut self,
        kind: EntryKind,
        index: usize,
        values: &[Option<String>],
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.set_entry(kind, index, values), None, None)
    }

    /// Remove entry `index` ([`ConfigFile::delete_entry`]).
    pub fn delete_entry(
        &mut self,
        kind: EntryKind,
        index: usize,
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.delete_entry(kind, index), None, None)
    }

    /// Move entry `from` to the index `to` ([`ConfigFile::move_entry`]).
    pub fn move_entry(
        &mut self,
        kind: EntryKind,
        from: usize,
        to: usize,
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.move_entry(kind, from, to), None, None)
    }

    /// The profile of each pane and window, also of those that Undo Close can bring back.
    fn stored_profiles(&mut self) -> impl Iterator<Item = &mut Option<String>> {
        let panes = self.panes.values_mut().map(|pane| &mut pane.profile);
        let windows = self.windows.iter_mut().map(|window| &mut window.profile);
        panes.chain(windows).chain(self.undo.profiles())
    }

    /// Edit the profiles of the config file, give the panes and windows of profile `old` the
    /// profile `new` (`None`: the default profile), then apply the new config.
    fn edit_profiles(
        &mut self,
        edit: impl FnOnce(&ConfigFile) -> std::result::Result<Config, ConfigError>,
        old: Option<&str>,
        new: Option<&str>,
    ) -> std::result::Result<(), ConfigError> {
        let file = self.config_file.as_ref().ok_or(ConfigError::NoFile)?;
        let config = edit(file)?;
        let mut profile_changed = false;
        if let Some(old) = old {
            for profile in self.stored_profiles() {
                if profile.as_deref() == Some(old) {
                    *profile = new.map(str::to_owned);
                    profile_changed = true;
                }
            }
        }
        self.apply_config(Ok(config));
        if profile_changed {
            self.mark_checkpoint_dirty();
        }
        Ok(())
    }

    /// Every action with its shortcuts in effect and its platform defaults, for a shortcut
    /// editor. The space actions are not in the list while the frontend does not show
    /// spaces ([`Workspace::set_shows_spaces`]): their shortcuts would do nothing.
    pub fn shortcuts(&self) -> Vec<ShortcutInfo> {
        self.without_hidden(self.config.shortcuts(self.platform))
    }

    /// The actions that the search of a Keyboard Shortcuts page finds for `query`, best
    /// first ([`Config::search_shortcuts`]), without the actions that
    /// [`Workspace::shortcuts`] leaves out.
    pub fn search_shortcuts(&self, query: &str) -> Vec<ShortcutInfo> {
        self.without_hidden(self.config.search_shortcuts(self.platform, query))
    }

    /// Grouped active keybindings for the shortcuts overlay (`AppUi::ShortcutsOverlay`),
    /// following [`crate::menu_bar::MENU_BAR`] and omitting unbound or unavailable actions.
    pub fn shortcuts_overlay(&self) -> Vec<crate::shortcuts::ShortcutOverlayGroup> {
        crate::shortcuts::build_shortcuts_overlay(&self.bindings, self.platform, |action| {
            self.shows_action(action)
        })
    }

    /// The prefix key in effect formatted for the current platform (e.g. `"Ctrl+F"` or
    /// `"⌃F"`), or `None` while the prefix is off.
    pub fn prefix_label(&self) -> Option<String> {
        self.bindings
            .prefix()
            .map(|chord| chord.label(self.platform))
    }

    fn without_hidden(&self, mut shortcuts: Vec<ShortcutInfo>) -> Vec<ShortcutInfo> {
        shortcuts.retain(|info| self.shows_action(info.action));
        shortcuts
    }

    /// Whether the frontend shows what `action` acts on: the spaces and the machines.
    pub(crate) fn shows_action(&self, action: Action) -> bool {
        (self.shows_spaces || !action.needs_spaces())
            && (self.shows_machines || !action.needs_machines())
    }

    /// The action that has `chord` now, if any: a shortcut editor shows it as a conflict.
    /// [`Workspace::chord_use`] also knows the prefix and the first keys of key sequences.
    pub fn shortcut_owner(&self, chord: &KeyChord) -> Option<Action> {
        self.bindings.action_for(chord)
    }

    /// What `chord` does now, if anything: a shortcut editor shows it as a conflict. A
    /// shortcut on the prefix turns the prefix off; a shortcut on the first key of a key
    /// sequence turns the sequence off (ADR 0029).
    pub fn chord_use(&self, chord: &KeyChord) -> Option<ChordUse> {
        if self.bindings.prefix() == Some(*chord) {
            Some(ChordUse::Prefix)
        } else if self.bindings.starts_sequence(chord) {
            Some(ChordUse::SequenceStart)
        } else {
            match self.bindings.binding_for(chord) {
                Some(Binding::Action(action)) => Some(ChordUse::Action(*action)),
                Some(Binding::Send(send)) => Some(ChordUse::Send(send.clone())),
                None => None,
            }
        }
    }

    /// The action that has key sequence `sequence` now, also when the action has it in
    /// another spelling (`ctrl+f a` is `prefix+a` while the prefix is `ctrl+f`).
    pub fn sequence_owner(&self, sequence: &KeySequence) -> Option<Action> {
        self.sequence_binding_owner(sequence)
            .and_then(|b| b.as_action())
    }

    /// Any binding (app action or send binding) that owns `sequence` now.
    pub fn sequence_binding_owner(&self, sequence: &KeySequence) -> Option<Binding> {
        let prefix = self.bindings.prefix();
        let wanted = sequence.chords(prefix);
        self.bindings
            .all_sequences()
            .find(|(s, _)| s == sequence || (wanted.is_some() && s.chords(prefix) == wanted))
            .map(|(_, binding)| binding.clone())
    }

    /// Active global send-to-terminal bindings and any unbound built-in defaults.
    pub fn send_bindings(&self) -> Vec<SendBindingInfo> {
        self.config.send_bindings(self.platform)
    }

    /// Per-profile send-to-terminal bindings and explicit `unbind` entries for `profile`.
    pub fn profile_send_bindings_info(&self, profile: &str) -> Vec<SendBindingInfo> {
        self.config.profile_send_bindings_info(profile)
    }

    /// True when `[keybindings]` has entries or `[keys] prefix` differs from the default.
    pub fn has_custom_shortcuts(&self) -> bool {
        self.config.has_custom_shortcuts(self.platform)
    }

    /// True when any profile defines entries in `[profiles.<name>.keybindings]`.
    pub fn has_profile_keybindings(&self) -> bool {
        self.config.has_profile_keybindings()
    }

    /// Count of profiles that define entries in `[profiles.<name>.keybindings]`.
    pub fn profiles_with_keybindings_count(&self) -> usize {
        self.config.profiles_with_keybindings_count()
    }

    /// Bind `shortcut` in `[keybindings]` to `binding` and apply it.
    pub fn set_send_binding(
        &mut self,
        shortcut: Shortcut,
        binding: SendBinding,
    ) -> std::result::Result<(), ConfigError> {
        let edits =
            shortcuts::set_send_binding_edits(&self.config, self.platform, shortcut, &binding);
        self.write_keybindings(&edits)
    }

    /// Remove a global send binding on `shortcut` (writing `"unbind"` if it is a default).
    pub fn remove_send_binding(
        &mut self,
        shortcut: Shortcut,
    ) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::remove_send_binding_edits(&self.config, self.platform, shortcut);
        self.write_keybindings(&edits)
    }

    /// Revert `shortcut` in `[keybindings]` back to its platform default (or remove it if custom).
    pub fn revert_send_binding(
        &mut self,
        shortcut: Shortcut,
    ) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::revert_send_binding_edits(&self.config, shortcut);
        self.write_keybindings(&edits)
    }

    /// Revert all global `send_*` bindings and any `"unbind"` overrides of default send
    /// bindings without touching custom app shortcuts.
    pub fn reset_send_bindings(&mut self) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::reset_send_bindings_edits(&self.config);
        self.write_keybindings(&edits)
    }

    /// Clear `[keybindings]` and reset `[keys] prefix` to its default. When `include_profiles`
    /// is true, also clear `[profiles.<name>.keybindings]` on every profile.
    pub fn reset_keybindings(
        &mut self,
        include_profiles: bool,
    ) -> std::result::Result<(), ConfigError> {
        let file = self.config_file.as_ref().ok_or(ConfigError::NoFile)?;
        let config = file.reset_keybindings(include_profiles)?;
        self.apply_config(Ok(config));
        Ok(())
    }

    /// Bind `chord` in `[profiles.<profile>.keybindings]` to `binding` (`None` writes `"unbind"`).
    pub fn set_profile_send_binding(
        &mut self,
        profile: &str,
        chord: KeyChord,
        binding: Option<SendBinding>,
    ) -> std::result::Result<(), ConfigError> {
        let value = match binding {
            Some(send) => send.to_string(),
            None => Action::Unbind.id(),
        };
        self.edit_profiles(
            |file| file.set_profile_keybinding(profile, chord, Some(&value)),
            None,
            None,
        )
    }

    /// Remove `chord` from `[profiles.<profile>.keybindings]`.
    pub fn remove_profile_send_binding(
        &mut self,
        profile: &str,
        chord: KeyChord,
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(
            |file| file.set_profile_keybinding(profile, chord, None),
            None,
            None,
        )
    }

    /// Clear `[profiles.<profile>.keybindings]`.
    pub fn reset_profile_send_bindings(
        &mut self,
        profile: &str,
    ) -> std::result::Result<(), ConfigError> {
        self.edit_profiles(|file| file.reset_profile_keybindings(profile), None, None)
    }

    /// Give `action` one more key sequence, `sequence`, and apply it like
    /// [`Workspace::set_config`]. A first key that is the prefix chord is written as the
    /// `prefix` symbol. See [`shortcuts::add_sequence_edits`].
    pub fn add_sequence(
        &mut self,
        action: Action,
        sequence: KeySequence,
    ) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::add_sequence_edits(&self.config, self.platform, action, sequence);
        self.write_keybindings(&edits)
    }

    /// Take key sequence `sequence` away from `action`. See
    /// [`shortcuts::remove_sequence_edits`].
    pub fn remove_sequence(
        &mut self,
        action: Action,
        sequence: KeySequence,
    ) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::remove_sequence_edits(&self.config, self.platform, action, sequence);
        self.write_keybindings(&edits)
    }

    /// Replace the shortcut that `action` shows (the first of its chords) with `chord`
    /// (`None`: remove it) in the config file's `[keybindings]`, and apply it now like
    /// [`Workspace::set_config`]. The other chords of the action stay; another action that
    /// has `chord` loses only that chord. See [`shortcuts::set_shortcut_edits`].
    pub fn set_shortcut(
        &mut self,
        action: Action,
        chord: Option<KeyChord>,
    ) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::set_shortcut_edits(&self.config, self.platform, action, chord);
        self.write_keybindings(&edits)
    }

    /// Give `action` one more shortcut, `chord`, and apply it like
    /// [`Workspace::set_config`]. See [`shortcuts::add_shortcut_edits`]: the added shortcut
    /// is the one that menus show.
    pub fn add_shortcut(
        &mut self,
        action: Action,
        chord: KeyChord,
    ) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::add_shortcut_edits(&self.config, self.platform, action, chord);
        self.write_keybindings(&edits)
    }

    /// Take shortcut `chord` away from `action`, and keep its other shortcuts. See
    /// [`shortcuts::remove_shortcut_edits`].
    pub fn remove_shortcut(
        &mut self,
        action: Action,
        chord: KeyChord,
    ) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::remove_shortcut_edits(&self.config, self.platform, action, chord);
        self.write_keybindings(&edits)
    }

    /// Give `action` its default shortcuts again: its entries in `[keybindings]` go.
    pub fn revert_shortcut(&mut self, action: Action) -> std::result::Result<(), ConfigError> {
        let edits = shortcuts::revert_shortcut_edits(&self.config, self.platform, action);
        self.write_keybindings(&edits)
    }

    fn write_keybindings(
        &mut self,
        edits: &[shortcuts::KeybindingEdit],
    ) -> std::result::Result<(), ConfigError> {
        if edits.is_empty() {
            return Ok(());
        }
        let file = self.config_file.as_ref().ok_or(ConfigError::NoFile)?;
        let config = file.set_keybindings(edits)?;
        self.apply_config(Ok(config));
        Ok(())
    }

    /// Load the config file again and apply it (`ConfigReloaded` or `ConfigFailed`
    /// follows). Also reads the colour schemes it names again: the watcher sees only the
    /// file itself, so call this after changing a scheme file. `false` without a file.
    pub fn reload_config(&mut self) -> bool {
        let Some(file) = &self.config_file else {
            return false;
        };
        let result = file.load();
        self.apply_config(result);
        true
    }

    /// The renderer font for a window at its current size: pass it to
    /// `Renderer::new` / `Renderer::set_font`.
    pub fn font_config(&self, window: WindowId) -> pytty_text::FontConfig {
        let points = self
            .window(window)
            .map_or(self.config.font.size, |w| w.font_size);
        self.config.font_config(points)
    }

    /// The renderer font for a pane: its zoom (else its window's size) with the
    /// `font_family` / `font_size` of its profile ([`Workspace::effective_profile`]).
    pub fn pane_font_config(&self, pane: PaneId) -> pytty_text::FontConfig {
        let points = self
            .panes
            .get(&pane)
            .and_then(|p| p.font_size)
            .or_else(|| {
                self.window_of(pane)
                    .and_then(|w| self.window(w))
                    .map(|w| w.font_size)
            })
            .unwrap_or(self.config.font.size);
        self.config
            .profile_font_config(self.effective_profile(pane), points)
    }

    /// The renderer font of the hotkey window `window` (`None`: before it exists): the font
    /// of `hotkey.profile` (not set: of `default_profile`) at its focused pane's zoom (else
    /// the window's). Its cells turn the rows and columns of `hotkey.height` and
    /// `hotkey.width` into pixels (`hotkey_frame::hotkey_lengths`).
    pub fn hotkey_font_config(&self, window: Option<WindowId>) -> pytty_text::FontConfig {
        let points = window
            .and_then(|w| {
                self.focused_pane(w)
                    .and_then(|p| self.panes.get(&p)?.font_size)
                    .or_else(|| self.window(w).map(|win| win.font_size))
            })
            .unwrap_or(self.config.font.size);
        let hotkey = self.config.hotkey.profile.as_deref();
        let profile = hotkey.or(self.config.default_profile.as_deref());
        self.config.profile_font_config(profile, points)
    }

    /// The profile in effect for a pane: one applied by a `when` rule, else the one it was
    /// started with (`None`: the default profile).
    pub fn pane_profile(&self, pane: PaneId) -> Option<&str> {
        self.auto_profiles
            .profile(pane)
            .or_else(|| self.panes.get(&pane)?.profile.as_deref())
    }

    /// The profile whose settings a pane has: [`Workspace::pane_profile`], else
    /// `default_profile`. `None`: the general settings, as for the built-in profile.
    pub fn effective_profile(&self, pane: PaneId) -> Option<&str> {
        self.pane_profile(pane)
            .or(self.config.default_profile.as_deref())
    }

    /// The profile of the new tabs of `window`: the one it was opened with. `None`:
    /// `default_profile`, and for the hotkey window `hotkey.profile`.
    pub fn window_profile(&self, window: WindowId) -> Option<&str> {
        self.window(window)?.profile.as_deref()
    }

    /// `spawn` with the profile of a new tab in `window`, when it has none. A profile that is
    /// gone from the file counts as none.
    fn with_window_profile(&self, window: WindowId, spawn: &SpawnOptions) -> SpawnOptions {
        let profile = if spawn.profile.is_some() {
            spawn.profile.as_deref()
        } else if self.hotkey_window == Some(window) {
            self.config.hotkey.profile.as_deref()
        } else {
            self.window_profile(window)
                .filter(|name| self.config.has_profile(name))
        };
        SpawnOptions {
            profile: profile.map(str::to_owned),
            ..spawn.clone()
        }
    }

    /// Whether the pane's shell has reported a prompt (OSC 133): shell integration works.
    pub fn pane_reports_prompts(&self, pane: PaneId) -> bool {
        self.prompt_panes.contains(&pane)
    }

    /// The badge to draw over a pane: set by scripting, else its profile's.
    pub fn pane_badge(&self, pane: PaneId) -> Option<&str> {
        let state = self.panes.get(&pane)?;
        state.badge.as_deref().or_else(|| {
            let profile = self.pane_profile(pane);
            self.config.profile(profile)?.badge.as_deref()
        })
    }

    /// Set (or with `None` clear) a pane's badge; emits `PaneAppearanceChanged`.
    pub fn set_pane_badge(&mut self, pane: PaneId, badge: Option<String>) {
        if let Some(state) = self.panes.get_mut(&pane)
            && state.badge != badge
        {
            state.badge = badge;
            self.refresh_badge(pane);
            self.push(WorkspaceEvent::PaneAppearanceChanged { pane });
        }
    }

    /// Give a pane's session its profile's background image.
    fn refresh_background(&self, pane: PaneId) {
        if let Some(state) = self.panes.get(&pane) {
            let profile = self.pane_profile(pane);
            state
                .session
                .set_background(self.config.background_image(profile));
        }
    }

    /// Give a pane's session its badge ([`Workspace::pane_badge`]) with the `\(...)`
    /// interpolations filled in, after the badge or what it shows changed.
    fn refresh_badge(&self, pane: PaneId) {
        let Some(state) = self.panes.get(&pane) else {
            return;
        };
        let session = &state.session;
        let text = self
            .pane_badge(pane)
            .map(|format| crate::badge::interpolate(format, |name| badge_value(session, name)));
        session.set_badge(text);
    }

    /// Show or hide a pane's timestamps: as toggled there, else as its profile says, and
    /// off while the pane is an agent pane.
    pub(super) fn refresh_timestamps(&self, pane: PaneId) {
        if let Some(state) = self.panes.get(&pane) {
            let on = state.timestamps.unwrap_or_else(|| {
                self.config.timestamps(self.pane_profile(pane)) && !self.is_agent_pane(pane)
            });
            state.session.set_timestamps(on);
        }
    }

    /// Show or hide a pane's prompt marks: off while the pane is an agent pane.
    pub(super) fn refresh_prompt_marks(&self, pane: PaneId) {
        if let Some(state) = self.panes.get(&pane) {
            state.session.set_prompt_marks(!self.is_agent_pane(pane));
        }
    }

    /// Refresh both timestamps and prompt marks for `pane`, computing `is_agent_pane` once.
    pub(super) fn refresh_agent_decorations(&self, pane: PaneId) {
        if let Some(state) = self.panes.get(&pane) {
            let is_agent = self.is_agent_pane(pane);
            let on = state
                .timestamps
                .unwrap_or_else(|| self.config.timestamps(self.pane_profile(pane)) && !is_agent);
            state.session.set_timestamps(on);
            state.session.set_prompt_marks(!is_agent);
        }
    }

    /// Immediately compress scrollback across all open sessions (for OS memory warnings).
    pub fn compress_scrollback_now(&self) {
        for pane in self.panes.values() {
            pane.session.compress_scrollback_now();
        }
    }

    /// Focus a pane (selecting its tab) and bring its window to the front
    /// ([`WorkspaceEvent::ActivateWindow`]).
    pub fn activate_pane(&mut self, pane: PaneId) -> bool {
        self.end_first_agent_cycle();
        self.activate_pane_inner(pane)
    }

    pub(super) fn activate_pane_inner(&mut self, pane: PaneId) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        self.focus_pane_inner(pane);
        self.push(WorkspaceEvent::ActivateWindow(window));
        true
    }

    /// Whether the user looks at `pane`: its window has the keyboard focus, its tab is
    /// selected and it is the focused pane of the tab. A notification of a pane in view
    /// needs no desktop notification.
    pub fn pane_in_view(&self, pane: PaneId) -> bool {
        self.window_of(pane)
            .is_some_and(|window| self.keyboard_focus(&[window]).contains(&pane))
    }

    /// The frontend shows a desktop notification about `pane`: the id to show it with. A
    /// [`WorkspaceEvent::WithdrawNotifications`] names it again when the pane comes into
    /// view or closes, and [`Workspace::take_notifications`] at quit (ADR 0002). `None`
    /// when the pane is gone: show nothing then.
    pub fn register_notification(&mut self, pane: PaneId) -> Option<NotificationId> {
        if !self.panes.contains_key(&pane) {
            return None;
        }
        self.next_notification += 1;
        let id = NotificationId(self.next_notification);
        self.notifications.entry(pane).or_default().push(id);
        self.activity_revision += 1;
        Some(id)
    }

    /// pytty quits: the desktop notifications of all panes, for the frontend to remove
    /// before it ends. The core forgets them.
    pub fn take_notifications(&mut self) -> Vec<NotificationId> {
        let mut ids: Vec<NotificationId> = self
            .notifications
            .drain()
            .flat_map(|(_, ids)| ids)
            .collect();
        ids.sort();
        ids
    }

    /// The window with keyboard focus, if any.
    pub fn focused_window(&self) -> Option<WindowId> {
        let native = |w: &&Window| w.kind == views::ViewKind::Window;
        let mut windows = self.windows.iter().filter(native);
        windows.find(|w| w.focused).map(|w| w.id)
    }

    /// The notifier, for services that wake the UI thread the same way (IPC).
    pub fn notifier(&self) -> Notifier {
        self.notifier.clone()
    }

    /// Add an environment variable for sessions started from now on.
    pub fn set_session_env(&mut self, key: &str, value: &str) {
        self.session_env.retain(|(k, _)| k != key);
        self.session_env.push((key.to_owned(), value.to_owned()));
    }

    pub fn keybindings(&self) -> &KeyBindings {
        &self.bindings
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// Follow the system's light or dark appearance (picks `light_theme` when set).
    pub fn set_appearance(&mut self, appearance: Appearance) {
        if self.appearance != appearance {
            self.appearance = appearance;
            self.apply_theme();
        }
    }

    // ---- windows ------------------------------------------------------------------

    /// Open a window with one tab. `size` is its initial grid (with cell metrics when
    /// known); `None` uses the configured columns and rows.
    pub fn open_window(&mut self, size: Option<GridSize>) -> Result<WindowId> {
        self.open_window_with(size, &SpawnOptions::default())
    }

    /// Opens the hotkey window and marks it ([`Workspace::set_hotkey_window`]): its session
    /// uses `hotkey.profile`, and so do its later tabs and splits. After Relaunch to Update
    /// it is the hotkey window of the restart, with its programs: the core restored it
    /// without a `WindowOpened`, which comes now.
    pub fn open_hotkey_window(&mut self) -> Result<WindowId> {
        if let Some(window) = self.open_waiting_hotkey_window() {
            return Ok(window);
        }
        let spawn = SpawnOptions {
            profile: self.config.hotkey.profile.clone(),
            ..SpawnOptions::default()
        };
        let size = GridSize::new(self.config.window.columns, self.config.window.rows);
        let window = self.open_own_window(size, &spawn)?;
        self.set_hotkey_window(window);
        Ok(window)
    }

    /// [`Workspace::open_window`] with a directory, command or profile for its session. The
    /// later tabs of the window have the profile too ([`Workspace::window_profile`]).
    pub fn open_window_with(
        &mut self,
        size: Option<GridSize>,
        spawn: &SpawnOptions,
    ) -> Result<WindowId> {
        let size = size
            .unwrap_or_else(|| GridSize::new(self.config.window.columns, self.config.window.rows));
        if let Some(opened) = self.open_shared_window(size, spawn) {
            return opened;
        }
        self.open_own_window(size, spawn)
    }

    /// A window that does not start with the spaces of the others.
    fn open_own_window(&mut self, size: GridSize, spawn: &SpawnOptions) -> Result<WindowId> {
        let window = WindowId::new();
        let machine = Self::machine_of_spawn(None, spawn);
        let pane = self.spawn_pane(machine.clone(), window, size, None, spawn)?;
        let machine = machine.filter(|_| self.shows_machines);
        let space = Space::new(Tab::new(pane)).on_machine(machine);
        let layout = WindowLayout::from_spaces(vec![space], 0).expect("one space");
        self.windows.push(Window {
            focused: true,
            profile: spawn.profile.clone(),
            ..Window::new(window, layout, self.config.font.size)
        });
        self.remember_machine_space(window);
        self.sync_broadcast(window);
        // A new window is taken to be the key one until the frontend says otherwise.
        self.sync_focus(&[], &[window]);
        self.push(WorkspaceEvent::WindowOpened(window));
        self.push(WorkspaceEvent::LayoutChanged(window));
        Ok(window)
    }

    /// The tab that `new_tab` makes for `window`, with its first pane: one pane, or the two
    /// panes of `window.new_tab_split`, in the directory of `pane` and with the profile of
    /// `window` when `spawn` has none. The tab is in no layout yet. It starts on `machine`,
    /// and there is an error when that does not answer. `None` when `pane` is gone.
    fn spawn_tab(
        &mut self,
        machine: Option<String>,
        window: WindowId,
        pane: PaneId,
        spawn: &SpawnOptions,
    ) -> Result<Option<(Tab, PaneId)>> {
        let Some(session) = self.session(pane) else {
            return Ok(None);
        };
        let size = session.pane_size();
        let spawn = &self.with_window_profile(window, spawn);
        let split_axis = if spawn.command.is_some() || spawn.session.is_some() {
            None
        } else {
            match self.config.window.new_tab_split {
                NewTabSplit::Off => None,
                NewTabSplit::Right => Some(Axis::Horizontal),
                NewTabSplit::Down => Some(Axis::Vertical),
            }
        };
        let ratio = self.config.window.new_tab_split_ratio;
        let (first_size, second_size) = match split_axis {
            Some(axis) => split_grid(size, axis, ratio),
            None => (size, size),
        };
        let opened = self.spawn_pane(machine.clone(), window, first_size, Some(pane), spawn)?;
        let tab = match split_axis {
            Some(axis) => match self.spawn_pane(machine, window, second_size, Some(pane), spawn) {
                Ok(second) => Tab::split_pair(opened, second, axis, ratio),
                Err(err) => {
                    self.drop_pane(opened);
                    return Err(err);
                }
            },
            None => Tab::new(opened),
        };
        Ok(Some((tab, opened)))
    }

    /// Remember where a window is (call when it moves or resizes); saved with the session as
    /// the frame of its home place.
    pub fn set_window_frame(&mut self, window: WindowId, frame: WindowFrame) {
        let changed = self.window_mut(window).is_some_and(|w| {
            let changed = w.places.home.frame != Some(frame);
            w.places.home.frame = Some(frame);
            changed
        });
        if changed {
            self.mark_checkpoint_dirty();
        }
    }

    /// Where a window was: after [`Workspace::restore_session`], where to put it. The frame of
    /// its home place.
    pub fn window_frame(&self, window: WindowId) -> Option<WindowFrame> {
        self.window(window)?.places.home.frame
    }

    /// Remember how a window is shown (call when it is maximized, made full screen or
    /// shown normally again); saved with the session. Its frame keeps the normal size.
    pub fn set_window_state(&mut self, window: WindowId, state: WindowState) {
        let changed = self.window_mut(window).is_some_and(|w| {
            let changed = w.places.home.state != state;
            w.places.home.state = state;
            changed
        });
        if changed {
            self.mark_checkpoint_dirty();
        }
    }

    /// How a window was shown: after [`Workspace::restore_session`], how to show it.
    pub fn window_state(&self, window: WindowId) -> WindowState {
        self.window(window)
            .map_or(WindowState::Normal, |w| w.places.home.state)
    }

    /// The place where a window belongs, saved with the session (`docs/core-api.md`, "Window
    /// places").
    pub fn window_home(&self, window: WindowId) -> Option<WindowPlace> {
        Some(self.window(window)?.places.home.clone())
    }

    /// The latest place of a window while its home screen was not connected.
    pub fn window_away(&self, window: WindowId) -> Option<WindowPlace> {
        self.window(window)?.places.away.clone()
    }

    /// The connected screens, from the GNOME Shell extension (or, without one, the
    /// toolkit's monitors). Returns each terminal window that waits for a target after it,
    /// with that target: a window whose home screen is connected gets its home place (also
    /// when it is there), a window that opens gets its opening on these screens, and every
    /// other target is cancelled. A frontend that no extension places windows for ignores
    /// the targets.
    pub fn set_screens(&mut self, screens: Vec<WindowScreen>) -> Vec<(WindowId, WindowTarget)> {
        self.screens = screens;
        let hotkey = self.hotkey_window;
        self.windows
            .iter_mut()
            .filter(|w| Some(w.id) != hotkey)
            .filter_map(|w| {
                let place = w.places.go_home(&self.screens)?.clone();
                let stack = w.places.stack();
                Some((w.id, WindowTarget { place, stack }))
            })
            .collect()
    }

    /// The extension is gone for good (it was not there in the run before): each saved place
    /// forgets its screen, so each window keeps its size and state and follows the toolkit.
    /// Call it before the restored windows open.
    pub fn forget_screens(&mut self) {
        for w in &mut self.windows {
            w.places.forget_screens();
        }
        self.mark_checkpoint_dirty();
    }

    /// Where `window` opens on the connected screens: a place with a screen (its present
    /// connector) at the frame's position on it, or a place without one, which opens on the
    /// screen with the pointer, centred with a cascade, with the frame's size or the default
    /// size (`window.columns` x `window.rows`) when there is no frame.
    pub fn window_opening(&self, window: WindowId) -> Option<WindowPlace> {
        Some(self.window(window)?.places.opening(&self.screens))
    }

    /// As [`Workspace::window_opening`], and the extension places `window` as it opens: the
    /// window waits for its opening as its target until the extension confirms it,
    /// [`Workspace::cancel_window_target`], or [`Workspace::set_screens`].
    pub fn wait_for_target(&mut self, window: WindowId) -> Option<WindowTarget> {
        let screens = &self.screens;
        let w = self.windows.iter_mut().find(|w| w.id == window)?;
        let place = w.places.wait_for_opening(screens);
        Some(WindowTarget {
            place,
            stack: w.places.stack(),
        })
    }

    /// `window` no longer waits for its target: it showed before the extension had it.
    pub fn cancel_window_target(&mut self, window: WindowId) {
        if let Some(w) = self.window_mut(window) {
            w.places.cancel_target();
        }
    }

    /// The target that `window` waits for: what the extension has to do with it.
    pub fn window_target(&self, window: WindowId) -> Option<WindowTarget> {
        let places = &self.window(window)?.places;
        Some(WindowTarget {
            place: places.target()?.clone(),
            stack: places.stack(),
        })
    }

    /// File a change of `window`: into its home place or its temporary place, or nowhere
    /// while it waits for a target (`docs/core-api.md`, "Window places").
    pub fn report_window_place(&mut self, window: WindowId, report: PlaceReport) {
        let screens = &self.screens;
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == window) {
            w.places.report(&report, screens);
            self.mark_checkpoint_dirty();
        }
    }

    /// The native windows, without the views ([`Workspace::open_view`]).
    pub fn windows(&self) -> Vec<WindowId> {
        let native = |w: &&Window| w.kind == views::ViewKind::Window;
        self.windows.iter().filter(native).map(|w| w.id).collect()
    }

    pub fn snapshot(&self, window: WindowId) -> Option<WindowSnapshot> {
        let w = self.window(window)?;
        Some(WindowSnapshot {
            id: w.id,
            active_tab: w.layout.active_index(),
            font_size: w.font_size,
            pinned: self.pinned_panes(window),
            tabs: self.tab_snapshots(w, w.layout.active_space_index()),
        })
    }

    /// The tabs of space `space` of a window as plain data.
    fn tab_snapshots(&self, w: &Window, space: usize) -> Vec<TabSnapshot> {
        let tabs = w.layout.spaces()[space].tabs().iter().enumerate();
        tabs.filter_map(|(tab, source)| {
            let at = TabPlace { space, tab };
            let mut snapshot = w.layout.snapshot(at, self.tab_title(source))?;
            snapshot.title_bars = match self.config.window.pane_title_bars {
                PaneTitleBars::Always => true,
                PaneTitleBars::Never => false,
                PaneTitleBars::Split => w.layout.shows_panes_together(at),
            };
            Some(snapshot)
        })
        .collect()
    }

    /// Pane and divider rectangles of a tab inside `area`, with `gap` between panes and
    /// `strip` units for sibling panes collapsed by zoom. The window's pinned pane is part of
    /// every tab.
    pub fn layout_rects(
        &self,
        tab: TabId,
        area: Rect,
        gap: f32,
        strip: f32,
    ) -> Option<LayoutRects> {
        let layout = &self.window(self.window_of_tab(tab)?)?.layout;
        layout.rects(layout.tab_index(tab)?, area, gap, strip)
    }

    /// Allocations of the pinned group, its outer divider and the tabs. Frontends with
    /// separate containers lay out their contents with [`Workspace::pinned_group_rects`]
    /// and [`Workspace::tab_rects`].
    pub fn pinned_rects(&self, window: WindowId, area: Rect, gap: f32) -> Option<PinnedRects> {
        self.window(window)?.layout.pinned_rects(area, gap)
    }

    /// Pane and divider rectangles of a tab's own panes inside `area`: without the window's
    /// pinned pane (lay the tab out in [`PinnedRects::tabs`]). `strip` is the thickness of
    /// sibling panes collapsed by zoom.
    pub fn tab_rects(&self, tab: TabId, area: Rect, gap: f32, strip: f32) -> Option<LayoutRects> {
        Some(self.find_tab(tab)?.rects(area, gap, strip))
    }

    /// If `pane` is currently collapsed to a thin strip because another pane in its tab is
    /// zoomed, returns the axis along which it is collapsed (`Axis::Vertical` = horizontal
    /// bar, `Axis::Horizontal` = vertical strip).
    pub fn pane_collapsed(&self, pane: PaneId) -> Option<Axis> {
        let window = self.window_of(pane)?;
        let layout = &self.window(window)?.layout;
        let tab = layout.tab(layout.tab_of(pane)?)?;
        tab.collapsed_axis(pane)
    }

    /// Members of the window's pinned group, in visual order.
    pub fn pinned_panes(&self, window: WindowId) -> Vec<PaneId> {
        self.window(window)
            .and_then(|w| w.layout.pinned())
            .map(|p| p.panes())
            .unwrap_or_default()
    }

    /// Lay out the pinned subtree within its own allocation, in local coordinates.
    pub fn pinned_group_rects(
        &self,
        window: WindowId,
        area: Rect,
        gap: f32,
    ) -> Option<LayoutRects> {
        Some(self.window(window)?.layout.pinned()?.rects(area, gap))
    }

    /// Show `pane` in every tab of its window (`Some(true)`), put the pinned pane back into
    /// the active tab (`Some(false)`), or toggle (`None`). Unpinning any member returns
    /// the whole subtree. Pinning an outside pane swaps it with the group. Panes of a tmux client stay in their tabs.
    /// Returns whether anything changed.
    pub fn set_pane_pinned(&mut self, pane: PaneId, pinned: Option<bool>) -> Result<bool> {
        let Some(window) = self.window_of(pane) else {
            return Ok(false);
        };
        let Some(layout) = self.window(window).map(|w| &w.layout) else {
            return Ok(false);
        };
        let is_pinned = layout.is_pinned(pane);
        if pinned == Some(is_pinned) || !self.can_pin(pane) {
            return Ok(false);
        }
        if is_pinned {
            return Ok(self.change_layout(window, |layout| layout.unpin().is_some()));
        }
        // The only pane of the only tab leaves a new shell behind.
        let replacement = if layout.pin_needs_pane(pane) {
            let size = self.session(pane).map_or_else(
                || GridSize::new(self.config.window.columns, self.config.window.rows),
                Session::size,
            );
            let spawn = self.with_window_profile(window, &SpawnOptions::default());
            let machine = self.machine_of_split(pane, &spawn);
            Some(self.spawn_pane(machine, window, size, Some(pane), &spawn)?)
        } else {
            None
        };
        Ok(self.change_layout(window, |layout| layout.pin(pane, replacement)))
    }

    /// Move `pane` to the `dir` side of `target`, sharing its space (a pane dragged by its
    /// title bar and dropped there; [`crate::PaneRect::drop_side`] turns the pointer
    /// position into `dir`). The panes can be in different tabs or windows; a tab left
    /// empty closes, and so does a window. A pinned pane moved this way is unpinned; nothing
    /// lands next to a pinned pane. Panes of a tmux client stay where tmux has them.
    /// Returns whether it moved.
    pub fn move_pane(&mut self, pane: PaneId, target: PaneId, dir: Direction) -> bool {
        let (Some(source), Some(destination)) = (self.window_of(pane), self.window_of(target))
        else {
            return false;
        };
        let lands = self
            .window(destination)
            .is_some_and(|w| w.layout.tab_of(target).is_some());
        if pane == target || !lands || !self.can_pin(pane) || !self.can_pin(target) {
            return false;
        }
        let touched = [source, destination];
        let focused_before = self.keyboard_focus(&touched);
        let moved = self
            .window_mut(source)
            .is_some_and(|w| w.layout.take_pane(pane))
            && self
                .window_mut(destination)
                .is_some_and(|w| w.layout.insert_pane(pane, target, dir));
        if !moved {
            return false;
        }
        self.panes_landed(&[pane], source, destination, &focused_before);
        true
    }

    /// Whether [`Workspace::merge_tab`] can move the panes of `tab` next to `target`: a pane
    /// of another tab on the same machine. Not a pinned pane, not tmux, and not a tab that
    /// moves to another machine now.
    pub fn can_merge_tab(&self, tab: TabId, target: PaneId) -> bool {
        let Some(target_tab) = self
            .window_of(target)
            .and_then(|w| self.window(w))
            .and_then(|w| w.layout.tab(w.layout.tab_of(target)?))
            .map(Tab::id)
        else {
            return false;
        };
        let machine = |tab: TabId| {
            let layout = &self.window(self.window_of_tab(tab)?)?.layout;
            Some(layout.spaces()[layout.tab_index(tab)?.space].machine())
        };
        let Some(panes) = self.find_tab(tab).map(Tab::panes) else {
            return false;
        };
        tab != target_tab
            && machine(tab) == machine(target_tab)
            && !self.moves_tab(tab)
            && !self.moves_tab(target_tab)
            && self.can_pin(target)
            && panes.into_iter().all(|pane| self.can_pin(pane))
    }

    /// Move all panes of `tab` to the `dir` side of `target`, a pane of another tab (a tab
    /// dropped on a pane, or a menu item). The panes keep their splits, the tab of `target`
    /// shows, and `tab` closes, and so does a space or window left empty. Returns whether it
    /// moved ([`Workspace::can_merge_tab`]).
    pub fn merge_tab(&mut self, tab: TabId, target: PaneId, dir: Direction) -> bool {
        if !self.can_merge_tab(tab, target) {
            return false;
        }
        let (Some(source), Some(destination)) = (self.window_of_tab(tab), self.window_of(target))
        else {
            return false;
        };
        let focused_before = self.keyboard_focus(&[source, destination]);
        let Some(taken) = self.window_mut(source).and_then(|w| {
            let at = w.layout.tab_index(tab)?;
            w.layout.take_tab(at)
        }) else {
            return false;
        };
        let panes = taken.panes();
        let merged = self
            .window_mut(destination)
            .is_some_and(|w| w.layout.merge_tab(taken, target, dir));
        debug_assert!(merged, "can_merge_tab found the target");
        self.panes_landed(&panes, source, destination, &focused_before);
        true
    }

    /// The layout of `destination` got `panes` from that of `source` (the same window, or
    /// another one, which closes when it is empty now).
    fn panes_landed(
        &mut self,
        panes: &[PaneId],
        source: WindowId,
        destination: WindowId,
        focused_before: &[PaneId],
    ) {
        for pane in panes {
            if let Some(p) = self.panes.get_mut(pane) {
                p.window = destination;
            }
        }
        let touched = [source, destination];
        for window in touched {
            if let Some(w) = self.window_mut(window) {
                w.prune_broadcast();
            }
            self.sync_broadcast(window);
        }
        if source != destination {
            if self.window(source).is_some_and(|w| w.layout.is_empty()) {
                self.close_empty_window(source);
            } else {
                self.layout_changed(source);
            }
        }
        self.layout_changed(destination);
        self.sync_focus(focused_before, &touched);
    }

    /// Whether `pin_pane` applies to `pane`: tmux lays out its own panes.
    fn can_pin(&self, pane: PaneId) -> bool {
        self.panes
            .get(&pane)
            .is_some_and(|p| p.tmux.is_none() && !self.is_tmux_gateway(pane))
    }

    /// Tell the workspace whether a window has keyboard focus (forwarded to its focused
    /// pane, which reports it to programs and draws a hollow cursor when unfocused).
    pub fn set_window_focused(&mut self, window: WindowId, focused: bool) {
        // Before the change, which can change the window of a shared pane.
        let left = if focused {
            self.results_left_for(window)
        } else {
            Vec::new()
        };
        self.window_focus_changed(window, focused);
        for pane in left {
            self.see_result(pane);
        }
    }

    /// [`Workspace::set_window_focused`], which also ends the results in the other windows.
    fn window_focus_changed(&mut self, window: WindowId, focused: bool) {
        if !focused
            && self
                .pending_sequence
                .is_some_and(|pending| self.window_of(pending.pane) == Some(window))
        {
            self.end_key_sequence();
        }
        if !focused {
            if self.held_prefix_cycle.is_some_and(|c| c.window == window) {
                self.end_held_prefix_cycle();
            }
            if self.agent_panes.cycle_window() == Some(window) {
                self.end_first_agent_cycle();
            }
        } else {
            if self.held_prefix_cycle.is_some_and(|c| c.window != window) {
                self.end_held_prefix_cycle();
            }
            if self.agent_panes.cycle_window().is_some_and(|w| w != window) {
                self.end_first_agent_cycle();
            }
        }
        let last = self.focus_count;
        let Some(w) = self.window_mut(window) else {
            return;
        };
        let came_back = focused && !w.focused;
        w.focused = focused;
        // The save writes the windows in the order of their focus.
        if focused && (w.focused_at == 0 || w.focused_at != last) {
            w.focused_at = last + 1;
            self.focus_count = last + 1;
            self.mark_checkpoint_dirty();
        }
        if focused {
            self.release_first_agent_outside(window);
            if self.shares(window) {
                self.use_view(window);
            }
        }
        // After the window lost the focus: the end of the mode does not see the pane that the
        // mode only showed.
        if !focused && self.navigating(window) {
            self.end_sidebar_navigation();
        }
        if let Some(pane) = self.focused_pane(window) {
            // Another window can have the focus in the same pane.
            if focused || !self.keyboard_focus(&self.all_windows()).contains(&pane) {
                self.with_session(pane, |s| s.focus(focused));
            }
            if focused {
                self.withdraw_notifications(pane);
                self.record_window_focus(pane);
            }
            // Not when the window had the focus: macOS tells it after each layout change.
            if came_back {
                self.see_result_in_focus(pane);
            }
        }
    }

    /// Close a window and hang up all its panes. The last window saved with the session
    /// is kept for [`Workspace::save_session`] (not on macOS).
    pub fn close_window(&mut self, window: WindowId) {
        if self.close_shared_window(window) {
            return;
        }
        self.detach_tmux_in(window);
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        self.keep_if_last(window);
        let w = self.windows.remove(index);
        for pane in w.layout.panes() {
            self.drop_pane(pane);
        }
        self.push(WorkspaceEvent::WindowClosed(window));
    }

    // ---- panes --------------------------------------------------------------------

    /// The session behind a pane: render it, resize it, send it mouse events.
    pub fn session(&self, pane: PaneId) -> Option<&Session> {
        self.panes.get(&pane).map(|p| &*p.session)
    }

    /// A shared handle to a pane's session, for rendering on another thread (e.g. a display
    /// link): call [`Session::needs_render`] and [`Session::fill_frame`] there. When the
    /// pane closes the session is hung up and stops notifying; the handle can still draw its
    /// last frame.
    pub fn session_handle(&self, pane: PaneId) -> Option<Arc<Session>> {
        self.panes.get(&pane).map(|p| p.session.clone())
    }

    /// The window of `pane`. Windows that show one set of spaces all have it: then the last
    /// used one ([`Workspace::current_view`]).
    pub fn window_of(&self, pane: PaneId) -> Option<WindowId> {
        let window = self.panes.get(&pane)?.window;
        let shown = self.current_view().filter(|_| self.shares(window));
        Some(shown.unwrap_or(window))
    }

    /// The pane with a window's focus: the focused pane of its active tab, or its pinned
    /// pane.
    pub fn focused_pane(&self, window: WindowId) -> Option<PaneId> {
        let w = self.window(window)?;
        (!w.layout.is_empty()).then(|| w.layout.focused())
    }

    /// The pane's title: what its program set, else its restored/launched command name,
    /// else `pytty`.
    pub fn pane_title(&self, pane: PaneId) -> String {
        self.session(pane)
            .map(Session::title)
            .filter(|title| !title.is_empty())
            .or_else(|| self.pane_command_title(pane))
            .unwrap_or_else(|| "pytty".to_owned())
    }

    /// Fallback display title for a pane whose program has not emitted an OSC title yet
    /// (such as a foreground command restored directly without a wrapping shell).
    fn pane_command_title(&self, pane: PaneId) -> Option<String> {
        let state = self.panes.get(&pane)?;
        let program = state
            .restored_foreground
            .as_ref()
            .and_then(|r| r.command.first())
            .or_else(|| state.launch_command.as_ref().and_then(|cmd| cmd.first()))?;
        let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
        let base = base.strip_prefix('-').unwrap_or(base);
        (!base.is_empty()).then(|| base.to_owned())
    }

    /// Focus a pane (e.g. it was clicked), selecting its tab.
    pub fn focus_pane(&mut self, pane: PaneId) -> bool {
        self.end_first_agent_cycle();
        self.focus_pane_inner(pane)
    }

    pub(super) fn focus_pane_inner(&mut self, pane: PaneId) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        let changed = self.change_layout(window, |layout| layout.focus(pane));
        if !changed && let Some(session) = self.session(pane) {
            // Reclaim shared PTY size when tapping an already-focused pane (no-op for previews).
            session.reclaim_size();
        }
        changed
    }

    pub fn select_tab(&mut self, window: WindowId, tab: TabId) -> bool {
        self.end_first_agent_cycle();
        self.change_layout(window, |layout| {
            layout
                .tab_index(tab)
                .is_some_and(|index| layout.select_tab(index))
        })
    }

    /// Set a tab's title; `None` follows the focused pane's title again. A tab of a tmux
    /// client renames its tmux window.
    pub fn set_tab_title(&mut self, tab: TabId, title: Option<String>) -> bool {
        self.rename_tmux_window(tab, title.as_deref());
        self.title_tab(tab, title)
    }

    /// Mark `tab` as a favorite, on all computers of the cluster. `false`: the tab is gone.
    pub fn set_tab_favorite(&mut self, tab: TabId, favorite: bool) -> bool {
        let Some(window) = self.window_of_tab(tab) else {
            return false;
        };
        self.change_layout(window, |layout| {
            let tab = layout.tab_index(tab).and_then(|i| layout.tab_mut(i));
            tab.map(|tab| tab.favorite = favorite).is_some()
        })
    }

    pub fn is_tab_favorite(&self, tab: TabId) -> bool {
        self.find_tab(tab).is_some_and(|tab| tab.favorite)
    }

    /// The user-set title of `tab`, or `None` when it follows the focused pane's title.
    pub fn tab_custom_title(&self, tab: TabId) -> Option<String> {
        self.find_tab(tab).and_then(|t| t.title.clone())
    }

    /// Report a dynamic program title for `pane`, overriding its VT OSC title until cleared
    /// (`None`) or superseded by a new OSC title, prompt mark, reset, or program exit.
    /// Does not overwrite any manual user-set tab title.
    pub fn set_pane_reported_title(
        &mut self,
        pane: PaneId,
        title: Option<String>,
    ) -> std::result::Result<bool, &'static str> {
        let cleaned = match title {
            None => None,
            Some(raw) => {
                if raw.chars().any(char::is_control) {
                    return Err("title must not contain control characters");
                }
                if raw.len() > 2048 {
                    return Err("title is too long (at most 2048 bytes)");
                }
                let stripped: String = raw
                    .chars()
                    .filter(|&c| {
                        !matches!(
                            c,
                            '\u{202a}'..='\u{202e}'
                                | '\u{2066}'..='\u{2069}'
                                | '\u{200e}'
                                | '\u{200f}'
                                | '\u{061c}'
                        )
                    })
                    .collect();
                let trimmed = stripped.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
        };
        let Some(session) = self.session_handle(pane) else {
            return Ok(false);
        };
        if cleaned.is_some() && session.exit_status().is_some() {
            return Err("pane has no running program");
        }
        if session.set_reported_title(cleaned) {
            self.mark_checkpoint_dirty();
            self.shared_layout_changed();
        }
        Ok(true)
    }

    fn title_tab(&mut self, tab: TabId, title: Option<String>) -> bool {
        let Some(window) = self.window_of_tab(tab) else {
            return false;
        };
        self.change_layout(window, |layout| {
            let Some(t) = layout.tab_index(tab).and_then(|i| layout.tab_mut(i)) else {
                return false;
            };
            t.title = title;
            true
        })
    }

    /// Hold automatic tab ordering during a native tab drag. Report the drop (or cancel)
    /// before releasing the hold so its index still refers to the order the user saw.
    pub fn set_tab_dragging(&mut self, window: WindowId, dragging: bool) {
        let Some(w) = self.window_mut(window) else {
            return;
        };
        if w.tab_dragging != dragging {
            w.tab_dragging = dragging;
            if !dragging {
                self.refresh_tab_order(window);
            }
        }
    }

    /// Move a tab to position `index` (clamped) of `window`, or into a new window when
    /// `None` (drag-out, "Move Tab to New Window"). Moving within the same window reorders.
    /// The moved tab becomes active except when reordering within an attention-ordered
    /// window, which keeps its selection. A source window left without tabs closes. Emits `LayoutChanged` for both windows, plus `WindowOpened` /
    /// `WindowClosed` as needed. Returns the destination window.
    pub fn move_tab_to(
        &mut self,
        tab: TabId,
        window: Option<WindowId>,
        index: usize,
    ) -> Option<WindowId> {
        let mut source = self.window_of_tab(tab)?;
        if window.is_some_and(|w| self.window(w).is_none()) {
            return None;
        }
        // Windows that show one set all have the tab.
        if let Some(window) = window.filter(|&w| self.shares(w) && self.shares(source)) {
            source = window;
        }
        if window == Some(source) {
            let order = self.config.window.tab_order;
            return self
                .change_layout(source, |layout| {
                    layout.tab_index(tab).is_some_and(|from| match order {
                        TabOrder::Manual => layout.place_tab(from, index),
                        TabOrder::Attention => layout.reorder_tab(from, index).is_some(),
                    })
                })
                .then_some(source);
        }
        let to = window.and_then(|w| {
            let space = self.window(w)?.layout.active_space_index();
            Some((w, TabPlace { space, tab: index }))
        });
        self.transfer_tab(tab, source, to)
    }

    /// Take `tab` out of its window `source` and insert it at `to`, a place in another
    /// window, or into a new window when `None`. A source window left without tabs closes.
    /// Emits `LayoutChanged` for both windows, plus `WindowOpened` / `WindowClosed` as
    /// needed. Returns the destination window.
    pub(super) fn transfer_tab(
        &mut self,
        tab: TabId,
        source: WindowId,
        to: Option<(WindowId, TabPlace)>,
    ) -> Option<WindowId> {
        if self.shares(source) && to.is_none_or(|(to, _)| self.shares(to)) {
            return self.show_tab_in(tab, source, to);
        }
        let touched: Vec<WindowId> = std::iter::once(source).chain(to.map(|(w, _)| w)).collect();
        let focused_before = self.keyboard_focus(&touched);
        let font_size = self.window(source)?.font_size;
        let machine = {
            let layout = &self.window(source)?.layout;
            let from = layout.tab_index(tab)?;
            layout.spaces()[from.space].machine().map(str::to_owned)
        };
        let moved = {
            let layout = &mut self.window_mut(source)?.layout;
            let from = layout.tab_index(tab)?;
            layout.take_tab(from)?
        };
        let panes = moved.panes();
        let profile = self.started_profile(moved.focused());
        let to = to.and_then(|(w, at)| Some((self.windows.iter().position(|x| x.id == w)?, at)));
        let destination = match to {
            Some((i, at)) => {
                self.windows[i]
                    .layout
                    .insert_tab_of_machine(at, machine, moved);
                self.windows[i].id
            }
            None => {
                let id = WindowId::new();
                let space = Space::new(moved).on_machine(machine);
                let layout = WindowLayout::from_spaces(vec![space], 0)?;
                self.windows.push(Window {
                    focused: true,
                    profile,
                    ..Window::new(id, layout, font_size)
                });
                self.push(WorkspaceEvent::WindowOpened(id));
                id
            }
        };
        for pane in panes {
            if let Some(p) = self.panes.get_mut(&pane) {
                p.window = destination;
            }
        }
        if let Some(w) = self.window_mut(source) {
            w.prune_broadcast();
        }
        self.sync_broadcast(source);
        self.sync_broadcast(destination);
        if source != destination {
            if self.window(source).is_some_and(|w| w.layout.is_empty()) {
                self.close_empty_window(source);
            } else {
                self.layout_changed(source);
            }
        }
        self.layout_changed(destination);
        self.sync_focus(&focused_before, &[source, destination]);
        Some(destination)
    }

    /// Move a divider: set its split's ratio (0..1, clamped away from the edges). Use
    /// [`crate::DividerRect::ratio_at`] to turn a pointer position into a ratio.
    pub fn set_split_ratio(&mut self, split: SplitId, ratio: f32) -> bool {
        let found = self.windows_by_use().find(|w| w.layout.has_split(split));
        let Some(w) = found else {
            return false;
        };
        let window = w.id;
        // tmux lays out its windows: it is asked to.
        let tmux_tab = w
            .layout
            .all_tabs()
            .find(|t| t.has_split(split))
            .map(Tab::id)
            .filter(|&tab| self.is_tmux_tab(tab));
        if let Some(tab) = tmux_tab {
            return self.resize_tmux_split(tab, split, ratio);
        }
        self.change_layout(window, |layout| layout.set_ratio(split, ratio))
    }

    /// Close a pane (its tab and window too if it was the last).
    pub fn close_pane(&mut self, pane: PaneId) {
        // tmux closes its panes; the layout it sends then drops this one.
        if self.close_tmux(Action::ClosePane, pane) {
            return;
        }
        let Some(window) = self.window_of(pane) else {
            return;
        };
        self.drop_pane(pane);
        self.change_layout(window, |layout| {
            layout.close_pane(pane).is_some() || layout.is_empty()
        });
        if self.window(window).is_some_and(|w| w.layout.is_empty()) {
            // Ended with its last pane: neither it nor a window closed before comes back.
            if self.hotkey_window != Some(window) {
                self.closed_window = None;
            }
            self.close_empty_window(window);
        }
    }

    // ---- input --------------------------------------------------------------------

    /// The action a key event is bound to, if any. A key of a space action is not bound
    /// while the frontend does not show spaces ([`Workspace::set_shows_spaces`]): the key
    /// goes to the program, because the action can do nothing.
    pub fn lookup_key(&self, event: &KeyEvent) -> Option<Action> {
        let action = self.bindings.lookup(event)?;
        self.shows_action(action).then_some(action)
    }

    /// [`Workspace::lookup_key`] for a key in `pane`. A key of a space action is also not
    /// bound in a window that cannot have a second space (the hotkey window).
    fn shortcut_in(&self, pane: PaneId, event: &KeyEvent) -> Option<Action> {
        let action = self.lookup_key(event)?;
        let window = self.window_of(pane).filter(|_| action.needs_spaces());
        let unavailable = window.and_then(|window| self.spaces_unavailable(window));
        unavailable.is_none().then_some(action)
    }

    /// Whether `event` is a repeat of a held shortcut whose action acts once per press
    /// ([`Action::repeats`]); the core then did all there is to do (the first repeat of
    /// `broadcast_toggle` asks for its chooser) and nothing may perform the action again.
    /// [`Workspace::key`] checks this itself; a frontend whose menus run shortcuts (macOS)
    /// asks before the menu sees the key.
    pub fn key_held(&mut self, pane: PaneId, event: &KeyEvent) -> bool {
        if event.action != KeyAction::Repeat {
            return false;
        }
        if self.pending_sequence.is_some()
            || self
                .held_prefix_cycle
                .is_some_and(|cycle| cycle.prefix_code == event.code)
        {
            return true;
        }
        if let Some(held) = self.held_sequence
            && held.code == event.code
        {
            return !held.action.is_some_and(Action::repeats);
        }
        match self.shortcut_in(pane, event) {
            Some(action) if !action.repeats() => {
                if action == Action::BroadcastToggle {
                    self.broadcast_held(pane);
                }
                true
            }
            _ => false,
        }
    }

    /// Handle a key for `pane`: a shortcut runs its action (again on every repeat only when
    /// [`Action::repeats`]), anything else goes to the terminal, and to the rest of the
    /// pane's broadcast group. Returns whether the key was used.
    pub fn key(&mut self, pane: PaneId, event: &KeyEvent) -> Result<bool> {
        if event.action == KeyAction::Press && !is_modifier(event.code) {
            self.confirm_focus(pane);
        }
        if event.action == KeyAction::Release {
            self.broadcast_released();
            if let Some(pending) = &mut self.pending_sequence
                && pending.first_code == event.code
            {
                pending.first_held = false;
            }
            if self
                .held_prefix_cycle
                .is_some_and(|cycle| cycle.released_by(event.code))
            {
                self.end_held_prefix_cycle();
            }
            if self
                .held_sequence
                .is_some_and(|held| held.code == event.code)
            {
                self.held_sequence = None;
            }
            if self.navigation_end_key == Some(event.code) {
                self.navigation_end_key = None;
            }
            if self.consumed_keys.remove(&event.code) {
                return Ok(true);
            }
        }
        if self.held_after_navigation(event) {
            return Ok(true);
        }
        // Only a key that keeps the keyboard in a terminal is held after the mode: its
        // release comes back to `key`. A shortcut can give the keyboard to a text field.
        let holds = self.navigating_in(pane)
            && self.pending_sequence.is_none()
            && self.ends_navigation_in_terminal(event);
        let used = self.key_in_pane(pane, event)?;
        if holds && !self.navigating_in(pane) && event.action == KeyAction::Press {
            self.navigation_end_key = Some(event.code);
        }
        Ok(used)
    }

    /// Whether `event` is a press or a repeat of the key that ended navigation mode, which
    /// the user still holds ([`Workspace::key`] swallows it). A press of another key ends the
    /// hold, also when the release went elsewhere.
    fn held_after_navigation(&mut self, event: &KeyEvent) -> bool {
        let Some(code) = self.navigation_end_key else {
            return false;
        };
        if event.code == code && event.action != KeyAction::Release {
            self.consumed_keys.insert(code);
            return true;
        }
        if event.action == KeyAction::Press && !is_modifier(event.code) {
            self.navigation_end_key = None;
        }
        false
    }

    /// [`Workspace::key`] after the releases and the keys held after navigation mode.
    fn key_in_pane(&mut self, pane: PaneId, event: &KeyEvent) -> Result<bool> {
        // A key sequence that waits gets its second key before navigation mode does.
        if self.sequence_key(pane, event)? {
            return Ok(true);
        }
        if event.action != KeyAction::Release
            && !is_modifier(event.code)
            && self.shortcut_in(pane, event) != Some(Action::FirstAgent)
        {
            self.end_first_agent_cycle();
        }
        if self.navigation_key(pane, event) {
            return Ok(true);
        }
        if self.key_held(pane, event) {
            self.consumed_keys.insert(event.code);
            return Ok(true);
        }
        if let Some(action) = self.shortcut_in(pane, event) {
            self.consumed_keys.insert(event.code);
            self.perform(action, pane)?;
            return Ok(true);
        }
        // In navigation mode a key that has no shortcut does nothing.
        if self.navigating_in(pane) && event.action != KeyAction::Release {
            self.consumed_keys.insert(event.code);
            return Ok(true);
        }
        if self.ended_pane_key(pane, event) {
            self.consumed_keys.insert(event.code);
            return Ok(true);
        }
        if event.action != KeyAction::Release && !event.code.is_modifier() {
            self.acknowledge_result(pane);
        }
        let Some(session) = self.session(pane) else {
            return Ok(false);
        };
        if let Some(outcome) = session.copy_mode_key(event) {
            // Its release must not reach the program either, also once copy mode is over.
            if event.action == KeyAction::Press {
                self.consumed_keys.insert(event.code);
            }
            match outcome {
                CopyModeKey::Copy(text) => self.copy_text(text),
                CopyModeKey::Find => self.push(WorkspaceEvent::ShowFind { pane }),
                CopyModeKey::Handled | CopyModeKey::Exit => {}
            }
            return Ok(true);
        }
        if let Some(send) = self.active_send_binding(pane, event).cloned() {
            let sent = session.send_typed_bytes(&send.bytes);
            self.consumed_keys.insert(event.code);
            for peer in self.broadcast_peers(pane) {
                let _ = peer.send_typed_bytes(&send.bytes);
            }
            return Ok(sent);
        }
        let used = session.key(event)?;
        // Each encodes it for its own program; one that can't take it stops no other.
        for peer in self.broadcast_peers(pane) {
            let _ = peer.key(event);
        }
        if used
            && self.config.restore.commands
            && event.action == KeyAction::Press
            && matches!(event.code, KeyCode::Enter | KeyCode::NumpadEnter)
        {
            self.mark_checkpoint_dirty();
        }
        Ok(used)
    }

    /// The key sequences in a key event (ADR 0029): the press of a chord that starts a
    /// sequence makes the sequence wait, and the next key press ends it and runs the action
    /// of the sequence, if the two keys have one. While a sequence waits, modifier keys and
    /// repeats change nothing, and text without a key (an input method) ends the wait and
    /// goes to the program. Returns whether the event was used here.
    fn sequence_key(&mut self, pane: PaneId, event: &KeyEvent) -> Result<bool> {
        if let Some(held) = self.held_sequence
            && held.repeats(event)
        {
            self.consumed_keys.insert(held.code);
            if self.held_prefix_cycle.is_some_and(|cycle| {
                !cycle.prefix.mods.is_empty()
                    && !event.mods.binding_mods().contains(cycle.prefix.mods)
            }) {
                self.end_held_prefix_cycle();
            }
            if let Some(action) = held.action.filter(|action| action.repeats()) {
                let window = self.window_of(pane);
                let events = self.events.len();
                self.perform(action, pane)?;
                let after_pane = self.keyboard_pane_after(window, events);
                if let Some(held) = &mut self.held_sequence {
                    held.other_pane = after_pane != Some(pane);
                }
                if action == Action::FirstAgent {
                    self.follow_held_prefix_cycle(window, after_pane);
                }
            }
            return Ok(true);
        }
        // A press of another key ends the hold, also when the release went elsewhere (an
        // action that moved the focus to a text field of the frontend). A modifier does not.
        if event.action == KeyAction::Press && !is_modifier(event.code) {
            self.held_sequence = None;
        }
        if let Some(cycle) = self.held_prefix_cycle {
            if event.action == KeyAction::Release {
                return Ok(false);
            }
            if !cycle.prefix.mods.is_empty()
                && !event.mods.binding_mods().contains(cycle.prefix.mods)
            {
                self.end_held_prefix_cycle();
            } else if cycle.repeats_prefix(event) {
                self.consumed_keys.insert(event.code);
                return Ok(true);
            } else if is_modifier(event.code) {
                return Ok(false);
            } else if cycle.matches_second(event) {
                self.consumed_keys.insert(event.code);
                self.held_sequence = Some(HeldSequence {
                    code: event.code,
                    action: Some(Action::FirstAgent),
                    other_pane: false,
                });
                let window = self.window_of(pane);
                let events = self.events.len();
                self.perform(Action::FirstAgent, pane)?;
                let after_pane = self.keyboard_pane_after(window, events);
                if let Some(held) = &mut self.held_sequence {
                    held.other_pane = after_pane != Some(pane);
                }
                self.follow_held_prefix_cycle(window, after_pane);
                return Ok(true);
            } else {
                self.end_held_prefix_cycle();
            }
        }
        let Some(pending) = self.pending_sequence else {
            // In copy mode its keys come first: Ctrl-F is a page down there. Navigation mode
            // takes the keys before copy mode, so there the prefix starts its wait.
            let copy_mode = self.session(pane).is_some_and(|s| s.copy_mode())
                && !self.navigating_in(pane)
                && pytty_vt::is_copy_mode_command(event);
            let Some(first) = self
                .bindings
                .lookup_sequence_start(event)
                .filter(|_| event.action == KeyAction::Press && !copy_mode)
            else {
                return Ok(false);
            };
            let Some(window) = self.window_of(pane) else {
                return Ok(false);
            };
            self.consumed_keys.insert(event.code);
            if self.bindings.prefix() == Some(first) {
                self.prefix_press = Some((first, event.clone()));
            }
            self.pending_sequence = Some(PendingSequence {
                window,
                pane,
                first,
                first_code: event.code,
                first_held: true,
            });
            self.push(WorkspaceEvent::PrefixPending {
                window,
                pane,
                pending: true,
            });
            return Ok(true);
        };
        if pending.pane != pane {
            self.end_key_sequence();
            return Ok(false);
        }
        // The release of a key pressed before the wait goes to the program, so that the
        // program gets each press and release in pairs; `key` swallowed the releases of the
        // keys that the wait took (`consumed_keys`).
        if event.action == KeyAction::Release {
            return Ok(false);
        }
        if crate::action::is_modifier(event.code) {
            if event.action == KeyAction::Press {
                self.consumed_keys.insert(event.code);
            }
            return Ok(true);
        }
        if event.action == KeyAction::Repeat {
            return Ok(true);
        }
        if event.code == KeyCode::Unidentified && event.text.is_some() {
            self.end_key_sequence();
            return Ok(false);
        }
        self.consumed_keys.insert(event.code);
        // The repeats of the second key go nowhere, also when the two keys have no sequence.
        self.held_sequence = Some(HeldSequence {
            code: event.code,
            action: None,
            other_pane: false,
        });
        // Escape always cancels: no sequence has it as its second key.
        if event.code == KeyCode::Escape {
            self.end_key_sequence();
            self.end_first_agent_cycle();
            return Ok(true);
        }
        let matched = self
            .bindings
            .lookup_sequence_end_entry(pending.first, event)
            .map(|(second, binding)| (second, binding.clone()))
            .or_else(|| {
                if self.bindings.prefix() != Some(pending.first)
                    || pending.first.mods.is_empty()
                    || !event.mods.binding_mods().contains(pending.first.mods)
                {
                    return None;
                }
                let stripped = KeyEvent {
                    mods: event.mods & !pending.first.mods,
                    ..event.clone()
                };
                self.bindings
                    .lookup_sequence_end_entry(pending.first, &stripped)
                    .filter(|(_, binding)| matches!(binding, Binding::Action(Action::FirstAgent)))
                    .map(|(second, binding)| (second, binding.clone()))
            });
        let arm_held_prefix = matches!(matched, Some((_, Binding::Action(Action::FirstAgent))))
            && self.bindings.prefix() == Some(pending.first)
            && if pending.first.mods.is_empty() {
                pending.first_held
            } else {
                event.mods.binding_mods().contains(pending.first.mods)
            };
        if arm_held_prefix {
            // Keep the prefix indicator on screen as it transitions into `held_prefix_cycle`.
            self.pending_sequence = None;
        } else {
            self.end_key_sequence();
        }
        match matched {
            Some((second, Binding::Action(action))) => {
                let window = self.window_of(pane);
                let events = self.events.len();
                if let Some(held) = &mut self.held_sequence {
                    held.action = Some(action);
                }
                self.perform(action, pane)?;
                // An action that gives the keyboard to a text field of the frontend keeps the
                // pane: the release of the key can go to the field, so a later press of the key
                // in the terminal is a new key.
                let after_pane = self.keyboard_pane_after(window, events);
                let other_pane = after_pane != Some(pane);
                if let Some(held) = &mut self.held_sequence {
                    held.other_pane = other_pane;
                }
                if arm_held_prefix {
                    self.held_prefix_cycle = Some(HeldPrefixCycle {
                        window: pending.window,
                        pane: pending.pane,
                        prefix: pending.first,
                        prefix_code: pending.first_code,
                        second,
                    });
                    self.follow_held_prefix_cycle(window, after_pane);
                }
            }
            Some((_, Binding::Send(send))) => {
                self.end_first_agent_cycle();
                if let Some(session) = self.session_handle(pane)
                    && !session.copy_mode()
                    && (send.scope == SendScope::Always || session.is_primary_legacy_keys())
                {
                    self.acknowledge_result(pane);
                    session.send_typed_bytes(&send.bytes);
                    for peer in self.broadcast_peers(pane) {
                        let _ = peer.send_typed_bytes(&send.bytes);
                    }
                }
            }
            None => {
                self.end_first_agent_cycle();
            }
        }
        Ok(true)
    }

    /// Move an active `held_prefix_cycle` indicator to the newly focused pane and window,
    /// emitting `PrefixPending` hide/show events when the window changes.
    fn follow_held_prefix_cycle(
        &mut self,
        fallback_window: Option<WindowId>,
        after_pane: Option<PaneId>,
    ) {
        let Some(old) = self.held_prefix_cycle else {
            return;
        };
        let new_pane = after_pane.unwrap_or(old.pane);
        let new_window = after_pane
            .and_then(|p| self.window_of(p))
            .or(fallback_window)
            .unwrap_or(old.window);
        if let Some(cycle) = &mut self.held_prefix_cycle {
            cycle.window = new_window;
            cycle.pane = new_pane;
        }
        if new_window != old.window {
            self.push(WorkspaceEvent::PrefixPending {
                window: old.window,
                pane: old.pane,
                pending: false,
            });
            self.push(WorkspaceEvent::PrefixPending {
                window: new_window,
                pane: new_pane,
                pending: true,
            });
        }
    }

    /// End a held-prefix `first_agent` cycle and hide its indicator, leaving
    /// `agent_panes.cycle` intact so another `prefix+space` continues the cycle.
    pub(super) fn end_held_prefix_cycle(&mut self) {
        if let Some(cycle) = self.held_prefix_cycle.take() {
            self.push(WorkspaceEvent::PrefixPending {
                window: cycle.window,
                pane: cycle.pane,
                pending: false,
            });
        }
    }

    /// The pane that gets the keyboard after an action on a pane of `window`, with the events
    /// from index `since` on: the focused pane of the window that the action brings to the
    /// front (a new window, another open window, the hotkey window), else of `window` (a
    /// new tab, a closed pane, the last pane of the window). `None` when that window closed.
    fn keyboard_pane_after(&self, window: Option<WindowId>, since: usize) -> Option<PaneId> {
        let events = self.events.get(since..).unwrap_or_default();
        let front = events.iter().rev().find_map(|event| match event {
            WorkspaceEvent::ActivateWindow(w) | WorkspaceEvent::WindowOpened(w) => Some(*w),
            WorkspaceEvent::Ui {
                ui: AppUi::ToggleHotkeyWindow,
                ..
            } => self.hotkey_window,
            _ => None,
        });
        self.focused_pane(front.or(window)?)
    }

    /// Whether a key sequence waits for its second key (ADR 0029): the prefix, or another
    /// first key of a sequence. The next key press goes to the sequence, so a frontend
    /// sends it to [`Workspace::key`] past its input method. The window of the pane shows
    /// an indicator ([`WorkspaceEvent::PrefixPending`]).
    pub fn prefix_pending(&self) -> bool {
        self.pending_sequence.is_some() || self.held_prefix_cycle.is_some()
    }

    /// The first key of the waiting key sequence (or held-prefix `first_agent` cycle), as
    /// the platform writes it (`Ctrl+F`), for the indicator; `None` when none is active.
    pub fn pending_sequence_label(&self) -> Option<String> {
        self.pending_sequence
            .map(|pending| pending.first.label(self.platform))
            .or_else(|| {
                self.held_prefix_cycle
                    .map(|cycle| cycle.prefix.label(self.platform))
            })
    }

    /// End the wait of a key sequence with no action, if one waits. The core does it at a
    /// mouse press, a paste, a change of the focused pane, a window that loses the focus, a
    /// config reload and an action from a menu, the palette or a script; a frontend calls it
    /// when it sends text to a pane past [`Workspace::key`] (an input method).
    pub fn end_key_sequence(&mut self) {
        if let Some(pending) = self.pending_sequence.take() {
            self.push(WorkspaceEvent::PrefixPending {
                window: pending.window,
                pane: pending.pane,
                pending: false,
            });
        }
    }

    /// A frontend calls it before it sends text with no key to `pane` past
    /// [`Workspace::key`] (an input method). It ends the wait of a key sequence, and returns
    /// whether the text may go to the program: not while navigation mode is on in the window
    /// of the pane.
    pub fn text_without_key(&mut self, pane: PaneId) -> bool {
        self.end_key_sequence();
        self.end_first_agent_cycle();
        if self.navigating_in(pane) {
            return false;
        }
        self.acknowledge_result(pane);
        true
    }

    /// The key that the core holds until its release: the second key of the last key
    /// sequence, or the key that ended navigation mode. Its repeats go to no program. When
    /// its action opened a text field (Rename Space), the frontend keeps the repeats from
    /// the field and tells the release with [`Workspace::held_key_released`].
    pub fn held_key(&self) -> Option<KeyCode> {
        let sequence = self.held_sequence.map(|held| held.code);
        sequence.or(self.navigation_end_key)
    }

    /// The release of `code` came to a widget of the frontend that is not a terminal: the
    /// hold of [`Workspace::held_key`] ends.
    pub fn held_key_released(&mut self, code: KeyCode) {
        if self
            .held_prefix_cycle
            .is_some_and(|cycle| cycle.released_by(code))
        {
            self.end_held_prefix_cycle();
        }
        if self.held_sequence.is_some_and(|held| held.code == code) {
            self.held_sequence = None;
        }
        if self.navigation_end_key == Some(code) {
            self.navigation_end_key = None;
        }
        self.consumed_keys.remove(&code);
    }

    /// Resolve the send-to-terminal binding for `event` in `pane`, checking the pane's active
    /// profile first (`[profiles.<prof>.keybindings]`), then global `[keybindings]` and
    /// platform defaults. Returns `None` if explicitly unbound or not bound to a send action.
    fn resolve_send_binding(&self, pane: PaneId, event: &KeyEvent) -> Option<&SendBinding> {
        if let Some(profile) = self.effective_profile(pane)
            && let Some(table) = self.profile_send_bindings.get(profile)
            && let Some(entry) = table.lookup(event)
        {
            return entry;
        }
        self.bindings
            .lookup_binding(event)
            .and_then(Binding::as_send)
    }

    /// The send binding that will fire for `event` in `pane`, respecting `SendScope` and copy
    /// mode.
    fn active_send_binding(&self, pane: PaneId, event: &KeyEvent) -> Option<&SendBinding> {
        let send = self.resolve_send_binding(pane, event)?;
        let session = self.session(pane)?;
        if session.copy_mode() {
            return None;
        }
        if send.scope == SendScope::PrimaryScreen && !session.is_primary_legacy_keys() {
            return None;
        }
        Some(send)
    }

    /// Whether a key press goes to the core before an input method: it has a shortcut, it
    /// starts a key sequence, a key sequence waits for it, or it repeats the held second key
    /// of a sequence (also as a press in the pane that the action focused). Also each key
    /// while navigation mode is on, and the held key that ended the mode.
    pub fn key_is_bound(&self, event: &KeyEvent) -> bool {
        self.pending_sequence.is_some()
            || self
                .held_prefix_cycle
                .is_some_and(|cycle| cycle.claims(event))
            || self.navigation_on()
            || self.navigation_end_key == Some(event.code)
            || self.lookup_key(event).is_some()
            || self
                .bindings
                .lookup_binding(event)
                .is_some_and(|b| b.as_send().is_some())
            || self.bindings.lookup_sequence_start(event).is_some()
            || self.held_sequence.is_some_and(|held| held.repeats(event))
    }

    /// Like [`Workspace::key_is_bound`], scoped to `pane` so per-profile send bindings,
    /// `PrimaryScreen` scope, and per-window space availability are checked accurately.
    pub fn key_is_bound_in(&self, pane: PaneId, event: &KeyEvent) -> bool {
        self.pending_sequence.is_some()
            || self
                .held_prefix_cycle
                .is_some_and(|cycle| cycle.claims(event))
            || self.navigation_on()
            || self.navigation_end_key == Some(event.code)
            || self.shortcut_in(pane, event).is_some()
            || self.bindings.lookup_sequence_start(event).is_some()
            || self.held_sequence.is_some_and(|held| held.repeats(event))
            || self.active_send_binding(pane, event).is_some()
    }

    /// `send_prefix`: the key event of the last press of the prefix again, to `pane` and the
    /// rest of its broadcast group, as typed input. Before the first press, an event made
    /// from the prefix chord. Nothing without a prefix, and nothing while `pane` is in copy
    /// mode.
    fn send_prefix(&mut self, pane: PaneId) -> Result<bool> {
        let Some(prefix) = self.bindings.prefix() else {
            return Ok(false);
        };
        let press = match &self.prefix_press {
            Some((chord, event)) if *chord == prefix => event.clone(),
            _ => prefix.key_event(),
        };
        let release = KeyEvent {
            action: KeyAction::Release,
            ..press.clone()
        };
        // The program below copy mode does not get it: the user does not see its effect.
        let Some(session) = self.session_handle(pane).filter(|s| !s.copy_mode()) else {
            return Ok(false);
        };
        self.acknowledge_result(pane);
        session.key(&press)?;
        session.key(&release)?;
        for peer in self.broadcast_peers(pane) {
            let _ = peer.key(&press);
            let _ = peer.key(&release);
        }
        Ok(true)
    }

    /// Handle a mouse event for `pane`: reporting, selection (with copy-on-select and the
    /// Linux primary selection) and wheel scrolling. A press also focuses the pane.
    pub fn mouse(&mut self, pane: PaneId, event: &MouseEvent) -> Result<MouseOutcome> {
        if event.action == MouseAction::Press {
            self.end_key_sequence();
            self.end_first_agent_cycle();
            self.end_sidebar_navigation();
            self.acknowledge_result(pane);
        }
        let Some(session) = self.session(pane) else {
            return Ok(MouseOutcome::Ignored);
        };
        let outcome = session.mouse(event)?;
        let selection_done = outcome == MouseOutcome::Selection
            && event.action == MouseAction::Release
            && event.button == Some(MouseButton::Left);
        let text = selection_done
            .then(|| session.selected_text())
            .flatten()
            .filter(|text| !text.is_empty());
        if let Some(text) = text {
            if cfg!(target_os = "linux") {
                self.push(WorkspaceEvent::CopyToClipboard {
                    text: text.clone(),
                    target: ClipboardTarget::Primary,
                });
            }
            if self.config.clipboard.copy_on_select {
                self.push(WorkspaceEvent::CopyToClipboard {
                    text,
                    target: ClipboardTarget::Standard,
                });
            }
        }
        if event.action == MouseAction::Press {
            self.confirm_focus(pane);
            if self.window_of(pane).and_then(|w| self.focused_pane(w)) != Some(pane) {
                self.focus_pane(pane);
            }
        }
        Ok(outcome)
    }

    /// A selection drag in `pane` left the pointer outside it: the frontend calls
    /// [`Workspace::selection_autoscroll_tick`] every
    /// [`SELECTION_AUTOSCROLL_INTERVAL`](crate::SELECTION_AUTOSCROLL_INTERVAL) on its UI
    /// thread until that returns `false`. Check after each [`MouseOutcome::Selection`].
    pub fn selection_autoscrolling(&self, pane: PaneId) -> bool {
        self.session(pane)
            .is_some_and(|session| session.selection_autoscrolling())
    }

    /// One step of selection autoscroll ([`Session::selection_autoscroll_tick`]); `false`
    /// (stop ticking) once the drag ended, the pointer is back inside or the pane is gone.
    pub fn selection_autoscroll_tick(&self, pane: PaneId) -> Result<bool> {
        match self.session(pane) {
            Some(session) => session.selection_autoscroll_tick(),
            None => Ok(false),
        }
    }

    /// Text copy mode copied: to the clipboard, and on Linux the primary selection too (as a
    /// mouse selection).
    fn copy_text(&mut self, text: String) {
        if cfg!(target_os = "linux") {
            self.push(WorkspaceEvent::CopyToClipboard {
                text: text.clone(),
                target: ClipboardTarget::Primary,
            });
        }
        self.push(WorkspaceEvent::CopyToClipboard {
            text,
            target: ClipboardTarget::Standard,
        });
    }

    /// Paste clipboard text into a pane and the rest of its broadcast group. With
    /// `confirm_paste` on, text that could run commands in any of them returns
    /// [`PasteOutcome::NeedsConfirmation`] and goes nowhere; ask, then call
    /// [`Workspace::paste_unchecked`].
    pub fn paste(&mut self, pane: PaneId, text: &str) -> Result<PasteOutcome> {
        self.end_key_sequence();
        self.end_first_agent_cycle();
        if !self.config.clipboard.confirm_paste {
            return self
                .paste_unchecked(pane, text)
                .map(|()| PasteOutcome::Pasted);
        }
        let Some(session) = self.session_handle(pane) else {
            return Ok(PasteOutcome::Pasted);
        };
        // Pasting goes to the program: copy mode is over.
        session.exit_copy_mode();
        let peers = self.broadcast_peers(pane);
        if !session.paste_is_safe(text) || !peers.iter().all(|peer| peer.paste_is_safe(text)) {
            return Ok(PasteOutcome::NeedsConfirmation);
        }
        if !text.is_empty() {
            self.acknowledge_result(pane);
        }
        let outcome = session.paste(text)?;
        if outcome == PasteOutcome::Pasted {
            for peer in self.broadcast_peers(pane) {
                let _ = peer.paste(text);
            }
            if self.config.restore.commands && text.contains(['\n', '\r']) {
                self.mark_checkpoint_dirty();
            }
        }
        Ok(outcome)
    }

    /// The text to type for files dropped on `pane`, quoted for the shell that reads it: on
    /// Windows by the pane's foreground program (cmd, PowerShell, wsl, ssh, ...), elsewhere
    /// for a POSIX shell. When `confirm` is set, show the text and ask before
    /// [`Workspace::paste_unchecked`]; otherwise [`Workspace::paste`] it.
    pub fn dropped_paths<'a>(
        &self,
        pane: PaneId,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> crate::shell_quote::DroppedPaths {
        use crate::shell_quote::Shell;
        let shell = if cfg!(windows) {
            // ConPTY consoles have no foreground group, so this is a guess that only picks
            // the quoting; the confirmation does not depend on it.
            self.session(pane).map_or(Shell::Unknown, |s| {
                let foreground = s.foreground_process();
                let all = s.descendants();
                Shell::detect(
                    foreground.as_ref().map(|p| p.name.as_str()),
                    all.iter().map(|p| p.name.as_str()),
                )
            })
        } else {
            Shell::Posix
        };
        crate::shell_quote::quote_dropped(shell, cfg!(windows), paths)
    }

    /// Paste Escaped: paste `text` (the clipboard) as one argument, quoted for the shell that
    /// reads it as [`Workspace::dropped_paths`] quotes a path. One line ending at the end
    /// (`\n` or `\r\n`, which a copy often takes with the text) is dropped. When the quoting
    /// asks first, nothing is typed and [`QuotedPaste::NeedsConfirmation`] has the quoted
    /// text. Empty text pastes nothing.
    pub fn paste_escaped(&mut self, pane: PaneId, text: &str) -> Result<QuotedPaste> {
        self.end_key_sequence();
        self.end_first_agent_cycle();
        let text = text
            .strip_suffix('\n')
            .map_or(text, |text| text.strip_suffix('\r').unwrap_or(text));
        if text.is_empty() {
            return Ok(QuotedPaste::Pasted);
        }
        let quoted = self.dropped_paths(pane, [text]);
        self.paste_quoted(pane, quoted)
    }

    /// Pastes `quoted`, unless its quoting or `paste` asks first.
    fn paste_quoted(
        &mut self,
        pane: PaneId,
        quoted: crate::shell_quote::DroppedPaths,
    ) -> Result<QuotedPaste> {
        if quoted.confirm {
            return Ok(QuotedPaste::NeedsConfirmation(quoted.text));
        }
        Ok(match self.paste(pane, &quoted.text)? {
            PasteOutcome::Pasted => QuotedPaste::Pasted,
            PasteOutcome::NeedsConfirmation => QuotedPaste::NeedsConfirmation(quoted.text),
        })
    }

    pub fn paste_unchecked(&mut self, pane: PaneId, text: &str) -> Result<()> {
        self.end_key_sequence();
        self.end_first_agent_cycle();
        let Some(session) = self.session_handle(pane) else {
            return Ok(());
        };
        session.exit_copy_mode();
        if !text.is_empty() {
            self.acknowledge_result(pane);
        }
        session.paste_unchecked(text)?;
        for peer in self.broadcast_peers(pane) {
            let _ = peer.paste_unchecked(text);
        }
        if self.config.restore.commands && text.contains(['\n', '\r']) {
            self.mark_checkpoint_dirty();
        }
        Ok(())
    }

    /// Whether the docked composer is open for `pane`.
    pub fn composer_open(&self, pane: PaneId) -> bool {
        self.composer.get(&pane).is_some_and(|state| state.open)
    }

    /// Set whether the docked composer is open for `pane`, keeping any non-empty draft.
    pub fn set_composer_open(&mut self, pane: PaneId, open: bool) {
        if !open {
            if let Some(state) = self.composer.get_mut(&pane) {
                if state.draft.is_empty() {
                    self.composer.remove(&pane);
                } else {
                    state.open = false;
                }
            }
            return;
        }
        if self.panes.contains_key(&pane) {
            self.composer.entry(pane).or_default().open = true;
        }
    }

    /// The unsent composer draft stored for `pane` (empty when none).
    pub fn composer_draft(&self, pane: PaneId) -> &str {
        self.composer
            .get(&pane)
            .map_or("", |state| state.draft.as_str())
    }

    /// Update the unsent composer draft stored for `pane`.
    pub fn set_composer_draft(&mut self, pane: PaneId, text: String) {
        if !self.panes.contains_key(&pane) {
            return;
        }
        if text.is_empty() {
            if let Some(state) = self.composer.get_mut(&pane) {
                if state.open {
                    state.draft.clear();
                } else {
                    self.composer.remove(&pane);
                }
            }
            return;
        }
        self.composer.entry(pane).or_default().draft = text;
    }

    /// Send composed multi-line text to `pane` (and its broadcast peers), optionally
    /// submitting with Enter, then clear its draft and close the composer for `pane`.
    pub fn send_composer(&mut self, pane: PaneId, text: &str, submit: bool) -> Result<()> {
        self.end_key_sequence();
        self.end_first_agent_cycle();
        if submit || !text.is_empty() {
            self.acknowledge_result(pane);
        }
        if let Some(session) = self.session(pane) {
            session.send_composer(text, submit)?;
            for peer in self.broadcast_peers(pane) {
                let _ = peer.send_composer(text, submit);
            }
            if self.config.restore.commands && (submit || text.contains(['\n', '\r'])) {
                self.mark_checkpoint_dirty();
            }
        }
        self.composer.remove(&pane);
        Ok(())
    }

    /// Precise (trackpad) scrolling in lines; negative scrolls up into history. Fractions
    /// accumulate per pane. Routed like wheel events: reported to programs that enabled
    /// mouse reporting, arrow keys on the alternate screen with DECSET 1007, otherwise the
    /// viewport scrolls.
    pub fn scroll(&mut self, pane: PaneId, delta_lines: f64) -> Result<MouseOutcome> {
        if delta_lines.is_finite() && delta_lines != 0.0 {
            self.acknowledge_result(pane);
        }
        match self.session(pane) {
            Some(session) => session.scroll_lines(delta_lines),
            None => Ok(MouseOutcome::Ignored),
        }
    }

    /// The user dragged the scrollbar of `pane`: `row` of the scrollback (0 is the oldest) is
    /// the first row that shows.
    pub fn scroll_to_row(&mut self, pane: PaneId, row: usize) {
        self.acknowledge_result(pane);
        if let Some(session) = self.session(pane) {
            let offset = session.scrollbar().offset as isize;
            session.scroll(Scroll::Lines(row as isize - offset));
        }
    }

    /// The `scroll_*` actions on `pane`.
    fn scroll_action(&mut self, action: Action, pane: PaneId) {
        // Read it first: a pane that is an agent pane only through its report is none after
        // the result ends. The jump can send wheel events to the program, so it comes last.
        let agent = self.agent_pane(pane).is_some();
        self.acknowledge_result(pane);
        let Some(session) = self.session_handle(pane) else {
            return;
        };
        match action {
            Action::ScrollLineUp => session.scroll(Scroll::Lines(-1)),
            Action::ScrollLineDown => session.scroll(Scroll::Lines(1)),
            Action::ScrollPageUp => session.scroll(Scroll::Pages(-1)),
            Action::ScrollPageDown => session.scroll(Scroll::Pages(1)),
            Action::ScrollToTop => session.scroll(Scroll::Top),
            Action::ScrollToBottom => session.scroll(Scroll::Bottom),
            // The prompts of an agent are the messages of the user.
            Action::ScrollToPrompt(n) if agent && session.jump_to_message(n < 0) => {}
            Action::ScrollToPrompt(n) => session.scroll(Scroll::Prompt(isize::from(n))),
            _ => {}
        }
    }

    /// The fingers lifted from a touchpad at `lines_per_second`: the view of `pane` glides
    /// on ([`Session::scroll_glide_start`]). When this returns `true`, the frontend calls
    /// [`Workspace::scroll_glide_tick`] on each frame of its UI thread until that returns
    /// `false`. For a toolkit that gives only the velocity (GTK); macOS and Windows get the
    /// glide from the system as scroll events.
    pub fn scroll_glide_start(&self, pane: PaneId, lines_per_second: f64) -> bool {
        self.session(pane)
            .is_some_and(|session| session.scroll_glide_start(lines_per_second))
    }

    /// One frame of a glide, `dt` after the last one ([`Session::scroll_glide_tick`]);
    /// `false` (stop ticking) when the glide ended or the pane is gone.
    pub fn scroll_glide_tick(&self, pane: PaneId, dt: std::time::Duration) -> Result<bool> {
        match self.session(pane) {
            Some(session) => session.scroll_glide_tick(dt),
            None => Ok(false),
        }
    }

    /// The fingers touched the touchpad again: end the glide of `pane`.
    pub fn scroll_glide_stop(&self, pane: PaneId) {
        if let Some(session) = self.session(pane) {
            session.scroll_glide_stop();
        }
    }

    /// Search a pane's screen and scrollback for literal text (smart case); an empty
    /// needle closes the search.
    pub fn search(&mut self, pane: PaneId, needle: &str) -> Result<SearchStatus> {
        self.search_query(pane, &SearchQuery::literal(needle))
    }

    /// Search with a full query (regex, case mode). All matches are highlighted in the
    /// pane's frames; an invalid regex is an error for the find bar to show. The history is
    /// searched in the background: [`WorkspaceEvent::SearchUpdated`] follows.
    pub fn search_query(&mut self, pane: PaneId, query: &SearchQuery) -> Result<SearchStatus> {
        match self.session(pane) {
            Some(session) => session.search_query(query),
            None => Ok(SearchStatus::default()),
        }
    }

    /// Find Globally: search every pane of every window. Each pane searches its history in
    /// the background, so this returns at once with what the screens show; refresh with
    /// [`Workspace::search_results`] on [`WorkspaceEvent::SearchUpdated`]. An empty pattern
    /// ends the search everywhere. An invalid regex is an error and changes nothing.
    pub fn search_all(&mut self, query: &SearchQuery) -> Result<Vec<PaneMatches>> {
        query.validate()?;
        for pane in self.panes_in_order() {
            if let Some(session) = self.session(pane) {
                session.search_query(query)?;
            }
        }
        Ok(self.search_results())
    }

    /// Every pane with a search, in window, tab and split order, with its matches so far.
    pub fn search_results(&self) -> Vec<PaneMatches> {
        let mut results = Vec::new();
        for window in self.listed_windows(None) {
            let layout = &window.layout;
            // The pinned pane is found in the tab on screen.
            let pinned = layout
                .pinned()
                .filter(|_| !layout.is_empty())
                .into_iter()
                .flat_map(|p| p.panes())
                .map(|pane| (layout.active_tab().id(), pane));
            let in_tabs = layout
                .all_tabs()
                .flat_map(|tab| tab.panes().into_iter().map(|pane| (tab.id(), pane)));
            for (tab, pane) in in_tabs.chain(pinned) {
                let Some(session) = self.session(pane).filter(|s| s.search_active()) else {
                    continue;
                };
                let status = session.search_status().unwrap_or_default();
                results.push(PaneMatches {
                    pane,
                    tab,
                    window: window.id,
                    match_count: status.total_matches,
                    complete: status.complete,
                    first_match_preview: session.search_preview(0),
                });
            }
        }
        results
    }

    /// Jump to a match: select its pane's tab, focus the pane, activate the window
    /// ([`WorkspaceEvent::ActivateWindow`]) and select match `index` (0 is the newest),
    /// scrolled into view.
    pub fn reveal_match(&mut self, pane: PaneId, index: usize) -> Result<SearchStatus> {
        let (Some(session), Some(window)) = (self.session_handle(pane), self.window_of(pane))
        else {
            return Ok(SearchStatus::default());
        };
        self.focus_pane(pane);
        self.push(WorkspaceEvent::ActivateWindow(window));
        session.search_select(index)
    }

    // ---- links ---------------------------------------------------------------------

    /// What is at a viewport cell of a pane: an OSC 8 hyperlink or a smart selection match
    /// (URL, email, existing file with `:line:column`, git hash, IP...).
    pub fn hit_test(&self, pane: PaneId, at: CellPoint) -> Option<Hit> {
        self.session(pane)?.hit_test(at)
    }

    /// Underline the link under the pointer: call on pointer motion while
    /// [`Workspace::link_modifier`] is held, with `None` otherwise or when the pointer leaves.
    /// Returns the link (show a pointing hand, a tooltip with its target).
    pub fn set_hover(&mut self, pane: PaneId, at: Option<CellPoint>) -> Option<Hit> {
        if let Some(previous) = self.hovered.filter(|&p| p != pane || at.is_none())
            && let Some(session) = self.session(previous)
        {
            session.set_hover(None);
        }
        let hit = self.session(pane)?.set_hover(at);
        self.hovered = hit.is_some().then_some(pane);
        hit
    }

    /// Open the link at a cell (a click with [`Workspace::link_modifier`] held), or with
    /// `None` the underlined link or the selection; returns whether there was one. The next
    /// [`Workspace::poll_events`] starts the program of a rule or the editor, or gives the
    /// pane's [`Event::OpenUrl`], [`Event::OpenFile`] or [`Event::ShowInFileManager`].
    pub fn open_link(&mut self, pane: PaneId, at: Option<CellPoint>) -> bool {
        self.acknowledge_result(pane);
        self.session(pane).is_some_and(|s| s.open_link(at))
    }

    /// The modifier for hovering and clicking links: Cmd on macOS, Ctrl elsewhere.
    pub fn link_modifier(&self) -> Mods {
        links::link_modifier(self.platform)
    }

    // ---- processes -----------------------------------------------------------------

    /// Panes where a program other than the shell runs, in window, tab and split order:
    /// "N programs are still running" before closing a window, a tab or quitting.
    pub fn busy_panes(&self, scope: PaneScope) -> Vec<PaneId> {
        let in_scope = |window: &Window, space: &Space, tab: &Tab| match scope {
            PaneScope::All => true,
            PaneScope::Window(id) => window.id == id,
            PaneScope::Space(id) => space.id() == id,
            PaneScope::Tab(id) => tab.id() == id,
        };
        // A pinned pane closes with its window, not with a tab or a space.
        let pinned = |w: &Window| {
            let in_scope = match scope {
                PaneScope::All => true,
                PaneScope::Window(id) => w.id == id,
                PaneScope::Space(_) | PaneScope::Tab(_) => false,
            };
            w.layout
                .pinned()
                .filter(|_| in_scope)
                .map(|p| p.panes())
                .unwrap_or_default()
        };
        let window = match scope {
            // Closing it ends nothing while others show the same.
            PaneScope::Window(id) if self.shares(id) && !self.ends_with_window(id) => {
                return Vec::new();
            }
            PaneScope::Window(id) => Some(id),
            _ => None,
        };
        self.listed_windows(window)
            .into_iter()
            .flat_map(|w| {
                let spaces = w.layout.spaces().iter();
                let tabs = spaces.flat_map(move |space| {
                    let tabs = space.tabs().iter();
                    tabs.filter(move |tab| in_scope(w, space, tab))
                });
                tabs.flat_map(Tab::panes).chain(pinned(w))
            })
            .filter(|&pane| self.session(pane).is_some_and(Session::is_busy))
            .collect()
    }

    /// The close [`AppUi::ConfirmClose`] asks about, while it waits for an answer.
    pub fn close_request(&self, id: CloseRequestId) -> Option<&CloseRequest> {
        self.close_requests
            .iter()
            .find(|(pending, _)| *pending == id)
            .map(|(_, request)| request)
    }

    /// Ready-to-show heading, explanation and confirm label for [`AppUi::ConfirmClose`].
    pub fn close_prompt(&self, id: CloseRequestId) -> Option<ClosePrompt> {
        let request = self.close_request(id)?;
        let names: Vec<String> = request
            .busy
            .iter()
            .filter_map(|p| {
                self.session(*p)?
                    .foreground_process()
                    .filter(|fg| !fg.name.is_empty())
                    .map(|fg| fg.name)
            })
            .collect();
        let quit_would_keep =
            !request.busy.is_empty() && request.busy.iter().all(|&pane| self.outlives_quit(pane));
        Some(format_close_prompt(
            self.platform,
            request.action,
            &names,
            request.busy.len(),
            quit_would_keep,
        ))
    }

    /// Answer an [`AppUi::ConfirmClose`]: close after all (`proceed`) or leave things as
    /// they are. A `quit` that goes ahead emits [`WorkspaceEvent::Quit`], which needs no
    /// further confirmation. Returns whether the request was waiting.
    pub fn confirm_close(&mut self, id: CloseRequestId, proceed: bool) -> bool {
        let Some(index) = self
            .close_requests
            .iter()
            .position(|(pending, _)| *pending == id)
        else {
            return false;
        };
        let (_, request) = self.close_requests.remove(index);
        if proceed {
            self.close(request.action, request.pane);
        }
        true
    }

    /// With `window.confirm_close`, a close that would end running programs asks first
    /// ([`AppUi::ConfirmClose`]) instead. Returns whether it asked.
    fn ask_before_closing(&mut self, action: Action, target: PaneId, window: WindowId) -> bool {
        if !self.config.window.confirm_close {
            return false;
        }
        let scope = match action {
            Action::CloseTab => self
                .window(window)
                .and_then(|w| w.layout.tab(w.layout.place_showing(target)?))
                .map(|tab| PaneScope::Tab(tab.id())),
            Action::CloseSpace => self
                .window(window)
                .and_then(|w| Some(w.layout.spaces()[w.layout.place_showing(target)?.space].id()))
                .map(PaneScope::Space),
            Action::CloseWindow => Some(PaneScope::Window(window)),
            Action::Quit | Action::QuitAndEndPrograms | Action::RelaunchToUpdate => {
                Some(PaneScope::All)
            }
            _ => None,
        };
        let busy = match scope {
            // Quitting ends only the programs that do not run on in the daemon.
            Some(scope) if matches!(action, Action::Quit | Action::RelaunchToUpdate) => {
                let restart = action == Action::RelaunchToUpdate;
                let mut busy = self.busy_panes(scope);
                busy.retain(|&pane| !self.outlives(pane, restart));
                busy
            }
            Some(scope) => self.busy_panes(scope),
            None => self
                .session(target)
                .is_some_and(Session::is_busy)
                .then_some(target)
                .into_iter()
                .collect(),
        };
        if busy.is_empty() {
            return false;
        }
        let id = CloseRequestId(self.next_close_request);
        self.next_close_request += 1;
        if self.close_requests.len() >= MAX_CLOSE_REQUESTS {
            self.close_requests.remove(0);
        }
        let request = CloseRequest {
            action,
            pane: target,
            busy,
        };
        self.close_requests.push((id, request));
        self.push(WorkspaceEvent::Ui {
            window,
            ui: AppUi::ConfirmClose(id),
        });
        true
    }

    /// Close what `action` (`ClosePane`, `CloseTab`, `CloseSpace`, `CloseWindow`, `Quit`)
    /// closes for `target`, without asking.
    fn close(&mut self, action: Action, target: PaneId) {
        if self.close_tmux(action, target) {
            return;
        }
        let undo_timeout = self.undo_timeout();
        let window = self.window_of(target);
        match action {
            Action::ClosePane => match undo_timeout {
                Some(timeout) => self.close_pane_undoable(target, timeout),
                None => self.close_pane(target),
            },
            Action::CloseTab => match undo_timeout {
                Some(timeout) => self.close_tab_undoable(target, timeout),
                None => {
                    let panes = window
                        .and_then(|window| self.window(window))
                        .and_then(|w| w.layout.tab(w.layout.place_showing(target)?))
                        .map(Tab::panes)
                        .unwrap_or_default();
                    for pane in panes {
                        self.close_pane(pane);
                    }
                }
            },
            Action::CloseSpace => self.close_space_showing(target, undo_timeout),
            Action::CloseWindow => {
                if let Some(window) = window {
                    match undo_timeout {
                        Some(timeout) => self.close_window_undoable(window, timeout),
                        None => self.close_window(window),
                    }
                }
            }
            Action::Quit | Action::QuitAndEndPrograms => {
                if action == Action::QuitAndEndPrograms {
                    self.end_programs_on_quit();
                }
                self.push(WorkspaceEvent::Quit);
            }
            Action::RelaunchToUpdate => {
                if !self.updates.files_stay() {
                    // The notice goes until the new files stay the same.
                    self.push(WorkspaceEvent::UpdateInstalled);
                    return;
                }
                self.restart.requested = true;
                self.push(WorkspaceEvent::Quit);
            }
            _ => {}
        }
    }

    fn panes_in_order(&self) -> Vec<PaneId> {
        let windows = self.listed_windows(None).into_iter();
        windows.flat_map(|w| w.layout.panes()).collect()
    }

    // ---- actions ------------------------------------------------------------------

    /// Every action with its id, title, shortcuts and state for `target`.
    pub fn actions(&self, target: PaneId) -> Vec<ActionInfo> {
        Action::all()
            .into_iter()
            .map(|action| self.action_info(action, target))
            .collect()
    }

    /// The label of `action` in menus and the command palette: reflects live state where
    /// the action's behaviour depends on configuration (such as `Quit` keeping programs
    /// running when `[restore] processes` is active).
    pub fn action_title(&self, action: Action) -> String {
        match action {
            Action::Quit if self.keeps_programs() => "Quit (Keep Programs)".to_owned(),
            _ => action.title(),
        }
    }

    pub fn action_info(&self, action: Action, target: PaneId) -> ActionInfo {
        let (unavailable, checked) = self.action_state(action, target);
        ActionInfo {
            action,
            id: action.id(),
            title: self.action_title(action),
            shortcuts: self.bindings.chords_for(action),
            sequences: self
                .bindings
                .sequences_for(action)
                .into_iter()
                .filter(|sequence| sequence.chords(self.bindings.prefix()).is_some())
                .collect(),
            enabled: unavailable.is_none(),
            unavailable,
            checked,
        }
    }

    /// Why `action` cannot run on `target` (`None`: it can), and whether it is checked.
    fn action_state(&self, action: Action, target: PaneId) -> (Option<Unavailable>, bool) {
        let session = self.session(target);
        let window = self.window_of(target).and_then(|w| self.window(w));
        let layout = window.map(|w| &w.layout);
        let index = layout.and_then(|l| l.place_showing(target));
        let tab = layout.zip(index).and_then(|(l, at)| l.tab(at));
        // The tab actions are for the tabs of the active space.
        let tabs = layout.map_or(0, |l| l.tabs().len());
        let pinned = layout.is_some_and(|l| l.is_pinned(target));
        // Panes shown together, the pinned one included.
        let split = layout.zip(index).is_some_and(|(l, i)| l.is_split(i));
        let need = |ok: bool, why: Unavailable| (!ok).then_some(why);
        let has_session = need(session.is_some(), Unavailable::NotNow);
        // The numbers and the order of the spaces are those of the machine on screen.
        let listed = layout.map_or_else(Vec::new, WindowLayout::listed_spaces);
        let spaces = listed.len();
        let no_spaces = window.and_then(|w| self.spaces_unavailable(w.id));
        match action {
            Action::Copy => (
                need(
                    session.is_some_and(Session::has_selection),
                    Unavailable::NoSelection,
                ),
                false,
            ),
            Action::CopyLastCommand => (
                need(
                    session.is_some_and(Session::has_last_command),
                    Unavailable::NoLastCommand,
                ),
                false,
            ),
            Action::FindNext | Action::FindPrevious => (
                need(
                    session.is_some_and(Session::search_active),
                    Unavailable::NoSearch,
                ),
                false,
            ),
            Action::OpenLink => (
                need(
                    session.is_some_and(|s| s.link_target(None).is_some()),
                    Unavailable::NoLink,
                ),
                false,
            ),
            Action::ToggleZoom => (
                if pinned {
                    Some(Unavailable::PinnedPane)
                } else {
                    need(tab.is_some_and(Tab::is_split), Unavailable::OnePane)
                },
                tab.is_some_and(|t| t.zoom_root() == Some(ZoomRoot::Pane(target))),
            ),
            Action::ZoomPaneGroup => (
                if pinned {
                    Some(Unavailable::PinnedPane)
                } else if tab.is_some_and(|t| self.is_tmux_tab(t.id())) {
                    Some(Unavailable::TmuxTab)
                } else {
                    need(tab.is_some_and(Tab::is_split), Unavailable::OnePane)
                },
                false,
            ),
            Action::PinPane => (need(self.can_pin(target), Unavailable::TmuxPane), pinned),
            Action::FocusPane(dir) => {
                let why = if split {
                    Unavailable::NoPaneTowards(dir)
                } else {
                    Unavailable::OnePane
                };
                let neighbor = layout
                    .zip(index)
                    .is_some_and(|(l, i)| l.neighbor(i, dir).is_some());
                (need(neighbor, why), false)
            }
            Action::FocusNextPane | Action::FocusPreviousPane | Action::ResizePane(_) => {
                (need(split, Unavailable::OnePane), false)
            }
            Action::EqualizePanes => (
                need(
                    tab.is_some_and(Tab::is_split)
                        || (pinned
                            && layout
                                .and_then(|l| l.pinned())
                                .is_some_and(|p| p.is_split())),
                    Unavailable::OnePane,
                ),
                false,
            ),
            Action::NextTab
            | Action::PreviousTab
            | Action::MoveTab(_)
            | Action::MoveTabToFirst
            | Action::MoveTabToLast => (need(tabs > 1, Unavailable::OneTab), false),
            Action::SelectTab(n) => {
                let index = if n == 0 {
                    tabs.checked_sub(1)
                } else {
                    Some(usize::from(n) - 1)
                };
                let active = window.map(|w| w.layout.active_index());
                (
                    need(index.is_some_and(|i| i < tabs), Unavailable::FewerTabs(n)),
                    index.is_some() && index == active,
                )
            }
            Action::NewSpace | Action::CloseSpace | Action::RenameSpace => {
                (no_spaces.or(has_session), false)
            }
            Action::NextSpace | Action::PreviousSpace => {
                (no_spaces.or(need(spaces > 1, Unavailable::OneSpace)), false)
            }
            Action::NextMachine | Action::PreviousMachine => {
                let machines = window.map_or(0, |w| self.machines(w.id).len());
                (
                    no_spaces.or(need(machines > 1, Unavailable::NoMachines)),
                    false,
                )
            }
            Action::MoveSpace(delta) => {
                let shown = layout.map(|l| l.active_space().id());
                let why = shown.map_or(Some(Unavailable::NotNow), |space| {
                    self.move_space_unavailable(space, isize::from(delta))
                });
                (no_spaces.or(why), false)
            }
            Action::SelectSpace(n) => {
                let index = usize::from(n).checked_sub(1);
                let few = need(
                    index.is_some_and(|i| i < spaces),
                    Unavailable::FewerSpaces(n),
                );
                let space = index.and_then(|i| listed.get(i).copied());
                let active = layout.map(|l| l.active_space_index());
                (no_spaces.or(few), space.is_some() && space == active)
            }
            Action::ToggleSidebar => (no_spaces, window.is_some_and(|w| self.sidebar_on(w.id))),
            Action::ToggleAgentsSort => {
                let priority =
                    window.is_some_and(|w| self.agents_sort(w.id) == AgentsSort::Priority);
                (no_spaces, priority)
            }
            Action::NavigateSidebar => (no_spaces, window.is_some_and(|w| self.navigating(w.id))),
            Action::MoveTabToSpace(n) => {
                let to = usize::from(n).checked_sub(1);
                let few = need(to.is_some_and(|i| i < spaces), Unavailable::FewerSpaces(n));
                let space = layout
                    .zip(to)
                    .and_then(|(l, i)| l.spaces().get(*listed.get(i)?))
                    .map(Space::id);
                let why = || self.move_tab_to_space_unavailable(tab?.id(), space?);
                (no_spaces.or(few).or_else(why), false)
            }
            Action::OpenConfig | Action::ReloadConfig => (
                need(self.config_file.is_some(), Unavailable::NoConfigFile),
                false,
            ),
            Action::ImportSettings => (
                need(import_available(), Unavailable::NothingToImport),
                false,
            ),
            Action::CopyMode => (has_session, session.is_some_and(Session::copy_mode)),
            Action::ToggleComposer => (has_session, self.composer_open(target)),
            // Only what the terminal reported: the start checks the programs.
            Action::InsertPath => (
                has_session.or(need(
                    !session.is_some_and(insert_path::reports_another_machine),
                    Unavailable::RemoteFolder,
                )),
                false,
            ),
            Action::ToggleTimestamps => (has_session, session.is_some_and(Session::timestamps)),
            Action::BroadcastToggle
            | Action::BroadcastAll
            | Action::BroadcastWindow
            | Action::BroadcastOtherTabs
            | Action::BroadcastPinned
            | Action::BroadcastTab
            | Action::BroadcastPane
            | Action::BroadcastSource
            | Action::BroadcastOff => self.broadcast_action_state(action, target),
            Action::UndoClose => (
                need(self.can_undo_close(), Unavailable::NothingToUndo),
                false,
            ),
            Action::RelaunchToUpdate => (
                has_session.or(need(self.update_waits(), Unavailable::NoNewerBuild)),
                false,
            ),
            Action::FocusLastPane => (
                need(self.last_pane(target).is_some(), Unavailable::NoLastPane),
                false,
            ),
            Action::FirstAgent | Action::NextAgent | Action::PreviousAgent => {
                let other = self.agent_pane_for(action, target).is_some();
                (need(other, Unavailable::NoAgentPane), false)
            }
            Action::Unbind => (Some(Unavailable::NotNow), false),
            Action::SendPrefix => (
                need(self.bindings.prefix().is_some(), Unavailable::NoPrefix).or(has_session),
                false,
            ),
            _ => (has_session, false),
        }
    }

    /// Perform an action by id (see [`Action::id`]) on `target`.
    pub fn perform_id(&mut self, id: &str, target: PaneId) -> Result<bool> {
        let action = id
            .parse::<Action>()
            .map_err(|_| Error::UnknownAction(id.to_owned()))?;
        self.perform(action, target)
    }

    /// Perform an action with `target` as the current pane. Returns whether it did
    /// anything; results the frontend must carry out arrive as events.
    pub fn perform(&mut self, action: Action, target: PaneId) -> Result<bool> {
        self.perform_with(action, target, &SpawnOptions::default())
    }

    /// [`Workspace::perform`]; `new_window`, `new_tab` and `split:*` start their session
    /// with `spawn`.
    pub fn perform_with(
        &mut self,
        action: Action,
        target: PaneId,
        spawn: &SpawnOptions,
    ) -> Result<bool> {
        // An action from a menu, the palette or a script ends the wait of a key sequence,
        // and navigation mode where the window is now.
        self.end_key_sequence();
        if action != Action::FirstAgent {
            self.end_first_agent_cycle();
        }
        if action != Action::NavigateSidebar {
            self.end_sidebar_navigation();
        }
        if action == Action::UndoClose {
            return Ok(self.undo_close());
        }
        let Some(window) = self.window_of(target) else {
            return Ok(false);
        };
        if action.needs_spaces() && self.spaces_unavailable(window).is_some() {
            return Ok(false);
        }
        if self.perform_tmux(action, target) {
            return Ok(true);
        }
        let Some(session) = self.session(target) else {
            return Ok(false);
        };
        let size = session.pane_size();
        match action {
            Action::NewWindow => {
                // On the machine that the window shows.
                let layout = self.window(window).map(|w| &w.layout);
                let here = layout.and_then(|l| l.active_space().machine());
                let host = Self::machine_of_spawn(here, spawn);
                let spawn = SpawnOptions {
                    host: host.or_else(|| spawn.host.clone()),
                    ..spawn.clone()
                };
                self.open_window_with(Some(size), &spawn)?;
            }
            Action::NewTab | Action::NewTabAtStart => {
                let at_start = action == Action::NewTabAtStart;
                return Ok(self.open_tab(target, None, spawn, at_start)?.is_some());
            }
            Action::Split(dir) => {
                return Ok(self.split_pane(target, dir, spawn)?.is_some());
            }
            Action::PinPane => return self.set_pane_pinned(target, None),
            Action::ClosePaneNow => self.close(Action::ClosePane, target),
            Action::ClosePane
            | Action::CloseTab
            | Action::CloseSpace
            | Action::CloseWindow
            | Action::Quit
            | Action::QuitAndEndPrograms
            | Action::RelaunchToUpdate => {
                if action == Action::RelaunchToUpdate && !self.update_waits() {
                    return Ok(false);
                }
                // The last space closes its window: the question is that of the window.
                let one_space = self
                    .window(window)
                    .is_some_and(|w| w.layout.spaces().len() == 1);
                let action = match action {
                    Action::CloseSpace if one_space => Action::CloseWindow,
                    action => action,
                };
                if !self.ask_before_closing(action, target, window) {
                    self.close(action, target);
                }
            }
            Action::UndoClose => unreachable!("handled before target lookup"),
            Action::SendPrefix => return self.send_prefix(target),
            Action::FocusPane(dir) => {
                return Ok(self.change_tab(target, |layout, tab| layout.focus_direction(tab, dir)));
            }
            Action::FocusNextPane | Action::FocusPreviousPane => {
                let forward = action == Action::FocusNextPane;
                return Ok(self.change_tab(target, |layout, tab| layout.focus_next(tab, forward)));
            }
            Action::FocusLastPane => return Ok(self.focus_last_pane(target)),
            Action::FirstAgent | Action::NextAgent | Action::PreviousAgent => {
                return Ok(self.go_to_agent_pane(action, target));
            }
            Action::ResizePane(dir) => {
                return Ok(
                    self.change_tab(target, |layout, tab| layout.resize(tab, dir, RESIZE_STEP))
                );
            }
            Action::EqualizePanes => {
                return Ok(self.change_tab(target, |layout, tab| layout.equalize(tab, target)));
            }
            Action::ToggleZoom => {
                return Ok(
                    self.change_tab(target, |layout, tab| layout.toggle_zoom_pane(tab, target))
                );
            }
            Action::ZoomPaneGroup => {
                // tmux zooms one pane only.
                if self
                    .tab_showing(target)
                    .is_some_and(|t| self.is_tmux_tab(t))
                {
                    return Ok(false);
                }
                return Ok(
                    self.change_tab(target, |layout, tab| layout.zoom_pane_group(tab, target))
                );
            }
            Action::NextTab | Action::PreviousTab => {
                let forward = action == Action::NextTab;
                return Ok(self.change_layout(window, |layout| {
                    layout.cycle_tab(forward);
                    layout.tabs().len() > 1
                }));
            }
            Action::SelectTab(n) => {
                return Ok(self.change_layout(window, |layout| layout.select_tab_number(n)));
            }
            Action::MoveTab(delta) => {
                return Ok(self.change_layout(window, |layout| {
                    layout.move_tab(isize::from(delta));
                    layout.tabs().len() > 1
                }));
            }
            Action::MoveTabToFirst | Action::MoveTabToLast => {
                let to_first = action == Action::MoveTabToFirst;
                return Ok(self.change_layout(window, |layout| {
                    let Some(place) = layout.place_showing(target) else {
                        return false;
                    };
                    let len = layout.spaces()[place.space].tabs().len();
                    let dest = if to_first { 0 } else { len.saturating_sub(1) };
                    if len < 2 || place.tab == dest {
                        return false;
                    }
                    layout.reorder_tab(place, dest).is_some()
                }));
            }
            Action::NewSpace => return Ok(self.new_space(target, spawn, None)?.is_some()),
            Action::ToggleSidebar => {
                let shown = self.sidebar_on(window);
                if let Some(w) = self.window_mut(window) {
                    w.sidebar = Some(!shown);
                }
                self.push(WorkspaceEvent::LayoutChanged(window));
            }
            Action::ToggleAgentsSort => {
                let sort = match self.agents_sort(window) {
                    AgentsSort::Spaces => AgentsSort::Priority,
                    AgentsSort::Priority => AgentsSort::Spaces,
                };
                let setting = self.config.sidebar.agents_sort;
                if let Some(w) = self.window_mut(window) {
                    w.agents_sort = (sort != setting).then_some(sort);
                }
                self.agent_panes.config_changed();
                self.mark_checkpoint_dirty();
            }
            Action::NavigateSidebar => return Ok(self.navigate_sidebar(target)),
            Action::RenameSpace => {
                let space = self.window(window).and_then(|w| {
                    let at = w.layout.place_showing(target)?;
                    Some(w.layout.spaces()[at.space].id())
                });
                let Some(space) = space else {
                    return Ok(false);
                };
                self.push(WorkspaceEvent::Ui {
                    window,
                    ui: AppUi::RenameSpace(space),
                });
            }
            Action::NextSpace | Action::PreviousSpace => {
                let forward = action == Action::NextSpace;
                return Ok(self.change_layout(window, |layout| {
                    layout.cycle_space(forward);
                    layout.listed_spaces().len() > 1
                }));
            }
            Action::NextMachine | Action::PreviousMachine => {
                return self.cycle_machine(window, action == Action::NextMachine);
            }
            Action::SelectSpace(n) => {
                return Ok(self.change_layout(window, |layout| layout.select_space_number(n)));
            }
            Action::MoveSpace(delta) => {
                let shown = self.window(window).map(|w| w.layout.active_space().id());
                return Ok(shown.is_some_and(|space| self.move_space_by(space, delta.into())));
            }
            Action::MoveTabToSpace(n) => {
                let tab = self
                    .window(window)
                    .and_then(|w| w.layout.tab(w.layout.place_showing(target)?))
                    .map(Tab::id);
                let space = self.window(window).and_then(|w| {
                    let index = usize::from(n).checked_sub(1)?;
                    let space = *w.layout.listed_spaces().get(index)?;
                    w.layout.spaces().get(space).map(Space::id)
                });
                let (Some(tab), Some(space)) = (tab, space) else {
                    return Ok(false);
                };
                return Ok(self.move_tab_to_space(tab, space));
            }
            Action::Copy => {
                let Some(text) = session.selected_text().filter(|t| !t.is_empty()) else {
                    return Ok(false);
                };
                self.push(WorkspaceEvent::CopyToClipboard {
                    text,
                    target: ClipboardTarget::Standard,
                });
            }
            Action::CopyLastCommand => {
                let Some(text) = session.last_command_text()?.filter(|t| !t.is_empty()) else {
                    return Ok(false);
                };
                self.push(WorkspaceEvent::CopyToClipboard {
                    text,
                    target: ClipboardTarget::Standard,
                });
            }
            Action::Paste | Action::PasteSelection => {
                let target_clipboard = if action == Action::Paste {
                    ClipboardTarget::Standard
                } else {
                    ClipboardTarget::Primary
                };
                self.push(WorkspaceEvent::PasteRequested {
                    pane: target,
                    target: target_clipboard,
                });
            }
            Action::PasteEscaped => {
                self.push(WorkspaceEvent::PasteEscapedRequested { pane: target })
            }
            // Also without a folder: the frontend shows why at the cursor.
            Action::InsertPath => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::InsertPath(target),
            }),
            Action::SelectAll => session.select_all()?,
            Action::ToggleTimestamps => {
                let on = !session.timestamps();
                if let Some(pane) = self.panes.get_mut(&target) {
                    pane.timestamps = Some(on);
                }
                self.refresh_timestamps(target);
            }
            Action::CopyMode => {
                self.acknowledge_result(target);
                let Some(session) = self.session(target) else {
                    return Ok(false);
                };
                if session.copy_mode() {
                    session.exit_copy_mode();
                } else if !session.enter_copy_mode() {
                    return Ok(false);
                }
            }
            Action::OpenLink => {
                if !session.open_link(None) {
                    return Ok(false);
                }
            }
            Action::SelectLastOutput => {
                if !session.select_command_output(None)? {
                    return Ok(false);
                }
            }
            Action::Find => self.push(WorkspaceEvent::ShowFind { pane: target }),
            Action::ToggleComposer => self.push(WorkspaceEvent::ToggleComposer { pane: target }),
            Action::FindNext | Action::FindPrevious => {
                if !session.search_active() {
                    return Ok(false);
                }
                // "Next" walks from the newest output into history, like a find bar that
                // starts at the prompt. The session reports the new selection.
                session.search_next(action == Action::FindNext)?;
            }
            Action::ScrollLineUp
            | Action::ScrollLineDown
            | Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::ScrollToTop
            | Action::ScrollToBottom
            | Action::ScrollToPrompt(_) => self.scroll_action(action, target),
            Action::ClearScrollback => session.clear_scrollback(),
            Action::ResetTerminal => session.reset(),
            Action::IncreaseFontSize | Action::DecreaseFontSize | Action::ResetFontSize => {
                let default = self.config.font.size;
                let base = self.window(window).map_or(default, |w| w.font_size);
                let Some(pane) = self.panes.get_mut(&target) else {
                    return Ok(false);
                };
                let current = pane.font_size.unwrap_or(base);
                let points = match action {
                    Action::IncreaseFontSize => current + 1.0,
                    Action::DecreaseFontSize => current - 1.0,
                    _ => default,
                }
                .clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1);
                if points == current {
                    return Ok(false);
                }
                pane.font_size = if action == Action::ResetFontSize && base == default {
                    None
                } else {
                    Some(points)
                };
                self.push(WorkspaceEvent::PaneAppearanceChanged { pane: target });
                self.mark_checkpoint_dirty();
            }
            Action::ToggleFullscreen => self.push(WorkspaceEvent::ToggleFullscreen(window)),
            Action::OpenConfig => {
                let Some(file) = self.config_file.clone() else {
                    return Ok(false);
                };
                if let Err(err) = file.create_if_missing() {
                    self.push(WorkspaceEvent::ConfigFailed(err.diagnostic()));
                    return Ok(false);
                }
                let path = file.path().to_owned();
                if !self.open_in_editor(target, &path) {
                    self.push(WorkspaceEvent::OpenConfig(path));
                }
            }
            Action::ReloadConfig => {
                if !self.reload_config() {
                    return Ok(false);
                }
            }
            Action::Preferences => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::Preferences,
            }),
            Action::ShowShortcuts => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::Shortcuts,
            }),
            Action::ShowShortcutsOverlay => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::ShortcutsOverlay,
            }),
            Action::CommandPalette => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::CommandPalette,
            }),
            Action::FindGlobally => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::FindGlobally,
            }),
            Action::ShowActivity => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::Activity,
            }),
            Action::ToggleHotkeyWindow => self.push(WorkspaceEvent::Ui {
                window,
                ui: AppUi::ToggleHotkeyWindow,
            }),
            Action::ImportSettings => {
                if !import_available() {
                    return Ok(false);
                }
                self.push(WorkspaceEvent::Ui {
                    window,
                    ui: AppUi::ImportSettings,
                });
            }
            Action::BroadcastToggle
            | Action::BroadcastAll
            | Action::BroadcastWindow
            | Action::BroadcastOtherTabs
            | Action::BroadcastPinned
            | Action::BroadcastTab
            | Action::BroadcastPane
            | Action::BroadcastSource
            | Action::BroadcastOff => return Ok(self.perform_broadcast(action, target)),
            Action::Unbind => return Ok(false),
        }
        Ok(true)
    }

    // ---- events -------------------------------------------------------------------

    /// Drain everything that happened since the last call: session events from every pane
    /// (exited panes are closed when `close_on_exit` is set, unless the program ended right
    /// after it started: then the pane stays), config reloads, and the workspace's own events.
    /// A link that the user opened opens here, unless the platform opens it. Call it on every
    /// notification.
    pub fn poll_events(&mut self) -> Vec<WorkspaceEvent> {
        self.notify_pending.store(false, Ordering::Release);
        // A session that was left looks like one whose program ended.
        if self.left_shared_sessions() {
            return std::mem::take(&mut self.events);
        }
        self.reap_expired_undo();
        let reloaded = self.reloaded.lock().take();
        if let Some(result) = reloaded {
            self.apply_config(result);
        }
        self.take_command_check();
        self.take_insert_path_ready();
        self.take_sent_files();
        self.close_unused_machine_ports();
        self.take_installed_build();
        self.take_space_names();
        self.take_project_icons();
        self.check_machine_links();
        self.take_tab_moves();
        self.show_new_sessions();
        self.sync_shared();
        let mut exited = Vec::new();
        let mut links = Vec::new();
        let mut moved = Vec::new();
        let mut badges = Vec::new();
        let mut regroup = HashSet::new();
        let mut cwd_changed = false;
        let mut command_activity = false;
        let mut in_view = self.keyboard_focus(&self.all_windows());
        if self.focus_history_paused() {
            // The user only passes the other panes.
            in_view.retain(|&pane| self.navigation_started_in(pane));
        }
        let mut title_changed = Vec::new();
        for (&pane, state) in &mut self.panes {
            for event in state.session.poll_events() {
                if let Event::SearchUpdated(status) = event {
                    self.events
                        .push(WorkspaceEvent::SearchUpdated { pane, status });
                    continue;
                }
                if link_opening::opened_link(&event).is_some() {
                    links.push((pane, event));
                    continue;
                }
                match &event {
                    Event::StatusChanged(status) => {
                        let done = status.records.iter().any(|r| r.state == ProgramState::Done);
                        state.done_in_focus =
                            done && (state.done_in_focus || in_view.contains(&pane));
                        let group = if state.done_in_focus {
                            status.group_without_done()
                        } else {
                            status.group()
                        };
                        if std::mem::replace(&mut state.attention, group) != group
                            && self.config.window.tab_order == TabOrder::Attention
                        {
                            regroup.insert(pane);
                        }
                    }
                    Event::ChildExited(status) => exited.push((pane, *status)),
                    // Where the pane is or what runs in it may have changed.
                    Event::Semantic(_) => {
                        if self.prompt_panes.insert(pane) {
                            self.agent_watcher_dirty = true;
                        }
                        moved.push(pane);
                        command_activity = true;
                    }
                    Event::CwdChanged(cwd) => {
                        if cwd.is_local() && state.cwd.as_deref() != Some(cwd.path.as_path()) {
                            state.cwd = Some(cwd.path.clone());
                            cwd_changed = true;
                        }
                        moved.push(pane);
                    }
                    Event::TitleChanged(_) => {
                        moved.push(pane);
                        command_activity = true;
                        title_changed.push(pane);
                    }
                    Event::RemoteHostChanged(_) | Event::ITerm2 { .. } => moved.push(pane),
                    Event::BadgeFormat(format) => {
                        badges.push((pane, (!format.is_empty()).then(|| format.clone())));
                    }
                    _ => {}
                }
                self.events.push(WorkspaceEvent::Pane { pane, event });
            }
        }
        let time = self.agents_batch_time();
        title_changed.dedup();
        if title_changed
            .iter()
            .any(|&pane| self.shared_reported_title_changed(pane))
        {
            self.shared_layout_changed();
        }
        if cwd_changed || (command_activity && self.config.restore.commands) {
            self.checkpoint_dirty = true;
        }
        moved.dedup();
        for &pane in &moved {
            self.update_auto_profile(pane);
        }
        for (pane, badge) in badges {
            self.set_pane_badge(pane, badge);
        }
        // What badges show (host, directory, title, job, variables) may have changed.
        for pane in moved {
            self.refresh_badge(pane);
        }
        for (pane, event) in links {
            self.open_link_of(pane, event);
        }
        for (pane, status) in exited {
            if !self.ended_in_move(pane, status) {
                self.program_ended(pane, status);
            }
        }
        self.poll_tmux();
        let mut windows: Vec<WindowId> = Vec::new();
        for window in regroup.into_iter().filter_map(|pane| self.window_of(pane)) {
            if self.shares(window) {
                windows.extend(self.all_windows().into_iter().filter(|&w| self.shares(w)));
            } else {
                windows.push(window);
            }
        }
        windows.sort_unstable();
        windows.dedup();
        for window in windows {
            self.refresh_tab_order(window);
        }
        self.update_agent_panes(time);
        self.navigation_rows_check();
        if self.events.iter().any(activity::changes_list) {
            self.activity_revision += 1;
        }
        if self.events.iter().any(Self::changes_spaces) {
            self.spaces_revision += 1;
        }
        if std::mem::take(&mut self.checkpoint_dirty) {
            self.schedule_checkpoint();
        }
        std::mem::take(&mut self.events)
    }

    // ---- internals ----------------------------------------------------------------

    fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    fn window_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    fn window_of_tab(&self, tab: TabId) -> Option<WindowId> {
        self.windows_by_use()
            .find(|w| w.layout.tab_index(tab).is_some())
            .map(|w| w.id)
    }

    fn find_tab(&self, tab: TabId) -> Option<&Tab> {
        self.windows_by_use()
            .flat_map(|w| w.layout.all_tabs())
            .find(|t| t.id() == tab)
    }

    /// The directory and raw title of `pane`, as [`Workspace::tab_title`] reads them.
    fn pane_title_inputs(&self, pane: PaneId) -> (Option<PathBuf>, String) {
        let command_title = self.pane_command_title(pane);
        let raw_title = self
            .session(pane)
            .map(Session::title)
            .filter(|title| !title.is_empty())
            .or_else(|| command_title.clone())
            .unwrap_or_default();
        let cwd = self
            .session(pane)
            .and_then(Session::cwd)
            .map(|c| c.path)
            .or_else(|| {
                command_title
                    .is_some()
                    .then(|| self.panes.get(&pane).and_then(|p| p.cwd.clone()))
                    .flatten()
            });
        (cwd, raw_title)
    }

    fn tab_title(&self, tab: &Tab) -> String {
        if let Some(custom) = &tab.title {
            return custom.clone();
        }
        let (cwd, raw_title) = self.pane_title_inputs(tab.focused());
        format_tab_title(cwd.as_deref(), cached_home_dir(), &raw_title)
    }

    /// The title of `pane` as that of a tab, for a list that has each pane of a split tab:
    /// the title that the tab has while the pane has its focus. After a name that the user
    /// gave to the tab comes the title of the program, so that the panes differ.
    pub fn pane_tab_title(&self, pane: PaneId) -> Option<String> {
        let window = self.window(self.window_of(pane)?)?;
        let tab = window
            .layout
            .all_tabs()
            .find(|tab| tab.panes().contains(&pane))?;
        if let Some(name) = &tab.title {
            let (_, title, _) = self.agent_tab_parts(tab, pane, false);
            return Some(match title {
                Some(title) => format!("{name}: {title}"),
                None => name.clone(),
            });
        }
        let (cwd, raw_title) = self.pane_title_inputs(pane);
        Some(format_tab_title(
            cwd.as_deref(),
            cached_home_dir(),
            &raw_title,
        ))
    }

    /// The tab name and the separate program title of `pane` for a row of the agents list,
    /// plus the tab's display title when `need_tab_title` is true (reusing `pane`'s title
    /// inputs when `pane` is the tab's focused pane).
    ///
    /// With a user-set tab title, the first part is that title, and the second part is the
    /// OSC title of `pane` when it adds something beyond the directory and the tab title.
    /// Without a user-set tab title, the directory basename is first and the program title
    /// of `pane` is second ([`split_tab_title`]). Without a directory there is no tab name,
    /// only the program title.
    pub(super) fn agent_tab_parts(
        &self,
        tab: &Tab,
        pane: PaneId,
        need_tab_title: bool,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let home = cached_home_dir();
        if let Some(custom) = &tab.title {
            let raw_title = self.session(pane).map(Session::title).unwrap_or_default();
            let cwd = self.session(pane).and_then(Session::cwd).map(|c| c.path);
            let agent_title = match split_tab_title(cwd.as_deref(), home, &raw_title) {
                (_, Some(title)) => Some(title),
                (title, None) if cwd.is_none() && !raw_title.trim().is_empty() => Some(title),
                _ => None,
            }
            .filter(|title| title != custom);
            let ttitle = need_tab_title.then(|| custom.clone());
            return (Some(custom.clone()), agent_title, ttitle);
        }
        let (cwd, raw_title) = self.pane_title_inputs(pane);
        let ttitle = need_tab_title.then(|| {
            if pane == tab.focused() {
                format_tab_title(cwd.as_deref(), home, &raw_title)
            } else {
                let (fcwd, ftitle) = self.pane_title_inputs(tab.focused());
                format_tab_title(fcwd.as_deref(), home, &ftitle)
            }
        });
        let (tab_name, agent_title) = split_tab_title(cwd.as_deref(), home, &raw_title);
        if cwd.is_none() && !raw_title.trim().is_empty() {
            return (None, Some(tab_name), ttitle);
        }
        (Some(tab_name), agent_title, ttitle)
    }

    fn with_session(&self, pane: PaneId, f: impl FnOnce(&Session)) {
        if let Some(session) = self.session(pane) {
            f(session);
        }
    }

    pub(super) fn mark_checkpoint_dirty(&mut self) {
        if !self.checkpoint.has_dir() || !self.config.restore.enabled {
            return;
        }
        self.checkpoint_dirty = true;
        if !self.notify_pending.swap(true, Ordering::AcqRel) {
            (self.notifier)(Notify::Workspace);
        }
    }

    fn push(&mut self, event: WorkspaceEvent) {
        let checkpoint = matches!(
            &event,
            WorkspaceEvent::WindowOpened(_)
                | WorkspaceEvent::WindowClosed(_)
                | WorkspaceEvent::LayoutChanged(_)
                | WorkspaceEvent::FontSizeChanged { .. }
        );
        match event {
            WorkspaceEvent::WindowClosed(window) => self.navigation_window_closed(window),
            WorkspaceEvent::LayoutChanged(window) => self.navigation_focus_check(window),
            _ => {}
        }
        self.events.push(event);
        if checkpoint && self.checkpoint.has_dir() && self.config.restore.enabled {
            self.checkpoint_dirty = true;
        }
        if !self.notify_pending.swap(true, Ordering::AcqRel) {
            (self.notifier)(Notify::Workspace);
        }
    }

    fn order_tabs(&mut self, window: WindowId) -> bool {
        let Some(w) = self.windows.iter_mut().find(|w| w.id == window) else {
            return false;
        };
        if w.tab_dragging {
            return false;
        }
        match self.config.window.tab_order {
            TabOrder::Manual => w.layout.order_tabs(|_| AttentionGroup::Other),
            TabOrder::Attention => w
                .layout
                .order_tabs(|id| self.panes.get(&id).map(|p| p.attention).unwrap_or_default()),
        }
    }

    fn refresh_tab_order(&mut self, window: WindowId) {
        if self.order_tabs(window) {
            self.push(WorkspaceEvent::LayoutChanged(window));
        }
    }

    fn layout_changed(&mut self, window: WindowId) {
        self.remember_machine_space(window);
        // Splitting, moving or closing panes can change a tab's group too.
        if self.config.window.tab_order == TabOrder::Attention {
            self.order_tabs(window);
        }
        self.push(WorkspaceEvent::LayoutChanged(window));
        self.share_layout(window);
    }

    /// Mutate a window's layout. When `f` reports a change, focus moves between sessions
    /// as needed and a `LayoutChanged` event is queued.
    fn change_layout(
        &mut self,
        window: WindowId,
        f: impl FnOnce(&mut WindowLayout) -> bool,
    ) -> bool {
        let before = self.keyboard_focus(&[window]);
        let Some(w) = self.window_mut(window) else {
            return false;
        };
        if !f(&mut w.layout) {
            return false;
        }
        w.prune_broadcast();
        self.sync_broadcast(window);
        self.sync_focus(&before, &[window]);
        self.layout_changed(window);
        true
    }

    /// The panes with keyboard focus among `windows`: each focused window's focused pane.
    fn keyboard_focus(&self, windows: &[WindowId]) -> Vec<PaneId> {
        windows
            .iter()
            .filter(|&&w| self.window(w).is_some_and(|w| w.focused))
            .filter_map(|&w| self.focused_pane(w))
            .collect()
    }

    /// Tell sessions that gained or lost keyboard focus since `before`. A pane that gained
    /// it came into view: its desktop notifications go, and it goes into the focus history.
    fn sync_focus(&mut self, before: &[PaneId], windows: &[WindowId]) {
        let after = self.keyboard_focus(windows);
        if self
            .pending_sequence
            .is_some_and(|pending| before.contains(&pending.pane) && !after.contains(&pending.pane))
        {
            self.end_key_sequence();
        }
        let still = self.keyboard_focus(&self.all_windows());
        for pane in before.iter().filter(|p| !still.contains(p)) {
            self.with_session(*pane, |s| s.focus(false));
            if self.done_in_focus(*pane) {
                self.see_result(*pane);
            }
        }
        for pane in after.iter().filter(|p| !before.contains(p)) {
            self.with_session(*pane, |s| s.focus(true));
            self.select_tmux_pane(*pane);
            self.withdraw_notifications(*pane);
            self.record_focus(*pane);
            self.see_result(*pane);
        }
    }

    /// `pane` came into view or closed: ask the frontend to remove its desktop
    /// notifications.
    fn withdraw_notifications(&mut self, pane: PaneId) {
        if let Some(ids) = self.notifications.remove(&pane) {
            self.push(WorkspaceEvent::WithdrawNotifications(ids));
        }
    }

    /// Mutate the layout of `pane`'s window, given the place of the tab `pane` is seen in
    /// (the tab on screen for the pinned pane).
    fn change_tab(
        &mut self,
        pane: PaneId,
        f: impl FnOnce(&mut WindowLayout, TabPlace) -> bool,
    ) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        self.change_layout(window, |layout| {
            layout.place_showing(pane).is_some_and(|tab| f(layout, tab))
        })
    }

    /// A new pane on `machine` (`None`: where `spawn` says, else this computer). An error,
    /// with [`WorkspaceEvent::MachineUnreachable`], when the machine does not answer: a shell
    /// of this computer in its place would look like one of the machine.
    fn spawn_pane(
        &mut self,
        machine: Option<String>,
        window: WindowId,
        size: GridSize,
        cwd_from: Option<PaneId>,
        spawn: &SpawnOptions,
    ) -> Result<PaneId> {
        let Some(host) = machine else {
            return self.spawn_pane_with(window, size, cwd_from, spawn, PaneStart::Fresh);
        };
        if !self.machine_is_ready(&host) {
            return Err(self.machine_unreachable(window, &host));
        }
        let remote = SpawnOptions {
            host: Some(host),
            ..spawn.clone()
        };
        self.spawn_pane_with(window, size, cwd_from, &remote, PaneStart::Fresh)
    }

    /// [`Workspace::spawn_pane`] with a say in how the terminal starts (restoring).
    fn spawn_pane_with(
        &mut self,
        window: WindowId,
        size: GridSize,
        cwd_from: Option<PaneId>,
        spawn: &SpawnOptions,
        start: PaneStart<'_>,
    ) -> Result<PaneId> {
        self.spawn_pane_inner(window, size, cwd_from, spawn, start, None)
    }

    fn spawn_pane_inner(
        &mut self,
        window: WindowId,
        size: GridSize,
        cwd_from: Option<PaneId>,
        spawn: &SpawnOptions,
        start: PaneStart<'_>,
        reported_title: Option<&str>,
    ) -> Result<PaneId> {
        let pane = match start {
            // `PYTTY_PANE` in the program's environment stays true.
            PaneStart::Attach(_, pane) | PaneStart::AttachTyttyy(pane, _)
                if pane.get() != 0 && !self.panes.contains_key(&pane) =>
            {
                pane
            }
            _ => PaneId::new(),
        };
        let profile = spawn.profile.as_deref();
        let mut config = self.config.session_config(profile, self.appearance, size);
        let is_remote_tyttyy = spawn.host.as_deref().is_some_and(|h| h != "local");
        // New tabs and splits start where the current pane is, except when spawning on a
        // different remote `tyttyy` host (where the local path would not exist).
        let same_host_cwd = cwd_from.and_then(|p| {
            let sess = self.session(p)?;
            let from = sess.tyttyy_running_identity().map(|(host, _)| host);
            let from = from.as_deref().unwrap_or("local");
            if spawn.host.as_deref().unwrap_or("local") != from {
                return None;
            }
            if from != "local" {
                // The shell there reports it; the files and processes of this computer do not
                // tell anything about it. A program does not start in a directory that is gone,
                // but `shell_integration::prepare_remote` lets a shell do so.
                let keeps_cwd = self.config.shell_integration.enabled
                    && keeps_remote_cwd(self.platform, spawn, &config.command);
                return sess.cwd().filter(|_| keeps_cwd).map(|cwd| cwd.path);
            }
            sess.working_directory()
        });
        if is_remote_tyttyy && self.platform == Platform::Windows {
            // The shell and the directory of the config are for this machine: the server has
            // neither PowerShell nor `C:\`. An empty command is the login shell there.
            config.command.clear();
            config.cwd = spawn.cwd.clone().or(same_host_cwd);
        } else if let Some(cwd) = spawn.cwd.clone().or(same_host_cwd) {
            config.cwd = Some(cwd);
        }
        if let Some(command) = &spawn.command {
            config.command.clone_from(command);
        }
        if !spawn.env_remove.is_empty() {
            config.env_remove.extend(spawn.env_remove.iter().cloned());
        }
        if !spawn.env.is_empty() {
            config.env.extend(spawn.env.iter().cloned());
        }
        if !is_remote_tyttyy {
            // Lets `pytty` (the CLI) run in a pane act on that pane. Always applied last so
            // restored/custom environments can never clobber the live pane id or socket.
            config
                .env
                .push(("PYTTY_PANE".to_owned(), pane.get().to_string()));
            config.env.extend(self.session_env.iter().cloned());
        }
        let notifier = self.notifier.clone();
        let wakeup: crate::session::Wakeup = Arc::new(move || notifier(Notify::Pane(pane)));
        let attach = matches!(start, PaneStart::Attach(..));
        if attach {
            config.daemon = self.process_daemon();
            config.daemon_tag = pane.get();
        } else if let Some(host) = &spawn.host {
            // A pane that shows a known session of a remote host fills when the host answers.
            let later = matches!(start, PaneStart::AttachLater);
            config.tyttyy = Some(if is_remote_tyttyy && spawn.session.is_some() && later {
                self.remote_connection(host)?
            } else {
                self.tyttyy_connection(host)?
            });
            config.tyttyy_session = spawn.session.clone();
            config.tyttyy_viewer = spawn.viewer;
            if host == "local" {
                config.daemon_tag = pane.get();
            }
            config.predictive_echo_ms = self
                .config
                .hosts
                .iter()
                .find(|h| h.name == *host)
                .map_or(50, |h| h.predictive_echo_ms);
        } else {
            #[cfg(unix)]
            if let Some(conn) = self.local_tyttyy_connection() {
                config.tyttyy = Some(conn);
                config.daemon_tag = pane.get();
            } else {
                config.daemon = self.process_daemon();
                config.daemon_tag = pane.get();
            }
            #[cfg(not(unix))]
            {
                config.daemon = self.process_daemon();
                config.daemon_tag = pane.get();
            }
        }
        if let Some(title) = reported_title {
            config.reported_title = Some(title.to_owned());
        }
        let session = match self.start_session(config.clone(), wakeup.clone(), start) {
            // A command of the config that cannot start: the login shell instead, and the
            // reason in the config problem banner.
            Err(Error::Spawn(err))
                if !attach && spawn.command.is_none() && !config.command.is_empty() =>
            {
                self.command_failed(profile, &config.command[0], &err);
                config.command.clear();
                self.start_session(config.clone(), wakeup, start)?
            }
            result => result?,
        };
        // Without keyboard focus until the layout gives it (sync_focus): a pane split off in
        // a window that is not key draws the hollow cursor.
        session.focus(false);
        session.set_diagnostics_pane(pane);
        let session = Arc::new(session);
        // How the program started, unless attaching to an existing session.
        let origin =
            (!attach && spawn.session.is_none()).then(|| ended::Start::new(spawn, &config));
        let cwd = config
            .cwd
            .clone()
            .or_else(|| session.cwd().filter(Cwd::is_local).map(|c| c.path));
        let launch_command = spawn
            .command
            .as_ref()
            .filter(|cmd| !cmd.is_empty())
            .cloned();
        self.panes.insert(
            pane,
            Pane {
                attention: AttentionGroup::Other,
                done_in_focus: false,
                session,
                window,
                profile: spawn.profile.clone(),
                cwd,
                badge: None,
                timestamps: None,
                font_size: None,
                tmux: None,
                start: origin,
                launch_command,
                launch_env: spawn.env.clone(),
                launch_env_remove: spawn.env_remove.clone(),
                restored_foreground: None,
                restore_override: None,
                adopted: false,
            },
        );
        self.agent_watcher_dirty = true;
        self.refresh_badge(pane);
        self.refresh_background(pane);
        Ok(pane)
    }

    /// Start a session of `config` with automatic shell integration, as `start` says.
    fn start_session(
        &self,
        mut config: crate::session::SessionConfig,
        wakeup: crate::session::Wakeup,
        start: PaneStart<'_>,
    ) -> Result<Session> {
        if integrates_shell(
            self.platform,
            config.tyttyy.as_ref().map(|conn| conn.host()),
        ) {
            self.config.prepare_shell_integration(&mut config);
            return Self::start_prepared(config, wakeup, start);
        }
        let plain = config.clone();
        if !self.config.prepare_remote_shell_integration(&mut config) {
            return Self::start_prepared(config, wakeup, start);
        }
        Self::start_remote(config, plain, wakeup, start)
    }

    /// Start `prepared` on another machine. A machine with Windows has no `/bin/sh` for
    /// `shell_integration::prepare_remote`: when the machine answers that this does not start,
    /// `plain` starts there, without the integration. Not after another error: the session can
    /// be there then.
    fn start_remote(
        prepared: crate::session::SessionConfig,
        mut plain: crate::session::SessionConfig,
        wakeup: crate::session::Wakeup,
        start: PaneStart<'_>,
    ) -> Result<Session> {
        match Self::start_prepared(prepared, wakeup.clone(), start) {
            Err(Error::Spawn(err)) if pytty_pty::tyttyy::NotStarted::is_in(&err) => {
                log::info!("no shell integration on the other machine: {err}");
                // It can be gone, and only the script goes on without it.
                plain.cwd = None;
                Self::start_prepared(plain, wakeup, start)
            }
            result => result,
        }
    }

    fn start_prepared(
        config: crate::session::SessionConfig,
        wakeup: crate::session::Wakeup,
        start: PaneStart<'_>,
    ) -> Result<Session> {
        match start {
            PaneStart::Fresh | PaneStart::AttachLater | PaneStart::AttachTyttyy(_, None) => {
                Session::spawn(config, wakeup)
            }
            PaneStart::Below(contents) | PaneStart::AttachTyttyy(_, Some(contents)) => {
                Session::spawn_restored(config, wakeup, contents)
            }
            PaneStart::Attach(id, _) => Session::attach(config, wakeup, id),
        }
    }

    /// Hang up a pane's session and forget it (render threads may still hold a handle).
    fn drop_pane(&mut self, pane: PaneId) {
        self.note_closed(pane);
        self.auto_profiles.forget(pane);
        self.prompt_panes.remove(&pane);
        self.composer.remove(&pane);
        self.withdraw_notifications(pane);
        self.forget_focus(pane);
        for w in &mut self.windows {
            w.sizes.remove(&pane);
        }
        self.agent_watcher_dirty = true;
        crate::diagnostics::forget_pane(pane);
        if let Some(p) = self.panes.remove(&pane) {
            p.session.close();
        }
    }

    /// Snapshot runtime diagnostics: process memory/CPU, slow operations, recent stalls,
    /// and per-pane scrollback, wakeup, and renderer stats. When `reset` is true, counters
    /// and the in-memory stall buffer are cleared after taking the snapshot.
    pub fn diagnostics(&self, reset: bool) -> crate::diagnostics::DiagnosticsSnapshot {
        let (uptime_ms, process, active_ui_phase, ops, recent_stalls, log_path) =
            crate::diagnostics::global_snapshot();
        let tab_count = {
            let windows = self.listed_windows(None).into_iter();
            windows.map(|w| w.layout.tab_count()).sum()
        };
        let mut panes: Vec<crate::diagnostics::PaneDiagnostics> = self
            .panes
            .iter()
            .map(|(&pane_id, state)| {
                let stats = state.session.diagnostics_stats();
                let render = crate::diagnostics::pane_render_metrics(pane_id).unwrap_or_default();
                let avg_frame_ms = if render.frames > 0 {
                    (render.total_frame_us as f64 / render.frames as f64) / 1000.0
                } else {
                    0.0
                };
                let avg_gpu_ms = if render.frames > 0 {
                    (render.total_gpu_us as f64 / render.frames as f64) / 1000.0
                } else {
                    0.0
                };
                let last_frame_ago_ms = (render.frames > 0)
                    .then(|| uptime_ms.saturating_sub(render.last_frame_uptime_ms));
                crate::diagnostics::PaneDiagnostics {
                    id: pane_id.get(),
                    title: self.pane_title(pane_id),
                    cols: stats.cols,
                    rows: stats.rows,
                    alt_screen: stats.vt.alt_screen,
                    timestamps: stats.timestamps,
                    scrollback_rows: stats.vt.scrollback_rows,
                    total_rows: stats.vt.total_rows,
                    line_times_runs: stats.vt.line_times_runs,
                    prompt_marks: stats.vt.prompt_marks,
                    trigger_highlights: stats.vt.trigger_highlights,
                    output_bytes: stats.output_bytes,
                    output_chunks: stats.output_chunks,
                    wakeups: stats.wakeups,
                    last_resize_ms: stats.last_resize_us as f64 / 1000.0,
                    max_resize_ms: stats.max_resize_us as f64 / 1000.0,
                    frames: render.frames,
                    avg_frame_ms,
                    max_frame_ms: render.max_frame_us as f64 / 1000.0,
                    avg_gpu_ms,
                    max_gpu_ms: render.max_gpu_us as f64 / 1000.0,
                    dmabuf: render.dmabuf,
                    gpu_bytes: render.gpu_bytes,
                    last_frame_ago_ms,
                }
            })
            .collect();
        panes.sort_by_key(|p| p.id);
        let snapshot = crate::diagnostics::DiagnosticsSnapshot {
            uptime_ms,
            process,
            window_count: self.windows.len(),
            tab_count,
            pane_count: self.panes.len(),
            active_ui_phase,
            ops,
            recent_stalls,
            panes,
            log_path,
        };
        if reset {
            crate::diagnostics::reset();
        }
        snapshot
    }

    fn apply_theme(&mut self) {
        for (&pane, state) in &self.panes {
            let theme = self
                .config
                .theme(self.appearance, self.pane_profile(pane))
                .0;
            // Only fails on engine allocation errors; the old colours stay then.
            let _ = state.session.set_theme(theme);
        }
    }

    /// What a pane reports about where it is, for profile rules.
    fn pane_context(&self, pane: PaneId) -> Option<PaneContext> {
        let session = self.session(pane)?;
        let cwd = session.cwd();
        // OSC 1337 RemoteHost names the user too; an OSC 7 host is the fallback.
        let remote = session.remote_host();
        let command = self
            .config
            .auto_profile_uses_command()
            .then(|| session.foreground_process().map(|p| p.name))
            .flatten();
        Some(
            PaneContext {
                host: remote
                    .as_ref()
                    .map(|r| r.host.clone())
                    .or_else(|| cwd.as_ref().and_then(|c| c.host.clone())),
                user: remote.and_then(|r| r.user),
                cwd: cwd.map(|c| c.path),
                command,
            }
            .with_local_defaults(),
        )
    }

    /// Re-evaluate the profile rules for a pane and apply a change.
    fn update_auto_profile(&mut self, pane: PaneId) {
        if !self.config.has_auto_profile_rules() && self.auto_profiles.profile(pane).is_none() {
            return;
        }
        let Some(ctx) = self.pane_context(pane) else {
            return;
        };
        if !self.auto_profiles.update(&self.config, pane, &ctx) {
            return;
        }
        let theme = self
            .config
            .theme(self.appearance, self.pane_profile(pane))
            .0;
        let triggers: Arc<[crate::config::Trigger]> =
            Arc::from(self.config.triggers_for(self.pane_profile(pane)));
        self.with_session(pane, |s| {
            let _ = s.set_theme(theme);
            // Profile-scoped triggers follow the profile.
            s.set_triggers(triggers);
        });
        self.refresh_badge(pane);
        self.refresh_background(pane);
        self.refresh_timestamps(pane);
        self.push(WorkspaceEvent::PaneAppearanceChanged { pane });
    }

    /// `hotkey.profile` changed from `old`: the panes of the hotkey window that use the old
    /// profile take the new one, so that a change in the settings shows at once. Their
    /// programs keep running; colours, font, timestamps and triggers follow (the refresh of
    /// `apply_config`).
    fn follow_hotkey_profile(&mut self, old: Option<&str>) {
        let new = self.config.hotkey.profile.clone();
        let Some(window) = self.hotkey_window.filter(|_| new.as_deref() != old) else {
            return;
        };
        let panes: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|(_, p)| p.window == window && p.profile.as_deref() == old)
            .map(|(&pane, _)| pane)
            .collect();
        for pane in panes {
            if let Some(state) = self.panes.get_mut(&pane) {
                state.profile.clone_from(&new);
            }
            self.push(WorkspaceEvent::PaneAppearanceChanged { pane });
        }
    }

    fn apply_config(&mut self, result: std::result::Result<Config, ConfigError>) {
        self.end_key_sequence();
        self.end_first_agent_cycle();
        match result {
            Ok(config) => {
                let old = std::mem::replace(&mut self.config, config);
                self.config_failure = None;
                let old_size = old.font.size;
                let bars_changed = old.window.pane_title_bars != self.config.window.pane_title_bars;
                let order_changed = old.window.tab_order != self.config.window.tab_order;
                self.hosts_changed(&old);
                if old.cluster != self.config.cluster {
                    self.cluster_changed();
                }
                if old.sidebar != self.config.sidebar {
                    self.agent_panes.config_changed();
                }
                let sidebar_show_changed = old.sidebar.show != self.config.sidebar.show;
                let sidebar_width_changed = old.sidebar.width != self.config.sidebar.width;
                if sidebar_show_changed {
                    for window in &mut self.windows {
                        window.sidebar = None;
                    }
                    self.mark_checkpoint_dirty();
                }
                if sidebar_width_changed {
                    for window in &mut self.windows {
                        window.sidebar_width = None;
                    }
                    self.mark_checkpoint_dirty();
                }
                if old.sidebar.agents_sort != self.config.sidebar.agents_sort {
                    // The last change wins over the choice of each window.
                    for window in &mut self.windows {
                        window.agents_sort = None;
                    }
                    self.mark_checkpoint_dirty();
                }
                for window in self.all_windows() {
                    if (order_changed && self.order_tabs(window))
                        || bars_changed
                        || sidebar_show_changed
                        || sidebar_width_changed
                    {
                        self.push(WorkspaceEvent::LayoutChanged(window));
                    }
                }
                self.follow_hotkey_profile(old.hotkey.profile.as_deref());
                self.bindings = self.config.keybindings(self.platform).0;
                self.profile_send_bindings = self.config.profile_send_bindings().0;
                self.clamp_undo_timeout();
                self.check_commands();
                let warnings = self.config_warnings();
                self.auto_profiles.retain_existing(&self.config);
                let panes: Vec<PaneId> = self.panes.keys().copied().collect();
                for pane in panes {
                    self.update_auto_profile(pane);
                }
                self.apply_theme();
                let link_rules = self.config.link_rules();
                let long_command = self.config.long_command_threshold();
                let only_unfocused = self.config.notifications.only_when_unfocused;
                let clipboard_read = self.config.clipboard.osc52_read;
                let clipboard_write = self.config.clipboard.osc52_write;
                let image_memory = self.config.image_memory();
                let downloads = self.config.images.downloads;
                let visual_bell = matches!(
                    self.config.notifications.bell,
                    crate::config::BellStyle::Visual | crate::config::BellStyle::Both
                );
                for pane in self.panes.keys() {
                    self.refresh_badge(*pane);
                    self.refresh_background(*pane);
                    self.refresh_timestamps(*pane);
                    self.refresh_prompt_marks(*pane);
                }
                for (&pane, state) in &self.panes {
                    let profile = self.pane_profile(pane);
                    state
                        .session
                        .set_triggers(Arc::from(self.config.triggers_for(profile)));
                    state.session.set_downloads(downloads);
                    state.session.set_visual_bell(visual_bell);
                    state
                        .session
                        .set_timestamp_repeat_mark(self.config.terminal.timestamp_repeat_mark);
                    state.session.set_clipboard_read(clipboard_read);
                    state.session.set_clipboard_write(clipboard_write);
                    // Only fails on engine allocation errors; the old budget stays then.
                    let _ = state.session.set_image_memory(image_memory);
                    state.session.set_link_rules(link_rules.clone());
                    state
                        .session
                        .set_command_notifications(long_command, only_unfocused);
                    state
                        .session
                        .set_agent_finished_notifications(self.config.notifications.agent_finished);
                }
                let new_size = self.config.font.size;
                if new_size != old_size {
                    for pane in self.panes.values_mut() {
                        pane.font_size = None;
                    }
                    let ids = self.all_windows();
                    for window in ids {
                        if let Some(w) = self.window_mut(window) {
                            w.font_size = new_size;
                        }
                        self.push(WorkspaceEvent::FontSizeChanged {
                            window,
                            points: new_size,
                        });
                    }
                }
                if !self.config.restore.enabled {
                    self.checkpoint_dirty = false;
                    self.checkpoint.cancel_and_wait();
                } else if old.restore.enabled != self.config.restore.enabled
                    || old.restore.processes != self.config.restore.processes
                    || old.restore.commands != self.config.restore.commands
                    || old.restore.skip_commands != self.config.restore.skip_commands
                {
                    self.mark_checkpoint_dirty();
                }
                self.push_config_warnings(warnings);
            }
            Err(err) => {
                let failure = err.diagnostic();
                self.config_failure = Some(failure.clone());
                let warnings = self.config_warnings();
                self.set_reported_warnings(&warnings);
                self.push(WorkspaceEvent::ConfigFailed(failure));
            }
        }
    }
}

/// Directory label for a tab: `~` for `home`, else the directory basename.
fn dir_name(cwd: &Path, home: Option<&Path>) -> String {
    if home.is_some_and(|h| cwd == h) {
        "~".to_owned()
    } else if let Some(name) = cwd.file_name().filter(|n| !n.is_empty()) {
        name.to_string_lossy().into_owned()
    } else {
        cwd.to_string_lossy().into_owned()
    }
}

/// Whether `title` only names `cwd` (basename, full path, `~/...`, or `user@host:<cwd>`).
fn is_cwd_title(title: &str, cwd: &Path, dir: &str, home: Option<&Path>) -> bool {
    let cwd_str = cwd.to_string_lossy();
    let tilde_path = home.and_then(|h| {
        let rel = cwd.strip_prefix(h).ok()?;
        Some(if rel.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", rel.to_string_lossy())
        })
    });
    let is_cwd = |s: &str| {
        let s = s.trim();
        s == dir || s == cwd_str.as_ref() || tilde_path.as_deref() == Some(s)
    };
    is_cwd(title)
        || title
            .split_once(':')
            .is_some_and(|(lhs, rhs)| lhs.contains('@') && is_cwd(rhs))
}

/// Default title of a tab without a user-set name: directory basename first, then the
/// program/command title (`pytty: a`, `pytty: agy`). When the terminal title already names
/// the directory (such as `~/Projects/pytty` or `user@host:~/Projects/pytty`), show only
/// the directory basename (`pytty`).
fn cached_home_dir() -> Option<&'static Path> {
    static HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    HOME.get_or_init(|| etcetera::home_dir().ok()).as_deref()
}

fn format_tab_title(cwd: Option<&Path>, home: Option<&Path>, raw_title: &str) -> String {
    let title = raw_title.trim();
    let Some(cwd) = cwd else {
        return if title.is_empty() {
            "pytty".to_owned()
        } else {
            title.to_owned()
        };
    };
    let dir = dir_name(cwd, home);
    if title.is_empty() || is_cwd_title(title, cwd, &dir, home) {
        return dir;
    }
    if title
        .strip_prefix(&dir)
        .is_some_and(|rest| rest.starts_with(':') || rest.starts_with(' '))
    {
        return title.to_owned();
    }
    format!("{dir}: {title}")
}

/// Splits a tab's default title into its directory basename (or title without `cwd`) and
/// the separate program title, when the program title adds something beyond the directory.
fn split_tab_title(
    cwd: Option<&Path>,
    home: Option<&Path>,
    raw_title: &str,
) -> (String, Option<String>) {
    let title = raw_title.trim();
    let Some(cwd) = cwd else {
        let name = if title.is_empty() { "pytty" } else { title };
        return (name.to_owned(), None);
    };
    let dir = dir_name(cwd, home);
    if title.is_empty() || is_cwd_title(title, cwd, &dir, home) {
        return (dir, None);
    }
    if let Some(rest) = title.strip_prefix(&dir).and_then(|r| r.strip_prefix(':')) {
        let rest = rest.trim();
        return (dir, (!rest.is_empty()).then(|| rest.to_owned()));
    }
    (dir, Some(title.to_owned()))
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // Hang up every child and stop notifications, even for sessions a render thread
        // still holds.
        self.agent_panes.stop();
        self.undo.close_all();
        self.leave_shared_sessions();
        for pane in self.panes.values() {
            pane.session.close();
        }
    }
}

impl Workspace {
    /// The profile that `pane` was started with, whatever a `when` rule applied to it.
    fn started_profile(&self, pane: PaneId) -> Option<String> {
        self.panes.get(&pane)?.profile.clone()
    }

    /// Split `target` in `dir`, starting the new pane with `spawn`, and with the profile of
    /// `target` when `spawn` has none.
    pub(super) fn split_pane(
        &mut self,
        target: PaneId,
        dir: Direction,
        spawn: &SpawnOptions,
    ) -> Result<Option<PaneId>> {
        let Some(window) = self.window_of(target) else {
            return Ok(None);
        };
        if !self
            .window(window)
            .is_some_and(|w| w.layout.contains(target))
        {
            return Ok(None);
        }
        let Some(size) = self.session(target).map(|session| session.pane_size()) else {
            return Ok(None);
        };
        let machine = self.machine_of_split(target, spawn);
        let profile = spawn.profile.clone();
        let spawn = &SpawnOptions {
            profile: profile.or_else(|| self.started_profile(target)),
            ..spawn.clone()
        };
        let pane = self.spawn_pane(machine, window, half(size, dir), Some(target), spawn)?;
        self.change_layout(window, |layout| layout.split(target, dir, pane));
        Ok(Some(pane))
    }
}

/// The grid of the new half when splitting a pane of `size` in `dir`.
fn half(size: GridSize, dir: Direction) -> GridSize {
    match dir {
        Direction::Left | Direction::Right => GridSize {
            cols: (size.cols / 2).max(1),
            ..size
        },
        Direction::Up | Direction::Down => GridSize {
            rows: (size.rows / 2).max(1),
            ..size
        },
    }
}

fn split_grid(size: GridSize, axis: Axis, ratio: f32) -> (GridSize, GridSize) {
    let ratio = ratio.clamp(0.1, 0.9);
    match axis {
        Axis::Horizontal => {
            let first = ((f32::from(size.cols) * ratio).round() as u16)
                .clamp(1, size.cols.saturating_sub(1).max(1));
            let second = size.cols.saturating_sub(first).max(1);
            (
                GridSize {
                    cols: first,
                    ..size
                },
                GridSize {
                    cols: second,
                    ..size
                },
            )
        }
        Axis::Vertical => {
            let first = ((f32::from(size.rows) * ratio).round() as u16)
                .clamp(1, size.rows.saturating_sub(1).max(1));
            let second = size.rows.saturating_sub(first).max(1);
            (
                GridSize {
                    rows: first,
                    ..size
                },
                GridSize {
                    rows: second,
                    ..size
                },
            )
        }
    }
}

/// The value of a badge interpolation for `session` (see [`crate::badge::interpolate`]).
fn badge_value(session: &Session, name: &str) -> Option<String> {
    if let Some(variable) = name.strip_prefix("user.") {
        return session.user_var(variable);
    }
    let remote = session.remote_host();
    Some(match name {
        "session.hostname" => remote.map(|r| r.host).or_else(pytty_pty::hostname)?,
        "session.username" => remote
            .and_then(|r| r.user)
            .or_else(|| std::env::var("USER").ok())?,
        "session.path" => session.working_directory()?.display().to_string(),
        "session.name" => session.title(),
        "session.jobName" => session.foreground_process()?.name,
        "session.columns" => session.size().cols.to_string(),
        "session.rows" => session.size().rows.to_string(),
        _ => return None,
    })
}

/// Whether another terminal's settings are there to import on this platform (a few file
/// checks).
fn import_available() -> bool {
    if cfg!(target_os = "macos") {
        !crate::import::iterm2::Sources::detect().is_empty()
    } else if cfg!(windows) {
        !crate::import::windows_terminal::Sources::detect().is_empty()
    } else {
        false
    }
}

/// Formats the confirmation dialog copy for a close request.
fn format_close_prompt(
    platform: Platform,
    action: Action,
    programs: &[String],
    busy_count: usize,
    quit_would_keep: bool,
) -> ClosePrompt {
    let mac = platform == Platform::MacOs;
    let app = if mac { "PyTTY" } else { "pytty" };
    let keep_quit = if mac {
        "Quit PyTTY (Keep Programs)"
    } else {
        "Quit (Keep Programs)"
    };
    let running = format_running_programs(platform, programs, busy_count);
    let pronoun = if busy_count == 1 { "it" } else { "them" };
    let (heading, body, confirm) = match action {
        Action::QuitAndEndPrograms => {
            let heading = if mac {
                "Quit PyTTY and end programs?"
            } else {
                "Quit and End Programs?"
            };
            let body = if quit_would_keep {
                format!(
                    "{running} This will end {pronoun}. Use {keep_quit} to leave {pronoun} running."
                )
            } else {
                format!("{running} Quitting will end {pronoun}.")
            };
            (heading, body, "Quit and End")
        }
        Action::Quit => (
            if mac { "Quit PyTTY?" } else { "Quit pytty?" },
            format!("{running} Quitting will end {pronoun}."),
            "Quit",
        ),
        Action::RelaunchToUpdate => (
            if mac {
                "Relaunch PyTTY to update?"
            } else {
                "Relaunch to Update?"
            },
            format!("{running} The relaunch will end {pronoun}."),
            "Relaunch",
        ),
        Action::CloseWindow => {
            let heading = if mac {
                "Close this window?"
            } else {
                "Close Window?"
            };
            let body = if quit_would_keep {
                format!(
                    "{running} Closing this window will end {pronoun}. To quit {app} without ending programs, use {keep_quit}."
                )
            } else {
                format!("{running} Closing this window will end {pronoun}.")
            };
            (heading, body, "Close Window")
        }
        Action::CloseTab => (
            if mac { "Close this tab?" } else { "Close Tab?" },
            format!("{running} Closing this tab will end {pronoun}."),
            "Close Tab",
        ),
        Action::CloseSpace => (
            if mac {
                "Close this space?"
            } else {
                "Close Space?"
            },
            format!("{running} Closing this space will end {pronoun}."),
            "Close Space",
        ),
        _ => (
            if mac {
                "Close this pane?"
            } else {
                "Close Pane?"
            },
            format!("{running} Closing this pane will end {pronoun}."),
            "Close Pane",
        ),
    };
    ClosePrompt {
        action,
        heading: heading.to_owned(),
        body,
        confirm,
    }
}

/// Groups duplicate program names in first-seen order (`agy (5), codex`) and caps the
/// listed distinct entries so dialogs stay concise.
fn format_running_programs(platform: Platform, programs: &[String], busy_count: usize) -> String {
    const MAX_NAMED: usize = 5;
    let count_label = match busy_count {
        1 => "1 program is still running".to_owned(),
        n => format!("{n} programs are still running"),
    };
    let mut grouped: Vec<(&str, usize)> = Vec::new();
    for name in programs {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((_, count)) = grouped
            .iter_mut()
            .find(|(existing, _)| *existing == trimmed)
        {
            *count += 1;
        } else {
            grouped.push((trimmed, 1));
        }
    }
    if grouped.is_empty() {
        return format!("{count_label}.");
    }
    if platform == Platform::MacOs && busy_count == 1 && grouped.len() == 1 && grouped[0].1 == 1 {
        return format!("{} is still running.", grouped[0].0);
    }
    let show_counts = grouped.len() > 1;
    let mut parts = Vec::with_capacity(grouped.len().min(MAX_NAMED));
    let mut shown_count = 0usize;
    for (name, count) in grouped.into_iter().take(MAX_NAMED) {
        shown_count += count;
        if count == 1 || !show_counts {
            parts.push(name.to_owned());
        } else {
            parts.push(format!("{name} ({count})"));
        }
    }
    let omitted = busy_count.saturating_sub(shown_count);
    if omitted > 0 {
        format!("{count_label}: {}, and {omitted} more.", parts.join(", "))
    } else {
        format!("{count_label}: {}.", parts.join(", "))
    }
}

/// Whether a new shell gets the shell integration from the files of this computer. On another
/// machine their paths lead nowhere, and zsh would not even read the user's `.zshrc`: there it
/// comes with the session (`shell_integration::prepare_remote`).
/// `host` is that of the `tyttyy` session; on Windows each is on another machine.
fn integrates_shell(platform: Platform, host: Option<&str>) -> bool {
    host.is_none_or(|host| host == "local" && platform != Platform::Windows)
}

/// Whether a new pane on another machine starts in the directory of the current pane: only a
/// shell that `shell_integration::prepare_remote` starts goes on when that directory is gone.
/// `command` is that of the config. From Windows it does not go to the other machine, and the
/// login shell starts there.
fn keeps_remote_cwd(platform: Platform, spawn: &SpawnOptions, command: &[String]) -> bool {
    spawn.command.is_none()
        && (platform == Platform::Windows
            || crate::shell_integration::integrates_remote_command(command))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::layout::LayoutNodeKind;
    use crate::links::LinkTarget;
    use parking_lot::Condvar;
    use pytty_frame::{Frame, Rgb};
    use pytty_vt::Mods;
    use std::time::{Duration, Instant};

    /// Counts notifications and lets a test wait for the next one.
    #[derive(Default)]
    struct Signal {
        count: Mutex<usize>,
        cv: Condvar,
    }

    impl Signal {
        fn count(&self) -> usize {
            *self.count.lock()
        }

        /// Wait until more than `seen` notifications arrived, or the deadline passes.
        fn wait_past(&self, seen: usize, deadline: Instant) {
            let mut count = self.count.lock();
            while *count == seen {
                let left = deadline.saturating_duration_since(Instant::now());
                assert!(!left.is_zero(), "no notification before the deadline");
                self.cv.wait_for(&mut count, left);
            }
        }
    }

    /// Render every pane, as a frontend does when notified: new output notifies again
    /// once its pane rendered what came before.
    fn render_all(ws: &Workspace) {
        for session in ws.panes.values().map(|pane| &pane.session) {
            session.fill_frame(&mut Frame::default()).unwrap();
        }
    }

    /// Panes run a shell that waits for input, so they stay open.
    fn workspace() -> (Workspace, Arc<Signal>) {
        workspace_running("read x")
    }

    /// Panes run `sh -c script`.
    fn workspace_running(script: &str) -> (Workspace, Arc<Signal>) {
        let signal = Arc::new(Signal::default());
        let notifier: Notifier = {
            let signal = signal.clone();
            Arc::new(move |_| {
                *signal.count.lock() += 1;
                signal.cv.notify_all();
            })
        };
        let mut config = Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
        let (workspace, warnings) = Workspace::new(config, notifier);
        assert!(warnings.is_empty(), "{warnings:?}");
        (workspace, signal)
    }

    fn panes(snapshot: &TabSnapshot) -> Vec<PaneId> {
        snapshot
            .nodes
            .iter()
            .filter_map(|n| match n.kind {
                LayoutNodeKind::Pane(p) => Some(p),
                LayoutNodeKind::Split { .. } => None,
            })
            .collect()
    }

    #[test]
    fn shell_integration_stays_on_this_computer() {
        for platform in [Platform::MacOs, Platform::Linux] {
            assert!(integrates_shell(platform, None));
            assert!(integrates_shell(platform, Some("local")));
            assert!(!integrates_shell(platform, Some("server")));
        }
        assert!(integrates_shell(Platform::Windows, None));
        assert!(!integrates_shell(Platform::Windows, Some("server")));
    }

    #[test]
    fn only_a_shell_with_integration_keeps_the_directory_on_another_machine() {
        let keeps = |platform, spawn: &SpawnOptions, command: &[&str]| {
            let command: Vec<String> = command.iter().map(|&arg| arg.to_owned()).collect();
            keeps_remote_cwd(platform, spawn, &command)
        };
        let shell = SpawnOptions::default();
        let program = SpawnOptions {
            command: Some(vec!["zsh".into()]),
            ..SpawnOptions::default()
        };
        for platform in [Platform::MacOs, Platform::Linux] {
            for command in [&[][..], &["zsh"], &["/usr/bin/bash", "-l"]] {
                assert!(keeps(platform, &shell, command), "{command:?}");
            }
            for command in [&["fish"][..], &["htop"], &["bash", "-c", "make"]] {
                assert!(!keeps(platform, &shell, command), "{command:?}");
            }
            assert!(!keeps(platform, &program, &[]), "a command of the user");
        }
        // The command of the config stays on this computer.
        assert!(keeps(Platform::Windows, &shell, &["pwsh", "-NoLogo"]));
        assert!(!keeps(Platform::Windows, &program, &[]));
    }

    #[test]
    fn keyboard_focus_comes_with_the_layout() {
        use pytty_frame::CursorShape::{Block, HollowBlock};
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        let shape = |ws: &Workspace, pane| {
            let mut frame = Frame::default();
            ws.session(pane).unwrap().fill_frame(&mut frame).unwrap();
            frame.cursor.map(|c| c.shape)
        };
        assert_eq!(
            shape(&ws, first),
            Some(Block),
            "a new window is the key one"
        );
        // Split while the window is not key: neither pane has the keyboard.
        ws.set_window_focused(window, false);
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        assert_eq!(
            [shape(&ws, first), shape(&ws, second)],
            [Some(HollowBlock); 2]
        );
        // Key again: the focused pane alone.
        ws.set_window_focused(window, true);
        assert_eq!(
            [shape(&ws, first), shape(&ws, second)],
            [Some(HollowBlock), Some(Block)]
        );
    }

    #[test]
    fn actions_build_tabs_and_splits() {
        let (mut ws, notified) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(notified.count() >= 1);
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::WindowOpened(window)));
        assert!(events.contains(&WorkspaceEvent::LayoutChanged(window)));

        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        assert_ne!(first, second);
        assert_eq!(ws.session(second).unwrap().size().cols, 50);
        assert!(ws.perform(Action::NewTab, second).unwrap());
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(snapshot.tabs.len(), 2);
        assert_eq!(snapshot.active_tab, 1);
        assert_eq!(panes(&snapshot.tabs[0]), vec![first, second]);
        assert_eq!(snapshot.tabs[0].title, "pytty");

        // Shortcuts resolve through the platform bindings.
        let select_first = match ws.platform() {
            Platform::MacOs => KeyEvent::text(KeyCode::Digit1, Mods::SUPER, "1"),
            _ => KeyEvent::text(KeyCode::Digit1, Mods::ALT, "1"),
        };
        let third = ws.focused_pane(window).unwrap();
        assert!(ws.key(third, &select_first).unwrap());
        assert_eq!(ws.snapshot(window).unwrap().active_tab, 0);
        let release = KeyEvent {
            action: KeyAction::Release,
            ..select_first
        };
        assert!(
            ws.key(third, &release).unwrap(),
            "the release is swallowed too"
        );

        // Divider drags.
        let tab = ws.snapshot(window).unwrap().tabs[0].id;
        let rects = ws
            .layout_rects(tab, Rect::new(0.0, 0.0, 800.0, 600.0), 4.0, 24.0)
            .unwrap();
        let divider = rects.dividers[0];
        assert!(ws.set_split_ratio(divider.split, divider.ratio_at(200.0, 10.0)));
        let LayoutNodeKind::Split { ratio, .. } =
            ws.snapshot(window).unwrap().tabs[0].nodes[0].kind
        else {
            panic!("root is the split");
        };
        assert!((ratio - 0.25).abs() < 0.01, "{ratio}");

        // State for menus.
        let zoom = ws.action_info(Action::ToggleZoom, second);
        assert!(zoom.enabled && !zoom.checked);
        ws.perform(Action::ToggleZoom, second).unwrap();
        assert!(ws.action_info(Action::ToggleZoom, second).checked);
        assert!(
            !ws.action_info(Action::Copy, second).enabled,
            "nothing selected"
        );
        let infos = ws.actions(second);
        assert_eq!(infos.len(), Action::all().len());
        assert!(
            infos
                .iter()
                .any(|i| i.id == "new_tab" && !i.shortcuts.is_empty())
        );

        // Closing everything closes the window.
        let pending = ws.poll_events();
        assert!(
            ws.perform(Action::CloseWindow, first).unwrap(),
            "{pending:?}"
        );
        assert!(ws.windows().is_empty());
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::WindowClosed(window))
        );
        assert!(ws.session(first).is_none());
    }

    /// The hotkey window counts its rows and columns in the font of its profile at its zoom.
    #[test]
    fn the_hotkey_window_has_the_font_of_its_profile_at_its_zoom() {
        let mut config = Config::from_toml(
            "[font]\nsize = 12\n[hotkey]\nprofile = \"quake\"\n[profiles.quake]\nfont_size = 18\n",
        )
        .unwrap();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
        assert_eq!(ws.hotkey_font_config(None).size, 18.0);
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        ws.perform(Action::IncreaseFontSize, pane).unwrap();
        // The window is at 13 points of 12: the profile's 18 points become 19.5.
        assert_eq!(ws.hotkey_font_config(Some(window)).size, 19.5);
    }

    /// A pane with no profile of its own has the font of `default_profile`, as it has its
    /// colours, and so has the hotkey window without `hotkey.profile`.
    #[test]
    fn a_pane_has_the_font_of_the_default_profile() {
        let mut config = Config::from_toml(
            "default_profile = \"work\"\n[font]\nfamily = \"Base\"\nsize = 12\n\
             [profiles.work]\nfont_family = \"Work\"\nfont_size = 18\n\
             [profiles.home]\nfont_size = 24\n",
        )
        .unwrap();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (mut ws, _) = Workspace::new(config.clone(), Arc::new(|_| {}));
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        assert_eq!(ws.pane_profile(pane), None);
        assert_eq!(ws.effective_profile(pane), Some("work"));
        let font = ws.pane_font_config(pane);
        assert_eq!((font.families[0].as_str(), font.size), ("Work", 18.0));
        assert_eq!(ws.hotkey_font_config(None).size, 18.0);
        // The window is at 13 points of 12: the profile's 18 points become 19.5.
        ws.perform(Action::IncreaseFontSize, pane).unwrap();
        assert_eq!(ws.pane_font_config(pane).size, 19.5);
        ws.perform(Action::ResetFontSize, pane).unwrap();

        // The open pane follows a change, and the font of `[font]` comes back.
        config.default_profile = Some("home".into());
        ws.apply_config(Ok(config.clone()));
        let font = ws.pane_font_config(pane);
        assert_eq!((font.families[0].as_str(), font.size), ("Base", 24.0));
        config.default_profile = None;
        ws.apply_config(Ok(config));
        assert_eq!(ws.effective_profile(pane), None);
        assert_eq!(ws.pane_font_config(pane).size, 12.0);
    }

    /// The hotkey window opens with `hotkey.profile`, its new tabs use it too, and another
    /// profile in the settings applies to its open panes at once.
    #[test]
    fn the_hotkey_window_uses_its_profile() {
        let mut config = Config::from_toml(
            "[hotkey]\nprofile = \"quake\"\n[profiles.quake]\ntimestamps = false\n[profiles.other]\n",
        )
        .unwrap();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (mut ws, _) = Workspace::new(config.clone(), Arc::new(|_| {}));
        let normal = ws.open_window(None).unwrap();
        let normal_pane = ws.focused_pane(normal).unwrap();
        let hotkey = ws.open_hotkey_window().unwrap();
        let first = ws.focused_pane(hotkey).unwrap();
        assert_eq!(ws.pane_profile(first), Some("quake"));
        assert_eq!(ws.pane_profile(normal_pane), None);
        ws.perform(Action::NewTab, first).unwrap();
        let tab = ws.focused_pane(hotkey).unwrap();
        assert_ne!(tab, first);
        assert_eq!(ws.pane_profile(tab), Some("quake"));
        ws.poll_events();
        config.hotkey.profile = Some("other".into());
        ws.apply_config(Ok(config));
        assert_eq!(ws.pane_profile(first), Some("other"));
        assert_eq!(ws.pane_profile(tab), Some("other"));
        assert_eq!(ws.pane_profile(normal_pane), None);
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::PaneAppearanceChanged { pane: first })
        );
    }

    #[test]
    fn splitting_a_pinned_pane_shares_its_subtree_across_tabs() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        ws.perform_id("pin_pane", a).unwrap();
        ws.perform(Action::NewTab, a).unwrap();
        let tab_pane = ws.focused_pane(window).unwrap();
        ws.focus_pane(a);
        assert!(ws.action_info(Action::Split(Direction::Right), a).enabled);
        assert!(ws.perform_id("split:right", a).unwrap());
        let b = ws.focused_pane(window).unwrap();
        assert_ne!(a, b);
        assert!(ws.perform_id("split:up", b).unwrap());
        let c = ws.focused_pane(window).unwrap();
        let snap = ws.snapshot(window).unwrap();
        assert_eq!(snap.pinned, [a, c, b]);
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let inner = ws
            .layout_rects(snap.tabs[0].id, area, 0.0, 24.0)
            .unwrap()
            .dividers[1]
            .split;
        assert!(ws.set_split_ratio(inner, 0.25));
        for tab in &snap.tabs {
            let rects = ws.layout_rects(tab.id, area, 0.0, 24.0).unwrap();
            assert_eq!(rects.panes[1].pane, a);
            assert_eq!(rects.panes[1].rect, Rect::new(0.0, 420.0, 200.0, 180.0));
            assert_eq!(rects.panes[2].pane, c);
            assert_eq!(rects.panes[3].pane, b);
            assert_eq!(rects.panes[3].rect, Rect::new(200.0, 510.0, 600.0, 90.0));
            assert_eq!(panes(tab)[1..], snap.pinned);
        }
        assert!(ws.perform_id("focus_pane:down", c).unwrap());
        assert_eq!(ws.focused_pane(window), Some(b));
        assert!(!ws.action_info(Action::ToggleZoom, b).enabled);
        assert!(ws.perform(Action::BroadcastWindow, b).unwrap());
        assert!(snap.pinned.iter().all(|&p| ws.is_broadcasting(p)));
        assert!(ws.perform(Action::BroadcastTab, tab_pane).unwrap());
        assert!(snap.pinned.iter().all(|&p| !ws.is_broadcasting(p)));
        assert!(!ws.move_pane(tab_pane, b, Direction::Left));
        assert!(ws.move_pane(c, tab_pane, Direction::Left));
        assert_eq!(ws.pinned_panes(window), [a, b]);
        assert!(
            !ws.perform(Action::ToggleZoom, b).unwrap(),
            "an explicitly targeted pinned pane cannot zoom the tab"
        );
        // Unpinning leaves the focus on the pane moved into the tab.
        assert_eq!(ws.focused_pane(window), Some(c));
        assert!(ws.perform(Action::PinPane, b).unwrap());
        assert!(ws.pinned_panes(window).is_empty());
        assert_eq!(ws.focused_pane(window), Some(c));
        let rects = ws.layout_rects(snap.tabs[1].id, area, 0.0, 24.0).unwrap();
        assert!(rects.dividers.iter().any(|d| d.split == inner));
        assert_eq!(rects.panes.last().unwrap().rect.width, 600.0);
    }

    #[test]
    fn pins_a_pane_to_every_tab() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();

        // The only pane of the only tab leaves a new shell in the tab.
        assert!(ws.action_info(Action::PinPane, first).enabled);
        assert!(ws.perform(Action::PinPane, first).unwrap());
        assert_eq!(ws.pinned_panes(window), [first]);
        assert_eq!(ws.focused_pane(window), Some(first), "it keeps the focus");
        let shell = panes(&ws.snapshot(window).unwrap().tabs[0])[0];
        assert_ne!(shell, first);
        assert!(ws.action_info(Action::PinPane, first).checked);
        assert!(!ws.action_info(Action::PinPane, shell).checked);
        // It is in the layout of every tab, and new tabs open from it.
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(snapshot.pinned, [first]);
        assert_eq!(panes(&snapshot.tabs[0]), vec![shell, first]);
        assert_eq!(panes(&snapshot.tabs[1]), vec![second, first]);
        for tab in &snapshot.tabs {
            let rects = ws
                .layout_rects(tab.id, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0, 24.0)
                .unwrap();
            let pinned = rects.panes.iter().find(|p| p.pane == first).unwrap();
            assert_eq!(pinned.rect, Rect::new(0.0, 420.0, 800.0, 180.0));

            // The same layout in two steps: the pinned pane, then the tab in what is left.
            let area = Rect::new(0.0, 0.0, 800.0, 600.0);
            let split = ws.pinned_rects(window, area, 0.0).unwrap();
            assert_eq!(split.group, pinned.rect);
            assert_eq!(split.divider, rects.dividers[0]);
            assert_eq!(split.tabs, Rect::new(0.0, 0.0, 800.0, 420.0));
            let own = ws.tab_rects(tab.id, split.tabs, 0.0, 24.0).unwrap();
            assert_eq!(own.panes, rects.panes[..rects.panes.len() - 1]);
            assert_eq!(own.dividers, rects.dividers[1..]);
        }
        assert_eq!(ws.busy_panes(PaneScope::Tab(snapshot.tabs[1].id)), vec![]);

        // Focus goes there and back; a window group reaches it, a tab's does not.
        assert!(ws.perform_id("focus_pane:down", second).unwrap());
        assert_eq!(ws.focused_pane(window), Some(first));
        assert!(ws.perform(Action::BroadcastWindow, second).unwrap());
        assert!(ws.is_broadcasting(first));
        assert!(ws.perform(Action::BroadcastTab, second).unwrap());
        assert!(!ws.is_broadcasting(first));

        // Closing the tab from the pinned pane closes the tab shown, not the pane.
        assert!(ws.perform(Action::CloseTab, first).unwrap());
        assert_eq!(ws.snapshot(window).unwrap().tabs.len(), 1);
        assert_eq!(ws.pinned_panes(window), [first]);

        // Reordering the only tab keeps it pinned; moving that tab out leaves the pinned
        // pane behind as the window's tab.
        let only = ws.snapshot(window).unwrap().tabs[0].id;
        assert_eq!(ws.move_tab_to(only, Some(window), 0), Some(window));
        assert_eq!(ws.pinned_panes(window), [first]);
        let other = ws.move_tab_to(only, None, 0).unwrap();
        assert!(ws.pinned_panes(window).is_empty());
        assert_eq!(ws.focused_pane(window), Some(first));
        assert_eq!(ws.window_of(first), Some(window));
        assert_eq!(ws.move_tab_to(only, Some(window), 0), Some(window));
        assert!(!ws.windows().contains(&other));
        assert!(ws.set_pane_pinned(first, Some(true)).unwrap());
        assert_eq!(ws.snapshot(window).unwrap().tabs.len(), 1);

        // Toggling again puts it back into the tab.
        assert!(ws.perform(Action::PinPane, first).unwrap());
        assert!(ws.pinned_panes(window).is_empty());
        assert_eq!(
            panes(&ws.snapshot(window).unwrap().tabs[0]),
            vec![shell, first]
        );
        assert!(!ws.set_pane_pinned(first, Some(false)).unwrap());

        // The last tab closing leaves the pinned pane as the window's tab.
        assert!(ws.set_pane_pinned(first, Some(true)).unwrap());
        ws.close_pane(shell);
        assert_eq!(ws.windows(), vec![window]);
        assert!(ws.pinned_panes(window).is_empty());
        assert_eq!(ws.focused_pane(window), Some(first));
        ws.close_pane(first);
        assert!(ws.windows().is_empty());
    }

    #[test]
    fn zoom_pane_has_a_check_mark_only_for_a_zoomed_pane() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        ws.perform(Action::ToggleZoom, second).unwrap();
        assert!(ws.action_info(Action::ToggleZoom, second).checked);

        // A split of the zoomed pane makes the new split the zoom root.
        assert!(ws.perform_id("split:down", second).unwrap());
        let third = ws.focused_pane(window).unwrap();
        assert!(ws.snapshot(window).unwrap().tabs[0].zoomed);
        assert!(!ws.action_info(Action::ToggleZoom, third).checked);
        assert_eq!(ws.pane_collapsed(first), Some(Axis::Horizontal));
        assert_eq!(ws.pane_collapsed(second), None);

        // The first press narrows the zoom to the pane, the second shows all panes.
        assert!(ws.perform(Action::ToggleZoom, third).unwrap());
        assert!(ws.action_info(Action::ToggleZoom, third).checked);
        assert_eq!(ws.pane_collapsed(second), Some(Axis::Vertical));
        assert!(ws.perform(Action::ToggleZoom, third).unwrap());
        assert!(!ws.snapshot(window).unwrap().tabs[0].zoomed);
    }

    #[test]
    fn zoom_pane_group_shows_the_split_of_the_pane() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        let info = ws.action_info(Action::ZoomPaneGroup, first);
        assert_eq!(info.unavailable, Some(Unavailable::OnePane));
        assert!(ws.perform_id("split:down", first).unwrap());
        let third = ws.focused_pane(window).unwrap();
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        let info = ws.action_info(Action::ZoomPaneGroup, second);
        assert!(info.enabled && !info.checked);

        assert!(ws.perform(Action::ZoomPaneGroup, second).unwrap());
        let tab = &ws.snapshot(window).unwrap().tabs[0];
        assert!(tab.zoomed);
        assert_eq!(ws.pane_collapsed(first), None);
        assert_eq!(ws.pane_collapsed(second), None);
        assert_eq!(ws.pane_collapsed(third), Some(Axis::Vertical));
        assert!(!ws.action_info(Action::ZoomPaneGroup, second).checked);
        assert!(!ws.action_info(Action::ToggleZoom, second).checked);

        // The parent of the group is the root of the tab: all panes show.
        assert!(ws.perform(Action::ZoomPaneGroup, second).unwrap());
        assert!(!ws.snapshot(window).unwrap().tabs[0].zoomed);
    }

    /// Linux and Windows drag the dividers that `tab_rects` and `layout_rects` give as
    /// draggable, with `set_split_ratio`.
    #[test]
    fn a_divider_in_a_zoomed_pane_group_can_be_dragged() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform_id("split:down", first).unwrap());
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::ZoomPaneGroup, second).unwrap());
        let snapshot = &ws.snapshot(window).unwrap().tabs[0];
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let rects = ws.tab_rects(snapshot.id, area, 4.0, 24.0).unwrap();
        assert_eq!(
            ws.layout_rects(snapshot.id, area, 4.0, 24.0),
            Some(rects.clone())
        );
        let draggable: Vec<_> = rects.dividers.iter().filter(|d| d.draggable).collect();
        assert_eq!(draggable.len(), 1, "only the divider in the zoom root");
        let divider = draggable[0];
        assert_eq!(Some(divider.split), snapshot.zoomed_split);

        assert!(ws.set_split_ratio(divider.split, divider.ratio_at(200.0, 10.0)));
        assert!(
            ws.snapshot(window).unwrap().tabs[0].zoomed,
            "the zoom stays"
        );
        let rects = ws.tab_rects(snapshot.id, area, 4.0, 24.0).unwrap();
        let width = |pane| {
            rects
                .panes
                .iter()
                .find(|p| p.pane == pane)
                .unwrap()
                .rect
                .width
        };
        assert!(width(first) < width(second) / 2.0, "{rects:?}");
    }

    #[test]
    fn merges_a_tab_into_a_split_of_another_tab() {
        let (mut ws, _) = workspace();
        let a = ws.open_window(None).unwrap();
        let first = ws.focused_pane(a).unwrap();
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let second = ws.focused_pane(a).unwrap();
        assert!(ws.perform_id("split:down", second).unwrap());
        let third = ws.focused_pane(a).unwrap();
        let tab = |ws: &Workspace, pane| ws.tab_showing(pane).unwrap();
        let (one, two) = (tab(&ws, first), tab(&ws, second));

        // Not into itself. The tab with two panes keeps its split and its focus.
        assert!(!ws.can_merge_tab(two, second));
        assert!(!ws.merge_tab(two, second, Direction::Left));
        assert!(ws.merge_tab(two, first, Direction::Right));
        let shown = ws.snapshot(a).unwrap();
        assert_eq!(shown.tabs.len(), 1);
        assert_eq!(shown.tabs[0].id, one);
        assert_eq!(panes(&shown.tabs[0]), vec![first, second, third]);
        assert_eq!(ws.focused_pane(a), Some(third));
        assert!(ws.session(second).is_some(), "its program keeps running");

        // The only tab of another window: that window closes.
        let b = ws.open_window(None).unwrap();
        let fourth = ws.focused_pane(b).unwrap();
        ws.poll_events();
        assert!(ws.merge_tab(tab(&ws, fourth), first, Direction::Up));
        assert_eq!(ws.windows(), vec![a]);
        assert_eq!(ws.window_of(fourth), Some(a));
        assert!(ws.poll_events().contains(&WorkspaceEvent::WindowClosed(b)));
        assert_eq!(
            panes(&ws.snapshot(a).unwrap().tabs[0]),
            vec![fourth, first, second, third]
        );

        // Nothing lands next to a pinned pane.
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let fifth = ws.focused_pane(a).unwrap();
        assert!(ws.set_pane_pinned(fourth, Some(true)).unwrap());
        assert!(!ws.can_merge_tab(tab(&ws, fifth), fourth));
        assert!(ws.can_merge_tab(tab(&ws, fifth), first));
    }

    #[test]
    fn moves_panes_and_shows_title_bars() {
        let (mut ws, _) = workspace();
        let a = ws.open_window(None).unwrap();
        let first = ws.focused_pane(a).unwrap();
        assert!(!ws.snapshot(a).unwrap().tabs[0].title_bars, "one pane");
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(a).unwrap();
        assert!(ws.snapshot(a).unwrap().tabs[0].title_bars);
        ws.perform(Action::ToggleZoom, second).unwrap();
        assert!(
            ws.snapshot(a).unwrap().tabs[0].title_bars,
            "zoomed split tab keeps title bars so collapsed panes remain visible"
        );
        assert_eq!(ws.pane_collapsed(first), Some(Axis::Horizontal));
        assert_eq!(ws.pane_collapsed(second), None);
        ws.perform(Action::ToggleZoom, second).unwrap();
        assert_eq!(ws.pane_collapsed(first), None);

        // Within the tab: second goes above first.
        assert!(ws.move_pane(second, first, Direction::Up));
        assert_eq!(panes(&ws.snapshot(a).unwrap().tabs[0]), vec![second, first]);
        assert!(!ws.move_pane(first, first, Direction::Up));

        // Into another window, whose own closes when that was its last pane.
        let b = ws.open_window(None).unwrap();
        let third = ws.focused_pane(b).unwrap();
        ws.poll_events();
        assert!(ws.move_pane(third, first, Direction::Right));
        assert_eq!(ws.window_of(third), Some(a));
        assert_eq!(ws.focused_pane(a), Some(third));
        assert_eq!(ws.windows(), vec![a]);
        assert!(ws.poll_events().contains(&WorkspaceEvent::WindowClosed(b)));
        assert!(ws.session(third).is_some(), "its program keeps running");

        // A pinned pane dragged into the tab is unpinned; nothing lands next to one.
        assert!(ws.set_pane_pinned(third, Some(true)).unwrap());
        assert!(!ws.move_pane(first, third, Direction::Left));
        assert!(ws.move_pane(third, second, Direction::Left));
        assert!(ws.pinned_panes(a).is_empty());
        assert_eq!(
            panes(&ws.snapshot(a).unwrap().tabs[0]),
            vec![third, second, first]
        );
    }

    #[test]
    fn frontend_requests_arrive_as_events() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        ws.poll_events();
        ws.perform(Action::Paste, pane).unwrap();
        ws.perform(Action::Find, pane).unwrap();
        ws.perform(Action::IncreaseFontSize, pane).unwrap();
        ws.perform(Action::Quit, pane).unwrap();
        assert_eq!(
            ws.poll_events(),
            vec![
                WorkspaceEvent::PasteRequested {
                    pane,
                    target: ClipboardTarget::Standard
                },
                WorkspaceEvent::ShowFind { pane },
                WorkspaceEvent::PaneAppearanceChanged { pane },
                WorkspaceEvent::Quit,
            ]
        );
        assert!(
            !ws.perform(Action::Copy, pane).unwrap(),
            "no selection to copy"
        );
        assert!(ws.perform_id("explode", pane).is_err());

        // App-level actions ask the frontend for platform UI.
        for (id, ui) in [
            ("preferences", AppUi::Preferences),
            ("show_shortcuts", AppUi::Shortcuts),
            ("show_shortcuts_overlay", AppUi::ShortcutsOverlay),
            ("command_palette", AppUi::CommandPalette),
            ("find_globally", AppUi::FindGlobally),
            ("toggle_hotkey_window", AppUi::ToggleHotkeyWindow),
        ] {
            assert!(ws.perform_id(id, pane).unwrap());
            assert_eq!(
                ws.poll_events(),
                [WorkspaceEvent::Ui { window, ui }],
                "{id}"
            );
        }
        let settings = ws
            .actions(pane)
            .into_iter()
            .find(|a| a.id == "preferences")
            .unwrap();
        let label = settings.shortcuts[0].label(ws.platform());
        assert!(label == "\u{2318}," || label == "Ctrl+,", "{label}");
    }

    #[test]
    fn exited_panes_close() {
        let (mut ws, notified) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        ws.perform(Action::Split(Direction::Down), first).unwrap();
        let second = ws.focused_pane(window).unwrap();
        ws.poll_events();
        // `read x` returns on a newline, so the shell exits.
        ws.session(second).unwrap().write(b"\n");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = Vec::new();
        loop {
            let seen = notified.count();
            events.extend(ws.poll_events());
            if events.iter().any(|e| {
                matches!(
                    e,
                    WorkspaceEvent::Pane {
                        event: Event::ChildExited(_),
                        ..
                    }
                )
            }) {
                break;
            }
            notified.wait_past(seen, deadline);
        }
        assert!(ws.session(second).is_none());
        assert_eq!(
            ws.focused_pane(window),
            Some(first),
            "{events:?} first={first:?} second={second:?}"
        );
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(panes(&snapshot.tabs[0]), vec![first]);
    }

    #[test]
    fn finds_globally_and_reveals_matches() {
        let (mut ws, signal) = workspace_running("echo needle here; echo other; read x");
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, second).unwrap());
        let third = ws.focused_pane(window).unwrap();
        let query = SearchQuery::literal("needle");
        let deadline = Instant::now() + Duration::from_secs(10);
        let results = loop {
            let seen = signal.count();
            ws.poll_events();
            render_all(&ws);
            let results = ws.search_all(&query).unwrap();
            if results.iter().filter(|r| r.match_count == 1).count() == 3 {
                break results;
            }
            signal.wait_past(seen, deadline);
        };
        // Window, tab and split order.
        let found: Vec<_> = results.iter().map(|r| r.pane).collect();
        assert_eq!(found, [first, second, third]);
        assert_eq!(results[0].tab, results[1].tab);
        assert_ne!(results[1].tab, results[2].tab);
        assert!(results.iter().all(|r| r.window == window && r.complete));
        let preview = results[0].first_match_preview.clone().unwrap();
        assert_eq!(
            (preview.text.as_str(), preview.range),
            ("needle here", 0..6)
        );
        // Status changes arrive as events, one per pane.
        assert!(ws.search_all(&SearchQuery::default()).unwrap().is_empty());
        ws.poll_events();
        ws.search_all(&query).unwrap();
        let updated: Vec<_> = ws
            .poll_events()
            .into_iter()
            .filter_map(|e| match e {
                WorkspaceEvent::SearchUpdated { pane, status } => {
                    Some((pane, status.total_matches))
                }
                _ => None,
            })
            .collect();
        assert_eq!(updated.len(), 3, "{updated:?}");
        assert!(updated.iter().all(|&(_, count)| count == 1));

        // Jumping to a match in the first tab selects it and focuses its pane.
        let status = ws.reveal_match(first, 0).unwrap();
        assert_eq!(status.selected, Some(0));
        assert_eq!(ws.focused_pane(window), Some(first));
        assert_eq!(ws.snapshot(window).unwrap().active_tab, 0);
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::ActivateWindow(window)));
        assert!(events.contains(&WorkspaceEvent::LayoutChanged(window)));

        // A bad pattern changes nothing; an empty one ends the search everywhere.
        assert!(ws.search_all(&SearchQuery::regex("(")).is_err());
        assert_eq!(ws.search_results().len(), 3);
        assert!(ws.search_all(&SearchQuery::default()).unwrap().is_empty());
    }

    #[test]
    fn opens_links_from_hover_and_selection() {
        let (mut ws, signal) = workspace_running("echo see www.example.org here; read x");
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        let url = CellPoint { col: 6, row: 0 };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = signal.count();
            ws.poll_events();
            render_all(&ws);
            if ws.hit_test(first, url).is_some() && ws.hit_test(second, url).is_some() {
                break;
            }
            signal.wait_past(seen, deadline);
        }
        let hit = ws.set_hover(first, Some(url)).unwrap();
        let target = LinkTarget::Url("https://www.example.org".into());
        assert_eq!(hit.target, Some(target.clone()));
        assert!(ws.action_info(Action::OpenLink, first).enabled);
        // Hovering another pane takes the underline off the first.
        assert_eq!(
            ws.set_hover(second, Some(CellPoint { col: 0, row: 0 })),
            None
        );
        assert!(!ws.action_info(Action::OpenLink, first).enabled);
        // A selection that is a link opens too.
        let session = ws.session(second).unwrap();
        session
            .select(
                CellPoint { col: 4, row: 0 },
                CellPoint { col: 18, row: 0 },
                false,
            )
            .unwrap();
        assert_eq!(session.selected_text().as_deref(), Some("www.example.org"));
        ws.poll_events();
        assert!(ws.perform(Action::OpenLink, second).unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = signal.count();
            let opened = ws.poll_events().contains(&WorkspaceEvent::Pane {
                pane: second,
                event: Event::OpenUrl("https://www.example.org".into()),
            });
            if opened {
                break;
            }
            signal.wait_past(seen, deadline);
        }
    }

    #[test]
    fn cmd_click_on_selection_searches_google_unless_it_is_a_link() {
        let (mut ws, signal) = workspace_running("printf 'hello world www.example.org'; read x");
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = signal.count();
            render_all(&ws);
            ws.poll_events();
            if ws
                .session(pane)
                .unwrap()
                .text(false)
                .is_ok_and(|t| t.contains("hello world"))
            {
                break;
            }
            render_all(&ws);
            signal.wait_past(seen, deadline);
        }

        // Select plain text "hello world".
        {
            let session = ws.session(pane).unwrap();
            session
                .select(
                    CellPoint { col: 0, row: 0 },
                    CellPoint { col: 10, row: 0 },
                    false,
                )
                .unwrap();
            assert_eq!(session.selected_text().as_deref(), Some("hello world"));
        }
        assert!(
            ws.set_hover(pane, Some(CellPoint { col: 2, row: 0 }))
                .is_some()
        );
        assert_eq!(
            ws.session(pane).unwrap().mouse_shape(),
            pytty_vt::MouseShape::Pointer
        );

        // Cmd+click inside selection searches Google.
        ws.poll_events();
        assert!(ws.open_link(pane, Some(CellPoint { col: 2, row: 0 })));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = signal.count();
            if ws.poll_events().contains(&WorkspaceEvent::Pane {
                pane,
                event: Event::OpenUrl("https://www.google.com/search?q=hello+world".into()),
            }) {
                break;
            }
            signal.wait_past(seen, deadline);
        }

        // Clicking an actual link outside the selection opens that link.
        assert!(ws.open_link(pane, Some(CellPoint { col: 15, row: 0 })));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = signal.count();
            if ws.poll_events().contains(&WorkspaceEvent::Pane {
                pane,
                event: Event::OpenUrl("https://www.example.org".into()),
            }) {
                break;
            }
            signal.wait_past(seen, deadline);
        }

        // Selecting a URL opens the URL directly rather than Google.
        {
            let session = ws.session(pane).unwrap();
            session
                .select(
                    CellPoint { col: 12, row: 0 },
                    CellPoint { col: 26, row: 0 },
                    false,
                )
                .unwrap();
            assert_eq!(session.selected_text().as_deref(), Some("www.example.org"));
        }
        ws.poll_events();
        assert!(ws.open_link(pane, Some(CellPoint { col: 15, row: 0 })));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = signal.count();
            if ws.poll_events().contains(&WorkspaceEvent::Pane {
                pane,
                event: Event::OpenUrl("https://www.example.org".into()),
            }) {
                break;
            }
            signal.wait_past(seen, deadline);
        }
    }

    #[test]
    fn counts_busy_panes() {
        // The shell says a command runs (OSC 133 C) and never that it finished.
        let (mut ws, signal) = workspace_running("printf '\\033]133;C\\007'; read x");
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        // `seen` before the check, and the check after `poll_events` (which lets each pane
        // notify again): a pane that becomes busy after the check notifies after `seen`.
        loop {
            let seen = signal.count();
            ws.poll_events();
            if ws.busy_panes(PaneScope::All) == [first, second] {
                break;
            }
            signal.wait_past(seen, deadline);
        }
        let tabs = ws.snapshot(window).unwrap().tabs;
        assert_eq!(ws.busy_panes(PaneScope::Tab(tabs[1].id)), [second]);
        assert_eq!(ws.busy_panes(PaneScope::Window(window)).len(), 2);
        assert!(ws.busy_panes(PaneScope::Window(WindowId::new())).is_empty());

        // Closing them asks first.
        let asked = |ws: &mut Workspace| {
            ws.poll_events().into_iter().find_map(|event| match event {
                WorkspaceEvent::Ui {
                    ui: AppUi::ConfirmClose(id),
                    ..
                } => Some(id),
                _ => None,
            })
        };
        assert!(ws.perform(Action::ClosePane, second).unwrap());
        let id = asked(&mut ws).expect("a confirmation");
        assert_eq!(
            ws.close_request(id),
            Some(&CloseRequest {
                action: Action::ClosePane,
                pane: second,
                busy: vec![second],
            })
        );
        assert!(ws.confirm_close(id, false));
        assert!(ws.session(second).is_some(), "kept");
        assert!(!ws.confirm_close(id, true), "answered once");
        assert!(ws.perform(Action::Quit, first).unwrap());
        let quit = asked(&mut ws).expect("a confirmation");
        assert_eq!(ws.close_request(quit).unwrap().busy, [first, second]);
        assert!(ws.confirm_close(quit, true));
        assert!(ws.poll_events().contains(&WorkspaceEvent::Quit));
        assert!(ws.perform(Action::CloseTab, second).unwrap());
        let id = asked(&mut ws).expect("a confirmation");
        assert!(ws.confirm_close(id, true));
        assert!(ws.session(second).is_none(), "closed");
        // `close_pane_now` (prefix+x) does not ask.
        assert!(ws.perform(Action::ClosePaneNow, first).unwrap());
        assert!(asked(&mut ws).is_none());
        assert!(ws.session(first).is_none());
        assert!(ws.undo_close());
        assert!(ws.session(first).is_some(), "reopened");
        // Without `window.confirm_close` nothing is asked.
        ws.config.window.confirm_close = false;
        assert!(ws.perform(Action::ClosePane, first).unwrap());
        assert!(asked(&mut ws).is_none());
        assert!(ws.session(first).is_none());
    }

    #[test]
    fn saves_and_restores_the_session() {
        let dir = std::env::temp_dir().join(format!("pytty-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut ws, signal) = workspace_running("echo restored-content; read x");
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform_id("split:right", first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, second).unwrap());
        let third = ws.focused_pane(window).unwrap();
        let tabs = ws.snapshot(window).unwrap().tabs;
        assert_eq!(ws.tab_custom_title(tabs[1].id), None);
        assert!(ws.set_tab_title(tabs[1].id, Some("named".into())));
        assert_eq!(ws.tab_custom_title(tabs[1].id).as_deref(), Some("named"));
        let shows = |ws: &Workspace, pane: PaneId| {
            ws.session(pane)
                .is_some_and(|s| s.accessibility_text().text.contains("restored-content"))
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = signal.count();
            ws.poll_events();
            render_all(&ws);
            if [first, second, third].iter().all(|&p| shows(&ws, p)) {
                break;
            }
            signal.wait_past(seen, deadline);
        }
        let cwd = ws.session(first).unwrap().working_directory();
        let frame = WindowFrame {
            x: 40.0,
            y: 60.0,
            width: 900.0,
            height: 700.0,
        };
        ws.set_window_frame(window, frame);
        ws.save_session(&dir, true).unwrap();

        // The next launch runs another program; the contents come from the snapshots.
        let (mut next, _) = workspace_running("read x");
        let windows = next.restore_session(&dir).unwrap();
        assert_eq!(windows.len(), 1);
        let restored = next.snapshot(windows[0]).unwrap();
        assert_eq!(restored.active_tab, 1);
        assert_eq!(restored.tabs.len(), 2);
        assert_eq!(restored.tabs[1].title, "named");
        let split = panes(&restored.tabs[0]);
        assert_eq!(split.len(), 2);
        assert_eq!(restored.tabs[0].focused, split[1], "focus came back");
        let all: Vec<PaneId> = restored.tabs.iter().flat_map(panes).collect();
        assert!(all.iter().all(|&p| shows(&next, p)));
        assert_eq!(next.session(split[0]).unwrap().working_directory(), cwd);
        assert_eq!(next.window_frame(windows[0]), Some(frame));
        let events = next.poll_events();
        assert!(events.contains(&WorkspaceEvent::WindowOpened(windows[0])));

        // A pinned pane comes back pinned, at its edge and with its contents.
        assert!(ws.set_pane_pinned(first, Some(true)).unwrap());
        ws.save_session(&dir, true).unwrap();
        let (mut pinned, _) = workspace_running("read x");
        let windows = pinned.restore_session(&dir).unwrap();
        let restored = pinned.snapshot(windows[0]).unwrap();
        let pane = restored.pinned[0];
        assert!(shows(&pinned, pane));
        assert_eq!(panes(&restored.tabs[0]).first(), Some(&pane), "docked left");
        assert_eq!(panes(&restored.tabs[1]).first(), Some(&pane));
        drop(pinned);

        // Both leaves, their internal ratio and the dock survive relaunch.
        ws.perform_id("split:down", first).unwrap();
        let new_member = ws.focused_pane(window).unwrap();
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let split = ws
            .layout_rects(tabs[0].id, area, 0.0, 24.0)
            .unwrap()
            .dividers[1]
            .split;
        assert!(ws.set_split_ratio(split, 0.3));
        let expected = ws.layout_rects(tabs[0].id, area, 0.0, 24.0).unwrap();
        let rect_of =
            |rects: &LayoutRects, pane| rects.panes.iter().find(|p| p.pane == pane).unwrap().rect;
        ws.save_session(&dir, true).unwrap();
        let (mut next, _) = workspace_running("read x");
        let window = next.restore_session(&dir).unwrap()[0];
        let snapshot = next.snapshot(window).unwrap();
        assert_eq!(snapshot.pinned.len(), 2);
        assert!(shows(&next, snapshot.pinned[0]));
        for tab in snapshot.tabs {
            let actual = next.layout_rects(tab.id, area, 0.0, 24.0).unwrap();
            assert_eq!(
                rect_of(&actual, snapshot.pinned[0]),
                rect_of(&expected, first)
            );
            assert_eq!(
                rect_of(&actual, snapshot.pinned[1]),
                rect_of(&expected, new_member)
            );
        }

        // Without contents the snapshots go; nothing saved restores nothing.
        ws.save_session(&dir, false).unwrap();
        let snapshots = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".snapshot")
            })
            .count();
        assert_eq!(snapshots, 0);
        let (mut empty, _) = workspace_running("read x");
        assert!(
            empty
                .restore_session(&dir.join("nothing"))
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_skips_foreground_programs_and_keeps_surviving_panes() {
        let dir = std::env::temp_dir().join(format!("pytty-restore-skip-{}", std::process::id()));
        let (mut ws, _) = workspace_running("read x; exec sleep 120");
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        let other = ws.open_window(None).unwrap();
        let other_pane = ws.focused_pane(other).unwrap();
        ws.perform(Action::NewTab, first).unwrap();
        let split = ws.focused_pane(window).unwrap();
        ws.perform_id("split:right", split).unwrap();
        let right = ws.focused_pane(window).unwrap();
        ws.perform(Action::NewTab, right).unwrap();
        let last = ws.focused_pane(window).unwrap();
        // Replace the original shell. Its foreground name at save time controls restore.
        let run_sleep = |ws: &Workspace, pane| {
            ws.session(pane).unwrap().write(b"\n");
            let deadline = Instant::now() + Duration::from_secs(10);
            while !ws
                .session(pane)
                .unwrap()
                .foreground_process()
                .is_some_and(|p| p.name == "sleep")
            {
                assert!(
                    Instant::now() < deadline,
                    "sleep did not take the foreground"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        for pane in [first, right, other_pane] {
            run_sleep(&ws, pane);
        }
        ws.config.restore.skip = vec!["sleep".into()];
        let saved = |ws: &Workspace| {
            ws.save_session(&dir, true).unwrap();
            let text = std::fs::read_to_string(dir.join("session.toml")).unwrap();
            toml::from_str::<restore::SavedSession>(&text)
                .unwrap()
                .windows
        };
        let windows = saved(&ws);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].active_tab, 1);
        assert_eq!(windows[0].tabs.len(), 2);
        assert!(windows[0].tabs.iter().all(|tab| tab.nodes.len() == 1));
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            3,
            "two snapshots and the layout"
        );
        ws.set_pane_pinned(right, Some(true)).unwrap();
        assert!(saved(&ws)[0].pinned.is_none(), "skipped while pinned");
        ws.set_pane_pinned(right, Some(false)).unwrap();
        ws.set_pane_pinned(last, Some(true)).unwrap();
        // Keep only the pin in this window: it becomes a regular tab.
        run_sleep(&ws, split);
        let windows = saved(&ws);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].tabs.len(), 1);
        assert_eq!(windows[0].tabs[0].nodes.len(), 1);
        assert!(windows[0].pinned.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saves_on_quit_only_while_restore_is_on() {
        let dir = std::env::temp_dir().join(format!("pytty-quit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut ws, _) = workspace_running("read x");
        ws.open_window(None).unwrap();
        ws.save_to(Some(&dir)).unwrap();
        let saved = |name: &str| dir.join(name).exists();
        assert!(saved("session.toml"));
        assert!(!saved("pane-0.snapshot"), "contents are off by default");
        let (mut next, _) = workspace_running("read x");
        assert_eq!(next.restore_from(Some(&dir)).unwrap().len(), 1);

        // Turned off: nothing comes back, and quitting removes the old session.
        let mut config = Config::default();
        config.restore.enabled = false;
        let (mut off, _) = Workspace::new(config, Arc::new(|_| {}));
        assert!(off.restore_from(Some(&dir)).unwrap().is_empty());
        off.save_to(Some(&dir)).unwrap();
        assert!(!saved("session.toml"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn report(ws: &Workspace, pane: PaneId, state: &str) {
        ws.session(pane)
            .unwrap()
            .output_sink()
            .feed(format!("\x1b]7501;state={state}\x07").as_bytes());
    }

    fn tab_panes(ws: &Workspace, window: WindowId) -> Vec<PaneId> {
        ws.snapshot(window)
            .unwrap()
            .tabs
            .iter()
            .map(|t| t.focused)
            .collect()
    }

    fn set_order(ws: &mut Workspace, order: TabOrder) {
        let mut config = ws.config.clone();
        config.window.tab_order = order;
        ws.apply_config(Ok(config));
    }

    #[test]
    fn attention_groups_use_every_pane_and_keep_manual_order() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        let [b, c, d, e] = std::array::from_fn(|_| {
            ws.perform(Action::NewTab, a).unwrap();
            ws.focused_pane(window).unwrap()
        });
        ws.perform(Action::Split(Direction::Right), e).unwrap();
        let split = ws.focused_pane(window).unwrap();
        ws.focus_pane(a);
        ws.poll_events();
        for (pane, state) in [(d, "blocked"), (c, "error"), (b, "done"), (e, "blocked")] {
            report(&ws, pane, state);
        }
        assert!(
            !ws.poll_events()
                .contains(&WorkspaceEvent::LayoutChanged(window))
        );
        assert_eq!(tab_panes(&ws, window), [a, b, c, d, split]);

        set_order(&mut ws, TabOrder::Attention);
        assert_eq!(tab_panes(&ws, window), [d, split, c, b, a]);
        assert_eq!(ws.focused_pane(window), Some(a));
        ws.poll_events();

        report(&ws, e, "blocked:kind=permission");
        report(&ws, split, "done");
        report(&ws, a, "working:progress=50");
        assert!(
            !ws.poll_events()
                .contains(&WorkspaceEvent::LayoutChanged(window))
        );
        ws.perform(Action::SelectTab(1), a).unwrap();
        assert_eq!(ws.focused_pane(window), Some(d));

        report(&ws, e, "clear");
        ws.poll_events();
        assert_eq!(tab_panes(&ws, window), [d, c, b, split, a]);
        ws.key(b, &KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a"))
            .unwrap();
        ws.poll_events();
        assert_eq!(tab_panes(&ws, window), [d, c, split, a, b]);
        ws.close_pane(split);
        assert_eq!(tab_panes(&ws, window), [d, c, a, b, e]);
        set_order(&mut ws, TabOrder::Manual);
        assert_eq!(tab_panes(&ws, window), [a, b, c, d, e]);
        assert_eq!(ws.focused_pane(window), Some(d));
    }

    #[test]
    fn attention_resumes_after_drag_and_saves_the_users_moves() {
        let (mut ws, _) = workspace();
        let w = ws.open_window(None).unwrap();
        let a = ws.focused_pane(w).unwrap();
        ws.perform(Action::NewTab, a).unwrap();
        let b = ws.focused_pane(w).unwrap();
        ws.perform(Action::NewTab, a).unwrap();
        let c = ws.focused_pane(w).unwrap();
        for (tab, title) in ws.snapshot(w).unwrap().tabs.iter().zip(["a", "b", "c"]) {
            ws.set_tab_title(tab.id, Some(title.into()));
        }
        set_order(&mut ws, TabOrder::Attention);
        report(&ws, b, "done");
        ws.poll_events();
        assert_eq!(tab_panes(&ws, w), [b, a, c]);
        ws.focus_pane(a);
        ws.set_tab_dragging(w, true);
        report(&ws, c, "error");
        ws.poll_events();
        assert_eq!(tab_panes(&ws, w), [b, a, c]);

        let tab = ws.snapshot(w).unwrap().tabs[2].id;
        ws.move_tab_to(tab, Some(w), 1);
        assert_eq!(tab_panes(&ws, w), [b, c, a]);
        ws.set_tab_dragging(w, false);
        assert_eq!(tab_panes(&ws, w), [c, b, a]);
        assert_eq!(
            ws.focused_pane(w),
            Some(a),
            "moving an inactive tab keeps focus"
        );

        // Move b before c. They belong to different groups, so the change first shows
        // when the groups go away. Restore also uses that manual order and active id.
        ws.focus_pane(b);
        ws.perform(Action::MoveTab(-1), b).unwrap();
        assert_eq!(tab_panes(&ws, w), [c, b, a]);
        let dir = std::env::temp_dir().join(format!("pytty-tab-order-{}", std::process::id()));
        ws.save_session(&dir, false).unwrap();
        let (mut next, _) = workspace();
        let restored = next.restore_session(&dir).unwrap()[0];
        let snapshot = next.snapshot(restored).unwrap();
        assert_eq!(
            snapshot
                .tabs
                .iter()
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
        assert_eq!(snapshot.active_tab, 0);
        std::fs::remove_dir_all(dir).unwrap();

        ws.set_tab_dragging(w, true);
        set_order(&mut ws, TabOrder::Manual);
        assert_eq!(tab_panes(&ws, w), [c, b, a]);
        ws.set_tab_dragging(w, false);
        assert_eq!(tab_panes(&ws, w), [b, c, a]);
        assert_eq!(ws.focused_pane(w), Some(b));
    }

    #[test]
    fn moves_tabs_between_windows() {
        let (mut ws, _) = workspace();
        let a = ws.open_window(None).unwrap();
        let first = ws.focused_pane(a).unwrap();
        ws.perform(Action::NewTab, first).unwrap();
        let second = ws.focused_pane(a).unwrap();
        ws.perform(Action::NewTab, second).unwrap();
        let tabs: Vec<TabId> = ws.snapshot(a).unwrap().tabs.iter().map(|t| t.id).collect();
        let order = |ws: &Workspace, w| -> Vec<TabId> {
            ws.snapshot(w).unwrap().tabs.iter().map(|t| t.id).collect()
        };
        ws.poll_events();

        // Reorder within the window; the moved tab is selected.
        assert_eq!(ws.move_tab_to(tabs[2], Some(a), 0), Some(a));
        assert_eq!(order(&ws, a), vec![tabs[2], tabs[0], tabs[1]]);
        assert_eq!(ws.snapshot(a).unwrap().active_tab, 0);
        assert_eq!(ws.poll_events(), vec![WorkspaceEvent::LayoutChanged(a)]);

        // Drag out into a new window.
        let b = ws.move_tab_to(tabs[0], None, 0).unwrap();
        assert_ne!(a, b);
        assert_eq!(ws.window_of(first), Some(b));
        assert_eq!(ws.focused_pane(b), Some(first));
        let events = ws.poll_events();
        for expected in [
            WorkspaceEvent::WindowOpened(b),
            WorkspaceEvent::LayoutChanged(a),
            WorkspaceEvent::LayoutChanged(b),
        ] {
            assert!(events.contains(&expected), "{expected:?} in {events:?}");
        }

        // Merging its only tab back closes the new window.
        assert_eq!(ws.move_tab_to(tabs[0], Some(a), 99), Some(a));
        assert_eq!(ws.windows(), vec![a]);
        assert_eq!(ws.window_of(first), Some(a));
        assert_eq!(order(&ws, a).last(), Some(&tabs[0]));
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::WindowClosed(b)));
        assert!(events.contains(&WorkspaceEvent::LayoutChanged(a)));

        assert_eq!(ws.move_tab_to(TabId::new(), None, 0), None);
        assert_eq!(ws.move_tab_to(tabs[1], Some(WindowId::new()), 0), None);
        // Actions find moved panes in their new window.
        assert!(ws.perform(Action::CloseTab, first).unwrap());
        assert_eq!(ws.snapshot(a).unwrap().tabs.len(), 2);
    }

    #[test]
    fn renders_on_another_thread() {
        let (mut ws, notified) = workspace_running("printf 'drawn elsewhere'; read x");
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let handle = ws.session_handle(pane).unwrap();
        let render = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut frame = Frame::default();
            loop {
                let seen = notified.count();
                if handle.needs_render() {
                    handle.fill_frame(&mut frame).unwrap();
                    let line: String = frame.rows[0]
                        .cells
                        .iter()
                        .map(|c| c.text.as_str())
                        .collect();
                    if line.starts_with("drawn elsewhere") {
                        return true;
                    }
                }
                notified.wait_past(seen, deadline);
            }
        });
        assert!(render.join().unwrap());
        // Closing the pane hangs up the child even though the handle was shared.
        ws.close_pane(pane);
        assert!(ws.session(pane).is_none());
    }

    #[test]
    fn reload_config_applies_a_changed_scheme_file() {
        let dir = std::env::temp_dir().join(format!("pytty-reload-scheme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let scheme = dir.join("themes/mine.toml");
        std::fs::create_dir_all(scheme.parent().unwrap()).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[theme]\ndark = \"mine\"\n[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n",
        )
        .unwrap();
        std::fs::write(&scheme, "background = \"#010101\"\n").unwrap();
        let (mut ws, problems) = Workspace::load(Some(dir.join("config.toml")), Arc::new(|_| {}));
        assert!(problems.is_empty(), "{problems:?}");
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let background = |ws: &Workspace| ws.session(pane).unwrap().colors().background;
        assert_eq!(background(&ws), Rgb::new(1, 1, 1));
        ws.poll_events();

        std::fs::write(&scheme, "background = \"#020202\"\n").unwrap();
        assert!(ws.reload_config());

        assert_eq!(background(&ws), Rgb::new(2, 2, 2));
        let events = ws.poll_events();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkspaceEvent::ConfigReloaded { .. })),
            "{events:?}"
        );
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A reload applies the file without its faulty entries: a skipped entry gets its
    /// default, also when the previous file had a good value for it.
    #[test]
    fn a_reload_applies_the_rest_of_a_file_with_a_faulty_entry() {
        let dir = std::env::temp_dir().join(format!("pytty-reload-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[window]\ncolumns = 120\n[font]\nsize = 15\n").unwrap();
        let (mut ws, problems) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(ws.config().window.columns, 120);

        std::fs::write(
            &path,
            "[window]\ncolumns = \"wide\"\nrows = 40\n[font]\nsize = 16\n[hotkey]\nsize = 40\n",
        )
        .unwrap();
        assert!(ws.reload_config());

        let config = ws.config();
        assert_eq!(config.window.columns, Config::default().window.columns);
        assert_eq!(config.window.rows, 40);
        assert_eq!(config.font.size, 16.0);
        let warnings = ws.poll_events().into_iter().find_map(|event| match event {
            WorkspaceEvent::ConfigReloaded { warnings } => Some(warnings),
            _ => None,
        });
        let keys: Vec<_> = warnings
            .unwrap_or_default()
            .into_iter()
            .filter_map(|w| w.key)
            .collect();
        assert_eq!(keys, ["window.columns", "hotkey.size"]);
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The fix of the first problem of the banner writes the file and reports the problems
    /// that stay to every window. A fix of a file that changed since the report writes
    /// nothing and reads the file again.
    #[test]
    fn a_fix_of_a_config_problem_writes_the_file_and_reports_the_rest() {
        use crate::config::{BannerMore, ProblemBanner};
        let dir = std::env::temp_dir().join(format!("pytty-fix-problem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[hotkey]\nsize = 40\n\n[window]\ncolumns = \"wide\"\nrows = 30\n",
        )
        .unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let problems = ws.config_problems();
        assert_eq!(problems.len(), 2, "{problems:?}");
        let banner = ProblemBanner::of(&problems).unwrap();
        assert_eq!(banner.more, BannerMore::ShowProblems);
        let remove = banner.fix.unwrap();
        assert_eq!(remove.label, "Remove");

        ws.fix_config_problem(&remove).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[hotkey]\n\n[window]\ncolumns = \"wide\"\nrows = 30\n"
        );
        let warnings = ws.poll_events().into_iter().find_map(|event| match event {
            WorkspaceEvent::ConfigReloaded { warnings } => Some(warnings),
            _ => None,
        });
        let keys: Vec<_> = warnings
            .unwrap()
            .into_iter()
            .filter_map(|w| w.key)
            .collect();
        assert_eq!(keys, ["window.columns"]);
        let problems = ws.config_problems();
        let banner = ProblemBanner::of(&problems).unwrap();
        assert_eq!(banner.more, BannerMore::OpenConfiguration);
        let reset = banner.fix.unwrap();
        assert_eq!(reset.label, "Reset to the Default");

        // Another window applies the same fix again: the entry is gone.
        assert!(matches!(
            ws.fix_config_problem(&remove),
            Err(ConfigError::Changed)
        ));
        // Another program corrects the value before the click: pytty keeps it, reads the
        // file again, and the problem goes.
        let corrected = "[hotkey]\n\n[window]\ncolumns = 100\nrows = 30\n";
        std::fs::write(&path, corrected).unwrap();
        assert!(matches!(
            ws.fix_config_problem(&reset),
            Err(ConfigError::Changed)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), corrected);
        assert_eq!(ws.config().window.columns, 100);
        assert!(ws.config_problems().is_empty());
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `chord_use` and `sequence_owner` know the prefix, the first keys of sequences and
    /// the two spellings of a sequence of the prefix.
    #[test]
    fn the_uses_of_a_chord_and_the_owner_of_a_sequence() {
        let mut config = Config::default();
        config.keys.prefix = "ctrl+b".to_owned();
        for (key, action) in [("prefix+a", "copy"), ("ctrl+g t", "new_tab")] {
            config.keybindings.insert(key.to_owned(), action.to_owned());
        }
        let (ws, problems) = Workspace::new(config, Arc::new(|_| {}));
        assert!(problems.is_empty(), "{problems:?}");
        let chord = |text: &str| text.parse::<KeyChord>().unwrap();
        let sequence = |text: &str| text.parse::<KeySequence>().unwrap();
        assert_eq!(ws.chord_use(&chord("ctrl+b")), Some(ChordUse::Prefix));
        assert_eq!(
            ws.chord_use(&chord("ctrl+g")),
            Some(ChordUse::SequenceStart)
        );
        // The default shortcut of New Tab on this platform.
        let new_tab = if cfg!(target_os = "macos") {
            "super+t"
        } else {
            "ctrl+shift+t"
        };
        assert_eq!(
            ws.chord_use(&chord(new_tab)),
            Some(ChordUse::Action(Action::NewTab))
        );
        assert_eq!(ws.chord_use(&chord("ctrl+alt+y")), None);
        assert_eq!(ws.sequence_owner(&sequence("prefix+a")), Some(Action::Copy));
        assert_eq!(ws.sequence_owner(&sequence("ctrl+b a")), Some(Action::Copy));
        assert_eq!(
            ws.sequence_owner(&sequence("ctrl+g t")),
            Some(Action::NewTab)
        );
        assert_eq!(ws.sequence_owner(&sequence("ctrl+g u")), None);
    }

    /// A shortcut on the prefix key wins; the fix of its problem writes `prefix = ""`.
    #[test]
    fn the_fix_of_a_shortcut_on_the_prefix_turns_the_prefix_off() {
        let dir = std::env::temp_dir().join(format!("pytty-prefix-fix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let text = "[keys]\nprefix = \"ctrl+f\"\n\n[keybindings]\n\"ctrl+f\" = \"find\"\n";
        std::fs::write(&path, text).unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let ctrl_f: KeyChord = "ctrl+f".parse().unwrap();
        assert_eq!(ws.chord_use(&ctrl_f), Some(ChordUse::Action(Action::Find)));
        let problems = ws.config_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        let fix = problems[0].fix.clone().unwrap();
        assert_eq!(fix.label, "Turn the Prefix Off");

        ws.fix_config_problem(&fix).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[keys]\nprefix = \"\"\n\n[keybindings]\n\"ctrl+f\" = \"find\"\n"
        );
        assert!(ws.config_problems().is_empty());
        assert!(matches!(
            ws.fix_config_problem(&fix),
            Err(ConfigError::Changed)
        ));
        // A new prefix: the chord is the prefix again.
        ws.set_config("keys.prefix", ConfigValue::Text("ctrl+b".into()))
            .unwrap();
        let ctrl_b: KeyChord = "ctrl+b".parse().unwrap();
        assert_eq!(ws.chord_use(&ctrl_b), Some(ChordUse::Prefix));
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A config from before the default prefix gives `ctrl+f` to an action and has no
    /// `[keys]`: the fix adds `prefix = ""`, and the problem goes.
    #[test]
    fn the_fix_turns_the_default_prefix_off_in_a_file_without_keys() {
        let dir =
            std::env::temp_dir().join(format!("pytty-default-prefix-fix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[keybindings]\n\"ctrl+f\" = \"find\"\n").unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let ctrl_f: KeyChord = "ctrl+f".parse().unwrap();
        assert_eq!(ws.chord_use(&ctrl_f), Some(ChordUse::Action(Action::Find)));
        let problems = ws.config_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        let fix = problems[0].fix.clone().unwrap();
        assert_eq!(fix.label, "Turn the Prefix Off");

        ws.fix_config_problem(&fix).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[keys]\nprefix = \"\"\n"), "{text}");
        assert!(text.contains("\"ctrl+f\" = \"find\""), "{text}");
        assert!(ws.config_problems().is_empty());
        assert_eq!(ws.chord_use(&ctrl_f), Some(ChordUse::Action(Action::Find)));
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `"ctrl+f" = "unbind"` leaves the default prefix on: the problem has the fix that
    /// writes `prefix = ""`, and then the key goes to the program.
    #[test]
    fn the_fix_of_an_unbind_of_the_prefix_turns_the_prefix_off() {
        let dir =
            std::env::temp_dir().join(format!("pytty-unbind-prefix-fix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[keybindings]\n\"ctrl+f\" = \"unbind\"\n").unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let ctrl_f: KeyChord = "ctrl+f".parse().unwrap();
        assert_eq!(ws.chord_use(&ctrl_f), Some(ChordUse::Prefix));
        let problems = ws.config_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        let fix = problems[0].fix.clone().unwrap();
        assert_eq!(fix.label, "Turn the Prefix Off");

        ws.fix_config_problem(&fix).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("prefix = \"\""), "{text}");
        assert!(ws.config_problems().is_empty());
        assert_eq!(ws.chord_use(&ctrl_f), None);
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While the file has a syntax error, the banner and the problem list show only that
    /// error, without a fix: pytty reads none of the file.
    #[test]
    fn a_syntax_error_is_the_only_config_problem() {
        use crate::config::{BannerMore, ProblemBanner};
        let dir = std::env::temp_dir().join(format!("pytty-syntax-problem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[hotkey]\nsize = 40\n").unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        assert_eq!(ws.config_problems().len(), 1);
        std::fs::write(&path, "[hotkey]\nsize = 40\n[window\n").unwrap();
        assert!(ws.reload_config());
        let problems = ws.config_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].diagnostic.line, Some(3));
        assert_eq!(problems[0].fix, None);
        let banner = ProblemBanner::of(&problems).unwrap();
        assert_eq!(banner.more, BannerMore::OpenConfiguration);
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_config_uses_the_links_editor_when_one_is_set() {
        let dir = std::env::temp_dir().join(format!("pytty-open-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n",
        )
        .unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        ws.poll_events();

        assert!(ws.perform(Action::OpenConfig, pane).unwrap());
        let events = ws.poll_events();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkspaceEvent::OpenConfig(p) if *p == path)),
            "no editor: the system's handler opens it, {events:?}"
        );

        // This editor is missing: the failure shows that the core starts it.
        ws.set_config("links.editor", "/no/such/editor").unwrap();
        ws.poll_events();
        assert!(ws.perform(Action::OpenConfig, pane).unwrap());
        let events = ws.poll_events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                WorkspaceEvent::Pane {
                    pane: p,
                    event: Event::ProgramFailed { program, .. },
                } if *p == pane && program == "/no/such/editor"
            )),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, WorkspaceEvent::OpenConfig(_))),
            "{events:?}"
        );
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_and_revert_a_shortcut_in_the_config_file() {
        let dir = std::env::temp_dir().join(format!("pytty-set-shortcut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "# mine\n[keybindings]\n\"f5\" = \"copy\"\n").unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let new_tab = |ws: &Workspace| {
            ws.shortcuts()
                .into_iter()
                .find(|s| s.action == Action::NewTab)
                .unwrap()
        };
        let chord: KeyChord = "f5".parse().unwrap();
        assert_eq!(ws.shortcut_owner(&chord), Some(Action::Copy));
        // The default shortcut of New Tab on this platform, which the file must unbind.
        let default = if cfg!(target_os = "macos") {
            "super+t"
        } else {
            "ctrl+shift+t"
        };

        ws.set_shortcut(Action::NewTab, Some(chord)).unwrap();

        assert_eq!(ws.shortcut_owner(&chord), Some(Action::NewTab));
        assert_eq!(new_tab(&ws).chords, vec![chord]);
        assert!(new_tab(&ws).is_overridden());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("# mine\n[keybindings]\n\"{default}\" = \"unbind\"\nf5 = \"new_tab\"\n")
        );
        assert!(
            ws.poll_events()
                .iter()
                .any(|e| matches!(e, WorkspaceEvent::ConfigReloaded { .. }))
        );

        ws.revert_shortcut(Action::NewTab).unwrap();

        assert!(!new_tab(&ws).is_overridden());
        assert_eq!(ws.shortcut_owner(&chord), None);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# mine\n[keybindings]\n"
        );
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_panes_follow_a_renamed_or_deleted_profile() {
        let dir = std::env::temp_dir().join(format!("pytty-rename-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n\n[profiles.work]\nbadge = \"WORK\"\n",
        )
        .unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let spawn = SpawnOptions {
            profile: Some("work".into()),
            ..SpawnOptions::default()
        };
        let window = ws.open_window_with(None, &spawn).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        assert_eq!(ws.pane_badge(pane), Some("WORK"));

        ws.rename_profile("work", "office").unwrap();

        assert_eq!(ws.pane_profile(pane), Some("office"));
        assert_eq!(ws.pane_badge(pane), Some("WORK"));
        assert!(ws.config().profiles.contains_key("office"));

        ws.delete_profile("office").unwrap();

        assert_eq!(ws.pane_profile(pane), None);
        assert_eq!(ws.pane_badge(pane), None);
        assert!(ws.config().profiles.is_empty());
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opens_a_tab_or_a_window_with_a_profile() {
        let dir = std::env::temp_dir().join(format!("pytty-open-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n\n[profiles.\"My Work\"]\nbadge = \"WORK\"\n",
        )
        .unwrap();
        let (mut ws, _) = Workspace::load(Some(path.clone()), Arc::new(|_| {}));
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();

        // A tab of the window of the pane.
        assert!(
            ws.open_with_profile(Action::NewTab, Some(first), "My Work")
                .unwrap()
        );
        let tab = ws.focused_pane(window).unwrap();
        assert_ne!(tab, first);
        assert_eq!(ws.snapshot(window).unwrap().tabs.len(), 2);
        assert_eq!(ws.pane_profile(tab), Some("My Work"));
        assert_eq!(ws.pane_badge(tab), Some("WORK"));

        // A window.
        assert!(
            ws.open_with_profile(Action::NewWindow, Some(first), "My Work")
                .unwrap()
        );
        let windows = ws.windows();
        assert_eq!(windows.len(), 2);
        let pane = ws.focused_pane(windows[1]).unwrap();
        assert_eq!(ws.pane_profile(pane), Some("My Work"));

        // Without a pane, a tab is a window too.
        assert!(
            ws.open_with_profile(Action::NewTab, None, "My Work")
                .unwrap()
        );
        assert_eq!(ws.windows().len(), 3);

        // A profile that is gone (a menu not rebuilt yet), or another action: nothing.
        assert!(
            !ws.open_with_profile(Action::NewTab, Some(first), "gone")
                .unwrap()
        );
        assert!(
            !ws.open_with_profile(Action::Copy, Some(first), "My Work")
                .unwrap()
        );
        assert_eq!(ws.windows().len(), 3);
        assert_eq!(ws.snapshot(window).unwrap().tabs.len(), 2);
        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ids of each `WithdrawNotifications` among `events`.
    fn withdrawn(events: &[WorkspaceEvent]) -> Vec<Vec<NotificationId>> {
        events
            .iter()
            .filter_map(|event| match event {
                WorkspaceEvent::WithdrawNotifications(ids) => Some(ids.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn notifications_go_when_their_pane_comes_into_view() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.pane_in_view(first), "the focused pane of the key window");
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        assert!(!ws.pane_in_view(first), "its tab is not selected");
        assert!(ws.pane_in_view(second));

        // Two notifications of a pane in a tab that is not selected: one removal for both
        // when the user selects the tab.
        let ids = [first, first].map(|pane| ws.register_notification(pane).unwrap());
        assert_ne!(ids[0], ids[1], "each notification has its own id");
        ws.poll_events();
        let first_tab = ws.snapshot(window).unwrap().tabs[0].id;
        assert!(ws.select_tab(window, first_tab));
        assert_eq!(withdrawn(&ws.poll_events()), [ids.to_vec()]);

        // A window without the keyboard focus: its focused pane is not in view, also when
        // its tab is selected. The pane comes into view with the focus of the window.
        ws.set_window_focused(window, false);
        assert!(!ws.pane_in_view(first));
        let ids = [first, first].map(|pane| ws.register_notification(pane).unwrap());
        assert!(ws.focus_pane(second));
        assert!(withdrawn(&ws.poll_events()).is_empty());
        assert!(ws.focus_pane(first));
        assert!(withdrawn(&ws.poll_events()).is_empty());
        ws.set_window_focused(window, true);
        assert_eq!(withdrawn(&ws.poll_events()), [ids.to_vec()]);
        ws.set_window_focused(window, false);
        ws.set_window_focused(window, true);
        assert!(withdrawn(&ws.poll_events()).is_empty(), "removed only once");

        // A pane of a split comes into view when it gets the focus.
        assert!(ws.perform_id("split:right", first).unwrap());
        let id = ws.register_notification(first).unwrap();
        assert!(ws.focus_pane(first));
        assert_eq!(withdrawn(&ws.poll_events()), [vec![id]]);

        // The notifications go with the pane when its tab moves to a new window, and go
        // when that window takes the focus.
        assert!(ws.focus_pane(second));
        let ids = [first, first].map(|pane| ws.register_notification(pane).unwrap());
        ws.poll_events();
        let first_tab = ws.snapshot(window).unwrap().tabs[0].id;
        let moved = ws.move_tab_to(first_tab, None, 0).unwrap();
        assert_ne!(moved, window);
        assert_eq!(ws.focused_pane(moved), Some(first));
        assert_eq!(withdrawn(&ws.poll_events()), [ids.to_vec()]);
    }

    #[test]
    fn notifications_go_with_their_pane_and_at_quit() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        let ids = [first, first].map(|pane| ws.register_notification(pane).unwrap());
        ws.poll_events();
        ws.close_pane(first);
        assert_eq!(withdrawn(&ws.poll_events()), [ids.to_vec()]);
        assert_eq!(
            ws.register_notification(first),
            None,
            "a closed pane gets no notification"
        );

        // At quit the frontend takes the rest of every pane.
        ws.set_window_focused(window, false);
        assert!(ws.perform(Action::NewTab, second).unwrap());
        let third = ws.focused_pane(window).unwrap();
        let ids = [second, third, second].map(|pane| ws.register_notification(pane).unwrap());
        let mut taken = ws.take_notifications();
        taken.sort();
        assert_eq!(taken, ids);
        assert!(ws.take_notifications().is_empty());
        ws.set_window_focused(window, true);
        assert!(
            withdrawn(&ws.poll_events()).is_empty(),
            "taken notifications are forgotten"
        );
    }

    #[cfg(unix)]
    #[test]
    fn copy_last_command_copies_command_and_output_to_clipboard() {
        let (mut ws, _) = workspace();
        let spawn = SpawnOptions {
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "printf '\\033]133;A\\007$ \\033]133;B\\007uptime\\r\\n\\033]133;C\\007up 1 day\\r\\n\\033]133;D;0\\007\\033]133;A\\007$ \\033]133;B\\007'; read x".into(),
            ]),
            ..SpawnOptions::default()
        };
        let window = ws.open_window_with(None, &spawn).unwrap();
        let pane = ws.focused_pane(window).unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !ws.action_info(Action::CopyLastCommand, pane).enabled {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for OSC 133 marks"
            );
            ws.poll_events();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ws.poll_events();
        assert!(ws.perform(Action::CopyLastCommand, pane).unwrap());
        assert!(ws.poll_events().contains(&WorkspaceEvent::CopyToClipboard {
            text: "$ uptime\nup 1 day".into(),
            target: ClipboardTarget::Standard,
        }));
    }

    #[test]
    fn copy_last_command_is_disabled_without_a_command() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let info = ws.action_info(Action::CopyLastCommand, pane);
        assert!(!info.enabled);
        assert_eq!(info.unavailable, Some(Unavailable::NoLastCommand));
        assert!(!ws.perform(Action::CopyLastCommand, pane).unwrap());
    }

    #[test]
    fn font_size_actions_zoom_only_the_target_pane() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        ws.perform(Action::Split(Direction::Right), first).unwrap();
        let second = ws.focused_pane(window).unwrap();
        assert_ne!(first, second);
        let default = ws.config().font.size;

        ws.poll_events();
        assert!(ws.perform(Action::IncreaseFontSize, second).unwrap());
        assert_eq!(ws.pane_font_config(second).size, default + 1.0);
        assert_eq!(ws.pane_font_config(first).size, default);
        assert_eq!(
            ws.poll_events(),
            vec![WorkspaceEvent::PaneAppearanceChanged { pane: second }]
        );

        assert!(ws.perform(Action::DecreaseFontSize, first).unwrap());
        assert_eq!(ws.pane_font_config(first).size, default - 1.0);
        assert_eq!(ws.pane_font_config(second).size, default + 1.0);

        assert!(ws.perform(Action::ResetFontSize, second).unwrap());
        assert_eq!(ws.pane_font_config(second).size, default);
        assert_eq!(ws.pane_font_config(first).size, default - 1.0);
        assert!(
            !ws.perform(Action::ResetFontSize, second).unwrap(),
            "already at default size"
        );
    }

    #[test]
    fn tab_titles_show_dirname_first_then_command() {
        let home = Path::new("/home/me");
        let repo = Path::new("/home/me/Projects/pytty");

        assert_eq!(format_tab_title(None, Some(home), ""), "pytty");
        assert_eq!(format_tab_title(None, Some(home), "vim"), "vim");
        assert_eq!(format_tab_title(Some(repo), Some(home), ""), "pytty");
        assert_eq!(
            format_tab_title(Some(repo), Some(home), "~/Projects/pytty"),
            "pytty"
        );
        assert_eq!(
            format_tab_title(Some(repo), Some(home), "/home/me/Projects/pytty"),
            "pytty"
        );
        assert_eq!(
            format_tab_title(Some(repo), Some(home), "me@host:~/Projects/pytty"),
            "pytty"
        );
        assert_eq!(format_tab_title(Some(repo), Some(home), "a"), "pytty: a");
        assert_eq!(
            format_tab_title(Some(repo), Some(home), "agy"),
            "pytty: agy"
        );
        assert_eq!(
            format_tab_title(Some(repo), Some(home), "pytty: build"),
            "pytty: build"
        );
        assert_eq!(format_tab_title(Some(home), Some(home), "~"), "~");
        assert_eq!(format_tab_title(Some(home), Some(home), "a"), "~: a");
        assert_eq!(
            format_tab_title(Some(Path::new("/")), Some(home), "ls"),
            "/: ls"
        );
    }

    #[test]
    fn split_tab_title_separates_dirname_and_program_title() {
        let home = Path::new("/home/me");
        let repo = Path::new("/home/me/Projects/cluster-beacon");

        assert_eq!(
            split_tab_title(None, Some(home), ""),
            ("pytty".into(), None)
        );
        assert_eq!(
            split_tab_title(None, Some(home), "vim"),
            ("vim".into(), None)
        );
        assert_eq!(
            split_tab_title(Some(repo), Some(home), ""),
            ("cluster-beacon".into(), None)
        );
        assert_eq!(
            split_tab_title(Some(repo), Some(home), "me@host:~/Projects/cluster-beacon"),
            ("cluster-beacon".into(), None)
        );
        assert_eq!(
            split_tab_title(Some(repo), Some(home), "Cluster-beacon PR review"),
            (
                "cluster-beacon".into(),
                Some("Cluster-beacon PR review".into())
            )
        );
        assert_eq!(
            split_tab_title(Some(repo), Some(home), "cluster-beacon: build"),
            ("cluster-beacon".into(), Some("build".into()))
        );
        assert_eq!(
            split_tab_title(Some(repo), Some(home), "cluster-beacon:"),
            ("cluster-beacon".into(), None)
        );
        assert_eq!(
            split_tab_title(Some(repo), Some(home), "cluster-beacon refactor"),
            (
                "cluster-beacon".into(),
                Some("cluster-beacon refactor".into())
            )
        );
        assert_eq!(
            split_tab_title(Some(home), Some(home), "Claude Code"),
            ("~".into(), Some("Claude Code".into()))
        );
    }

    #[test]
    fn new_tab_splits_with_configured_ratio_and_focuses_first_pane() {
        let (mut ws, _) = workspace();
        ws.config.window.new_tab_split = NewTabSplit::Right;
        ws.config.window.new_tab_split_ratio = 0.6;
        let window = ws.open_window(None).unwrap();
        let initial = ws.focused_pane(window).unwrap();

        assert!(ws.perform(Action::NewTab, initial).unwrap());

        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(snapshot.tabs.len(), 2);
        let tab = &snapshot.tabs[1];
        let bounds = Rect::new(0.0, 0.0, 1000.0, 600.0);
        let rects = ws.tab_rects(tab.id, bounds, 0.0, 24.0).unwrap();
        assert_eq!(rects.panes.len(), 2);
        assert_eq!(
            tab.focused, rects.panes[0].pane,
            "focus starts in the first pane"
        );
        assert!(
            (rects.panes[0].rect.width - 600.0).abs() < 1.0,
            "left width {}",
            rects.panes[0].rect.width
        );
        assert!(
            (rects.panes[1].rect.width - 400.0).abs() < 1.0,
            "right width {}",
            rects.panes[1].rect.width
        );
    }

    #[test]
    fn new_tab_with_explicit_command_does_not_auto_split() {
        let (mut ws, _) = workspace();
        ws.config.window.new_tab_split = NewTabSplit::Right;
        let window = ws.open_window(None).unwrap();
        let initial = ws.focused_pane(window).unwrap();

        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), "read x".into()]),
            ..SpawnOptions::default()
        };
        assert!(ws.perform_with(Action::NewTab, initial, &spawn).unwrap());

        let snapshot = ws.snapshot(window).unwrap();
        let rects = ws
            .tab_rects(
                snapshot.tabs[1].id,
                Rect::new(0.0, 0.0, 1000.0, 600.0),
                0.0,
                24.0,
            )
            .unwrap();
        assert_eq!(rects.panes.len(), 1);
    }

    #[test]
    fn action_title_and_palette_reflect_keep_programs_mode() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();

        assert!(!ws.keeps_programs());
        assert_eq!(ws.action_title(Action::Quit), "Quit");
        assert_eq!(
            ws.action_title(Action::QuitAndEndPrograms),
            "Quit and End Programs"
        );
        assert_eq!(ws.action_info(Action::Quit, pane).title, "Quit");
        let palette_off = ws.palette_items("quit");
        assert!(palette_off.iter().any(|item| item.id == "action:quit"));
        assert!(
            !palette_off
                .iter()
                .any(|item| item.id == "action:quit_and_end_programs"),
            "redundant when Quit already ends programs: {palette_off:?}"
        );

        let dir =
            std::env::temp_dir().join(format!("pytty-keep-programs-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let bin = dir.join("tyttyy");
        std::fs::write(&bin, b"").unwrap();
        let prev = std::env::var_os("PYTTY_TYTTYY");
        unsafe {
            std::env::set_var("PYTTY_TYTTYY", &bin);
        }
        ws.enable_local_tyttyy();
        match prev {
            Some(v) => unsafe { std::env::set_var("PYTTY_TYTTYY", v) },
            None => unsafe { std::env::remove_var("PYTTY_TYTTYY") },
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ws.keeps_programs());
        assert_eq!(ws.action_title(Action::Quit), "Quit (Keep Programs)");
        assert_eq!(
            ws.action_info(Action::Quit, pane).title,
            "Quit (Keep Programs)"
        );
        let palette_on = ws.palette_items("quit");
        let quit = palette_on
            .iter()
            .find(|item| item.id == "action:quit")
            .unwrap();
        let end = palette_on
            .iter()
            .find(|item| item.id == "action:quit_and_end_programs")
            .unwrap();
        assert_eq!(quit.title, "Quit (Keep Programs)");
        assert_eq!(quit.subtitle, "Application");
        assert_eq!(end.title, "Quit and End Programs");
        assert_eq!(end.subtitle, "Application");
    }

    #[test]
    fn close_prompt_formats_duplicates_and_keep_programs_guidance() {
        let seven_agy: Vec<String> = vec!["agy".into(); 7];
        let close_win =
            format_close_prompt(Platform::Linux, Action::CloseWindow, &seven_agy, 7, true);
        assert_eq!(close_win.action, Action::CloseWindow);
        assert_eq!(close_win.heading, "Close Window?");
        assert_eq!(close_win.confirm, "Close Window");
        assert_eq!(
            close_win.body,
            "7 programs are still running: agy. Closing this window will end them. To quit pytty without ending programs, use Quit (Keep Programs)."
        );

        let close_win_off =
            format_close_prompt(Platform::Linux, Action::CloseWindow, &seven_agy, 7, false);
        assert_eq!(
            close_win_off.body,
            "7 programs are still running: agy. Closing this window will end them."
        );

        let mixed: Vec<String> = ["agy", "agy", "agy", "agy", "agy", "codex"]
            .into_iter()
            .map(String::from)
            .collect();
        let end_all =
            format_close_prompt(Platform::Linux, Action::QuitAndEndPrograms, &mixed, 6, true);
        assert_eq!(end_all.action, Action::QuitAndEndPrograms);
        assert_eq!(end_all.heading, "Quit and End Programs?");
        assert_eq!(end_all.confirm, "Quit and End");
        assert_eq!(
            end_all.body,
            "6 programs are still running: agy (5), codex. This will end them. Use Quit (Keep Programs) to leave them running."
        );

        let plain_quit =
            format_close_prompt(Platform::Linux, Action::Quit, &["vim".into()], 1, false);
        assert_eq!(plain_quit.heading, "Quit pytty?");
        assert_eq!(plain_quit.confirm, "Quit");
        assert_eq!(
            plain_quit.body,
            "1 program is still running: vim. Quitting will end it."
        );

        let close_space = format_close_prompt(
            Platform::Linux,
            Action::CloseSpace,
            &["vim".into(), "top".into()],
            2,
            true,
        );
        assert_eq!(close_space.heading, "Close Space?");
        assert_eq!(close_space.confirm, "Close Space");
        assert_eq!(
            close_space.body,
            "2 programs are still running: vim, top. Closing this space will end them."
        );
        let mac = format_close_prompt(Platform::MacOs, Action::CloseSpace, &[], 1, false);
        assert_eq!(mac.heading, "Close this space?");

        let close_tab = format_close_prompt(Platform::Linux, Action::CloseTab, &[], 2, true);
        assert_eq!(close_tab.heading, "Close Tab?");
        assert_eq!(close_tab.confirm, "Close Tab");
        assert_eq!(
            close_tab.body,
            "2 programs are still running. Closing this tab will end them."
        );

        let many: Vec<String> = ["a", "b", "c", "d", "e", "f", "g"]
            .into_iter()
            .map(String::from)
            .collect();
        let close_pane = format_close_prompt(Platform::Linux, Action::ClosePane, &many, 7, true);
        assert_eq!(close_pane.heading, "Close Pane?");
        assert_eq!(close_pane.confirm, "Close Pane");
        assert_eq!(
            close_pane.body,
            "7 programs are still running: a, b, c, d, e, and 2 more. Closing this pane will end them."
        );

        // macOS Apple HIG copy (and smoke test expectations).
        let mac_pane = format_close_prompt(
            Platform::MacOs,
            Action::ClosePane,
            &["sleep".into()],
            1,
            false,
        );
        assert_eq!(mac_pane.heading, "Close this pane?");
        assert_eq!(
            mac_pane.body,
            "sleep is still running. Closing this pane will end it."
        );
        let mac_quit =
            format_close_prompt(Platform::MacOs, Action::Quit, &["sleep".into()], 1, false);
        assert_eq!(mac_quit.heading, "Quit PyTTY?");
        assert_eq!(
            mac_quit.body,
            "sleep is still running. Quitting will end it."
        );
        let mac_end =
            format_close_prompt(Platform::MacOs, Action::QuitAndEndPrograms, &mixed, 6, true);
        assert_eq!(mac_end.heading, "Quit PyTTY and end programs?");
        assert_eq!(
            mac_end.body,
            "6 programs are still running: agy (5), codex. This will end them. Use Quit PyTTY (Keep Programs) to leave them running."
        );
    }

    #[test]
    fn move_tab_to_first_and_last_moves_targeted_tab() {
        let (mut ws, _) = workspace();
        let w = ws.open_window(None).unwrap();
        let a = ws.focused_pane(w).unwrap();
        assert_eq!(
            ws.action_info(Action::MoveTabToFirst, a).unavailable,
            Some(Unavailable::OneTab)
        );
        assert!(!ws.perform(Action::MoveTabToFirst, a).unwrap());

        ws.perform(Action::NewTab, a).unwrap();
        let b = ws.focused_pane(w).unwrap();
        ws.perform(Action::NewTab, b).unwrap();
        let c = ws.focused_pane(w).unwrap();
        let panes = |ws: &Workspace| -> Vec<PaneId> {
            ws.snapshot(w)
                .unwrap()
                .tabs
                .iter()
                .map(|t| t.focused)
                .collect()
        };
        assert_eq!(panes(&ws), [a, b, c]);
        assert_eq!(ws.focused_pane(w), Some(c));

        // Active tab c moves to first, then back to last.
        assert!(ws.perform(Action::MoveTabToFirst, c).unwrap());
        assert_eq!(panes(&ws), [c, a, b]);
        assert!(!ws.perform(Action::MoveTabToFirst, c).unwrap());
        assert!(ws.perform(Action::MoveTabToLast, c).unwrap());
        assert_eq!(panes(&ws), [a, b, c]);
        assert!(!ws.perform(Action::MoveTabToLast, c).unwrap());

        // Inactive tab b moves to first or last while focus stays on c.
        assert!(ws.perform(Action::MoveTabToFirst, b).unwrap());
        assert_eq!(panes(&ws), [b, a, c]);
        assert_eq!(ws.focused_pane(w), Some(c));
        assert!(ws.perform(Action::MoveTabToLast, b).unwrap());
        assert_eq!(panes(&ws), [a, c, b]);
        assert_eq!(ws.focused_pane(w), Some(c));
    }

    #[test]
    fn composer_state_is_per_pane_and_dropped_on_pane_close() {
        let (mut ws, _) = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        ws.perform(Action::Split(Direction::Right), first).unwrap();
        let second = ws.focused_pane(window).unwrap();
        assert_ne!(first, second);
        ws.poll_events();

        ws.perform(Action::ToggleComposer, first).unwrap();
        assert_eq!(
            ws.poll_events(),
            vec![WorkspaceEvent::ToggleComposer { pane: first }]
        );

        ws.set_composer_open(first, true);
        ws.set_composer_draft(first, "line one\nline two".into());
        assert!(ws.composer_open(first));
        assert!(ws.action_info(Action::ToggleComposer, first).checked);
        assert_eq!(ws.composer_draft(first), "line one\nline two");
        assert!(!ws.composer_open(second));
        assert!(!ws.action_info(Action::ToggleComposer, second).checked);
        assert_eq!(ws.composer_draft(second), "");

        // Closing keeps the draft; reopening sees it again.
        ws.set_composer_open(first, false);
        assert!(!ws.composer_open(first));
        assert_eq!(ws.composer_draft(first), "line one\nline two");

        // Closing the pane permanently forgets its draft and open state.
        ws.config.window.undo_close_seconds = 0;
        ws.perform(Action::ClosePaneNow, first).unwrap();
        assert!(!ws.composer_open(first));
        assert_eq!(ws.composer_draft(first), "");
    }

    #[test]
    fn composer_send_clears_draft_closes_and_runs_multiline_command() {
        let dir = std::env::temp_dir().join(format!("pytty-composer-send-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("sent.txt");
        let spawn = SpawnOptions {
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "IFS= read -r a; IFS= read -r b; printf '%s|%s' \"$a\" \"$b\" > \"$1\"; sleep 2"
                    .into(),
                "sh".into(),
                marker.to_string_lossy().into_owned(),
            ]),
            ..SpawnOptions::default()
        };
        let (mut ws, _) = workspace();
        let window = ws.open_window_with(None, &spawn).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        ws.set_composer_open(pane, true);
        ws.set_composer_draft(pane, "first line\nsecond line".into());
        ws.send_composer(pane, "first line\nsecond line", true)
            .unwrap();
        assert!(!ws.composer_open(pane));
        assert_eq!(ws.composer_draft(pane), "");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(contents) = std::fs::read_to_string(&marker)
                && contents == "first line|second line"
            {
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!(
            "composed output did not arrive at child: {:?}",
            std::fs::read_to_string(&marker)
        );
    }
}
