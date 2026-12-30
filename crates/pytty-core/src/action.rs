//! Actions the user can trigger, and the keyboard shortcuts bound to them. Frontends look up
//! each key event with [`KeyBindings::lookup`] before sending it to the session, and use
//! [`KeyBindings::chord_for`] to show shortcuts in menus.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use pytty_vt::{KeyAction, KeyCode, KeyEvent, Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    const NAMES: [(&'static str, Direction); 4] = [
        ("left", Direction::Left),
        ("right", Direction::Right),
        ("up", Direction::Up),
        ("down", Direction::Down),
    ];

    /// The config-file spelling: `left`, `right`, `up` or `down`.
    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(_, d)| *d == self)
            .map_or("left", |(name, _)| name)
    }

    /// The direction [`Direction::name`] spells.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, d)| *d)
    }
}

/// Something a shortcut, menu item or command palette entry can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    NewWindow,
    /// Last in the tab bar.
    NewTab,
    /// First in the tab bar.
    NewTabAtStart,
    ClosePane,
    /// Close the pane without asking, also when a program still runs in it.
    ClosePaneNow,
    CloseTab,
    CloseWindow,
    /// Reopen the most recently closed pane, tab or window while its undo timeout lasts.
    UndoClose,
    /// Split the focused pane; the new pane goes in this direction.
    Split(Direction),
    FocusPane(Direction),
    FocusNextPane,
    FocusPreviousPane,
    /// Go back to the pane that had the focus before, in any tab or window.
    FocusLastPane,
    /// Go to the first pane of the agents list in the `priority` order, whatever order the
    /// list shows, also in another window. Repeated presses cycle through agent panes in
    /// priority order.
    FirstAgent,
    /// Go to the next pane of the agents list, also in another window.
    NextAgent,
    /// Go to the previous pane of the agents list, also in another window.
    PreviousAgent,
    /// Move the focused pane's edge in this direction by one step.
    ResizePane(Direction),
    EqualizePanes,
    ToggleZoom,
    /// Zoom the split that holds the zoom root (or the focused pane), so that the panes of
    /// that group show; at the root of the tab, show all panes.
    ZoomPaneGroup,
    /// Show the pane in every tab of its window, docked at a window edge (toggles).
    PinPane,
    NextTab,
    PreviousTab,
    /// 1-based; 0 selects the last tab.
    SelectTab(u8),
    /// Move the current tab left (negative) or right.
    MoveTab(i8),
    /// Move the current tab to the first position in its space.
    MoveTabToFirst,
    /// Move the current tab to the last position in its space.
    MoveTabToLast,
    /// A new space after the other spaces of the window, with one tab as `new_tab` makes.
    NewSpace,
    /// Close all tabs of the space of the pane. The last space closes its window.
    CloseSpace,
    NextSpace,
    PreviousSpace,
    /// Show the next machine of the sidebar, with the space that the window showed there last.
    NextMachine,
    PreviousMachine,
    /// 1-based.
    SelectSpace(u8),
    /// Move the space on screen up (negative) or down in the list of spaces.
    MoveSpace(i8),
    /// Ask for a name of the space of the pane.
    RenameSpace,
    /// Move the current tab to the space with this number (1-based).
    MoveTabToSpace(u8),
    /// Show or hide the sidebar of the window, whatever the number of spaces.
    ToggleSidebar,
    /// Sort the agents list of the window by priority or by spaces, whatever
    /// `[sidebar] agents_sort` says.
    ToggleAgentsSort,
    /// Navigation mode: the keyboard selects a space or an agent pane in the sidebar.
    NavigateSidebar,
    Copy,
    /// Copy the last command and its output to the clipboard (OSC 133).
    CopyLastCommand,
    Paste,
    /// Paste the primary selection (X11/Wayland).
    PasteSelection,
    /// Paste the clipboard as one argument, quoted for the shell.
    PasteEscaped,
    /// Pick a file of the shell's folder in a list at the cursor, and type its path.
    InsertPath,
    /// Toggle the multi-line composer at the bottom of the terminal area.
    ToggleComposer,
    SelectAll,
    Find,
    FindNext,
    FindPrevious,
    /// Open the underlined link, or the selection when it is a URL or an existing file.
    OpenLink,
    ScrollLineUp,
    ScrollLineDown,
    ScrollPageUp,
    ScrollPageDown,
    ScrollToTop,
    ScrollToBottom,
    /// Jump to the shell prompt before (negative) or after the viewport.
    ScrollToPrompt(i8),
    /// Select the output of the last command (OSC 133).
    SelectLastOutput,
    ClearScrollback,
    ResetTerminal,
    IncreaseFontSize,
    DecreaseFontSize,
    ResetFontSize,
    ToggleFullscreen,
    OpenConfig,
    ReloadConfig,
    /// The settings window.
    Preferences,
    /// The list of keyboard shortcuts.
    ShowShortcuts,
    /// The multi-column keybindings reference overlay (`prefix+?`).
    ShowShortcutsOverlay,
    /// Search and run actions by name.
    CommandPalette,
    /// Find in every pane of every window.
    FindGlobally,
    /// The panes that need the user, failed, finished or work, in all windows.
    ShowActivity,
    /// Show or hide the hotkey window.
    ToggleHotkeyWindow,
    /// Import settings from another terminal: iTerm2's on macOS, Windows Terminal's on
    /// Windows.
    ImportSettings,
    /// Typing in a pane of the tab on screen goes to every pane of that tab, or broadcasting
    /// stops when the pane is in a group (toggles). Held down, its shortcut opens a chooser
    /// of the wider scopes.
    BroadcastToggle,
    /// Typing in any pane goes to every pane of every window (toggles).
    BroadcastAll,
    /// Typing in a pane of the window goes to every pane of the window, its pinned panes
    /// too (toggles).
    BroadcastWindow,
    /// The other tabs of the window join the group, or leave it to the tab (toggles).
    BroadcastOtherTabs,
    /// The window's pinned panes join the group, or leave it (toggles).
    BroadcastPinned,
    /// Typing in a pane of the tab goes to every pane of the tab (toggles).
    BroadcastTab,
    /// Add the pane to (or take it out of) the panes typing goes to together.
    BroadcastPane,
    /// Only this pane's typing goes to its group; the others just receive (toggles).
    BroadcastSource,
    /// Typing goes to one pane again.
    BroadcastOff,
    /// Select with the keyboard, vim style (toggles).
    CopyMode,
    /// Show when each row was written (toggles).
    ToggleTimestamps,
    /// Quit. With `[restore] processes` the programs in the panes keep running for the next
    /// launch.
    Quit,
    /// Quit and end the programs in every pane, also with `[restore] processes`.
    QuitAndEndPrograms,
    /// Quit and start the newer installed build of pytty: the windows come back, and with
    /// `[restore] processes` the programs in the panes keep running. Only while a newer
    /// build is installed (`Workspace::update_waits`).
    RelaunchToUpdate,
    /// Send the key of the prefix (`[keys] prefix`) to the program, as if no prefix were
    /// set: the key event of the last prefix press again, and to the broadcast group too.
    SendPrefix,
    /// Removes a default binding in the config file.
    Unbind,
}

impl Action {
    /// Actions without arguments: config name and menu title.
    const SIMPLE: &'static [(&'static str, Action, &'static str)] = &[
        ("new_window", Action::NewWindow, "New Window"),
        ("new_tab", Action::NewTab, "New Tab"),
        (
            "new_tab_at_start",
            Action::NewTabAtStart,
            "New Tab at Start",
        ),
        ("close_pane", Action::ClosePane, "Close Pane"),
        (
            "close_pane_now",
            Action::ClosePaneNow,
            "Close Pane Without Asking",
        ),
        ("close_tab", Action::CloseTab, "Close Tab"),
        ("close_window", Action::CloseWindow, "Close Window"),
        ("undo_close", Action::UndoClose, "Undo Close"),
        ("focus_next_pane", Action::FocusNextPane, "Next Pane"),
        (
            "focus_previous_pane",
            Action::FocusPreviousPane,
            "Previous Pane",
        ),
        (
            "focus_last_pane",
            Action::FocusLastPane,
            "Last Focused Pane",
        ),
        ("first_agent", Action::FirstAgent, "First Agent by Priority"),
        ("next_agent", Action::NextAgent, "Next Agent"),
        ("previous_agent", Action::PreviousAgent, "Previous Agent"),
        ("equalize_panes", Action::EqualizePanes, "Equalize Panes"),
        ("toggle_zoom", Action::ToggleZoom, "Zoom Pane"),
        ("zoom_pane_group", Action::ZoomPaneGroup, "Zoom Pane Group"),
        ("pin_pane", Action::PinPane, "Show Pane in All Tabs"),
        ("next_tab", Action::NextTab, "Next Tab"),
        ("previous_tab", Action::PreviousTab, "Previous Tab"),
        (
            "move_tab_to_first",
            Action::MoveTabToFirst,
            "Move Tab to First",
        ),
        (
            "move_tab_to_last",
            Action::MoveTabToLast,
            "Move Tab to Last",
        ),
        ("new_space", Action::NewSpace, "New Space"),
        ("close_space", Action::CloseSpace, "Close Space"),
        ("next_space", Action::NextSpace, "Next Space"),
        ("previous_space", Action::PreviousSpace, "Previous Space"),
        ("next_machine", Action::NextMachine, "Next Machine"),
        (
            "previous_machine",
            Action::PreviousMachine,
            "Previous Machine",
        ),
        ("rename_space", Action::RenameSpace, "Rename Space"),
        ("toggle_sidebar", Action::ToggleSidebar, "Show Sidebar"),
        (
            "toggle_agents_sort",
            Action::ToggleAgentsSort,
            "Sort Agents by Priority",
        ),
        (
            "navigate_sidebar",
            Action::NavigateSidebar,
            "Navigate Sidebar",
        ),
        ("copy", Action::Copy, "Copy"),
        (
            "copy_last_command",
            Action::CopyLastCommand,
            "Copy Last Command and Output",
        ),
        ("paste", Action::Paste, "Paste"),
        ("paste_selection", Action::PasteSelection, "Paste Selection"),
        ("paste_escaped", Action::PasteEscaped, "Paste Escaped"),
        ("insert_path", Action::InsertPath, "Insert Path"),
        ("toggle_composer", Action::ToggleComposer, "Composer"),
        ("select_all", Action::SelectAll, "Select All"),
        ("copy_mode", Action::CopyMode, "Copy Mode"),
        ("find", Action::Find, "Find"),
        ("find_next", Action::FindNext, "Find Next"),
        ("find_previous", Action::FindPrevious, "Find Previous"),
        ("open_link", Action::OpenLink, "Open Link"),
        (
            "select_last_output",
            Action::SelectLastOutput,
            "Select Output of Last Command",
        ),
        ("scroll_line_up", Action::ScrollLineUp, "Scroll Up One Line"),
        (
            "scroll_line_down",
            Action::ScrollLineDown,
            "Scroll Down One Line",
        ),
        ("scroll_page_up", Action::ScrollPageUp, "Scroll Up One Page"),
        (
            "scroll_page_down",
            Action::ScrollPageDown,
            "Scroll Down One Page",
        ),
        ("scroll_to_top", Action::ScrollToTop, "Scroll to Top"),
        (
            "scroll_to_bottom",
            Action::ScrollToBottom,
            "Scroll to Bottom",
        ),
        (
            "clear_scrollback",
            Action::ClearScrollback,
            "Clear Scrollback",
        ),
        ("reset_terminal", Action::ResetTerminal, "Reset Terminal"),
        // iTerm2's names: a verb tells what the item does.
        (
            "increase_font_size",
            Action::IncreaseFontSize,
            "Make Text Bigger",
        ),
        (
            "decrease_font_size",
            Action::DecreaseFontSize,
            "Make Text Smaller",
        ),
        (
            "reset_font_size",
            Action::ResetFontSize,
            "Make Text Normal Size",
        ),
        (
            "toggle_timestamps",
            Action::ToggleTimestamps,
            "Show Timestamps",
        ),
        (
            "toggle_fullscreen",
            Action::ToggleFullscreen,
            "Toggle Full Screen",
        ),
        ("open_config", Action::OpenConfig, "Open Configuration"),
        ("preferences", Action::Preferences, "Settings"),
        (
            "import_settings",
            Action::ImportSettings,
            "Import Settings from Another Terminal...",
        ),
        (
            "show_shortcuts",
            Action::ShowShortcuts,
            "Keyboard Shortcuts",
        ),
        (
            "show_shortcuts_overlay",
            Action::ShowShortcutsOverlay,
            "Shortcuts Overlay",
        ),
        ("command_palette", Action::CommandPalette, "Command Palette"),
        ("find_globally", Action::FindGlobally, "Find in All Panes"),
        ("show_activity", Action::ShowActivity, "Activity"),
        (
            "toggle_hotkey_window",
            Action::ToggleHotkeyWindow,
            "Hotkey Window",
        ),
        (
            "reload_config",
            Action::ReloadConfig,
            "Reload Configuration",
        ),
        (
            "broadcast_toggle",
            Action::BroadcastToggle,
            "Broadcast Input",
        ),
        (
            "broadcast_other_tabs",
            Action::BroadcastOtherTabs,
            "Broadcast Input Also to Other Tabs of Window",
        ),
        (
            "broadcast_pinned",
            Action::BroadcastPinned,
            "Broadcast Input Also to Pinned Panes",
        ),
        (
            "broadcast_all",
            Action::BroadcastAll,
            "Broadcast Input to All Panes in All Windows",
        ),
        (
            "broadcast_window",
            Action::BroadcastWindow,
            "Broadcast Input to All Panes in Window",
        ),
        (
            "broadcast_tab",
            Action::BroadcastTab,
            "Broadcast Input to All Panes in Tab",
        ),
        (
            "broadcast_pane",
            Action::BroadcastPane,
            "Broadcast Input to This Pane",
        ),
        (
            "broadcast_source",
            Action::BroadcastSource,
            "Broadcast Input Only From This Pane",
        ),
        (
            "broadcast_off",
            Action::BroadcastOff,
            "Stop Broadcasting Input",
        ),
        ("quit", Action::Quit, "Quit"),
        (
            "quit_and_end_programs",
            Action::QuitAndEndPrograms,
            "Quit and End Programs",
        ),
        (
            "relaunch_to_update",
            Action::RelaunchToUpdate,
            "Relaunch to Update",
        ),
        ("send_prefix", Action::SendPrefix, "Send Prefix Key"),
        ("unbind", Action::Unbind, "Unbind"),
    ];

    /// Every action a menu, palette or shortcut can trigger, grouped for menus (window,
    /// tab, pane, edit, find, view, app). Parametrised actions appear once per useful
    /// argument.
    pub fn all() -> Vec<Action> {
        use Direction::{Down, Left, Right, Up};
        let mut all = vec![
            Action::NewWindow,
            Action::NewTab,
            Action::NewTabAtStart,
            Action::Split(Right),
            Action::Split(Down),
            Action::Split(Left),
            Action::Split(Up),
            Action::ClosePane,
            Action::ClosePaneNow,
            Action::CloseTab,
            Action::CloseWindow,
            Action::UndoClose,
            Action::NextTab,
            Action::PreviousTab,
            Action::MoveTab(-1),
            Action::MoveTab(1),
            Action::MoveTabToFirst,
            Action::MoveTabToLast,
        ];
        all.extend((1..=9).map(Action::SelectTab));
        all.push(Action::SelectTab(0));
        all.extend([
            Action::NewSpace,
            Action::CloseSpace,
            Action::RenameSpace,
            Action::NextSpace,
            Action::PreviousSpace,
            Action::NextMachine,
            Action::PreviousMachine,
            Action::MoveSpace(-1),
            Action::MoveSpace(1),
        ]);
        all.extend((1..=9).map(Action::SelectSpace));
        all.extend((1..=9).map(Action::MoveTabToSpace));
        all.push(Action::ToggleSidebar);
        all.push(Action::ToggleAgentsSort);
        all.push(Action::NavigateSidebar);
        all.extend([
            Action::FocusPane(Left),
            Action::FocusPane(Right),
            Action::FocusPane(Up),
            Action::FocusPane(Down),
            Action::FocusNextPane,
            Action::FocusPreviousPane,
            Action::FocusLastPane,
            Action::FirstAgent,
            Action::NextAgent,
            Action::PreviousAgent,
            Action::ResizePane(Left),
            Action::ResizePane(Right),
            Action::ResizePane(Up),
            Action::ResizePane(Down),
            Action::EqualizePanes,
            Action::ToggleZoom,
            Action::ZoomPaneGroup,
            Action::PinPane,
            Action::BroadcastToggle,
            Action::BroadcastAll,
            Action::BroadcastWindow,
            Action::BroadcastTab,
            Action::BroadcastOtherTabs,
            Action::BroadcastPinned,
            Action::BroadcastPane,
            Action::BroadcastSource,
            Action::BroadcastOff,
            Action::Copy,
            Action::CopyLastCommand,
            Action::Paste,
            Action::PasteSelection,
            Action::PasteEscaped,
            Action::InsertPath,
            Action::ToggleComposer,
            Action::SelectAll,
            Action::CopyMode,
            Action::Find,
            Action::FindNext,
            Action::FindPrevious,
            Action::OpenLink,
            Action::ScrollLineUp,
            Action::ScrollLineDown,
            Action::ScrollPageUp,
            Action::ScrollPageDown,
            Action::ScrollToTop,
            Action::ScrollToBottom,
            Action::ScrollToPrompt(-1),
            Action::ScrollToPrompt(1),
            Action::SelectLastOutput,
            Action::ClearScrollback,
            Action::ResetTerminal,
            Action::SendPrefix,
            Action::IncreaseFontSize,
            Action::DecreaseFontSize,
            Action::ResetFontSize,
            Action::ToggleTimestamps,
            Action::ToggleFullscreen,
            Action::OpenConfig,
            Action::ReloadConfig,
            Action::Preferences,
            Action::ImportSettings,
            Action::ShowShortcuts,
            Action::ShowShortcutsOverlay,
            Action::CommandPalette,
            Action::FindGlobally,
            Action::ShowActivity,
            Action::ToggleHotkeyWindow,
            Action::Quit,
            Action::QuitAndEndPrograms,
            Action::RelaunchToUpdate,
        ]);
        all
    }

    /// Whether a held shortcut performs the action again on every key repeat. Moving step
    /// by step within what is on screen does (scrolling, a divider, the font size, the
    /// focus, the next match, the place of a tab or a space); everything else acts once per
    /// press: a held key must not flip a toggle back and forth, open a row of tabs, run
    /// through the tabs, paste again and again or keep selecting the tab that is selected.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Action::FocusPane(_)
                | Action::FocusNextPane
                | Action::FocusPreviousPane
                | Action::FirstAgent
                | Action::ResizePane(_)
                | Action::MoveTab(_)
                | Action::MoveSpace(_)
                | Action::PasteSelection
                | Action::FindNext
                | Action::FindPrevious
                | Action::ScrollLineUp
                | Action::ScrollLineDown
                | Action::ScrollPageUp
                | Action::ScrollPageDown
                | Action::ScrollToPrompt(_)
                | Action::IncreaseFontSize
                | Action::DecreaseFontSize
                | Action::SendPrefix
        )
    }

    /// Whether the action is one of the space actions: it runs only where the frontend
    /// shows spaces ([`crate::Workspace::set_shows_spaces`]).
    pub fn needs_spaces(self) -> bool {
        matches!(
            self,
            Action::NewSpace
                | Action::CloseSpace
                | Action::NextSpace
                | Action::PreviousSpace
                | Action::SelectSpace(_)
                | Action::MoveSpace(_)
                | Action::RenameSpace
                | Action::MoveTabToSpace(_)
                | Action::ToggleSidebar
                | Action::ToggleAgentsSort
                | Action::NavigateSidebar
        ) || self.needs_machines()
    }

    /// Whether the action is one of the machine actions: it runs only where the frontend shows
    /// machines ([`crate::Workspace::set_shows_machines`]).
    pub fn needs_machines(self) -> bool {
        matches!(self, Action::NextMachine | Action::PreviousMachine)
    }

    /// The stable id: the config-file spelling, e.g. `split:right`. Same as `to_string`.
    pub fn id(self) -> String {
        self.to_string()
    }

    /// Menu title in English, e.g. "Split Right".
    pub fn title(self) -> String {
        if let Some((_, _, title)) = Self::SIMPLE.iter().find(|(_, a, _)| *a == self) {
            return (*title).to_owned();
        }
        let dir = |d: Direction| match d {
            Direction::Left => "Left",
            Direction::Right => "Right",
            Direction::Up => "Up",
            Direction::Down => "Down",
        };
        match self {
            Action::Split(d) => format!("Split {}", dir(d)),
            Action::FocusPane(d) => format!("Focus Pane {}", dir(d)),
            Action::ResizePane(d) => format!("Resize Pane {}", dir(d)),
            Action::SelectTab(0) => "Select Last Tab".to_owned(),
            Action::SelectTab(n) => format!("Select Tab {n}"),
            Action::MoveTab(n) if n < 0 => "Move Tab Left".to_owned(),
            Action::MoveTab(_) => "Move Tab Right".to_owned(),
            Action::SelectSpace(n) => format!("Select Space {n}"),
            Action::MoveSpace(n) if n < 0 => "Move Space Up".to_owned(),
            Action::MoveSpace(_) => "Move Space Down".to_owned(),
            Action::MoveTabToSpace(n) => format!("Move Tab to Space {n}"),
            Action::ScrollToPrompt(-1) => "Previous Prompt".to_owned(),
            Action::ScrollToPrompt(1) => "Next Prompt".to_owned(),
            Action::ScrollToPrompt(n) => format!("Jump {n} Prompts"),
            _ => unreachable!("simple actions are listed in Action::SIMPLE"),
        }
    }
}

