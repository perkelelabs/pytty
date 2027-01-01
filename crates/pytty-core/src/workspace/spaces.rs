//! The spaces of a window: the level between a window and its tabs (ADR 0030). A space owns
//! its tabs ([`crate::layout::Space`]), and a window shows the tabs of its active space.
//! [`Workspace::snapshot`] reads those tabs; [`Workspace::spaces`] reads all spaces.
//!
//! Each window has one space until `new_space` makes a second one. The space actions run
//! only where the frontend shows spaces ([`Workspace::set_shows_spaces`]), and never in the
//! hotkey window.

use std::sync::Arc;

use super::ProjectIcon;
use super::{SpawnOptions, Unavailable, Workspace};
use crate::config::{AgentsSort, SidebarShow};
use crate::layout::{PaneId, SpaceId, TabId, TabPlace, TabSnapshot, WindowId};
use crate::session::Result;

/// All spaces of a window as plain data, with the tabs that the window does not show
/// ([`Workspace::spaces`]).
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSpaces {
    pub id: WindowId,
    /// The index of the space on screen: [`crate::WindowSnapshot`] has its tabs.
    pub active_space: usize,
    pub spaces: Vec<SpaceSnapshot>,
}

/// A space as plain data.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceSnapshot {
    pub id: SpaceId,
    /// Its machine ([`Workspace::machines`]); `None` is this computer.
    pub machine: Option<String>,
    /// Its number, from 1, among the spaces of its machine in the window: `select_space`
    /// takes it.
    pub number: usize,
    /// The name for people ([`Workspace::space_name`]).
    pub name: String,
    /// The name that the user gave; without it, `name` follows the directory of the first
    /// tab.
    pub custom_name: Option<String>,
    /// The favicon of its project, when all its tabs are in one repository of this computer
    /// that has one. It can come later than the first read ([`Workspace::spaces_revision`]).
    pub icon: Option<Arc<ProjectIcon>>,
    /// The index of its active tab in `tabs`.
    pub active_tab: usize,
    pub tabs: Vec<TabSnapshot>,
}

/// A tab that [`Workspace::new_tab`] or [`Workspace::new_space`] opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenedTab {
    pub space: SpaceId,
    pub tab: TabId,
    /// Its first pane.
    pub pane: PaneId,
}

/// The width of the sidebar of a window in logical pixels, until the user changes it
/// ([`Workspace::set_sidebar_width`]).
pub const SIDEBAR_WIDTH: u32 = 200;
/// The smallest width of the sidebar: a row still shows its icon, its number and some
/// letters of its name.
pub const SIDEBAR_WIDTH_MIN: u32 = 140;
/// The largest width of the sidebar, so that a wide window can show long titles while
/// leaving room for its panes. A frontend can give a smaller limit for a narrow window.
pub const SIDEBAR_WIDTH_MAX: u32 = 960;

/// The smallest share of the spaces list in the height of the sidebar, in parts of 1000
/// ([`Workspace::set_sidebar_split`]): the list keeps some rows.
pub const SIDEBAR_SPLIT_MIN: u32 = 100;
/// The largest share of the spaces list, so that the agents list keeps some rows.
pub const SIDEBAR_SPLIT_MAX: u32 = 900;
/// The share of the spaces list until the user drags the divider. It is not related to the
/// number of spaces, so that the divider stays in its place when that number changes.
pub const SIDEBAR_SPLIT_DEFAULT: u32 = 300;

/// A name that the user gave for a space: an empty name is no name.
fn user_name(name: Option<String>) -> Option<String> {
    name.filter(|name| !name.trim().is_empty())
}

impl Workspace {
    /// The frontend shows the spaces of a window: it has a control that selects a space.
    /// Call it one time at start, before a restore. Without it, each window has one space:
    /// the space actions are not available ([`Unavailable::NoSpaces`]), their shortcuts go
    /// to the program ([`Workspace::lookup_key`]), and a restore puts all tabs of a window
    /// into one space ([`Workspace::restore_session`]). The tabs of a space that is not on
    /// screen would have no tab button.
    pub fn set_shows_spaces(&mut self, shows: bool) {
        self.shows_spaces = shows;
    }

    /// Whether the frontend shows spaces ([`Workspace::set_shows_spaces`]).
    pub fn shows_spaces(&self) -> bool {
        self.shows_spaces
    }

    /// Why `window` cannot have a second space (`None`: it can).
    pub(super) fn spaces_unavailable(&self, window: WindowId) -> Option<Unavailable> {
        if !self.shows_spaces {
            Some(Unavailable::NoSpaces)
        } else if self.hotkey_window == Some(window) {
            Some(Unavailable::HotkeyWindow)
        } else {
            None
        }
    }

    /// Whether `window` shows its sidebar: while navigation mode is on in the window
    /// (`navigate_sidebar`), else the override of `toggle_sidebar` when the user set one,
    /// else what `[sidebar] show` says (`auto`: two or more spaces, or two or more machines;
    /// `always`: also one space). Never where the window cannot have a second space (the hotkey window, a
    /// frontend that does not show spaces).
    pub fn sidebar_shown(&self, window: WindowId) -> bool {
        self.sidebar_on(window)
            || (self.navigating(window) && self.spaces_unavailable(window).is_none())
    }

    /// Whether `window` shows its sidebar when navigation mode is off: the check mark of
    /// `toggle_sidebar`.
    pub(super) fn sidebar_on(&self, window: WindowId) -> bool {
        let Some(w) = self.window(window) else {
            return false;
        };
        let default_shown = match self.config.sidebar.show {
            SidebarShow::Auto => {
                w.layout.spaces().len() > 1
                    || (self.shows_machines && !self.config.hosts.is_empty())
            }
            SidebarShow::Always => true,
        };
        self.spaces_unavailable(window).is_none() && w.sidebar.unwrap_or(default_shown)
    }

    /// The width of the sidebar of `window` in logical pixels: the width that the user set,
    /// else `[sidebar] width` (default [`SIDEBAR_WIDTH`]). It is state of the window: the
    /// session file keeps it (`sidebar_width` of a window) when it differs from the setting.
    pub fn sidebar_width(&self, window: WindowId) -> u32 {
        self.window(window)
            .and_then(|w| w.sidebar_width)
            .unwrap_or(self.config.sidebar.width)
    }

