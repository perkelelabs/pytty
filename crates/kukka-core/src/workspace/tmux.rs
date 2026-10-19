//! tmux control mode in the workspace: a pane running `tmux -CC` (the gateway) gets its
//! tmux session's windows as tabs, in a window of their own, with tmux's panes as splits.
//! tmux owns the layout: tabs and splits follow its notifications, and creating, closing
//! and resizing them is asked of tmux. See [`crate::tmux`].

use std::collections::HashMap;
use std::sync::Arc;

use super::{Notify, Pane, Window, Workspace, WorkspaceEvent};
use crate::action::{Action, Direction};
use crate::layout::{Axis, Node, PaneId, Tab, TabId, WindowId, WindowLayout};
use crate::session::{Result, Session};
use crate::tmux::layout::Cell;
use crate::tmux::{Gateway, Incoming, Message, Request, WINDOW_INFO, WindowInfo};
use kukka_vt::GridSize;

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
                self.list_tmux_windows(client, None);
            }
            Incoming::Reply {
                request: Request::Version,
                lines: Some(lines),
            } => gateway.set_version(lines.first().map_or("", String::as_str)),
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
            Message::LayoutChange { window, layout } => {
                if self.tmux[client].tabs.contains_key(&window) {
                    self.apply_tmux_layout(client, window, &layout);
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
            Message::SessionWindowChanged { window, .. } => {
                if let Some(&tab) = self.tmux[client].tabs.get(&window)
                    && let Some(w) = self.window_of_tab(tab)
                {
                    self.select_tab(w, tab);
                }
            }
            Message::WindowPaneChanged { pane, .. } => {
                if let Some(pane) = self.tmux_pane_id(client, pane) {
                    self.focus_pane(pane);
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
            Message::Exit { .. }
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
            self.apply_tmux_layout(client, info.id, &info.layout);
        } else if let Some(cell) = Cell::parse(&info.layout) {
            let window = self.tmux_window(client);
            let Ok(panes) = self.spawn_tmux_panes(client, window, &cell, &HashMap::new()) else {
                return;
            };
            let root = cell.to_node(&mut |id| panes[&id]);
            let mut tab = Tab::from_root(root, None, false);
            tab.title = Some(info.name.clone());
            let id = tab.id();
            self.tmux[client].tabs.insert(info.id, id);
            if self.window(window).is_some() {
                self.change_layout(window, |layout| {
                    let active = (!layout.is_empty()).then(|| layout.active_index());
                    let end = layout.tabs().len();
                    layout.insert_tab(end, tab);
                    if let Some(active) = active.filter(|_| !info.active) {
                        layout.select_tab(active);
                    }
                    true
                });
            } else {
                self.windows.push(Window {
                    id: window,
                    layout: WindowLayout::from_tab(tab),
                    font_size: self.config.font.size,
                    focused: false,
                    frame: None,
                    broadcast: None,
                });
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
    fn spawn_tmux_panes(
        &mut self,
        client: usize,
        window: WindowId,
        cell: &Cell,
        existing: &HashMap<u32, PaneId>,
    ) -> Result<HashMap<u32, PaneId>> {
        let mut panes = existing.clone();
        for (id, cols, rows) in cell.panes() {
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
        gateway.open_pane(tmux_pane, session.output_sink());
        self.panes.insert(
            pane,
            Pane {
                session: Arc::new(session),
                window,
                profile,
                badge: None,
                tmux: Some(TmuxPane {
                    gateway: gateway_pane,
                    pane: tmux_pane,
                }),
            },
        );
        Ok(pane)
    }

    /// A tmux window's panes or sizes changed: new panes get sessions, gone ones close,
    /// and the tab takes tmux's arrangement.
    fn apply_tmux_layout(&mut self, client: usize, tmux_window: u32, layout: &str) {
        let Some(cell) = Cell::parse(layout) else {
            return;
        };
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
        let Ok(panes) = self.spawn_tmux_panes(client, window, &cell, &current) else {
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
        self.change_layout(window, |layout| {
            let Some(t) = layout.tab_index(tab).and_then(|i| layout.tab_mut(i)) else {
                return false;
            };
            t.set_root(root);
            true
        });
    }

    fn tab_panes(&self, tab: TabId) -> Vec<PaneId> {
        self.windows
            .iter()
            .flat_map(|w| w.layout.tabs())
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
            self.windows.retain(|w| w.id != window);
            self.push(WorkspaceEvent::WindowClosed(window));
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
            .tabs()
            .iter()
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
        let Some((cols, rows)) = self.view_area(tab.root()) else {
            return;
        };
        let state = &mut self.tmux[client];
        let rows = rows.saturating_add(state.status_rows);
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
            // tmux's zoom would leave the other panes' sizes behind; not shown yet.
            Action::ToggleZoom => return true,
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
