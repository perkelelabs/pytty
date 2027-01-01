//! The sidebar of a window: the machines list, the spaces of the machine on screen and the
//! agents, read from the core, and what the mouse does there. `crate::sidebar` has the layout, and
//! `paint::sidebar` draws it.

use std::rc::Rc;

use pytty_core::{
    AgentPaneState, AgentsListRow, AgentsSort, MachineLink, MachineRow, MouseButton, PaneId,
    STATE_CONTRAST, SidebarItem, SidebarLook, SidebarNavigation, SpaceId, TabId, Unavailable,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use super::super::paint::{self, SidebarAgent, SidebarFonts, SidebarRow, SidebarView};
use super::super::theme::Color;
use super::super::util::{capturing_logs, log};
use super::super::{input, name_dialog};
use super::{Window, WindowKind};
use crate::geometry::Scale;
use crate::sidebar::{self, AgentShape, SidebarHit, SidebarLayout, SidebarParams};

/// Commands of the menu of a space row.
const RENAME: usize = 1;
const MOVE_TAB_HERE: usize = 2;
const MOVE_UP: usize = 3;
const MOVE_DOWN: usize = 4;
const CLOSE: usize = 5;

#[derive(Clone, Debug, PartialEq)]
struct SpaceRow {
    id: SpaceId,
    number: usize,
    name: String,
    state: Option<AgentPaneState>,
    active: bool,
}

/// A row of the agents list: an agent pane, or the heading row of a space.
#[derive(Clone, Debug, PartialEq)]
struct AgentRow {
    /// Where a click goes; `None` for the heading of the pinned panes.
    pane: Option<PaneId>,
    /// The tab that a drag of the row moves; `None` for a heading row and a pinned pane.
    tab: Option<TabId>,
    /// `None` for a heading row.
    state: Option<AgentPaneState>,
    /// Where the agent is, or the text of a heading row.
    heading: String,
    /// The program, with the label that it sends.
    about: String,
    title: String,
    /// The pane has the focus of the window.
    focused: bool,
}

/// Where a dragged agent row is.
#[derive(Clone, Debug)]
struct AgentDrag {
    /// Where the pointer is, in the content area.
    at: (f32, f32),
    /// The spaces that do not take the tab.
    refuse: Vec<SpaceId>,
}

/// What a press on the sidebar moves.
#[derive(Clone, Debug)]
enum Drag {
    /// The edge; `grab` is where the pointer holds it.
    Width { grab: f32 },
    /// The divider above the agents.
    Divider { grab: f32 },
    /// A space, once the pointer leaves the slop; it lands at place `to`.
    Space {
        space: SpaceId,
        start: (f32, f32),
        to: Option<usize>,
    },
    /// The tab of an agent row, for a space row.
    Agent {
        pane: PaneId,
        tab: TabId,
        start: (f32, f32),
        /// `None` until the pointer leaves the slop.
        moved: Option<AgentDrag>,
    },
}

/// A press that ended ([`Window::take_sidebar_press`]).
pub(super) struct Press {
    hit: SidebarHit,
    drag: Option<Drag>,
}

/// Whether a press at `start` is a drag at `now` (client points).
fn left_slop(start: (f32, f32), now: (f32, f32)) -> bool {
    // SAFETY: plain metric queries.
    let slop = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
    (now.0 - start.0).abs() >= slop.0 as f32 || (now.1 - start.1).abs() >= slop.1 as f32
}

#[derive(Default)]
pub(super) struct Sidebar {
    /// Takes no room while the sidebar is hidden.
    pub layout: SidebarLayout,
    /// The width that the core keeps, in DIPs.
    width: u32,
    /// `None` while the sidebar is hidden.
    look: Option<SidebarLook>,
    machines: Vec<MachineRow>,
    /// The spaces of the machine on screen.
    spaces: Vec<SpaceRow>,
    scroll: f32,
    agents: Vec<AgentRow>,
    sort: AgentsSort,
    /// The place of the divider that the core keeps.
    split: Option<u32>,
    agents_scroll: f32,
    hover: SidebarHit,
    pressed: SidebarHit,
    drag: Option<Drag>,
    /// The space row under a dragged tab.
    tab_drop: Option<usize>,
    /// Active keyboard navigation selection (`Workspace::sidebar_navigation`).
    navigation: Option<SidebarNavigation>,
    fonts: Option<SidebarFonts>,
    dwrite: Option<IDWriteFactory>,
}

impl Sidebar {
    /// Lay out for a content area of `size`.
    pub fn relayout(&mut self, size: (f32, f32), scale: Scale) {
        let shapes = self.agent_shapes(size.0, scale);
        self.layout = match &self.look {
            Some(look) => SidebarLayout::compute(&SidebarParams {
                size,
                scale,
                width: self.width,
                font_size: look.font_size,
                machines: self.machines.len(),
                spaces: self.spaces.len(),
                scroll: self.scroll,
                agents: &shapes,
                priority: self.sort == AgentsSort::Priority,
                sort_label: self.sort.label().chars().count(),
                split: self.split,
                agents_scroll: self.agents_scroll,
            }),
            None => SidebarLayout::default(),
        };
        self.scroll = self.layout.scroll;
        self.agents_scroll = self.layout.agents_scroll;
    }

    /// What gives the agent rows their heights in a window `window` wide.
    fn agent_shapes(&mut self, window: f32, scale: Scale) -> Vec<AgentShape> {
        let Some(look) = &self.look else {
            return Vec::new();
        };
        if self.dwrite.is_none() {
            self.dwrite = paint::dwrite_factory().ok();
        }
        if let Some(dwrite) = &self.dwrite
            && !self.fonts.as_ref().is_some_and(|f| f.fits(look, scale))
        {
            self.fonts = SidebarFonts::new(dwrite, look, scale).ok();
        }
        let width = sidebar::shown_width(window, self.width, scale);
        let lines = |title: &str| match (&self.fonts, &self.dwrite) {
            (Some(fonts), Some(dwrite)) => fonts.title_lines(dwrite, title, width),
            _ => usize::from(!title.is_empty()),
        };
        let needs_user = |row: &AgentRow| row.state.is_some_and(AgentPaneState::needs_attention);
        let attention: Vec<bool> = self.agents.iter().map(needs_user).collect();
        let priority = self.sort == AgentsSort::Priority;
        let tiers = sidebar::tiers(&attention);
        let rows = self.agents.iter().zip(tiers);
        rows.map(|(row, tier)| AgentShape {
            title_lines: lines(&row.title),
            tier: tier && priority,
        })
        .collect()
    }

    /// Whether the left button went down on the sidebar and is still down.
    pub fn pressed(&self) -> bool {
        self.pressed != SidebarHit::None
    }

    /// Whether the pointer changes the width at (x, y) of the content area.
    pub fn resizes_at(&self, x: f32, y: f32) -> bool {
        matches!(self.drag, Some(Drag::Width { .. })) || self.layout.hit(x, y) == SidebarHit::Edge
    }

    /// The same for the divider above the agents.
    pub fn divides_at(&self, x: f32, y: f32) -> bool {
        matches!(self.drag, Some(Drag::Divider { .. }))
            || self.layout.hit(x, y) == SidebarHit::Divider
    }

    /// Draw into the content area. `divider` is the colour of the line at the edge.
    pub fn draw(
        &mut self,
        dc: &ID2D1DeviceContext,
        dwrite: &IDWriteFactory,
        scale: Scale,
        opacity: f32,
        divider: Color,
    ) -> Result<()> {
        let Some(look) = &self.look else {
            return Ok(());
        };
        if !self.fonts.as_ref().is_some_and(|f| f.fits(look, scale)) {
            self.fonts = Some(SidebarFonts::new(dwrite, look, scale)?);
        }
        let Some(fonts) = &self.fonts else {
            return Ok(());
        };
        // The colours of the states fit the background of the sidebar, not that of a selected
        // row.
        let symbol = |state: Option<AgentPaneState>, selected: bool| {
            state.map(|s| {
                let color = look.state_color(s);
                let color = if selected {
                    let text = look.selected_foreground;
                    color.ensure_contrast_toward(text, look.selected, STATE_CONTRAST)
                } else {
                    color
                };
                (s.symbol(), Color::from_rgb(color, 1.0))
            })
        };
        // While something is dragged, only the place where it lands lights up.
        let target = match &self.drag {
            Some(Drag::Space { to, .. }) => *to,
            _ => self.tab_drop,
        };
        let agent_drag = self.agent_drag();
        let dragging = target.is_some() || agent_drag.is_some();
        let machines = self
            .machines
            .iter()
            .zip(&self.layout.machines)
            .enumerate()
            .map(|(i, (row, rect))| SidebarRow {
                rect: *rect,
                selected: row.active,
                hovered: !dragging && self.hover == SidebarHit::Machine(i),
                target: false,
                nav_focus: self
                    .navigation
                    .is_some_and(|n| matches!(n.item, SidebarItem::Machine(_)) && n.row == i),
                symbol: symbol(row.state, row.active),
                number: None,
                name: &row.name,
                word: match row.link {
                    MachineLink::Here | MachineLink::Connected => "",
                    MachineLink::Connecting => "...",
                    MachineLink::Offline => "offline",
                    MachineLink::Refused => "refused",
                },
                dim: !matches!(row.link, MachineLink::Here | MachineLink::Connected),
            });
        let spaces =
            self.spaces
                .iter()
                .zip(&self.layout.spaces)
                .enumerate()
                .map(|(i, (row, rect))| SidebarRow {
                    rect: *rect,
                    selected: row.active,
                    hovered: !dragging && self.hover == SidebarHit::Space(i),
                    target: target == Some(i),
                    nav_focus: self
                        .navigation
                        .is_some_and(|n| n.item == SidebarItem::Space(row.id)),
                    symbol: symbol(row.state, row.active || target == Some(i)),
                    number: Some(row.number),
                    name: &row.name,
                    word: "",
                    dim: agent_drag.is_some_and(|(_, d)| d.refuse.contains(&row.id)),
                });
        let rows: Vec<SidebarRow<'_>> = machines.chain(spaces).collect();
        let agents: Vec<SidebarAgent<'_>> = self
            .agents
            .iter()
            .zip(&self.layout.agents)
            .enumerate()
            .map(|(i, (row, place))| SidebarAgent {
                place: *place,
                symbol: symbol(row.state, row.focused),
                heading: &row.heading,
                about: &row.about,
                title: &row.title,
                bold: row.state.is_some_and(AgentPaneState::needs_attention),
                selected: row.focused,
                hovered: !dragging && row.pane.is_some() && self.hover == SidebarHit::Agent(i),
                nav_focus: self.navigation.is_some_and(|n| {
                    row.pane
                        .is_some_and(|p| n.item == SidebarItem::AgentPane(p))
                }),
                dim: agent_drag
                    .is_some_and(|(pane, ..)| row.tab.is_some() && row.pane == Some(pane)),
            })
            .collect();
        // A picture of the dragged row follows the pointer, below it: the space row at the
        // pointer stays in sight.
        let dragged = agent_drag.and_then(|(_, drag)| {
            let row = agents.iter().find(|row| row.dim)?;
            let rect = row.place.rect;
            let x = (drag.at.0 + scale.px(8.0)).clamp(0.0, rect.w / 3.0);
            let y = drag.at.1 + scale.px(14.0);
            let by = (x - rect.x, y - rect.y);
            Some(SidebarAgent {
                place: row.place.moved(by),
                selected: true,
                hovered: false,
                nav_focus: false,
                dim: false,
                ..*row
            })
        });
        paint::sidebar(
            dc,
            dwrite,
            fonts,
            &SidebarView {
                layout: &self.layout,
                look,
                opacity,
                divider,
                rows: &rows,
                new_space_hovered: !dragging && self.hover == SidebarHit::NewSpace,
                agents: &agents,
                dragged: dragged.as_ref(),
                priority: self.sort == AgentsSort::Priority,
                sort_label: self.sort.label(),
                sort_hovered: !dragging && self.hover == SidebarHit::Sort,
            },
        )
    }

    /// A drag of an agent row that left the slop: its pane, and where it is.
    fn agent_drag(&self) -> Option<(PaneId, &AgentDrag)> {
        match &self.drag {
            Some(Drag::Agent {
                pane,
                moved: Some(moved),
                ..
            }) => Some((*pane, moved)),
            _ => None,
        }
    }

    /// Whether a dragged agent row is over a space that does not take its tab.
    pub fn refuses_drop(&self) -> bool {
        self.agent_drag().is_some_and(|(_, drag)| {
            matches!(self.layout.hit(drag.at.0, drag.at.1), SidebarHit::Space(i)
                if self.spaces.get(i).is_some_and(|s| drag.refuse.contains(&s.id)))
        })
    }

    /// For the log of a debug script: what a user sees.
    fn describe(&self) -> String {
        if self.look.is_none() {
            return "sidebar hidden".to_owned();
        }
        let machines: Vec<String> = self
            .machines
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let mark = if m.active { "*" } else { "" };
                format!("{mark}{} {:?}", i + 1, m.link)
            })
            .collect();
        let spaces: Vec<String> = self
            .spaces
            .iter()
            .map(|s| {
                let mark = if s.active { "*" } else { "" };
                format!("{mark}{} {}", s.number, s.name)
            })
            .collect();
        let agents: Vec<String> = self
            .agents
            .iter()
            .map(|a| match a.state {
                None => format!("# {}", a.heading),
                Some(state) => {
                    let mark = if a.focused { "*" } else { "" };
                    let title = if a.title.is_empty() { "" } else { " | " };
                    let (heading, about) = (&a.heading, &a.about);
                    let state = state.id();
                    format!("{mark}{heading} \u{b7} {about}{title}{} {state}", a.title)
                }
            })
            .collect();
        format!(
            "sidebar width {} machines [{}] spaces [{}] agents {} [{}] split {:?}",
            self.width,
            machines.join(", "),
            spaces.join(", "),
            self.sort.label(),
            agents.join(", "),
            self.split
        )
    }
}

