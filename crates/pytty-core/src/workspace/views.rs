//! Several windows and views that show one set of spaces. A view is a window without a native
//! window: a browser. With `[cluster]`, and from the first [`Workspace::open_view`] on, all
//! windows but the hotkey window show the same spaces, tabs, splits and pinned group. Each
//! has its own space, tab, focus and zoom, and a session has the size of the one that the user
//! used last.

use pytty_vt::GridSize;

use super::{SpawnOptions, Window, Workspace, WorkspaceEvent};
use crate::layout::{PaneId, Space, Tab, WindowId, WindowLayout};
use crate::session::Result;

/// What a window is when it is not the window of the desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ViewKind {
    /// A native window.
    #[default]
    Window,
    /// [`Workspace::open_view`].
    View,
    /// It keeps the set while nobody looks: the last view closed, or the last window with
    /// `[cluster]`.
    Hidden,
}

impl Workspace {
    /// A view of the shared spaces for a browser: everything that takes a [`WindowId`] works
    /// with it. It is not in [`Workspace::windows`], is not saved, and has no `WindowOpened`.
    /// It starts with what the last used window shows, and starts a terminal only when there
    /// is no tab at all. From now on the windows of the app show one set of spaces.
    pub fn open_view(&mut self) -> Result<WindowId> {
        self.share_windows();
        let mut view = match self.last_used() {
            Some(shown) => self.window_like(shown),
            None => {
                let spawn = SpawnOptions::default();
                let size = GridSize::new(self.config.window.columns, self.config.window.rows);
                let id = WindowId::new();
                let pane = self.spawn_pane(None, id, size, None, &spawn)?;
                Window::new(id, WindowLayout::new(pane), self.config.font.size)
            }
        };
        view.kind = ViewKind::View;
        let id = view.id;
        self.windows.push(view);
        self.drop_hidden();
        self.sync_broadcast(id);
        self.push(WorkspaceEvent::LayoutChanged(id));
        Ok(id)
    }

    /// The browser went away. It ends no program, also when this was the last view.
    pub fn close_view(&mut self, view: WindowId) {
        if self.is_view(view) {
            self.close_shared_window(view);
        }
    }

    /// Whether `window` is a view ([`Workspace::open_view`]).
    pub fn is_view(&self, window: WindowId) -> bool {
        self.window(window)
            .is_some_and(|w| w.kind == ViewKind::View)
    }

    /// The user types or clicks in `view`: what is said of a pane, tab or space alone now
    /// acts there, and its terminals get its sizes. Call it before the input.
    pub fn use_view(&mut self, view: WindowId) {
        let used = self.used_count + 1;
        if let Some(w) = self
            .window_mut(view)
            .filter(|w| w.used < used - 1 || used == 1)
        {
            w.used = used;
            self.used_count = used;
            self.fit_sessions();
        }
    }

    /// The native window or view of the shared spaces that the user used last. `None` when
    /// the windows show spaces of their own, and with no window.
    pub fn current_view(&self) -> Option<WindowId> {
        self.last_used().map(|w| w.id)
    }

    /// A frontend without a screen has a window that only keeps the tabs: it gives no terminal
    /// a size. A terminal that no view shows then keeps the size of the last one that did, but
    /// this pytty does not send it again: the terminal can be on the screen of another one.
    pub fn set_windows_unseen(&mut self) {
        self.windows_unseen = true;
    }

    /// `pane` has room for `size` in `view`. The session gets it while `view` is the last used
    /// one that shows the pane; else when it becomes that.
    pub fn set_view_size(&mut self, view: WindowId, pane: PaneId, size: GridSize) -> Result<()> {
        let shares = self.shares(view);
        let (Some(session), Some(w)) = (self.session_handle(pane), self.window_mut(view)) else {
            return Ok(());
        };
        if !shares {
            return session.resize(size);
        }
        w.sizes.insert(pane, size);
        self.fit_session(pane)
    }

    /// Whether `window` shows the shared set of spaces.
    pub(super) fn shares(&self, window: WindowId) -> bool {
        self.shares_windows && self.hotkey_window != Some(window)
    }

    /// The windows and views of the shared set.
    fn sharing(&self) -> impl Iterator<Item = &Window> {
        self.windows.iter().filter(|w| self.shares(w.id))
    }