    /// Set the width of the sidebar of `window` (a drag of its edge), in the limits
    /// [`SIDEBAR_WIDTH_MIN`] and [`SIDEBAR_WIDTH_MAX`]. Clears the per-window override when
    /// it equals `[sidebar] width`. `false` when it did not change.
    pub fn set_sidebar_width(&mut self, window: WindowId, width: u32) -> bool {
        let width = width.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX);
        let default = self.config.sidebar.width;
        let Some(w) = self.window_mut(window) else {
            return false;
        };
        if w.sidebar_width.unwrap_or(default) == width {
            return false;
        }
        w.sidebar_width = (width != default).then_some(width);
        self.mark_checkpoint_dirty();
        true
    }

    /// Where the divider between the spaces list and the agents list of the sidebar of
    /// `window` is: the share of the spaces list in the height of the sidebar, in parts of
    /// 1000. `None` until the user drags the divider: then the frontend shows
    /// [`SIDEBAR_SPLIT_DEFAULT`]. It is state of the window, not a setting: the session file
    /// keeps it (`sidebar_split` of a window).
    pub fn sidebar_split(&self, window: WindowId) -> Option<u32> {
        self.window(window).and_then(|w| w.sidebar_split)
    }

    /// Set the divider of the sidebar of `window` (a drag), in the limits
    /// [`SIDEBAR_SPLIT_MIN`] and [`SIDEBAR_SPLIT_MAX`]; `None` puts it back to its place
    /// with no drag. `false` when it did not change.
    pub fn set_sidebar_split(&mut self, window: WindowId, share: Option<u32>) -> bool {
        let share = share.map(|share| share.clamp(SIDEBAR_SPLIT_MIN, SIDEBAR_SPLIT_MAX));
        let Some(w) = self.window_mut(window) else {
            return false;
        };
        if w.sidebar_split == share {
            return false;
        }
        w.sidebar_split = share;
        self.mark_checkpoint_dirty();
        true
    }

    /// The order of the agents list of `window`: the order that the user chose there
    /// (`toggle_agents_sort`), else `[sidebar] agents_sort`. A change of the setting clears
    /// the choice of each window. The session file keeps the choice (`agents_sort` of a
    /// window).
    pub fn agents_sort(&self, window: WindowId) -> AgentsSort {
        self.window(window)
            .and_then(|w| w.agents_sort)
            .unwrap_or(self.config.sidebar.agents_sort)
    }

    /// The window that has `space`.
    pub fn window_of_space(&self, space: SpaceId) -> Option<WindowId> {
        let has = |w: &super::Window| w.layout.space_index(space).is_some();
        self.windows_by_use().find(|w| has(w)).map(|w| w.id)
    }

    /// The space of the tab that shows `pane`. For a pinned pane, it is the space on
    /// screen.
    pub fn space_showing(&self, pane: PaneId) -> Option<SpaceId> {
        let layout = &self.window(self.window_of(pane)?)?.layout;
        let at = layout.place_showing(pane)?;
        Some(layout.spaces()[at.space].id())
    }

    /// The tab that shows `pane`, in any space. For a pinned pane, it is the tab on screen.
    pub fn tab_showing(&self, pane: PaneId) -> Option<TabId> {
        let layout = &self.window(self.window_of(pane)?)?.layout;
        Some(layout.tab(layout.place_showing(pane)?)?.id())
    }

    /// The panes of all tabs of `space`, tab by tab. Without the pinned panes: they are in
    /// no tab, so the status of a space, as the indicator of a tab, leaves them out. Empty
    /// when the space is gone.
    pub fn panes_of_space(&self, space: SpaceId) -> Vec<PaneId> {
        let layout = self
            .window_of_space(space)
            .and_then(|window| self.window(window))
            .map(|window| &window.layout);
        let space = layout.and_then(|l| Some(&l.spaces()[l.space_index(space)?]));
        let tabs = space.map_or(&[][..], |space| space.tabs());
        tabs.iter().flat_map(|tab| tab.panes()).collect()
    }

    /// The pane that gets the focus when `space` shows: the focused pane of its active
    /// tab. [`Workspace::activate_pane`] with it shows the space.
    pub fn space_pane(&self, space: SpaceId) -> Option<PaneId> {
        let layout = &self.window(self.window_of_space(space)?)?.layout;
        let space = &layout.spaces()[layout.space_index(space)?];
        Some(space.active_tab().focused())
    }

    /// A new tab as `new_tab` makes it, in the directory of `pane` when `spawn` has none:
    /// at the end of `space`, else of the space of `pane`. It becomes the active tab of
    /// its space, and the window shows the same space as before. `None` when `pane` or
    /// `space` is gone, and when `pane` shows tmux and no `space` is given: tmux then makes
    /// the tab, and it comes later. With a `space`, the tab is always a tab of pytty.
    pub fn new_tab(
        &mut self,
        pane: PaneId,
        space: Option<SpaceId>,
        spawn: &SpawnOptions,
    ) -> Result<Option<OpenedTab>> {
        self.end_key_sequence();
        self.end_first_agent_cycle();
        if space.is_none() && self.perform_tmux(crate::Action::NewTab, pane) {
            return Ok(None);
        }
        self.open_tab(pane, space, spawn, false)
    }

    /// A tab of pytty (also from a pane of tmux) at the end of `space`, or at its start
    /// with `at_start`, in the directory of `pane` when `spawn` has none. Without `space`
    /// it is the space of `pane`, and for a pinned pane the space on screen. The tab
    /// becomes the active tab of its space, and a space that does not show stays so.
    /// Without `space`, a `spawn` for another machine than that of `pane` opens in the space
    /// of that machine that the window showed last, or in a new one, and shows it.
    /// `None` when `pane` or `space` is gone.
    pub(super) fn open_tab(
        &mut self,
        pane: PaneId,
        space: Option<SpaceId>,
        spawn: &SpawnOptions,
        at_start: bool,
    ) -> Result<Option<OpenedTab>> {
        let named = space.is_some();
        let here = space.or_else(|| self.space_showing(pane));
        let Some((here, window)) = here.and_then(|s| Some((s, self.window_of_space(s)?))) else {
            return Ok(None);
        };
        let (machine, space) = self.place_for_tab(window, space, here, spawn)?;
        let Some(space) = space else {
            return self.new_space_on(machine, window, pane, spawn, None);
        };
        let Some((tab, pane)) = self.spawn_tab(machine, window, pane, spawn)? else {
            return Ok(None);
        };
        let opened = OpenedTab {
            space,
            tab: tab.id(),
            pane,
        };
        self.change_layout(window, |layout| {
            let space = layout.space_index(space).expect("the space of the window");
            let end = layout.spaces()[space].tabs().len();
            let tab_index = if at_start { 0 } else { end };
            let at = TabPlace {
                space,
                tab: tab_index,
            };
            layout.insert_tab(at, tab);
            // The caller asked for a tab at a pane, and got it on another machine.
            if !named && opened.space != here {
                layout.select_space(at.space);
            }
            true
        });
        Ok(Some(opened))
    }

    /// `new_space`: a new space after the other spaces of the window of `pane`, on screen.
    /// Its one tab is the tab that `new_tab` makes, in the directory of `pane` when `spawn`
    /// has none; from a pane of tmux it is a tab of pytty. `name` is the name of the user,
    /// and without it, or with an empty one, the name follows the directory. It clears an
    /// override of `toggle_sidebar` that hides the sidebar, so the new space shows in the
    /// sidebar; an override that shows it stays. `None` when
    /// the window cannot have a second space ([`Workspace::set_shows_spaces`], the hotkey
    /// window) or `pane` is gone.
    pub fn new_space(
        &mut self,
        pane: PaneId,
        spawn: &SpawnOptions,
        name: Option<String>,
    ) -> Result<Option<OpenedTab>> {
        let Some(window) = self.window_of(pane) else {
            return Ok(None);
        };
        if self.spaces_unavailable(window).is_some() {
            return Ok(None);
        }
        let Some(here) = self.space_showing(pane) else {
            return Ok(None);
        };
        let (machine, _) = self.place_for_tab(window, None, here, spawn)?;
        self.new_space_on(machine, window, pane, spawn, name)
    }

    /// [`Workspace::new_space`] on `machine`.
    pub(super) fn new_space_on(
        &mut self,
        machine: Option<String>,
        window: WindowId,
        pane: PaneId,
        spawn: &SpawnOptions,
        name: Option<String>,
    ) -> Result<Option<OpenedTab>> {
        let Some((tab, pane)) = self.spawn_tab(machine.clone(), window, pane, spawn)? else {
            return Ok(None);
        };
        let tab_id = tab.id();
        let name = user_name(name);
        // A sidebar that the user hid shows again: else the new space is in no list.
        if let Some(w) = self.window_mut(window)
            && w.sidebar == Some(false)
        {
            w.sidebar = None;
        }
        let mut space = None;
        self.change_layout(window, |layout| {
            let index = layout.add_space_on(machine, tab);
            let new = layout.space_mut(index).expect("the new space");
            new.name = name;
            space = Some(new.id());
            true
        });
        Ok(space.map(|space| OpenedTab {
            space,
            tab: tab_id,
            pane,
        }))
    }

    /// Set the name of a space; `None` follows the directory of its first tab again
    /// ([`Workspace::space_name`]).
    pub fn rename_space(&mut self, space: SpaceId, name: Option<String>) -> bool {
        let Some(window) = self.window_of_space(space) else {
            return false;
        };
        let name = user_name(name);
        self.change_layout(window, |layout| {
            let index = layout.space_index(space).expect("the space of the window");
            let space = layout.space_mut(index).expect("the space");
            let changed = space.name != name;
            space.name = name;
            changed
        })
    }

    /// Show `space` in its window (a click on its row). [`Workspace::activate_pane`] with
    /// [`Workspace::space_pane`] also brings the window to the front.
    pub fn select_space(&mut self, space: SpaceId) -> bool {
        self.end_first_agent_cycle();
        let Some(window) = self.window_of_space(space) else {
            return false;
        };
        self.change_layout(window, |layout| {
            let index = layout.space_index(space).expect("the space of the window");
            index != layout.active_space_index() && layout.select_space(index)
        })
    }

    /// Move `space` to position `index` (clamped to the end) among the spaces of its machine
    /// in its window (a drag of its row). The window shows the same space as before.
    pub fn move_space_to(&mut self, space: SpaceId, index: usize) -> bool {
        let Some(window) = self.window_of_space(space) else {
            return false;
        };
        self.change_layout(window, |layout| {
            let from = layout.space_index(space).expect("the space of the window");
            let machine = layout.spaces()[from].machine();
            let index = index.min(layout.spaces_of_machine(machine).len() - 1);
            layout.place_on_machine(from) != index && layout.place_space(from, index)
        })
    }

    /// Why `tab` cannot move to `space` (`None`: it can): the window of `space` cannot
    /// have spaces, `tab` is a tab of tmux or is in `space` already, `space` is on another
    /// machine, or one of the two is gone ([`Unavailable::NotNow`]). The tab can be in another window.
    pub fn move_tab_to_space_unavailable(&self, tab: TabId, space: SpaceId) -> Option<Unavailable> {
        let (Some(source), Some(target)) = (self.window_of_tab(tab), self.window_of_space(space))
        else {
            return Some(Unavailable::NotNow);
        };
        if let Some(reason) = self.spaces_unavailable(target) {
            return Some(reason);
        }
        if self.is_tmux_tab(tab) {
            return Some(Unavailable::TmuxTab);
        }
        let here = self.window(source).and_then(|w| {
            let at = w.layout.tab_index(tab)?;
            Some(&w.layout.spaces()[at.space])
        });
        let there = self.window(target).and_then(|w| {
            let at = w.layout.space_index(space)?;
            Some(&w.layout.spaces()[at])
        });
        let (Some(here), Some(there)) = (here, there) else {
            return Some(Unavailable::NotNow);
        };
        if here.id() == there.id() {
            Some(Unavailable::SameSpace)
        } else if here.machine() != there.machine() {
            Some(Unavailable::OtherMachine)
        } else {
            None
        }
    }

    /// Why `space` cannot move by `delta` places in the list of its window (`None`: it can):
    /// the window cannot have spaces or has one, the space is first (`delta` below 0) or
    /// last (above 0), or it is gone ([`Unavailable::NotNow`]). The actions `move_space:-1`
    /// and `move_space:1` give this reason for the space on screen.
    pub fn move_space_unavailable(&self, space: SpaceId, delta: isize) -> Option<Unavailable> {
        let Some(window) = self.window_of_space(space) else {
            return Some(Unavailable::NotNow);
        };
        if let Some(reason) = self.spaces_unavailable(window) {
            return Some(reason);
        }
        let layout = self.window(window).map(|w| &w.layout);
        let (index, count) = layout
            .and_then(|l| {
                let at = l.space_index(space)?;
                let count = l.spaces_of_machine(l.spaces()[at].machine()).len();
                Some((l.place_on_machine(at), count))
            })
            .unwrap_or_default();
        if count < 2 {
            Some(Unavailable::OneSpace)
        } else if delta < 0 && index == 0 {
            Some(Unavailable::FirstSpace)
        } else if delta > 0 && index + 1 == count {
            Some(Unavailable::LastSpace)
        } else {
            None
        }
    }

    /// Move `space` by `delta` places in the list of its window, at most to an end (Move
    /// Up and Move Down of a row). The window shows the same space as before. `false` when
    /// [`Workspace::move_space_unavailable`] gives a reason.
    pub fn move_space_by(&mut self, space: SpaceId, delta: isize) -> bool {
        if self.move_space_unavailable(space, delta).is_some() {
            return false;
        }
        let Some(window) = self.window_of_space(space) else {
            return false;
        };
        let layout = self.window(window).map(|w| &w.layout);
        let Some(index) = layout.and_then(|l| Some(l.place_on_machine(l.space_index(space)?)))
        else {
            return false;
        };
        self.move_space_to(space, index.saturating_add_signed(delta))
    }

    /// The window and space containing `tab`, or `None` if `tab` is not open.
    pub fn space_of_tab(&self, tab: TabId) -> Option<(WindowId, SpaceId)> {
        let window = self.window_of_tab(tab)?;
        let layout = &self.window(window)?.layout;
        let place = layout.tab_index(tab)?;
        Some((window, layout.spaces()[place.space].id()))
    }

    /// Whether `tab` can be reordered or moved to the slot of `target`.
    pub fn can_reorder_tab_to_tab(&self, tab: TabId, target: TabId) -> bool {
        if tab == target {
            return false;
        }
        let (Some(source_win), Some(target_win)) =
            (self.window_of_tab(tab), self.window_of_tab(target))
        else {
            return false;
        };
        let (Some(source_layout), Some(target_layout)) = (
            self.window(source_win).map(|w| &w.layout),
            self.window(target_win).map(|w| &w.layout),
        ) else {
            return false;
        };
        let (Some(from), Some(to)) = (
            source_layout.tab_index(tab),
            target_layout.tab_index(target),
        ) else {
            return false;
        };
        if source_win == target_win && from.space == to.space {
            return true;
        }
        let target_space = target_layout.spaces()[to.space].id();
        self.move_tab_to_space_unavailable(tab, target_space)
            .is_none()
    }

    /// Reorder or move `tab` to the slot of `target`. In the same space this keeps the
    /// active tab unchanged; moving across spaces or windows follows the space-move rules
    /// and inserts at `target`'s index.
    pub fn reorder_tab_to_tab(&mut self, tab: TabId, target: TabId) -> bool {
        if !self.can_reorder_tab_to_tab(tab, target) {
            return false;
        }
        let (Some(source_win), Some(target_win)) =
            (self.window_of_tab(tab), self.window_of_tab(target))
        else {
            return false;
        };
        let (Some(from), Some(to)) = (
            self.window(source_win)
                .and_then(|w| w.layout.tab_index(tab)),
            self.window(target_win)
                .and_then(|w| w.layout.tab_index(target)),
        ) else {
            return false;
        };
        if source_win == target_win && from.space == to.space {
            return self.change_layout(source_win, |layout| {
                layout.reorder_tab(from, to.tab).is_some()
            });
        }
        if source_win == target_win {
            return self.change_layout(source_win, |layout| {
                layout.move_tab_to_space_at(from, to.space, to.tab)
            });
        }
        self.transfer_tab(tab, source_win, Some((target_win, to)))
            .is_some()
    }

    /// Move `tab` to the end of `space` and make it the active tab there. The window of
    /// `space` shows the same space as before. The tab can come from another window (a
    /// drop on a row of the sidebar of this window). A space left without tabs closes, and
    /// so does a window. A tab of tmux does not move: it stays with the tabs of its
    /// client ([`Workspace::move_tab_to_space_unavailable`]).
    pub fn move_tab_to_space(&mut self, tab: TabId, space: SpaceId) -> bool {
        if self.move_tab_to_space_unavailable(tab, space).is_some() {
            return false;
        }
        let (Some(source), Some(target)) = (self.window_of_tab(tab), self.window_of_space(space))
        else {
            return false;
        };
        if source != target {
            let Some(layout) = self.window(target).map(|w| &w.layout) else {
                return false;
            };
            let Some(index) = layout.space_index(space) else {
                return false;
            };
            let end = layout.spaces()[index].tabs().len();
            let at = TabPlace {
                space: index,
                tab: end,
            };
            return self.transfer_tab(tab, source, Some((target, at))).is_some();
        }
        self.change_layout(target, |layout| {
            let from = layout.tab_index(tab).expect("the tab of the window");
            layout
                .space_index(space)
                .is_some_and(|space| layout.move_tab_to_space(from, space))
        })
    }

    /// All spaces of a window with their tabs, in the order of the spaces. The palette,
    /// the activity list and scripting read it: they name tabs that the window does not
    /// show. A frontend that shows only tabs reads [`Workspace::snapshot`].
    pub fn spaces(&self, window: WindowId) -> Option<WindowSpaces> {
        let w = self.window(window)?;
        let spaces = w.layout.spaces().iter().enumerate();
        Some(WindowSpaces {
            id: w.id,
            active_space: w.layout.active_space_index(),
            spaces: spaces
                .map(|(index, space)| SpaceSnapshot {
                    id: space.id(),
                    machine: space.machine().map(str::to_owned),
                    number: w.layout.place_on_machine(index) + 1,
                    name: self.name_of_space(space, w.layout.place_on_machine(index)),
                    custom_name: space.name.clone(),
                    icon: self.icon_of_space(space),
                    active_tab: space.active_index(),
                    tabs: self.tab_snapshots(w, index),
                })
                .collect(),
        })
    }
}

