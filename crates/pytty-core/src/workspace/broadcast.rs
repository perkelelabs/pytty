//! Broadcast input, as in iTerm2: what is typed or pasted in a pane of a window's group goes
//! to every pane of the group. A window has at most one kind of group ([`Broadcast`]); a
//! pane outside it types only into itself. Every pane of every window can also type
//! together ([`Workspace::set_broadcast_all`]), over the windows' groups. With a source pane
//! ([`Workspace::set_broadcast_source`]) only it sends: typing in the other panes of its
//! group stays in each. Shortcuts run once, on their own pane; mouse input and scripted
//! text (`pytty send-text`) go only to the pane they address.
//!
//! The shortcut (`broadcast_toggle`) starts the narrowest group, the panes of the tab on
//! screen, and held down it asks for a chooser of the wider ones
//! ([`AppUi::BroadcastChooser`], [`Workspace::broadcast_choices`]).

use super::{ActionInfo, AppUi, Unavailable, Window, Workspace, WorkspaceEvent};
use crate::action::Action;
use crate::layout::{PaneId, TabId, WindowId};
use crate::session::Session;

/// Which panes of a window type together; see [`Workspace::set_broadcast`]. The window's
/// pinned panes belong to no tab: a group of tabs has them only when `pinned` says so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Broadcast {
    /// Every pane of every tab of the window, and with `pinned` its pinned panes.
    Window { pinned: bool },
    /// Every pane of each of these tabs; each tab is a group of its own. With `pinned` the
    /// window's pinned panes are in the group of each (and type into the tab on screen).
    Tabs { tabs: Vec<TabId>, pinned: bool },
    /// These panes, from any of the window's tabs, pinned ones too.
    Panes(Vec<PaneId>),
}

impl Broadcast {
    /// Every pane of the window, its pinned panes too (`broadcast_window`).
    pub const WINDOW: Broadcast = Broadcast::Window { pinned: true };

    /// The panes of one tab and nothing else (`broadcast_toggle`, `broadcast_tab`).
    pub fn tab(tab: TabId) -> Self {
        Broadcast::Tabs {
            tabs: vec![tab],
            pinned: false,
        }
    }

    /// Whether the window's pinned panes are in a group of tabs (`false` for chosen panes).
    pub fn has_pinned(&self) -> bool {
        match self {
            Broadcast::Window { pinned } | Broadcast::Tabs { pinned, .. } => *pinned,
            Broadcast::Panes(_) => false,
        }
    }

    fn set_pinned(&mut self, on: bool) {
        if let Broadcast::Window { pinned } | Broadcast::Tabs { pinned, .. } = self {
            *pinned = on;
        }
    }
}

/// What the last `broadcast_toggle` did, until its key repeats or comes up: a held key
/// opens the chooser and never leaves broadcasting off.
#[derive(Clone, Debug)]
pub(super) struct BroadcastPress {
    pane: PaneId,
    /// What the press ended, to bring back when the key turns out to be held.
    ended: Option<BroadcastState>,
}

#[derive(Clone, Debug)]
struct BroadcastState {
    window: WindowId,
    all: bool,
    group: Option<Broadcast>,
    source: Option<PaneId>,
}

impl Window {
    /// Forget tabs and panes that left the window; a group with none left ends.
    pub(super) fn prune_broadcast(&mut self) {
        let layout = &self.layout;
        let ended = match &mut self.broadcast {
            Some(Broadcast::Tabs { tabs, .. }) => {
                tabs.retain(|&tab| layout.tab_index(tab).is_some());
                tabs.is_empty()
            }
            Some(Broadcast::Panes(panes)) => {
                panes.retain(|&pane| layout.contains(pane));
                panes.is_empty()
            }
            Some(Broadcast::Window { .. }) | None => false,
        };
        if ended {
            self.broadcast = None;
        }
    }

    fn in_broadcast(&self, pane: PaneId) -> bool {
        let tab = self.tab_id_of(pane);
        match &self.broadcast {
            None => false,
            Some(Broadcast::Panes(panes)) => panes.contains(&pane),
            Some(Broadcast::Window { pinned }) => tab.is_some() || *pinned,
            Some(Broadcast::Tabs { tabs, pinned }) => match tab {
                Some(tab) => tabs.contains(&tab),
                None => *pinned,
            },
        }
    }

