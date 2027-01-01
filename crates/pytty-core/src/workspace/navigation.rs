//! Navigation mode: the keyboard moves a selection through the sidebar of a window, the
//! spaces list and the agents list (ADR 0032). The mode is in the core, as copy mode is: the
//! core keeps the selection and gets the keys of the mode in [`Workspace::key`] before the
//! program does. The keyboard focus stays in the terminal, so the sidebar of the frontend
//! never gets it. The frontend draws the selection ([`Workspace::sidebar_navigation`]) and
//! tells it to the screen reader.
//!
//! Keys: Up and Down or `k` and `j` move the selection in its list and wrap at its ends,
//! Tab goes to the next list (the machines list too, where it shows), Enter goes to the
//! selected space, agent pane or machine, 1 to 9 go to that space, and Esc goes back to the pane where the mode started. The three keys that go
//! somewhere end the mode. Shortcuts and key sequences run while the mode is on, and their
//! action ends it. Other keys do nothing. A change of the focus that does not come from the
//! mode (a click on a tab, `pytty focus`) ends the mode with no return.
//!
//! With `[sidebar] navigation_follows` the window shows each space or agent pane while the
//! selection moves. A machine shows only at Enter, because it can get a new tab then. The focus history does not record the panes that the mode only passes:
//! it is paused until the mode ends ([`Workspace::set_focus_history_paused`]). An agent
//! pane of another window does not show until Enter, because the mode does not bring a
//! window to the front for a row that the user only passes.

use std::collections::HashSet;

use pytty_vt::{KeyAction, KeyCode, KeyEvent, Mods};

use super::{AgentsListRow, Workspace, WorkspaceEvent};
use crate::layout::{PaneId, SpaceId, WindowId};

/// A row of the sidebar that navigation mode can select.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SidebarItem {
    /// A row of the machines list: its index in [`Workspace::machines`].
    Machine(usize),
    /// A row of the spaces list.
    Space(SpaceId),
    /// An agent row of the agents list ([`Workspace::agent_panes`]). The mode does not
    /// select a heading row.
    AgentPane(PaneId),
}

/// The selection of navigation mode in a window ([`Workspace::sidebar_navigation`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SidebarNavigation {
    pub item: SidebarItem,
    /// The index of the selected row in its list: in [`Workspace::machines`], in the spaces of
    /// [`Workspace::spaces`] that are on the machine on screen, or in the rows of [`Workspace::agents_list`], the heading rows included.
    pub row: usize,
}

/// Navigation mode while it is on.
pub(super) struct Navigation {
    window: WindowId,
    /// What the user selected.
    item: SidebarItem,
    /// The row of `item` in its list when the mode selected it. When `item` leaves the list,
    /// the selection is the row at this place, or the last row.
    row: usize,
    /// The space and the pane on screen when the mode started: Esc shows them again.
    start_space: SpaceId,
    start_pane: PaneId,
    /// `[sidebar] navigation_follows` when the mode started.
    follows: bool,
    /// The space and the focused pane of the window as the mode shows them. When they
    /// change and the mode did not change them, something else moved the focus.
    on_screen: (SpaceId, PaneId),
    /// The mode changes the space or the focus of the window now.
    moving: bool,
    /// The panes that the mode gave the focus (`navigation_follows`). A tmux pane of them
    /// told tmux, and tmux reports the change back later.
    shown: HashSet<PaneId>,
}

/// What a key does in navigation mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModeKey {
    Up,
    Down,
    /// Go to the next list.
    OtherList,
    Enter,
    Escape,
    /// Go to the space with this number (1 to 9).
    Space(u8),
}

impl ModeKey {
    /// What `event` does in the mode; `None` for a key that is not a key of the mode.
    fn of(event: &KeyEvent) -> Option<Self> {
        let held = event.mods & (Mods::CTRL | Mods::ALT | Mods::SUPER);
        match event.code {
            KeyCode::ArrowUp if held.is_empty() => return Some(Self::Up),
            KeyCode::ArrowDown if held.is_empty() => return Some(Self::Down),
            KeyCode::Tab if held.is_empty() => return Some(Self::OtherList),
            KeyCode::Enter | KeyCode::NumpadEnter if held.is_empty() => return Some(Self::Enter),
            KeyCode::Escape if held.is_empty() => return Some(Self::Escape),
            // Ctrl+[ is Esc in a terminal.
            KeyCode::BracketLeft if held == Mods::CTRL => return Some(Self::Escape),
            _ => {}
        }
        // Text with no key (an input method) is not a key of the mode.
        if !held.is_empty() || event.code == KeyCode::Unidentified {
            return None;
        }
        // The character of the layout: `k` on each keyboard where the key types `k`.
        let typed = event.text.as_deref().and_then(|text| {
            let mut chars = text.chars();
            chars.next().filter(|_| chars.next().is_none())
        });
        let unshifted = event
            .unshifted
            .filter(|_| !event.mods.contains(Mods::SHIFT));
        // `K` and `J` with Caps Lock too.
        match typed.or(unshifted).map(|c| c.to_ascii_lowercase()) {
            Some('k') => Some(Self::Up),
            Some('j') => Some(Self::Down),
            Some(digit @ '1'..='9') => Some(Self::Space(digit as u8 - b'0')),
            _ => None,
        }
    }
}

/// The agent row of `pane` in `agents` (the rows of [`Workspace::sidebar_rows`]): its index
/// in the list on screen and its pane. When `pane` is not in the list, the first agent row
/// at `place` or after it, else the last agent row. `None` when the list has no agent row.
fn agent_row(agents: &[(usize, PaneId)], pane: PaneId, place: usize) -> Option<(usize, PaneId)> {
    let found = agents.iter().find(|&&(_, p)| p == pane);
    let at_place = || agents.iter().find(|&&(row, _)| row >= place);
    found.or_else(at_place).or(agents.last()).copied()
}