impl Window {
    /// Read the lists, the look and the width from the core and lay out the window again.
    /// Returns whether the panes got another place: call `sync_panes` then.
    pub(super) fn refresh_sidebar(&self) -> bool {
        let read = {
            let ws = self.app.ws();
            let shown = self.kind == WindowKind::Normal && ws.sidebar_shown(self.core);
            ws.spaces(self.core).filter(|_| shown).map(|all| {
                let shown_space = all.spaces.get(all.active_space).map(|s| s.id);
                let machine = all
                    .spaces
                    .get(all.active_space)
                    .and_then(|s| s.machine.clone());
                let spaces: Vec<SpaceRow> = all
                    .spaces
                    .into_iter()
                    .filter(|s| s.machine == machine)
                    .map(|s| SpaceRow {
                        state: ws.space_state(self.core, s.id),
                        active: Some(s.id) == shown_space,
                        id: s.id,
                        number: s.number,
                        name: s.name,
                    })
                    .collect();
                let focused = ws.focused_pane(self.core);
                let agents: Vec<AgentRow> = ws
                    .agents_list(self.core)
                    .into_iter()
                    .map(|row| match row {
                        AgentsListRow::Heading(heading) => AgentRow {
                            pane: heading.space.and_then(|space| ws.space_pane(space)),
                            tab: None,
                            state: None,
                            heading: heading.title,
                            about: String::new(),
                            title: String::new(),
                            focused: false,
                        },
                        AgentsListRow::Agent(row) => AgentRow {
                            pane: Some(row.pane),
                            tab: row.tab,
                            state: Some(row.agent.state),
                            about: row.agent.subtitle(),
                            heading: row.heading,
                            title: row.title.unwrap_or_default(),
                            focused: focused == Some(row.pane),
                        },
                    })
                    .collect();
                (
                    (
                        agents,
                        ws.agents_sort(self.core),
                        ws.sidebar_split(self.core),
                    ),
                    ws.sidebar_look(),
                    ws.sidebar_width(self.core),
                    ws.machines(self.core),
                    spaces,
                    ws.sidebar_navigation(self.core),
                )
            })
        };
        let mut st = self.state.borrow_mut();
        let logs = capturing_logs();
        let text_before = logs.then(|| st.sidebar.describe());
        let width_before = st.sidebar.layout.width();
        let bar = &mut st.sidebar;
        let active = |spaces: &[SpaceRow]| spaces.iter().find(|s| s.active).map(|s| s.id);
        let was_active = active(&bar.spaces);
        let focused = |agents: &[AgentRow]| agents.iter().find(|a| a.focused).and_then(|a| a.pane);
        let was_focused = focused(&bar.agents);
        let was_navigation = bar.navigation;
        match read {
            Some(((agents, sort, split), look, width, machines, spaces, navigation)) => {
                bar.agents = agents;
                bar.sort = sort;
                bar.split = split;
                bar.look = Some(look);
                bar.width = width;
                bar.machines = machines;
                bar.spaces = spaces;
                bar.navigation = navigation;
            }
            None => {
                bar.look = None;
                bar.machines.clear();
                bar.spaces.clear();
                bar.agents.clear();
                bar.hover = SidebarHit::None;
                bar.pressed = SidebarHit::None;
                bar.drag = None;
                bar.tab_drop = None;
                bar.navigation = None;
            }
        }
        // The dragged space or the pane of the dragged agent row closed.
        let gone = match &bar.drag {
            Some(Drag::Space { space, .. }) => !bar.spaces.iter().any(|s| s.id == *space),
            Some(Drag::Agent { pane, tab, .. }) => {
                let row = |a: &AgentRow| a.pane == Some(*pane) && a.tab == Some(*tab);
                !bar.agents.iter().any(row)
            }
            _ => false,
        };
        if gone {
            bar.drag = None;
            bar.tab_drop = None;
        }
        st.relayout_chrome(self.kind);
        // Another space on screen: its row scrolls into view.
        let now = st.sidebar.spaces.iter().position(|s| s.active);
        if let Some(index) = now
            && active(&st.sidebar.spaces) != was_active
        {
            st.sidebar.scroll = st.sidebar.layout.scroll_to_space(index);
            st.relayout_chrome(self.kind);
        }
        // The same for the agent of another focused pane.
        let now = st.sidebar.agents.iter().position(|a| a.focused);
        if let Some(index) = now
            && focused(&st.sidebar.agents) != was_focused
        {
            st.sidebar.agents_scroll = st.sidebar.layout.scroll_to_agent(index);
            st.relayout_chrome(self.kind);
        }
        // Navigation mode: scroll the selected row into view.
        if let Some(nav) = st.sidebar.navigation
            && st.sidebar.navigation != was_navigation
        {
            match nav.item {
                SidebarItem::Machine(_) => {
                    st.sidebar.scroll = st.sidebar.layout.scroll_to_machine(nav.row);
                }
                SidebarItem::Space(_) => {
                    st.sidebar.scroll = st.sidebar.layout.scroll_to_space(nav.row);
                }
                SidebarItem::AgentPane(_) => {
                    st.sidebar.agents_scroll = st.sidebar.layout.scroll_to_agent(nav.row);
                }
            }
            st.relayout_chrome(self.kind);
        }
        let text = logs.then(|| st.sidebar.describe());
        if let Some(text) = text.filter(|text| Some(text) != text_before.as_ref()) {
            log!("{text}");
        }
        st.sidebar.layout.width() != width_before
    }