/// Space changes for tests, by the index of the space.
#[cfg(all(test, unix))]
impl Workspace {
    /// Move the tabs of the active space of `window` from index `from` on into a new space
    /// after the other spaces. The space on screen stays.
    pub(crate) fn split_off_space(&mut self, window: WindowId, from: usize) -> SpaceId {
        let mut id = None;
        self.change_layout(window, |layout| {
            let mut tabs = Vec::new();
            while let Some(tab) = layout.take_tab(from) {
                tabs.push(tab);
            }
            let space = crate::layout::Space::from_tabs(tabs, 0).expect("tabs to move");
            id = Some(space.id());
            layout.insert_space(usize::MAX, space);
            true
        });
        id.expect("the window is open")
    }

    fn space_id(&self, window: WindowId, index: usize) -> Option<SpaceId> {
        let layout = &self.window(window)?.layout;
        layout.spaces().get(index).map(crate::layout::Space::id)
    }

    pub(crate) fn show_space(&mut self, window: WindowId, index: usize) -> bool {
        self.space_id(window, index).is_some_and(|space| {
            self.select_space(space);
            true
        })
    }

    pub(crate) fn name_space(&mut self, window: WindowId, index: usize, name: &str) {
        let space = self.space_id(window, index).expect("the space");
        self.rename_space(space, Some(name.to_owned()));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::action::{Action, Direction};
    use crate::config::{AgentsSort, Config, NewTabSplit};
    use crate::layout::{LayoutNodeKind, PaneId, Rect};
    use crate::workspace::{AppUi, Broadcast, CloseRequest, PaneScope, WorkspaceEvent};

    fn config(undo_seconds: u32) -> Config {
        let mut config = Config::default();
        config.window.confirm_close = false;
        config.window.undo_close_seconds = undo_seconds;
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        config
    }

    /// A workspace of a frontend that shows spaces.
    fn workspace_from(config: Config) -> Workspace {
        let (mut ws, problems) = Workspace::new(config, Arc::new(|_| {}));
        assert!(problems.is_empty(), "{problems:?}");
        ws.set_shows_spaces(true);
        ws
    }

    fn workspace_with(undo_seconds: u32) -> Workspace {
        workspace_from(config(undo_seconds))
    }

    fn space_actions() -> Vec<Action> {
        let all = Action::all().into_iter();
        all.filter(|action| action.needs_spaces()).collect()
    }

    fn unavailable(ws: &Workspace, action: Action, pane: PaneId) -> Option<Unavailable> {
        ws.action_info(action, pane).unavailable
    }

    /// The number of space actions in the command palette, in the list of a shortcut
    /// editor, and in its search with no text and with the text "space".
    fn listed_space_actions(ws: &Workspace) -> [usize; 4] {
        let ids: Vec<String> = space_actions().into_iter().map(Action::id).collect();
        let palette = ws.palette_items("").into_iter();
        let palette = palette.filter(|item| {
            let id = item.id.strip_prefix("action:");
            id.is_some_and(|id| ids.iter().any(|space| space == id))
        });
        let count = |all: Vec<crate::ShortcutInfo>| {
            let all = all.into_iter();
            all.filter(|info| info.action.needs_spaces()).count()
        };
        [
            palette.count(),
            count(ws.shortcuts()),
            count(ws.search_shortcuts("")),
            count(ws.search_shortcuts("space")),
        ]
    }

    fn workspace() -> Workspace {
        workspace_with(10)
    }

    /// A window with two spaces: the tabs of `a` and `b` in the first (on screen, `b`
    /// selected) and the tab of `c` in the second.
    fn two_spaces(ws: &mut Workspace) -> (WindowId, [PaneId; 3]) {
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, a).unwrap());
        let b = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, b).unwrap());
        let c = ws.focused_pane(window).unwrap();
        ws.split_off_space(window, 2);
        ws.poll_events();
        (window, [a, b, c])
    }

    fn panes(tabs: &[TabSnapshot]) -> Vec<Vec<PaneId>> {
        let panes = |tab: &TabSnapshot| {
            let nodes = tab.nodes.iter();
            nodes
                .filter_map(|node| match node.kind {
                    LayoutNodeKind::Pane(pane) => Some(pane),
                    LayoutNodeKind::Split { .. } => None,
                })
                .collect()
        };
        tabs.iter().map(panes).collect()
    }

    /// The panes of each tab of each space of `window`.
    fn space_panes(ws: &Workspace, window: WindowId) -> Vec<Vec<Vec<PaneId>>> {
        let all = ws.spaces(window).unwrap();
        all.spaces.iter().map(|space| panes(&space.tabs)).collect()
    }

    fn active_space(ws: &Workspace, window: WindowId) -> usize {
        ws.spaces(window).unwrap().active_space
    }

    #[test]
    fn the_space_actions_need_a_frontend_that_shows_spaces() {
        let mut ws = workspace();
        ws.set_shows_spaces(false);
        assert!(!ws.shows_spaces());
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        ws.poll_events();
        let actions = space_actions();
        assert_eq!(actions.len(), 30);
        for action in actions {
            assert_eq!(
                unavailable(&ws, action, a),
                Some(Unavailable::NoSpaces),
                "{action}"
            );
            assert!(!ws.perform(action, a).unwrap(), "{action}");
        }
        assert_eq!(Unavailable::NoSpaces.to_string(), "Not available yet");
        // The lists for the user do not have the actions: the palette and the shortcut
        // editors.
        assert_eq!(listed_space_actions(&ws), [0, 0, 0, 0]);
        let spawn = SpawnOptions::default();
        assert_eq!(ws.new_space(a, &spawn, None).unwrap(), None);
        // No second space, no question for a name, and `close_space` closed nothing.
        assert_eq!(ws.spaces(window).unwrap().spaces.len(), 1);
        assert_eq!(ws.poll_events(), []);

        // The frontend shows spaces: the actions that need one space are available.
        ws.set_shows_spaces(true);
        // The search for "space" does not find Show Sidebar, Sort Agents by Priority and
        // Navigate Sidebar.
        assert_eq!(listed_space_actions(&ws), [28, 28, 28, 25]);
        assert_eq!(unavailable(&ws, Action::NewSpace, a), None);
        assert_eq!(unavailable(&ws, Action::RenameSpace, a), None);
        assert_eq!(unavailable(&ws, Action::CloseSpace, a), None);
        assert_eq!(
            unavailable(&ws, Action::NextSpace, a),
            Some(Unavailable::OneSpace)
        );
        assert_eq!(
            unavailable(&ws, Action::MoveSpace(1), a),
            Some(Unavailable::OneSpace)
        );
        assert_eq!(
            unavailable(&ws, Action::SelectSpace(2), a),
            Some(Unavailable::FewerSpaces(2))
        );
        assert_eq!(
            Unavailable::FewerSpaces(2).to_string(),
            "Needs 2 or more spaces"
        );
        assert!(!ws.perform(Action::NextSpace, a).unwrap());
        assert!(!ws.perform(Action::SelectSpace(2), a).unwrap());
    }

    #[test]
    fn the_hotkey_window_has_no_spaces() {
        let mut ws = workspace();
        let window = ws.open_hotkey_window().unwrap();
        let a = ws.focused_pane(window).unwrap();
        for action in space_actions() {
            assert_eq!(
                unavailable(&ws, action, a),
                Some(Unavailable::HotkeyWindow),
                "{action}"
            );
            assert!(!ws.perform(action, a).unwrap(), "{action}");
        }
        let spawn = SpawnOptions::default();
        assert_eq!(ws.new_space(a, &spawn, None).unwrap(), None);
        assert_eq!(ws.spaces(window).unwrap().spaces.len(), 1);
    }

    #[test]
    fn the_sidebar_shows_with_two_or_more_spaces() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(!ws.sidebar_shown(window));
        assert!(ws.perform(Action::NewSpace, a).unwrap());
        assert!(ws.sidebar_shown(window));
        let b = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::CloseSpace, b).unwrap());
        assert_eq!(ws.spaces(window).unwrap().spaces.len(), 1);
        assert!(!ws.sidebar_shown(window));

        // Not where the frontend does not show spaces, and not in the hotkey window.
        let window = ws.open_window(None).unwrap();
        let c = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewSpace, c).unwrap());
        ws.set_shows_spaces(false);
        assert!(!ws.sidebar_shown(window));
        ws.set_shows_spaces(true);
        let hotkey = ws.open_hotkey_window().unwrap();
        assert!(!ws.sidebar_shown(hotkey));
    }

    #[test]
    fn the_width_of_the_sidebar_is_of_the_window_and_stays_in_its_limits() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        assert_eq!(ws.sidebar_width(window), SIDEBAR_WIDTH);
        assert_eq!(SIDEBAR_WIDTH, 200);

        assert!(ws.set_sidebar_width(window, 320));
        assert_eq!(ws.sidebar_width(window), 320);
        assert!(!ws.set_sidebar_width(window, 320), "no change");
        assert!(ws.set_sidebar_width(window, 10));
        assert_eq!(ws.sidebar_width(window), SIDEBAR_WIDTH_MIN);
        assert!(ws.set_sidebar_width(window, 5000));
        assert_eq!(ws.sidebar_width(window), SIDEBAR_WIDTH_MAX);

        // Each window has its own width; a new window starts at the default.
        let other = ws.open_window(None).unwrap();
        assert_eq!(ws.sidebar_width(other), SIDEBAR_WIDTH);
        assert!(ws.set_sidebar_width(other, 250));
        assert_eq!(ws.sidebar_width(window), SIDEBAR_WIDTH_MAX);
    }

    #[test]
    fn sidebar_show_always_shows_single_space_sidebar_and_toggle_overrides() {
        let mut cfg = config(10);
        cfg.sidebar.show = SidebarShow::Always;
        let mut ws = workspace_from(cfg);
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.sidebar_shown(window));
        assert!(ws.action_info(Action::ToggleSidebar, a).checked);

        let hotkey = ws.open_hotkey_window().unwrap();
        assert!(!ws.sidebar_shown(hotkey));

        let other = ws.open_window(None).unwrap();
        assert!(ws.perform(Action::ToggleSidebar, a).unwrap());
        assert!(!ws.sidebar_shown(window));
        assert_eq!(ws.window(window).unwrap().sidebar, Some(false));
        assert!(ws.sidebar_shown(other));
        assert_eq!(ws.window(other).unwrap().sidebar, None);
    }

    #[test]
    fn a_change_of_sidebar_show_clears_window_overrides_and_emits_layout_changed() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        let other = ws.open_window(None).unwrap();
        assert!(ws.perform(Action::ToggleSidebar, a).unwrap());
        assert_eq!(ws.window(window).unwrap().sidebar, Some(true));
        ws.poll_events();

        // Reload that does not change sidebar.show keeps per-window overrides.
        let mut same = config(10);
        same.sidebar.agents_scope = crate::config::AgentsScope::Window;
        ws.apply_config(Ok(same));
        assert_eq!(ws.window(window).unwrap().sidebar, Some(true));
        assert!(ws.sidebar_shown(window));
        assert!(!ws.sidebar_shown(other));

        // Reload changing sidebar.show clears overrides and emits LayoutChanged.
        let mut always = config(10);
        always.sidebar.show = SidebarShow::Always;
        ws.apply_config(Ok(always));
        assert_eq!(ws.window(window).unwrap().sidebar, None);
        assert_eq!(ws.window(other).unwrap().sidebar, None);
        assert!(ws.sidebar_shown(window));
        assert!(ws.sidebar_shown(other));
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::LayoutChanged(window)));
        assert!(events.contains(&WorkspaceEvent::LayoutChanged(other)));
    }

    #[test]
    fn sidebar_width_follows_config_and_reload_clears_window_overrides() {
        let mut cfg = config(10);
        cfg.sidebar.width = 600;
        let mut ws = workspace_from(cfg);
        let window = ws.open_window(None).unwrap();
        let other = ws.open_window(None).unwrap();
        assert_eq!(ws.sidebar_width(window), 600);
        assert_eq!(ws.sidebar_width(other), 600);
        assert_eq!(ws.window(window).unwrap().sidebar_width, None);

        // Dragging clamps to 140..=960 and clears the override at the configured width.
        assert!(ws.set_sidebar_width(window, 5000));
        assert_eq!(ws.sidebar_width(window), SIDEBAR_WIDTH_MAX);
        assert_eq!(SIDEBAR_WIDTH_MAX, 960);
        assert!(ws.set_sidebar_width(window, 10));
        assert_eq!(ws.sidebar_width(window), SIDEBAR_WIDTH_MIN);
        assert!(ws.set_sidebar_width(window, 600));
        assert_eq!(ws.window(window).unwrap().sidebar_width, None);
        assert!(ws.set_sidebar_width(window, 720));
        ws.poll_events();

        // Reload that does not change sidebar.width keeps per-window overrides.
        let mut same = config(10);
        same.sidebar.width = 600;
        same.sidebar.agents_scope = crate::config::AgentsScope::Window;
        ws.apply_config(Ok(same));
        assert_eq!(ws.sidebar_width(window), 720);
        assert_eq!(ws.window(window).unwrap().sidebar_width, Some(720));

        // Reload changing sidebar.width clears overrides and emits LayoutChanged.
        let mut wider = config(10);
        wider.sidebar.width = 640;
        ws.apply_config(Ok(wider));
        assert_eq!(ws.window(window).unwrap().sidebar_width, None);
        assert_eq!(ws.sidebar_width(window), 640);
        assert_eq!(ws.sidebar_width(other), 640);
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::LayoutChanged(window)));
        assert!(events.contains(&WorkspaceEvent::LayoutChanged(other)));
    }

    #[test]
    fn the_divider_of_the_sidebar_is_of_the_window_and_stays_in_its_limits() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        assert_eq!(ws.sidebar_split(window), None, "no drag yet");

        assert!(ws.set_sidebar_split(window, Some(400)));
        assert_eq!(ws.sidebar_split(window), Some(400));
        assert!(!ws.set_sidebar_split(window, Some(400)), "no change");
        assert!(ws.set_sidebar_split(window, Some(1)));
        assert_eq!(ws.sidebar_split(window), Some(SIDEBAR_SPLIT_MIN));
        assert!(ws.set_sidebar_split(window, Some(5000)));
        assert_eq!(ws.sidebar_split(window), Some(SIDEBAR_SPLIT_MAX));
        assert_eq!((SIDEBAR_SPLIT_MIN, SIDEBAR_SPLIT_MAX), (100, 900));

        // Each window has its own divider; a new window has none.
        let other = ws.open_window(None).unwrap();
        assert_eq!(ws.sidebar_split(other), None);
        assert!(ws.set_sidebar_split(other, Some(300)));
        assert_eq!(ws.sidebar_split(window), Some(SIDEBAR_SPLIT_MAX));

        // None puts the divider back to its place with no drag.
        assert!(ws.set_sidebar_split(window, None));
        assert_eq!(ws.sidebar_split(window), None);
        assert!(!ws.set_sidebar_split(window, None), "no change");
        assert_eq!(ws.sidebar_split(other), Some(300));
    }

    #[test]
    fn toggle_sidebar_overrides_the_number_of_spaces() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        ws.poll_events();
        let before = ws.spaces_revision();
        let checked = |ws: &Workspace| ws.action_info(Action::ToggleSidebar, a).checked;
        assert_eq!(unavailable(&ws, Action::ToggleSidebar, a), None);
        assert!(!checked(&ws));

        // One space: the sidebar shows.
        assert!(ws.perform(Action::ToggleSidebar, a).unwrap());
        assert!(ws.sidebar_shown(window));
        assert!(checked(&ws));
        assert_eq!(ws.poll_events(), [WorkspaceEvent::LayoutChanged(window)]);
        assert_ne!(ws.spaces_revision(), before);

        // Hidden, and it stays hidden when a second space comes by a move of a tab.
        assert!(ws.perform(Action::NewTab, a).unwrap());
        assert!(ws.perform(Action::ToggleSidebar, a).unwrap());
        assert!(!ws.sidebar_shown(window));
        ws.split_off_space(window, 1);
        assert!(!ws.sidebar_shown(window));
        assert!(!checked(&ws));

        // The override is of the window: another window follows its spaces.
        let other = ws.open_window(None).unwrap();
        let b = ws.focused_pane(other).unwrap();
        assert!(ws.perform(Action::NewSpace, b).unwrap());
        assert!(ws.sidebar_shown(other));
        assert!(!ws.sidebar_shown(window));
    }

    /// New Space shows the sidebar that the user hid, else the new space is in no list
    /// that the user sees. The rule is in the core, so each source of New Space (the
    /// shortcut, a menu, the button, `pytty new-space`) does the same.
    #[test]
    fn new_space_clears_only_a_hidden_override_of_the_sidebar() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::ToggleSidebar, a).unwrap());
        assert!(ws.perform(Action::ToggleSidebar, a).unwrap());
        assert!(!ws.sidebar_shown(window), "hidden");
        let spawn = SpawnOptions::default();
        assert!(ws.new_space(a, &spawn, None).unwrap().is_some());
        assert!(ws.sidebar_shown(window), "two spaces and no override");
        assert_eq!(ws.window(window).unwrap().sidebar, None);

        // A shown override stays: the sidebar stays when the spaces close again.
        let other = ws.open_window(None).unwrap();
        let b = ws.focused_pane(other).unwrap();
        assert!(ws.perform(Action::ToggleSidebar, b).unwrap());
        assert!(ws.perform(Action::NewSpace, b).unwrap());
        assert_eq!(ws.window(other).unwrap().sidebar, Some(true));
        let c = ws.focused_pane(other).unwrap();
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        assert!(ws.sidebar_shown(other), "one space, shown by the override");
    }

    #[test]
    fn toggle_agents_sort_overrides_the_setting_in_its_window() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        ws.poll_events();
        let checked = |ws: &Workspace, pane| ws.action_info(Action::ToggleAgentsSort, pane).checked;
        assert_eq!(Action::ToggleAgentsSort.title(), "Sort Agents by Priority");
        assert_eq!(unavailable(&ws, Action::ToggleAgentsSort, a), None);
        assert_eq!(ws.agents_sort(window), AgentsSort::Spaces);
        assert!(!checked(&ws, a));

        let before = ws.agent_panes_revision();
        assert!(ws.perform(Action::ToggleAgentsSort, a).unwrap());
        assert_eq!(ws.agents_sort(window), AgentsSort::Priority);
        assert!(checked(&ws, a));
        assert_ne!(ws.agent_panes_revision(), before, "the list changes");

        // The override is of the window: another window follows the setting.
        let other = ws.open_window(None).unwrap();
        let b = ws.focused_pane(other).unwrap();
        assert_eq!(ws.agents_sort(other), AgentsSort::Spaces);
        assert!(!checked(&ws, b));

        assert!(ws.perform(Action::ToggleAgentsSort, a).unwrap());
        assert_eq!(ws.agents_sort(window), AgentsSort::Spaces);
        assert!(!checked(&ws, a));
        // Back at the value of the setting, the window has no override.
        assert_eq!(ws.window_mut(window).unwrap().agents_sort, None);

        // Not in the hotkey window, which has no sidebar.
        let hotkey = ws.open_hotkey_window().unwrap();
        let c = ws.focused_pane(hotkey).unwrap();
        assert_eq!(
            unavailable(&ws, Action::ToggleAgentsSort, c),
            Some(Unavailable::HotkeyWindow)
        );
        assert!(!ws.perform(Action::ToggleAgentsSort, c).unwrap());
    }

    /// The last change wins: a change of `[sidebar] agents_sort` clears the override of each
    /// window, and a reload that does not change it keeps the override.
    #[test]
    fn a_change_of_the_setting_clears_the_sort_of_each_window() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        let other = ws.open_window(None).unwrap();
        let b = ws.focused_pane(other).unwrap();
        assert!(ws.perform(Action::ToggleAgentsSort, a).unwrap());
        let with_sort = |sort| {
            let mut config = config(10);
            config.sidebar.agents_sort = sort;
            config
        };

        let mut scope = with_sort(AgentsSort::Spaces);
        scope.sidebar.agents_scope = crate::config::AgentsScope::Window;
        ws.apply_config(Ok(scope));
        assert_eq!(ws.agents_sort(window), AgentsSort::Priority, "no change");

        ws.apply_config(Ok(with_sort(AgentsSort::Priority)));
        assert!(ws.perform(Action::ToggleAgentsSort, b).unwrap());
        assert_eq!(ws.agents_sort(other), AgentsSort::Spaces);
        ws.apply_config(Ok(with_sort(AgentsSort::Spaces)));
        assert_eq!(ws.agents_sort(window), AgentsSort::Spaces);
        assert_eq!(ws.agents_sort(other), AgentsSort::Spaces);
        ws.apply_config(Ok(with_sort(AgentsSort::Priority)));
        assert_eq!(ws.agents_sort(window), AgentsSort::Priority);
        assert_eq!(ws.agents_sort(other), AgentsSort::Priority);
    }

    #[test]
    fn new_space_opens_a_space_with_the_tab_of_new_tab() {
        let mut config = config(10);
        config.window.new_tab_split = NewTabSplit::Right;
        let mut ws = workspace_from(config);
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewSpace, a).unwrap());
        let all = ws.spaces(window).unwrap();
        let [b, c] = panes(&all.spaces[1].tabs)[0][..] else {
            panic!("the two panes of `window.new_tab_split`");
        };
        assert_eq!(space_panes(&ws, window), [vec![vec![a]], vec![vec![b, c]]]);
        assert_eq!(all.active_space, 1, "the new space shows");
        assert_eq!(all.spaces[1].custom_name, None);
        assert_eq!(ws.focused_pane(window), Some(b));
        // It starts in the directory of the pane, as a new tab does.
        let directory = |ws: &Workspace, pane| ws.session(pane).unwrap().working_directory();
        assert_eq!(directory(&ws, b), directory(&ws, a));
        assert!(directory(&ws, a).is_some());

        // The function gives the ids, and it takes a name and a directory.
        let spawn = SpawnOptions {
            cwd: Some("/".into()),
            command: Some(vec!["/bin/sh".into(), "-c".into(), "read x".into()]),
            ..SpawnOptions::default()
        };
        let opened = ws.new_space(a, &spawn, Some("logs".into())).unwrap();
        let opened = opened.expect("a space");
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.active_space, 2);
        assert_eq!(all.spaces[2].id, opened.space);
        assert_eq!(all.spaces[2].name, "logs");
        assert_eq!(all.spaces[2].tabs[0].id, opened.tab);
        assert_eq!(panes(&all.spaces[2].tabs), [[opened.pane]]);
        assert_eq!(directory(&ws, opened.pane), Some("/".into()));
        assert_eq!(ws.space_showing(opened.pane), Some(opened.space));
        assert_eq!(ws.tab_showing(opened.pane), Some(opened.tab));
        assert_eq!(ws.window_of_space(opened.space), Some(window));
        assert_eq!(ws.space_pane(opened.space), Some(opened.pane));
    }

    /// `pytty new-space --name "$NAME"` with an empty variable.
    #[test]
    fn a_new_space_with_an_empty_name_follows_the_directory() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        let spawn = SpawnOptions::default();
        for name in ["", "  "] {
            let opened = ws.new_space(a, &spawn, Some(name.into())).unwrap();
            let opened = opened.expect("a space");
            let all = ws.spaces(window).unwrap();
            let space = all.spaces.iter().find(|s| s.id == opened.space).unwrap();
            assert_eq!(space.custom_name, None, "{name:?}");
            assert!(!space.name.trim().is_empty());
        }
    }

    #[test]
    fn a_new_tab_can_open_in_a_named_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let logs = ws.spaces(window).unwrap().spaces[1].id;
        let spawn = SpawnOptions::default();
        // In a space that does not show: the tab is active there, and the screen stays.
        let opened = ws.new_tab(b, Some(logs), &spawn).unwrap().expect("a tab");
        let all = ws.spaces(window).unwrap();
        assert_eq!(opened.space, logs);
        assert_eq!(all.spaces[1].tabs[1].id, opened.tab);
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c], vec![opened.pane]]]
        );
        assert_eq!(all.spaces[1].active_tab, 1);
        assert_eq!(all.active_space, 0);
        assert_eq!(ws.focused_pane(window), Some(b));
        // Without a space: the space of the pane.
        let opened = ws.new_tab(c, None, &spawn).unwrap().expect("a tab");
        assert_eq!(opened.space, logs);
        assert_eq!(ws.spaces(window).unwrap().spaces[1].tabs.len(), 3);
        assert_eq!(active_space(&ws, window), 0);
        // A space that is gone.
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        assert_eq!(ws.new_tab(b, Some(logs), &spawn).unwrap(), None);
    }

    #[test]
    fn the_space_actions_select_and_move_spaces() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::NextSpace, b).unwrap());
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(c));
        assert!(ws.perform(Action::NextSpace, c).unwrap());
        assert_eq!(active_space(&ws, window), 0, "the cycle wraps around");
        assert!(ws.perform(Action::PreviousSpace, b).unwrap());
        assert_eq!(active_space(&ws, window), 1);
        assert!(ws.perform(Action::SelectSpace(1), c).unwrap());
        assert_eq!(ws.focused_pane(window), Some(b));
        assert!(ws.action_info(Action::SelectSpace(1), b).checked);
        assert!(!ws.action_info(Action::SelectSpace(2), b).checked);
        assert_eq!(
            unavailable(&ws, Action::SelectSpace(3), b),
            Some(Unavailable::FewerSpaces(3))
        );

        // The space on screen moves, and stays on screen.
        assert!(ws.perform(Action::MoveSpace(1), b).unwrap());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![c]], vec![vec![a], vec![b]]]
        );
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(b));
        assert!(ws.perform(Action::MoveSpace(-1), b).unwrap());
        assert_eq!(active_space(&ws, window), 0);

        // A row of the list: a click shows the space, and a drag moves it.
        let logs = ws.spaces(window).unwrap().spaces[1].id;
        assert!(ws.select_space(logs));
        assert!(!ws.select_space(logs), "it shows already");
        assert_eq!(ws.focused_pane(window), Some(c));
        assert!(ws.move_space_to(logs, 0));
        assert!(!ws.move_space_to(logs, 0));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![c]], vec![vec![a], vec![b]]]
        );
        assert_eq!(active_space(&ws, window), 0);
    }

    /// Move Space Up and Move Space Down of the menu bar, and Move Up and Move Down of the
    /// context menu of a row, have one rule for the ends of the list.
    #[test]
    fn a_space_at_an_end_of_the_list_does_not_move_past_it() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let all = ws.spaces(window).unwrap();
        let (first, second) = (all.spaces[0].id, all.spaces[1].id);
        // The space on screen is the first one.
        assert_eq!(
            unavailable(&ws, Action::MoveSpace(-1), b),
            Some(Unavailable::FirstSpace)
        );
        assert_eq!(unavailable(&ws, Action::MoveSpace(1), b), None);
        assert!(!ws.perform(Action::MoveSpace(-1), b).unwrap());
        assert_eq!(Unavailable::FirstSpace.to_string(), "The space is first");
        assert_eq!(Unavailable::LastSpace.to_string(), "The space is last");

        assert_eq!(
            ws.move_space_unavailable(first, -1),
            Some(Unavailable::FirstSpace)
        );
        assert_eq!(ws.move_space_unavailable(first, 1), None);
        assert_eq!(
            ws.move_space_unavailable(second, 1),
            Some(Unavailable::LastSpace)
        );
        assert!(!ws.move_space_by(second, 1));
        // A space that does not show moves too, and the window keeps the space on screen.
        assert!(ws.move_space_by(second, -1));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![c]], vec![vec![a], vec![b]]]
        );
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(
            unavailable(&ws, Action::MoveSpace(1), b),
            Some(Unavailable::LastSpace)
        );

        // One space: the reason of one space.
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        assert_eq!(
            ws.move_space_unavailable(first, 1),
            Some(Unavailable::OneSpace)
        );
        assert_eq!(
            ws.move_space_unavailable(second, 1),
            Some(Unavailable::NotNow)
        );
    }

    #[test]
    fn rename_space_asks_the_frontend_for_a_name() {
        let mut ws = workspace();
        let (window, [_, b, c]) = two_spaces(&mut ws);
        let all = ws.spaces(window).unwrap();
        let (first, second) = (all.spaces[0].id, all.spaces[1].id);
        assert!(ws.perform(Action::RenameSpace, b).unwrap());
        let ui = |space| WorkspaceEvent::Ui {
            window,
            ui: AppUi::RenameSpace(space),
        };
        assert_eq!(ws.poll_events(), [ui(first)]);
        // The space of the pane, also when it does not show.
        assert!(ws.perform(Action::RenameSpace, c).unwrap());
        assert_eq!(ws.poll_events(), [ui(second)]);

        assert!(ws.rename_space(second, Some("logs".into())));
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::LayoutChanged(window))
        );
        assert!(!ws.rename_space(second, Some("logs".into())), "no change");
        let space = &ws.spaces(window).unwrap().spaces[1];
        assert_eq!(space.name, "logs");
        assert_eq!(space.custom_name.as_deref(), Some("logs"));
        // An empty name follows the directory again.
        assert!(ws.rename_space(second, Some("  ".into())));
        assert_eq!(ws.spaces(window).unwrap().spaces[1].custom_name, None);
        assert!(!ws.rename_space(second, None));
    }

    #[test]
    fn move_tab_to_space_moves_the_tab_and_keeps_the_screen() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert_eq!(
            unavailable(&ws, Action::MoveTabToSpace(1), b),
            Some(Unavailable::SameSpace)
        );
        assert_eq!(
            unavailable(&ws, Action::MoveTabToSpace(3), b),
            Some(Unavailable::FewerSpaces(3))
        );
        assert!(!ws.perform(Action::MoveTabToSpace(1), b).unwrap());
        assert!(!ws.perform(Action::MoveTabToSpace(3), b).unwrap());

        assert!(ws.perform(Action::MoveTabToSpace(2), b).unwrap());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a]], vec![vec![c], vec![b]]]
        );
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.active_space, 0, "the space on screen stays");
        assert_eq!(all.spaces[1].active_tab, 1, "active in its new space");
        assert_eq!(ws.focused_pane(window), Some(a));

        // The last tab moves out: its space closes, and the window shows the tab.
        assert!(ws.perform(Action::MoveTabToSpace(2), a).unwrap());
        assert_eq!(space_panes(&ws, window), [[[c], [b], [a]]]);
        assert_eq!(ws.focused_pane(window), Some(a));
        assert!(!ws.can_undo_close(), "no space closed for Undo Close");
    }

    /// A tab that the user drops on a space row of another window.
    #[test]
    fn a_tab_of_another_window_moves_into_a_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let other = ws.open_window(None).unwrap();
        let d = ws.focused_pane(other).unwrap();
        assert!(ws.perform(Action::NewTab, d).unwrap());
        let e = ws.focused_pane(other).unwrap();
        ws.poll_events();
        let second = ws.spaces(window).unwrap().spaces[1].id;
        let tab = ws.tab_showing(e).unwrap();
        assert_eq!(ws.move_tab_to_space_unavailable(tab, second), None);

        assert!(ws.move_tab_to_space(tab, second));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c], vec![e]]]
        );
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.active_space, 0, "the space on screen stays");
        assert_eq!(all.spaces[1].active_tab, 1, "active in its new space");
        assert_eq!(ws.focused_pane(window), Some(b));
        assert_eq!(ws.window_of(e), Some(window));
        assert_eq!(space_panes(&ws, other), [[[d]]]);
        assert_eq!(ws.focused_pane(other), Some(d));
        let events = ws.poll_events();
        for changed in [window, other] {
            assert!(
                events.contains(&WorkspaceEvent::LayoutChanged(changed)),
                "{events:?}"
            );
        }

        // The last tab of the other window: the window closes.
        let tab = ws.tab_showing(d).unwrap();
        assert!(ws.move_tab_to_space(tab, second));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c], vec![e], vec![d]]]
        );
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::WindowClosed(other))
        );
        assert!(!ws.windows().contains(&other));
    }

    #[test]
    fn reorder_tab_to_tab_reorders_same_space_and_moves_across_spaces_and_windows() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        // Add a third tab `m` in the first space (already active after `two_spaces`).
        assert_eq!(ws.spaces(window).unwrap().active_space, 0);
        let focus = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, focus).unwrap());
        let m = ws.focused_pane(window).unwrap();
        ws.poll_events();

        let (ta, tb, tm, tc) = (
            ws.tab_showing(a).unwrap(),
            ws.tab_showing(b).unwrap(),
            ws.tab_showing(m).unwrap(),
            ws.tab_showing(c).unwrap(),
        );
        assert!(!ws.can_reorder_tab_to_tab(ta, ta));
        assert!(!ws.reorder_tab_to_tab(ta, ta));
        assert!(ws.can_reorder_tab_to_tab(ta, tm));

        let spaces_before = ws.spaces_revision();
        let agents_before = ws.agent_panes_revision();
        // Move `a` down to `m`'s slot: [b, m, a], active tab stays `m`.
        assert!(ws.reorder_tab_to_tab(ta, tm));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![b], vec![m], vec![a]], vec![vec![c]]]
        );
        assert_eq!(ws.focused_pane(window), Some(m));
        ws.poll_events();
        assert_ne!(ws.spaces_revision(), spaces_before);
        assert_ne!(ws.agent_panes_revision(), agents_before);

        // Move `a` back up to `b`'s slot: [a, b, m], active tab stays `m`.
        assert!(ws.reorder_tab_to_tab(ta, tb));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b], vec![m]], vec![vec![c]]]
        );
        assert_eq!(ws.focused_pane(window), Some(m));

        // Move `b` across spaces into space 2 at `c`'s slot (index 0): [[a, m], [b, c]].
        assert!(ws.reorder_tab_to_tab(tb, tc));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![m]], vec![vec![b], vec![c]]]
        );

        // Cross-window: move tab from another window to `c`'s slot (index 1 in space 2).
        let other = ws.open_window(None).unwrap();
        let d = ws.focused_pane(other).unwrap();
        assert!(ws.perform(Action::NewTab, d).unwrap());
        let e = ws.focused_pane(other).unwrap();
        ws.poll_events();
        let te = ws.tab_showing(e).unwrap();
        assert_eq!(
            ws.space_of_tab(te),
            Some((other, ws.spaces(other).unwrap().spaces[0].id))
        );
        assert!(ws.reorder_tab_to_tab(te, tc));
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![m]], vec![vec![b], vec![e], vec![c]]]
        );
        assert_eq!(space_panes(&ws, other), [[[d]]]);
    }

    /// The reasons that a drop of a tab on a space row and the tab context menu read.
    #[test]
    fn a_tab_cannot_move_to_its_own_space_or_to_the_hotkey_window() {
        let mut ws = workspace();
        let (window, [_, b, _]) = two_spaces(&mut ws);
        let all = ws.spaces(window).unwrap();
        let (first, second) = (all.spaces[0].id, all.spaces[1].id);
        let tab = ws.tab_showing(b).unwrap();
        assert_eq!(
            ws.move_tab_to_space_unavailable(tab, first),
            Some(Unavailable::SameSpace)
        );
        assert!(!ws.move_tab_to_space(tab, first));
        assert_eq!(ws.move_tab_to_space_unavailable(tab, second), None);

        let hotkey = ws.open_hotkey_window().unwrap();
        let hotkey_space = ws.spaces(hotkey).unwrap().spaces[0].id;
        assert_eq!(
            ws.move_tab_to_space_unavailable(tab, hotkey_space),
            Some(Unavailable::HotkeyWindow)
        );
        assert!(!ws.move_tab_to_space(tab, hotkey_space));
        // A tab of the hotkey window can go into a space of another window, as it can go
        // into the tabs of another window.
        let quick = ws.focused_pane(hotkey).unwrap();
        assert!(ws.perform(Action::NewTab, quick).unwrap());
        let quick_tab = ws.tab_showing(ws.focused_pane(hotkey).unwrap()).unwrap();
        assert_eq!(ws.move_tab_to_space_unavailable(quick_tab, second), None);

        ws.set_shows_spaces(false);
        assert_eq!(
            ws.move_tab_to_space_unavailable(tab, second),
            Some(Unavailable::NoSpaces)
        );
        assert!(!ws.move_tab_to_space(tab, second));
        ws.set_shows_spaces(true);

        // A tab or a space that is gone.
        assert!(ws.perform(Action::CloseSpace, b).unwrap());
        assert_eq!(
            ws.move_tab_to_space_unavailable(tab, second),
            Some(Unavailable::NotNow)
        );
        let tab = ws.spaces(window).unwrap().spaces[0].tabs[0].id;
        assert_eq!(
            ws.move_tab_to_space_unavailable(tab, first),
            Some(Unavailable::NotNow)
        );
    }

    #[test]
    fn a_tab_that_moves_to_another_window_closes_its_empty_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let other = ws.open_window(None).unwrap();
        let tab = ws.spaces(window).unwrap().spaces[1].tabs[0].id;
        assert_eq!(ws.move_tab_to(tab, Some(other), 1), Some(other));
        assert_eq!(space_panes(&ws, window), [[[a], [b]]]);
        assert_eq!(ws.window_of(c), Some(other));
    }

    #[test]
    fn close_space_closes_its_tabs_and_undo_close_brings_them_back() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        ws.name_space(window, 0, "pytty");
        let id = ws.spaces(window).unwrap().spaces[0].id;
        assert!(ws.perform(Action::CloseSpace, b).unwrap());
        assert_eq!(space_panes(&ws, window), [[[c]]]);
        assert_eq!(ws.focused_pane(window), Some(c));
        assert!(ws.session(a).is_none() && ws.session(b).is_none());

        assert!(ws.undo_close());
        let all = ws.spaces(window).unwrap();
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(all.spaces[0].id, id);
        assert_eq!(all.spaces[0].custom_name.as_deref(), Some("pytty"));
        assert_eq!(all.spaces[0].active_tab, 1);
        assert_eq!(all.active_space, 0, "the space that came back shows");
        assert_eq!(ws.focused_pane(window), Some(b));
        assert!(ws.session(a).is_some());

        // A space that does not show closes: the screen stays.
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        assert_eq!(space_panes(&ws, window), [[[a], [b]]]);
        assert_eq!(ws.focused_pane(window), Some(b));
        // The last space closes its window. Undo Close opens the window, then the space.
        assert!(ws.perform(Action::CloseSpace, b).unwrap());
        assert!(ws.windows().is_empty());
        assert!(ws.undo_close());
        let window = ws.windows()[0];
        assert_eq!(space_panes(&ws, window), [[[a], [b]]]);
        assert!(ws.undo_close());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(active_space(&ws, window), 1);
    }

    #[test]
    fn close_space_without_undo_ends_its_programs() {
        let mut ws = workspace_with(0);
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        assert_eq!(space_panes(&ws, window), [[[a], [b]]]);
        assert!(ws.session(c).is_none());
        assert!(!ws.can_undo_close());
        assert!(ws.perform(Action::CloseSpace, a).unwrap());
        assert!(ws.windows().is_empty());
    }

    #[test]
    fn a_closed_space_or_tab_keeps_the_name_of_its_space_in_a_new_window() {
        let mut ws = workspace();
        let (window, [_, _, c]) = two_spaces(&mut ws);
        ws.name_space(window, 1, "logs");
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        ws.close_window(window);
        assert!(ws.undo_close());
        let window = ws.windows()[0];
        let all = ws.spaces(window).unwrap();
        assert_eq!(panes(&all.spaces[0].tabs), [[c]]);
        assert_eq!(all.spaces.len(), 1);
        assert_eq!(all.spaces[0].custom_name.as_deref(), Some("logs"));

        // The last tab of a space, and then its window.
        assert!(ws.perform(Action::NewSpace, c).unwrap());
        let d = ws.focused_pane(window).unwrap();
        ws.name_space(window, 1, "build");
        assert!(ws.perform(Action::CloseTab, d).unwrap());
        ws.close_window(window);
        assert!(ws.undo_close());
        let all = ws.spaces(ws.windows()[0]).unwrap();
        assert_eq!(panes(&all.spaces[0].tabs), [[d]]);
        assert_eq!(all.spaces[0].custom_name.as_deref(), Some("build"));
    }

    #[test]
    fn the_panes_of_a_space_leave_out_the_pinned_pane() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let spaces = ws.spaces(window).unwrap().spaces;
        assert_eq!(ws.panes_of_space(spaces[0].id), [a, b]);
        assert_eq!(ws.panes_of_space(spaces[1].id), [c]);
        assert!(ws.perform(Action::PinPane, a).unwrap());
        // The pinned pane shows in each tab, but it is in no tab.
        assert_eq!(ws.panes_of_space(spaces[0].id), [b]);
        assert_eq!(ws.panes_of_space(spaces[1].id), [c]);
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        assert!(ws.panes_of_space(spaces[1].id).is_empty());
    }

    #[test]
    fn a_pinned_pane_stays_when_a_space_closes() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::PinPane, a).unwrap());
        // Each tab shows the pinned pane, which is in no space.
        assert_eq!(space_panes(&ws, window), [[[b, a]], [[c, a]]]);
        let spaces = ws.spaces(window).unwrap().spaces;
        assert!(ws.busy_panes(PaneScope::Space(spaces[0].id)).is_empty());
        // From the pinned pane: the space on screen.
        assert!(ws.perform(Action::CloseSpace, a).unwrap());
        assert_eq!(space_panes(&ws, window), [[[c, a]]]);
        assert!(ws.session(a).is_some());
        assert_eq!(ws.snapshot(window).unwrap().pinned, [a]);
        assert!(ws.undo_close());
        assert_eq!(space_panes(&ws, window), [[[b, a]], [[c, a]]]);

        // A space that is not on screen closes (from its row in a list of spaces): the
        // keyboard focus stays in the pinned pane.
        ws.activate_pane(a);
        assert_eq!(ws.focused_pane(window), Some(a));
        let hidden = ws.space_pane(spaces[1].id).unwrap();
        assert!(ws.perform(Action::CloseSpace, hidden).unwrap());
        assert_eq!(space_panes(&ws, window), [[[b, a]]]);
        assert_eq!(ws.focused_pane(window), Some(a));
    }

    #[test]
    fn close_space_asks_when_programs_would_end() {
        // The shell says a command runs (OSC 133 C) and never that it finished.
        let mut config = config(10);
        config.window.confirm_close = true;
        let busy = "printf '\\033]133;C\\007'; read x";
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), busy.into()];
        let (wake, woken) = mpsc::channel();
        let (mut ws, _) = Workspace::new(
            config,
            Arc::new(move |_| {
                let _ = wake.send(());
            }),
        );
        ws.set_shows_spaces(true);
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let deadline = Instant::now() + Duration::from_secs(10);
        while ws.busy_panes(PaneScope::All) != [a, b, c] {
            assert!(Instant::now() < deadline, "the panes are not busy");
            let _ = woken.recv_timeout(Duration::from_millis(50));
            ws.poll_events();
        }
        let all = ws.spaces(window).unwrap();
        assert_eq!(ws.busy_panes(PaneScope::Space(all.spaces[0].id)), [a, b]);
        assert_eq!(ws.busy_panes(PaneScope::Space(all.spaces[1].id)), [c]);

        let asked = |ws: &mut Workspace| {
            ws.poll_events().into_iter().find_map(|event| match event {
                WorkspaceEvent::Ui {
                    ui: AppUi::ConfirmClose(id),
                    ..
                } => Some(id),
                _ => None,
            })
        };
        assert!(ws.perform(Action::CloseSpace, a).unwrap());
        let id = asked(&mut ws).expect("a question");
        let request = CloseRequest {
            action: Action::CloseSpace,
            pane: a,
            busy: vec![a, b],
        };
        assert_eq!(ws.close_request(id), Some(&request));
        let prompt = ws.close_prompt(id).unwrap();
        assert_eq!(prompt.confirm, "Close Space");
        assert!(
            prompt.body.ends_with("Closing this space will end them."),
            "{}",
            prompt.body
        );
        assert!(ws.confirm_close(id, false));
        assert_eq!(ws.spaces(window).unwrap().spaces.len(), 2, "kept");
        assert!(ws.perform(Action::CloseSpace, a).unwrap());
        let id = asked(&mut ws).expect("a question");
        assert!(ws.confirm_close(id, true));
        assert_eq!(space_panes(&ws, window), [[[c]]]);

        // The last space: the question is that of the window.
        assert!(ws.perform(Action::CloseSpace, c).unwrap());
        let id = asked(&mut ws).expect("a question");
        assert_eq!(ws.close_request(id).unwrap().action, Action::CloseWindow);
    }

    #[test]
    fn a_new_window_has_one_space() {
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, a).unwrap());
        let all = ws.spaces(window).unwrap();
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(all.id, window);
        assert_eq!(all.active_space, 0);
        assert_eq!(all.spaces.len(), 1);
        assert_eq!(all.spaces[0].custom_name, None);
        assert_eq!(all.spaces[0].tabs, snapshot.tabs);
        assert_eq!(all.spaces[0].active_tab, snapshot.active_tab);
    }

    #[test]
    fn the_snapshot_has_the_tabs_of_the_space_on_screen() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(panes(&snapshot.tabs), [[a], [b]]);
        assert_eq!(snapshot.active_tab, 1);
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.active_space, 0);
        assert_eq!(all.spaces[0].tabs, snapshot.tabs);
        assert_eq!(all.spaces[0].active_tab, 1);
        assert_eq!(panes(&all.spaces[1].tabs), [[c]]);
        assert_ne!(all.spaces[0].id, all.spaces[1].id);

        assert!(ws.show_space(window, 1));
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(panes(&snapshot.tabs), [[c]]);
        assert_eq!(snapshot.active_tab, 0);
        assert_eq!(ws.focused_pane(window), Some(c));
    }

    #[test]
    fn a_pane_of_a_space_that_does_not_show_is_not_in_view() {
        let mut ws = workspace();
        let (window, [_, b, c]) = two_spaces(&mut ws);
        assert!(ws.pane_in_view(b));
        assert!(
            !ws.pane_in_view(c),
            "the active tab of a space that does not show"
        );
        let id = ws.register_notification(c).unwrap();
        ws.poll_events();

        // To focus the pane shows its space: the pane comes into view.
        assert!(ws.focus_pane(c));
        assert_eq!(active_space(&ws, window), 1);
        assert!(ws.pane_in_view(c));
        assert!(!ws.pane_in_view(b));
        let events = ws.poll_events();
        assert!(events.contains(&WorkspaceEvent::WithdrawNotifications(vec![id])));
    }

    #[test]
    fn a_tab_of_another_space_is_found_by_its_id_and_by_its_pane() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        let tab = ws.spaces(window).unwrap().spaces[1].tabs[0].id;
        assert!(ws.set_tab_title(tab, Some("logs".to_owned())));
        assert_eq!(ws.spaces(window).unwrap().spaces[1].tabs[0].title, "logs");
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        assert_eq!(
            ws.layout_rects(tab, area, 0.0, 24.0).unwrap().panes.len(),
            1
        );

        // An action on a pane of that space changes its tab, not the tab on screen.
        assert!(ws.perform(Action::Split(Direction::Right), c).unwrap());
        let all = space_panes(&ws, window);
        let d = all[1][0][1];
        assert_eq!(all, [vec![vec![a], vec![b]], vec![vec![c, d]]]);
        assert!(ws.perform(Action::ToggleZoom, c).unwrap());
        assert!(ws.spaces(window).unwrap().spaces[1].tabs[0].zoomed);
        assert!(!ws.snapshot(window).unwrap().tabs[1].zoomed);
        assert_eq!(active_space(&ws, window), 0);
        assert_eq!(ws.focused_pane(window), Some(b));

        // To select the tab shows its space.
        assert!(ws.select_tab(window, tab));
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(c));
    }

    #[test]
    fn a_new_tab_opens_in_the_space_of_its_pane() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        // From a pane of a space that does not show (a script): the space stays hidden.
        assert!(ws.perform(Action::NewTab, c).unwrap());
        let all = ws.spaces(window).unwrap();
        let d = panes(&all.spaces[1].tabs)[1][0];
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c], vec![d]]]
        );
        assert_eq!(
            all.spaces[1].active_tab, 1,
            "the new tab is the active tab of its space"
        );
        assert_eq!(all.active_space, 0);
        assert_eq!(ws.focused_pane(window), Some(b));

        assert!(ws.perform(Action::NewTabAtStart, b).unwrap());
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.spaces[0].tabs.len(), 3);
        assert_eq!(all.spaces[0].active_tab, 0);
        assert_eq!(all.spaces[1].tabs.len(), 2);
    }

    #[test]
    fn the_last_tab_of_a_space_closes_the_space() {
        let mut ws = workspace_with(0);
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::CloseTab, c).unwrap());
        assert_eq!(space_panes(&ws, window), [[[a], [b]]]);
        assert!(ws.session(c).is_none());
        assert_eq!(ws.focused_pane(window), Some(b));
        // The last tab of the last space closes the window.
        assert!(ws.perform(Action::CloseTab, a).unwrap());
        assert!(ws.perform(Action::CloseTab, b).unwrap());
        assert!(ws.windows().is_empty());
    }

    #[test]
    fn undo_close_puts_a_tab_back_into_its_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        ws.name_space(window, 1, "logs");
        let id = ws.spaces(window).unwrap().spaces[1].id;

        // The space closed with its last tab: it comes back with its id and its name.
        assert!(ws.perform(Action::CloseTab, c).unwrap());
        assert_eq!(ws.spaces(window).unwrap().spaces.len(), 1);
        assert!(ws.undo_close());
        let all = ws.spaces(window).unwrap();
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(all.spaces[1].id, id);
        assert_eq!(all.spaces[1].custom_name.as_deref(), Some("logs"));
        assert_eq!(all.active_space, 1, "the tab that came back shows");
        assert_eq!(ws.focused_pane(window), Some(c));

        // A tab of a space that stayed open goes back to its index in that space.
        assert!(ws.perform(Action::CloseTab, a).unwrap());
        assert_eq!(space_panes(&ws, window), [vec![vec![b]], vec![vec![c]]]);
        assert!(ws.undo_close());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(active_space(&ws, window), 0);
        assert_eq!(ws.focused_pane(window), Some(a));
    }

    #[test]
    fn undo_close_puts_a_pane_back_into_its_tab_in_another_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::Split(Direction::Right), c).unwrap());
        let d = space_panes(&ws, window)[1][0][1];
        assert!(ws.perform(Action::ClosePane, d).unwrap());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c]]]
        );
        assert_eq!(active_space(&ws, window), 0);

        assert!(ws.undo_close());
        assert_eq!(
            space_panes(&ws, window),
            [vec![vec![a], vec![b]], vec![vec![c, d]]]
        );
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(d));
    }

    #[test]
    fn the_window_group_of_broadcast_has_the_panes_of_all_spaces() {
        let mut ws = workspace();
        let (window, [a, _, c]) = two_spaces(&mut ws);
        assert!(ws.perform(Action::BroadcastWindow, a).unwrap());
        assert!(ws.is_broadcasting(c));
        assert_eq!(ws.broadcast_peers(a).len(), 2);
        assert_eq!(ws.broadcast_peers(c).len(), 2);

        // A group of tabs keeps a tab of a space that does not show.
        let tab = ws.spaces(window).unwrap().spaces[1].tabs[0].id;
        assert!(ws.set_broadcast(window, Some(Broadcast::tab(tab))));
        assert!(ws.perform(Action::NewTab, a).unwrap());
        assert_eq!(ws.broadcast(window), Some(&Broadcast::tab(tab)));
        assert!(ws.is_broadcasting(c));
        assert!(!ws.is_broadcasting(a));
    }

    /// The stand-in for `tmux -CC` of `tests/tmux.rs`, with what these tests need: one
    /// window `@1`, and one more window for each `new-window`. The key `1` in the pane `%1`
    /// makes `@2` the current window of the session, and the key `2` makes `%1` the active
    /// pane of `@1`, as another client of the session can do. `detach-client` ends control
    /// mode and prints `detached`.
    const FAKE_TMUX: &str = r#"