    fn last_used(&self) -> Option<&Window> {
        self.sharing().max_by_key(|w| (w.used, w.focused))
    }

    /// The windows with the views.
    pub(super) fn all_windows(&self) -> Vec<WindowId> {
        self.windows.iter().map(|w| w.id).collect()
    }

    /// The windows, and of those that share their spaces only one: `from` when it is one of
    /// them, else the last used one. For lists where each tab must be one time.
    pub(super) fn listed_windows(&self, from: Option<WindowId>) -> Vec<&Window> {
        let shown = from.filter(|&from| self.shares(from));
        let shown = shown.or_else(|| self.current_view());
        let listed = |w: &&Window| !self.shares(w.id) || Some(w.id) == shown;
        self.windows.iter().filter(listed).collect()
    }

    /// The windows, the last used one of the shared set first: the one that a pane, a tab or a
    /// space alone means.
    pub(super) fn windows_by_use(&self) -> impl Iterator<Item = &Window> {
        let last = self.last_used();
        last.into_iter().chain(&self.windows)
    }

    /// From now on all windows show one set of spaces: that of all of them.
    pub(super) fn share_windows(&mut self) {
        if std::mem::replace(&mut self.shares_windows, true) {
            return;
        }
        let mut windows: Vec<&Window> = self.sharing().collect();
        windows.sort_by_key(|w| std::cmp::Reverse(w.focused_at));
        let mut layouts = windows.into_iter().map(|w| w.layout.clone());
        let Some(mut all) = layouts.next().filter(|layout| !layout.is_empty()) else {
            return;
        };
        for layout in layouts {
            for space in layout.spaces().iter().filter(|s| !s.tabs().is_empty()) {
                all.insert_space(usize::MAX, space.clone());
            }
            if let Some(pinned) = layout.pinned() {
                let tab = Tab::from_root(pinned.root.clone(), Some(pinned.selected), None);
                all.insert_space(usize::MAX, Space::new(tab));
            }
        }
        self.show_in_all(&all, None);
    }

    /// Give `source` to all windows of the shared set but `not`.
    pub(super) fn show_in_all(&mut self, source: &WindowLayout, not: Option<WindowId>) -> bool {
        if source.is_empty() {
            return false;
        }
        let windows: Vec<WindowId> = self.sharing().map(|w| w.id).collect();
        let before = self.keyboard_focus(&windows);
        let mut changed = Vec::new();
        for id in windows.iter().copied().filter(|&id| Some(id) != not) {
            if let Some(w) = self.window_mut(id)
                && w.layout.follow(source)
            {
                w.prune_broadcast();
                changed.push(id);
            }
        }
        for &window in &changed {
            self.sync_broadcast(window);
        }
        self.sync_focus(&before, &windows);
        for &window in &changed {
            self.remember_machine_space(window);
            self.push(WorkspaceEvent::LayoutChanged(window));
        }
        if !changed.is_empty() {
            self.fit_sessions();
        }
        !changed.is_empty()
    }

    /// The layout of `window` changed: the others of its set follow.
    pub(super) fn share_layout(&mut self, window: WindowId) {
        self.shared_layout_changed();
        if !self.shares(window) {
            return;
        }
        let Some(layout) = self.window(window).map(|w| w.layout.clone()) else {
            return;
        };
        self.show_in_all(&layout, Some(window));
        self.fit_sessions();
    }

    /// A new window of the shared set that shows the same as `like`. It does not get its
    /// profile: the user selected that for the one window.
    pub(super) fn window_like(&self, like: &Window) -> Window {
        Window {
            sidebar: like.sidebar,
            sidebar_width: like.sidebar_width,
            sidebar_split: like.sidebar_split,
            agents_sort: like.agents_sort,
            machine_spaces: like.machine_spaces.clone(),
            ..Window::new(WindowId::new(), like.layout.clone(), like.font_size)
        }
    }