    /// The lists of the sidebar, its look or its width changed.
    pub fn sidebar_changed(&self) {
        if self.refresh_sidebar() {
            self.sync_panes();
        }
        self.invalidate();
    }

    /// (x, y) of the client area, in the content area.
    fn sidebar_hit(&self, x: f32, y: f32) -> SidebarHit {
        let st = self.state.borrow();
        st.sidebar.layout.hit(x, y - st.chrome.height())
    }

    /// A button went down at client point (x, y). Returns whether the sidebar took the press.
    pub(super) fn sidebar_press(&self, button: MouseButton, x: f32, y: f32) -> bool {
        let hit = self.sidebar_hit(x, y);
        if hit == SidebarHit::None {
            return false;
        }
        self.app.ws().end_sidebar_navigation();
        if button == MouseButton::Left {
            // SAFETY: capture for our own window so a drag keeps reporting outside it.
            unsafe { SetCapture(self.hwnd()) };
            let mut st = self.state.borrow_mut();
            let bar = &mut st.sidebar;
            bar.pressed = hit;
            bar.drag = match hit {
                SidebarHit::Edge => Some(Drag::Width {
                    grab: x - bar.layout.separator.x,
                }),
                SidebarHit::Divider => Some(Drag::Divider {
                    grab: y - bar.layout.divider.y,
                }),
                SidebarHit::Space(i) => bar.spaces.get(i).map(|row| Drag::Space {
                    space: row.id,
                    start: (x, y),
                    to: None,
                }),
                SidebarHit::Agent(i) => bar.agents.get(i).and_then(|row| {
                    Some(Drag::Agent {
                        pane: row.pane?,
                        tab: row.tab?,
                        start: (x, y),
                        moved: None,
                    })
                }),
                _ => None,
            };
        }
        true
    }

