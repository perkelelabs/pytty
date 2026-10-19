//! kukka's shared core: sessions (PTY + terminal state + IO threads), frame building,
//! configuration, themes, keyboard shortcuts and the tab/split layout model. Everything
//! that is not platform UI lives here so every frontend behaves the same.
//!
//! See `docs/core-api.md` for how a frontend drives it.

pub mod action;
pub mod config;
mod frame;
pub mod layout;
pub mod session;
pub mod theme;
pub mod workspace;

pub use action::{Action, Direction, KeyBindings, KeyChord, Platform};
pub use config::{
    Appearance, Config, ConfigDiagnostic, ConfigError, ConfigFile, ConfigOption, ConfigValue,
    ConfigWatcher, OptionKind,
};
pub use kukka_frame as frame_types;
pub use kukka_frame::Frame;
pub use kukka_pty::ExitStatus;
pub use kukka_vt::{
    CellPoint, ClipboardTarget, CursorStyle, GridSize, KeyAction, KeyCode, KeyEvent, Mods,
    MouseAction, MouseButton, MouseEvent, MouseShape, OptionAsAlt, Progress, Scroll, Scrollbar,
    SearchCase, SearchQuery, SearchStatus, SemanticMark,
};
pub use layout::{
    Axis, Closed, DividerRect, LayoutNode, LayoutNodeKind, LayoutRects, Node, PaneId, PaneRect,
    Rect, SplitId, Tab, TabId, TabSnapshot, WindowId, WindowLayout,
};
pub use session::{
    Cwd, Error, Event, MouseOutcome, PasteOutcome, Result, Session, SessionConfig, Wakeup,
};
pub use theme::Theme;
pub use workspace::{ActionInfo, Notifier, Notify, WindowSnapshot, Workspace, WorkspaceEvent};
