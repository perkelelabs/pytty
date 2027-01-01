//! tmux control mode in the workspace: a pane running `tmux -CC` (the gateway) gets its
//! tmux session's windows as tabs, in a window of their own, with tmux's panes as splits.
//! tmux owns the layout: tabs and splits follow its notifications, and creating, closing
//! and resizing them is asked of tmux. See [`crate::tmux`].

use std::collections::HashMap;
use std::sync::Arc;

use super::{Notify, Pane, Window, Workspace, WorkspaceEvent};
use crate::action::{Action, Direction};
use crate::layout::{Axis, Node, PaneId, SplitId, Tab, TabId, TabPlace, WindowId, WindowLayout};
use crate::session::{Result, Session};
use crate::status::AttentionGroup;
use crate::tmux::layout::Cell;
use crate::tmux::{Gateway, Incoming, Message, Request, WINDOW_INFO, WindowInfo};
use pytty_frame::CellRect;
use pytty_vt::GridSize;

/// One tmux client: the gateway pane and the tabs showing tmux's windows.
pub(super) struct TmuxClient {
    /// The pane running `tmux -CC`.
    gateway_pane: PaneId,
    gateway: Arc<Gateway>,
    /// tmux window id to the tab showing it.
    tabs: HashMap<u32, TabId>,
    /// The tmux session attached to.
    session: Option<u32>,
    /// The size last asked of tmux (`refresh-client -C`).
    client_size: Option<(u16, u16)>,
    /// Rows tmux keeps from that size for itself (the status line).
    status_rows: u16,
}

/// A pane that shows a tmux pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TmuxPane {
    /// The gateway pane of its client.
    pub(super) gateway: PaneId,
    pub(super) pane: u32,
}

impl Workspace {
    /// Pick up gateways that started control mode and what tmux sent since the last call.
    pub(super) fn poll_tmux(&mut self) {
        let started: Vec<(PaneId, Arc<Gateway>)> = self
            .panes
            .iter()
            .filter(|(pane, _)| !self.tmux.iter().any(|c| c.gateway_pane == **pane))
            .filter_map(|(&pane, state)| Some((pane, state.session.tmux_gateway()?)))
            .collect();
        for (gateway_pane, gateway) in started {
            self.tmux.push(TmuxClient {
                gateway_pane,
                gateway,
                tabs: HashMap::new(),
                session: None,
                client_size: None,
                status_rows: 0,
            });
        }
        let mut index = 0;
        while index < self.tmux.len() {
            // Control mode ended, or the gateway pane closed and tmux went with it.
            let incoming = self.tmux[index].gateway.take_incoming();
            let ended = incoming.contains(&Incoming::Ended)
                || !self.panes.contains_key(&self.tmux[index].gateway_pane);
            for incoming in incoming {
                if incoming == Incoming::Ended {
                    break;
                }
                self.tmux_incoming(index, incoming);
            }
            if ended {
                self.end_tmux(index);
                continue;
            }
            self.update_client_size(index);
            index += 1;
        }
    }

    fn tmux_incoming(&mut self, client: usize, incoming: Incoming) {
        let gateway = self.tmux[client].gateway.clone();
        match incoming {
            Incoming::Started => {
                gateway.send("display-message -p '#{version}'", Request::Version);
                // tmux lays its windows out for this size before listing them, so the window
                // that opens for them is as big as new windows here (tmux's own default is
                // 80x24; control clients get no status line).
                let size = (self.config.window.columns, self.config.window.rows);
                gateway.send(
                    &format!("refresh-client -C {},{}", size.0, size.1),
                    Request::Ignore,
                );
                self.tmux[client].client_size = Some(size);
                self.list_tmux_windows(client, None);
            }
            Incoming::Reply {
                request: Request::Version,
                lines: Some(lines),
            } => {
                // tmux renames windows after the program in them only as its loop runs, which
                // with nothing else happening can take seconds (a new window stays "tmux").
                // A subscription has it check every second, and %window-renamed follows.
                if gateway.set_version(lines.first().map_or("", String::as_str)) {
                    let names = crate::tmux::protocol::quote("pytty-names:@*:#{window_name}");
                    gateway.send(&format!("refresh-client -B {names}"), Request::Ignore);
                    // Fallen this far behind a pane's output, tmux pauses it and pytty shows
                    // what the pane shows now instead (Message::Pause).
                    gateway.send("refresh-client -f pause-after=10", Request::Ignore);
                }
            }
            Incoming::Reply {
                request: Request::Windows,
                lines: Some(lines),
            } => {
                for info in lines.iter().filter_map(|line| WindowInfo::parse(line)) {
                    self.show_tmux_window(client, &info);
                }
            }
            Incoming::Reply { .. } | Incoming::Ended => {}
            Incoming::Notification(message) => self.tmux_notification(client, message),
        }
    }