    /// The pointer moved with a press on the sidebar: the edge or the space follows it.
    /// Returns whether there is such a press.
    pub(super) fn sidebar_drag(&self, x: f32, y: f32) -> bool {
        let (pressed, drag, scale) = {
            let st = self.state.borrow();
            (st.sidebar.pressed, st.sidebar.drag.clone(), st.scale())
        };
        match drag {
            Some(Drag::Width { grab }) => {
                let width = SidebarLayout::width_at(x - grab, scale);
                let changed = self.app.ws().set_sidebar_width(self.core, width);
                if changed {
                    self.sidebar_changed();
                }
            }
            Some(Drag::Divider { grab }) => {
                // `grab` has the height of the chrome in it.
                let share = self.state.borrow().sidebar.layout.split_at(y - grab);
                if self.app.ws().set_sidebar_split(self.core, Some(share)) {
                    self.sidebar_changed();
                }
            }
            Some(Drag::Space { space, start, to }) => {
                if to.is_some() || left_slop(start, (x, y)) {
                    let changed = {
                        let mut st = self.state.borrow_mut();
                        let slot = st.sidebar.layout.space_slot(y - st.chrome.height());
                        st.sidebar.drag = Some(Drag::Space {
                            space,
                            start,
                            to: slot,
                        });
                        slot != to
                    };
                    if changed {
                        self.invalidate();
                    }
                }
            }
            Some(Drag::Agent {
                tab, start, moved, ..
            }) if moved.is_some() || left_slop(start, (x, y)) => self.drag_agent(tab, x, y),
            Some(Drag::Agent { .. }) | None => {}
        }
        pressed != SidebarHit::None
    }