stty raw -echo
printf '\033P1000p%%begin 1 1 0\n%%end 1 1 0\n'
n=1
reply() { printf '%%begin 1 %d 1\n' "$n"; if [ -n "$1" ]; then printf '%s\n' "$1"; fi; printf '%%end 1 %d 1\n' "$n"; }
while IFS= read -r line; do
  n=$((n+1))
  case "$line" in
    "display-message -p '#{version}'") reply 3.4 ;;
    list-windows*) reply '@1 1 b25d,40x10,0,0,1 b25d,40x10,0,0,1 0 first' ;;
    "display-message -p -t @"*) w=${line#*-t @}; w=${w%% *}; reply "@$w 0 b25d,40x10,0,0,$w b25d,40x10,0,0,$w 0 win$w" ;;
    "display-message -p -t %"*) reply '%0 6 1 0 0 9 0 0 1 0 0 0 0 0' ;;
    capture-pane*) reply 'hello' ;;
    new-window) reply ''; printf '%%window-add @2\n' ;;
    "kill-window -t @"*) reply ''; printf '%%window-close @%s\n' "${line#*-t @}" ;;
    detach-client) reply ''; printf '%%exit\n\033\\'; stty sane; echo detached; read x ;;
    "send-keys -H -t %1 31") reply ''; printf '%%session-window-changed $0 @2\n' ;;
    "send-keys -H -t %1 32") reply ''; printf '%%window-pane-changed @1 %%1\n' ;;
    *) reply '' ;;
  esac