    /// [`Workspace::open_window_with`] when there is a shared set: a window of it, with a new
    /// tab when `spawn` asks for something, or when a native window shows the set already.
    pub(super) fn open_shared_window(
        &mut self,
        size: GridSize,
        spawn: &SpawnOptions,
    ) -> Option<Result<WindowId>> {
        if !self.shares_windows {
            return None;
        }
        let window = Window {
            profile: spawn.profile.clone(),
            ..self.window_like(self.last_used()?)
        };
        let id = window.id;
        let is_shown = self.sharing().any(|w| w.kind == ViewKind::Window);
        let new_tab = is_shown || *spawn != SpawnOptions::default();
        let here = window.layout.active_space().machine().map(str::to_owned);
        let near = window.layout.focused();
        let pane = if new_tab {
            let machine = Self::machine_of_spawn(here.as_deref(), spawn);
            match self.spawn_pane(machine.clone(), id, size, Some(near), spawn) {
                Ok(pane) => Some((pane, machine)),
                Err(err) => return Some(Err(err)),
            }
        } else {
            None
        };
        self.windows.push(window);
        self.drop_hidden();
        self.push(WorkspaceEvent::WindowOpened(id));
        match pane {
            Some((pane, machine)) => {
                let space = self.space_of_machine(id, machine.as_deref());
                self.change_layout(id, |layout| {
                    match space.and_then(|space| layout.space_index(space)) {
                        Some(space) => {
                            layout.select_space(space);
                            layout.add_tab(pane);
                        }
                        None => {
                            layout.add_space_on(machine, Tab::new(pane));
                        }
                    }
                    true
                });
            }
            None => {
                self.sync_broadcast(id);
                self.push(WorkspaceEvent::LayoutChanged(id));
            }
        }
        // After the new tab has the focus, and as a window that has the focus already: a window
        // that opens in the background ends no result.
        if let Some(w) = self.window_mut(id) {
            w.focused = true;
        }
        self.window_focus_changed(id, true);
        Some(Ok(id))
    }

    /// Close one window of the shared set: no program ends while another one shows it, or a
    /// browser or another member can come back to it. `false`: the programs end with it.
    pub(super) fn close_shared_window(&mut self, window: WindowId) -> bool {
        let Some(at) = self.windows.iter().position(|w| w.id == window) else {
            return false;
        };
        if !self.shares(window) {
            return false;
        }
        let is_last = self.sharing().count() == 1;
        let is_view = self.windows[at].kind == ViewKind::View;
        if is_last && !is_view && !self.is_clustered() {
            return false;
        }
        let before = self.keyboard_focus(&[window]);
        let mut closed = self.windows.remove(at);
        if is_last {
            closed.id = WindowId::new();
            closed.kind = ViewKind::Hidden;
            closed.focused = false;
            closed.broadcast = None;
            closed.sizes.clear();
            self.windows.push(closed);
        }
        self.sync_focus(&before, &[]);
        if !is_view {
            self.push(WorkspaceEvent::WindowClosed(window));
        }
        if let Some(next) = self.current_view() {
            self.undo.remap_window(window, next);
        }
        self.fit_sessions();
        true
    }

    /// After the last tab of `window` closed: it goes, and with it all that showed the same.
    pub(super) fn close_empty_window(&mut self, window: WindowId) {
        let gone: Vec<Window> = if self.shares(window) {
            let hotkey = self.hotkey_window;
            self.windows
                .extract_if(.., |w| Some(w.id) != hotkey)
                .collect()
        } else {
            self.windows.extract_if(.., |w| w.id == window).collect()
        };
        for closed in gone.iter().filter(|w| w.kind != ViewKind::Hidden) {
            self.push(WorkspaceEvent::WindowClosed(closed.id));
        }
    }

    fn drop_hidden(&mut self) {
        self.windows.retain(|w| w.kind != ViewKind::Hidden);
    }

    /// Give each session the size of the last used window that shows it.
    fn fit_sessions(&mut self) {
        let sizes = self.sharing().flat_map(|w| w.sizes.keys().copied());
        let mut panes: Vec<PaneId> = sizes.collect();
        panes.sort_unstable();
        panes.dedup();
        for pane in panes {
            if let Err(err) = self.fit_session(pane) {
                log::debug!("a terminal did not get its size: {err}");
            }
        }
        if self.windows_unseen {
            for (&pane, shown) in &self.panes {
                if shown.session.gave_size() && !self.sharing().any(|w| self.shows(w, pane)) {
                    shown.session.release_size();
                }
            }
        }
    }