    /// An agent row is dragged to client point (x, y): the space there lights up when it takes
    /// `tab`, and the spaces that do not take it dim.
    fn drag_agent(&self, tab: TabId, x: f32, y: f32) {
        self.drag_tab_over_sidebar(tab, x, y);
        let spaces: Vec<SpaceId> = {
            let st = self.state.borrow();
            st.sidebar.spaces.iter().map(|s| s.id).collect()
        };
        let refuse = {
            let ws = self.app.ws();
            let refuses = |space: &SpaceId| ws.move_tab_to_space_unavailable(tab, *space).is_some();
            spaces.into_iter().filter(refuses).collect()
        };
        {
            let mut st = self.state.borrow_mut();
            let at = (x, y - st.chrome.height());
            if let Some(Drag::Agent { moved, .. }) = &mut st.sidebar.drag {
                *moved = Some(AgentDrag { at, refuse });
            }
        }
        self.invalidate();
        self.update_cursor();
    }

    /// The pointer moved with no press. Returns whether it is over the sidebar.
    pub(super) fn sidebar_hover(&self, x: f32, y: f32) -> bool {
        let hit = self.sidebar_hit(x, y);
        self.set_sidebar_hover(hit);
        hit != SidebarHit::None
    }

    pub(super) fn set_sidebar_hover(&self, hit: SidebarHit) {
        let before = std::mem::replace(&mut self.state.borrow_mut().sidebar.hover, hit);
        if before != hit {
            self.invalidate();
        }
    }

    /// Take the press before `ReleaseCapture`, whose `WM_CAPTURECHANGED` cancels it.
    pub(super) fn take_sidebar_press(&self) -> Option<Press> {
        let mut st = self.state.borrow_mut();
        let hit = std::mem::take(&mut st.sidebar.pressed);
        let drag = st.sidebar.drag.take();
        (hit != SidebarHit::None).then_some(Press { hit, drag })
    }

    /// Escape, or another window took the mouse: a press ends and moves nothing. Returns
    /// whether there was one. The caller releases the capture where the window still has it.
    pub(super) fn cancel_sidebar_press(&self) -> bool {
        self.set_tab_drop(None);
        let cancelled = self.take_sidebar_press().is_some();
        if cancelled {
            self.invalidate();
        }
        cancelled
    }

