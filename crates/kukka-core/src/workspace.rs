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

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kukka_vt::{
    ClipboardTarget, GridSize, KeyAction, KeyCode, KeyEvent, MouseAction, MouseButton, MouseEvent,
    Scroll, SearchQuery, SearchStatus,
};
use parking_lot::Mutex;

use crate::action::{Action, Direction, KeyBindings, KeyChord, Platform};
use crate::config::{
    Appearance, Config, ConfigDiagnostic, ConfigError, ConfigFile, ConfigValue, ConfigWatcher,
};
use crate::layout::{
    LayoutRects, PaneId, Rect, SplitId, Tab, TabId, TabSnapshot, WindowId, WindowLayout,
};
use crate::session::{Error, Event, MouseOutcome, PasteOutcome, Result, Session};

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
    /// Show the find bar for a pane; it calls [`Workspace::search`].
    ShowFind {
        pane: PaneId,
    },
    /// The selected search match moved (find next/previous).
    SearchUpdated {
        pane: PaneId,
        status: SearchStatus,
    },
    /// A window's font size changed (points); relayout its panes.
    FontSizeChanged {
        window: WindowId,
        points: f32,
    },
    ToggleFullscreen(WindowId),
    /// Open the config file in the user's editor (it exists; a template was written if not).
    OpenConfig(PathBuf),
    /// The config file was (re)loaded; `warnings` lists entries that were ignored, with
    /// their line and column. Clear a config problem banner when this has none.
    ConfigReloaded {
        warnings: Vec<ConfigDiagnostic>,
    },
    /// The config file failed to load (with the line and column of the problem); the
    /// previous config stays in effect.
    ConfigFailed(ConfigDiagnostic),
    /// The user asked to quit.
    Quit,
}

/// A window as plain data.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSnapshot {
    pub id: WindowId,
    pub active_tab: usize,
    pub font_size: f32,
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
    pub enabled: bool,
    /// For toggles (zoom) and radio items (the selected tab).
    pub checked: bool,
}

struct Pane {
    session: Arc<Session>,
    window: WindowId,
}

struct Window {
    id: WindowId,
    layout: WindowLayout,
    font_size: f32,
    focused: bool,
}

/// How far one `resize_pane` step moves a divider, as a share of the split.
const RESIZE_STEP: f32 = 0.05;
const FONT_SIZE_RANGE: (f32, f32) = (6.0, 72.0);

/// The app model; see the module docs.
pub struct Workspace {
    config: Config,
    config_file: Option<ConfigFile>,
    appearance: Appearance,
    platform: Platform,
    bindings: KeyBindings,
    windows: Vec<Window>,
    panes: HashMap<PaneId, Pane>,
    /// Keys whose press ran a shortcut; their releases are swallowed too.
    consumed_keys: HashSet<KeyCode>,
    events: Vec<WorkspaceEvent>,
    notifier: Notifier,
    notify_pending: Arc<AtomicBool>,
    /// A config the watcher loaded, applied on the UI thread in `poll_events`.
    reloaded: Arc<Mutex<Option<std::result::Result<Config, ConfigError>>>>,
    _watcher: Option<ConfigWatcher>,
}

impl Workspace {
    /// A workspace with `config` and no config file. Returns config warnings.
    pub fn new(config: Config, notifier: Notifier) -> (Self, Vec<ConfigDiagnostic>) {
        let platform = Platform::current();
        let bindings = config.keybindings(platform).0;
        let warnings = config.diagnostics(platform);
        let workspace = Self {
            config,
            config_file: None,
            appearance: Appearance::Dark,
            platform,
            bindings,
            windows: Vec::new(),
            panes: HashMap::new(),
            consumed_keys: HashSet::new(),
            events: Vec::new(),
            notifier,
            notify_pending: Arc::new(AtomicBool::new(false)),
            reloaded: Arc::new(Mutex::new(None)),
            _watcher: None,
        };
        (workspace, warnings)
    }