    fn tmux_notification(&mut self, client: usize, message: Message) {
        match message {
            Message::LayoutChange {
                window,
                layout,
                zoom,
            } => {
                if self.tmux[client].tabs.contains_key(&window) {
                    self.apply_tmux_layout(client, window, &layout, zoom.as_deref());
                }
            }
            Message::WindowAdd { window } => self.list_tmux_windows(client, Some(window)),
            Message::WindowClose { window } => {
                if let Some(tab) = self.tmux[client].tabs.remove(&window) {
                    self.close_tmux_tab(tab);
                }
            }
            Message::WindowRenamed { window, name } => {
                if let Some(&tab) = self.tmux[client].tabs.get(&window) {
                    self.title_tab(tab, Some(name));
                }
            }
            // tmux changed its current window or its active pane, and the user did not do
            // it here: the tab and the pane are selected in their space, and a space that
            // is not on screen does not show. The late answer to a move of navigation mode
            // changes nothing.
            Message::SessionWindowChanged { window, .. } => {
                if let Some(&tab) = self.tmux[client].tabs.get(&window)
                    && let Some(w) = self.window_of_tab(tab)
                    && !self
                        .navigation_echo(w, &self.find_tab(tab).map_or_else(Vec::new, Tab::panes))
                {
                    self.change_layout(w, |layout| {
                        let at = layout.tab_index(tab);
                        at.is_some_and(|at| layout.select_tab_in_space(at))
                    });
                }
            }
            Message::WindowPaneChanged { pane, .. } => {
                if let Some(pane) = self.tmux_pane_id(client, pane)
                    && let Some(w) = self.window_of(pane)
                    && !self.navigation_echo(w, &[pane])
                {
                    self.change_layout(w, |layout| layout.focus_in_space(pane));
                }
            }
            // Switched to another session: show its windows instead. (The first one is the
            // session attached to, already being listed.)
            Message::SessionChanged { session, .. } => {
                let previous = self.tmux[client].session.replace(session);
                if previous.is_some_and(|previous| previous != session) {
                    for tab in std::mem::take(&mut self.tmux[client].tabs).into_values() {
                        self.close_tmux_tab(tab);
                    }
                    self.list_tmux_windows(client, None);
                }
            }
            // The gateway's reader handles these.
            Message::Exit { .. }
            | Message::Pause { .. }
            | Message::Output { .. }
            | Message::Reply { .. }
            | Message::End => {}
        }
    }

    /// Ask for every window of the session, or for `window` only.
    fn list_tmux_windows(&self, client: usize, window: Option<u32>) {
        let format = crate::tmux::protocol::quote(WINDOW_INFO);
        let command = match window {
            Some(window) => format!("display-message -p -t @{window} {format}"),
            None => format!("list-windows -F {format}"),
        };
        self.tmux[client].gateway.send(&command, Request::Windows);
    }