    /// The left button came up at client point (x, y) after `press`.
    pub(super) fn sidebar_release(&self, press: Press, x: f32, y: f32) {
        match press.drag {
            // The core has the width or the place since the last move.
            Some(Drag::Width { .. } | Drag::Divider { .. }) => {}
            Some(Drag::Space {
                space,
                to: Some(to),
                ..
            }) => {
                self.app.ws().move_space_to(space, to);
                self.app.pump();
            }
            Some(Drag::Agent {
                tab,
                moved: Some(_),
                ..
            }) => {
                self.set_tab_drop(None);
                if let SidebarHit::Space(i) = self.sidebar_hit(x, y)
                    && let Some(space) = self.space_at_row(i)
                {
                    self.move_tab_to(tab, space);
                }
            }
            _ if self.sidebar_hit(x, y) == press.hit => self.sidebar_click(press.hit),
            _ => {}
        }
        self.sidebar_changed();
        self.update_cursor();
    }

    fn sidebar_click(&self, hit: SidebarHit) {
        match hit {
            SidebarHit::Space(i) => {
                if let Some(space) = self.space_at_row(i) {
                    self.app.ws().select_space(space);
                }
            }
            SidebarHit::Machine(i) => {
                let machine = {
                    let st = self.state.borrow();
                    st.sidebar.machines.get(i).map(|m| m.machine.clone())
                };
                if let Some(machine) = machine {
                    let result = self.app.ws().select_machine(self.core, machine.as_deref());
                    if let Err(err) = result {
                        // `MachineUnreachable` tells the user.
                        log!("select machine: {err}");
                    }
                }
            }
            SidebarHit::Agent(i) => {
                let pane = {
                    let st = self.state.borrow();
                    st.sidebar.agents.get(i).and_then(|row| row.pane)
                };
                if let Some(pane) = pane {
                    self.app.ws().activate_pane(pane);
                }
            }
            SidebarHit::NewSpace => return self.perform("new_space", None),
            SidebarHit::Sort => return self.perform("toggle_agents_sort", None),
            _ => return,
        }
        self.app.pump();
    }

    fn space_at_row(&self, index: usize) -> Option<SpaceId> {
        let st = self.state.borrow();
        st.sidebar.spaces.get(index).map(|s| s.id)
    }

    /// Scroll the list there by `delta` of a wheel message when client point (x, y) is over the
    /// sidebar. Returns whether it is.
    pub(super) fn sidebar_wheel(&self, x: f32, y: f32, delta: i16, horizontal: bool) -> bool {
        if self.sidebar_hit(x, y) == SidebarHit::None {
            return false;
        }
        let y_in_content = y - self.state.borrow().chrome.height();
        if !horizontal {
            let rows = (self.state.borrow().size.1 / 16).clamp(1, 1000) as u16;
            let lines = input::wheel_lines_per_notch(rows) as f32;
            let mut st = self.state.borrow_mut();
            let bar = &mut st.sidebar;
            let distance = f32::from(delta) / 120.0 * lines * bar.layout.row_height;
            if y_in_content < bar.layout.divider.y {
                bar.scroll -= distance;
            } else {
                bar.agents_scroll -= distance;
            }
            st.relayout_chrome(self.kind);
            drop(st);
            self.sidebar_hover(x, y);
            self.invalidate();
        }
        true
    }

    // ---- tabs dropped on a space ---------------------------------------------------------------

    pub(super) fn set_tab_drop(&self, row: Option<usize>) {
        let before = std::mem::replace(&mut self.state.borrow_mut().sidebar.tab_drop, row);
        if before != row {
            self.invalidate();
        }
    }

    /// A dragged tab is at client point (x, y): the space row that takes it lights up. Returns
    /// whether the pointer is over the sidebar.
    pub(super) fn drag_tab_over_sidebar(&self, tab: TabId, x: f32, y: f32) -> bool {
        let hit = self.sidebar_hit(x, y);
        let row = match hit {
            SidebarHit::Space(i) => self.space_at_row(i).and_then(|space| {
                let why = self.app.ws().move_tab_to_space_unavailable(tab, space);
                why.is_none().then_some(i)
            }),
            _ => None,
        };
        self.set_tab_drop(row);
        hit != SidebarHit::None
    }

    /// A tab, maybe of another window, was dropped at screen point `pt`: it goes to the space
    /// there. Returns whether the sidebar took the drop.
    pub(super) fn drop_tab_on_sidebar(&self, tab: TabId, pt: POINT) -> bool {
        let mut client = pt;
        // SAFETY: coordinate conversion for our own window.
        let _ = unsafe { ScreenToClient(self.hwnd(), &mut client) };
        let hit = self.sidebar_hit(client.x as f32, client.y as f32);
        if let SidebarHit::Space(i) = hit
            && let Some(space) = self.space_at_row(i)
        {
            self.move_tab_to(tab, space);
        }
        hit != SidebarHit::None
    }

    fn move_tab_to(&self, tab: TabId, space: SpaceId) {
        let moved = self.app.ws().move_tab_to_space(tab, space);
        log!("tab drop {}", if moved { "moved" } else { "refused" });
        self.app.pump();
    }

    // ---- the menu of a space, Rename Space -------------------------------------------------------