    /// The panes `pane` types into, in layout order; empty when only into itself.
    fn broadcast_group(&self, pane: PaneId) -> Vec<PaneId> {
        if !self.in_broadcast(pane) {
            return Vec::new();
        }
        let layout = &self.layout;
        let mut panes = layout.panes();
        match &self.broadcast {
            None => {}
            Some(Broadcast::Panes(group)) => panes.retain(|p| group.contains(p)),
            Some(Broadcast::Window { pinned }) => {
                panes.retain(|&p| *pinned || !layout.is_pinned(p));
            }
            Some(Broadcast::Tabs { tabs, pinned }) => {
                // A pinned pane types into the tab it is seen in, when that is a group.
                let tab = self.tab_id_of(pane).or_else(|| {
                    Some(layout.active_tab().id()).filter(|active| tabs.contains(active))
                });
                panes.retain(|&p| match self.tab_id_of(p) {
                    Some(t) => Some(t) == tab,
                    None => *pinned,
                });
            }
        }
        panes
    }

    /// The tab `pane` belongs to. A pinned pane belongs to none: a group of tabs has it
    /// only with `pinned`, a group of chosen panes can have it.
    fn tab_id_of(&self, pane: PaneId) -> Option<TabId> {
        let tab = self.layout.tab(self.layout.tab_of(pane)?)?;
        Some(tab.id())
    }

    /// The narrowest group `pane` can start (`broadcast_toggle`): the panes of its tab. A
    /// pinned pane starts the tab on screen with the pinned panes, or it would be left out
    /// of its own group.
    fn tab_scope(&self, pane: PaneId) -> Broadcast {
        Broadcast::Tabs {
            tabs: vec![self.tab_on_screen(pane)],
            pinned: self.layout.is_pinned(pane),
        }
    }