    /// Show a tmux window: a new tab, or its tab brought up to date.
    fn show_tmux_window(&mut self, client: usize, info: &WindowInfo) {
        if self.tmux[client].tabs.contains_key(&info.id) {
            self.apply_tmux_layout(client, info.id, &info.layout, info.zoom.as_deref());
        } else if let Some(cell) = Cell::parse(&info.layout) {
            let window = self.tmux_window(client);
            let zoom = zoomed_pane(info.zoom.as_deref());
            let Ok(panes) = self.spawn_tmux_panes(client, window, &cell, &HashMap::new(), zoom)
            else {
                return;
            };
            let root = cell.to_node(&mut |id| panes[&id]);
            let mut tab = Tab::from_root(root, None, None);
            tab.set_zoom(zoom.and_then(|(id, ..)| panes.get(&id).copied()));
            tab.title = Some(info.name.clone());
            let id = tab.id();
            let others: Vec<TabId> = self.tmux[client].tabs.values().copied().collect();
            self.tmux[client].tabs.insert(info.id, id);
            if self.window(window).is_some() {
                self.change_layout(window, |layout| {
                    // In the space of the other tabs of the client, also when that space
                    // does not show.
                    let space = others
                        .iter()
                        .find_map(|&other| layout.tab_index(other))
                        .map_or(layout.active_space_index(), |at| at.space);
                    let tabs = &layout.spaces()[space];
                    let active = (!layout.is_empty()).then(|| tabs.active_index());
                    let end = tabs.tabs().len();
                    layout.insert_tab(TabPlace { space, tab: end }, tab);
                    if let Some(tab) = active.filter(|_| !info.active) {
                        layout.select_tab_in_space(TabPlace { space, tab });
                    }
                    true
                });
            } else {
                let layout = WindowLayout::from_tab(tab);
                (self.windows).push(Window::new(window, layout, self.config.font.size));
                self.sync_broadcast(window);
                self.push(WorkspaceEvent::WindowOpened(window));
                self.push(WorkspaceEvent::LayoutChanged(window));
            }
        }
    }

    /// The window holding the client's tabs: where one of them is, else a new one.
    fn tmux_window(&self, client: usize) -> WindowId {
        self.tmux[client]
            .tabs
            .values()
            .find_map(|&tab| self.window_of_tab(tab))
            .unwrap_or_else(WindowId::new)
    }

    /// Sessions for the panes of `cell` not in `existing`, sized as tmux has them.
    /// Sessions for the panes of `cell`, the ones in `existing` resized. A zoomed pane
    /// (id, cols, rows) has the size it shows at.
    fn spawn_tmux_panes(
        &mut self,
        client: usize,
        window: WindowId,
        cell: &Cell,
        existing: &HashMap<u32, PaneId>,
        zoom: Option<(u32, u16, u16)>,
    ) -> Result<HashMap<u32, PaneId>> {
        let mut panes = existing.clone();
        for (id, cols, rows) in cell.panes() {
            let (cols, rows) = match zoom {
                Some((zoomed, cols, rows)) if zoomed == id => (cols, rows),
                _ => (cols, rows),
            };
            if let Some(&pane) = existing.get(&id) {
                if let Some(session) = self.session(pane) {
                    session.set_tmux_size(cols, rows);
                }
                continue;
            }
            let pane = self.spawn_tmux_pane(client, window, id, cols, rows)?;
            panes.insert(id, pane);
        }
        Ok(panes)
    }

    fn spawn_tmux_pane(
        &mut self,
        client: usize,
        window: WindowId,
        tmux_pane: u32,
        cols: u16,
        rows: u16,
    ) -> Result<PaneId> {
        let gateway_pane = self.tmux[client].gateway_pane;
        let gateway = self.tmux[client].gateway.clone();
        // The gateway's profile and cell metrics.
        let profile = self
            .panes
            .get(&gateway_pane)
            .and_then(|p| p.profile.clone());
        let metrics = self
            .session(gateway_pane)
            .map(Session::size)
            .unwrap_or_default();
        let size = GridSize {
            cols: cols.max(1),
            rows: rows.max(1),
            ..metrics
        };
        let pane = PaneId::new();
        let config = self
            .config
            .session_config(profile.as_deref(), self.appearance, size);
        let notifier = self.notifier.clone();
        let wakeup: crate::session::Wakeup = Arc::new(move || notifier(Notify::Pane(pane)));
        let session = Session::spawn_tmux_pane(config, wakeup, gateway.clone(), tmux_pane)?;
        // Focus comes with the layout, as for other panes.
        session.focus(false);
        session.set_diagnostics_pane(pane);
        gateway.open_pane(tmux_pane, session.output_sink());
        self.agent_watcher_dirty = true;
        self.panes.insert(
            pane,
            Pane {
                attention: AttentionGroup::Other,
                done_in_focus: false,
                session: Arc::new(session),
                window,
                profile,
                cwd: None,
                badge: None,
                timestamps: None,
                font_size: None,
                tmux: Some(TmuxPane {
                    gateway: gateway_pane,
                    pane: tmux_pane,
                }),
                start: None,
                launch_command: None,
                launch_env: Vec::new(),
                launch_env_remove: Vec::new(),
                restored_foreground: None,
                restore_override: None,
                adopted: false,
            },
        );
        Ok(pane)
    }