impl fmt::Display for Action {
    /// The config-file spelling, e.g. `split:right` or `select_tab:3`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some((name, ..)) = Self::SIMPLE.iter().find(|(_, a, _)| a == self) {
            return f.write_str(name);
        }
        match self {
            Action::Split(dir) => write!(f, "split:{}", dir.name()),
            Action::FocusPane(dir) => write!(f, "focus_pane:{}", dir.name()),
            Action::ResizePane(dir) => write!(f, "resize_pane:{}", dir.name()),
            Action::SelectTab(n) => write!(f, "select_tab:{n}"),
            Action::MoveTab(n) => write!(f, "move_tab:{n}"),
            Action::SelectSpace(n) => write!(f, "select_space:{n}"),
            Action::MoveSpace(n) => write!(f, "move_space:{n}"),
            Action::MoveTabToSpace(n) => write!(f, "move_tab_to_space:{n}"),
            Action::ScrollToPrompt(n) => write!(f, "scroll_to_prompt:{n}"),
            _ => unreachable!("simple actions are listed in Action::SIMPLE"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unknown action `{0}`")]
pub struct ParseActionError(String);

impl FromStr for Action {
    type Err = ParseActionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseActionError(s.to_owned());
        let (name, arg) = match s.split_once(':') {
            Some((name, arg)) => (name.trim(), Some(arg.trim())),
            None => (s.trim(), None),
        };
        let direction = || arg.and_then(Direction::from_name).ok_or_else(err);
        // The number of a space starts at 1.
        let space = |n: &str| n.parse().ok().filter(|n| *n > 0).ok_or_else(err);
        Ok(match (name, arg) {
            ("split", _) => Action::Split(direction()?),
            ("focus_pane", _) => Action::FocusPane(direction()?),
            ("resize_pane", _) => Action::ResizePane(direction()?),
            ("select_tab", Some(n)) => Action::SelectTab(n.parse().map_err(|_| err())?),
            ("move_tab", Some(n)) => Action::MoveTab(n.parse().map_err(|_| err())?),
            ("select_space", Some(n)) => Action::SelectSpace(space(n)?),
            ("move_space", Some(n)) => Action::MoveSpace(n.parse().map_err(|_| err())?),
            ("move_tab_to_space", Some(n)) => Action::MoveTabToSpace(space(n)?),
            ("scroll_to_prompt", Some(n)) => Action::ScrollToPrompt(n.parse().map_err(|_| err())?),
            (name, None) => Self::SIMPLE
                .iter()
                .find(|(n, ..)| *n == name)
                .map(|(_, a, _)| *a)
                .ok_or_else(err)?,
            _ => return Err(err()),
        })
    }
}

/// What a send-to-terminal keybinding sends (iTerm2's three send actions, ADR 0036).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SendKind {
    /// `send_escape:<value>`: sends `0x1b` followed by the literal UTF-8 bytes of `<value>`.
    Escape,
    /// `send_text:<value>`: sends UTF-8 bytes of `<value>`, decoding `\n`, `\r`, `\t`, `\e`,
    /// `\0`, `\xHH`, and `\\`.
    Text,
    /// `send_hex:<value>`: sends raw bytes written as space-separated hex values.
    Hex,
}

impl SendKind {
    pub const ALL: [SendKind; 3] = [SendKind::Escape, SendKind::Text, SendKind::Hex];

    /// The config-file prefix before `:`.
    pub fn prefix(self) -> &'static str {
        match self {
            SendKind::Escape => "send_escape",
            SendKind::Text => "send_text",
            SendKind::Hex => "send_hex",
        }
    }

    /// English display label for settings windows.
    pub fn title(self) -> &'static str {
        match self {
            SendKind::Escape => "Send Escape Sequence",
            SendKind::Text => "Send Text",
            SendKind::Hex => "Send Hex Code",
        }
    }

    /// The kind [`SendKind::prefix`] spells.
    pub fn from_prefix(prefix: &str) -> Option<Self> {
        match prefix {
            "send_escape" => Some(SendKind::Escape),
            "send_text" => Some(SendKind::Text),
            "send_hex" => Some(SendKind::Hex),
            _ => None,
        }
    }
}

/// When a [`SendBinding`] intercepts the key instead of passing it to the terminal encoder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SendScope {
    /// Active in every terminal screen and keyboard mode (the default for user entries).
    #[default]
    Always,
    /// Active only on the primary screen while kitty keyboard flags are off (`primary:`
    /// prefix, and the built-in `ctrl+left` / `ctrl+right` defaults).
    PrimaryScreen,
}

/// A keybinding payload that writes bytes directly to the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendBinding {
    pub kind: SendKind,
    /// The text after `:`, kept for display and config round-trip.
    pub value: String,
    /// Pre-decoded bytes ready to write to the PTY.
    pub bytes: Vec<u8>,
    pub scope: SendScope,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ParseBindingError(pub String);

impl SendBinding {
    /// Validate and decode `value` for `kind` and `scope`.
    pub fn new(
        kind: SendKind,
        value: impl Into<String>,
        scope: SendScope,
    ) -> Result<Self, ParseBindingError> {
        let value = value.into();
        let bytes = decode_send_value(kind, &value)?;
        Ok(Self {
            kind,
            value,
            bytes,
            scope,
        })
    }

    /// Human-readable description for conflict dialogs and rows, e.g. `Send Escape Sequence "b"`.
    pub fn summary(&self) -> String {
        format!("{} \"{}\"", self.kind.title(), self.value)
    }

    /// Uppercase space-separated hex preview of the decoded bytes, e.g. `1B 62`.
    pub fn hex_preview(&self) -> String {
        self.bytes
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl fmt::Display for SendBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.scope == SendScope::PrimaryScreen {
            f.write_str("primary:")?;
        }
        write!(f, "{}:{}", self.kind.prefix(), self.value)
    }
}

impl FromStr for SendBinding {
    type Err = ParseBindingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (scope, rest) = match s.strip_prefix("primary:") {
            Some(rest) => (SendScope::PrimaryScreen, rest),
            None => (SendScope::Always, s),
        };
        let (prefix, value) = rest.split_once(':').ok_or_else(|| {
            ParseBindingError(format!(
                "invalid send binding `{s}`: expected `send_escape:`, `send_text:` or `send_hex:`"
            ))
        })?;
        let kind = SendKind::from_prefix(prefix).ok_or_else(|| {
            if scope == SendScope::PrimaryScreen {
                ParseBindingError(format!(
                    "`{s}`: `primary:` applies only to `send_escape:`, `send_text:` or `send_hex:`"
                ))
            } else {
                ParseBindingError(format!("unknown send binding `{s}`"))
            }
        })?;
        SendBinding::new(kind, value, scope)
    }
}

fn decode_send_value(kind: SendKind, value: &str) -> Result<Vec<u8>, ParseBindingError> {
    match kind {
        SendKind::Escape => {
            if value.is_empty() {
                return Err(ParseBindingError(
                    "`send_escape:` requires at least one character".to_owned(),
                ));
            }
            let mut bytes = Vec::with_capacity(1 + value.len());
            bytes.push(0x1b);
            bytes.extend_from_slice(value.as_bytes());
            Ok(bytes)
        }
        SendKind::Text => {
            if value.is_empty() {
                return Err(ParseBindingError(
                    "`send_text:` requires at least one character".to_owned(),
                ));
            }
            decode_send_text(value)
        }
        SendKind::Hex => decode_send_hex(value),
    }
}