    /// Whether the user can see `pane` in `w`.
    fn shows(&self, w: &Window, pane: PaneId) -> bool {
        let seen = match w.kind {
            ViewKind::Window => !self.windows_unseen,
            ViewKind::View => true,
            ViewKind::Hidden => false,
        };
        let layout = &w.layout;
        seen && !layout.is_empty() && (layout.active_tab().contains(pane) || layout.is_pinned(pane))
    }

    fn fit_session(&mut self, pane: PaneId) -> Result<()> {
        let by_use = |w: &&Window| (w.used, w.focused);
        let Some(shown) = self
            .sharing()
            .filter(|w| self.shows(w, pane))
            .max_by_key(by_use)
        else {
            return Ok(());
        };
        // Without a size, the frontend gives it to the session itself.
        let Some(&size) = shown.sizes.get(&pane) else {
            return Ok(());
        };
        let (id, session) = (shown.id, self.session_handle(pane));
        // One that was released gets its size again, also when it is the same.
        let other = |session: &std::sync::Arc<crate::Session>| {
            session.pane_size() != size || !session.gave_size()
        };
        let Some(session) = session.filter(other) else {
            return Ok(());
        };
        // A window that sizes its sessions itself gets its size back when the user is there
        // again.
        let was = session.pane_size();
        let hotkey = self.hotkey_window;
        for w in &mut self.windows {
            if w.id != id && Some(w.id) != hotkey && w.kind == ViewKind::Window {
                w.sizes.entry(pane).or_insert(was);
            }
        }
        session.resize(size)
    }
}

impl Workspace {
    /// Whether the programs of the shared set end when `window` closes.
    pub(super) fn ends_with_window(&self, window: WindowId) -> bool {
        !self.is_clustered()
            && self.sharing().all(|w| w.id == window)
            && self
                .window(window)
                .is_some_and(|w| w.kind == ViewKind::Window)
    }

    /// A tab of the shared set is dragged from `source` to another window, which shows it
    /// already, or to a new one.
    pub(super) fn show_tab_in(
        &mut self,
        tab: crate::layout::TabId,
        source: WindowId,
        to: Option<(WindowId, crate::layout::TabPlace)>,
    ) -> Option<WindowId> {
        let from = self.window(source)?;
        let place = from.layout.tab_index(tab)?;
        let Some((to, at)) = to else {
            let focused = from.layout.spaces()[place.space].tabs()[place.tab].focused();
            let window = Window {
                focused: true,
                profile: self.started_profile(focused),
                ..self.window_like(from)
            };
            let id = window.id;
            self.windows.push(window);
            self.sync_broadcast(id);
            self.push(WorkspaceEvent::WindowOpened(id));
            self.push(WorkspaceEvent::LayoutChanged(id));
            self.select_tab(id, tab);
            return Some(id);
        };
        self.change_layout(to, |layout| {
            let from = layout.tab_index(tab).expect("the tab of the set");
            if from.space == at.space {
                layout.select_tab(from)
            } else {
                layout.move_tab_to_space_at(from, at.space, at.tab)
            }
        });
        Some(to)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::action::{Action, Direction};
    use crate::config::Config;
    use crate::layout::TabSnapshot;

    fn workspace() -> Workspace {
        let config = "[terminal]\ncommand = [\"/bin/cat\"]\nstart_directory = \"/\"\n";
        let config = Config::from_toml(config).unwrap();
        Workspace::new(config, Arc::new(|_| ())).0
    }

    fn tabs(ws: &Workspace, window: WindowId) -> Vec<TabSnapshot> {
        ws.snapshot(window).unwrap().tabs
    }

    fn active(ws: &Workspace, window: WindowId) -> usize {
        ws.snapshot(window).unwrap().active_tab
    }

    #[test]
    fn a_view_shows_the_same_tabs_and_its_own_place() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        ws.perform(Action::NewTab, first).unwrap();
        let second = ws.focused_pane(window).unwrap();
        ws.poll_events();

        let view = ws.open_view().unwrap();
        let events = ws.poll_events();
        let opened = |e: &WorkspaceEvent| matches!(e, WorkspaceEvent::WindowOpened(_));
        assert!(!events.iter().any(opened));
        assert!(ws.is_view(view) && !ws.is_view(window));
        assert_eq!(ws.windows(), [window]);
        assert_eq!(ws.focused_pane(view), Some(second));

        // Each has its own tab.
        ws.use_view(view);
        assert!(ws.focus_pane(first));
        assert_eq!((active(&ws, view), active(&ws, window)), (0, 1));
        assert_eq!(ws.focused_pane(window), Some(second));
        assert_eq!(ws.window_of(second), Some(view));

        // A change in one is in both, with the same ids.
        let new = ws.perform(Action::NewTab, first).unwrap();
        assert!(new);
        let ids = |window| -> Vec<_> { tabs(&ws, window).iter().map(|t| t.id).collect() };
        assert_eq!(ids(view).len(), 3);
        assert_eq!(ids(view), ids(window));
        assert_eq!((active(&ws, view), active(&ws, window)), (2, 1));
        let events = ws.poll_events();
        for id in [view, window] {
            assert!(events.contains(&WorkspaceEvent::LayoutChanged(id)));
        }

        // A list has each terminal one time.
        assert_eq!(ws.panes_in_order().len(), 3);

        // The split and its divider too, but not the zoom.
        ws.split_pane(first, Direction::Right, &SpawnOptions::default())
            .unwrap();
        ws.perform(Action::ToggleZoom, first).unwrap();
        let zoomed = |ws: &Workspace, window| tabs(ws, window)[0].zoomed;
        assert!(zoomed(&ws, view) && !zoomed(&ws, window));

        // The end of a view ends nothing, and its window goes on.
        ws.close_view(view);
        assert!(ws.current_view() == Some(window) && ws.session(first).is_some());
        assert!(
            !ws.poll_events()
                .contains(&WorkspaceEvent::WindowClosed(view))
        );
    }