    /// A tmux window's panes or sizes changed: new panes get sessions, gone ones close,
    /// and the tab takes tmux's arrangement.
    fn apply_tmux_layout(
        &mut self,
        client: usize,
        tmux_window: u32,
        layout: &str,
        zoom: Option<&str>,
    ) {
        let Some(cell) = Cell::parse(layout) else {
            return;
        };
        let zoom = zoomed_pane(zoom);
        let Some(&tab) = self.tmux[client].tabs.get(&tmux_window) else {
            return;
        };
        let Some(window) = self.window_of_tab(tab) else {
            return;
        };
        // tmux keeps rows of the size it was given for its status line.
        if let Some((cols, rows)) = self.tmux[client].client_size
            && cols == cell.width
        {
            self.tmux[client].status_rows = rows.saturating_sub(cell.height).min(2);
        }
        let current: HashMap<u32, PaneId> = self
            .tab_panes(tab)
            .into_iter()
            .filter_map(|pane| Some((self.panes.get(&pane)?.tmux?.pane, pane)))
            .collect();
        let Ok(panes) = self.spawn_tmux_panes(client, window, &cell, &current, zoom) else {
            return;
        };
        let keep: Vec<u32> = cell.panes().iter().map(|(id, ..)| *id).collect();
        for (id, pane) in &current {
            if !keep.contains(id) {
                self.tmux[client].gateway.forget_pane(*id);
                self.drop_pane(*pane);
            }
        }
        let root = cell.to_node(&mut |id| panes[&id]);
        let zoomed = zoom.and_then(|(id, ..)| panes.get(&id).copied());
        self.change_layout(window, |layout| {
            let Some(t) = layout.tab_index(tab).and_then(|i| layout.tab_mut(i)) else {
                return false;
            };
            t.set_root(root);
            t.set_zoom(zoomed);
            true
        });
    }

    /// Move a divider of a tmux tab: tmux resizes the panes before it to match, and the
    /// layout it sends back moves it. Returns whether tmux was asked.
    pub(super) fn resize_tmux_split(&mut self, tab: TabId, split: SplitId, ratio: f32) -> bool {
        let Some(Node::Split {
            axis,
            first,
            second,
            ..
        }) = self.find_tab(tab).and_then(|t| split_node(t.root(), split))
        else {
            return false;
        };
        let (Some(before), Some(after)) = (self.tmux_area(first), self.tmux_area(second)) else {
            return false;
        };
        let (flag, size, total) = match axis {
            Axis::Horizontal => ("-x", before.0, before.0 + 1 + after.0),
            Axis::Vertical => ("-y", before.1, before.1 + 1 + after.1),
        };
        // The inverse of the ratio a layout gives a split (to_node): its divider over
        // tmux's border.
        let wanted = (ratio.clamp(0.0, 1.0) * f32::from(total) - 0.5).round() as u16;
        let wanted = wanted.clamp(1, total.saturating_sub(2).max(1));
        let Some(pane) = self.panes.get(&first.first_pane()).and_then(|p| p.tmux) else {
            return false;
        };
        if wanted == size {
            return false;
        }
        let Some(client) = self.tmux_client(pane.gateway) else {
            return false;
        };
        client.gateway.send(
            &format!("resize-pane -t %{} {flag} {wanted}", pane.pane),
            Request::Ignore,
        );
        true
    }

    /// The cells tmux gives the panes of `node`, with the borders between them.
    fn tmux_area(&self, node: &Node) -> Option<(u16, u16)> {
        match node {
            Node::Pane(pane) => {
                let size = self.session(*pane)?.size();
                Some((size.cols, size.rows))
            }
            Node::Split {
                axis,
                first,
                second,
                ..
            } => {
                let (a, b) = (self.tmux_area(first)?, self.tmux_area(second)?);
                Some(match axis {
                    Axis::Horizontal => (a.0 + 1 + b.0, a.1.max(b.1)),
                    Axis::Vertical => (a.0.max(b.0), a.1 + 1 + b.1),
                })
            }
        }
    }

    fn tab_panes(&self, tab: TabId) -> Vec<PaneId> {
        self.windows
            .iter()
            .flat_map(|w| w.layout.all_tabs())
            .find(|t| t.id() == tab)
            .map(Tab::panes)
            .unwrap_or_default()
    }