fn decode_send_text(value: &str) -> Result<Vec<u8>, ParseBindingError> {
    let mut out = Vec::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('n') => out.push(b'\n'),
            Some('r') => out.push(b'\r'),
            Some('t') => out.push(b'\t'),
            Some('e') => out.push(0x1b),
            Some('0') => out.push(0x00),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let Some(h1) = chars.next() else {
                    return Err(ParseBindingError(
                        "`send_text:` has incomplete `\\x` escape (expected two hex digits)"
                            .to_owned(),
                    ));
                };
                let Some(h2) = chars.next() else {
                    return Err(ParseBindingError(format!(
                        "`send_text:` has incomplete `\\x{h1}` escape (expected two hex digits)"
                    )));
                };
                let hex = format!("{h1}{h2}");
                let byte = u8::from_str_radix(&hex, 16).map_err(|_| {
                    ParseBindingError(format!("`send_text:` has invalid hex escape `\\x{hex}`"))
                })?;
                out.push(byte);
            }
            Some(other) => {
                return Err(ParseBindingError(format!(
                    "`send_text:` has unknown escape `\\{other}`; use \\n, \\r, \\t, \\e, \\0, \\xHH or \\\\"
                )));
            }
            None => {
                return Err(ParseBindingError(
                    "`send_text:` ends with a lone `\\`; use `\\\\` for a literal backslash"
                        .to_owned(),
                ));
            }
        }
    }
    Ok(out)
}

fn decode_send_hex(value: &str) -> Result<Vec<u8>, ParseBindingError> {
    let mut out = Vec::new();
    for token in value.split_whitespace() {
        let hex = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .unwrap_or(token);
        if hex.is_empty() || hex.len() > 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ParseBindingError(format!(
                "`send_hex:` has invalid hex byte `{token}` (expected 1 or 2 hex digits, optionally prefixed with `0x`)"
            )));
        }
        let byte = u8::from_str_radix(hex, 16).map_err(|_| {
            ParseBindingError(format!("`send_hex:` has invalid hex byte `{token}`"))
        })?;
        out.push(byte);
    }
    if out.is_empty() {
        return Err(ParseBindingError(
            "`send_hex:` requires at least one hex byte".to_owned(),
        ));
    }
    Ok(out)
}

/// What a `[keybindings]` entry binds a shortcut to: a built-in app [`Action`] or a
/// [`SendBinding`] that writes bytes to the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    Action(Action),
    Send(SendBinding),
}

impl Binding {
    pub fn is_unbind(&self) -> bool {
        matches!(self, Binding::Action(Action::Unbind))
    }

    pub fn as_action(&self) -> Option<Action> {
        match self {
            Binding::Action(action) => Some(*action),
            Binding::Send(_) => None,
        }
    }

    pub fn as_send(&self) -> Option<&SendBinding> {
        match self {
            Binding::Send(send) => Some(send),
            Binding::Action(_) => None,
        }
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Binding::Action(action) => action.fmt(f),
            Binding::Send(send) => send.fmt(f),
        }
    }
}

impl FromStr for Binding {
    type Err = ParseBindingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.starts_with("primary:")
            || s.starts_with("send_escape:")
            || s.starts_with("send_text:")
            || s.starts_with("send_hex:")
        {
            return s.parse::<SendBinding>().map(Binding::Send);
        }
        s.parse::<Action>()
            .map(Binding::Action)
            .map_err(|e| ParseBindingError(e.to_string()))
    }
}

/// Per-profile send-to-terminal bindings (`[profiles.<name>.keybindings]`).
/// `None` for a chord means explicit `unbind` (disables global/default send bindings for
/// that chord in panes using this profile).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileSendBindings {
    chords: HashMap<KeyChord, Option<SendBinding>>,
    order: Vec<KeyChord>,
}

impl ProfileSendBindings {
    pub fn bind(&mut self, chord: KeyChord, binding: Option<SendBinding>) {
        if self.chords.insert(chord, binding).is_none() {
            self.order.push(chord);
        }
    }

    /// Look up `event` in this profile's overrides: `None` if not listed, `Some(None)` if
    /// explicitly unbound, `Some(Some(binding))` if bound to send bytes.
    pub fn lookup(&self, event: &KeyEvent) -> Option<Option<&SendBinding>> {
        KeyBindings::event_chords(event)
            .find_map(|chord| self.chords.get(&chord).map(Option::as_ref))
    }

    pub fn binding_for(&self, chord: &KeyChord) -> Option<Option<&SendBinding>> {
        self.chords.get(chord).map(Option::as_ref)
    }

    pub fn iter(&self) -> impl Iterator<Item = (KeyChord, Option<&SendBinding>)> + '_ {
        self.order
            .iter()
            .filter_map(|chord| Some((*chord, self.chords.get(chord)?.as_ref())))
    }

    pub fn is_empty(&self) -> bool {
        self.chords.is_empty()
    }
}

/// The key part of a shortcut: a character in the current layout, or a named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Lowercase character the key types without modifiers.
    Char(char),
    Code(KeyCode),
}

/// A shortcut: modifiers (Shift, Ctrl, Alt, Super only) plus a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub mods: Mods,
    pub key: Key,
}

const NAMED_KEYS: &[(&str, Key)] = &[
    ("enter", Key::Code(KeyCode::Enter)),
    ("return", Key::Code(KeyCode::Enter)),
    ("tab", Key::Code(KeyCode::Tab)),
    ("escape", Key::Code(KeyCode::Escape)),
    ("esc", Key::Code(KeyCode::Escape)),
    ("backspace", Key::Code(KeyCode::Backspace)),
    ("delete", Key::Code(KeyCode::Delete)),
    ("insert", Key::Code(KeyCode::Insert)),
    ("home", Key::Code(KeyCode::Home)),
    ("end", Key::Code(KeyCode::End)),
    ("page_up", Key::Code(KeyCode::PageUp)),
    ("page_down", Key::Code(KeyCode::PageDown)),
    ("up", Key::Code(KeyCode::ArrowUp)),
    ("down", Key::Code(KeyCode::ArrowDown)),
    ("left", Key::Code(KeyCode::ArrowLeft)),
    ("right", Key::Code(KeyCode::ArrowRight)),
    ("space", Key::Char(' ')),
    ("plus", Key::Char('+')),
    ("minus", Key::Char('-')),
    ("equal", Key::Char('=')),
    ("comma", Key::Char(',')),
    ("period", Key::Char('.')),
    ("slash", Key::Char('/')),
    ("backslash", Key::Char('\\')),
    ("bracket_left", Key::Char('[')),
    ("bracket_right", Key::Char(']')),
    ("grave", Key::Char('`')),
    ("backquote", Key::Char('`')),
    ("section", Key::Char('§')),
];

const MOD_NAMES: &[(&str, Mods)] = &[
    ("shift", Mods::SHIFT),
    ("ctrl", Mods::CTRL),
    ("control", Mods::CTRL),
    ("alt", Mods::ALT),
    ("opt", Mods::ALT),
    ("option", Mods::ALT),
    ("super", Mods::SUPER),
    ("cmd", Mods::SUPER),
    ("command", Mods::SUPER),
    ("win", Mods::SUPER),
];

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid shortcut `{0}`")]
pub struct ParseChordError(String);

impl FromStr for KeyChord {
    type Err = ParseChordError;

    /// `cmd+shift+t`, `ctrl+alt+left`, `f11`, `ctrl+plus`. Write the key as typed without
    /// Shift (`cmd+shift+]`, not `cmd+}`).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseChordError(s.to_owned());
        let lower = s.trim().to_lowercase();
        // A trailing "+" is the plus key itself ("ctrl++").
        let (mods_part, key_part) = match lower.strip_suffix("++") {
            Some(rest) => (rest, "+"),
            None => lower.rsplit_once('+').unwrap_or(("", lower.as_str())),
        };
        let mut mods = Mods::empty();
        for name in mods_part.split('+').filter(|n| !n.is_empty()) {
            let (_, m) = MOD_NAMES.iter().find(|(n, _)| *n == name).ok_or_else(err)?;
            mods |= *m;
        }
        let key = parse_key(key_part).ok_or_else(err)?;
        Ok(KeyChord { mods, key })
    }
}

fn parse_key(name: &str) -> Option<Key> {
    if let Some((_, key)) = NAMED_KEYS.iter().find(|(n, _)| *n == name) {
        return Some(*key);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=24).contains(&n)
    {
        return KeyCode::from_w3c(&format!("F{n}")).map(Key::Code);
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(Key::Char(c)),
        _ => None,
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, m) in [
            ("ctrl", Mods::CTRL),
            ("alt", Mods::ALT),
            ("shift", Mods::SHIFT),
            ("super", Mods::SUPER),
        ] {
            if self.mods.contains(m) {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            Key::Char(c) => match NAMED_KEYS.iter().find(|(_, k)| *k == Key::Char(c)) {
                Some((name, _)) => f.write_str(name),
                None => write!(f, "{c}"),
            },
            Key::Code(code) => match NAMED_KEYS.iter().find(|(_, k)| *k == Key::Code(code)) {
                Some((name, _)) => f.write_str(name),
                None => f.write_str(&code.w3c().to_lowercase()),
            },
        }
    }
}

impl KeyChord {
    /// How the platform writes this shortcut in menus: `⌃⌥⇧⌘T` on macOS, `Ctrl+Shift+T`
    /// elsewhere.
    pub fn label(&self, platform: Platform) -> String {
        let mac = platform == Platform::MacOs;
        let mods: &[(Mods, &str)] = if mac {
            &[
                (Mods::CTRL, "\u{2303}"),
                (Mods::ALT, "\u{2325}"),
                (Mods::SHIFT, "\u{21e7}"),
                (Mods::SUPER, "\u{2318}"),
            ]
        } else {
            &[
                (Mods::CTRL, "Ctrl+"),
                (Mods::ALT, "Alt+"),
                (Mods::SHIFT, "Shift+"),
                (Mods::SUPER, "Super+"),
            ]
        };
        let mut label: String = mods
            .iter()
            .filter(|(m, _)| self.mods.contains(*m))
            .map(|(_, name)| *name)
            .collect();
        label.push_str(&self.key_label(mac));
        label
    }

    fn key_label(&self, mac: bool) -> String {
        let named = |code: KeyCode| -> Option<(&str, &str)> {
            Some(match code {
                KeyCode::Enter => ("\u{21a9}", "Enter"),
                KeyCode::Tab => ("\u{21e5}", "Tab"),
                KeyCode::Escape => ("\u{238b}", "Esc"),
                KeyCode::Backspace => ("\u{232b}", "Backspace"),
                KeyCode::Delete => ("\u{2326}", "Delete"),
                KeyCode::ArrowLeft => ("\u{2190}", "Left"),
                KeyCode::ArrowRight => ("\u{2192}", "Right"),
                KeyCode::ArrowUp => ("\u{2191}", "Up"),
                KeyCode::ArrowDown => ("\u{2193}", "Down"),
                KeyCode::PageUp => ("\u{21de}", "Page Up"),
                KeyCode::PageDown => ("\u{21df}", "Page Down"),
                KeyCode::Home => ("\u{2196}", "Home"),
                KeyCode::End => ("\u{2198}", "End"),
                KeyCode::Insert => ("Insert", "Insert"),
                _ => return None,
            })
        };
        match self.key {
            Key::Char(' ') => "Space".to_owned(),
            Key::Char(c) => c.to_uppercase().collect(),
            Key::Code(code) => match named(code) {
                Some((symbol, word)) => (if mac { symbol } else { word }).to_owned(),
                None => code.w3c().to_owned(),
            },
        }
    }

    /// True when the shortcut takes a key that programs in the terminal need: a key that
    /// types text without Ctrl, Alt or Super (`a`, `shift+a`, `space`), or a plain Enter,
    /// Tab, arrow or other named key. Function keys and Shift with a named key
    /// (`shift+page_up`) do not block typing. A settings window refuses these shortcuts.
    pub fn blocks_typing(&self) -> bool {
        if self.mods.intersects(Mods::CTRL | Mods::ALT | Mods::SUPER) {
            return false;
        }
        match self.key {
            Key::Char(_) => true,
            Key::Code(code) => self.mods.is_empty() && !is_function_key(code),
        }
    }

    /// The shortcut a key press makes, for recording a new shortcut in a settings window.
    /// `None` for a modifier key alone, a release, a key that composes text with the input
    /// method, and a key that the shortcut syntax cannot write (keypad keys). A letter of a
    /// non-Latin layout gives the US letter of its key, as [`KeyBindings::lookup`] matches it.
    pub fn from_key_event(event: &KeyEvent) -> Option<KeyChord> {
        if event.action == KeyAction::Release || event.composing || is_modifier(event.code) {
            return None;
        }
        let typed = event
            .unshifted
            .filter(|c| !c.is_control())
            .map(|c| c.to_lowercase().next().unwrap_or(c));
        let key = match typed {
            Some(c) if c.is_ascii() => Key::Char(c),
            Some(c) => Key::Char(latin_fallback(event.code).unwrap_or(c)),
            None => Key::Code(event.code),
        };
        let chord = KeyChord {
            mods: event.mods.binding_mods(),
            key,
        };
        (chord.to_string().parse() == Ok(chord)).then_some(chord)
    }

    /// A key press of this shortcut, for a key that pytty sends to a program itself: the key
    /// of a letter or a digit as on a US layout, a named key, or for another character only
    /// that character.
    pub fn key_event(&self) -> KeyEvent {
        let (code, unshifted) = match self.key {
            Key::Char(c) => {
                let name = match c {
                    'a'..='z' => format!("Key{}", c.to_ascii_uppercase()),
                    '0'..='9' => format!("Digit{c}"),
                    _ => String::new(),
                };
                let code = KeyCode::from_w3c(&name).unwrap_or(KeyCode::Unidentified);
                (code, Some(c))
            }
            Key::Code(code) => (code, None),
        };
        KeyEvent {
            unshifted,
            ..KeyEvent::press(code, self.mods)
        }
    }

    /// The key as plain data: the character it types, or its W3C code name for named keys
    /// (`"ArrowLeft"`, `"F11"`). For building native menu key equivalents.
    pub fn key_name(&self) -> String {
        match self.key {
            Key::Char(c) => c.to_string(),
            Key::Code(code) => code.w3c().to_owned(),
        }
    }
}

fn is_function_key(code: KeyCode) -> bool {
    code.w3c()
        .strip_prefix('F')
        .is_some_and(|n| n.parse::<u8>().is_ok())
}

pub(crate) fn is_modifier(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::ShiftLeft
            | KeyCode::ShiftRight
            | KeyCode::ControlLeft
            | KeyCode::ControlRight
            | KeyCode::AltLeft
            | KeyCode::AltRight
            | KeyCode::MetaLeft
            | KeyCode::MetaRight
            | KeyCode::CapsLock
            | KeyCode::Fn
    )
}

/// The ASCII character a letter or digit key types on a US layout, so shortcuts keep
/// working with non-Latin layouts.
fn latin_fallback(code: KeyCode) -> Option<char> {
    let name = code.w3c();
    let c = name
        .strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"))?;
    let mut chars = c.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

/// One key of a [`KeySequence`]: a chord, or the `prefix` symbol, which stands for the chord
/// of the `[keys] prefix` setting at the time of the key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SequenceKey {
    Prefix,
    Chord(KeyChord),
}

impl SequenceKey {
    /// The chord of this key: the prefix chord for [`SequenceKey::Prefix`], `None` while
    /// the prefix is off.
    pub fn chord(self, prefix: Option<KeyChord>) -> Option<KeyChord> {
        match self {
            SequenceKey::Prefix => prefix,
            SequenceKey::Chord(chord) => Some(chord),
        }
    }