    #[test]
    fn a_close_goes_to_the_next_tab_in_each_window() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        let view = ws.open_view().unwrap();
        ws.perform(Action::NewTab, first).unwrap();
        let second = ws.focused_pane(window).unwrap();
        assert_eq!(ws.focused_pane(view), Some(first));
        ws.close_pane(first);
        assert_eq!(ws.focused_pane(view), Some(second));
        ws.poll_events();
        ws.close_pane(second);
        let events = ws.poll_events();
        for id in [view, window] {
            assert!(events.contains(&WorkspaceEvent::WindowClosed(id)));
        }
        assert!(ws.all_windows().is_empty());
    }

    #[test]
    fn the_last_used_view_gives_the_size() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        ws.set_window_focused(window, true);
        let pane = ws.focused_pane(window).unwrap();
        let size = |ws: &Workspace| ws.session(pane).unwrap().pane_size();
        // The window of the desktop sizes its session itself.
        let wide = GridSize::new(120, 40);
        ws.session(pane).unwrap().resize(wide).unwrap();
        let phone = ws.open_view().unwrap();
        let laptop = ws.open_view().unwrap();
        let (small, medium) = (GridSize::new(40, 20), GridSize::new(90, 30));
        ws.set_view_size(phone, pane, small).unwrap();
        ws.set_view_size(laptop, pane, medium).unwrap();
        assert_eq!(size(&ws), wide, "only the window was used");
        ws.use_view(phone);
        assert_eq!(size(&ws), small);
        ws.use_view(laptop);
        assert_eq!(size(&ws), medium);
        // It shows another tab: the phone is next.
        ws.perform(Action::NewTab, pane).unwrap();
        assert_eq!(size(&ws), small);
        ws.close_view(phone);
        assert_eq!(size(&ws), wide);
        ws.set_window_focused(window, false);
        ws.set_window_focused(window, true);
        assert_eq!(size(&ws), wide);
    }

    #[test]
    fn a_window_that_nobody_sees_gives_no_size() {
        let mut ws = workspace();
        ws.set_windows_unseen();
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let phone = ws.open_view().unwrap();
        let small = GridSize::new(40, 20);
        ws.use_view(phone);
        ws.set_view_size(phone, pane, small).unwrap();
        ws.perform(Action::NewTab, pane).unwrap();
        assert_ne!(ws.focused_pane(phone), Some(pane));
        let gave = |ws: &Workspace| ws.session(pane).unwrap().gave_size();
        assert_eq!(ws.session(pane).unwrap().pane_size(), small);
        assert!(!gave(&ws), "another pytty can have it on its screen");
        // Back at the terminal, it has the size of the phone again, until the phone goes.
        ws.perform(Action::PreviousTab, pane).unwrap();
        assert_eq!(ws.focused_pane(phone), Some(pane));
        assert!(gave(&ws));
        ws.close_view(phone);
        assert!(!gave(&ws));
    }

    /// Without a window (pytty as a server), and back.
    #[test]
    fn the_tabs_wait_for_the_next_view() {
        let mut ws = workspace();
        let view = ws.open_view().unwrap();
        let pane = ws.focused_pane(view).unwrap();
        ws.close_view(view);
        assert!(ws.session(pane).is_some() && ws.windows().is_empty());
        let view = ws.open_view().unwrap();
        assert_eq!(ws.focused_pane(view), Some(pane));
        ws.close_view(view);
        ws.poll_events();
        let window = ws.open_window(None).unwrap();
        assert_eq!(ws.focused_pane(window), Some(pane), "no new terminal");
        assert_eq!(ws.windows(), [window]);
        assert_eq!(ws.all_windows(), [window]);
        // Without views the window ends its programs, as always.
        ws.close_window(window);
        assert!(ws.session(pane).is_none());
    }

    #[test]
    fn the_first_view_joins_the_windows() {
        let mut ws = workspace();
        let a = ws.open_window(None).unwrap();
        let b = ws.open_window(None).unwrap();
        let hotkey = ws.open_hotkey_window().unwrap();
        ws.set_window_focused(b, true);
        let of = |ws: &Workspace, window| ws.focused_pane(window).unwrap();
        let (in_a, in_b, in_hotkey) = (of(&ws, a), of(&ws, b), of(&ws, hotkey));
        ws.set_shows_spaces(true);
        let view = ws.open_view().unwrap();
        assert_eq!(
            (of(&ws, a), of(&ws, b)),
            (in_a, in_b),
            "nothing moves on the screen"
        );
        assert_eq!(of(&ws, view), in_b);
        let panes = |window| ws.window(window).unwrap().layout.panes();
        assert_eq!(panes(view).len(), 2);
        assert_eq!((panes(a), panes(hotkey)), (panes(view), vec![in_hotkey]));

        // Closing one of them ends nothing.
        ws.close_window(a);
        assert!(ws.session(in_a).is_some());
        assert!(ws.poll_events().contains(&WorkspaceEvent::WindowClosed(a)));
    }

    #[test]
    fn two_windows_can_have_the_focus_in_one_pane() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        let view = ws.open_view().unwrap();
        ws.set_window_focused(view, true);
        let focused = |ws: &Workspace| ws.session(first).unwrap().is_focused();
        assert!(focused(&ws));
        ws.set_window_focused(window, false);
        assert!(focused(&ws));
        ws.perform(Action::NewTab, first).unwrap();
        assert!(!focused(&ws), "only the window without the focus shows it");
    }

    #[test]
    fn a_tab_of_the_set_goes_to_a_new_window() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        ws.perform(Action::NewTab, first).unwrap();
        let view = ws.open_view().unwrap();
        ws.use_view(window);
        let tab = tabs(&ws, window)[0].id;
        let other = ws.move_tab_to(tab, None, 0).unwrap();
        assert_eq!(ws.focused_pane(other), Some(first));
        assert_eq!(tabs(&ws, window).len(), 2);
        assert_eq!(tabs(&ws, view).len(), 2);
    }

    #[test]
    fn undo_works_after_its_window_closed() {
        let mut ws = workspace();
        ws.set_undo_timeout_for_test(Some(std::time::Duration::from_secs(60)));
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        ws.perform(Action::NewTab, first).unwrap();
        let view = ws.open_view().unwrap();
        ws.use_view(view);
        ws.perform(Action::CloseTab, first).unwrap();
        assert_eq!(tabs(&ws, window).len(), 1);
        ws.close_view(view);
        assert!(ws.undo_close());
        assert_eq!(tabs(&ws, window).len(), 2);
        assert!(ws.session(first).is_some());
    }
}