done
"#;

    /// A window with the two tabs of a tmux client in its first space, and a tab of pytty
    /// (the gateway pane) in its second space, which is on screen.
    struct TmuxInAHiddenSpace {
        ws: Workspace,
        woken: mpsc::Receiver<()>,
        window: WindowId,
        tmux_pane: PaneId,
        gateway: PaneId,
    }

    impl TmuxInAHiddenSpace {
        fn new() -> Self {
            let mut config = Config::default();
            config.window.confirm_close = false;
            config.terminal.command = vec!["/bin/sh".into(), "-c".into(), FAKE_TMUX.into()];
            let (wake, woken) = mpsc::channel();
            let (mut ws, _) = Workspace::new(
                config,
                Arc::new(move |_| {
                    let _ = wake.send(());
                }),
            );
            ws.set_shows_spaces(true);
            let gateway_window = ws.open_window(None).unwrap();
            let gateway = ws.focused_pane(gateway_window).unwrap();
            let window = WindowId::from_raw(0);
            let mut tmux = Self {
                ws,
                woken,
                window,
                tmux_pane: gateway,
                gateway,
            };
            tmux.wait("the tmux window", &|ws| ws.windows().len() == 2);
            let ws = &mut tmux.ws;
            let window = ws.windows()[1];
            let tmux_pane = ws.focused_pane(window).unwrap();

            // The window of tmux gets a second space with a tab of pytty, and shows it.
            let local = ws.snapshot(gateway_window).unwrap().tabs[0].id;
            assert_eq!(ws.move_tab_to(local, Some(window), 1), Some(window));
            ws.split_off_space(window, 1);
            assert!(ws.show_space(window, 1));
            assert_eq!(space_panes(ws, window), [[[tmux_pane]], [[gateway]]]);

            assert!(ws.perform(Action::NewTab, tmux_pane).unwrap());
            (tmux.window, tmux.tmux_pane) = (window, tmux_pane);
            tmux.wait("the second tmux window", &|ws| {
                ws.spaces(window).unwrap().spaces[0].tabs.len() == 2
            });
            tmux
        }

        fn wait(&mut self, what: &str, done: &dyn Fn(&Workspace) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                self.ws.poll_events();
                if done(&self.ws) {
                    return;
                }
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                let _ = self.woken.recv_timeout(Duration::from_millis(50));
            }
        }

        fn gateway_text(&self) -> String {
            let session = self.ws.session(self.gateway).expect("the gateway pane");
            session.accessibility_text().text
        }

        /// Type `key` in the first tmux pane, and wait until the first space has the
        /// active tab `active_tab`.
        fn key(&mut self, key: &str, active_tab: usize) {
            self.ws
                .session(self.tmux_pane)
                .unwrap()
                .write(key.as_bytes());
            let window = self.window;
            self.wait(
                &format!("the tab {active_tab} after the key {key}"),
                &|ws| ws.spaces(window).unwrap().spaces[0].active_tab == active_tab,
            );
        }
    }

    /// tmux zooms one pane only.
    #[test]
    fn zoom_pane_group_is_not_for_a_tmux_tab() {
        let mut tmux = TmuxInAHiddenSpace::new();
        let pane = tmux.tmux_pane;
        assert_eq!(
            unavailable(&tmux.ws, Action::ZoomPaneGroup, pane),
            Some(Unavailable::TmuxTab)
        );
        assert!(!tmux.ws.perform(Action::ZoomPaneGroup, pane).unwrap());
    }

    /// As `close_window`: the session of tmux and its programs continue.
    #[test]
    fn close_space_detaches_a_tmux_client_that_has_all_its_tabs_there() {
        let mut tmux = TmuxInAHiddenSpace::new();
        let (window, tmux_pane, gateway) = (tmux.window, tmux.tmux_pane, tmux.gateway);
        assert_eq!(
            unavailable(&tmux.ws, Action::MoveTabToSpace(2), tmux_pane),
            Some(Unavailable::TmuxTab)
        );
        assert!(
            !tmux
                .ws
                .perform(Action::MoveTabToSpace(2), tmux_pane)
                .unwrap()
        );
        // A tab of tmux has the same reason in its own space: one function gives both.
        assert_eq!(
            unavailable(&tmux.ws, Action::MoveTabToSpace(1), tmux_pane),
            Some(Unavailable::TmuxTab)
        );
        let tab = tmux.ws.tab_showing(tmux_pane).unwrap();
        let second = tmux.ws.spaces(window).unwrap().spaces[1].id;
        assert_eq!(
            tmux.ws.move_tab_to_space_unavailable(tab, second),
            Some(Unavailable::TmuxTab)
        );
        assert!(!tmux.ws.move_tab_to_space(tab, second));

        assert!(tmux.ws.perform(Action::CloseSpace, tmux_pane).unwrap());
        // The client detaches. Its tabs close when tmux says so, and the space closes with
        // its last tab.
        assert_eq!(tmux.ws.spaces(window).unwrap().spaces.len(), 2);
        tmux.wait("the client to detach", &|ws| {
            ws.spaces(window).unwrap().spaces.len() == 1
        });
        assert_eq!(space_panes(&tmux.ws, window), [[[gateway]]]);
        assert!(!tmux.ws.can_undo_close(), "tmux has no Undo Close");
        tmux.wait("the end of control mode", &|ws| {
            let text = ws.session(gateway).unwrap().accessibility_text().text;
            text.contains("detached")
        });
    }

    /// As `close_tab` for each tab: the client keeps its tabs of the other space.
    #[test]
    fn close_space_closes_the_tmux_tabs_of_a_client_with_tabs_in_another_space() {
        let mut tmux = TmuxInAHiddenSpace::new();
        let (window, tmux_pane, gateway) = (tmux.window, tmux.tmux_pane, tmux.gateway);
        // The second tab of tmux goes to the space of the gateway. No action of the user
        // moves a tab of tmux, but a restore or a later rule can.
        let second = TabPlace { space: 0, tab: 1 };
        assert!(
            tmux.ws
                .change_layout(window, |l| l.move_tab_to_space(second, 1))
        );
        let other = tmux.ws.spaces(window).unwrap().spaces[1].tabs[1].clone();

        assert!(tmux.ws.perform(Action::CloseSpace, tmux_pane).unwrap());
        tmux.wait("tmux to close its window", &|ws| {
            ws.spaces(window).unwrap().spaces.len() == 1
        });
        assert_eq!(
            space_panes(&tmux.ws, window),
            [[[gateway], [other.focused]]]
        );
        assert!(tmux.ws.is_tmux_tab(other.id), "the client is attached");
        assert!(!tmux.gateway_text().contains("detached"));
    }

    #[test]
    fn new_space_from_a_tmux_pane_makes_a_tab_of_pytty() {
        let TmuxInAHiddenSpace {
            mut ws,
            window,
            tmux_pane,
            ..
        } = TmuxInAHiddenSpace::new();
        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), "read x".into()]),
            ..SpawnOptions::default()
        };
        let opened = ws.new_space(tmux_pane, &spawn, None).unwrap();
        let opened = opened.expect("a space");
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.spaces.len(), 3);
        assert_eq!(all.active_space, 2);
        assert_eq!(all.spaces[2].id, opened.space);
        assert!(!ws.is_tmux_tab(opened.tab));
        assert_eq!(all.spaces[0].tabs.len(), 2, "tmux got no new window");
    }

    /// `pytty new-tab --space` from a pane of tmux: the caller named a space of pytty, so
    /// the answer has the tab. tmux makes the tab only when no space is given.
    #[test]
    fn a_new_tab_in_a_given_space_from_a_tmux_pane_is_a_tab_of_pytty() {
        let TmuxInAHiddenSpace {
            mut ws,
            window,
            tmux_pane,
            ..
        } = TmuxInAHiddenSpace::new();
        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), "read x".into()]),
            ..SpawnOptions::default()
        };
        let own = ws.space_showing(tmux_pane).unwrap();
        let opened = ws.new_tab(tmux_pane, Some(own), &spawn).unwrap();
        let opened = opened.expect("a tab of pytty");
        assert_eq!(opened.space, own);
        assert!(!ws.is_tmux_tab(opened.tab));
        let tabs = ws.spaces(window).unwrap().spaces[0].tabs.clone();
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[2].id, opened.tab);

        assert_eq!(ws.new_tab(tmux_pane, None, &spawn).unwrap(), None);
    }

    #[test]
    fn a_new_tmux_window_opens_in_the_space_of_the_other_tabs_of_its_client() {
        let TmuxInAHiddenSpace {
            ws,
            window,
            gateway,
            ..
        } = TmuxInAHiddenSpace::new();
        let all = ws.spaces(window).unwrap();
        assert_eq!(all.spaces[0].tabs[1].title, "win2");
        assert_eq!(panes(&all.spaces[1].tabs), [[gateway]]);
        assert_eq!(all.active_space, 1, "the space on screen stays");
        assert_eq!(ws.focused_pane(window), Some(gateway));
    }

    #[test]
    fn a_tmux_event_does_not_show_a_space_that_is_not_on_screen() {
        let mut tmux = TmuxInAHiddenSpace::new();
        let (window, gateway) = (tmux.window, tmux.gateway);
        assert_eq!(tmux.ws.spaces(window).unwrap().spaces[0].active_tab, 0);
        // tmux makes its second window the current one: the tab is the active tab of its
        // space, and the user stays where they type.
        tmux.key("1", 1);
        assert_eq!(active_space(&tmux.ws, window), 1);
        assert_eq!(tmux.ws.focused_pane(window), Some(gateway));
        // tmux makes the pane of its first window the active one: the same rule.
        tmux.key("2", 0);
        assert_eq!(active_space(&tmux.ws, window), 1);
        assert_eq!(tmux.ws.focused_pane(window), Some(gateway));

        // In the space on screen, the two events select the tab, as before.
        assert!(tmux.ws.show_space(window, 0));
        tmux.key("1", 1);
        assert_eq!(active_space(&tmux.ws, window), 0);
        assert_ne!(tmux.ws.focused_pane(window), Some(tmux.tmux_pane));
        tmux.key("2", 0);
        assert_eq!(tmux.ws.focused_pane(window), Some(tmux.tmux_pane));
    }

    fn report(ws: &Workspace, pane: PaneId, state: &str) {
        let sink = ws.session(pane).unwrap().output_sink();
        sink.feed(format!("\x1b]7501;state={state}\x07").as_bytes());
    }

    /// The subtitles of the tab rows of the palette, without the directory.
    fn tab_places(ws: &Workspace) -> Vec<String> {
        let items = ws.palette_items("").into_iter();
        let tabs = items.filter(|item| item.kind == crate::PaletteKind::Tab);
        tabs.map(|item| item.subtitle.split(" - ").next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn the_palette_has_the_tabs_of_all_spaces_and_names_their_space() {
        let mut ws = workspace();
        let (window, [_, _, c]) = two_spaces(&mut ws);
        ws.name_space(window, 0, "pytty");
        ws.name_space(window, 1, "logs");
        // The tab number is the number in its space.
        assert_eq!(
            tab_places(&ws),
            ["Tab 1 of pytty", "Tab 2 of pytty", "Tab 1 of logs"]
        );
        let other = ws.open_window(None).unwrap();
        ws.set_window_focused(window, true);
        assert_eq!(
            tab_places(&ws),
            [
                "Tab 1 of pytty in window 1",
                "Tab 2 of pytty in window 1",
                "Tab 1 of logs in window 1",
                "Tab 1 in window 2"
            ]
        );
        assert_ne!(other, window);

        // A tab row of a space that does not show goes to its space.
        let hidden = ws.spaces(window).unwrap().spaces[1].tabs[0].id;
        assert!(
            ws.run_palette_item(&format!("tab:{}", hidden.get()))
                .unwrap()
        );
        assert_eq!(active_space(&ws, window), 1);
        assert_eq!(ws.focused_pane(window), Some(c));
    }

    #[test]
    fn the_place_of_a_pane_names_its_tab_and_its_space() {
        let mut ws = workspace();
        let (window, [a, b, c]) = two_spaces(&mut ws);
        ws.name_space(window, 1, "logs");
        let first = ws.spaces(window).unwrap().spaces[0].name.clone();
        assert_eq!(ws.pane_place(a), Some(format!("Tab 1 of {first}")));
        assert_eq!(ws.pane_place(b), Some(format!("Tab 2 of {first}")));
        assert_eq!(ws.pane_place(c).as_deref(), Some("Tab 1 of logs"));
        assert!(ws.perform(Action::PinPane, b).unwrap());
        assert_eq!(ws.pane_place(b).as_deref(), Some("Pinned"));
        let other = ws.open_window(None).unwrap();
        let d = ws.focused_pane(other).unwrap();
        assert_eq!(ws.pane_place(d).as_deref(), Some("Tab 1 in window 2"));
        assert_eq!(
            ws.pane_place(c).as_deref(),
            Some("Tab 1 of logs in window 1")
        );
        assert!(ws.perform(Action::ClosePane, d).unwrap());
        assert_eq!(ws.pane_place(d), None);
    }

    #[test]
    fn the_activity_list_names_the_space_of_a_pane() {
        let mut ws = workspace();
        let (window, [a, _, c]) = two_spaces(&mut ws);
        ws.name_space(window, 1, "logs");
        let all = ws.spaces(window).unwrap();
        report(&ws, a, "blocked");
        report(&ws, c, "error");
        ws.poll_events();
        let entries = ws.activity();
        let found: Vec<_> = entries
            .iter()
            .map(|entry| (entry.pane, entry.space, entry.place.as_str()))
            .collect();
        let first = format!("Tab 1 of {}", all.spaces[0].name);
        assert_eq!(
            found,
            [
                (a, Some(all.spaces[0].id), first.as_str()),
                (c, Some(all.spaces[1].id), "Tab 1 of logs")
            ]
        );
        assert!(ws.activity_items("")[1].subtitle.contains("Tab 1 of logs"));

        // With one space the text does not name it; a pinned pane has no space.
        let mut ws = workspace();
        let window = ws.open_window(None).unwrap();
        let a = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::NewTab, a).unwrap());
        let b = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::PinPane, b).unwrap());
        let space = ws.spaces(window).unwrap().spaces[0].id;
        report(&ws, a, "blocked");
        report(&ws, b, "error");
        ws.poll_events();
        let entries = ws.activity();
        let found: Vec<_> = entries
            .iter()
            .map(|entry| (entry.pane, entry.space, entry.place.as_str()))
            .collect();
        assert_eq!(found, [(a, Some(space), "Tab 1"), (b, None, "Pinned")]);
    }
}