    /// As [`KeyChord::label`]; the symbol shows the prefix chord, or "Prefix" while the
    /// prefix is off.
    pub fn label(self, platform: Platform, prefix: Option<KeyChord>) -> String {
        match self.chord(prefix) {
            Some(chord) => chord.label(platform),
            None => "Prefix".to_owned(),
        }
    }
}

impl FromStr for SequenceKey {
    type Err = ParseChordError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.trim().eq_ignore_ascii_case("prefix") {
            return Ok(SequenceKey::Prefix);
        }
        s.parse().map(SequenceKey::Chord)
    }
}

impl fmt::Display for SequenceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SequenceKey::Prefix => f.write_str("prefix"),
            SequenceKey::Chord(chord) => chord.fmt(f),
        }
    }
}

/// A shortcut of two keys, one after the other (ADR 0029): `"ctrl+f a"`, or with the prefix
/// symbol `"prefix+a"` (the same as `"<prefix> a"`) and `"prefix+prefix"`. A sequence keeps
/// the symbol, so a change of the prefix setting moves all the sequences that use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeySequence {
    pub first: SequenceKey,
    pub second: SequenceKey,
}

impl KeySequence {
    /// The two chords of the sequence; `None` when it uses the prefix and the prefix is off.
    pub fn chords(&self, prefix: Option<KeyChord>) -> Option<(KeyChord, KeyChord)> {
        Some((self.first.chord(prefix)?, self.second.chord(prefix)?))
    }

    /// The two keys as the platform writes them, with ", " between: `Ctrl+F, A`. A chord
    /// label can have a space (`Page Up`), but no ", " of its own.
    pub fn label(&self, platform: Platform, prefix: Option<KeyChord>) -> String {
        format!(
            "{}, {}",
            self.first.label(platform, prefix),
            self.second.label(platform, prefix)
        )
    }

    /// Whether the second key is Escape, which cancels a waiting sequence (ADR 0029): such a
    /// sequence never runs.
    pub fn ends_with_escape(&self) -> bool {
        matches!(
            self.second,
            SequenceKey::Chord(KeyChord {
                key: Key::Code(KeyCode::Escape),
                ..
            })
        )
    }
}

impl FromStr for KeySequence {
    type Err = ParseChordError;

    /// `ctrl+f a`, `prefix+a`, `prefix+shift+n`, `prefix+prefix`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseChordError(s.to_owned());
        let text = s.trim();
        let (first, second) = match text.get(..7) {
            Some(start) if start.eq_ignore_ascii_case("prefix+") => ("prefix", &text[7..]),
            _ => {
                let mut parts = text.split_whitespace();
                match (parts.next(), parts.next(), parts.next()) {
                    (Some(first), Some(second), None) => (first, second),
                    _ => return Err(err()),
                }
            }
        };
        Ok(KeySequence {
            first: first.parse().map_err(|_| err())?,
            second: second.parse().map_err(|_| err())?,
        })
    }
}

impl fmt::Display for KeySequence {
    /// The config-file spelling: `prefix+a`, `prefix+prefix` or `ctrl+f a`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.first {
            SequenceKey::Prefix => write!(f, "prefix+{}", self.second),
            SequenceKey::Chord(_) => write!(f, "{} {}", self.first, self.second),
        }
    }
}

/// A key of the `[keybindings]` table: one chord, or a sequence of two keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shortcut {
    Chord(KeyChord),
    Sequence(KeySequence),
}

impl FromStr for Shortcut {
    type Err = ParseChordError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse()
            .map(Shortcut::Chord)
            .or_else(|_| s.parse().map(Shortcut::Sequence))
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Shortcut::Chord(chord) => chord.fmt(f),
            Shortcut::Sequence(sequence) => sequence.fmt(f),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

/// Shortcut table: platform defaults plus config overrides. It has chords, which run their
/// action or send bytes at once, and key sequences of two keys (ADR 0029). A chord that
/// starts a sequence is never a chord binding at the same time: [`crate::Config::keybindings`]
/// keeps them apart.
#[derive(Clone, Debug, Default)]
pub struct KeyBindings {
    map: HashMap<KeyChord, Binding>,
    /// Bindings in definition order, for stable menu shortcuts.
    order: Vec<KeyChord>,
    /// The key sequences in definition order, as `order`.
    sequences: Vec<(KeySequence, Binding)>,
    /// The chord of the `prefix` symbol; `None` turns off the sequences that use it.
    prefix: Option<KeyChord>,
}

impl KeyBindings {
    /// The default shortcuts: Cmd-based on macOS (iTerm2 style), Ctrl+Shift-based elsewhere.
    /// Most plain Ctrl and Alt combinations reach the shell, but not all (ADR 0033, ADR 0036):
    /// the default prefix `ctrl+f` (`[keys] prefix`), `alt+shift` with the up and down arrows for
    /// agent panes, `ctrl+left` and `ctrl+right` for primary-screen word movement, and on Linux
    /// and macOS `ctrl+1` to `ctrl+9` and `alt` with the up and down arrows for spaces. The
    /// default key sequences ([`PREFIX_DEFAULTS`]) are the same on each platform; they have no
    /// prefix chord until [`KeyBindings::set_prefix`].
    pub fn defaults(platform: Platform) -> Self {
        let mut bindings = Self::default();
        for (chord, action) in default_tables(platform).iter().copied().flatten() {
            let chord = chord.parse().expect("default shortcuts parse");
            bindings.bind(chord, *action);
        }
        for (chord, value) in DEFAULT_SEND_BINDINGS {
            let chord = chord.parse().expect("default send shortcuts parse");
            let binding = value.parse().expect("default send bindings parse");
            bindings.bind_binding(chord, binding);
        }
        for (sequence, action) in PREFIX_DEFAULTS {
            let sequence = sequence.parse().expect("default key sequences parse");
            bindings.bind_sequence(sequence, *action);
        }
        bindings
    }

    /// Bind (or with [`Action::Unbind`], unbind) a chord to an app action.
    pub fn bind(&mut self, chord: KeyChord, action: Action) {
        self.bind_binding(chord, Binding::Action(action));
    }

    /// Bind (or with `Binding::Action(Action::Unbind)`, unbind) a chord.
    pub fn bind_binding(&mut self, chord: KeyChord, binding: Binding) {
        if binding.is_unbind() {
            self.map.remove(&chord);
            self.order.retain(|c| *c != chord);
        } else if self.map.insert(chord, binding).is_none() {
            self.order.push(chord);
        }
    }

    /// Bind (or with [`Action::Unbind`], unbind) a key sequence to an app action.
    pub fn bind_sequence(&mut self, sequence: KeySequence, action: Action) {
        self.bind_sequence_binding(sequence, Binding::Action(action));
    }

    /// Bind (or with `Binding::Action(Action::Unbind)`, unbind) a key sequence.
    pub fn bind_sequence_binding(&mut self, sequence: KeySequence, binding: Binding) {
        let bound = self.sequences.iter_mut().find(|(s, _)| *s == sequence);
        match (bound, binding) {
            (_, b) if b.is_unbind() => self.sequences.retain(|(s, _)| *s != sequence),
            (Some((_, old)), b) => *old = b,
            (None, b) => self.sequences.push((sequence, b)),
        }
    }

    /// Apply `shortcut = "action"` pairs from the config, in order; returns the entries that
    /// did not parse, as messages. A shortcut is a chord or a key sequence. A shortcut from
    /// the config comes before the defaults in [`KeyBindings::chord_for`] and
    /// [`KeyBindings::sequences_for`], and a later entry before an earlier one, so menus
    /// show the shortcut that the user set last.
    pub fn apply<'a>(
        &mut self,
        entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        for (shortcut, value) in entries {
            match (shortcut.parse::<Shortcut>(), value.parse::<Binding>()) {
                (Ok(Shortcut::Chord(chord)), Ok(binding)) => {
                    let unbind = binding.is_unbind();
                    self.bind_binding(chord, binding);
                    if !unbind {
                        self.order.retain(|c| *c != chord);
                        self.order.insert(0, chord);
                    }
                }
                (Ok(Shortcut::Sequence(sequence)), _) if sequence.ends_with_escape() => {
                    errors.push(format!(
                        "`{shortcut}`: Escape cancels a key sequence, so it cannot be the second key"
                    ));
                }
                (Ok(Shortcut::Sequence(sequence)), Ok(binding)) => {
                    if binding.is_unbind() {
                        self.bind_sequence_binding(sequence, binding);
                    } else {
                        self.sequences.retain(|(s, _)| *s != sequence);
                        self.sequences.insert(0, (sequence, binding));
                    }
                }
                (Err(e), _) => errors.push(e.to_string()),
                (_, Err(e)) => errors.push(e.to_string()),
            }
        }
        errors
    }

    /// Set the chord of the `prefix` symbol; `None` turns off the sequences that use it.
    pub fn set_prefix(&mut self, prefix: Option<KeyChord>) {
        self.prefix = prefix;
    }

    /// The chord of the `prefix` symbol, if the prefix is on.
    pub fn prefix(&self) -> Option<KeyChord> {
        self.prefix
    }

    /// The chords that a key event can match, best first: the character it types, its
    /// named key, the US letter of its key (for non-Latin layouts), and a shifted symbol
    /// character from `event.text` (such as `?` from Shift+/ on US or Shift++ on Nordic
    /// layouts) when Shift was used to type a non-letter symbol.
    pub(crate) fn event_chords(event: &KeyEvent) -> impl Iterator<Item = KeyChord> {
        let mods = event.mods.binding_mods();
        let typed = event
            .unshifted
            .filter(|c| !c.is_control())
            .map(|c| Key::Char(c.to_lowercase().next().unwrap_or(c)));
        let named = Some(Key::Code(event.code));
        let latin = latin_fallback(event.code).map(Key::Char);
        let shifted = if mods.contains(Mods::SHIFT) {
            event.text.as_deref().and_then(|text| {
                let mut chars = text.chars();
                let c = chars.next()?;
                if chars.next().is_some() || c.is_control() || c.is_alphabetic() {
                    return None;
                }
                if event.unshifted == Some(c) {
                    return None;
                }
                Some(KeyChord {
                    mods: mods - Mods::SHIFT,
                    key: Key::Char(c),
                })
            })
        } else {
            None
        };
        let usable = event.action != KeyAction::Release && !event.composing;
        [typed, named, latin]
            .into_iter()
            .flatten()
            .map(move |key| KeyChord { mods, key })
            .chain(shifted)
            .filter(move |_| usable)
    }

    /// The app action for a key press or repeat, if bound to an [`Action`].
    pub fn lookup(&self, event: &KeyEvent) -> Option<Action> {
        Self::event_chords(event).find_map(|chord| self.map.get(&chord)?.as_action())
    }

    /// Any binding (app action or send binding) for a key press or repeat, if bound.
    pub fn lookup_binding(&self, event: &KeyEvent) -> Option<&Binding> {
        Self::event_chords(event).find_map(|chord| self.map.get(&chord))
    }

    /// The chord of a key press that starts a key sequence in effect, if it starts one.
    pub fn lookup_sequence_start(&self, event: &KeyEvent) -> Option<KeyChord> {
        Self::event_chords(event).find(|chord| self.starts_sequence(chord))
    }

    /// The app action of the key sequence that starts with `first` and ends with the key of
    /// `event`, if there is one.
    pub fn lookup_sequence_end(&self, first: KeyChord, event: &KeyEvent) -> Option<Action> {
        self.lookup_sequence_end_binding(first, event)
            .and_then(Binding::as_action)
    }

    /// Any binding of the key sequence that starts with `first` and ends with the key of
    /// `event`, if there is one.
    pub fn lookup_sequence_end_binding(
        &self,
        first: KeyChord,
        event: &KeyEvent,
    ) -> Option<&Binding> {
        self.lookup_sequence_end_entry(first, event)
            .map(|(_, binding)| binding)
    }

    /// The matched second chord and binding of the key sequence that starts with `first` and
    /// ends with the key of `event`, if there is one.
    pub(crate) fn lookup_sequence_end_entry(
        &self,
        first: KeyChord,
        event: &KeyEvent,
    ) -> Option<(KeyChord, &Binding)> {
        Self::event_chords(event).find_map(|second| {
            self.active_sequences()
                .find(|(chords, _)| *chords == (first, second))
                .map(|(_, binding)| (second, binding))
        })
    }

    /// The key sequences in effect as chords, with their bindings.
    fn active_sequences(&self) -> impl Iterator<Item = ((KeyChord, KeyChord), &Binding)> + '_ {
        self.sequences
            .iter()
            .filter_map(|(sequence, binding)| Some((sequence.chords(self.prefix)?, binding)))
    }

    /// Whether `chord` starts a key sequence in effect. The prefix always does, also when
    /// no sequence of the prefix has an action.
    pub fn starts_sequence(&self, chord: &KeyChord) -> bool {
        self.prefix == Some(*chord)
            || self
                .active_sequences()
                .any(|((first, _), _)| first == *chord)
    }

    /// The app action bound to `chord`, if any.
    pub fn action_for(&self, chord: &KeyChord) -> Option<Action> {
        self.map.get(chord).and_then(Binding::as_action)
    }

    /// Any binding bound to `chord`, if any.
    pub fn binding_for(&self, chord: &KeyChord) -> Option<&Binding> {
        self.map.get(chord)
    }

    /// The app action bound to `sequence`, if any; also while it is off with the prefix.
    pub fn sequence_action(&self, sequence: &KeySequence) -> Option<Action> {
        self.sequence_binding(sequence).and_then(Binding::as_action)
    }

    /// Any binding bound to `sequence`, if any; also while it is off with the prefix.
    pub fn sequence_binding(&self, sequence: &KeySequence) -> Option<&Binding> {
        self.sequences
            .iter()
            .find(|(s, _)| s == sequence)
            .map(|(_, binding)| binding)
    }

    /// Every chord bound to `action`, in definition order.
    pub fn chords_for(&self, action: Action) -> Vec<KeyChord> {
        self.order
            .iter()
            .copied()
            .filter(|chord| self.map.get(chord).and_then(Binding::as_action) == Some(action))
            .collect()
    }

    /// The first chord bound to `action`, for showing in menus.
    pub fn chord_for(&self, action: Action) -> Option<KeyChord> {
        self.order
            .iter()
            .copied()
            .find(|chord| self.map.get(chord).and_then(Binding::as_action) == Some(action))
    }

    /// Every key sequence bound to `action`, in definition order; also the sequences that
    /// are off with the prefix.
    pub fn sequences_for(&self, action: Action) -> Vec<KeySequence> {
        self.sequences
            .iter()
            .filter(|(_, binding)| binding.as_action() == Some(action))
            .map(|(sequence, _)| *sequence)
            .collect()
    }

    /// All active send-to-terminal bindings (chords then sequences), in definition order.
    pub fn send_bindings(&self) -> Vec<(Shortcut, SendBinding)> {
        let mut out: Vec<(Shortcut, SendBinding)> = self
            .order
            .iter()
            .filter_map(|chord| {
                let send = self.map.get(chord)?.as_send()?;
                Some((Shortcut::Chord(*chord), send.clone()))
            })
            .collect();
        out.extend(self.sequences.iter().filter_map(|(sequence, binding)| {
            let send = binding.as_send()?;
            Some((Shortcut::Sequence(*sequence), send.clone()))
        }));
        out
    }

    /// What a menu or the palette shows as the shortcut of `action`: its shown chord, else
    /// its first key sequence that works now (`Ctrl+B, F`).
    pub fn shortcut_label(&self, action: Action, platform: Platform) -> Option<String> {
        if let Some(chord) = self.chord_for(action) {
            return Some(chord.label(platform));
        }
        self.sequences_for(action)
            .into_iter()
            .find(|sequence| sequence.chords(self.prefix).is_some())
            .map(|sequence| sequence.label(platform, self.prefix))
    }

    pub fn iter(&self) -> impl Iterator<Item = (KeyChord, Action)> + '_ {
        self.order
            .iter()
            .filter_map(|chord| Some((*chord, self.map.get(chord)?.as_action()?)))
    }

    /// The key sequences bound to app actions, in definition order.
    pub fn sequences(&self) -> impl Iterator<Item = (KeySequence, Action)> + '_ {
        self.sequences
            .iter()
            .filter_map(|(seq, binding)| Some((*seq, binding.as_action()?)))
    }

    /// All key sequences (app actions and send bindings), in definition order.
    pub(crate) fn all_sequences(&self) -> impl Iterator<Item = (KeySequence, &Binding)> + '_ {
        self.sequences.iter().map(|(seq, binding)| (*seq, binding))
    }

    /// Unbind each chord that starts a key sequence in effect: such a chord waits for the
    /// second key and never runs an action alone.
    pub(crate) fn unbind_sequence_starts(&mut self) {
        let starts: Vec<KeyChord> = self
            .active_sequences()
            .map(|((first, _), _)| first)
            .chain(self.prefix)
            .collect();
        for chord in starts {
            self.bind(chord, Action::Unbind);
        }
    }
}