    /// `pane`'s tab; for a pinned pane the tab on screen.
    fn tab_on_screen(&self, pane: PaneId) -> TabId {
        self.tab_id_of(pane)
            .unwrap_or_else(|| self.layout.active_tab().id())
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
        for window in self.all_windows() {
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
    /// draw ([`pytty_frame::Frame::broadcast`]).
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
            Action::BroadcastToggle => self.broadcast_all || w.in_broadcast(pane),
            Action::BroadcastAll => self.broadcast_all,
            Action::BroadcastWindow => w.broadcast == Some(Broadcast::WINDOW),
            Action::BroadcastOtherTabs => matches!(w.broadcast, Some(Broadcast::Window { .. })),
            Action::BroadcastPinned => {
                // Nothing to add without pinned panes; taking them out always works.
                let on = w.broadcast.as_ref().is_some_and(Broadcast::has_pinned);
                let pinned = on || w.layout.pinned().is_some();
                return ((!pinned).then_some(Unavailable::NoPinnedPane), on);
            }
            Action::BroadcastTab => {
                matches!(w.broadcast, Some(Broadcast::Tabs { .. })) && w.in_broadcast(pane)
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

    /// Run a `broadcast_*` action on `pane`. They toggle: the pane's tab on or everything
    /// off (`broadcast_toggle`), all windows together, the window's group, the other tabs or
    /// the pinned panes in the group, the pane's tab as a group, the pane in a group of
    /// chosen panes (which the group so far turns into), or the pane as its group's only
    /// sender (starting its tab's group when it is in none). `broadcast_off` ends what
    /// `pane` is part of. Returns whether anything changed.
    pub(super) fn perform_broadcast(&mut self, action: Action, pane: PaneId) -> bool {
        let Some(window) = self.window_of(pane) else {
            return false;
        };
        match action {
            Action::BroadcastToggle => {
                let ended = self.is_broadcasting(pane).then(|| BroadcastState {
                    window,
                    all: self.broadcast_all,
                    group: self.broadcast(window).cloned(),
                    source: self.broadcast_source(),
                });
                let changed = if ended.is_some() {
                    self.perform_broadcast(Action::BroadcastOff, pane)
                } else {
                    let scope = self.window(window).map(|w| w.tab_scope(pane));
                    self.set_broadcast(window, scope)
                };
                self.broadcast_press = Some(BroadcastPress { pane, ended });
                return changed;
            }
            Action::BroadcastAll => return self.set_broadcast_all(!self.broadcast_all),
            Action::BroadcastSource => {
                if self.broadcast_source() == Some(pane) {
                    return self.set_broadcast_source(None);
                }
                if !self.is_broadcasting(pane) {
                    let scope = self.window(window).map(|w| w.tab_scope(pane));
                    self.set_broadcast(window, scope);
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
                (w.broadcast != Some(Broadcast::WINDOW)).then_some(Broadcast::WINDOW)
            }
            // The other tabs join the group or leave it; the pinned panes stay as they are.
            Action::BroadcastOtherTabs => Some(match &w.broadcast {
                Some(Broadcast::Window { pinned }) => Broadcast::Tabs {
                    tabs: vec![w.tab_on_screen(pane)],
                    pinned: *pinned,
                },
                Some(Broadcast::Tabs { pinned, .. }) => Broadcast::Window { pinned: *pinned },
                Some(Broadcast::Panes(_)) | None => Broadcast::Window {
                    pinned: w.layout.is_pinned(pane),
                },
            }),
            // The pinned panes join the group or leave it; without a group of tabs the
            // pane's tab starts one.
            Action::BroadcastPinned => {
                let mut group = match &w.broadcast {
                    Some(group @ (Broadcast::Window { .. } | Broadcast::Tabs { .. })) => {
                        group.clone()
                    }
                    Some(Broadcast::Panes(_)) | None => Broadcast::tab(w.tab_on_screen(pane)),
                };
                let on = !group.has_pinned();
                if on && w.layout.pinned().is_none() {
                    return false;
                }
                group.set_pinned(on);
                Some(group)
            }
            Action::BroadcastTab => {
                let Some(tab) = w.tab_id_of(pane) else {
                    return false;
                };
                let (mut tabs, pinned) = match &w.broadcast {
                    Some(Broadcast::Tabs { tabs, pinned }) => (tabs.clone(), *pinned),
                    _ => (Vec::new(), false),
                };
                toggle(&mut tabs, tab);
                Some(Broadcast::Tabs { tabs, pinned })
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

    /// What the chooser of a held `broadcast_toggle` offers for `pane`
    /// ([`AppUi::BroadcastChooser`]), top to bottom: the scopes from narrow to wide, the
    /// source, stop. Each is an action with its title and its state for the pane
    /// (`checked`: in effect now); `None` is a separator. Show them as a menu and perform
    /// what is picked on `pane` ([`Workspace::perform`]).
    pub fn broadcast_choices(&self, pane: PaneId) -> Vec<Option<ActionInfo>> {
        const CHOICES: [Option<Action>; 8] = [
            Some(Action::BroadcastTab),
            Some(Action::BroadcastOtherTabs),
            Some(Action::BroadcastPinned),
            Some(Action::BroadcastAll),
            None,
            Some(Action::BroadcastSource),
            None,
            Some(Action::BroadcastOff),
        ];
        CHOICES
            .into_iter()
            .map(|choice| choice.map(|action| self.action_info(action, pane)))
            .collect()
    }

    /// The key of a `broadcast_toggle` is held (its first repeat): ask for the chooser at
    /// `pane`. The press toggled already; when it ended broadcasting, that comes back
    /// first, so holding never turns it off. Later repeats of the same press do nothing.
    pub(super) fn broadcast_held(&mut self, pane: PaneId) {
        let Some(press) = self.broadcast_press.take().filter(|p| p.pane == pane) else {
            return;
        };
        let Some(window) = self.window_of(pane) else {
            return;
        };
        if let Some(state) = press.ended.filter(|state| state.window == window) {
            self.set_broadcast(window, state.group);
            self.set_broadcast_all(state.all);
            self.set_broadcast_source(state.source.filter(|p| self.panes.contains_key(p)));
        }
        self.push(WorkspaceEvent::Ui {
            window,
            ui: AppUi::BroadcastChooser(pane),
        });
    }

    /// A key came up: the repeats of the last `broadcast_toggle` are over.
    pub(super) fn broadcast_released(&mut self) {
        self.broadcast_press = None;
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