    /// A right click at client point (x, y): the menu of the space or the agent there. Returns whether the
    /// sidebar took the click.
    pub(super) fn sidebar_menu(self: &Rc<Self>, x: f32, y: f32) -> bool {
        let hit = self.sidebar_hit(x, y);
        if let SidebarHit::Space(i) = hit
            && let Some(space) = self.space_at_row(i)
        {
            self.show_space_menu(space, x, y);
        }
        if let SidebarHit::Agent(i) = hit {
            let tab = {
                let st = self.state.borrow();
                st.sidebar.agents.get(i).and_then(|row| row.tab)
            };
            if let Some(tab) = tab {
                self.show_agent_menu(tab, x, y);
            }
        }
        hit != SidebarHit::None
    }

    fn active_tab(&self) -> Option<TabId> {
        let st = self.state.borrow();
        let snapshot = st.snapshot.as_ref()?;
        snapshot.tabs.get(snapshot.active_tab).map(|t| t.id)
    }

    /// The items of "Move to Space" for `tab`: the other spaces on its machine, or the reason
    /// why it cannot move.
    fn agent_menu_items(&self, tab: TabId) -> Vec<(Option<SpaceId>, String)> {
        let rows: Vec<(SpaceId, String)> = {
            let st = self.state.borrow();
            let text = |s: &SpaceRow| (s.id, format!("{} {}", s.number, s.name));
            st.sidebar.spaces.iter().map(text).collect()
        };
        let ws = self.app.ws();
        let mut items = Vec::new();
        for (space, text) in rows {
            match ws.move_tab_to_space_unavailable(tab, space) {
                None => items.push((Some(space), text)),
                Some(Unavailable::SameSpace) => {}
                Some(reason) => return vec![(None, reason.to_string())],
            }
        }
        if items.is_empty() {
            items.push((None, "Needs 2 or more spaces".to_owned()));
        }
        items
    }