/// Default send-to-terminal bindings on all three platforms (ADR 0036).
pub const DEFAULT_SEND_BINDINGS: &[(&str, &str)] = &[
    ("ctrl+left", "primary:send_escape:b"),
    ("ctrl+right", "primary:send_escape:f"),
];

/// The default shortcut tables for `platform`, in order. An earlier table wins in menus,
/// because [`KeyBindings::chord_for`] shows the first chord bound to an action.
fn default_tables(platform: Platform) -> &'static [&'static [(&'static str, Action)]] {
    match platform {
        Platform::MacOs => &[MAC_DEFAULTS, SPACE_DEFAULTS],
        Platform::Windows => &[WINDOWS_DEFAULTS, SPACE_DEFAULTS, PC_DEFAULTS],
        Platform::Linux => &[LINUX_DEFAULTS, SPACE_DEFAULTS, PC_DEFAULTS],
    }
}

/// The default key sequences, the same on each platform. They use the `prefix` symbol, so
/// they apply only while `[keys] prefix` has a chord ([`crate::config::DEFAULT_PREFIX`]).
/// The table of herdr, with `prefix+prefix` for the last pane (not "send the prefix" as in
/// tmux), `prefix+f` to type the prefix key, and the spaces and agents (ADR 0033).
pub const PREFIX_DEFAULTS: &[(&str, Action)] = &[
    ("prefix+prefix", Action::FocusLastPane),
    ("prefix+f", Action::SendPrefix),
    ("prefix+c", Action::NewTab),
    ("prefix+n", Action::NextTab),
    ("prefix+p", Action::PreviousTab),
    ("prefix+h", Action::FocusPane(Direction::Left)),
    ("prefix+j", Action::FocusPane(Direction::Down)),
    ("prefix+k", Action::FocusPane(Direction::Up)),
    ("prefix+l", Action::FocusPane(Direction::Right)),
    ("prefix+v", Action::Split(Direction::Right)),
    ("prefix+minus", Action::Split(Direction::Down)),
    ("prefix+z", Action::ToggleZoom),
    ("prefix+x", Action::ClosePaneNow),
    ("prefix+shift+n", Action::NewSpace),
    ("prefix+1", Action::SelectSpace(1)),
    ("prefix+2", Action::SelectSpace(2)),
    ("prefix+3", Action::SelectSpace(3)),
    ("prefix+4", Action::SelectSpace(4)),
    ("prefix+5", Action::SelectSpace(5)),
    ("prefix+6", Action::SelectSpace(6)),
    ("prefix+7", Action::SelectSpace(7)),
    ("prefix+8", Action::SelectSpace(8)),
    ("prefix+9", Action::SelectSpace(9)),
    ("prefix+ctrl+1", Action::MoveTabToSpace(1)),
    ("prefix+ctrl+2", Action::MoveTabToSpace(2)),
    ("prefix+ctrl+3", Action::MoveTabToSpace(3)),
    ("prefix+ctrl+4", Action::MoveTabToSpace(4)),
    ("prefix+ctrl+5", Action::MoveTabToSpace(5)),
    ("prefix+ctrl+6", Action::MoveTabToSpace(6)),
    ("prefix+ctrl+7", Action::MoveTabToSpace(7)),
    ("prefix+ctrl+8", Action::MoveTabToSpace(8)),
    ("prefix+ctrl+9", Action::MoveTabToSpace(9)),
    ("prefix+shift+w", Action::RenameSpace),
    ("prefix+shift+d", Action::CloseSpace),
    ("prefix+b", Action::ToggleSidebar),
    ("prefix+w", Action::NavigateSidebar),
    ("prefix+m", Action::NextMachine),
    ("prefix+shift+m", Action::PreviousMachine),
    ("prefix+space", Action::FirstAgent),
    ("prefix+a", Action::NextAgent),
    ("prefix+shift+a", Action::PreviousAgent),
    ("prefix+?", Action::ShowShortcutsOverlay),
];

const MAC_DEFAULTS: &[(&str, Action)] = &[
    ("cmd+n", Action::NewWindow),
    ("cmd+t", Action::NewTab),
    ("cmd+shift+t", Action::NewTabAtStart),
    ("cmd+w", Action::ClosePane),
    ("cmd+shift+w", Action::CloseTab),
    ("cmd+alt+w", Action::CloseWindow),
    ("cmd+z", Action::UndoClose),
    ("cmd+d", Action::Split(Direction::Right)),
    ("cmd+shift+d", Action::Split(Direction::Down)),
    ("cmd+alt+left", Action::FocusPane(Direction::Left)),
    ("cmd+alt+right", Action::FocusPane(Direction::Right)),
    ("cmd+alt+up", Action::FocusPane(Direction::Up)),
    ("cmd+alt+down", Action::FocusPane(Direction::Down)),
    ("cmd+]", Action::FocusNextPane),
    ("cmd+[", Action::FocusPreviousPane),
    ("cmd+ctrl+left", Action::ResizePane(Direction::Left)),
    ("cmd+ctrl+right", Action::ResizePane(Direction::Right)),
    ("cmd+ctrl+up", Action::ResizePane(Direction::Up)),
    ("cmd+ctrl+down", Action::ResizePane(Direction::Down)),
    ("cmd+ctrl+=", Action::EqualizePanes),
    ("cmd+shift+enter", Action::ToggleZoom),
    ("cmd+shift+alt+enter", Action::ZoomPaneGroup),
    ("cmd+alt+p", Action::PinPane),
    ("cmd+shift+]", Action::NextTab),
    ("cmd+shift+[", Action::PreviousTab),
    ("cmd+right", Action::NextTab),
    ("cmd+left", Action::PreviousTab),
    ("cmd+1", Action::SelectTab(1)),
    ("cmd+2", Action::SelectTab(2)),
    ("cmd+3", Action::SelectTab(3)),
    ("cmd+4", Action::SelectTab(4)),
    ("cmd+5", Action::SelectTab(5)),
    ("cmd+6", Action::SelectTab(6)),
    ("cmd+7", Action::SelectTab(7)),
    ("cmd+8", Action::SelectTab(8)),
    ("cmd+9", Action::SelectTab(0)),
    ("cmd+c", Action::Copy),
    ("cmd+v", Action::Paste),
    ("cmd+ctrl+v", Action::PasteEscaped),
    ("cmd+ctrl+i", Action::InsertPath),
    ("cmd+shift+period", Action::ToggleComposer),
    ("cmd+a", Action::SelectAll),
    ("cmd+shift+c", Action::CopyMode),
    ("cmd+f", Action::Find),
    ("cmd+g", Action::FindNext),
    ("cmd+shift+g", Action::FindPrevious),
    ("cmd+up", Action::ScrollLineUp),
    ("cmd+down", Action::ScrollLineDown),
    ("shift+page_up", Action::ScrollPageUp),
    ("shift+page_down", Action::ScrollPageDown),
    ("cmd+page_up", Action::ScrollPageUp),
    ("cmd+page_down", Action::ScrollPageDown),
    ("cmd+home", Action::ScrollToTop),
    ("cmd+end", Action::ScrollToBottom),
    ("cmd+shift+up", Action::ScrollToPrompt(-1)),
    ("cmd+shift+down", Action::ScrollToPrompt(1)),
    ("cmd+shift+o", Action::SelectLastOutput),
    ("cmd+shift+l", Action::CopyLastCommand),
    ("cmd+shift+i", Action::BroadcastToggle),
    ("cmd+k", Action::ClearScrollback),
    ("cmd+plus", Action::IncreaseFontSize),
    ("cmd+=", Action::IncreaseFontSize),
    ("cmd+shift+=", Action::IncreaseFontSize),
    ("cmd+-", Action::DecreaseFontSize),
    ("cmd+0", Action::ResetFontSize),
    ("cmd+shift+e", Action::ToggleTimestamps),
    ("cmd+ctrl+f", Action::ToggleFullscreen),
    ("cmd+enter", Action::ToggleFullscreen),
    ("cmd+,", Action::Preferences),
    ("cmd+alt+,", Action::OpenConfig),
    ("cmd+shift+,", Action::ReloadConfig),
    ("cmd+shift+p", Action::CommandPalette),
    ("cmd+shift+f", Action::FindGlobally),
    ("cmd+/", Action::ShowShortcuts),
    ("cmd+q", Action::Quit),
    // The agent chords of `PC_DEFAULTS`: Option+Shift with the up and down arrows.
    ("alt+shift+down", Action::NextAgent),
    ("alt+shift+up", Action::PreviousAgent),
];

/// Linux only: Super is Cmd on an Apple keyboard, so the splits match macOS. Windows
/// reserves Win+D for the shell and Ctrl+Win+arrows for its virtual desktops.
const LINUX_DEFAULTS: &[(&str, Action)] = &[
    ("super+d", Action::Split(Direction::Right)),
    ("super+shift+d", Action::Split(Direction::Down)),
    ("super+alt+right", Action::NextTab),
    ("super+alt+left", Action::PreviousTab),
    ("ctrl+super+left", Action::ResizePane(Direction::Left)),
    ("ctrl+super+right", Action::ResizePane(Direction::Right)),
    ("ctrl+super+up", Action::ResizePane(Direction::Up)),
    ("ctrl+super+down", Action::ResizePane(Direction::Down)),
];

/// Windows only: Windows reserves Win+D for the shell, so splits use Ctrl+Shift+D and
/// Ctrl+Shift+Alt+D instead of Linux's Super+D and Shift+Super+D.
const WINDOWS_DEFAULTS: &[(&str, Action)] = &[
    ("ctrl+shift+d", Action::Split(Direction::Right)),
    ("ctrl+shift+alt+d", Action::Split(Direction::Down)),
];

/// The direct shortcuts of the spaces, on each platform (ADR 0033). A shortcut of a space
/// action takes its key from the programs only where the frontend shows spaces
/// ([`crate::Workspace::lookup_key`]).
const SPACE_DEFAULTS: &[(&str, Action)] = &[
    ("ctrl+shift+s", Action::NewSpace),
    ("alt+down", Action::NextSpace),
    ("alt+up", Action::PreviousSpace),
    ("ctrl+1", Action::SelectSpace(1)),
    ("ctrl+2", Action::SelectSpace(2)),
    ("ctrl+3", Action::SelectSpace(3)),
    ("ctrl+4", Action::SelectSpace(4)),
    ("ctrl+5", Action::SelectSpace(5)),
    ("ctrl+6", Action::SelectSpace(6)),
    ("ctrl+7", Action::SelectSpace(7)),
    ("ctrl+8", Action::SelectSpace(8)),
    ("ctrl+9", Action::SelectSpace(9)),
    ("ctrl+shift+b", Action::ToggleSidebar),
];

const PC_DEFAULTS: &[(&str, Action)] = &[
    ("ctrl+shift+n", Action::NewWindow),
    ("ctrl+shift+t", Action::NewTab),
    ("ctrl+shift+w", Action::ClosePane),
    ("ctrl+shift+q", Action::CloseWindow),
    ("ctrl+shift+alt+z", Action::UndoClose),
    ("ctrl+alt+left", Action::FocusPane(Direction::Left)),
    ("ctrl+alt+right", Action::FocusPane(Direction::Right)),
    ("ctrl+alt+up", Action::FocusPane(Direction::Up)),
    ("ctrl+alt+down", Action::FocusPane(Direction::Down)),
    ("ctrl+shift+]", Action::FocusNextPane),
    ("ctrl+shift+[", Action::FocusPreviousPane),
    ("alt+shift+down", Action::NextAgent),
    ("alt+shift+up", Action::PreviousAgent),
    ("ctrl+shift+alt+left", Action::ResizePane(Direction::Left)),
    ("ctrl+shift+alt+right", Action::ResizePane(Direction::Right)),
    ("ctrl+shift+alt+up", Action::ResizePane(Direction::Up)),
    ("ctrl+shift+alt+down", Action::ResizePane(Direction::Down)),
    ("ctrl+shift+alt+=", Action::EqualizePanes),
    ("ctrl+shift+enter", Action::ToggleZoom),
    ("ctrl+shift+alt+enter", Action::ZoomPaneGroup),
    ("ctrl+shift+alt+p", Action::PinPane),
    ("ctrl+page_down", Action::NextTab),
    ("ctrl+page_up", Action::PreviousTab),
    ("ctrl+tab", Action::NextTab),
    ("ctrl+shift+tab", Action::PreviousTab),
    ("ctrl+shift+page_down", Action::MoveTab(1)),
    ("ctrl+shift+page_up", Action::MoveTab(-1)),
    ("alt+1", Action::SelectTab(1)),
    ("alt+2", Action::SelectTab(2)),
    ("alt+3", Action::SelectTab(3)),
    ("alt+4", Action::SelectTab(4)),
    ("alt+5", Action::SelectTab(5)),
    ("alt+6", Action::SelectTab(6)),
    ("alt+7", Action::SelectTab(7)),
    ("alt+8", Action::SelectTab(8)),
    ("alt+9", Action::SelectTab(0)),
    ("ctrl+shift+c", Action::Copy),
    ("ctrl+shift+l", Action::CopyLastCommand),
    ("ctrl+shift+v", Action::Paste),
    ("shift+insert", Action::PasteSelection),
    ("ctrl+shift+alt+v", Action::PasteEscaped),
    ("ctrl+shift+alt+i", Action::InsertPath),
    ("ctrl+shift+period", Action::ToggleComposer),
    ("ctrl+shift+a", Action::SelectAll),
    ("ctrl+shift+space", Action::CopyMode),
    ("ctrl+shift+f", Action::Find),
    ("f3", Action::FindNext),
    ("shift+f3", Action::FindPrevious),
    ("ctrl+shift+up", Action::ScrollLineUp),
    ("ctrl+shift+down", Action::ScrollLineDown),
    ("shift+page_up", Action::ScrollPageUp),
    ("shift+page_down", Action::ScrollPageDown),
    ("ctrl+shift+home", Action::ScrollToTop),
    ("ctrl+shift+end", Action::ScrollToBottom),
    ("ctrl+shift+z", Action::ScrollToPrompt(-1)),
    ("ctrl+shift+x", Action::ScrollToPrompt(1)),
    ("ctrl+shift+o", Action::SelectLastOutput),
    ("ctrl+shift+i", Action::BroadcastToggle),
    ("ctrl+shift+k", Action::ClearScrollback),
    // The plus key: unshifted on Nordic and German layouts. US layouts type "+" with
    // Shift+=, which the two chords after it take.
    ("ctrl+plus", Action::IncreaseFontSize),
    ("ctrl+=", Action::IncreaseFontSize),
    ("ctrl+shift+=", Action::IncreaseFontSize),
    ("ctrl+-", Action::DecreaseFontSize),
    ("ctrl+0", Action::ResetFontSize),
    ("ctrl+shift+e", Action::ToggleTimestamps),
    ("f11", Action::ToggleFullscreen),
    ("ctrl+,", Action::Preferences),
    ("ctrl+alt+,", Action::OpenConfig),
    ("ctrl+shift+,", Action::ReloadConfig),
    ("ctrl+shift+p", Action::CommandPalette),
    ("ctrl+shift+alt+f", Action::FindGlobally),
    ("ctrl+shift+/", Action::ShowShortcuts),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_round_trip_through_strings() {
        let samples = [
            Action::NewTab,
            Action::Split(Direction::Down),
            Action::FocusPane(Direction::Left),
            Action::SelectTab(3),
            Action::MoveTab(-1),
            Action::ScrollToPrompt(-1),
            Action::NewSpace,
            Action::SelectSpace(9),
            Action::MoveSpace(-1),
            Action::MoveTabToSpace(2),
            Action::Unbind,
        ];
        for action in samples {
            assert_eq!(action.to_string().parse::<Action>(), Ok(action));
        }
        // The spaces have the numbers from 1.
        assert!("select_space:0".parse::<Action>().is_err());
        assert!("move_tab_to_space:0".parse::<Action>().is_err());
        assert!("select_space".parse::<Action>().is_err());
        assert!("split:sideways".parse::<Action>().is_err());
        assert!("explode".parse::<Action>().is_err());
    }

    #[test]
    fn catalog_has_unique_ids_and_titles() {
        let all = Action::all();
        let mut ids: Vec<String> = all.iter().map(|a| a.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        for action in all {
            assert_eq!(action.id().parse::<Action>(), Ok(action));
            assert!(!action.title().is_empty());
        }
        assert_eq!(Action::Split(Direction::Right).title(), "Split Right");
        assert_eq!(Action::SelectTab(0).title(), "Select Last Tab");
    }

    #[test]
    fn labels_shortcuts_per_platform() {
        let chord: KeyChord = "cmd+shift+t".parse().unwrap();
        assert_eq!(chord.label(Platform::MacOs), "\u{21e7}\u{2318}T");
        let chord: KeyChord = "ctrl+shift+page_up".parse().unwrap();
        assert_eq!(chord.label(Platform::Linux), "Ctrl+Shift+Page Up");
        assert_eq!(chord.key_name(), "PageUp");
        let chord: KeyChord = "f11".parse().unwrap();
        assert_eq!(chord.label(Platform::Windows), "F11");
        let bindings = KeyBindings::defaults(Platform::MacOs);
        assert_eq!(bindings.chords_for(Action::IncreaseFontSize).len(), 3);
    }

    #[test]
    fn the_plus_key_makes_text_bigger_on_every_layout() {
        let key = |code, mods, unshifted| KeyEvent {
            unshifted: Some(unshifted),
            ..KeyEvent::press(code, mods)
        };
        for (platform, cmd, shown) in [
            (Platform::Linux, Mods::CTRL, "Ctrl++"),
            (Platform::Windows, Mods::CTRL, "Ctrl++"),
            (Platform::MacOs, Mods::SUPER, "\u{2318}+"),
        ] {
            let bindings = KeyBindings::defaults(platform);
            let lookup = |code, mods, unshifted| bindings.lookup(&key(code, mods, unshifted));
            let bigger = Some(Action::IncreaseFontSize);
            let smaller = Some(Action::DecreaseFontSize);
            // Finnish, Swedish, Norwegian, Danish: "+" is the key right of 0 (where US has
            // "-") and needs no Shift. German: "+" is right of Ü (where US has "]").
            assert_eq!(lookup(KeyCode::Minus, cmd, '+'), bigger, "{platform:?}");
            assert_eq!(
                lookup(KeyCode::BracketRight, cmd, '+'),
                bigger,
                "{platform:?}"
            );
            // US: the "=" key, alone or with Shift (which types "+").
            assert_eq!(lookup(KeyCode::Equal, cmd, '='), bigger, "{platform:?}");
            assert_eq!(
                lookup(KeyCode::Equal, cmd | Mods::SHIFT, '='),
                bigger,
                "{platform:?}"
            );
            // "-" is right of "." on the Nordic layouts and right of 0 on US.
            assert_eq!(lookup(KeyCode::Slash, cmd, '-'), smaller, "{platform:?}");
            assert_eq!(lookup(KeyCode::Minus, cmd, '-'), smaller, "{platform:?}");
            // Menus show the plus key, which works on both kinds of layout.
            let first = bindings.chord_for(Action::IncreaseFontSize).unwrap();
            assert_eq!(first.label(platform), shown);
        }
    }

    #[test]
    fn parses_chords() {
        let chord: KeyChord = "Cmd+Shift+T".parse().unwrap();
        assert_eq!(chord.mods, Mods::SUPER | Mods::SHIFT);
        assert_eq!(chord.key, Key::Char('t'));
        assert_eq!("ctrl++".parse::<KeyChord>().unwrap().key, Key::Char('+'));
        assert_eq!(
            "shift+page_up".parse::<KeyChord>().unwrap().key,
            Key::Code(KeyCode::PageUp)
        );
        assert_eq!(
            "f11".parse::<KeyChord>().unwrap().key,
            Key::Code(KeyCode::F11)
        );
        assert!("hyper+x".parse::<KeyChord>().is_err());
        assert_eq!(chord.to_string(), "shift+super+t");
        // Backtick is awkward in TOML strings and docs.
        let grave: KeyChord = "ctrl+grave".parse().unwrap();
        assert_eq!(grave.key, Key::Char('`'));
        assert_eq!("ctrl+backquote".parse::<KeyChord>(), Ok(grave));
        assert_eq!("ctrl+`".parse::<KeyChord>(), Ok(grave));
        assert_eq!(grave.to_string(), "ctrl+grave");
        let section: KeyChord = "section".parse().unwrap();
        assert_eq!(section.mods, Mods::empty());
        assert_eq!(section.key, Key::Char('§'));
        assert_eq!("§".parse::<KeyChord>(), Ok(section));
        assert_eq!(section.to_string(), "section");
    }

    /// Which actions a held shortcut performs again on every key repeat; the list is in
    /// docs/core-api.md ("Held shortcuts").
    #[test]
    fn only_stepping_actions_repeat() {
        let repeating: Vec<String> = Action::all()
            .into_iter()
            .filter(|action| action.repeats())
            .map(Action::id)
            .collect();
        assert_eq!(
            repeating,
            [
                "move_tab:-1",
                "move_tab:1",
                "move_space:-1",
                "move_space:1",
                "focus_pane:left",
                "focus_pane:right",
                "focus_pane:up",
                "focus_pane:down",
                "focus_next_pane",
                "focus_previous_pane",
                "first_agent",
                "resize_pane:left",
                "resize_pane:right",
                "resize_pane:up",
                "resize_pane:down",
                "paste_selection",
                "find_next",
                "find_previous",
                "scroll_line_up",
                "scroll_line_down",
                "scroll_page_up",
                "scroll_page_down",
                "scroll_to_prompt:-1",
                "scroll_to_prompt:1",
                "send_prefix",
                "increase_font_size",
                "decrease_font_size",
            ]
        );
        // Once per press: a held key must not flip these back and forth or pile them up.
        for action in [
            Action::SelectTab(2),
            Action::NextTab,
            Action::PreviousTab,
            Action::Paste,
            Action::NewTab,
            Action::NewWindow,
            Action::ClosePane,
            Action::Split(Direction::Right),
            Action::ToggleZoom,
            Action::PinPane,
            Action::BroadcastToggle,
            Action::BroadcastTab,
            Action::CopyMode,
            Action::ToggleFullscreen,
            Action::ScrollToTop,
            Action::Quit,
        ] {
            assert!(!action.repeats(), "{action}");
        }
    }

    #[test]
    fn zoom_pane_group_has_the_zoom_pane_shortcut_with_alt() {
        for (platform, chord) in [
            (Platform::MacOs, "cmd+shift+alt+enter"),
            (Platform::Linux, "ctrl+shift+alt+enter"),
            (Platform::Windows, "ctrl+shift+alt+enter"),
        ] {
            let bindings = KeyBindings::defaults(platform);
            let chord: KeyChord = chord.parse().unwrap();
            assert_eq!(
                bindings.chords_for(Action::ZoomPaneGroup),
                [chord],
                "{platform:?}"
            );
        }
        assert_eq!(
            "zoom_pane_group".parse::<Action>(),
            Ok(Action::ZoomPaneGroup)
        );
        assert_eq!(Action::ZoomPaneGroup.title(), "Zoom Pane Group");
    }

    #[test]
    fn the_broadcast_shortcut_is_the_tab_toggle() {
        for (platform, chord) in [
            (Platform::MacOs, "cmd+shift+i"),
            (Platform::Linux, "ctrl+shift+i"),
            (Platform::Windows, "ctrl+shift+i"),
        ] {
            let mut bindings = KeyBindings::defaults(platform);
            let chord: KeyChord = chord.parse().unwrap();
            assert_eq!(
                bindings.chords_for(Action::BroadcastToggle),
                [chord],
                "{platform:?}"
            );
            // The scopes it replaced have no default, and a config can still bind them.
            assert_eq!(bindings.chord_for(Action::BroadcastWindow), None);
            assert_eq!(bindings.chord_for(Action::BroadcastTab), None);
            assert!(bindings.apply([("cmd+alt+i", "broadcast_tab")]).is_empty());
            assert_eq!(
                bindings.chord_for(Action::BroadcastTab),
                Some("cmd+alt+i".parse().unwrap())
            );
        }
    }

    /// The direct shortcuts of the spaces and of the agents are the same on each platform.
    #[test]
    fn the_space_shortcuts_are_defaults_on_each_platform() {
        let chord = |text: &str| -> KeyChord { text.parse().unwrap() };
        for platform in [Platform::Linux, Platform::MacOs, Platform::Windows] {
            let bindings = KeyBindings::defaults(platform);
            let chords = |action| bindings.chords_for(action);
            assert_eq!(chords(Action::NextSpace), [chord("alt+down")]);
            assert_eq!(chords(Action::PreviousSpace), [chord("alt+up")]);
            assert_eq!(chords(Action::NewSpace), [chord("ctrl+shift+s")]);
            assert_eq!(chords(Action::ToggleSidebar), [chord("ctrl+shift+b")]);
            for n in 1..=9 {
                let digit = chord(&format!("ctrl+{n}"));
                assert_eq!(chords(Action::SelectSpace(n)), [digit], "{platform:?}");
            }
            // The plan gives these actions no direct shortcut.
            for action in [
                Action::CloseSpace,
                Action::RenameSpace,
                Action::MoveSpace(1),
                Action::MoveTabToSpace(1),
                Action::NavigateSidebar,
            ] {
                assert_eq!(bindings.chord_for(action), None, "{platform:?} {action}");
            }
        }
        for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            let bindings = KeyBindings::defaults(platform);
            let agents = [
                (Action::NextAgent, "alt+shift+down"),
                (Action::PreviousAgent, "alt+shift+up"),
            ];
            for (action, text) in agents {
                assert_eq!(bindings.chords_for(action), [chord(text)], "{platform:?}");
            }
        }
    }

    /// Paste Escaped and Insert Path have free chords on each platform: Tecolot's on macOS
    /// (Ctrl+Cmd), Ctrl+Shift+Alt on Windows and Linux (as `find_globally`), where
    /// `ctrl+shift+i` is the broadcast toggle.
    #[test]
    fn quoting_actions_have_free_shortcuts() {
        for (platform, paste, insert) in [
            (Platform::MacOs, "cmd+ctrl+v", "cmd+ctrl+i"),
            (Platform::Linux, "ctrl+shift+alt+v", "ctrl+shift+alt+i"),
            (Platform::Windows, "ctrl+shift+alt+v", "ctrl+shift+alt+i"),
        ] {
            let bindings = KeyBindings::defaults(platform);
            let chord = |text: &str| -> KeyChord { text.parse().unwrap() };
            assert_eq!(bindings.chords_for(Action::PasteEscaped), [chord(paste)]);
            assert_eq!(bindings.chords_for(Action::InsertPath), [chord(insert)]);
        }
    }

    #[test]
    fn every_default_parses_and_is_unique() {
        for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            let count: usize = default_tables(platform).iter().map(|t| t.len()).sum();
            let bindings = KeyBindings::defaults(platform);
            assert_eq!(
                bindings.iter().count(),
                count,
                "{platform:?} has duplicate chords"
            );
        }
    }

    #[test]
    fn looks_up_events() {
        let bindings = KeyBindings::defaults(Platform::MacOs);
        let cmd_t = KeyEvent::text(KeyCode::KeyT, Mods::SUPER, "t");
        assert_eq!(bindings.lookup(&cmd_t), Some(Action::NewTab));
        // A Cyrillic layout types "е" on the T key; the shortcut still works.
        let cyrillic = KeyEvent::text(KeyCode::KeyT, Mods::SUPER, "е");
        assert_eq!(bindings.lookup(&cyrillic), Some(Action::NewTab));
        let release = KeyEvent {
            action: KeyAction::Release,
            ..cmd_t.clone()
        };
        assert_eq!(bindings.lookup(&release), None);
        let up = KeyEvent::press(KeyCode::ArrowUp, Mods::SUPER | Mods::SHIFT);
        assert_eq!(bindings.lookup(&up), Some(Action::ScrollToPrompt(-1)));
        // cmd+arrows switch tabs, as in iTerm2.
        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::SUPER);
        assert_eq!(bindings.lookup(&left), Some(Action::PreviousTab));
        let right = KeyEvent::press(KeyCode::ArrowRight, Mods::SUPER);
        assert_eq!(bindings.lookup(&right), Some(Action::NextTab));
        // Caps Lock does not change which shortcut matches.
        let caps = KeyEvent::text(KeyCode::KeyT, Mods::SUPER | Mods::CAPS_LOCK, "T");
        assert_eq!(bindings.lookup(&caps), Some(Action::NewTab));
        let plain = KeyEvent::text(KeyCode::KeyT, Mods::empty(), "t");
        assert_eq!(bindings.lookup(&plain), None);
    }

    #[test]
    fn super_alt_arrows_switch_tabs_on_linux_only() {
        let super_alt = Mods::SUPER | Mods::ALT;
        let ctrl_alt = Mods::CTRL | Mods::ALT;
        let press =
            |bindings: &KeyBindings, code, mods| bindings.lookup(&KeyEvent::press(code, mods));

        let linux = KeyBindings::defaults(Platform::Linux);
        assert_eq!(
            press(&linux, KeyCode::ArrowLeft, super_alt),
            Some(Action::PreviousTab)
        );
        assert_eq!(
            press(&linux, KeyCode::ArrowRight, super_alt),
            Some(Action::NextTab)
        );
        let shown = |action| linux.chord_for(action).unwrap().label(Platform::Linux);
        assert_eq!(shown(Action::NextTab), "Alt+Super+Right");
        assert_eq!(shown(Action::PreviousTab), "Alt+Super+Left");

        let windows = KeyBindings::defaults(Platform::Windows);
        assert_eq!(press(&windows, KeyCode::ArrowLeft, super_alt), None);
        assert_eq!(press(&windows, KeyCode::ArrowRight, super_alt), None);
        let shown = |action| windows.chord_for(action).unwrap().label(Platform::Windows);
        assert_eq!(shown(Action::NextTab), "Ctrl+Page Down");
        assert_eq!(shown(Action::PreviousTab), "Ctrl+Page Up");

        for bindings in [&linux, &windows] {
            assert_eq!(
                press(bindings, KeyCode::ArrowUp, ctrl_alt),
                Some(Action::FocusPane(Direction::Up))
            );
            assert_eq!(
                press(bindings, KeyCode::ArrowDown, ctrl_alt),
                Some(Action::FocusPane(Direction::Down))
            );
        }
        // On macOS, super+alt+arrows (cmd+alt) focus panes, as in iTerm2.
        let mac = KeyBindings::defaults(Platform::MacOs);
        let left = KeyEvent::press(KeyCode::ArrowLeft, super_alt);
        assert_eq!(mac.lookup(&left), Some(Action::FocusPane(Direction::Left)));
    }

    #[test]
    fn ctrl_super_arrows_resize_panes_on_linux_only() {
        let ctrl_super = Mods::CTRL | Mods::SUPER;
        let ctrl_shift_alt = Mods::CTRL | Mods::SHIFT | Mods::ALT;
        let press =
            |bindings: &KeyBindings, code, mods| bindings.lookup(&KeyEvent::press(code, mods));
        let arrows = [
            (KeyCode::ArrowLeft, Direction::Left),
            (KeyCode::ArrowRight, Direction::Right),
            (KeyCode::ArrowUp, Direction::Up),
            (KeyCode::ArrowDown, Direction::Down),
        ];

        let linux = KeyBindings::defaults(Platform::Linux);
        let windows = KeyBindings::defaults(Platform::Windows);
        for (code, dir) in arrows {
            let resize = Some(Action::ResizePane(dir));
            assert_eq!(press(&linux, code, ctrl_super), resize);
            assert_eq!(press(&linux, code, ctrl_shift_alt), resize, "old chord");
            assert_eq!(press(&windows, code, ctrl_super), None);
            assert_eq!(press(&windows, code, ctrl_shift_alt), resize);
        }
        let shown = |bindings: &KeyBindings, platform| {
            let chord = bindings.chord_for(Action::ResizePane(Direction::Left));
            chord.unwrap().label(platform)
        };
        assert_eq!(shown(&linux, Platform::Linux), "Ctrl+Super+Left");
        assert_eq!(shown(&windows, Platform::Windows), "Ctrl+Alt+Shift+Left");
    }

    #[test]
    fn super_d_splits_on_linux_only() {
        let right = Action::Split(Direction::Right);
        let down = Action::Split(Direction::Down);
        let super_d = KeyEvent::text(KeyCode::KeyD, Mods::SUPER, "d");
        let super_shift_d = KeyEvent::text(KeyCode::KeyD, Mods::SUPER | Mods::SHIFT, "d");
        let ctrl_shift_d = KeyEvent::text(KeyCode::KeyD, Mods::CTRL | Mods::SHIFT, "d");
        let ctrl_shift_alt_d =
            KeyEvent::text(KeyCode::KeyD, Mods::CTRL | Mods::SHIFT | Mods::ALT, "d");
        let ctrl_shift_o = KeyEvent::text(KeyCode::KeyO, Mods::CTRL | Mods::SHIFT, "o");
        let ctrl_shift_e = KeyEvent::text(KeyCode::KeyE, Mods::CTRL | Mods::SHIFT, "e");

        let linux = KeyBindings::defaults(Platform::Linux);
        assert_eq!(linux.lookup(&super_d), Some(right));
        assert_eq!(linux.lookup(&super_shift_d), Some(down));
        assert_eq!(linux.lookup(&ctrl_shift_d), None);
        assert_eq!(linux.lookup(&ctrl_shift_alt_d), None);
        assert_eq!(linux.lookup(&ctrl_shift_e), Some(Action::ToggleTimestamps));
        assert_eq!(linux.lookup(&ctrl_shift_o), Some(Action::SelectLastOutput));
        assert_eq!(linux.chords_for(right).len(), 1);
        assert_eq!(linux.chords_for(down).len(), 1);
        let shown = |action| linux.chord_for(action).unwrap().label(Platform::Linux);
        assert_eq!(shown(right), "Super+D");
        assert_eq!(shown(down), "Shift+Super+D");

        // Windows keeps Win+D for the shell.
        let windows = KeyBindings::defaults(Platform::Windows);
        assert_eq!(windows.lookup(&super_d), None);
        assert_eq!(windows.lookup(&super_shift_d), None);
        assert_eq!(windows.lookup(&ctrl_shift_d), Some(right));
        assert_eq!(windows.lookup(&ctrl_shift_alt_d), Some(down));
        assert_eq!(
            windows.lookup(&ctrl_shift_e),
            Some(Action::ToggleTimestamps)
        );
        assert_eq!(
            windows.lookup(&ctrl_shift_o),
            Some(Action::SelectLastOutput)
        );
        let shown = |action| windows.chord_for(action).unwrap().label(Platform::Windows);
        assert_eq!(shown(right), "Ctrl+Shift+D");
        assert_eq!(shown(down), "Ctrl+Alt+Shift+D");
    }

    #[test]
    fn select_last_output_uses_o_on_every_platform() {
        for (platform, chord) in [
            (Platform::MacOs, "cmd+shift+o"),
            (Platform::Linux, "ctrl+shift+o"),
            (Platform::Windows, "ctrl+shift+o"),
        ] {
            let bindings = KeyBindings::defaults(platform);
            let chord: KeyChord = chord.parse().unwrap();
            assert_eq!(
                bindings.chords_for(Action::SelectLastOutput),
                [chord],
                "{platform:?}"
            );
        }
        let mac = KeyBindings::defaults(Platform::MacOs);
        let cmd_shift_a = KeyEvent::text(KeyCode::KeyA, Mods::SUPER | Mods::SHIFT, "a");
        assert_eq!(mac.lookup(&cmd_shift_a), None);
    }

    #[test]
    fn toggle_timestamps_uses_e_on_every_platform() {
        for (platform, chord) in [
            (Platform::MacOs, "cmd+shift+e"),
            (Platform::Linux, "ctrl+shift+e"),
            (Platform::Windows, "ctrl+shift+e"),
        ] {
            let bindings = KeyBindings::defaults(platform);
            let chord: KeyChord = chord.parse().unwrap();
            assert_eq!(
                bindings.chords_for(Action::ToggleTimestamps),
                [chord],
                "{platform:?}"
            );
        }
    }

    #[test]
    fn chords_from_key_presses() {
        let chord = |event: &KeyEvent| KeyChord::from_key_event(event).map(|c| c.to_string());
        let press = |code, mods, unshifted| KeyEvent {
            unshifted,
            ..KeyEvent::press(code, mods)
        };
        assert_eq!(
            chord(&KeyEvent::text(KeyCode::KeyD, Mods::SUPER, "d")).as_deref(),
            Some("super+d")
        );
        assert_eq!(
            chord(&press(
                KeyCode::KeyD,
                Mods::SUPER | Mods::SHIFT | Mods::CAPS_LOCK,
                Some('d')
            ))
            .as_deref(),
            Some("shift+super+d"),
            "Shift stays a modifier and Caps Lock is dropped"
        );
        assert_eq!(
            chord(&KeyEvent::press(KeyCode::Enter, Mods::CTRL)).as_deref(),
            Some("ctrl+enter")
        );
        assert_eq!(
            chord(&press(KeyCode::KeyD, Mods::CTRL, Some('\u{432}'))).as_deref(),
            Some("ctrl+d"),
            "a Cyrillic layout records the US letter"
        );
        assert_eq!(
            chord(&press(KeyCode::Quote, Mods::CTRL, Some('\u{e4}'))).as_deref(),
            Some("ctrl+\u{e4}")
        );
        assert_eq!(
            chord(&press(KeyCode::Space, Mods::CTRL | Mods::SHIFT, Some(' '))).as_deref(),
            Some("ctrl+shift+space")
        );
        for modifier in [KeyCode::ShiftLeft, KeyCode::MetaLeft, KeyCode::ControlRight] {
            assert_eq!(chord(&KeyEvent::press(modifier, Mods::SHIFT)), None);
        }
        assert_eq!(
            chord(&KeyEvent::press(KeyCode::Numpad1, Mods::CTRL)),
            None,
            "the syntax has no keypad keys"
        );
        let release = KeyEvent {
            action: KeyAction::Release,
            ..KeyEvent::text(KeyCode::KeyD, Mods::SUPER, "d")
        };
        assert_eq!(chord(&release), None);
    }

    #[test]
    fn shortcuts_that_take_keys_from_the_terminal() {
        let blocks = |text: &str| text.parse::<KeyChord>().unwrap().blocks_typing();
        for text in ["a", "shift+a", "space", "shift+space", "enter", "tab", "up"] {
            assert!(blocks(text), "{text}");
        }
        for text in [
            "f3",
            "shift+f3",
            "shift+page_up",
            "shift+insert",
            "ctrl+a",
            "alt+1",
            "super+d",
            "ctrl+enter",
        ] {
            assert!(!blocks(text), "{text}");
        }
        assert!(
            KeyBindings::defaults(Platform::Linux)
                .iter()
                .chain(KeyBindings::defaults(Platform::MacOs).iter())
                .all(|(chord, _)| !chord.blocks_typing())
        );
    }

    #[test]
    fn a_recorded_chord_matches_its_key_press() {
        let event = KeyEvent::text(KeyCode::KeyK, Mods::CTRL | Mods::ALT, "k");
        let chord = KeyChord::from_key_event(&event).unwrap();
        let mut bindings = KeyBindings::default();
        bindings.bind(chord, Action::Quit);
        assert_eq!(bindings.lookup(&event), Some(Action::Quit));
        assert_eq!(bindings.action_for(&chord), Some(Action::Quit));
        assert_eq!(bindings.action_for(&"ctrl+j".parse().unwrap()), None);
    }

    #[test]
    fn config_entries_come_first_in_menus_the_last_one_first() {
        let mut bindings = KeyBindings::defaults(Platform::Linux);
        let errors = bindings.apply([
            ("alt+x", "next_tab"),
            ("alt+y", "next_tab"),
            ("ctrl+tab", "copy"),
        ]);
        assert!(errors.is_empty());
        let shown = |action| bindings.chords_for(action);
        assert_eq!(
            shown(Action::NextTab),
            ["alt+y", "alt+x", "super+alt+right", "ctrl+page_down"]
                .map(|c| c.parse::<KeyChord>().unwrap())
        );
        assert_eq!(
            bindings.chord_for(Action::Copy).unwrap().to_string(),
            "ctrl+tab"
        );
    }

    #[test]
    fn config_overrides_and_unbinds() {
        let mut bindings = KeyBindings::defaults(Platform::Linux);
        let errors = bindings.apply([
            ("ctrl+shift+t", "unbind"),
            ("alt+t", "new_tab"),
            ("ctrl+shift+d", "split:right"),
            ("bogus+x", "new_tab"),
            ("ctrl+y", "nope"),
        ]);
        assert_eq!(errors.len(), 2);
        assert_eq!(
            bindings.chord_for(Action::NewTab).unwrap().to_string(),
            "alt+t"
        );
        let ctrl_shift_t = KeyEvent::text(KeyCode::KeyT, Mods::CTRL | Mods::SHIFT, "t");
        assert_eq!(bindings.lookup(&ctrl_shift_t), None);
    }

    #[test]
    fn parses_key_sequences() {
        let sequence = |text: &str| text.parse::<KeySequence>();
        let chord = |text: &str| SequenceKey::Chord(text.parse().unwrap());
        assert_eq!(
            sequence("ctrl+f a"),
            Ok(KeySequence {
                first: chord("ctrl+f"),
                second: chord("a"),
            })
        );
        let prefix_shift_n = sequence("Prefix+Shift+N").unwrap();
        assert_eq!(prefix_shift_n.first, SequenceKey::Prefix);
        assert_eq!(prefix_shift_n.second, chord("shift+n"));
        assert_eq!(prefix_shift_n.to_string(), "prefix+shift+n");
        let twice = sequence("prefix+prefix").unwrap();
        assert_eq!(twice.second, SequenceKey::Prefix);
        assert_eq!(sequence("prefix a"), sequence("prefix+a"), "the same keys");
        for text in ["ctrl+f a", "prefix+a", "prefix+prefix", "ctrl+g prefix"] {
            assert_eq!(sequence(text).unwrap().to_string(), text);
        }
        for bad in ["a", "a b c", "prefix", "prefix+", "ctrl+f hyper+a", ""] {
            assert!(sequence(bad).is_err(), "{bad}");
        }
        // A key of `[keybindings]` is a chord when it can be one.
        assert!(matches!("ctrl+f".parse(), Ok(Shortcut::Chord(_))));
        assert!(matches!("prefix+f".parse(), Ok(Shortcut::Sequence(_))));
        assert!(matches!("ctrl+f f".parse(), Ok(Shortcut::Sequence(_))));
        assert!("ctrl+f+".parse::<Shortcut>().is_err());
    }

    #[test]
    fn labels_key_sequences_with_the_prefix_in_effect() {
        let sequence: KeySequence = "prefix+shift+n".parse().unwrap();
        let ctrl_f = "ctrl+f".parse().ok();
        assert_eq!(sequence.label(Platform::Linux, ctrl_f), "Ctrl+F, Shift+N");
        assert_eq!(
            sequence.label(Platform::MacOs, ctrl_f),
            "\u{2303}F, \u{21e7}N"
        );
        assert_eq!(sequence.label(Platform::Linux, None), "Prefix, Shift+N");
        assert_eq!(sequence.chords(None), None, "off without a prefix");
    }

    #[test]
    fn a_sequence_of_the_prefix_follows_the_prefix_chord() {
        let mut bindings = KeyBindings::default();
        assert!(bindings.apply([("prefix+n", "new_tab")]).is_empty());
        let ctrl_f = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
        let ctrl_b = KeyEvent::text(KeyCode::KeyB, Mods::CTRL, "b");
        let n = KeyEvent::text(KeyCode::KeyN, Mods::empty(), "n");
        assert_eq!(bindings.lookup_sequence_start(&ctrl_f), None, "no prefix");
        let chord = |text: &str| text.parse::<KeyChord>().unwrap();
        bindings.set_prefix(Some(chord("ctrl+f")));
        assert_eq!(
            bindings.lookup_sequence_start(&ctrl_f),
            Some(chord("ctrl+f"))
        );
        assert_eq!(
            bindings.lookup_sequence_end(chord("ctrl+f"), &n),
            Some(Action::NewTab)
        );
        bindings.set_prefix(Some(chord("ctrl+b")));
        assert_eq!(bindings.lookup_sequence_start(&ctrl_f), None);
        assert_eq!(
            bindings.lookup_sequence_start(&ctrl_b),
            Some(chord("ctrl+b"))
        );
        assert_eq!(
            bindings.lookup_sequence_end(chord("ctrl+b"), &n),
            Some(Action::NewTab)
        );
        // The release and the composing key of an input method start nothing.
        let release = KeyEvent {
            action: KeyAction::Release,
            ..ctrl_b.clone()
        };
        assert_eq!(bindings.lookup_sequence_start(&release), None);
        // The prefix starts a sequence also with no sequence of its own.
        let mut bare = KeyBindings::default();
        bare.set_prefix(Some(chord("ctrl+f")));
        assert!(bare.starts_sequence(&chord("ctrl+f")));
        // A later entry comes first, and `unbind` removes a sequence.
        assert!(bindings.apply([("ctrl+g a", "copy")]).is_empty());
        assert!(bindings.apply([("ctrl+g b", "copy")]).is_empty());
        let sequences: Vec<String> = bindings
            .sequences_for(Action::Copy)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(sequences, ["ctrl+g b", "ctrl+g a"]);
        assert!(bindings.apply([("ctrl+g b", "unbind")]).is_empty());
        assert_eq!(bindings.sequences_for(Action::Copy).len(), 1);
    }

    #[test]
    fn a_chord_makes_the_key_of_a_us_layout() {
        let event = "ctrl+f".parse::<KeyChord>().unwrap().key_event();
        assert_eq!(event.code, KeyCode::KeyF);
        assert_eq!(event.mods, Mods::CTRL);
        assert_eq!(event.unshifted, Some('f'));
        let event = "alt+3".parse::<KeyChord>().unwrap().key_event();
        assert_eq!(event.code, KeyCode::Digit3);
        let event = "ctrl+grave".parse::<KeyChord>().unwrap().key_event();
        assert_eq!(
            (event.code, event.unshifted),
            (KeyCode::Unidentified, Some('`'))
        );
        let event = "f5".parse::<KeyChord>().unwrap().key_event();
        assert_eq!((event.code, event.unshifted), (KeyCode::F5, None));
    }

    #[test]
    fn the_default_key_sequences_parse_and_use_the_prefix() {
        for (text, _) in PREFIX_DEFAULTS {
            let sequence: KeySequence = text.parse().unwrap();
            assert_eq!(sequence.first, SequenceKey::Prefix, "{text}");
        }
    }

    /// The default prefix table (ADR 0033) is the same on each platform: the table of
    /// herdr, `prefix+prefix` for the last pane, `prefix+f` to type the prefix key, the
    /// space numbers and the agents.
    #[test]
    fn the_default_prefix_table_is_the_same_on_each_platform() {
        use Direction::{Down, Left, Right, Up};
        let mut expected: Vec<(String, Action)> = [
            ("prefix+prefix", Action::FocusLastPane),
            ("prefix+f", Action::SendPrefix),
            ("prefix+space", Action::FirstAgent),
            ("prefix+a", Action::NextAgent),
            ("prefix+shift+a", Action::PreviousAgent),
            ("prefix+shift+n", Action::NewSpace),
            ("prefix+b", Action::ToggleSidebar),
            ("prefix+w", Action::NavigateSidebar),
            ("prefix+m", Action::NextMachine),
            ("prefix+shift+m", Action::PreviousMachine),
            ("prefix+shift+w", Action::RenameSpace),
            ("prefix+shift+d", Action::CloseSpace),
            ("prefix+c", Action::NewTab),
            ("prefix+n", Action::NextTab),
            ("prefix+p", Action::PreviousTab),
            ("prefix+h", Action::FocusPane(Left)),
            ("prefix+j", Action::FocusPane(Down)),
            ("prefix+k", Action::FocusPane(Up)),
            ("prefix+l", Action::FocusPane(Right)),
            ("prefix+v", Action::Split(Right)),
            ("prefix+minus", Action::Split(Down)),
            ("prefix+z", Action::ToggleZoom),
            ("prefix+x", Action::ClosePaneNow),
            ("prefix+?", Action::ShowShortcutsOverlay),
        ]
        .into_iter()
        .map(|(text, action)| (text.to_owned(), action))
        .collect();
        expected.extend((1..=9).map(|n| (format!("prefix+{n}"), Action::SelectSpace(n))));
        expected.extend((1..=9).map(|n| (format!("prefix+ctrl+{n}"), Action::MoveTabToSpace(n))));
        for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            let bindings = KeyBindings::defaults(platform);
            for (text, action) in &expected {
                let sequence: KeySequence = text.parse().unwrap();
                assert!(
                    bindings.sequences_for(*action).contains(&sequence),
                    "{platform:?}: {text} = {action}"
                );
            }
            assert_eq!(bindings.sequences().count(), expected.len(), "{platform:?}");
        }
    }

    #[test]
    fn prefix_question_matches_us_and_nordic_shifted_question_mark() {
        let mut bindings = KeyBindings::defaults(Platform::Linux);
        let ctrl_f: KeyChord = "ctrl+f".parse().unwrap();
        bindings.set_prefix(Some(ctrl_f));

        // US layout: Shift+/ produces "?".
        let us_q = KeyEvent {
            unshifted: Some('/'),
            text: Some("?".to_owned()),
            ..KeyEvent::press(KeyCode::Slash, Mods::SHIFT)
        };
        assert_eq!(
            bindings.lookup_sequence_end(ctrl_f, &us_q),
            Some(Action::ShowShortcutsOverlay)
        );

        // Finnish/Nordic layout: Shift++ (physical Minus key) produces "?".
        let fi_q = KeyEvent {
            unshifted: Some('+'),
            text: Some("?".to_owned()),
            ..KeyEvent::press(KeyCode::Minus, Mods::SHIFT)
        };
        assert_eq!(
            bindings.lookup_sequence_end(ctrl_f, &fi_q),
            Some(Action::ShowShortcutsOverlay)
        );

        // Unshifted "?" on a layout that has a dedicated key.
        let direct_q = KeyEvent {
            unshifted: Some('?'),
            text: Some("?".to_owned()),
            ..KeyEvent::press(KeyCode::Slash, Mods::empty())
        };
        assert_eq!(
            bindings.lookup_sequence_end(ctrl_f, &direct_q),
            Some(Action::ShowShortcutsOverlay)
        );

        // Shift+A stays shift+a (PreviousAgent) and never falls back to a (NextAgent).
        let shift_a = KeyEvent {
            unshifted: Some('a'),
            text: Some("A".to_owned()),
            ..KeyEvent::press(KeyCode::KeyA, Mods::SHIFT)
        };
        assert_eq!(
            bindings.lookup_sequence_end(ctrl_f, &shift_a),
            Some(Action::PreviousAgent)
        );

        // Shift+Space does not match a plain Space binding.
        let mut space_bindings = KeyBindings::default();
        space_bindings.set_prefix(Some(ctrl_f));
        assert!(space_bindings.apply([("prefix+space", "copy")]).is_empty());
        let shift_space = KeyEvent {
            unshifted: Some(' '),
            text: Some(" ".to_owned()),
            ..KeyEvent::press(KeyCode::Space, Mods::SHIFT)
        };
        assert_eq!(
            space_bindings.lookup_sequence_end(ctrl_f, &shift_space),
            None
        );
    }

    #[test]
    fn prefix_ctrl_digits_match_move_tab_to_space() {
        let mut bindings = KeyBindings::defaults(Platform::Linux);
        let ctrl_f: KeyChord = "ctrl+f".parse().unwrap();
        bindings.set_prefix(Some(ctrl_f));

        let digits = [
            (KeyCode::Digit1, '1', 1),
            (KeyCode::Digit2, '2', 2),
            (KeyCode::Digit3, '3', 3),
            (KeyCode::Digit4, '4', 4),
            (KeyCode::Digit5, '5', 5),
            (KeyCode::Digit6, '6', 6),
            (KeyCode::Digit7, '7', 7),
            (KeyCode::Digit8, '8', 8),
            (KeyCode::Digit9, '9', 9),
        ];
        for (code, ch, n) in digits {
            let with_unshifted = KeyEvent {
                unshifted: Some(ch),
                text: None,
                ..KeyEvent::press(code, Mods::CTRL)
            };
            assert_eq!(
                bindings.lookup_sequence_end(ctrl_f, &with_unshifted),
                Some(Action::MoveTabToSpace(n)),
                "Ctrl+{ch} with unshifted"
            );

            let without_unshifted = KeyEvent {
                unshifted: None,
                text: None,
                ..KeyEvent::press(code, Mods::CTRL)
            };
            assert_eq!(
                bindings.lookup_sequence_end(ctrl_f, &without_unshifted),
                Some(Action::MoveTabToSpace(n)),
                "Ctrl+{ch} without unshifted"
            );
        }

        let shift_1 = KeyEvent {
            unshifted: Some('1'),
            text: Some("!".to_owned()),
            ..KeyEvent::press(KeyCode::Digit1, Mods::SHIFT)
        };
        assert_eq!(bindings.lookup_sequence_end(ctrl_f, &shift_1), None);
    }

    #[test]
    fn send_bindings_parse_decode_and_round_trip() {
        // send_escape: literal bytes after ESC, no backslash unescaping.
        let esc: SendBinding = "send_escape:b".parse().unwrap();
        assert_eq!(esc.kind, SendKind::Escape);
        assert_eq!(esc.value, "b");
        assert_eq!(esc.bytes, b"\x1bb");
        assert_eq!(esc.scope, SendScope::Always);
        assert_eq!(esc.to_string(), "send_escape:b");
        assert_eq!(esc.hex_preview(), "1B 62");
        assert_eq!(esc.summary(), "Send Escape Sequence \"b\"");

        let lit: SendBinding = r"send_escape:\n[1;5D".parse().unwrap();
        assert_eq!(lit.bytes, b"\x1b\\n[1;5D");
        assert_eq!(lit.to_string(), r"send_escape:\n[1;5D");

        // primary: prefix sets PrimaryScreen scope.
        let primary: SendBinding = "primary:send_escape:b".parse().unwrap();
        assert_eq!(primary.scope, SendScope::PrimaryScreen);
        assert_eq!(primary.bytes, b"\x1bb");
        assert_eq!(primary.to_string(), "primary:send_escape:b");

        // send_text: decodes \n, \r, \t, \e, \0, \xHH, \\.
        let text: SendBinding = r"send_text:git status\r\n\t\e\0\x7f\\".parse().unwrap();
        assert_eq!(text.kind, SendKind::Text);
        assert_eq!(text.bytes, b"git status\r\n\t\x1b\0\x7f\\");
        assert_eq!(text.to_string(), r"send_text:git status\r\n\t\e\0\x7f\\");

        // send_hex: space-separated hex pairs with or without 0x, case-insensitive.
        let hex1: SendBinding = "send_hex:1b 7f".parse().unwrap();
        assert_eq!(hex1.bytes, vec![0x1b, 0x7f]);
        assert_eq!(hex1.hex_preview(), "1B 7F");
        let hex2: SendBinding = "primary:send_hex:0x1B 0X08 0a".parse().unwrap();
        assert_eq!(hex2.scope, SendScope::PrimaryScreen);
        assert_eq!(hex2.bytes, vec![0x1b, 0x08, 0x0a]);
        assert_eq!(hex2.to_string(), "primary:send_hex:0x1B 0X08 0a");

        // Empty and invalid payloads fail cleanly.
        for bad in [
            "send_escape:",
            "send_text:",
            "send_hex:",
            "send_hex:   ",
            "send_hex:zz",
            "send_hex:123",
            "send_hex:0x",
            r"send_text:foo\",
            r"send_text:\q",
            r"send_text:\x1",
            r"send_text:\xgg",
            "primary:new_tab",
            "primary:unbind",
        ] {
            assert!(bad.parse::<Binding>().is_err(), "`{bad}` must be rejected");
        }
    }

    #[test]
    fn default_word_movement_is_present_on_all_platforms() {
        let left = KeyEvent::press(KeyCode::ArrowLeft, Mods::CTRL);
        let right = KeyEvent::press(KeyCode::ArrowRight, Mods::CTRL);
        for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            let bindings = KeyBindings::defaults(platform);
            assert_eq!(bindings.lookup(&left), None);
            assert_eq!(bindings.lookup(&right), None);
            let lb = bindings.lookup_binding(&left).unwrap().as_send().unwrap();
            assert_eq!(lb.scope, SendScope::PrimaryScreen);
            assert_eq!(lb.bytes, b"\x1bb");
            let rb = bindings.lookup_binding(&right).unwrap().as_send().unwrap();
            assert_eq!(rb.scope, SendScope::PrimaryScreen);
            assert_eq!(rb.bytes, b"\x1bf");
            assert_eq!(bindings.send_bindings().len(), 2);
        }
    }
}