impl Workspace {
    /// The selection of navigation mode in `window`, while the mode is on there. Read it
    /// again at [`WorkspaceEvent::SidebarNavigation`]. The sidebar of the window shows while
    /// the mode is on ([`Workspace::sidebar_shown`]).
    pub fn sidebar_navigation(&self, window: WindowId) -> Option<SidebarNavigation> {
        self.navigation.as_ref().filter(|n| n.window == window)?;
        let (item, row) = self.resolve_selection()?;
        Some(SidebarNavigation { item, row })
    }

    /// End navigation mode where the window is now, if the mode is on: the space or the
    /// pane on screen stays. A frontend calls it at a click on a row of the sidebar, before
    /// it shows the row. The core ends the mode itself at a mouse press in a pane, at an
    /// action from a shortcut, a menu, the palette or a script, at a key in another window,
    /// at a change of the focus that does not come from the mode, and when the window loses
    /// the keyboard focus or closes.
    pub fn end_sidebar_navigation(&mut self) {
        let Some(navigation) = self.navigation.take() else {
            return;
        };
        if navigation.follows {
            self.set_focus_history_paused(false);
            // The user left the pane where the mode started, but the pause kept its result.
            let start = navigation.start_pane;
            if self.done_in_focus(start) && self.focused_pane(navigation.window) != Some(start) {
                self.see_result(start);
            }
        }
        self.push(WorkspaceEvent::SidebarNavigation(navigation.window));
    }