    /// Close a tmux window's tab here (tmux closed it, or the client went away).
    fn close_tmux_tab(&mut self, tab: TabId) {
        let Some(window) = self.window_of_tab(tab) else {
            return;
        };
        for pane in self.tab_panes(tab) {
            self.drop_pane(pane);
        }
        self.change_layout(window, |layout| {
            layout
                .tab_index(tab)
                .and_then(|index| layout.close_tab(index))
                .is_some()
        });
        if self.window(window).is_some_and(|w| w.layout.is_empty()) {
            self.close_empty_window(window);
        }
    }

    /// Control mode ended (detached, tmux exited, or the gateway closed): its tabs close.
    fn end_tmux(&mut self, client: usize) {
        let client = self.tmux.remove(client);
        for tab in client.tabs.into_values() {
            self.close_tmux_tab(tab);
        }
    }

    fn tmux_pane_id(&self, client: usize, tmux_pane: u32) -> Option<PaneId> {
        let gateway = self.tmux[client].gateway_pane;
        self.panes
            .iter()
            .find(|(_, p)| {
                p.tmux
                    == Some(TmuxPane {
                        gateway,
                        pane: tmux_pane,
                    })
            })
            .map(|(&pane, _)| pane)
    }

    fn tmux_client(&self, gateway: PaneId) -> Option<&TmuxClient> {
        self.tmux.iter().find(|c| c.gateway_pane == gateway)
    }

    /// The tmux window shown by the tab holding `pane`.
    fn tmux_window_of(&self, pane: PaneId, client: &TmuxClient) -> Option<u32> {
        let window = self.window_of(pane)?;
        let tab = self
            .window(window)?
            .layout
            .all_tabs()
            .find(|t| t.contains(pane))?
            .id();
        client
            .tabs
            .iter()
            .find(|(_, t)| **t == tab)
            .map(|(id, _)| *id)
    }

    /// Ask tmux to make room for the client's views: the size of the tab shown in the
    /// window, from the sizes the frontend gave its panes plus tmux's borders. Off-by-one
    /// differences from rounding are left alone, so the two never chase each other.
    fn update_client_size(&mut self, client: usize) {
        let Some(tab) = self.tmux[client].tabs.values().find_map(|&tab| {
            let window = self.window_of_tab(tab)?;
            let w = self.window(window)?;
            (w.layout.active_tab().id() == tab).then(|| w.layout.active_tab().clone())
        }) else {
            return;
        };
        // A zoomed pane's view is the whole tab's.
        let area = if tab.is_zoomed() {
            self.session(tab.focused())
                .and_then(Session::tmux_view_size)
        } else {
            self.view_area(tab.root())
        };
        let Some((cols, rows)) = area else {
            return;
        };
        let state = &mut self.tmux[client];
        let rows = rows.saturating_add(state.status_rows);
        // The views decide: tmux's panes are made to fit them exactly, also when that means
        // a resize right after a split (a view comes out a cell short of its pane).
        let close = state
            .client_size
            .is_some_and(|(c, r)| c.abs_diff(cols) <= 1 && r.abs_diff(rows) <= 1);
        if close || cols < 2 || rows < 2 {
            return;
        }
        state.client_size = Some((cols, rows));
        state
            .gateway
            .send(&format!("refresh-client -C {cols},{rows}"), Request::Ignore);
    }

    /// The cells the views of `node` cover, borders between panes counted as tmux does.
    fn view_area(&self, node: &Node) -> Option<(u16, u16)> {
        match node {
            Node::Pane(pane) => self.session(*pane)?.tmux_view_size(),
            Node::Split {
                axis,
                first,
                second,
                ..
            } => {
                let (a, b) = (self.view_area(first)?, self.view_area(second)?);
                Some(match axis {
                    Axis::Horizontal => (a.0 + 1 + b.0, a.1.max(b.1)),
                    Axis::Vertical => (a.0.max(b.0), a.1 + 1 + b.1),
                })
            }
        }
    }

    /// Whether `pane` runs `tmux -CC` for a client.
    pub(super) fn is_tmux_gateway(&self, pane: PaneId) -> bool {
        self.tmux.iter().any(|client| client.gateway_pane == pane)
    }

