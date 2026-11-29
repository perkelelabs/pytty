//! Broadcast input, as in iTerm2: what is typed or pasted in a pane of a window's group goes
//! to every pane of the group. A window has at most one kind of group ([`Broadcast`]); a
//! pane outside it types only into itself. Every pane of every window can also type
//! together ([`Workspace::set_broadcast_all`]), over the windows' groups. With a source pane
//! ([`Workspace::set_broadcast_source`]) only it sends: typing in the other panes of its
//! group stays in each. Shortcuts run once, on their own pane; mouse input and scripted
//! text (`kukka send-text`) go only to the pane they address.

use super::{Unavailable, Window, Workspace, WorkspaceEvent};
use crate::action::Action;
use crate::layout::{PaneId, Tab, TabId, WindowId};
use crate::session::Session;

/// Which panes of a window type together; see [`Workspace::set_broadcast`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Broadcast {
    /// Every pane of the window.
    Window,
    /// Every pane of each of these tabs; each tab is a group of its own.
    Tabs(Vec<TabId>),
    /// These panes, from any of the window's tabs.
    Panes(Vec<PaneId>),
}

impl Window {
    /// Forget tabs and panes that left the window; a group with none left ends.
    pub(super) fn prune_broadcast(&mut self) {
        let layout = &self.layout;
        let ended = match &mut self.broadcast {
            Some(Broadcast::Tabs(tabs)) => {
                tabs.retain(|&tab| layout.tab_index(tab).is_some());
                tabs.is_empty()
            }
            Some(Broadcast::Panes(panes)) => {
                panes.retain(|&pane| layout.contains(pane));
                panes.is_empty()
            }
            Some(Broadcast::Window) | None => false,
        };
        if ended {
            self.broadcast = None;
        }
    }

    fn in_broadcast(&self, pane: PaneId) -> bool {
        match &self.broadcast {
            None => false,
            Some(Broadcast::Window) => true,
            Some(Broadcast::Tabs(tabs)) => self.tab_id_of(pane).is_some_and(|t| tabs.contains(&t)),
            Some(Broadcast::Panes(panes)) => panes.contains(&pane),
        }
    }

    /// The panes `pane` types into, in layout order; empty when only into itself.
    fn broadcast_group(&self, pane: PaneId) -> Vec<PaneId> {
        if !self.in_broadcast(pane) {
            return Vec::new();
        }
        let mut panes = self.layout.panes();
        match &self.broadcast {
            Some(Broadcast::Tabs(_)) => {
                return self
                    .layout
                    .tabs()
                    .iter()
                    .filter(|tab| tab.contains(pane))
                    .flat_map(Tab::panes)
                    .collect();
            }
            Some(Broadcast::Panes(group)) => panes.retain(|p| group.contains(p)),
            _ => {}
        }
        panes
    }

    /// The tab `pane` belongs to. A pinned pane belongs to none: a tab's group leaves it
    /// out, a window's or a group of chosen panes can have it.
    fn tab_id_of(&self, pane: PaneId) -> Option<TabId> {
        self.layout.tab_of(pane).map(|i| self.layout.tabs()[i].id())
    }
}

impl Workspace {
    /// A window's broadcast group; `None` while each pane types only into itself.
    pub fn broadcast(&self, window: WindowId) -> Option<&Broadcast> {
        self.window(window)?.broadcast.as_ref()
    }

    /// Start, change or (with `None`) end a window's broadcast group. Tabs and panes not in
    /// the window are left out, and a group left empty ends. Queues `LayoutChanged` and
    /// returns `true` when the group changed.
    pub fn set_broadcast(&mut self, window: WindowId, broadcast: Option<Broadcast>) -> bool {
        let Some(w) = self.window_mut(window) else {
            return false;
        };
        let before = std::mem::replace(&mut w.broadcast, broadcast);
        w.prune_broadcast();
        if w.broadcast == before {
            return false;
        }
        self.sync_broadcast(window);
        self.push(WorkspaceEvent::LayoutChanged(window));
        true
    }

    /// Whether every pane of every window types together.
    pub fn broadcast_all(&self) -> bool {
        self.broadcast_all
    }

    /// Every pane of every window types together (`true`, over the windows' own groups), or
    /// the windows' groups apply again. Queues `LayoutChanged` for every window and returns
    /// `true` when it changed.
    pub fn set_broadcast_all(&mut self, on: bool) -> bool {
        if self.broadcast_all == on {
            return false;
        }
        self.broadcast_all = on;
        for window in self.windows() {
            self.sync_broadcast(window);
            self.push(WorkspaceEvent::LayoutChanged(window));
        }
        true
    }

    /// The pane whose typing alone reaches its group, if one is set and still open.
    pub fn broadcast_source(&self) -> Option<PaneId> {
        self.broadcast_source
            .filter(|pane| self.panes.contains_key(pane))
    }

    /// Make `pane` its group's only sender: typing in the other panes of the group stays in
    /// each, which still receive what is typed in `pane`. `None` lets every pane of a group
    /// send again. Queues `LayoutChanged` for the windows concerned; returns whether it
    /// changed.
    pub fn set_broadcast_source(&mut self, pane: Option<PaneId>) -> bool {
        let before = self.broadcast_source();
        if before == pane {
            return false;
        }
        self.broadcast_source = pane;
        let mut windows: Vec<WindowId> = [before, pane]
            .into_iter()
            .flatten()
            .filter_map(|pane| self.window_of(pane))
            .collect();
        windows.dedup();
        for window in windows {
            self.push(WorkspaceEvent::LayoutChanged(window));
        }
        true
    }