    /// The menu of an agent row: "Move to Space".
    fn show_agent_menu(self: &Rc<Self>, tab: TabId, x: f32, y: f32) {
        let items = self.agent_menu_items(tab);
        let mut at = POINT {
            x: x as i32,
            y: y as i32,
        };
        // SAFETY: a popup menu of our own for our own window, on the UI thread; no borrows
        // held while it runs its message loop. DestroyMenu frees the submenu too.
        let picked = unsafe {
            let _ = ClientToScreen(self.hwnd(), &mut at);
            let (Ok(menu), Ok(targets)) = (CreatePopupMenu(), CreatePopupMenu()) else {
                return;
            };
            for (i, (space, text)) in items.iter().enumerate() {
                let flags = if space.is_some() {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                };
                // An ampersand in a name is no access key.
                let text = HSTRING::from(text.replace('&', "&&"));
                let _ = AppendMenuW(targets, flags, i + 1, &text);
            }
            let _ = AppendMenuW(menu, MF_POPUP, targets.0 as usize, w!("Move to Space"));
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                None,
                self.hwnd(),
                None,
            );
            let _ = DestroyMenu(menu);
            picked.0 as usize
        };
        let space = picked.checked_sub(1).and_then(|i| items.get(i)?.0);
        if let Some(space) = space {
            self.move_tab_to(tab, space);
        }
    }

    fn show_space_menu(self: &Rc<Self>, space: SpaceId, x: f32, y: f32) {
        let tab = self.active_tab();
        let (tab_moves, up, down) = {
            let ws = self.app.ws();
            (
                tab.is_some_and(|tab| ws.move_tab_to_space_unavailable(tab, space).is_none()),
                ws.move_space_unavailable(space, -1).is_none(),
                ws.move_space_unavailable(space, 1).is_none(),
            )
        };
        let mut at = POINT {
            x: x as i32,
            y: y as i32,
        };
        // SAFETY: a popup menu of our own for our own window, on the UI thread; no borrows
        // held while it runs its message loop.
        let picked = unsafe {
            let _ = ClientToScreen(self.hwnd(), &mut at);
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let item = |id: usize, enabled: bool, text: PCWSTR| {
                let flags = if enabled {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                };
                let _ = AppendMenuW(menu, flags, id, text);
            };
            let separator = || {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            };
            item(RENAME, true, w!("Rename Space…"));
            item(MOVE_TAB_HERE, tab_moves, w!("Move Tab Here"));
            separator();
            item(MOVE_UP, up, w!("Move Up"));
            item(MOVE_DOWN, down, w!("Move Down"));
            separator();
            item(CLOSE, true, w!("Close Space"));
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                None,
                self.hwnd(),
                None,
            );
            let _ = DestroyMenu(menu);
            picked.0 as usize
        };
        self.space_command(picked, space, tab);
    }

    fn space_command(self: &Rc<Self>, command: usize, space: SpaceId, tab: Option<TabId>) {
        match command {
            RENAME => self.rename_space(space),
            MOVE_TAB_HERE => {
                if let Some(tab) = tab {
                    self.move_tab_to(tab, space);
                }
            }
            MOVE_UP | MOVE_DOWN => {
                let delta = if command == MOVE_UP { -1 } else { 1 };
                self.app.ws().move_space_by(space, delta);
                self.app.pump();
            }
            CLOSE => {
                // The core asks first when programs still run in the space.
                let pane = self.app.ws().space_pane(space);
                if pane.is_some() {
                    self.perform("close_space", pane);
                }
            }
            _ => {}
        }
    }

    /// `AppUi::RenameSpace`: ask for the name. An empty name follows the directory again.
    pub fn rename_space(self: &Rc<Self>, space: SpaceId) {
        let names = {
            let ws = self.app.ws();
            ws.spaces(self.core).and_then(|all| {
                let space = all.spaces.into_iter().find(|s| s.id == space)?;
                Some((space.custom_name.unwrap_or_default(), space.name))
            })
        };
        let Some((custom, shown)) = names else { return };
        let question = name_dialog::Question {
            title: "Rename Space",
            help: "Leave empty to follow the directory again.",
            name: &custom,
            placeholder: &shown,
            accept: "Rename",
        };
        if let Some(name) = name_dialog::ask(self.hwnd(), self.app.hinstance(), &question) {
            let name = Some(name).filter(|n| !n.is_empty());
            self.app.ws().rename_space(space, name);
            self.app.pump();
        }
    }

    // ---- debug script -----------------------------------------------------------------------------

    /// `sidebar <what>` of a debug script (`debug.rs`): clicks and drags go through the real
    /// press, move and release handlers.
    pub(super) fn script_sidebar(
        self: &Rc<Self>,
        arg: &str,
    ) -> std::result::Result<(), &'static str> {
        let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
        let row = |text: &str| -> std::result::Result<usize, &'static str> {
            let number: usize = text.parse().map_err(|_| "expected a row number")?;
            number.checked_sub(1).ok_or("rows start at 1")
        };
        if what == "cancel" {
            // Escape: the row of `hold` moves nothing.
            self.cancel_sidebar_press();
            // SAFETY: releasing the capture that the press took.
            let _ = unsafe { ReleaseCapture() };
            return Ok(());
        }
        let (from, to) = {
            let st = self.state.borrow();
            let layout = &st.sidebar.layout;
            let middle = |rect: Option<&crate::geometry::Rect>| {
                let r = rect.ok_or("no such row")?;
                Ok::<_, &'static str>((r.x + r.w / 2.0, r.y + r.h / 2.0))
            };
            let (from, to) = match what {
                "space" => {
                    let at = middle(layout.spaces.get(row(rest)?))?;
                    (at, at)
                }
                "machine" => {
                    let at = middle(layout.machines.get(row(rest)?))?;
                    (at, at)
                }
                "new" => {
                    let at = middle(st.sidebar.look.as_ref().map(|_| &layout.new_space))?;
                    (at, at)
                }
                "sort" => {
                    let at = middle(st.sidebar.look.as_ref().map(|_| &layout.sort))?;
                    (at, at)
                }
                "agent" => {
                    let place = layout.agents.get(row(rest)?);
                    let at = middle(place.map(|place| &place.rect))?;
                    (at, at)
                }
                "split" => {
                    let down: f32 = rest.parse().map_err(|_| "expected a distance")?;
                    let from = middle(st.sidebar.look.as_ref().map(|_| &layout.divider))?;
                    (from, (from.0, from.1 + st.scale().px(down)))
                }
                "move" => {
                    let (a, b) = rest.split_once(' ').ok_or("expected two rows")?;
                    (
                        middle(layout.spaces.get(row(a)?))?,
                        middle(layout.spaces.get(row(b)?))?,
                    )
                }
                "drag" | "hold" => {
                    let (a, b) = rest.split_once(' ').ok_or("expected two rows")?;
                    let place = layout.agents.get(row(a)?);
                    (
                        middle(place.map(|place| &place.rect))?,
                        middle(layout.spaces.get(row(b)?))?,
                    )
                }
                "width" => {
                    let width: f32 = rest.parse().map_err(|_| "expected a width")?;
                    let from = middle(st.sidebar.look.as_ref().map(|_| &layout.separator))?;
                    let grab = from.0 - layout.separator.x;
                    (from, (st.scale().px(width) + grab, from.1))
                }
                "tab" => {
                    let index = row(rest)?;
                    drop(st);
                    let space = self.space_at_row(index).ok_or("no such row")?;
                    let tab = self.active_tab().ok_or("no tab")?;
                    self.move_tab_to(tab, space);
                    return Ok(());
                }
                _ => {
                    return Err(
                        "expected space, machine, agent, new, sort, move, drag, hold, cancel, width, split or tab",
                    );
                }
            };
            let top = st.chrome.height();
            ((from.0, from.1 + top), (to.0, to.1 + top))
        };
        if !self.sidebar_press(MouseButton::Left, from.0, from.1) {
            return Err("the press missed the sidebar");
        }
        if from != to {
            self.sidebar_drag(to.0, to.1);
        }
        if what == "hold" {
            return Ok(());
        }
        let press = self.take_sidebar_press();
        // SAFETY: releasing the capture that the press took.
        let _ = unsafe { ReleaseCapture() };
        if let Some(press) = press {
            self.sidebar_release(press, to.0, to.1);
        }
        Ok(())
    }
}