    /// An action on a pane showing tmux, done by tmux. Returns whether it was one.
    pub(super) fn perform_tmux(&mut self, action: Action, target: PaneId) -> bool {
        let Some(tmux) = self.panes.get(&target).and_then(|p| p.tmux) else {
            return false;
        };
        let Some(client) = self.tmux_client(tmux.gateway) else {
            return false;
        };
        let pane = tmux.pane;
        let command = match action {
            Action::NewTab => "new-window".to_owned(),
            // Before the session's lowest-numbered window.
            Action::NewTabAtStart => "new-window -b -t :^".to_owned(),
            Action::Split(dir) => {
                let (axis, before) = match dir {
                    Direction::Right => ("-h", ""),
                    Direction::Left => ("-h", " -b"),
                    Direction::Down => ("-v", ""),
                    Direction::Up => ("-v", " -b"),
                };
                format!("split-window {axis}{before} -t %{pane}")
            }
            Action::ResizePane(dir) => {
                let flag = match dir {
                    Direction::Left => "L",
                    Direction::Right => "R",
                    Direction::Up => "U",
                    Direction::Down => "D",
                };
                format!("resize-pane -{flag} -t %{pane} 2")
            }
            Action::EqualizePanes => format!("select-layout -E -t %{pane}"),
            // tmux zooms; the layout it sends shows the zoom.
            Action::ToggleZoom => format!("resize-pane -Z -t %{pane}"),
            _ => return false,
        };
        client.gateway.send(&command, Request::Ignore);
        true
    }

    /// Closing panes, tabs or the window of tmux's is asked of tmux: it kills the pane or
    /// window, or the client detaches. Returns whether `target` shows tmux.
    pub(super) fn close_tmux(&mut self, action: Action, target: PaneId) -> bool {
        let Some(tmux) = self.panes.get(&target).and_then(|p| p.tmux) else {
            return false;
        };
        let Some(client) = self.tmux_client(tmux.gateway) else {
            return false;
        };
        let command = match action {
            Action::ClosePane => format!("kill-pane -t %{}", tmux.pane),
            Action::CloseTab => match self.tmux_window_of(target, client) {
                Some(window) => format!("kill-window -t @{window}"),
                None => return true,
            },
            Action::CloseWindow => "detach-client".to_owned(),
            _ => return false,
        };
        client.gateway.send(&command, Request::Ignore);
        true
    }

    /// `close_space`: tmux closes its own tabs in space `space` of `window`. A client that
    /// has all its tabs in the space detaches, as for `close_window`: its session goes on.
    /// A client that also has tabs in another space is asked to kill the window of each
    /// tab of the space, as `close_tab` does for one. Returns the tabs of tmux in the
    /// space: they stay until tmux reports that they are gone.
    pub(super) fn close_tmux_tabs(&self, window: WindowId, space: usize) -> Vec<TabId> {
        let Some(space) = self
            .window(window)
            .and_then(|w| w.layout.spaces().get(space))
        else {
            return Vec::new();
        };
        let in_space = |tab: TabId| space.tabs().iter().any(|t| t.id() == tab);
        let mut closing = Vec::new();
        for client in &self.tmux {
            let (here, elsewhere): (Vec<_>, Vec<_>) =
                client.tabs.iter().partition(|(_, tab)| in_space(**tab));
            if here.is_empty() {
                continue;
            }
            if elsewhere.is_empty() {
                client.gateway.send("detach-client", Request::Ignore);
            }
            for (tmux_window, tab) in here {
                if !elsewhere.is_empty() {
                    let command = format!("kill-window -t @{tmux_window}");
                    client.gateway.send(&command, Request::Ignore);
                }
                closing.push(*tab);
            }
        }
        closing
    }

    /// A tab title set here names the tmux window too.
    pub(super) fn rename_tmux_window(&self, tab: TabId, title: Option<&str>) {
        for client in &self.tmux {
            if let Some((&window, _)) = client.tabs.iter().find(|(_, t)| **t == tab) {
                let command = match title {
                    Some(title) => format!(
                        "rename-window -t @{window} {}",
                        crate::tmux::protocol::quote(title)
                    ),
                    None => format!("set-window-option -t @{window} automatic-rename on"),
                };
                client.gateway.send(&command, Request::Ignore);
            }
        }
    }