    /// Load the config file (at `path`, or the platform location) and reload it whenever
    /// it changes. A broken file falls back to the defaults; problems are returned.
    pub fn load(path: Option<PathBuf>, notifier: Notifier) -> (Self, Vec<ConfigDiagnostic>) {
        let file = path
            .map(ConfigFile::new)
            .or_else(ConfigFile::at_default_path);
        let mut diagnostics = Vec::new();
        let config = file
            .as_ref()
            .map(ConfigFile::load)
            .transpose()
            .unwrap_or_else(|err| {
                diagnostics.push(err.diagnostic());
                None
            })
            .unwrap_or_default();
        let (mut workspace, warnings) = Self::new(config, notifier);
        diagnostics.extend(warnings);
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
                Err(err) => diagnostics.push(ConfigDiagnostic::new(format!(
                    "config hot reload is off: {err}"
                ))),
            }
            workspace.config_file = Some(file);
        }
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

    /// The renderer font for a window at its current size: pass it to
    /// `Renderer::new` / `Renderer::set_font`.
    pub fn font_config(&self, window: WindowId) -> kukka_text::FontConfig {
        let points = self
            .window(window)
            .map_or(self.config.font.size, |w| w.font_size);
        self.config.font_config(points)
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
        let size = size
            .unwrap_or_else(|| GridSize::new(self.config.window.columns, self.config.window.rows));
        let window = WindowId::new();
        let pane = self.spawn_pane(window, size, None)?;
        self.windows.push(Window {
            id: window,
            layout: WindowLayout::new(pane),
            font_size: self.config.font.size,
            focused: true,
        });
        self.push(WorkspaceEvent::WindowOpened(window));
        self.push(WorkspaceEvent::LayoutChanged(window));
        Ok(window)
    }

    pub fn windows(&self) -> Vec<WindowId> {
        self.windows.iter().map(|w| w.id).collect()
    }

    pub fn snapshot(&self, window: WindowId) -> Option<WindowSnapshot> {
        let w = self.window(window)?;
        Some(WindowSnapshot {
            id: w.id,
            active_tab: w.layout.active_index(),
            font_size: w.font_size,
            tabs: w
                .layout
                .tabs()
                .iter()
                .map(|tab| tab.snapshot(self.tab_title(tab)))
                .collect(),
        })
    }

    /// Pane and divider rectangles of a tab inside `area`, with `gap` between panes.
    pub fn layout_rects(&self, tab: TabId, area: Rect, gap: f32) -> Option<LayoutRects> {
        Some(self.find_tab(tab)?.rects(area, gap))
    }

    /// Tell the workspace whether a window has keyboard focus (forwarded to its focused
    /// pane, which reports it to programs and draws a hollow cursor when unfocused).
    pub fn set_window_focused(&mut self, window: WindowId, focused: bool) {
        let Some(w) = self.window_mut(window) else {
            return;
        };
        w.focused = focused;
        if let Some(pane) = self.focused_pane(window) {
            self.with_session(pane, |s| s.focus(focused));
        }
    }

    /// Close a window and hang up all its panes.
    pub fn close_window(&mut self, window: WindowId) {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        let w = self.windows.remove(index);
        for tab in w.layout.tabs() {
            for pane in tab.panes() {
                self.drop_pane(pane);
            }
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

    pub fn window_of(&self, pane: PaneId) -> Option<WindowId> {
        self.panes.get(&pane).map(|p| p.window)
    }

    /// The focused pane of a window's active tab.
    pub fn focused_pane(&self, window: WindowId) -> Option<PaneId> {
        let w = self.window(window)?;
        (!w.layout.is_empty()).then(|| w.layout.active_tab().focused())
    }

    /// The pane's title: what its program set, or `kukka`.
    pub fn pane_title(&self, pane: PaneId) -> String {
        self.session(pane)
            .map(Session::title)
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "kukka".to_owned())
    }

    /// Focus a pane (e.g. it was clicked), selecting its tab.
    pub fn focus_pane(&mut self, pane: PaneId) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        self.change_layout(window, |layout| {
            let Some(index) = layout.tab_of(pane) else {
                return false;
            };
            layout.select_tab(index);
            layout.tab_mut(index).is_some_and(|tab| tab.focus(pane))
        })
    }

    pub fn select_tab(&mut self, window: WindowId, tab: TabId) -> bool {
        self.change_layout(window, |layout| {
            layout
                .tab_index(tab)
                .is_some_and(|index| layout.select_tab(index))
        })
    }

    /// Set a tab's title; `None` follows the focused pane's title again.
    pub fn set_tab_title(&mut self, tab: TabId, title: Option<String>) -> bool {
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

    /// Move a tab to position `index` (clamped) of `window`, or into a new window when
    /// `None` (drag-out, "Move Tab to New Window"). Moving within the same window reorders.
    /// The moved tab becomes the destination's active tab; a source window left without
    /// tabs closes. Emits `LayoutChanged` for both windows, plus `WindowOpened` /
    /// `WindowClosed` as needed. Returns the destination window.
    pub fn move_tab_to(
        &mut self,
        tab: TabId,
        window: Option<WindowId>,
        index: usize,
    ) -> Option<WindowId> {
        let source = self.window_of_tab(tab)?;
        if window.is_some_and(|w| self.window(w).is_none()) {
            return None;
        }
        let touched: Vec<WindowId> = std::iter::once(source).chain(window).collect();
        let focused_before = self.keyboard_focus(&touched);
        let font_size = self.window(source)?.font_size;
        let moved = {
            let layout = &mut self.window_mut(source)?.layout;
            let from = layout.tab_index(tab)?;
            layout.take_tab(from)?
        };
        let panes = moved.panes();
        let destination = match window.and_then(|w| self.windows.iter().position(|x| x.id == w)) {
            Some(i) => {
                self.windows[i].layout.insert_tab(index, moved);
                self.windows[i].id
            }
            None => {
                let id = WindowId::new();
                self.windows.push(Window {
                    id,
                    layout: WindowLayout::from_tab(moved),
                    font_size,
                    focused: true,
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
        if source != destination {
            if self.window(source).is_some_and(|w| w.layout.is_empty()) {
                self.windows.retain(|w| w.id != source);
                self.push(WorkspaceEvent::WindowClosed(source));
            } else {
                self.push(WorkspaceEvent::LayoutChanged(source));
            }
        }
        self.push(WorkspaceEvent::LayoutChanged(destination));
        self.sync_focus(&focused_before, &[source, destination]);
        Some(destination)
    }

    /// Move a divider: set its split's ratio (0..1, clamped away from the edges). Use
    /// [`crate::DividerRect::ratio_at`] to turn a pointer position into a ratio.
    pub fn set_split_ratio(&mut self, split: SplitId, ratio: f32) -> bool {
        let Some(window) = self
            .windows
            .iter()
            .find(|w| w.layout.tabs().iter().any(|t| t.has_split(split)))
            .map(|w| w.id)
        else {
            return false;
        };
        self.change_layout(window, |layout| {
            let index = layout.tabs().iter().position(|t| t.has_split(split));
            index
                .and_then(|i| layout.tab_mut(i))
                .is_some_and(|tab| tab.set_ratio(split, ratio))
        })
    }

    /// Close a pane (its tab and window too if it was the last).
    pub fn close_pane(&mut self, pane: PaneId) {
        let Some(window) = self.window_of(pane) else {
            return;
        };
        self.drop_pane(pane);
        self.change_layout(window, |layout| {
            layout.close_pane(pane).is_some() || layout.is_empty()
        });
        if self.window(window).is_some_and(|w| w.layout.is_empty()) {
            self.windows.retain(|w| w.id != window);
            self.push(WorkspaceEvent::WindowClosed(window));
        }
    }

    // ---- input --------------------------------------------------------------------

    /// The action a key event is bound to, if any.
    pub fn lookup_key(&self, event: &KeyEvent) -> Option<Action> {
        self.bindings.lookup(event)
    }

    /// Handle a key for `pane`: a shortcut runs its action, anything else goes to the
    /// terminal. Returns whether the key was used.
    pub fn key(&mut self, pane: PaneId, event: &KeyEvent) -> Result<bool> {
        if event.action == KeyAction::Release && self.consumed_keys.remove(&event.code) {
            return Ok(true);
        }
        if let Some(action) = self.lookup_key(event) {
            self.consumed_keys.insert(event.code);
            self.perform(action, pane)?;
            return Ok(true);
        }
        match self.session(pane) {
            Some(session) => session.key(event),
            None => Ok(false),
        }
    }

    /// Handle a mouse event for `pane`: reporting, selection (with copy-on-select and the
    /// Linux primary selection) and wheel scrolling. A press also focuses the pane.
    pub fn mouse(&mut self, pane: PaneId, event: &MouseEvent) -> Result<MouseOutcome> {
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
        if event.action == MouseAction::Press
            && self.window_of(pane).and_then(|w| self.focused_pane(w)) != Some(pane)
        {
            self.focus_pane(pane);
        }
        Ok(outcome)
    }

    /// Paste clipboard text into a pane. With `confirm_paste` on, text that could run
    /// commands returns [`PasteOutcome::NeedsConfirmation`]; ask, then call
    /// [`Workspace::paste_unchecked`].
    pub fn paste(&mut self, pane: PaneId, text: &str) -> Result<PasteOutcome> {
        let Some(session) = self.session(pane) else {
            return Ok(PasteOutcome::Pasted);
        };
        if self.config.clipboard.confirm_paste {
            session.paste(text)
        } else {
            session.paste_unchecked(text).map(|()| PasteOutcome::Pasted)
        }
    }

    pub fn paste_unchecked(&mut self, pane: PaneId, text: &str) -> Result<()> {
        match self.session(pane) {
            Some(session) => session.paste_unchecked(text),
            None => Ok(()),
        }
    }

    /// Precise (trackpad) scrolling in lines; negative scrolls up into history. Fractions
    /// accumulate per pane. Routed like wheel events: reported to programs that enabled
    /// mouse reporting, arrow keys on the alternate screen with DECSET 1007, otherwise the
    /// viewport scrolls.
    pub fn scroll(&self, pane: PaneId, delta_lines: f64) -> Result<MouseOutcome> {
        match self.session(pane) {
            Some(session) => session.scroll_lines(delta_lines),
            None => Ok(MouseOutcome::Ignored),
        }
    }

    /// Search a pane's screen and scrollback for literal text (smart case); an empty
    /// needle closes the search.
    pub fn search(&mut self, pane: PaneId, needle: &str) -> Result<SearchStatus> {
        self.search_query(pane, &SearchQuery::literal(needle))
    }

    /// Search with a full query (regex, case mode). All matches are highlighted in the
    /// pane's frames; an invalid regex is an error for the find bar to show.
    pub fn search_query(&mut self, pane: PaneId, query: &SearchQuery) -> Result<SearchStatus> {
        match self.session(pane) {
            Some(session) => session.search_query(query),
            None => Ok(SearchStatus::default()),
        }
    }

    // ---- actions ------------------------------------------------------------------

    /// Every action with its id, title, shortcuts and state for `target`.
    pub fn actions(&self, target: PaneId) -> Vec<ActionInfo> {
        Action::all()
            .into_iter()
            .map(|action| self.action_info(action, target))
            .collect()
    }

    pub fn action_info(&self, action: Action, target: PaneId) -> ActionInfo {
        let (enabled, checked) = self.action_state(action, target);
        ActionInfo {
            action,
            id: action.id(),
            title: action.title(),
            shortcuts: self.bindings.chords_for(action),
            enabled,
            checked,
        }
    }

    fn action_state(&self, action: Action, target: PaneId) -> (bool, bool) {
        let session = self.session(target);
        let window = self.window_of(target).and_then(|w| self.window(w));
        let tab = window.and_then(|w| w.layout.tab_of(target).map(|i| &w.layout.tabs()[i]));
        let tabs = window.map_or(0, |w| w.layout.tabs().len());
        let split = tab.is_some_and(Tab::is_split);
        match action {
            Action::Copy => (session.is_some_and(Session::has_selection), false),
            Action::FindNext | Action::FindPrevious => {
                (session.is_some_and(Session::search_active), false)
            }
            Action::ToggleZoom => (split, tab.is_some_and(Tab::is_zoomed)),
            Action::FocusPane(dir) => (tab.is_some_and(|t| t.neighbor(dir).is_some()), false),
            Action::FocusNextPane
            | Action::FocusPreviousPane
            | Action::ResizePane(_)
            | Action::EqualizePanes => (split, false),
            Action::NextTab | Action::PreviousTab | Action::MoveTab(_) => (tabs > 1, false),
            Action::SelectTab(n) => {
                let index = if n == 0 {
                    tabs.checked_sub(1)
                } else {
                    Some(usize::from(n) - 1)
                };
                let active = window.map(|w| w.layout.active_index());
                (
                    index.is_some_and(|i| i < tabs),
                    index.is_some() && index == active,
                )
            }
            Action::OpenConfig | Action::ReloadConfig => (self.config_file.is_some(), false),
            Action::Unbind => (false, false),
            _ => (session.is_some(), false),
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
        let Some(window) = self.window_of(target) else {
            return Ok(false);
        };
        let Some(session) = self.session(target) else {
            return Ok(false);
        };
        let size = session.size();
        match action {
            Action::NewWindow => {
                self.open_window(Some(size))?;
            }
            Action::NewTab => {
                let pane = self.spawn_pane(window, size, Some(target))?;
                self.change_layout(window, |layout| {
                    layout.add_tab(pane);
                    true
                });
            }
            Action::Split(dir) => {
                let pane = self.spawn_pane(window, half(size, dir), Some(target))?;
                self.change_layout(window, |layout| {
                    let index = layout.tab_of(target);
                    index
                        .and_then(|i| layout.tab_mut(i))
                        .is_some_and(|tab| tab.split(target, dir, pane))
                });
            }
            Action::ClosePane => self.close_pane(target),
            Action::CloseTab => {
                let panes = self
                    .window(window)
                    .and_then(|w| w.layout.tab_of(target).map(|i| w.layout.tabs()[i].panes()))
                    .unwrap_or_default();
                for pane in panes {
                    self.close_pane(pane);
                }
            }
            Action::CloseWindow => self.close_window(window),
            Action::FocusPane(dir) => {
                return Ok(self.change_tab(target, |tab| tab.focus_direction(dir).is_some()));
            }
            Action::FocusNextPane | Action::FocusPreviousPane => {
                let forward = action == Action::FocusNextPane;
                return Ok(self.change_tab(target, |tab| {
                    let before = tab.focused();
                    tab.focus_next(forward) != before
                }));
            }
            Action::ResizePane(dir) => {
                return Ok(self.change_tab(target, |tab| tab.resize(dir, RESIZE_STEP)));
            }
            Action::EqualizePanes => {
                return Ok(self.change_tab(target, |tab| {
                    tab.equalize();
                    tab.is_split()
                }));
            }
            Action::ToggleZoom => {
                return Ok(self.change_tab(target, |tab| {
                    tab.toggle_zoom();
                    tab.is_split()
                }));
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
            Action::Copy => {
                let Some(text) = session.selected_text().filter(|t| !t.is_empty()) else {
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
            Action::SelectAll => session.select_all()?,
            Action::Find => self.push(WorkspaceEvent::ShowFind { pane: target }),
            Action::FindNext | Action::FindPrevious => {
                if !session.search_active() {
                    return Ok(false);
                }
                // "Next" walks from the newest output into history, like a find bar that
                // starts at the prompt.
                let status = session.search_next(action == Action::FindNext)?;
                self.push(WorkspaceEvent::SearchUpdated {
                    pane: target,
                    status,
                });
            }
            Action::ScrollLineUp => session.scroll(Scroll::Lines(-1)),
            Action::ScrollLineDown => session.scroll(Scroll::Lines(1)),
            Action::ScrollPageUp => session.scroll(Scroll::Pages(-1)),
            Action::ScrollPageDown => session.scroll(Scroll::Pages(1)),
            Action::ScrollToTop => session.scroll(Scroll::Top),
            Action::ScrollToBottom => session.scroll(Scroll::Bottom),
            Action::ScrollToPrompt(n) => session.scroll(Scroll::Prompt(isize::from(n))),
            Action::ClearScrollback => session.clear_scrollback(),
            Action::ResetTerminal => session.reset(),
            Action::IncreaseFontSize | Action::DecreaseFontSize | Action::ResetFontSize => {
                let default = self.config.font.size;
                let Some(w) = self.window_mut(window) else {
                    return Ok(false);
                };
                let points = match action {
                    Action::IncreaseFontSize => w.font_size + 1.0,
                    Action::DecreaseFontSize => w.font_size - 1.0,
                    _ => default,
                }
                .clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1);
                if points == w.font_size {
                    return Ok(false);
                }
                w.font_size = points;
                self.push(WorkspaceEvent::FontSizeChanged { window, points });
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
                self.push(WorkspaceEvent::OpenConfig(file.path().to_owned()));
            }
            Action::ReloadConfig => {
                let Some(file) = &self.config_file else {
                    return Ok(false);
                };
                let result = file.load();
                self.apply_config(result);
            }
            Action::Quit => self.push(WorkspaceEvent::Quit),
            Action::Unbind => return Ok(false),
        }
        Ok(true)
    }

    // ---- events -------------------------------------------------------------------

    /// Drain everything that happened since the last call: session events from every pane
    /// (exited panes are closed when `close_on_exit` is set), config reloads, and the
    /// workspace's own events. Call it on every notification.
    pub fn poll_events(&mut self) -> Vec<WorkspaceEvent> {
        self.notify_pending.store(false, Ordering::Release);
        let reloaded = self.reloaded.lock().take();
        if let Some(result) = reloaded {
            self.apply_config(result);
        }
        let mut exited = Vec::new();
        for (&pane, state) in &self.panes {
            for event in state.session.poll_events() {
                if matches!(event, Event::ChildExited(_)) {
                    exited.push(pane);
                }
                self.events.push(WorkspaceEvent::Pane { pane, event });
            }
        }
        if self.config.terminal.close_on_exit {
            for pane in exited {
                self.close_pane(pane);
            }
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
        self.windows
            .iter()
            .find(|w| w.layout.tab_index(tab).is_some())
            .map(|w| w.id)
    }

    fn find_tab(&self, tab: TabId) -> Option<&Tab> {
        self.windows
            .iter()
            .flat_map(|w| w.layout.tabs())
            .find(|t| t.id() == tab)
    }

    fn tab_title(&self, tab: &Tab) -> String {
        tab.title
            .clone()
            .unwrap_or_else(|| self.pane_title(tab.focused()))
    }

    fn with_session(&self, pane: PaneId, f: impl FnOnce(&Session)) {
        if let Some(session) = self.session(pane) {
            f(session);
        }
    }

    fn push(&mut self, event: WorkspaceEvent) {
        self.events.push(event);
        if !self.notify_pending.swap(true, Ordering::AcqRel) {
            (self.notifier)(Notify::Workspace);
        }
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
        self.sync_focus(&before, &[window]);
        self.push(WorkspaceEvent::LayoutChanged(window));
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

    /// Tell sessions that gained or lost keyboard focus since `before`.
    fn sync_focus(&self, before: &[PaneId], windows: &[WindowId]) {
        let after = self.keyboard_focus(windows);
        for pane in before.iter().filter(|p| !after.contains(p)) {
            self.with_session(*pane, |s| s.focus(false));
        }
        for pane in after.iter().filter(|p| !before.contains(p)) {
            self.with_session(*pane, |s| s.focus(true));
        }
    }

    /// Mutate the tab holding `pane`.
    fn change_tab(&mut self, pane: PaneId, f: impl FnOnce(&mut Tab) -> bool) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        self.change_layout(window, |layout| {
            let index = layout.tab_of(pane);
            index.and_then(|i| layout.tab_mut(i)).is_some_and(f)
        })
    }

    fn spawn_pane(
        &mut self,
        window: WindowId,
        size: GridSize,
        cwd_from: Option<PaneId>,
    ) -> Result<PaneId> {
        let pane = PaneId::new();
        let mut config = self.config.session_config(None, self.appearance, size);
        // New tabs and splits start where the current pane's shell is.
        if let Some(cwd) = cwd_from
            .and_then(|p| self.session(p))
            .and_then(Session::cwd)
            .map(|cwd| cwd.path)
            .filter(|path| path.is_dir())
        {
            config.cwd = Some(cwd);
        }
        let notifier = self.notifier.clone();
        let session = Session::spawn(config, Arc::new(move || notifier(Notify::Pane(pane))))?;
        let session = Arc::new(session);
        self.panes.insert(pane, Pane { session, window });
        Ok(pane)
    }

    /// Hang up a pane's session and forget it (render threads may still hold a handle).
    fn drop_pane(&mut self, pane: PaneId) {
        if let Some(p) = self.panes.remove(&pane) {
            p.session.close();
        }
    }

    fn apply_theme(&mut self) {
        let theme = self.config.theme(self.appearance, None).0;
        for pane in self.panes.values() {
            // Only fails on engine allocation errors; the old colours stay then.
            let _ = pane.session.set_theme(theme.clone());
        }
    }

    fn apply_config(&mut self, result: std::result::Result<Config, ConfigError>) {
        match result {
            Ok(config) => {
                let old_size = self.config.font.size;
                self.config = config;
                self.bindings = self.config.keybindings(self.platform).0;
                let warnings = self.config.diagnostics(self.platform);
                self.apply_theme();
                let new_size = self.config.font.size;
                if new_size != old_size {
                    let ids = self.windows();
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
                self.push(WorkspaceEvent::ConfigReloaded { warnings });
            }
            Err(err) => self.push(WorkspaceEvent::ConfigFailed(err.diagnostic())),
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // Hang up every child and stop notifications, even for sessions a render thread
        // still holds.
        for pane in self.panes.values() {
            pane.session.close();
        }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::layout::LayoutNodeKind;
    use kukka_frame::Frame;
    use kukka_vt::Mods;
    use parking_lot::Condvar;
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
        assert_eq!(snapshot.tabs[0].title, "kukka");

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
            .layout_rects(tab, Rect::new(0.0, 0.0, 800.0, 600.0), 4.0)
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
        let size = ws.config().font.size + 1.0;
        assert_eq!(
            ws.poll_events(),
            vec![
                WorkspaceEvent::PasteRequested {
                    pane,
                    target: ClipboardTarget::Standard
                },
                WorkspaceEvent::ShowFind { pane },
                WorkspaceEvent::FontSizeChanged {
                    window,
                    points: size
                },
                WorkspaceEvent::Quit,
            ]
        );
        assert!(
            !ws.perform(Action::Copy, pane).unwrap(),
            "no selection to copy"
        );
        assert!(ws.perform_id("explode", pane).is_err());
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
}
