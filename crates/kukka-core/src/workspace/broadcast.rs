//! Broadcast input, as in iTerm2: what is typed or pasted in a pane of a window's group goes
//! to every pane of the group. A window has at most one kind of group ([`Broadcast`]); a
//! pane outside it types only into itself. Shortcuts run once, on their own pane; mouse
//! input and scripted text (`kukka send-text`) go only to the pane they address.

use super::{Window, Workspace, WorkspaceEvent};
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
                panes.retain(|&pane| layout.tab_of(pane).is_some());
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
        let tabs = self.layout.tabs().iter();
        match &self.broadcast {
            Some(Broadcast::Tabs(_)) => tabs
                .filter(|tab| tab.contains(pane))
                .flat_map(Tab::panes)
                .collect(),
            Some(Broadcast::Panes(group)) => tabs
                .flat_map(Tab::panes)
                .filter(|p| group.contains(p))
                .collect(),
            _ => tabs.flat_map(Tab::panes).collect(),
        }
    }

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

    /// Tell the window's sessions whether they are in its group, for the indicator frames
    /// draw ([`kukka_frame::Frame::broadcast`]).
    pub(super) fn sync_broadcast(&self, window: WindowId) {
        let Some(w) = self.window(window) else {
            return;
        };
        for pane in w.layout.tabs().iter().flat_map(Tab::panes) {
            if let Some(session) = self.session(pane) {
                session.set_broadcasting(w.in_broadcast(pane));
            }
        }
    }

    /// Whether `pane` is in its window's broadcast group, for an indicator: what is typed
    /// in it goes to the group, and what is typed in the group reaches it.
    pub fn is_broadcasting(&self, pane: PaneId) -> bool {
        self.pane_window(pane).is_some_and(|w| w.in_broadcast(pane))
    }

    /// The other sessions input to `pane` goes to. tmux gateways are left out: they take no
    /// typing, and Escape detaches them.
    pub(super) fn broadcast_peers(&self, pane: PaneId) -> Vec<&Session> {
        let Some(w) = self.pane_window(pane) else {
            return Vec::new();
        };
        w.broadcast_group(pane)
            .into_iter()
            .filter(|&p| p != pane && !self.is_tmux_gateway(p))
            .filter_map(|p| self.session(p))
            .collect()
    }

    /// `(enabled, checked)` of a `broadcast_*` action on `pane`.
    pub(super) fn broadcast_action_state(&self, action: Action, pane: PaneId) -> (bool, bool) {
        let Some(w) = self.pane_window(pane) else {
            return (false, false);
        };
        let checked = match action {
            Action::BroadcastWindow => w.broadcast == Some(Broadcast::Window),
            Action::BroadcastTab => {
                matches!(w.broadcast, Some(Broadcast::Tabs(_))) && w.in_broadcast(pane)
            }
            Action::BroadcastPane => w.in_broadcast(pane),
            _ => return (w.broadcast.is_some(), false),
        };
        (true, checked)
    }

    /// Run a `broadcast_*` action on `pane`. They toggle: the window's group, the pane's
    /// tab as a group, or the pane in a group of chosen panes (which the group so far turns
    /// into). Returns whether the group changed.
    pub(super) fn perform_broadcast(&mut self, action: Action, pane: PaneId) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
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
            Action::BroadcastOff => None,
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