    /// The user focused a tmux pane: make it tmux's active pane and window too, so tmux
    /// (and the next attach) agrees.
    pub(super) fn select_tmux_pane(&self, pane: PaneId) {
        let Some(tmux) = self.panes.get(&pane).and_then(|p| p.tmux) else {
            return;
        };
        if let Some(client) = self.tmux_client(tmux.gateway) {
            let pane = tmux.pane;
            client
                .gateway
                .send(&format!("select-window -t %{pane}"), Request::Ignore);
            client
                .gateway
                .send(&format!("select-pane -t %{pane}"), Request::Ignore);
        }
    }

    /// Whether `tab` shows a tmux window (tmux owns its layout).
    pub(super) fn is_tmux_tab(&self, tab: TabId) -> bool {
        self.tmux.iter().any(|c| c.tabs.values().any(|t| *t == tab))
    }

    /// A tmux tab as tmux lays it out, in cells: each pane's place and size, one-cell
    /// borders between them (where tmux draws its own), and the whole size. Views laid out
    /// from it match tmux's panes exactly, so pytty never has to ask tmux for another size
    /// after a split. `None` for other tabs. A zoomed tab is its zoomed pane alone.
    pub fn tmux_cells(&self, tab: TabId) -> Option<TmuxCells> {
        if !self.is_tmux_tab(tab) {
            return None;
        }
        let t = self.find_tab(tab)?;
        let mut panes = Vec::new();
        let (cols, rows) = if t.is_zoomed() {
            let size = self.session(t.focused())?.size();
            panes.push((t.focused(), cell_rect(0, 0, (size.cols, size.rows))));
            (size.cols, size.rows)
        } else {
            self.place_tmux_cells(t.root(), (0, 0), &mut panes)?
        };
        Some(TmuxCells { cols, rows, panes })
    }

    /// Place the panes of `node` from cell `at`; returns the cells it covers.
    fn place_tmux_cells(
        &self,
        node: &Node,
        at: (u16, u16),
        out: &mut Vec<(PaneId, CellRect)>,
    ) -> Option<(u16, u16)> {
        match node {
            Node::Pane(pane) => {
                let size = self.session(*pane)?.size();
                out.push((*pane, cell_rect(at.0, at.1, (size.cols, size.rows))));
                Some((size.cols, size.rows))
            }
            Node::Split {
                axis,
                first,
                second,
                ..
            } => {
                let a = self.place_tmux_cells(first, at, out)?;
                let next = match axis {
                    Axis::Horizontal => (at.0 + a.0 + 1, at.1),
                    Axis::Vertical => (at.0, at.1 + a.1 + 1),
                };
                let b = self.place_tmux_cells(second, next, out)?;
                Some(match axis {
                    Axis::Horizontal => (a.0 + 1 + b.0, a.1.max(b.1)),
                    Axis::Vertical => (a.0.max(b.0), a.1 + 1 + b.1),
                })
            }
        }
    }

    /// A window with tmux's tabs is closing: their clients detach (tmux keeps running).
    pub(super) fn detach_tmux_in(&self, window: WindowId) {
        for client in &self.tmux {
            let shown = client
                .tabs
                .values()
                .any(|&tab| self.window_of_tab(tab) == Some(window));
            if shown {
                client.gateway.send("detach-client", Request::Ignore);
            }
        }
    }
}

/// A tmux tab in cells ([`Workspace::tmux_cells`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TmuxCells {
    /// The whole tab, borders included.
    pub cols: u16,
    pub rows: u16,
    /// Each pane's cells, left to right and top to bottom.
    pub panes: Vec<(PaneId, CellRect)>,
}

fn cell_rect(col: u16, row: u16, (cols, rows): (u16, u16)) -> CellRect {
    CellRect {
        col,
        row,
        cols,
        rows,
    }
}

/// The pane a zoom layout shows and its size: (tmux pane, cols, rows).
fn zoomed_pane(zoom: Option<&str>) -> Option<(u32, u16, u16)> {
    let cell = Cell::parse(zoom?)?;
    match cell.kind {
        crate::tmux::layout::Kind::Pane(id) => Some((id, cell.width, cell.height)),
        _ => None,
    }
}

fn split_node(node: &Node, split: SplitId) -> Option<&Node> {
    match node {
        Node::Pane(_) => None,
        Node::Split {
            id, first, second, ..
        } => {
            if *id == split {
                Some(node)
            } else {
                split_node(first, split).or_else(|| split_node(second, split))
            }
        }
    }
}