    /// `navigate_sidebar` on `pane`: start navigation mode in the window of `pane`, with the
    /// space on screen selected. In a window where the mode is on, it ends the mode as Esc
    /// does.
    pub(super) fn navigate_sidebar(&mut self, pane: PaneId) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        if self.navigation.as_ref().is_some_and(|n| n.window == window) {
            self.cancel_navigation();
            return true;
        }
        self.end_sidebar_navigation();
        let Some(start_pane) = self.focused_pane(window) else {
            return false;
        };
        let Some(start_space) = self.space_on_screen(window) else {
            return false;
        };
        let (spaces, _) = self.sidebar_rows(window);
        let row = spaces.iter().position(|&s| s == start_space).unwrap_or(0);
        let follows = self.config.sidebar.navigation_follows;
        if follows {
            self.set_focus_history_paused(true);
        }
        self.navigation = Some(Navigation {
            window,
            item: SidebarItem::Space(start_space),
            row,
            start_space,
            start_pane,
            follows,
            on_screen: (start_space, start_pane),
            moving: false,
            shown: HashSet::new(),
        });
        self.push(WorkspaceEvent::SidebarNavigation(window));
        true
    }

    /// Whether navigation mode is on in `window`.
    pub(super) fn navigating(&self, window: WindowId) -> bool {
        self.navigation.as_ref().is_some_and(|n| n.window == window)
    }

    /// Whether `event` is a key of the mode or the shortcut of `navigate_sidebar`: when it
    /// ends the mode, the keyboard stays in a terminal.
    pub(super) fn ends_navigation_in_terminal(&self, event: &KeyEvent) -> bool {
        ModeKey::of(event).is_some()
            || self.lookup_key(event) == Some(crate::action::Action::NavigateSidebar)
    }

    /// Whether navigation mode is on, and `pane` had the focus when it started.
    pub(super) fn navigation_started_in(&self, pane: PaneId) -> bool {
        self.navigation
            .as_ref()
            .is_some_and(|n| n.start_pane == pane)
    }

    /// Whether navigation mode is on in the window of `pane`.
    pub(super) fn navigating_in(&self, pane: PaneId) -> bool {
        self.window_of(pane)
            .is_some_and(|window| self.navigating(window))
    }

    /// Whether navigation mode is on in a window: then each key press goes to the core
    /// before an input method ([`Workspace::key_is_bound`]).
    pub(super) fn navigation_on(&self) -> bool {
        self.navigation.is_some()
    }

    /// The layout or the focus of `window` changed: the mode ends where the window is when
    /// its space or its focused pane changed and the mode did not change them. A tab click,
    /// a shortcut, `pytty focus` or a pane that closes can do that.
    pub(super) fn navigation_focus_check(&mut self, window: WindowId) {
        let Some(navigation) = self.navigation.as_ref() else {
            return;
        };
        if navigation.window == window
            && !navigation.moving
            && self.screen(window) != Some(navigation.on_screen)
        {
            self.end_sidebar_navigation();
        }
    }

    /// Whether a focus report of tmux for `panes` (a tmux window, or one pane) in `window`
    /// is the late answer to a move of the mode: one of them is a pane that the mode gave the
    /// focus. While the mode is on, such a report does not move the focus, so it does not end
    /// the mode or show a pane that the selection left.
    pub(super) fn navigation_echo(&self, window: WindowId, panes: &[PaneId]) -> bool {
        self.navigation
            .as_ref()
            .filter(|n| n.window == window)
            .is_some_and(|n| panes.iter().any(|pane| n.shown.contains(pane)))
    }

    /// The space on screen and the focused pane of `window`.
    fn screen(&self, window: WindowId) -> Option<(SpaceId, PaneId)> {
        Some((self.space_on_screen(window)?, self.focused_pane(window)?))
    }

    /// Let the mode change the space or the focus of `window` with `change`, and keep
    /// what shows then ([`Workspace::navigation_focus_check`]).
    fn move_window(&mut self, window: WindowId, change: impl FnOnce(&mut Self)) {
        if let Some(navigation) = self.navigation.as_mut() {
            navigation.moving = true;
        }
        change(self);
        let screen = self.screen(window);
        if let Some(navigation) = self.navigation.as_mut() {
            navigation.moving = false;
            if let Some(screen) = screen {
                navigation.on_screen = screen;
                navigation.shown.insert(screen.1);
            }
        }
    }

    /// `window` closed: the mode of that window ends with it.
    pub(super) fn navigation_window_closed(&mut self, window: WindowId) {
        if self.navigating(window) {
            self.end_sidebar_navigation();
        }
    }

    /// The keys of navigation mode, after a key sequence that waits and before the shortcuts
    /// and the program. Another key goes on to the shortcuts; with no shortcut it does
    /// nothing ([`Workspace::key`]). A key in another window ends the mode and goes on as
    /// usual. Returns whether the key was used here.
    pub(super) fn navigation_key(&mut self, pane: PaneId, event: &KeyEvent) -> bool {
        let Some(window) = self.navigation.as_ref().map(|n| n.window) else {
            return false;
        };
        if self.window_of(pane) != Some(window) {
            self.end_sidebar_navigation();
            return false;
        }
        // The release of a key that was down before the mode started goes to the program,
        // which got its press. `key` swallows the releases of the keys that the mode took.
        let Some(key) = ModeKey::of(event).filter(|_| event.action != KeyAction::Release) else {
            return false;
        };
        // A press of a key that is still down is a repeat: a frontend whose terminal views
        // keep their own held keys (Linux) sends the first repeat in a new view as a press.
        let new_press = event.action == KeyAction::Press && self.consumed_keys.insert(event.code);
        // A held arrow moves on; a held Enter must not go to the next thing.
        if event.action == KeyAction::Repeat && !matches!(key, ModeKey::Up | ModeKey::Down) {
            return true;
        }
        match key {
            // A held Tab must not go back to the list where it started.
            ModeKey::OtherList if !new_press => {}
            ModeKey::Up => self.move_selection(window, false, new_press),
            ModeKey::Down => self.move_selection(window, true, new_press),
            ModeKey::OtherList => self.other_list(window),
            ModeKey::Enter => self.go_to_selection(),
            ModeKey::Escape => self.cancel_navigation(),
            ModeKey::Space(number) => self.go_to_space_number(window, number),
        }
        true
    }

    /// The space of `window` on screen.
    fn space_on_screen(&self, window: WindowId) -> Option<SpaceId> {
        let layout = &self.window(window)?.layout;
        Some(layout.spaces()[layout.active_space_index()].id())
    }

    /// The spaces of `window` in its spaces list, and the agent rows of its agents list: each with its index
    /// in [`Workspace::agents_list`] and its pane. The heading rows are not in the list, so
    /// the mode skips them.
    fn sidebar_rows(&self, window: WindowId) -> (Vec<SpaceId>, Vec<(usize, PaneId)>) {
        let spaces = self.window(window).map_or_else(Vec::new, |w| {
            let listed = w.layout.listed_spaces().into_iter();
            listed.map(|at| w.layout.spaces()[at].id()).collect()
        });
        let agents = self.agents_list(window).into_iter().enumerate();
        let agents = agents
            .filter_map(|(row, item)| match item {
                AgentsListRow::Agent(agent) => Some((row, agent.pane)),
                AgentsListRow::Heading(_) => None,
            })
            .collect();
        (spaces, agents)
    }

    /// The selected item and its row, while the mode is on. When the item left its list,
    /// the row at its place, or the last row; when the agents list is empty, the space on
    /// screen.
    fn resolve_selection(&self) -> Option<(SidebarItem, usize)> {
        let navigation = self.navigation.as_ref()?;
        let window = navigation.window;
        let (spaces, agents) = self.sidebar_rows(window);
        // The row of `item` in `list`, else the row at the place of the selection.
        fn row_in<T: PartialEq>(list: &[T], item: &T, place: usize) -> Option<usize> {
            let last = list.len().checked_sub(1)?;
            Some(
                list.iter()
                    .position(|i| i == item)
                    .unwrap_or(place.min(last)),
            )
        }
        match navigation.item {
            SidebarItem::Machine(row) if row < self.machines(window).len() => {
                Some((SidebarItem::Machine(row), row))
            }
            SidebarItem::Machine(_) => {
                let space = self.space_on_screen(window)?;
                let row = spaces.iter().position(|&s| s == space)?;
                Some((SidebarItem::Space(space), row))
            }
            SidebarItem::Space(space) => {
                let row = row_in(&spaces, &space, navigation.row)?;
                Some((SidebarItem::Space(spaces[row]), row))
            }
            SidebarItem::AgentPane(pane) => match agent_row(&agents, pane, navigation.row) {
                Some((row, pane)) => Some((SidebarItem::AgentPane(pane), row)),
                None => {
                    let space = self.space_on_screen(window)?;
                    let row = spaces.iter().position(|&s| s == space)?;
                    Some((SidebarItem::Space(space), row))
                }
            },
        }
    }

    /// The lists of the sidebar changed (after [`Workspace::poll_events`]): when the
    /// selected row left its list, select the row at its place. The frontend gets
    /// [`WorkspaceEvent::SidebarNavigation`] when the selection or its row changed.
    pub(super) fn navigation_rows_check(&mut self) {
        let Some((window, item, row)) = self.navigation.as_ref().map(|n| (n.window, n.item, n.row))
        else {
            return;
        };
        let Some((now, now_row)) = self.resolve_selection() else {
            return;
        };
        if now != item {
            self.select_item(window, now);
        } else if now_row != row {
            if let Some(navigation) = self.navigation.as_mut() {
                navigation.row = now_row;
            }
            self.push(WorkspaceEvent::SidebarNavigation(window));
        }
    }

    /// Select `item`: the frontend draws it, and with `navigation_follows` the window shows
    /// it.
    fn select_item(&mut self, window: WindowId, item: SidebarItem) {
        let Some(navigation) = self.navigation.as_mut() else {
            return;
        };
        navigation.item = item;
        let follows = navigation.follows;
        if let Some((_, row)) = self.resolve_selection()
            && let Some(navigation) = self.navigation.as_mut()
        {
            navigation.row = row;
        }
        if follows {
            self.show_item(window, item);
        }
        self.push(WorkspaceEvent::SidebarNavigation(window));
    }

    /// Show `item` in `window`: its space, or the space and the tab of its pane with the
    /// focus in the pane. A pane of another window does not show.
    fn show_item(&mut self, window: WindowId, item: SidebarItem) {
        self.move_window(window, |ws| match item {
            SidebarItem::Space(space) => {
                ws.select_space(space);
            }
            SidebarItem::AgentPane(pane) if ws.window_of(pane) == Some(window) => {
                ws.focus_pane(pane);
            }
            SidebarItem::AgentPane(_) | SidebarItem::Machine(_) => {}
        });
    }

    /// Up or Down in the list of the selection. A new press wraps at the ends of the list; a
    /// held key stops there, so that it does not spin through the list.
    fn move_selection(&mut self, window: WindowId, down: bool, wraps: bool) {
        let Some((item, row)) = self.resolve_selection() else {
            return;
        };
        let (spaces, agents) = self.sidebar_rows(window);
        // `row` is the index in the list on screen; the agents list moves among its agent
        // rows only.
        let (row, rows) = match item {
            SidebarItem::Machine(_) => (row, self.machines(window).len()),
            SidebarItem::Space(_) => (row, spaces.len()),
            SidebarItem::AgentPane(pane) => {
                let Some(at) = agents.iter().position(|&(_, p)| p == pane) else {
                    return;
                };
                (at, agents.len())
            }
        };
        let next = match (down, wraps) {
            (true, _) if row + 1 < rows => row + 1,
            (false, _) if row > 0 => row - 1,
            (true, true) => 0,
            (false, true) => rows - 1,
            (_, false) => return,
        };
        if next == row {
            return;
        }
        let next = match item {
            SidebarItem::Machine(_) => SidebarItem::Machine(next),
            SidebarItem::Space(_) => SidebarItem::Space(spaces[next]),
            SidebarItem::AgentPane(_) => SidebarItem::AgentPane(agents[next].1),
        };
        self.select_item(window, next);
    }

    /// Tab: from the spaces list to the first row of the agents list, from the agents list to
    /// the machine on screen, and from the machines list to the space on screen. It skips an
    /// empty list.
    fn other_list(&mut self, window: WindowId) {
        let Some((item, _)) = self.resolve_selection() else {
            return;
        };
        let machine = || {
            let machines = self.machines(window);
            let active = machines.iter().position(|row| row.active);
            active.map(SidebarItem::Machine)
        };
        let space = || {
            // With `navigation_follows` the space on screen is that of the agent pane.
            let navigation = self.navigation.as_ref().expect("the mode is on");
            let space = if navigation.follows {
                self.space_on_screen(window)
            } else {
                Some(navigation.start_space)
            };
            space.map(SidebarItem::Space)
        };
        let next = match item {
            SidebarItem::Machine(_) => space(),
            SidebarItem::Space(_) => {
                let (_, agents) = self.sidebar_rows(window);
                let agent = agents.first();
                agent
                    .map(|&(_, pane)| SidebarItem::AgentPane(pane))
                    .or_else(machine)
            }
            SidebarItem::AgentPane(_) => machine().or_else(space),
        };
        if let Some(next) = next {
            self.select_item(window, next);
        }
    }

    /// Enter: end the mode and go to the selection. A pane of another window gets the focus
    /// as with `pytty focus --pane`: its window comes to the front.
    fn go_to_selection(&mut self) {
        let Some(navigation) = self.navigation.as_ref() else {
            return;
        };
        let window = navigation.window;
        let Some((item, _)) = self.resolve_selection() else {
            self.end_sidebar_navigation();
            return;
        };
        match item {
            SidebarItem::Machine(row) => {
                let machine = self.machines(window).into_iter().nth(row);
                self.restore_start();
                self.end_sidebar_navigation();
                if let Some(row) = machine
                    && let Err(err) = self.select_machine(window, row.machine.as_deref())
                {
                    log::warn!("{}: {err}", row.name);
                }
            }
            SidebarItem::AgentPane(pane) if self.window_of(pane) != Some(window) => {
                // The window of the mode keeps the focus until the other window comes to the
                // front. So it shows its first pane again before the history records it.
                self.restore_start();
                self.end_sidebar_navigation();
                self.activate_pane(pane);
            }
            item => {
                self.show_item(window, item);
                self.end_sidebar_navigation();
            }
        }
    }

    /// 1 to 9: end the mode and show the space with this number, if the window has it.
    fn go_to_space_number(&mut self, window: WindowId, number: u8) {
        let (spaces, _) = self.sidebar_rows(window);
        let Some(&space) = spaces.get(usize::from(number) - 1) else {
            return;
        };
        if let Some(navigation) = self.navigation.as_mut() {
            navigation.item = SidebarItem::Space(space);
            navigation.row = usize::from(number) - 1;
        }
        self.go_to_selection();
    }

    /// Esc: end the mode, and show the space and the pane where it started again.
    fn cancel_navigation(&mut self) {
        self.restore_start();
        self.end_sidebar_navigation();
    }

    /// With `navigation_follows`, show the space and give the focus to the pane where the
    /// mode started, as far as they are still open.
    fn restore_start(&mut self) {
        let Some(navigation) = self.navigation.as_ref().filter(|n| n.follows) else {
            return;
        };
        let (window, space, pane) = (
            navigation.window,
            navigation.start_space,
            navigation.start_pane,
        );
        self.move_window(window, |ws| {
            ws.select_space(space);
            if ws.window_of(pane) == Some(window) {
                ws.focus_pane(pane);
            }
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Arc;

    use pytty_vt::{KeyAction, KeyCode, KeyEvent, Mods, MouseAction, MouseButton, MouseEvent};

    use super::{SidebarItem, SidebarNavigation};
    use crate::action::Action;
    use crate::config::Config;
    use crate::layout::{PaneId, SpaceId, WindowId};
    use crate::workspace::{Notifier, Unavailable, Workspace, WorkspaceEvent};

    fn workspace(follows: bool) -> Workspace {
        workspace_with(follows, &[])
    }

    /// [`workspace`] with the shortcuts and key sequences `bindings`.
    fn workspace_with(follows: bool, bindings: &[(&str, &str)]) -> Workspace {
        let notifier: Notifier = Arc::new(|_| {});
        let mut config = Config::default();
        config.window.confirm_close = false;
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        config.sidebar.navigation_follows = follows;
        for (keys, action) in bindings {
            config
                .keybindings
                .insert((*keys).to_owned(), (*action).to_owned());
        }
        let (mut ws, warnings) = Workspace::new(config, notifier);
        assert!(warnings.is_empty(), "{warnings:?}");
        ws.set_shows_spaces(true);
        ws
    }

    /// A window with three spaces of one pane each. The first space shows, and the focus
    /// history is, oldest first, the panes of spaces 3, 2 and 1.
    fn three_spaces(ws: &mut Workspace) -> (WindowId, [SpaceId; 3], [PaneId; 3]) {
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewSpace, first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewSpace, second).unwrap());
        let third = ws.focused_pane(window).unwrap();
        let spaces = ws.spaces(window).unwrap().spaces;
        let spaces = [spaces[0].id, spaces[1].id, spaces[2].id];
        assert!(ws.select_space(spaces[1]));
        assert!(ws.select_space(spaces[0]));
        ws.poll_events();
        (window, spaces, [first, second, third])
    }

    fn press(code: KeyCode, text: &str) -> KeyEvent {
        KeyEvent::text(code, Mods::empty(), text)
    }

    /// A press of `code` with no release: the key stays held. A second press of the same key
    /// is a repeat for navigation mode, so it does not wrap; use [`tap`] for that.
    fn key(ws: &mut Workspace, pane: PaneId, code: KeyCode) -> bool {
        let text = match code {
            KeyCode::KeyJ => "j",
            KeyCode::KeyK => "k",
            KeyCode::KeyX => "x",
            KeyCode::Digit1 => "1",
            KeyCode::Digit2 => "2",
            KeyCode::Digit3 => "3",
            KeyCode::Digit9 => "9",
            _ => "",
        };
        let event = if text.is_empty() {
            KeyEvent::press(code, Mods::empty())
        } else {
            press(code, text)
        };
        ws.key(pane, &event).unwrap()
    }

    /// A press of `code` and its release: a key that the user does not hold.
    fn tap(ws: &mut Workspace, pane: PaneId, code: KeyCode) -> bool {
        let used = key(ws, pane, code);
        let up = release(&KeyEvent::press(code, Mods::empty()));
        assert!(ws.key(pane, &up).unwrap(), "the mode took the press");
        used
    }

    fn selected(ws: &Workspace, window: WindowId) -> Option<SidebarNavigation> {
        ws.sidebar_navigation(window)
    }

    fn active_space(ws: &Workspace, window: WindowId) -> usize {
        ws.spaces(window).unwrap().active_space
    }

    #[test]
    fn the_mode_selects_the_space_on_screen_and_shows_the_sidebar() {
        let mut ws = workspace(false);
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let space = ws.spaces(window).unwrap().spaces[0].id;
        ws.poll_events();
        assert!(!ws.sidebar_shown(window), "one space: no sidebar");

        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());
        assert!(ws.sidebar_shown(window));
        assert!(ws.action_info(Action::NavigateSidebar, pane).checked);
        let expected = SidebarNavigation {
            item: SidebarItem::Space(space),
            row: 0,
        };
        assert_eq!(selected(&ws, window), Some(expected));
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::SidebarNavigation(window))
        );

        assert!(key(&mut ws, pane, KeyCode::Escape));
        assert_eq!(selected(&ws, window), None);
        assert!(!ws.sidebar_shown(window), "the sidebar hides again");
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::SidebarNavigation(window))
        );
    }

    #[test]
    fn up_down_k_and_j_move_the_selection_and_wrap_at_the_ends() {
        let mut ws = workspace(false);
        let (window, spaces, [pane, ..]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());
        let row = |ws: &Workspace| selected(ws, window).map(|s| s.row);

        assert!(tap(&mut ws, pane, KeyCode::ArrowDown));
        assert_eq!(row(&ws), Some(1));
        assert!(tap(&mut ws, pane, KeyCode::KeyJ));
        assert_eq!(
            selected(&ws, window).map(|s| s.item),
            Some(SidebarItem::Space(spaces[2]))
        );
        assert!(tap(&mut ws, pane, KeyCode::KeyJ));
        assert_eq!(row(&ws), Some(0), "after the last row, the first row");
        assert!(tap(&mut ws, pane, KeyCode::KeyK));
        assert_eq!(row(&ws), Some(2), "before the first row, the last row");
        assert!(tap(&mut ws, pane, KeyCode::ArrowUp));
        assert_eq!(row(&ws), Some(1));
        assert!(tap(&mut ws, pane, KeyCode::ArrowDown));
        assert!(tap(&mut ws, pane, KeyCode::ArrowDown));
        assert_eq!(row(&ws), Some(0), "the arrows wrap too");
        assert!(tap(&mut ws, pane, KeyCode::ArrowUp));
        assert_eq!(row(&ws), Some(2));
        // A held arrow moves on.
        let held = KeyEvent {
            action: KeyAction::Repeat,
            ..KeyEvent::press(KeyCode::ArrowUp, Mods::empty())
        };
        assert!(ws.key(pane, &held).unwrap());
        assert_eq!(row(&ws), Some(1));
        assert_eq!(active_space(&ws, window), 0, "the window waits for Enter");
    }

    /// A held key moves the selection to the end of the list and stops there: it does not
    /// spin through the list. With `navigation_follows` the focus goes to the pane of each
    /// space, and a frontend whose terminal views keep their own held keys (Linux) sends the
    /// first repeat in the new view as a press.
    #[test]
    fn a_held_key_stops_at_the_ends_of_the_list() {
        for follows in [false, true] {
            let mut ws = workspace(follows);
            let (window, _, [first, ..]) = three_spaces(&mut ws);
            assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
            let row = |ws: &Workspace| selected(ws, window).map(|s| s.row);
            let focused = |ws: &Workspace| ws.focused_pane(window).unwrap();
            let down = KeyEvent::press(KeyCode::ArrowDown, Mods::empty());
            let held = KeyEvent {
                action: if follows {
                    KeyAction::Press
                } else {
                    KeyAction::Repeat
                },
                ..down.clone()
            };

            assert!(ws.key(first, &down).unwrap());
            assert_eq!(row(&ws), Some(1));
            for _ in 0..3 {
                assert!(ws.key(focused(&ws), &held).unwrap());
                assert_eq!(row(&ws), Some(2), "follows {follows}: the last row stays");
            }
            assert!(ws.key(focused(&ws), &release(&down)).unwrap());
            let now = focused(&ws);
            assert!(tap(&mut ws, now, KeyCode::ArrowDown));
            assert_eq!(row(&ws), Some(0), "follows {follows}: a new press wraps");
        }
    }

    #[test]
    fn a_list_of_one_row_keeps_its_selection() {
        let mut ws = workspace(false);
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());
        ws.poll_events();

        for code in [
            KeyCode::ArrowDown,
            KeyCode::ArrowUp,
            KeyCode::KeyJ,
            KeyCode::KeyK,
        ] {
            assert!(tap(&mut ws, pane, code));
            assert_eq!(selected(&ws, window).map(|s| s.row), Some(0));
            assert!(
                !ws.poll_events()
                    .contains(&WorkspaceEvent::SidebarNavigation(window)),
                "{code:?} does not move the selection"
            );
        }
    }

    #[test]
    fn other_keys_do_nothing_while_the_mode_is_on() {
        let mut ws = workspace(false);
        let (window, _, [pane, ..]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());
        assert!(ws.key_is_bound(&press(KeyCode::KeyX, "x")));

        assert!(
            key(&mut ws, pane, KeyCode::KeyX),
            "the program does not get it"
        );
        let release = KeyEvent {
            action: KeyAction::Release,
            ..press(KeyCode::KeyX, "x")
        };
        assert!(ws.key(pane, &release).unwrap(), "nor its release");
        let ctrl_j = KeyEvent::text(KeyCode::KeyJ, Mods::CTRL, "j");
        assert!(ws.key(pane, &ctrl_j).unwrap());
        assert_eq!(selected(&ws, window).map(|s| s.row), Some(0));
        assert!(ws.action_info(Action::NavigateSidebar, pane).checked);
    }

    #[test]
    fn tab_does_nothing_while_the_agents_list_is_empty() {
        let mut ws = workspace(false);
        let (window, spaces, [pane, ..]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());

        assert!(key(&mut ws, pane, KeyCode::Tab));
        assert_eq!(
            selected(&ws, window).map(|s| s.item),
            Some(SidebarItem::Space(spaces[0]))
        );
    }

    #[test]
    fn enter_shows_the_selected_space_and_ends_the_mode() {
        let mut ws = workspace(false);
        let (window, _, [first, second, _]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
        assert!(key(&mut ws, first, KeyCode::KeyJ));

        assert!(key(&mut ws, first, KeyCode::Enter));
        assert_eq!(selected(&ws, window), None);
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(second));
        assert_eq!(ws.last_pane(second), Some(first));
        // The release of Enter does not go to the program of the new pane.
        let release = KeyEvent {
            action: KeyAction::Release,
            ..KeyEvent::press(KeyCode::Enter, Mods::empty())
        };
        assert!(ws.key(second, &release).unwrap());
    }

    #[test]
    fn a_digit_goes_to_the_space_with_that_number() {
        let mut ws = workspace(false);
        let (window, _, [first, ..]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());

        assert!(key(&mut ws, first, KeyCode::Digit9));
        assert!(
            selected(&ws, window).is_some(),
            "no space 9: the mode stays"
        );
        assert!(key(&mut ws, first, KeyCode::Digit3));
        assert_eq!(selected(&ws, window), None);
        assert_eq!(active_space(&ws, window), 2);
    }

    #[test]
    fn with_follow_the_window_shows_the_selection_and_esc_goes_back() {
        let mut ws = workspace(true);
        let (window, _, [first, second, third]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());

        assert!(key(&mut ws, first, KeyCode::KeyJ));
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(second));
        // The frontend gives the keyboard focus to the pane on screen.
        assert!(key(&mut ws, second, KeyCode::KeyJ));
        assert_eq!(ws.focused_pane(window), Some(third));

        assert!(key(&mut ws, third, KeyCode::Escape));
        assert_eq!(selected(&ws, window), None);
        assert_eq!(active_space(&ws, window), 0);
        assert_eq!(ws.focused_pane(window), Some(first));
        // The history is as before the mode: not the panes that the mode passed.
        assert_eq!(ws.last_pane(first), Some(second));
    }

    #[test]
    fn with_follow_the_history_records_only_the_pane_where_the_mode_ends() {
        let mut ws = workspace(true);
        let (window, _, [first, second, third]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
        assert!(key(&mut ws, first, KeyCode::KeyJ));
        assert!(key(&mut ws, second, KeyCode::KeyJ));
        assert!(key(&mut ws, third, KeyCode::KeyK));

        assert!(key(&mut ws, second, KeyCode::Enter));
        assert_eq!(selected(&ws, window), None);
        assert_eq!(ws.focused_pane(window), Some(second));
        assert_eq!(ws.last_pane(second), Some(first), "not {third:?}");
    }

    #[test]
    fn the_action_again_ends_the_mode_as_esc_does() {
        let mut ws = workspace(true);
        let (window, _, [first, second, _]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
        assert!(key(&mut ws, first, KeyCode::KeyJ));

        assert!(ws.perform(Action::NavigateSidebar, second).unwrap());
        assert_eq!(selected(&ws, window), None);
        assert_eq!(ws.focused_pane(window), Some(first));
        assert!(!ws.action_info(Action::NavigateSidebar, first).checked);
    }

    #[test]
    fn the_mode_ends_where_the_window_is_at_a_click_an_action_or_a_focus_loss() {
        let mut ws = workspace(true);
        let (window, _, [first, second, _]) = three_spaces(&mut ws);
        let start = |ws: &mut Workspace| {
            assert!(ws.focus_pane(first));
            assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
            assert!(ws.key(first, &press(KeyCode::KeyJ, "j")).unwrap());
            assert_eq!(ws.focused_pane(window), Some(second));
        };

        start(&mut ws);
        let click = MouseEvent {
            action: MouseAction::Press,
            button: Some(MouseButton::Left),
            mods: Mods::empty(),
            x: 1.0,
            y: 1.0,
        };
        ws.mouse(second, &click).unwrap();
        assert_eq!(selected(&ws, window), None);
        assert_eq!(ws.focused_pane(window), Some(second), "no return");

        start(&mut ws);
        assert!(ws.perform(Action::Copy, second).is_ok());
        assert_eq!(selected(&ws, window), None);

        start(&mut ws);
        ws.set_window_focused(window, false);
        assert_eq!(selected(&ws, window), None);
        ws.set_window_focused(window, true);

        start(&mut ws);
        ws.end_sidebar_navigation();
        assert_eq!(selected(&ws, window), None);
        // The history records again.
        assert!(ws.focus_pane(first));
        assert_eq!(ws.last_pane(first), Some(second));
    }

    #[test]
    fn a_key_in_another_window_ends_the_mode_and_goes_on() {
        let mut ws = workspace(false);
        let (window, _, [first, ..]) = three_spaces(&mut ws);
        let other = ws.open_window(None).unwrap();
        let there = ws.focused_pane(other).unwrap();
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());

        // The program of the other window gets the key.
        let _ = key(&mut ws, there, KeyCode::KeyJ);
        assert_eq!(selected(&ws, window), None);
    }

    #[test]
    fn the_mode_ends_with_its_window() {
        let mut ws = workspace(true);
        let (window, _, [first, ..]) = three_spaces(&mut ws);
        let other = ws.open_window(None).unwrap();
        let there = ws.focused_pane(other).unwrap();
        ws.set_window_focused(window, true);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());

        ws.close_window(window);
        assert!(!ws.key_is_bound(&press(KeyCode::KeyX, "x")));
        // The history records again.
        assert!(ws.perform(Action::NewTab, there).unwrap());
        let new = ws.focused_pane(other).unwrap();
        assert_eq!(ws.last_pane(new), Some(there));
    }

    #[test]
    fn the_mode_needs_a_window_that_can_have_spaces() {
        let mut ws = workspace(false);
        let hotkey = ws.open_hotkey_window().unwrap();
        let quick = ws.focused_pane(hotkey).unwrap();
        let info = ws.action_info(Action::NavigateSidebar, quick);
        assert_eq!(info.unavailable, Some(Unavailable::HotkeyWindow));
        assert!(!ws.perform(Action::NavigateSidebar, quick).unwrap());

        ws.set_shows_spaces(false);
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let info = ws.action_info(Action::NavigateSidebar, pane);
        assert_eq!(info.unavailable, Some(Unavailable::NoSpaces));
        assert!(!ws.perform(Action::NavigateSidebar, pane).unwrap());
        assert_eq!(selected(&ws, window), None);
    }

    /// The key press of the shortcut of `action`.
    fn shortcut(ws: &Workspace, action: Action) -> KeyEvent {
        let chord = ws.keybindings().chord_for(action).expect("a shortcut");
        chord.key_event()
    }

    fn release(event: &KeyEvent) -> KeyEvent {
        KeyEvent {
            action: KeyAction::Release,
            ..event.clone()
        }
    }

    #[test]
    fn the_shortcut_of_navigate_sidebar_ends_the_mode_as_esc_does() {
        let mut ws = workspace_with(true, &[("ctrl+shift+g", "navigate_sidebar")]);
        let (window, _, [first, second, _]) = three_spaces(&mut ws);
        let navigate = shortcut(&ws, Action::NavigateSidebar);
        assert!(ws.key(first, &navigate).unwrap());
        assert!(
            selected(&ws, window).is_some(),
            "the shortcut starts the mode"
        );
        assert!(ws.key(first, &release(&navigate)).unwrap());
        assert!(key(&mut ws, first, KeyCode::KeyJ));
        assert_eq!(ws.focused_pane(window), Some(second));

        assert!(ws.key(second, &navigate).unwrap());
        assert_eq!(selected(&ws, window), None);
        assert_eq!(ws.focused_pane(window), Some(first), "back as with Esc");
    }

    #[test]
    fn shortcuts_and_key_sequences_run_in_the_mode_and_end_it_where_the_window_is() {
        let bindings = [("ctrl+shift+y", "new_tab"), ("ctrl+g j", "new_tab")];
        let mut ws = workspace_with(true, &bindings);
        let (window, _, [first, second, _]) = three_spaces(&mut ws);
        let new_tab = shortcut(&ws, Action::NewTab);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
        assert!(key(&mut ws, first, KeyCode::KeyJ));

        assert!(ws.key(second, &new_tab).unwrap());
        assert_eq!(selected(&ws, window), None);
        assert_eq!(active_space(&ws, window), 1, "no return");
        let tab = ws.focused_pane(window).unwrap();
        assert_ne!(tab, second, "the shortcut made a new tab");

        // The second key of a sequence goes to the sequence, not to the mode.
        assert!(ws.perform(Action::NavigateSidebar, tab).unwrap());
        let ctrl_g = KeyEvent::text(KeyCode::KeyG, Mods::CTRL, "g");
        assert!(ws.key(tab, &ctrl_g).unwrap());
        assert!(selected(&ws, window).is_some(), "the sequence waits");
        assert!(key(&mut ws, tab, KeyCode::KeyJ));
        assert_eq!(selected(&ws, window), None);
        assert_ne!(
            ws.focused_pane(window),
            Some(tab),
            "the sequence made a new tab"
        );
    }

    #[test]
    fn a_change_of_the_focus_from_elsewhere_ends_the_mode_with_no_return() {
        let mut ws = workspace(true);
        let (window, spaces, [first, _, third]) = three_spaces(&mut ws);
        let tab_of_first = ws.tab_showing(first).unwrap();
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let other_tab = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NavigateSidebar, other_tab).unwrap());

        // A change that keeps the focus: the mode stays.
        assert!(ws.rename_space(spaces[2], Some("logs".into())));
        assert!(selected(&ws, window).is_some());

        // A click on a tab of the tab bar.
        assert!(ws.select_tab(window, tab_of_first));
        assert_eq!(selected(&ws, window), None);
        assert!(key(&mut ws, first, KeyCode::Escape));
        assert_eq!(ws.focused_pane(window), Some(first), "no return");

        // A pane that gets the focus from a script (`pytty focus --pane`).
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
        assert!(key(&mut ws, first, KeyCode::KeyJ));
        assert!(ws.activate_pane(third));
        assert_eq!(selected(&ws, window), None);
        assert_eq!(ws.focused_pane(window), Some(third));
        assert_eq!(ws.last_pane(third), Some(first), "the history records it");
    }

    #[test]
    fn show_sidebar_has_no_check_mark_for_the_sidebar_of_the_mode() {
        let mut ws = workspace(false);
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());
        assert!(ws.sidebar_shown(window));
        assert!(!ws.action_info(Action::ToggleSidebar, pane).checked);

        // Show Sidebar ends the mode and shows the sidebar.
        assert!(ws.perform(Action::ToggleSidebar, pane).unwrap());
        assert!(ws.sidebar_shown(window));
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());
        assert!(ws.action_info(Action::ToggleSidebar, pane).checked);
    }

    #[test]
    fn caps_lock_k_and_j_move_the_selection() {
        let mut ws = workspace(false);
        let (window, _, [pane, ..]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());
        let row = |ws: &Workspace| selected(ws, window).map(|s| s.row);

        assert!(ws.key(pane, &press(KeyCode::KeyJ, "J")).unwrap());
        assert_eq!(row(&ws), Some(1));
        assert!(ws.key(pane, &press(KeyCode::KeyK, "K")).unwrap());
        assert_eq!(row(&ws), Some(0));
    }

    #[test]
    fn text_with_no_key_does_nothing_in_the_mode() {
        let mut ws = workspace(false);
        let (window, _, [pane, ..]) = three_spaces(&mut ws);
        assert!(ws.text_without_key(pane), "the text goes to the program");
        assert!(ws.perform(Action::NavigateSidebar, pane).unwrap());

        // An input method that commits `j`: a key event with text and no key.
        let committed = KeyEvent {
            text: Some("j".into()),
            ..KeyEvent::default()
        };
        assert!(ws.key(pane, &committed).unwrap());
        assert_eq!(selected(&ws, window).map(|s| s.row), Some(0));
        assert!(
            !ws.text_without_key(pane),
            "the text does not go to the program"
        );
        assert!(selected(&ws, window).is_some());
    }

    #[test]
    fn the_held_key_that_ended_the_mode_goes_to_the_core_before_an_input_method() {
        let mut ws = workspace(false);
        let (window, _, [first, second, _]) = three_spaces(&mut ws);
        let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
        assert!(!ws.key_is_bound(&enter));
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());
        assert!(key(&mut ws, first, KeyCode::KeyJ));

        assert!(ws.key(first, &enter).unwrap());
        assert_eq!(selected(&ws, window), None);
        assert!(
            ws.key_is_bound(&enter),
            "the first repeat can come as a press"
        );
        assert!(ws.key(second, &release(&enter)).unwrap());
        assert!(!ws.key_is_bound(&enter));
    }

    #[test]
    fn shift_with_a_key_of_the_mode_is_that_key_also_when_it_is_a_shortcut() {
        let bindings = [("shift+enter", "new_tab"), ("shift+down", "new_tab")];
        let mut ws = workspace_with(false, &bindings);
        let (window, _, [first, second, _]) = three_spaces(&mut ws);
        assert!(ws.perform(Action::NavigateSidebar, first).unwrap());

        let shift_down = KeyEvent::press(KeyCode::ArrowDown, Mods::SHIFT);
        assert!(ws.key(first, &shift_down).unwrap());
        assert_eq!(selected(&ws, window).map(|s| s.row), Some(1));
        let shift_enter = KeyEvent::press(KeyCode::Enter, Mods::SHIFT);
        assert!(ws.key(first, &shift_enter).unwrap());
        assert_eq!(selected(&ws, window), None);
        assert_eq!(ws.focused_pane(window), Some(second), "no new tab");
    }
}