    /// Tell the window's sessions whether they are in a group, for the indicator frames
    /// draw ([`kukka_frame::Frame::broadcast`]).
    pub(super) fn sync_broadcast(&self, window: WindowId) {
        let Some(w) = self.window(window) else {
            return;
        };
        for pane in w.layout.panes() {
            if let Some(session) = self.session(pane) {
                session.set_broadcasting(self.broadcast_all || w.in_broadcast(pane));
            }
        }
    }

    /// Whether `pane` is in a broadcast group, for an indicator: what is typed in the group
    /// reaches it, and (unless another pane is the source) what is typed in it reaches the
    /// group.
    pub fn is_broadcasting(&self, pane: PaneId) -> bool {
        self.pane_window(pane)
            .is_some_and(|w| self.broadcast_all || w.in_broadcast(pane))
    }

    /// The group `pane` is in, in order (itself included); empty when it is in none.
    fn group_of(&self, pane: PaneId) -> Vec<PaneId> {
        if self.broadcast_all {
            return self.panes_in_order();
        }
        self.pane_window(pane)
            .map(|w| w.broadcast_group(pane))
            .unwrap_or_default()
    }

    /// The other sessions input to `pane` goes to. tmux gateways are left out: they take no
    /// typing, and Escape detaches them.
    pub(super) fn broadcast_peers(&self, pane: PaneId) -> Vec<&Session> {
        let group = self.group_of(pane);
        // A receiver of a source's group types only into itself.
        if self
            .broadcast_source
            .is_some_and(|source| source != pane && group.contains(&source))
        {
            return Vec::new();
        }
        group
            .into_iter()
            .filter(|&p| p != pane && !self.is_tmux_gateway(p))
            .filter_map(|p| self.session(p))
            .collect()
    }

    /// Why a `broadcast_*` action cannot run on `pane` (`None`: it can), and whether it is
    /// checked.
    pub(super) fn broadcast_action_state(
        &self,
        action: Action,
        pane: PaneId,
    ) -> (Option<Unavailable>, bool) {
        let Some(w) = self.pane_window(pane) else {
            return (Some(Unavailable::NotNow), false);
        };
        let checked = match action {
            Action::BroadcastAll => self.broadcast_all,
            Action::BroadcastWindow => w.broadcast == Some(Broadcast::Window),
            Action::BroadcastTab => {
                matches!(w.broadcast, Some(Broadcast::Tabs(_))) && w.in_broadcast(pane)
            }
            Action::BroadcastPane => w.in_broadcast(pane),
            Action::BroadcastSource => self.broadcast_source() == Some(pane),
            _ => {
                let on = self.broadcast_all || w.broadcast.is_some();
                return ((!on).then_some(Unavailable::NoBroadcast), false);
            }
        };
        (None, checked)
    }

    /// Run a `broadcast_*` action on `pane`. They toggle: all windows together, the
    /// window's group, the pane's tab as a group, the pane in a group of chosen panes (which
    /// the group so far turns into), or the pane as its group's only sender (starting a
    /// window group when it is in none). `broadcast_off` ends what `pane` is part of.
    /// Returns whether anything changed.
    pub(super) fn perform_broadcast(&mut self, action: Action, pane: PaneId) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        match action {
            Action::BroadcastAll => return self.set_broadcast_all(!self.broadcast_all),
            Action::BroadcastSource => {
                if self.broadcast_source() == Some(pane) {
                    return self.set_broadcast_source(None);
                }
                if !self.is_broadcasting(pane) {
                    self.set_broadcast(window, Some(Broadcast::Window));
                }
                return self.set_broadcast_source(Some(pane));
            }
            Action::BroadcastOff => {
                let source_here = self
                    .broadcast_source()
                    .is_some_and(|source| self.window_of(source) == Some(window));
                let all = self.set_broadcast_all(false);
                let group = self.set_broadcast(window, None);
                let source = source_here && self.set_broadcast_source(None);
                return all || group || source;
            }
            _ => {}
        }
        let Some(w) = self.window(window) else {
            return false;
        };
        let next = match action {
            Action::BroadcastWindow => {
                (w.broadcast != Some(Broadcast::Window)).then_some(Broadcast::Window)
            }
            Action::BroadcastTab => {
                let Some(tab) = w.tab_id_of(pane) else {
                    return false;
                };
                let mut tabs = match &w.broadcast {
                    Some(Broadcast::Tabs(tabs)) => tabs.clone(),
                    _ => Vec::new(),
                };
                toggle(&mut tabs, tab);
                Some(Broadcast::Tabs(tabs))
            }
            Action::BroadcastPane => {
                let mut panes = match &w.broadcast {
                    Some(Broadcast::Panes(panes)) => panes.clone(),
                    _ => w.broadcast_group(pane),
                };
                let starting = panes.is_empty();
                toggle(&mut panes, pane);
                // Picked from another pane (its context menu): the focused pane, where the
                // typing happens, joins too.
                if starting && let Some(focused) = self.focused_pane(window).filter(|&f| f != pane)
                {
                    panes.push(focused);
                }
                Some(Broadcast::Panes(panes))
            }
            _ => return false,
        };
        self.set_broadcast(window, next)
    }

    fn pane_window(&self, pane: PaneId) -> Option<&Window> {
        self.window_of(pane).and_then(|w| self.window(w))
    }
}

/// Add `item`, or take it out when it is there already.
fn toggle<T: PartialEq>(items: &mut Vec<T>, item: T) {
    match items.iter().position(|i| *i == item) {
        Some(index) => {
            items.remove(index);
        }
        None => items.push(item),
    }
}
