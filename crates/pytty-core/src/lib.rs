//! pytty's shared core: sessions (PTY + terminal state + IO threads), frame building,
//! configuration, themes, keyboard shortcuts and the tab/split layout model. Everything
//! that is not platform UI lives here so every frontend behaves the same.
//!
//! See `docs/core-api.md` for how a frontend drives it.

pub mod action;
mod background;
mod badge;
pub mod cluster;
pub mod config;
pub mod diagnostics;
pub mod editors;
mod frame;
pub mod hotkey_frame;
pub mod import;
pub mod layout;
pub mod link_programs;
pub mod links;
pub mod menu_bar;
mod message_jump;
pub mod palette;
mod path_kinds;
pub mod predictive_echo;
mod scroll_glide;
pub mod session;
pub mod shell_integration;
pub mod shell_quote;
pub mod shortcuts;
pub mod status;
pub mod theme;
mod timestamps;
mod tmux;
pub mod triggers;
pub mod update;
pub mod usb;
pub mod window_placement;
pub mod workspace;

pub use action::{
    Action, Binding, Direction, KeyBindings, KeyChord, KeySequence, ParseBindingError, Platform,
    ProfileSendBindings, SendBinding, SendKind, SendScope, SequenceKey, Shortcut,
};
pub use config::{
    AgentsScope, AgentsSort, Appearance, Config, ConfigDiagnostic, ConfigError, ConfigFile,
    ConfigOption, ConfigValue, ConfigWatcher, HostConfig, MenuBarMode, NewTabSplit, OptionKind,
    PaneContext, PaneTitleBars, SidebarShow, TabOrder,
};
pub use diagnostics::{
    ActivePhase, DiagnosticsSnapshot, Op, OpSnapshot, PaneDiagnostics, ProcessMetrics, StallEvent,
};
pub use layout::{
    Axis, Closed, DividerRect, LayoutNode, LayoutNodeKind, LayoutRects, Node, PaneId, PaneRect,
    Pinned, PinnedRects, Rect, Space, SpaceId, SplitId, Tab, TabId, TabPlace, TabRef, TabSnapshot,
    WindowId, WindowLayout, ZoomRoot,
};
pub use links::{Hit, LinkAction, LinkRule, LinkRules, LinkTarget};
pub use palette::{PaletteError, PaletteItem, PaletteKind};
pub use predictive_echo::PredictiveEcho;
pub use pytty_frame as frame_types;
pub use pytty_frame::Frame;
#[cfg(unix)]
pub use pytty_pty::tyttyy::{SessionLifecycle, SessionSummary};
pub use pytty_pty::{ExitStatus, ProcessInfo, spawn_detached};
pub use pytty_vt::{
    AccessibilityText, BlockedKind, CellPoint, ClipboardTarget, CopyModeKey, CursorStyle, GridSize,
    KeyAction, KeyCode, KeyEvent, MatchPreview, Mods, MouseAction, MouseButton, MouseEvent,
    MouseShape, OptionAsAlt, ProgramState, ProgramStatusReport, Progress, ScreenPoint, Scroll,
    Scrollbar, SearchCase, SearchCover, SearchQuery, SearchStatus, SemanticMark, TermColors,
};
pub use session::{
    Cwd, Error, Event, FrameReader, MouseOutcome, PasteOutcome, RemoteHost, Result,
    SELECTION_AUTOSCROLL_INTERVAL, SelectionRange, Session, SessionConfig, Wakeup,
};
pub use shortcuts::{
    SendBindingInfo, ShortcutInfo, ShortcutOverlayGroup, ShortcutOverlayItem,
    filter_shortcuts_overlay, layout_overlay_columns, overlay_column_count,
};
pub use status::{PaneStatus, ProgramRecord};
pub use theme::{Theme, ThemePreview};
pub use workspace::{
    ActionInfo, ActivityEntry, ActivityGroup, AgentIcon, AgentPane, AgentPaneRow, AgentPaneState,
    AgentsHeading, AgentsListRow, AppUi, Broadcast, ChordUse, ClosePrompt, CloseRequest,
    CloseRequestId, FileLink, FileToSend, InsertPath, MachineLink, MachineRow, MigrationReport,
    NotificationId, Notifier, Notify, OpenedTab, OwnMachine, PaneMatches, PaneScope,
    PathCompletion, PathItem, PathItemKind, PathList, ProjectIcon, SIDEBAR_SPLIT_DEFAULT,
    SIDEBAR_SPLIT_MAX, SIDEBAR_SPLIT_MIN, SIDEBAR_WIDTH, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN,
    STATE_CONTRAST, SavedSession, SessionBackend, SidebarItem, SidebarLook, SidebarNavigation,
    SpaceSnapshot, SpawnOptions, TabMoveState, TmuxCells, Unavailable, WindowFrame, WindowSnapshot,
    WindowSpaces, Workspace, WorkspaceEvent, default_state_dir,
};
