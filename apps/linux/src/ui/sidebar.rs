//! The sidebar at the left edge of a window, for all tabs of the window: the list of the
//! machines (this computer and the `[[hosts]]`; hidden when there is no other machine), the
//! list of the spaces of the machine on screen, one row for each space with its status, its number and its name, and below it
//! the agents list, one row for each agent pane and in the grouped order a heading row for
//! each space (`Workspace::agents_list`).
//!
//! The sidebar has the look of the terminal, as the sidebar of herdr: its colours and its
//! font (`ui/sidebar_look.rs`), compact rows, and at the start of a row the state
//! symbol of the core (`AgentPaneState::symbol`) in the colour of the state. In the grouped
//! order, an agent row has one line for the heading and the agent program, and below it up
//! to two wrapped lines for the agent title; in the priority order, a row with a distinct
//! task title puts the wrapped task title on top and `<location> · <program>` dim below,
//! while a row without a task title puts `<location>` on the left and the dim program name
//! on the right, with a subtle horizontal divider between attention rows and other rows. The
//! primary line is bold when the agent needs the user. The row of the space on screen and
//! the row of the focused agent pane of the window have the selection colour.
//!
//! The core decides when the sidebar shows (`Workspace::sidebar_shown`: two or more spaces,
//! or the override of `toggle_sidebar`). A click on a space row shows its space. The context
//! menu of a space row has Rename Space, Move Up, Move Down and Close Space (the window
//! actions `space-rename`, `space-move-up`, `space-move-down` and `space-close`). A drag of a
//! space row changes the order of the spaces. A tab that the user drops on a space row moves
//! to that space ([`SpaceDrop`]). A click on an agent row gives the focus to its pane, also in
//! another space or window, and a click on a heading row shows its space. The context menu of
//! an agent row moves its tab to another space or machine (`PyTTYWindow::agent_menu`). The rows
//! do not take the keyboard focus: it stays in the terminal.
//!
//! The sort label at the right of the `agents` heading shows the order of the agents list of
//! the window (`Workspace::agents_sort`); a click changes it (`toggle_agents_sort`).
//!
//! A drag of the line at the right edge of the sidebar (the grip) changes its width. The core
//! keeps the width of each window (`Workspace::set_sidebar_width`), in its limits, and the
//! session saves it. [`SidebarSplit`] puts the sidebar, the panes and the grip in the window.
//! A drag of the divider between the two lists moves it ([`SidebarLists`]); the core keeps
//! its place for each window (`Workspace::set_sidebar_split`).
//!
//! Navigation mode (`navigate_sidebar`, ADR 0032) is in the core: the core gets its keys and
//! keeps its selection (`Workspace::sidebar_navigation`). The sidebar draws the selected row
//! with a frame and tells it to the screen reader, which does not read the selection of a
//! list that has no keyboard focus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use pytty_core::{
    AgentIcon, AgentPaneRow, AgentPaneState, AgentsHeading, AgentsListRow, AgentsSort, Direction,
    MachineLink, MachineRow, PaneId, ProjectIcon, SIDEBAR_WIDTH_MIN, SidebarItem,
    SidebarNavigation, SpaceId, TabId, WindowId, Workspace,
};

use super::app::{PyTTYApplication, with_ws};
use super::sidebar_lists::{Section, SidebarLists};
use super::sidebar_look::{icon_class, state_class};
use super::sidebar_split::SidebarSplit;
use super::tab::TabContent;
use super::window::{
    PyTTYWindow, SingleTabDrag, transfer_single_tab_to_space, transfer_single_tab_to_target,
};

/// The CSS class of the row that navigation mode selects (the frame of `app.rs`).
const NAVIGATION_CLASS: &str = "pytty-navigation";
/// The CSS class of text of less importance: the dim colour of the sidebar.
const DIM_CLASS: &str = "pytty-dim";
/// The CSS class of bold text: the headings, and the primary line of an agent row that needs
/// the user.
const BOLD_CLASS: &str = "pytty-bold";
/// The CSS class on the agents list while it shows in `priority` order.
const PRIORITY_CLASS: &str = "pytty-agents-priority";
/// The CSS class on a grouped agent row that shows a second wrapped title line.
const MULTILINE_CLASS: &str = "pytty-agent-multiline";
/// The CSS class on the secondary metadata line of a 2-line `priority` agent row.
const AGENT_META_CLASS: &str = "pytty-agent-meta";
/// The CSS class on the right-aligned program label of a 1-line `priority` agent row.
const AGENT_PROGRAM_CLASS: &str = "pytty-agent-program";
/// The CSS class on the 1 px horizontal divider between attention and non-attention rows.
const TIER_SEPARATOR_CLASS: &str = "pytty-tier-separator";

/// The CSS class of the icon of a row; its size follows the font of the sidebar.
const ICON_CLASS: &str = "pytty-row-icon";
/// The CSS class of the lists while a drag is over them.
const DRAGGING_CLASS: &str = "pytty-dragging";
/// The CSS class of a row that does not take what the user drags.
const REFUSES_CLASS: &str = "pytty-drop-refuses";
/// The CSS class of the picture of a dragged row.
const DRAG_LABEL_CLASS: &str = "pytty-drag-label";

/// What a drop on the row under the pointer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropPlace {
    /// It goes into the space or to the machine of the row: the whole row has the accent
    /// colour.
    Into,
    /// It takes the place above the row: a line at the top edge.
    Before,
    /// It takes the place below the row: a line at the bottom edge.
    After,
}

impl DropPlace {
    const ALL: [Self; 3] = [Self::Into, Self::Before, Self::After];

    fn class(self) -> &'static str {
        match self {
            Self::Into => "pytty-drop-into",
            Self::Before => "pytty-drop-before",
            Self::After => "pytty-drop-after",
        }
    }

    /// Where a row that moves from index `from` of a list lands with a drop on row `to`: it
    /// takes the index of that row. `from` is none when it comes from another list.
    fn reorder(from: Option<usize>, to: usize) -> Self {
        if from.is_some_and(|from| from < to) {
            Self::After
        } else {
            Self::Before
        }
    }
}

/// A tab that the user dropped on a space row, until its page lands in a tab view
/// ([`PyTTYApplication::space_drop`]).
///
/// libadwaita detaches the page at the start of the drag, and the public API cannot attach
/// it again. After a drop that the row accepts, libadwaita asks the tab view where the drag
/// started for the view of a new window (`create-window`). The window gives it the view of
/// the space of the drop, or the view where the drag started for a drop that does not move
/// the tab (`window.rs`, `drop_view`). A drop that the row refuses would open a new window,
/// so the row accepts each tab.
#[derive(Clone, Copy, Debug)]
pub enum SpaceDropTarget {
    Space(SpaceId),
    Tab(TabId),
    /// The side of a pane of another tab: the tab becomes a split there. Its page goes back to
    /// the view where the drag started, and closes.
    Pane(PaneId, Direction),
}

#[derive(Clone, Debug)]
pub struct SpaceDrop {
    pub page: adw::TabPage,
    /// The target space or tab slot, when the tab can move there
    /// (`Workspace::move_tab_to_space_unavailable` / `Workspace::can_reorder_tab_to_tab`).
    pub to: Option<SpaceDropTarget>,
    /// The app moves the page itself (`transfer_page`), with no drag: the start of that
    /// transfer does not forget the drop.
    pub transfer: bool,
}

/// The content of the drag of a space row: the id of its space. It is a type of its own, so
/// that no other drop target takes it (a terminal takes text).
#[derive(Clone, Copy, Debug, glib::Boxed)]
#[boxed_type(name = "PyTTYSpaceDrag")]
struct SpaceDrag(u64);

/// The content of the drag of a non-pinned agent row: the id of its tab.
#[derive(Clone, Copy, Debug, glib::Boxed)]
#[boxed_type(name = "PyTTYAgentTabDrag")]
pub(super) struct AgentTabDrag(u64);

/// The widgets of one row.
struct Row {
    row: gtk::ListBoxRow,
    status: StateSymbol,
    number: gtk::Label,
    /// The favicon of the project.
    icon: gtk::Image,
    name: gtk::Label,
    /// The accessible label of the row.
    label: RefCell<String>,
    /// Cached row data to skip redundant GTK updates.
    data: RefCell<Option<RowData>>,
}

/// The widgets of one row of the machines list.
struct MachineWidgets {
    row: gtk::ListBoxRow,
    status: StateSymbol,
    name: gtk::Label,
    /// The connection in words, when there is something to say.
    link: gtk::Label,
    /// The accessible label of the row.
    label: RefCell<String>,
    /// Cached row data to skip redundant GTK updates.
    data: RefCell<Option<MachineRow>>,
}

/// The machines list above the spaces list.
struct Machines {
    /// The heading, the list and the line below it.
    root: gtk::Box,
    list: gtk::ListBox,
    rows: RefCell<Vec<MachineWidgets>>,
    /// The machine of each row, in the order of the rows; the click reads it.
    machines: Rc<RefCell<Vec<Option<String>>>>,
}

/// What a row shows: the data of a space as plain values.
#[derive(Clone, Debug, PartialEq)]
pub struct RowData {
    pub space: SpaceId,
    pub number: usize,
    pub name: String,
    /// The state of the space from the core (`Workspace::space_state`).
    pub status: Option<AgentPaneState>,
    pub icon: Option<Arc<ProjectIcon>>,
    /// A row of the list has an icon: the rows with none keep its place empty, so that the
    /// names align.
    pub icon_column: bool,
}

/// The widgets of one row of the agents list.
struct AgentRow {
    row: gtk::ListBoxRow,
    state: StateSymbol,
    /// The icon of the agent program; hidden on a heading row.
    icon: gtk::Image,
    shown_icon: Cell<Option<AgentIcon>>,
    /// The primary line: `<heading> · <subtitle>` in `grouped` (the suffix is dim and
    /// non-bold via Pango attributes), the wrapped task title on a 2-line `priority` row,
    /// the compact location on a 1-line `priority` row, or the title of a heading row.
    heading: gtk::Label,
    /// The right-aligned dim program subtitle on a 1-line `priority` row; hidden otherwise.
    program: gtk::Label,
    /// The secondary line: the wrapped task title in `grouped`, or the single-line dim
    /// `<location> · <subtitle>` metadata on a 2-line `priority` row; hidden otherwise.
    title: gtk::Label,
    /// The accessible label of the row (debug scripts read it).
    label: RefCell<String>,
    /// Cached row data and `priority` mode to skip redundant GTK/`pango::AttrList` updates.
    data: RefCell<Option<(AgentsListRow, bool)>>,
}

/// The state symbol at the start of a row, in the colour of the state. Its column is one
/// cell and one cell of space wide, also with no state, so that the names of all rows align.
struct StateSymbol {
    label: gtk::Label,
    state: Cell<Option<AgentPaneState>>,
}

impl StateSymbol {
    fn new() -> Self {
        let label = gtk::Label::builder()
            .width_chars(2)
            .xalign(0.0)
            .valign(gtk::Align::Start)
            .build();
        // The accessible label of the row has the state in words.
        label.update_state(&[gtk::accessible::State::Hidden(true)]);
        Self {
            label,
            state: Cell::default(),
        }
    }

    /// Shows the symbol of `state`, only when it changed: the rows are filled again at each
    /// title change.
    fn set(&self, state: Option<AgentPaneState>) {
        let before = self.state.replace(state);
        if before == state {
            return;
        }
        if let Some(before) = before {
            self.label.remove_css_class(&state_class(before));
        }
        if let Some(state) = state {
            self.label.add_css_class(&state_class(state));
        }
        self.label
            .set_label(state.map_or("", AgentPaneState::symbol));
    }
}

/// ` (<state id>)` and `, bold` in the brackets for bold text, or nothing (debug scripts).
fn debug_marks(state: Option<AgentPaneState>, bold: bool) -> String {
    let mut marks: Vec<&str> = state.map(AgentPaneState::id).into_iter().collect();
    if bold {
        marks.push("bold");
    }
    if marks.is_empty() {
        String::new()
    } else {
        format!(" ({})", marks.join(", "))
    }
}

/// Where a click on a row of the agents list goes.
#[derive(Clone, Copy)]
enum Target {
    Pane {
        pane: PaneId,
        tab: Option<TabId>,
    },
    /// A heading row: its space, none for the heading of the pinned panes.
    Space(Option<SpaceId>),
}

/// The agents list below the spaces list.
struct Agents {
    list: gtk::ListBox,
    rows: RefCell<Vec<AgentRow>>,
    /// The target of each row, in the order of the rows; the click reads it.
    targets: Rc<RefCell<Vec<Target>>>,
    /// The state of each row (`None` for a heading row), for the priority tier divider.
    states: Rc<RefCell<Vec<Option<AgentPaneState>>>>,
    /// Whether the list currently shows in `priority` order.
    priority: Rc<Cell<bool>>,
    /// Index of the row that currently shows the priority tier divider, if any.
    tier_divider: Cell<Option<usize>>,
}

pub struct Sidebar {
    /// The sidebar, the panes of the window and the grip between them.
    pub body: SidebarSplit,
    /// The sidebar and the separator at its right edge.
    root: gtk::Box,
    /// The grab area over the separator; a drag changes the width of the sidebar.
    grip: gtk::Box,
    /// The grab area over the divider between the lists; a drag moves the divider.
    divider_grip: gtk::Box,
    machines: Machines,
    list: gtk::ListBox,
    /// The context menu of a row; it gets the menu of the row at each right click.
    menu: gtk::PopoverMenu,
    rows: RefCell<Vec<Row>>,
    /// The space of each row, in the order of the rows; the click and the context menu
    /// read it.
    spaces: Rc<RefCell<Vec<SpaceId>>>,
    agents: Agents,
    /// The `spaces_revision` of the spaces list that shows.
    spaces_revision: Cell<Option<u64>>,
    /// The `agent_panes_revision` of the agents/machines rows that show.
    revision: Cell<Option<u64>>,
    /// The two lists, each in its scrolled window, and the divider between them.
    lists: SidebarLists,
    /// The heading of the agents list (debug scripts drag a row to it).
    agents_heading: gtk::Label,
    /// The sort label at the right of the agents heading: the order of the agents list of
    /// the window. A click changes it (`toggle_agents_sort`).
    sort: gtk::Button,
    /// The text of `sort`.
    sort_text: gtk::Label,
    /// The selection of navigation mode that the sidebar draws. `None` while the mode is
    /// off.
    navigation: Cell<Option<SidebarItem>>,
    /// The row that currently has `NAVIGATION_CLASS`, if any.
    nav_row: glib::WeakRef<gtk::ListBoxRow>,
    /// The last text that the screen reader got for the selection (debug scripts).
    announced: RefCell<String>,
}

impl Sidebar {
    /// The sidebar of a window, with `panes` (the terminal area) next to it in `body`.
    pub fn new(panes: &impl IsA<gtk::Widget>) -> Self {
        let machines = Machines::new();
        let heading = section_heading("spaces");
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .focusable(false)
            .build();
        list.update_property(&[gtk::accessible::Property::Label("Spaces")]);
        let agents = Agents::new();
        let agents_heading = section_heading("agents");
        agents_heading.set_hexpand(true);
        // In a narrow sidebar with a large font the text gets an ellipsis, so the label
        // does not make the sidebar wider than its minimum.
        let sort_text = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let sort = sort_label(&sort_text);
        let agents_header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        agents_header.append(&agents_heading);
        agents_header.append(&sort);
        let divider_grip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        divider_grip.set_cursor_from_name(Some("row-resize"));
        let lists = SidebarLists::new(
            machines.root.upcast_ref(),
            Section::new(&heading, &list),
            Section::new(&agents_header, &agents.list),
            divider_grip.upcast_ref(),
        );
        lists.set_width_request(SIDEBAR_WIDTH_MIN as i32);
        lists.set_hexpand(true);
        divider_grip.add_controller(divider_drag());
        divider_grip.add_controller(divider_reset());
        // Left to right also in a right-to-left locale: `SidebarSplit` keeps the sidebar at
        // the left, so the separator and the grip are at its right edge.
        let root = gtk::Box::builder()
            .css_classes(["pytty-sidebar"])
            .visible(false)
            .build();
        root.set_direction(gtk::TextDirection::Ltr);
        root.append(&lists);
        root.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let menu = gtk::PopoverMenu::builder()
            .has_arrow(false)
            .halign(gtk::Align::Start)
            .build();
        menu.set_parent(&root);

        let spaces = Rc::new(RefCell::new(Vec::<SpaceId>::new()));
        list.connect_row_activated(glib::clone!(
            #[strong]
            spaces,
            move |_, row| {
                let Some(space) = usize::try_from(row.index())
                    .ok()
                    .and_then(|i| spaces.borrow().get(i).copied())
                else {
                    return;
                };
                with_ws(Workspace::end_sidebar_navigation);
                select(space);
            }
        ));
        let menu_click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        menu_click.connect_pressed(glib::clone!(
            #[strong]
            spaces,
            #[strong]
            menu,
            move |gesture, _, x, y| {
                let Some(list) = gesture.widget().and_downcast::<gtk::ListBox>() else {
                    return;
                };
                let space = list
                    .row_at_y(y as i32)
                    .and_then(|row| usize::try_from(row.index()).ok())
                    .and_then(|i| spaces.borrow().get(i).copied());
                if let Some(space) = space {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    show_menu(&menu, &list, space, x, y);
                }
            }
        ));
        list.add_controller(menu_click);
        let agent_menu_click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        agent_menu_click.connect_pressed(glib::clone!(
            #[strong(rename_to = targets)]
            agents.targets,
            #[strong]
            menu,
            move |gesture, _, x, y| {
                let Some(list) = gesture.widget().and_downcast::<gtk::ListBox>() else {
                    return;
                };
                let target = list
                    .row_at_y(y as i32)
                    .and_then(|row| usize::try_from(row.index()).ok())
                    .and_then(|i| targets.borrow().get(i).copied());
                if let Some(model) = target.and_then(|target| agent_menu(&list, target)) {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    pop_up(&menu, &list, &model, x, y);
                }
            }
        ));
        agents.list.add_controller(agent_menu_click);
        list.add_controller(drag_source(&spaces));
        agents
            .list
            .add_controller(agent_drag_source(&agents.targets));
        lists.add_controller(drop_target(
            &machines,
            &spaces,
            &list,
            &agents.list,
            &agents.targets,
            &agents.priority,
        ));
        let grip = gtk::Box::builder().visible(false).build();
        grip.set_cursor_from_name(Some("col-resize"));
        grip.add_controller(width_drag(&lists));
        let body = SidebarSplit::new(root.upcast_ref(), panes.upcast_ref(), grip.upcast_ref());
        Self {
            body,
            root,
            grip,
            divider_grip,
            machines,
            list,
            menu,
            rows: RefCell::default(),
            spaces,
            agents,
            spaces_revision: Cell::default(),
            revision: Cell::default(),
            lists,
            agents_heading,
            sort,
            sort_text,
            navigation: Cell::default(),
            nav_row: glib::WeakRef::new(),
            announced: RefCell::default(),
        }
    }

    /// Shows or hides the sidebar of `window` as the core says, tracking `spaces_revision`
    /// separately from `agent_panes_revision`. It never asks the PTY.
    pub fn refresh(&self, window: WindowId) {
        let (shown, width, split, sort, spaces_rev, agent_rev, focused) = with_ws(|ws| {
            let (width, split) = (ws.sidebar_width(window), ws.sidebar_split(window));
            (
                ws.sidebar_shown(window),
                width,
                split,
                ws.agents_sort(window),
                ws.spaces_revision(),
                ws.agent_panes_revision(),
                ws.focused_pane(window),
            )
        });
        self.root.set_visible(shown);
        self.grip.set_visible(shown);
        if !shown {
            // A hidden sidebar does not follow the lists: it reads them when it shows.
            self.spaces_revision.set(None);
            self.revision.set(None);
            self.draw_navigation(None);
            return;
        }
        self.body.set_list_width(width as i32);
        self.lists.set_share(split);
        if self.sort_text.label() != sort.label() {
            self.sort_text.set_label(sort.label());
            // The text can show only as "…" in a narrow sidebar.
            self.sort
                .set_tooltip_text(Some(&format!("Order of agents: {}", sort.label())));
            // After the tooltip, which GTK also gives as the description.
            self.sort
                .update_property(&[gtk::accessible::Property::Description(sort.label())]);
        }
        if self.spaces_revision.get() != Some(spaces_rev) {
            self.spaces_revision.set(Some(spaces_rev));
            self.update(window);
        } else if self.revision.get() != Some(agent_rev) {
            self.update_statuses(window);
        }
        if self.revision.get() != Some(agent_rev) {
            self.revision.set(Some(agent_rev));
            self.machines.update(window);
            self.agents.update(window, sort);
        }
        self.agents.select(focused);
        self.draw_navigation(with_ws(|ws| ws.sidebar_navigation(window)));
    }

    /// Scrolls the agents list to its highlighted row after the next refresh and its layout:
    /// the selected tab moved, and its row with it.
    pub fn follow_selected_agent(&self) {
        let shown = Cell::new(false);
        let list = self.agents.list.clone();
        self.lists.add_tick_callback(move |lists, _| {
            // Ticks come before the layout of their frame.
            if !shown.replace(true) {
                return glib::ControlFlow::Continue;
            }
            if let Some(row) = list.selected_row() {
                lists.scroll_to(&row);
            }
            glib::ControlFlow::Break
        });
    }

    /// The width of the lists as the sidebar shows them (debug scripts): `None` while it is
    /// hidden.
    pub fn debug_width(&self) -> Option<i32> {
        self.root.get_visible().then(|| self.lists.width())
    }

    /// The font family that Pango uses for the text of the sidebar, the size of that text
    /// in logical pixels, and the colour of the sidebar at its bottom left corner, below
    /// the lists (debug scripts): `None` while it is hidden.
    pub fn debug_look(&self) -> Option<(String, f64, String)> {
        if !self.root.is_mapped() {
            return None;
        }
        let context = self.list.pango_context();
        let description = context.font_description()?;
        let font = context.load_font(&description)?;
        let family = font.describe().family()?.to_string();
        // GTK gives a CSS font size to Pango as an absolute size.
        let size = f64::from(description.size()) / f64::from(gtk::pango::SCALE);
        let paintable = gtk::WidgetPaintable::new(Some(&self.root));
        let snapshot = gtk::Snapshot::new();
        let (width, height) = (self.root.width(), self.root.height());
        paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
        let texture = self
            .root
            .native()?
            .renderer()?
            .render_texture(snapshot.to_node()?, None);
        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = downloader.download_bytes();
        let at = (texture.height() as usize - 2) * stride + 4;
        let [r, g, b] = [bytes[at], bytes[at + 1], bytes[at + 2]];
        Some((family, size, format!("#{r:02x}{g:02x}{b:02x}")))
    }

    /// The text of the sort label (debug scripts): `None` while the sidebar is hidden.
    pub fn debug_sort(&self) -> Option<String> {
        self.root.is_mapped().then(|| self.sort_text.label().into())
    }

    /// The sort label, for a click of a debug script.
    pub fn debug_sort_label(&self) -> &gtk::Button {
        &self.sort
    }

    /// The grip over the edge of the sidebar, for a drag of a debug script.
    pub fn debug_grip(&self) -> &gtk::Box {
        &self.grip
    }

    /// The grip over the divider between the lists, for a drag of a debug script.
    pub fn debug_divider_grip(&self) -> &gtk::Box {
        &self.divider_grip
    }

    /// The rows in view in each list and the place of the divider
    /// ([`SidebarLists::debug_state`]): `None` while the sidebar is hidden.
    pub fn debug_divider(&self) -> Option<String> {
        self.root.is_mapped().then(|| self.lists.debug_state())
    }

    /// Whether row `number` (from 1) of the spaces list, or of the agents list with
    /// `agents`, shows complete in the scrolled window of its list (debug scripts).
    pub fn debug_row_in_view(&self, agents: bool, number: usize) -> bool {
        let i = number.wrapping_sub(1);
        let row = match agents {
            false => self.rows.borrow().get(i).map(|r| r.row.clone()),
            true => self.agents.rows.borrow().get(i).map(|r| r.row.clone()),
        };
        row.is_some_and(|row| self.lists.debug_shows(&row))
    }

    /// Draws the selection of navigation mode, and tells each newly selected item to the
    /// screen reader: the accessible label of its row, after a hint at the start of the mode.
    fn draw_navigation(&self, navigation: Option<SidebarNavigation>) {
        if navigation.is_none() && self.navigation.get().is_none() {
            return;
        }
        let selected = navigation.and_then(|n| match n.item {
            SidebarItem::Machine(_) => self
                .machines
                .rows
                .borrow()
                .get(n.row)
                .map(|r| (r.row.clone(), r.label.borrow().clone())),
            SidebarItem::Space(_) => self
                .rows
                .borrow()
                .get(n.row)
                .map(|r| (r.row.clone(), r.label.borrow().clone())),
            SidebarItem::AgentPane(_) => self
                .agents
                .rows
                .borrow()
                .get(n.row)
                .map(|r| (r.row.clone(), r.label.borrow().clone())),
        });
        let prev_row = self.nav_row.upgrade();
        let next_row = selected.as_ref().map(|(row, _)| row);
        if prev_row.as_ref() != next_row {
            if let Some(prev) = prev_row {
                prev.remove_css_class(NAVIGATION_CLASS);
            }
            if let Some(next) = next_row {
                next.add_css_class(NAVIGATION_CLASS);
            }
            self.nav_row.set(next_row);
        }
        let (Some(navigation), Some((row, label))) = (navigation, selected) else {
            self.navigation.replace(None);
            return;
        };
        // Only a new item: the label of a row changes with the title of its tab, and the
        // screen reader must not read the same row again at each change.
        let before = self.navigation.replace(Some(navigation.item));
        if before == Some(navigation.item) {
            return;
        }
        let text = match before {
            Some(_) => label,
            None => format!("Navigate the sidebar: {label}. Enter goes there, Escape goes back"),
        };
        self.lists.scroll_to(&row);
        row.announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
        self.announced.replace(text);
    }

    /// The selection of navigation mode as the sidebar draws it (debug scripts): `space N`,
    /// `machine N` or `agent N` (rows from 1) and the text of the screen reader, or `none`.
    pub fn debug_navigation(&self) -> String {
        let rows = self.rows.borrow();
        let agent_rows = self.agents.rows.borrow();
        let framed = |row: &gtk::ListBoxRow| row.has_css_class(NAVIGATION_CLASS);
        let space = rows.iter().position(|r| framed(&r.row));
        let agent = agent_rows.iter().position(|r| framed(&r.row));
        let machine_rows = self.machines.rows.borrow();
        let machine = machine_rows.iter().position(|r| framed(&r.row));
        let text = self.announced.borrow().clone();
        if let (Some(n), None, None) = (machine, space, agent) {
            return format!("machine {}: {text}", n + 1);
        }
        match (space, agent) {
            (Some(n), None) => format!("space {}: {text}", n + 1),
            (None, Some(n)) => format!("agent {}: {text}", n + 1),
            (None, None) => "none".to_owned(),
            _ => "two rows".to_owned(),
        }
    }

    /// The rows of the machines list as it shows them (debug scripts), the machine on screen in
    /// brackets: `None` while it is hidden.
    pub fn debug_machines(&self) -> Option<String> {
        if !self.machines.root.is_mapped() {
            return None;
        }
        let selected = self.machines.list.selected_row();
        let rows = self.machines.rows.borrow();
        let texts: Vec<String> = rows
            .iter()
            .map(|r| {
                let link = r.link.label();
                let link = if link.is_empty() {
                    String::new()
                } else {
                    format!(" {link}")
                };
                let marks = debug_marks(r.status.state.get(), false);
                let text = format!("{}{link}{marks}", r.name.label());
                if selected.as_ref() == Some(&r.row) {
                    format!("[{text}]")
                } else {
                    text
                }
            })
            .collect();
        Some(texts.join("|"))
    }

    /// Clicks row `number` (from 1) of the machines list, for a debug script.
    pub fn debug_machine_activate(&self, number: usize) -> bool {
        // Not borrowed while the click runs: it reads the rows again.
        let row = number
            .checked_sub(1)
            .and_then(|i| Some(self.machines.rows.borrow().get(i)?.row.clone()));
        row.is_some_and(|row| row.activate())
    }

    /// The rows as the sidebar shows them (debug scripts): `None` while it is hidden.
    pub fn debug_rows(&self) -> Option<(Vec<String>, Option<usize>)> {
        if !self.root.get_visible() {
            return None;
        }
        let rows = self.rows.borrow();
        let texts = rows
            .iter()
            .map(|r| {
                format!(
                    "{} {}{}",
                    r.number.label(),
                    r.name.label(),
                    debug_marks(r.status.state.get(), false)
                )
            })
            .collect();
        let selected = self
            .list
            .selected_row()
            .and_then(|row| usize::try_from(row.index()).ok());
        Some((texts, selected))
    }

    /// The row of space `number` (from 1), for a click of a debug script.
    pub fn debug_activate(&self, number: usize) -> bool {
        // Not borrowed while the click runs: it reads the rows again.
        let row = number
            .checked_sub(1)
            .and_then(|i| Some(self.rows.borrow().get(i)?.row.clone()));
        row.is_some_and(|row| row.activate())
    }

    /// Opens the context menu of the row of space `number` (from 1), or with `item` runs
    /// the action of its item with this label, for a debug script.
    pub fn debug_menu(&self, number: usize, item: Option<&str>) -> bool {
        // Not borrowed while an item runs: Close Space reads the rows again.
        let Some((row, space)) = number.checked_sub(1).and_then(|i| {
            let row = self.rows.borrow().get(i)?.row.clone();
            Some((row, *self.spaces.borrow().get(i)?))
        }) else {
            return false;
        };
        if let Some(label) = item {
            enable_moves(&self.list, space);
            return activate_item(&self.list, row_menu(space).upcast_ref(), label);
        }
        let Some(bounds) = row.compute_bounds(&self.list) else {
            return false;
        };
        let y = bounds.y() + bounds.height() / 2.0;
        show_menu(&self.menu, &self.list, space, 40.0, f64::from(y));
        true
    }

    /// The rows of the agents list as it shows them and the index of the highlighted row
    /// (debug scripts): a heading row as `# <title>`; in `grouped`, an agent row as
    /// `<heading> · <subtitle> (<state id>)` or `<heading> · <subtitle> / <title> (<state id>)`;
    /// in `priority`, a 2-line row as `<task title> / <location> · <subtitle> (<state id>)` and
    /// a 1-line row as `<location> · <subtitle> (<state id>)`, with `, bold` after the state id
    /// when the primary line is bold. `None` while the sidebar is hidden.
    pub fn debug_agent_rows(&self) -> Option<(Vec<String>, Option<usize>)> {
        if !self.root.get_visible() {
            return None;
        }
        let rows = self.agents.rows.borrow();
        let targets = self.agents.targets.borrow();
        let texts = rows
            .iter()
            .zip(targets.iter())
            .map(|(r, target)| {
                if let Target::Space(_) = target {
                    return format!("# {}", r.heading.label());
                }
                let marks = debug_marks(r.state.state.get(), r.heading.has_css_class(BOLD_CLASS));
                let first = if r.program.get_visible() {
                    format!("{} \u{b7} {}", r.heading.label(), r.program.label())
                } else {
                    r.heading.label().into()
                };
                if r.title.get_visible() {
                    format!("{first} / {}{marks}", r.title.label())
                } else {
                    format!("{first}{marks}")
                }
            })
            .collect();
        let selected = self
            .agents
            .list
            .selected_row()
            .and_then(|row| usize::try_from(row.index()).ok());
        Some((texts, selected))
    }

    /// The accessible label of row `number` (from 1) of the agents list (debug scripts).
    pub fn debug_agent_label(&self, number: usize) -> Option<String> {
        let rows = self.agents.rows.borrow();
        Some(rows.get(number.checked_sub(1)?)?.label.borrow().clone())
    }

    /// Clicks row `number` (from 1) of the agents list, for a debug script.
    pub fn debug_agent_activate(&self, number: usize) -> bool {
        // Not borrowed while the click runs: it reads the rows again.
        let row = number
            .checked_sub(1)
            .and_then(|i| Some(self.agents.rows.borrow().get(i)?.row.clone()));
        row.is_some_and(|row| row.activate())
    }

    /// Opens the context menu of row `number` (from 1) of the agents list, or with `item` runs
    /// the item of its submenus with this label, for a debug script.
    pub fn debug_agent_menu(&self, number: usize, item: Option<&str>) -> bool {
        let Some((model, row)) = self.debug_agent_model(number) else {
            return false;
        };
        let list = &self.agents.list;
        if let Some(label) = item {
            return (0..model.n_items())
                .filter_map(|i| model.item_link(i, gio::MENU_LINK_SUBMENU))
                .any(|submenu| activate_item(list, &submenu, label));
        }
        let Some(bounds) = row.compute_bounds(list) else {
            return false;
        };
        let y = bounds.y() + bounds.height() / 2.0;
        pop_up(&self.menu, list, &model, 40.0, f64::from(y));
        true
    }

    /// The submenus of the context menu of row `number` (from 1) of the agents list, each as
    /// `<label>: <items>` with a dimmed item in brackets (debug scripts).
    pub fn debug_agent_menu_items(&self, number: usize) -> Vec<String> {
        let Some((model, _)) = self.debug_agent_model(number) else {
            return vec!["none".to_owned()];
        };
        (0..model.n_items())
            .filter_map(|i| {
                let submenu = model.item_link(i, gio::MENU_LINK_SUBMENU)?;
                let label = model.item_attribute_value(i, "label", None)?;
                let label = label.get::<String>()?.replace('_', "");
                let items = item_labels(&self.agents.list, &submenu).join(", ");
                Some(format!("{label}: {items}"))
            })
            .collect()
    }

    fn debug_agent_model(&self, number: usize) -> Option<(gio::Menu, gtk::ListBoxRow)> {
        let i = number.checked_sub(1)?;
        let target = self.agents.targets.borrow().get(i).copied()?;
        let row = self.agents.rows.borrow().get(i)?.row.clone();
        Some((agent_menu(&self.agents.list, target)?, row))
    }

    /// The items of the context menu of the row of space `number` (from 1), a dimmed item in
    /// brackets (debug scripts).
    pub fn debug_menu_items(&self, number: usize) -> Vec<String> {
        let spaces = self.spaces.borrow().clone();
        let Some(&space) = number.checked_sub(1).and_then(|i| spaces.get(i)) else {
            return Vec::new();
        };
        enable_moves(&self.list, space);
        item_labels(&self.list, row_menu(space).upcast_ref())
    }

    /// Whether the row of space `number` (from 1) takes a drop of `page`: the row highlights
    /// during the drag only then (debug scripts).
    pub fn debug_accepts(&self, page: &adw::TabPage, number: usize) -> bool {
        let space = number
            .checked_sub(1)
            .and_then(|i| self.spaces.borrow().get(i).copied());
        space.is_some_and(|space| accepts_drop(&page.to_value(), space))
    }

    /// The row of space `number` (from 1), or the heading of the agents list for `0`, for a
    /// drag of a debug script.
    pub fn debug_row(&self, number: usize) -> Option<gtk::Widget> {
        match number.checked_sub(1) {
            Some(i) => Some(self.rows.borrow().get(i)?.row.clone().upcast()),
            None => Some(self.agents_heading.clone().upcast()),
        }
    }

    /// Row `number` (from 1) of the machines list or of the agents list, for a drag of a debug
    /// script.
    pub fn debug_list_row(&self, machines: bool, number: usize) -> Option<gtk::Widget> {
        let list = if machines {
            &self.machines.list
        } else {
            &self.agents.list
        };
        let index = i32::try_from(number.checked_sub(1)?).ok()?;
        list.row_at_index(index).map(Cast::upcast)
    }

    /// The context menu while it is open (debug scripts).
    pub fn debug_open_menu(&self) -> Option<gtk::PopoverMenu> {
        Some(self.menu.clone()).filter(|m| m.is_mapped())
    }

    fn update(&self, window: WindowId) {
        let Some((data, active)) = with_ws(|ws| rows_of(ws, window)) else {
            return;
        };
        let mut rows = self.rows.borrow_mut();
        while rows.len() > data.len() {
            if let Some(row) = rows.pop() {
                self.list.remove(&row.row);
            }
        }
        while rows.len() < data.len() {
            let row = new_row();
            self.list.append(&row.row);
            rows.push(row);
        }
        for (row, data) in rows.iter().zip(&data) {
            fill_row(row, data);
        }
        *self.spaces.borrow_mut() = data.iter().map(|d| d.space).collect();
        match rows.get(active) {
            Some(row) => self.list.select_row(Some(&row.row)),
            None => self.list.unselect_all(),
        }
    }

    /// Updates only the status symbols of existing space rows when `agent_panes_revision`
    /// changed without `spaces_revision` changing.
    fn update_statuses(&self, window: WindowId) {
        let updates: Vec<(usize, RowData)> = {
            let spaces = self.spaces.borrow();
            let rows = self.rows.borrow();
            with_ws(|ws| {
                rows.iter()
                    .zip(spaces.iter())
                    .enumerate()
                    .filter_map(|(idx, (row, &space))| {
                        let status = ws.space_state(window, space);
                        let cached = row.data.borrow();
                        let data = cached.as_ref()?;
                        if data.status == status {
                            return None;
                        }
                        let mut updated = data.clone();
                        updated.status = status;
                        Some((idx, updated))
                    })
                    .collect()
            })
        };
        if updates.is_empty() {
            return;
        }
        let rows = self.rows.borrow();
        for (idx, data) in updates {
            if let Some(row) = rows.get(idx) {
                fill_row(row, &data);
            }
        }
    }
}

/// The point `x`, `y` of the widget of `drag` (a grip) in its parent `P`, and that parent.
/// GTK gives the points in the coordinates of the grip, and the grip moves with the line
/// under it.
fn drag_point<P: IsA<gtk::Widget>>(
    drag: &gtk::GestureDrag,
    x: f64,
    y: f64,
) -> Option<(graphene::Point, P)> {
    let grip = drag.widget()?;
    let parent = grip.parent().and_downcast::<P>()?;
    let point = graphene::Point::new(x as f32, y as f32);
    Some((grip.compute_point(&parent, &point)?, parent))
}

/// The point where the drag is now, in the parent `P` of its widget.
fn drag_now<P: IsA<gtk::Widget>>(
    drag: &gtk::GestureDrag,
    dx: f64,
    dy: f64,
) -> Option<(graphene::Point, P)> {
    let (x, y) = drag.start_point()?;
    drag_point(drag, x + dx, y + dy)
}

/// The core window of the window of `widget`.
fn window_of(widget: &impl IsA<gtk::Widget>) -> Option<WindowId> {
    widget.root().and_downcast::<PyTTYWindow>()?.id()
}

/// The drag of the grip: it moves the edge of the sidebar with the pointer and gives each
/// new width to the core, which puts it in its limits and saves it with the window. The
/// width leaves the panes at least `PANES_MIN_WIDTH` ([`SidebarSplit::fit`]).
fn width_drag(lists: &SidebarLists) -> gtk::GestureDrag {
    let drag = gtk::GestureDrag::new();
    // The pointer in the split minus the width of the lists, at the start.
    let grab = Rc::new(Cell::new(0.0));
    drag.connect_drag_begin(glib::clone!(
        #[weak]
        lists,
        #[strong]
        grab,
        move |drag, x, y| {
            if let Some((p, _)) = drag_point::<SidebarSplit>(drag, x, y) {
                grab.set(f64::from(p.x()) - f64::from(lists.width()));
            }
        }
    ));
    drag.connect_drag_update(glib::clone!(
        #[strong]
        grab,
        move |drag, dx, dy| {
            let Some((p, split)) = drag_now::<SidebarSplit>(drag, dx, dy) else {
                return;
            };
            let Some(window) = window_of(&split) else {
                return;
            };
            let width = split.fit((f64::from(p.x()) - grab.get()).round() as i32);
            let width = with_ws(|ws| {
                ws.set_sidebar_width(window, width as u32);
                ws.sidebar_width(window)
            });
            split.set_list_width(width as i32);
        }
    ));
    drag
}

/// The drag of the divider between the lists: it moves the divider with the pointer and
/// gives each new place to the core as a share of the height, which puts it in its limits
/// and saves it with the window. Each list keeps its heading and two rows
/// ([`SidebarLists::share_at`]). The divider moves only after the pointer moved the drag
/// threshold of GTK, so that a click does not fix its place.
fn divider_drag() -> gtk::GestureDrag {
    let drag = gtk::GestureDrag::new();
    // The pointer in the lists minus the place of the divider, at the start.
    let grab = Rc::new(Cell::new(0.0));
    let moving = Rc::new(Cell::new(false));
    drag.connect_drag_begin(glib::clone!(
        #[strong]
        grab,
        #[strong]
        moving,
        move |drag, x, y| {
            moving.set(false);
            if let Some((p, lists)) = drag_point::<SidebarLists>(drag, x, y) {
                grab.set(f64::from(p.y()) - f64::from(lists.divider()));
            }
        }
    ));
    drag.connect_drag_update(glib::clone!(
        #[strong]
        grab,
        move |drag, dx, dy| {
            if !moving.get() {
                let threshold = drag
                    .widget()
                    .map_or(8, |w| w.settings().gtk_dnd_drag_threshold());
                if dy.abs() < f64::from(threshold) {
                    return;
                }
                moving.set(true);
            }
            let Some((p, lists)) = drag_now::<SidebarLists>(drag, dx, dy) else {
                return;
            };
            let Some(window) = window_of(&lists) else {
                return;
            };
            let share = lists.share_at((f64::from(p.y()) - grab.get()).round() as i32);
            let share = with_ws(|ws| {
                ws.set_sidebar_split(window, Some(share));
                ws.sidebar_split(window)
            });
            lists.set_share(share);
        }
    ));
    drag
}

/// A double click on the divider puts it back to its place with no drag: some rows below the
/// last space row ([`SidebarLists::set_share`]).
fn divider_reset() -> gtk::GestureClick {
    let click = gtk::GestureClick::new();
    click.connect_released(|click, presses, _, _| {
        let lists = click.widget().and_then(|grip| grip.parent());
        let Some(lists) = lists.and_downcast::<SidebarLists>() else {
            return;
        };
        if let (2, Some(window)) = (presses, window_of(&lists)) {
            with_ws(|ws| ws.set_sidebar_split(window, None));
            lists.set_share(None);
        }
    });
    click
}

/// The rows of the spaces list of `window`, the spaces of the machine on screen, and the index
/// of the space on screen.
pub fn rows_of(ws: &Workspace, window: WindowId) -> Option<(Vec<RowData>, usize)> {
    let all = ws.spaces(window)?;
    let shown = all.spaces.get(all.active_space)?;
    let here = || (all.spaces.iter()).filter(|space| space.machine == shown.machine);
    let icon_column = here().any(|space| space.icon.is_some());
    let rows = here()
        .map(|space| RowData {
            space: space.id,
            number: space.number,
            name: space.name.clone(),
            status: ws.space_state(window, space.id),
            icon: space.icon.clone(),
            icon_column,
        })
        .collect();
    Some((rows, shown.number - 1))
}

fn new_row() -> Row {
    let status = StateSymbol::new();
    // The number and one cell of space.
    let number = gtk::Label::builder()
        .width_chars(2)
        .xalign(0.0)
        .css_classes([DIM_CLASS])
        .build();
    let icon = row_icon();
    let name = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content.append(&status.label);
    content.append(&number);
    content.append(&icon);
    content.append(&name);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .focusable(false)
        .build();
    Row {
        row,
        status,
        number,
        icon,
        name,
        label: RefCell::default(),
        data: RefCell::default(),
    }
}

/// An empty icon of a row. The text of the row says what it means, so a screen reader skips
/// it.
fn row_icon() -> gtk::Image {
    let icon = gtk::Image::builder()
        .css_classes([ICON_CLASS])
        .valign(gtk::Align::Start)
        .visible(false)
        .build();
    icon.update_state(&[gtk::accessible::State::Hidden(true)]);
    icon
}

/// The picture of `icon` for GTK, in the CSS colour of its widget: GTK does not give that
/// colour to `currentColor`, but to a paint server of its own.
fn agent_paintable(icon: AgentIcon) -> gtk::Svg {
    let svg = icon
        .svg()
        .replace("currentColor", "url(#gpa:foreground) black");
    gtk::Svg::from_bytes(&glib::Bytes::from_owned(svg))
}

/// The picture of `icon` for GTK.
fn project_paintable(icon: &ProjectIcon) -> gdk::Paintable {
    match icon {
        ProjectIcon::Svg(bytes) => gtk::Svg::from_bytes(&glib::Bytes::from(bytes)).upcast(),
        ProjectIcon::Pixels {
            width,
            height,
            rgba,
        } => gdk::MemoryTexture::new(
            *width as i32,
            *height as i32,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from(rgba),
            *width as usize * 4,
        )
        .upcast(),
    }
}

fn fill_row(row: &Row, data: &RowData) {
    if row.data.borrow().as_ref() == Some(data) {
        return;
    }
    let shown = row.data.borrow().as_ref().and_then(|d| d.icon.clone());
    if shown != data.icon {
        let paintable = data.icon.as_deref().map(project_paintable);
        row.icon.set_paintable(paintable.as_ref());
    }
    row.icon.set_visible(data.icon_column);
    row.data.replace(Some(data.clone()));
    // Only spaces 1 to 9 have a number: their shortcuts select them.
    let number = if data.number <= 9 {
        data.number.to_string()
    } else {
        String::new()
    };
    row.number.set_label(&number);
    row.name.set_label(&data.name);
    row.status.set(data.status);
    let tooltip = match data.status {
        Some(status) => format!("{}\n{}", data.name, status.title()),
        None => data.name.clone(),
    };
    row.row.set_tooltip_text(Some(&tooltip));
    let label = match data.status {
        Some(status) => format!("Space {}, {}, {}", data.number, data.name, status.title()),
        None => format!("Space {}, {}", data.number, data.name),
    };
    set_label(&row.row, &row.label, label);
}

impl Machines {
    fn new() -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .focusable(false)
            .build();
        list.update_property(&[gtk::accessible::Property::Label("Machines")]);
        let machines = Rc::new(RefCell::new(Vec::<Option<String>>::new()));
        list.connect_row_activated(glib::clone!(
            #[strong]
            machines,
            move |list, row| {
                let machine = usize::try_from(row.index())
                    .ok()
                    .and_then(|i| machines.borrow().get(i).cloned());
                if let (Some(machine), Some(window)) = (machine, window_of(list)) {
                    show_machine(window, machine.as_deref());
                }
            }
        ));
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .visible(false)
            .build();
        root.append(&section_heading("machines"));
        root.append(&list);
        let line = gtk::Separator::new(gtk::Orientation::Horizontal);
        line.set_margin_top(6);
        root.append(&line);
        Self {
            root,
            list,
            rows: RefCell::default(),
            machines,
        }
    }

    /// Reads the rows of the machines list of `window` again.
    fn update(&self, window: WindowId) {
        let data = with_ws(|ws| ws.machines(window));
        self.root.set_visible(!data.is_empty());
        let mut rows = self.rows.borrow_mut();
        while rows.len() > data.len() {
            if let Some(row) = rows.pop() {
                self.list.remove(&row.row);
            }
        }
        while rows.len() < data.len() {
            let row = new_machine_row();
            self.list.append(&row.row);
            rows.push(row);
        }
        let mut active = None;
        for (row, data) in rows.iter().zip(&data) {
            fill_machine_row(row, data);
            if data.active {
                active = Some(&row.row);
            }
        }
        // Also after a click on a machine that does not answer: GTK selected its row.
        self.list.select_row(active);
        *self.machines.borrow_mut() = data.into_iter().map(|d| d.machine).collect();
    }
}

fn new_machine_row() -> MachineWidgets {
    let status = StateSymbol::new();
    let name = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let link = gtk::Label::builder()
        .xalign(1.0)
        .css_classes([DIM_CLASS, AGENT_PROGRAM_CLASS])
        .build();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content.append(&status.label);
    content.append(&name);
    content.append(&link);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .focusable(false)
        .build();
    MachineWidgets {
        row,
        status,
        name,
        link,
        label: RefCell::default(),
        data: RefCell::default(),
    }
}

fn fill_machine_row(row: &MachineWidgets, data: &MachineRow) {
    if row.data.borrow().as_ref() == Some(data) {
        return;
    }
    row.data.replace(Some(data.clone()));
    row.name.set_label(&data.name);
    row.status.set(data.state);
    let (link, words) = match data.link {
        MachineLink::Here => ("", "This computer"),
        MachineLink::Connected => ("", "Connected"),
        MachineLink::Connecting => ("...", "Connecting"),
        MachineLink::Offline => ("offline", "Does not answer"),
        MachineLink::Refused => ("refused", "Refuses the connection"),
    };
    row.link.set_label(link);
    let there = matches!(data.link, MachineLink::Here | MachineLink::Connected);
    set_widget_class(&row.name, DIM_CLASS, !there);
    let state = data.state.map(AgentPaneState::title);
    let tooltip: Vec<&str> = [&*data.name, words]
        .into_iter()
        .chain(data.error.as_deref())
        .chain(state)
        .collect();
    row.row.set_tooltip_text(Some(&tooltip.join("\n")));
    set_label(
        &row.row,
        &row.label,
        format!("Machine {}", tooltip.join(", ")),
    );
}

/// A click on a row of the machines list: the window shows the space of the machine that it
/// showed last, or a new one, with the focus in its pane.
fn show_machine(window: WindowId, machine: Option<&str>) {
    with_ws(Workspace::end_sidebar_navigation);
    if let Err(err) = with_ws(|ws| ws.select_machine(window, machine)) {
        // The core sent the event that tells the user.
        glib::g_message!("pytty", "{err}");
    }
    if let Some(app) = PyTTYApplication::get() {
        app.pump();
        if let Some(win) = app.window(window) {
            // The selected row follows the machine on screen, also when nothing changed.
            win.sidebar().machines.update(window);
            win.focus_terminal();
        }
    }
}

impl Agents {
    fn new() -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .focusable(false)
            .build();
        list.update_property(&[gtk::accessible::Property::Label("Agents")]);
        list.set_placeholder(Some(
            &gtk::Label::builder()
                .label("no agents")
                .xalign(0.0)
                .valign(gtk::Align::Start)
                .margin_start(6)
                .css_classes([DIM_CLASS])
                .build(),
        ));
        let targets = Rc::new(RefCell::new(Vec::<Target>::new()));
        let states = Rc::new(RefCell::new(Vec::<Option<AgentPaneState>>::new()));
        let priority = Rc::new(Cell::new(false));
        list.set_header_func(glib::clone!(
            #[strong]
            states,
            #[strong]
            priority,
            move |row, before| {
                let show = before.is_some()
                    && usize::try_from(row.index())
                        .ok()
                        .is_some_and(|i| shows_tier_divider(priority.get(), &states.borrow(), i));
                if show {
                    if row.header().is_none() {
                        let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
                        sep.add_css_class(TIER_SEPARATOR_CLASS);
                        row.set_header(Some(&sep));
                    }
                } else if row.header().is_some() {
                    row.set_header(gtk::Widget::NONE);
                }
            }
        ));
        list.connect_row_activated(glib::clone!(
            #[strong]
            targets,
            move |_, row| {
                let target = usize::try_from(row.index())
                    .ok()
                    .and_then(|i| targets.borrow().get(i).copied());
                match target {
                    Some(Target::Pane { pane, .. }) => go_to(pane),
                    Some(Target::Space(Some(space))) => {
                        // The window of the space comes to the front, as for an agent row.
                        if let Some(pane) = with_ws(|ws| ws.space_pane(space)) {
                            go_to(pane);
                        }
                    }
                    Some(Target::Space(None)) | None => {}
                }
            }
        ));
        Self {
            list,
            rows: RefCell::default(),
            targets,
            states,
            priority,
            tier_divider: Cell::default(),
        }
    }

    /// Reads the rows of the agents list of `window` again (`[sidebar] agents_scope` and
    /// `agents_sort` decide them).
    fn update(&self, window: WindowId, sort: AgentsSort) {
        let is_priority = sort == AgentsSort::Priority;
        set_widget_class(&self.list, PRIORITY_CLASS, is_priority);
        self.priority.set(is_priority);
        let data = with_ws(|ws| ws.agents_list(window));
        let mut rows = self.rows.borrow_mut();
        while rows.len() > data.len() {
            if let Some(row) = rows.pop() {
                self.list.remove(&row.row);
            }
        }
        while rows.len() < data.len() {
            let row = new_agent_row();
            self.list.append(&row.row);
            rows.push(row);
        }
        for (row, data) in rows.iter().zip(&data) {
            match data {
                AgentsListRow::Agent(data) => fill_agent_row(row, data, is_priority),
                AgentsListRow::Heading(data) => fill_heading_row(row, data),
            }
        }
        *self.targets.borrow_mut() = data
            .iter()
            .map(|row| match row {
                AgentsListRow::Agent(row) => Target::Pane {
                    pane: row.pane,
                    tab: row.tab,
                },
                AgentsListRow::Heading(heading) => Target::Space(heading.space),
            })
            .collect();
        let new_states: Vec<Option<AgentPaneState>> = data
            .iter()
            .map(|row| match row {
                AgentsListRow::Agent(row) => Some(row.agent.state),
                AgentsListRow::Heading(_) => None,
            })
            .collect();
        let next_divider = tier_divider_index(is_priority, &new_states);
        *self.states.borrow_mut() = new_states;
        if self.tier_divider.replace(next_divider) != next_divider {
            self.list.invalidate_headers();
        }
    }

    /// Highlights the row of `focused` (the focused pane of the window), or clears the
    /// highlight when `focused` is not in the list.
    fn select(&self, focused: Option<PaneId>) {
        let rows = self.rows.borrow();
        let targets = self.targets.borrow();
        let want = focused_row_index(&targets, focused)
            .and_then(|i| rows.get(i))
            .map(|r| &r.row);
        if self.list.selected_row().as_ref() != want {
            match want {
                Some(row) => self.list.select_row(Some(row)),
                None => self.list.unselect_all(),
            }
        }
    }
}

/// Index of the row that gets the horizontal tier divider above it: only in `priority`
/// order, between the last attention row and the first non-attention row after it.
fn tier_divider_index(priority: bool, states: &[Option<AgentPaneState>]) -> Option<usize> {
    if !priority {
        return None;
    }
    let last_attention = states
        .iter()
        .rposition(|state| state.is_some_and(AgentPaneState::needs_attention))?;
    let next = last_attention + 1;
    states
        .get(next)
        .and_then(|s| *s)
        .is_some_and(|s| !s.needs_attention())
        .then_some(next)
}

/// Whether a horizontal tier divider shows above row `index`: only in `priority` order,
/// between the last attention row and the first non-attention row after it.
fn shows_tier_divider(priority: bool, states: &[Option<AgentPaneState>], index: usize) -> bool {
    tier_divider_index(priority, states) == Some(index)
}

/// The index of `focused` in `targets`, skipping heading rows.
fn focused_row_index(targets: &[Target], focused: Option<PaneId>) -> Option<usize> {
    let pane = focused?;
    targets
        .iter()
        .position(|target| matches!(target, Target::Pane { pane: p, .. } if *p == pane))
}

/// The title above a list of the sidebar, in lower case as in herdr. The accessible name
/// of the list is the title with a capital letter.
fn section_heading(title: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .margin_start(6)
        .margin_top(6)
        .margin_bottom(2)
        .css_classes([BOLD_CLASS, DIM_CLASS])
        .build()
}

/// The sort label of the agents list: a flat button with the order of the list (`text`) in
/// the dim colour. It does not take the keyboard focus, as the rows do not. The text is a
/// child label, not the label of the button: GTK names a button by its label, and the
/// accessible name must be "Order of agents". The order is the accessible description.
fn sort_label(text: &gtk::Label) -> gtk::Button {
    let button = gtk::Button::builder()
        .child(text)
        .action_name("win.do")
        .action_target(&"toggle_agents_sort".to_variant())
        .focusable(false)
        .focus_on_click(false)
        .css_classes(["flat", "pytty-sort", DIM_CLASS])
        // The margins of `section_heading`: the label is on the line of the heading.
        .margin_top(6)
        .margin_bottom(2)
        .build();
    button.update_property(&[gtk::accessible::Property::Label("Order of agents")]);
    button
}

fn new_agent_row() -> AgentRow {
    let state = StateSymbol::new();
    let heading = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let program = gtk::Label::builder()
        .xalign(1.0)
        .valign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes([DIM_CLASS, AGENT_PROGRAM_CLASS])
        .visible(false)
        .build();
    let primary_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    primary_row.append(&heading);
    primary_row.append(&program);
    let title = gtk::Label::builder()
        .xalign(0.0)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .build();
    texts.append(&primary_row);
    texts.append(&title);
    let icon = row_icon();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content.append(&state.label);
    content.append(&icon);
    content.append(&texts);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .focusable(false)
        .build();
    AgentRow {
        row,
        state,
        icon,
        shown_icon: Cell::default(),
        heading,
        program,
        title,
        label: RefCell::default(),
        data: RefCell::default(),
    }
}

/// Pango foreground alpha (~55%) for the ` · <program>` suffix on the first line of an agent
/// row: inherits the sidebar's foreground colour across dark/light themes and selection.
const SUFFIX_ALPHA: u16 = 36045;

fn fill_agent_row(row: &AgentRow, data: &AgentPaneRow, priority: bool) {
    {
        let cached = row.data.borrow();
        if matches!(
            cached.as_ref(),
            Some((AgentsListRow::Agent(prev), prev_priority))
                if *prev_priority == priority && prev == data
        ) {
            return;
        }
    }
    row.data
        .replace(Some((AgentsListRow::Agent(data.clone()), priority)));
    let agent = &data.agent;
    let subtitle = agent.subtitle();
    let starred = |text: &str| super::window::page_title(text, data.favorite);
    row.heading.remove_css_class(DIM_CLASS);
    set_widget_class(&row.heading, BOLD_CLASS, agent.state.needs_attention());
    row.row.set_activatable(true);
    row.row.set_selectable(true);
    let icon = agent.icon();
    let before = row.shown_icon.replace(Some(icon));
    if before != Some(icon) {
        if let Some(before) = before {
            row.icon.remove_css_class(&icon_class(before));
        }
        row.icon.add_css_class(&icon_class(icon));
        row.icon.set_paintable(Some(&agent_paintable(icon)));
    }
    row.icon.set_visible(true);
    row.state.label.set_visible(true);
    row.state.set(Some(agent.state));
    if priority {
        row.heading.set_attributes(None);
        row.row.remove_css_class(MULTILINE_CLASS);
        if let Some(task) = &data.title {
            row.heading.set_wrap(true);
            row.heading.set_lines(2);
            row.heading.set_label(&starred(task));
            row.program.set_visible(false);
            row.program.set_label("");
            row.title.set_wrap(false);
            row.title.set_lines(-1);
            row.title.add_css_class(DIM_CLASS);
            row.title.add_css_class(AGENT_META_CLASS);
            row.title
                .set_label(&format!("{} \u{b7} {subtitle}", data.heading));
            row.title.set_visible(true);
        } else {
            row.heading.set_wrap(false);
            row.heading.set_lines(-1);
            row.heading.set_label(&starred(&data.heading));
            row.program.set_label(&subtitle);
            row.program.set_visible(true);
            row.title.set_wrap(false);
            row.title.set_lines(-1);
            row.title.remove_css_class(DIM_CLASS);
            row.title.remove_css_class(AGENT_META_CLASS);
            row.title.set_label("");
            row.title.set_visible(false);
        }
    } else {
        let heading = starred(&data.heading);
        let first = format!("{heading} \u{b7} {subtitle}");
        let start = u32::try_from(heading.len()).unwrap_or(u32::MAX);
        let attrs = pango::AttrList::new();
        let mut weight = pango::AttrInt::new_weight(pango::Weight::Normal);
        weight.set_start_index(start);
        attrs.insert(weight);
        let mut alpha = pango::AttrInt::new_foreground_alpha(SUFFIX_ALPHA);
        alpha.set_start_index(start);
        attrs.insert(alpha);
        row.heading.set_wrap(false);
        row.heading.set_lines(-1);
        row.heading.set_label(&first);
        row.heading.set_attributes(Some(&attrs));
        row.program.set_visible(false);
        row.program.set_label("");
        row.title.set_wrap(true);
        row.title.set_lines(2);
        row.title.remove_css_class(DIM_CLASS);
        row.title.remove_css_class(AGENT_META_CLASS);
        row.title.set_visible(data.title.is_some());
        row.title
            .set_label(data.title.as_deref().unwrap_or_default());
        set_widget_class(&row.row, MULTILINE_CLASS, data.title.is_some());
    }
    let tooltip = match agent.state_text() {
        Some(state) => format!("{}\n{}\n{state}", data.place, agent.name),
        None => format!("{}\n{}", data.place, agent.name),
    };
    row.row.set_tooltip_text(Some(&tooltip));
    set_label(&row.row, &row.label, data.accessible_label());
}

/// A heading row in the widgets of an agent row: the title in the dim colour at the start of
/// the row, with no symbol and no other line. The row of the space has the state already.
fn fill_heading_row(row: &AgentRow, data: &AgentsHeading) {
    {
        let cached = row.data.borrow();
        if matches!(
            cached.as_ref(),
            Some((AgentsListRow::Heading(prev), _)) if prev == data
        ) {
            return;
        }
    }
    row.data
        .replace(Some((AgentsListRow::Heading(data.clone()), false)));
    row.heading.set_wrap(false);
    row.heading.set_lines(-1);
    row.heading.set_label(&data.title);
    row.heading.set_attributes(None);
    row.heading.add_css_class(DIM_CLASS);
    row.heading.remove_css_class(BOLD_CLASS);
    row.program.set_visible(false);
    row.program.set_label("");
    // The heading of the pinned panes has no space to show.
    row.row.set_activatable(data.space.is_some());
    row.row.set_selectable(false);
    row.row.remove_css_class(MULTILINE_CLASS);
    row.title.set_wrap(false);
    row.title.set_lines(-1);
    row.title.remove_css_class(DIM_CLASS);
    row.title.remove_css_class(AGENT_META_CLASS);
    row.title.set_label("");
    row.title.set_visible(false);
    row.icon.set_visible(false);
    row.state.label.set_visible(false);
    row.state.set(None);
    row.row.set_tooltip_text(None);
    set_label(&row.row, &row.label, data.title.clone());
}

/// Adds the CSS class `class` to `widget` or removes it.
fn set_widget_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// Gives `row` the accessible label `label`, only when it changed: the rows are filled
/// again at each title change, and a screen reader does not need the same label again.
fn set_label(row: &gtk::ListBoxRow, shown: &RefCell<String>, label: String) {
    if *shown.borrow() != label {
        row.update_property(&[gtk::accessible::Property::Label(&label)]);
        *shown.borrow_mut() = label;
    }
}

/// A click on an agent row: the pane gets the focus, its tab and its space show, and its
/// window comes to the front, as with `pytty focus --pane`.
fn go_to(pane: PaneId) {
    with_ws(Workspace::end_sidebar_navigation);
    if !with_ws(|ws| ws.activate_pane(pane)) {
        return;
    }
    if let Some(app) = PyTTYApplication::get() {
        app.pump();
        // The pane had the focus already: the focus goes back to its terminal.
        if let Some(win) = with_ws(|ws| ws.window_of(pane)).and_then(|w| app.window(w)) {
            win.focus_terminal();
        }
    }
}

/// A click on a row: the space shows in its window, and the focus goes to its pane.
fn select(space: SpaceId) {
    let changed = with_ws(|ws| ws.select_space(space));
    if let Some(app) = PyTTYApplication::get() {
        app.pump();
        // The space shows already: the focus goes back to its terminal.
        if !changed
            && let Some(win) = with_ws(|ws| ws.window_of_space(space)).and_then(|w| app.window(w))
        {
            win.focus_terminal();
        }
    }
}

/// The items of the context menu of the row of `space`. Move Up and Move Down change the
/// order with the mouse, without a drag. Only a right click opens this menu: the keyboard
/// and a screen reader use Move Space Up and Move Space Down of the Window menu.
fn row_menu(space: SpaceId) -> gio::Menu {
    let target = space.get().to_variant();
    let section = |items: &[(&str, &str)]| {
        let section = gio::Menu::new();
        for (label, action) in items {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&target));
            section.append_item(&item);
        }
        section
    };
    let menu = gio::Menu::new();
    menu.append_section(None, &section(&[("Rename Space…", "win.space-rename")]));
    menu.append_section(
        None,
        &section(&[
            ("Move Up", "win.space-move-up"),
            ("Move Down", "win.space-move-down"),
        ]),
    );
    menu.append_section(None, &section(&[("Close Space", "win.space-close")]));
    menu
}

/// Enables Move Up and Move Down for the row of `space`.
fn enable_moves(list: &gtk::ListBox, space: SpaceId) {
    if let Some(window) = list.root().and_downcast::<PyTTYWindow>() {
        window.enable_space_moves(space);
    }
}

/// Whether the window of `widget` enables `action` (`win.<name>`). Other groups count as
/// enabled.
fn action_enabled(widget: &impl IsA<gtk::Widget>, action: &str) -> bool {
    let (group, name) = action.split_once('.').unwrap_or(("", action));
    let window = widget.as_ref().root().and_downcast::<PyTTYWindow>();
    group != "win" || window.is_some_and(|w| w.is_action_enabled(name))
}

/// Runs the action of the item of `menu` (or of a section of it) with the label `label`, as
/// a click on it does (debug scripts). `false` when there is no such item or its action is
/// not enabled.
pub fn activate_item(widget: &impl IsA<gtk::Widget>, menu: &gio::MenuModel, label: &str) -> bool {
    let attribute = |i: i32, name: &str| menu.item_attribute_value(i, name, None);
    (0..menu.n_items()).any(|i| {
        if let Some(section) = menu.item_link(i, gio::MENU_LINK_SECTION) {
            return activate_item(widget, &section, label);
        }
        let found = attribute(i, "label").and_then(|l| l.get::<String>()) == Some(label.into());
        let action = attribute(i, "action").and_then(|a| a.get::<String>());
        match (found, action) {
            (true, Some(action)) if action_enabled(widget, &action) => widget
                .activate_action(&action, attribute(i, "target").as_ref())
                .is_ok(),
            _ => false,
        }
    })
}

/// The labels of the items of `menu` and of its sections, a dimmed item in brackets (debug
/// scripts).
pub fn item_labels(widget: &impl IsA<gtk::Widget>, menu: &gio::MenuModel) -> Vec<String> {
    let attribute = |i: i32, name: &str| menu.item_attribute_value(i, name, None);
    let mut labels = Vec::new();
    for i in 0..menu.n_items() {
        if let Some(section) = menu.item_link(i, gio::MENU_LINK_SECTION) {
            labels.extend(item_labels(widget, &section));
            continue;
        }
        let label = attribute(i, "label").and_then(|l| l.get::<String>());
        let action = attribute(i, "action").and_then(|a| a.get::<String>());
        let label = label.unwrap_or_default();
        match action {
            Some(action) if action_enabled(widget, &action) => labels.push(label),
            _ => labels.push(format!("({label})")),
        }
    }
    labels
}

/// The space of the row at `y` of `list`, and the index of the row.
fn row_at(list: &gtk::ListBox, spaces: &[SpaceId], y: f64) -> Option<(usize, SpaceId)> {
    let index = usize::try_from(list.row_at_y(y as i32)?.index()).ok()?;
    Some((index, *spaces.get(index)?))
}

/// Gives the drags of `source` a small label at the lower right of the pointer as their
/// picture, so that it never hides the row under the pointer. The label has the text that the
/// `prepare` handler puts in the returned cell.
fn drag_label(source: &gtk::DragSource) -> Rc<RefCell<String>> {
    let text = Rc::new(RefCell::new(String::new()));
    source.connect_drag_begin(glib::clone!(
        #[strong]
        text,
        move |_, drag| {
            let label = gtk::Label::builder()
                .label(text.borrow().as_str())
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(32)
                .css_classes([DRAG_LABEL_CLASS])
                .build();
            if let Ok(icon) = gtk::DragIcon::for_drag(drag).downcast::<gtk::DragIcon>() {
                icon.set_child(Some(&label));
            }
        }
    ));
    text
}

/// The drag of a space row: its content is the space ([`SpaceDrag`]), and its picture has the
/// name of the space.
fn drag_source(spaces: &Rc<RefCell<Vec<SpaceId>>>) -> gtk::DragSource {
    let source = gtk::DragSource::builder()
        .actions(gdk::DragAction::MOVE)
        .build();
    let text = drag_label(&source);
    source.connect_prepare(glib::clone!(
        #[strong]
        spaces,
        #[strong]
        text,
        move |source, _, y| {
            let list = source.widget().and_downcast::<gtk::ListBox>()?;
            let (_, space) = row_at(&list, &spaces.borrow(), y)?;
            let name = with_ws(|ws| ws.space_name(ws.window_of_space(space)?, space));
            text.replace(name.unwrap_or_default());
            let value = SpaceDrag(space.get()).to_value();
            Some(gdk::ContentProvider::for_value(&value))
        }
    ));
    source
}

/// The drag of an agent row: its content is the tab of the pane ([`AgentTabDrag`]), and
/// its picture has the title of the pane. Headings and pinned panes are not draggable.
fn agent_drag_source(targets: &Rc<RefCell<Vec<Target>>>) -> gtk::DragSource {
    let source = gtk::DragSource::builder()
        .actions(gdk::DragAction::MOVE)
        .build();
    let text = drag_label(&source);
    source.connect_prepare(glib::clone!(
        #[strong]
        targets,
        #[strong]
        text,
        move |source, _, y| {
            let list = source.widget().and_downcast::<gtk::ListBox>()?;
            let row = list.row_at_y(y as i32)?;
            let index = usize::try_from(row.index()).ok()?;
            let Target::Pane {
                pane,
                tab: Some(tab),
            } = targets.borrow().get(index).copied()?
            else {
                return None;
            };
            text.replace(with_ws(|ws| ws.pane_title(pane)));
            let value = AgentTabDrag(tab.get()).to_value();
            Some(gdk::ContentProvider::for_value(&value))
        }
    ));
    source
}

/// The row of `list` in the machines list at the point `x`, `y` of the lists, and its machine.
fn machine_row_at(
    target: &gtk::DropTarget,
    list: &gtk::ListBox,
    machines: &[Option<String>],
    x: f64,
    y: f64,
) -> Option<(gtk::ListBoxRow, Option<String>)> {
    let lists = target.widget().filter(|_| list.is_mapped())?;
    let at = lists.compute_point(list, &gtk::graphene::Point::new(x as f32, y as f32))?;
    if !list.contains(f64::from(at.x()), f64::from(at.y())) {
        return None;
    }
    let row = list.row_at_y(at.y() as i32)?;
    let machine = machines.get(usize::try_from(row.index()).ok()?)?.clone();
    Some((row, machine))
}

/// The tab that a drag of `value` moves, if it is one.
pub(super) fn dragged_tab(value: &glib::Value) -> Option<TabId> {
    if let Ok(page) = value.get::<adw::TabPage>() {
        return page.child().downcast::<TabContent>().ok()?.tab();
    }
    if let Ok(SingleTabDrag(raw)) = value.get::<SingleTabDrag>() {
        return Some(TabId::from_raw(raw));
    }
    let AgentTabDrag(raw) = value.get::<AgentTabDrag>().ok()?;
    Some(TabId::from_raw(raw))
}

/// The marks of the rows while the user drags something over the sidebar: a row that does not
/// take it is dim, and the row under the pointer shows what the drop does ([`DropPlace`]).
#[derive(Clone)]
struct DropMarks {
    machine_list: glib::WeakRef<gtk::ListBox>,
    machines: Rc<RefCell<Vec<Option<String>>>>,
    list: glib::WeakRef<gtk::ListBox>,
    spaces: Rc<RefCell<Vec<SpaceId>>>,
    agents_list: glib::WeakRef<gtk::ListBox>,
    targets: Rc<RefCell<Vec<Target>>>,
    priority: Rc<Cell<bool>>,
}

impl DropMarks {
    /// Marks all rows for a drag of `value` with the pointer on the row `over`.
    fn show(&self, value: &glib::Value, over: Option<&gtk::ListBoxRow>) {
        let tab = dragged_tab(value);
        if let Some(list) = self.machine_list.upgrade() {
            let window = window_of(&list);
            let machines = self.machines.borrow();
            mark_rows(&list, over, |index| {
                let (tab, window, to) = (tab?, window?, machines.get(index)?.as_deref());
                with_ws(|ws| ws.move_tab_to_machine_unavailable(tab, window, to))
                    .is_none()
                    .then_some(DropPlace::Into)
            });
        }
        if let Some(list) = self.list.upgrade() {
            let spaces = self.spaces.borrow();
            let moved = value.get::<SpaceDrag>().ok();
            let from = moved.and_then(|SpaceDrag(id)| spaces.iter().position(|s| s.get() == id));
            mark_rows(&list, over, |index| {
                accepts_drop(value, *spaces.get(index)?).then(|| match moved {
                    Some(_) => DropPlace::reorder(from, index),
                    None => DropPlace::Into,
                })
            });
        }
        if let Some(list) = self.agents_list.upgrade() {
            let targets = self.targets.borrow();
            // Only an agent row goes to a place in this list.
            let moved = value.get::<AgentTabDrag>().ok().and(tab);
            mark_rows(&list, over, |index| {
                let (tab, target) = (moved?, *targets.get(index)?);
                if !accepts_agent_drop(tab, target, self.priority.get()) {
                    return None;
                }
                Some(match target {
                    Target::Pane { tab: Some(to), .. } => agent_drop_place(tab, to),
                    _ => DropPlace::Into,
                })
            });
        }
    }

    fn clear(&self) {
        let lists = [&self.machine_list, &self.list, &self.agents_list];
        for row in lists
            .iter()
            .filter_map(|l| l.upgrade())
            .flat_map(|l| rows_in(&l))
        {
            mark_row(&row, true, None);
        }
    }
}

/// Where the tab `tab` lands with a drop on the agent row of the tab `to`
/// (`Workspace::reorder_tab_to_tab`): it takes the place of `to`.
fn agent_drop_place(tab: TabId, to: TabId) -> DropPlace {
    with_ws(|ws| {
        let (from, at) = (ws.space_of_tab(tab), ws.space_of_tab(to));
        let tabs = at.and_then(|(window, space)| {
            let all = ws.spaces(window)?.spaces;
            Some(all.into_iter().find(|s| s.id == space)?.tabs)
        });
        let index = |tab| tabs.as_ref()?.iter().position(|t| t.id == tab);
        let same_space = from.is_some() && from == at;
        DropPlace::reorder(
            index(tab).filter(|_| same_space),
            index(to).unwrap_or_default(),
        )
    })
}

fn rows_in(list: &gtk::ListBox) -> impl Iterator<Item = gtk::ListBoxRow> + use<> {
    let list = list.clone();
    (0..).map_while(move |index| list.row_at_index(index))
}

/// Marks the rows of `list`: `place` tells what a drop on the row of an index does, none when
/// that row does not take it.
fn mark_rows(
    list: &gtk::ListBox,
    over: Option<&gtk::ListBoxRow>,
    place: impl Fn(usize) -> Option<DropPlace>,
) {
    for (index, row) in rows_in(list).enumerate() {
        let place = place(index);
        mark_row(&row, place.is_some(), place.filter(|_| over == Some(&row)));
    }
}

fn mark_row(row: &gtk::ListBoxRow, takes: bool, drop: Option<DropPlace>) {
    set_widget_class(row, REFUSES_CLASS, !takes);
    for place in DropPlace::ALL {
        set_widget_class(row, place.class(), drop == Some(place));
    }
}

/// The drop target of the sidebar: a tab or an agent row goes to the machine of the row under
/// the pointer (the core finds the space there), a space row of this window goes to the place of the
/// row under the pointer, a tab moves to the space of that row, and an agent row moves
/// its tab to another space row, heading row, or (in grouped order) agent row slot. A tab
/// that the user drops elsewhere on the sidebar (also over a space row that is scrolled
/// out) goes back to its place, and opens no new window.
fn drop_target(
    machines: &Machines,
    spaces: &Rc<RefCell<Vec<SpaceId>>>,
    list: &gtk::ListBox,
    agents_list: &gtk::ListBox,
    agents_targets: &Rc<RefCell<Vec<Target>>>,
    agents_priority: &Rc<Cell<bool>>,
) -> gtk::DropTarget {
    let target = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::MOVE);
    target.set_types(&[
        adw::TabPage::static_type(),
        SingleTabDrag::static_type(),
        SpaceDrag::static_type(),
        AgentTabDrag::static_type(),
    ]);
    // The row of the spaces list under the point `x`, `y` of the lists.
    let space_row_under = |target: &gtk::DropTarget, x: f64, y: f64| {
        let lists = target.widget().and_downcast::<SidebarLists>()?;
        lists.spaces_row_at(x, y)
    };
    let agent_row_under = |target: &gtk::DropTarget, x: f64, y: f64| {
        let lists = target.widget().and_downcast::<SidebarLists>()?;
        lists.agents_row_at(x, y)
    };
    let marks = DropMarks {
        machine_list: machines.list.downgrade(),
        machines: machines.machines.clone(),
        list: list.downgrade(),
        spaces: spaces.clone(),
        agents_list: agents_list.downgrade(),
        targets: agents_targets.clone(),
        priority: agents_priority.clone(),
    };
    let (machine_list, machines) = (&machines.list, &machines.machines);
    // The value of a local drag is there during the motion, so the row can ask the core.
    target.set_preload(true);
    target.connect_motion(glib::clone!(
        #[strong]
        machines,
        #[weak]
        machine_list,
        #[strong]
        marks,
        #[upgrade_or]
        gdk::DragAction::empty(),
        move |target, x, y| {
            let over = machine_row_at(target, &machine_list, &machines.borrow(), x, y)
                .map(|(row, _)| row)
                .or_else(|| space_row_under(target, x, y))
                .or_else(|| agent_row_under(target, x, y));
            if let (Some(lists), Some(value)) = (target.widget(), target.value()) {
                lists.add_css_class(DRAGGING_CLASS);
                marks.show(&value, over.as_ref());
            }
            // Also a drop that does nothing: a refused drop makes libadwaita open a window.
            gdk::DragAction::MOVE
        }
    ));
    target.connect_leave(glib::clone!(
        #[strong]
        marks,
        move |target| {
            if let Some(lists) = target.widget() {
                lists.remove_css_class(DRAGGING_CLASS);
            }
            marks.clear();
        }
    ));
    target.connect_drop(glib::clone!(
        #[strong]
        machines,
        #[weak]
        machine_list,
        #[strong]
        spaces,
        #[strong]
        agents_targets,
        #[strong]
        agents_priority,
        #[weak]
        list,
        #[strong]
        marks,
        #[upgrade_or]
        false,
        move |target, value, x, y| {
            if let Some(lists) = target.widget() {
                lists.remove_css_class(DRAGGING_CLASS);
            }
            marks.clear();
            let machine = machine_row_at(target, &machine_list, &machines.borrow(), x, y);
            if let Some((_, machine)) = machine {
                let tab = dragged_tab(value);
                if let Ok(page) = value.get::<adw::TabPage>() {
                    // Its page stays here until the move ends.
                    drop_tab(page, None);
                }
                let win = machine_list.root().and_downcast::<PyTTYWindow>();
                if let (Some(tab), Some(win)) = (tab, win) {
                    // After the page is back in its view.
                    glib::idle_add_local_once(move || win.move_tab_to_machine(tab, machine, None));
                    return true;
                }
                return false;
            }
            let space_row = space_row_under(target, x, y)
                .and_then(|row| usize::try_from(row.index()).ok())
                .and_then(|i| Some((i, *spaces.borrow().get(i)?)));
            if let Ok(page) = value.get::<adw::TabPage>() {
                drop_tab(page, space_row.map(|(_, space)| space));
                return true;
            }
            if let Ok(SingleTabDrag(raw)) = value.get::<SingleTabDrag>() {
                let tab = TabId::from_raw(raw);
                if let Some((_, space)) = space_row {
                    move_tab_to_space_async(tab, space);
                }
                return true;
            }
            if let Ok(AgentTabDrag(raw)) = value.get::<AgentTabDrag>() {
                let tab = TabId::from_raw(raw);
                if let Some((_, space)) = space_row {
                    move_tab_to_space_async(tab, space);
                    return true;
                }
                let item = agent_row_under(target, x, y)
                    .and_then(|row| usize::try_from(row.index()).ok())
                    .and_then(|i| agents_targets.borrow().get(i).copied());
                let Some(item) = item else {
                    return false;
                };
                return drop_agent_tab(tab, item, agents_priority.get());
            }
            match (value.get::<SpaceDrag>(), space_row) {
                (Ok(SpaceDrag(space)), Some((index, _))) => {
                    drop_space(SpaceId::from_raw(space), index, &list)
                }
                _ => false,
            }
        }
    ));
    target
}

/// Whether a drop of `value` on the row of `space` does something: a tab that can move to
/// the space, or a space row of the same window.
fn accepts_drop(value: &glib::Value, space: SpaceId) -> bool {
    if let Ok(page) = value.get::<adw::TabPage>() {
        let tab = page
            .child()
            .downcast::<TabContent>()
            .ok()
            .and_then(|c| c.tab());
        return tab.is_some_and(|tab| {
            with_ws(|ws| ws.move_tab_to_space_unavailable(tab, space)).is_none()
        });
    }
    if let Ok(SingleTabDrag(raw)) = value.get::<SingleTabDrag>() {
        return with_ws(|ws| ws.move_tab_to_space_unavailable(TabId::from_raw(raw), space))
            .is_none();
    }
    if let Ok(AgentTabDrag(raw)) = value.get::<AgentTabDrag>() {
        return with_ws(|ws| ws.move_tab_to_space_unavailable(TabId::from_raw(raw), space))
            .is_none();
    }
    value.get::<SpaceDrag>().is_ok_and(|SpaceDrag(dragged)| {
        let dragged = SpaceId::from_raw(dragged);
        dragged != space && with_ws(|ws| ws.window_of_space(dragged) == ws.window_of_space(space))
    })
}

fn accepts_agent_drop(tab: TabId, target: Target, priority: bool) -> bool {
    match target {
        Target::Space(Some(space)) => {
            with_ws(|ws| ws.move_tab_to_space_unavailable(tab, space)).is_none()
        }
        Target::Pane {
            tab: Some(target_tab),
            ..
        } if !priority => with_ws(|ws| ws.can_reorder_tab_to_tab(tab, target_tab)),
        _ => false,
    }
}

/// Moves `tab` to the end of `space`, which can be in another window.
pub(super) fn move_tab_to_space_async(tab: TabId, space: SpaceId) {
    if with_ws(|ws| ws.move_tab_to_space_unavailable(tab, space)).is_some() {
        return;
    }
    let Some((source_window, _)) = with_ws(|ws| ws.space_of_tab(tab)) else {
        return;
    };
    let Some(dest_window) = with_ws(|ws| ws.window_of_space(space)) else {
        return;
    };
    if source_window == dest_window {
        if with_ws(|ws| ws.move_tab_to_space(tab, space))
            && let Some(app) = PyTTYApplication::get()
        {
            app.pump();
        }
    } else {
        glib::idle_add_local_once(move || {
            transfer_single_tab_to_space(tab, dest_window, space);
        });
    }
}

fn drop_agent_tab(tab: TabId, target: Target, priority: bool) -> bool {
    if !accepts_agent_drop(tab, target, priority) {
        return false;
    }
    match target {
        Target::Space(Some(space)) => {
            move_tab_to_space_async(tab, space);
            true
        }
        Target::Pane {
            tab: Some(target_tab),
            ..
        } => {
            let (Some((source_win, _)), Some((dest_win, dest_space))) =
                with_ws(|ws| (ws.space_of_tab(tab), ws.space_of_tab(target_tab)))
            else {
                return false;
            };
            if source_win == dest_win {
                if with_ws(|ws| ws.reorder_tab_to_tab(tab, target_tab))
                    && let Some(app) = PyTTYApplication::get()
                {
                    app.pump();
                }
            } else {
                glib::idle_add_local_once(move || {
                    transfer_single_tab_to_target(
                        tab,
                        dest_win,
                        dest_space,
                        SpaceDropTarget::Tab(target_tab),
                    );
                });
            }
            true
        }
        _ => false,
    }
}

/// A tab dropped on the row of `space` (`None`: not on a row). The page lands where
/// [`SpaceDrop`] says.
fn drop_tab(page: adw::TabPage, space: Option<SpaceId>) {
    let Some(app) = PyTTYApplication::get() else {
        return;
    };
    let tab = page
        .child()
        .downcast::<TabContent>()
        .ok()
        .and_then(|c| c.tab());
    let to = space
        .filter(|&space| {
            tab.is_some_and(|tab| {
                with_ws(|ws| ws.move_tab_to_space_unavailable(tab, space)).is_none()
            })
        })
        .map(SpaceDropTarget::Space);
    app.set_space_drop(Some(SpaceDrop {
        page,
        to,
        transfer: false,
    }));
}

/// A drag of `tab` with `value` dropped on the `side` of `target`. Returns whether it lands.
pub(super) fn drop_tab_on_pane(
    value: &glib::Value,
    tab: TabId,
    target: PaneId,
    side: Direction,
) -> bool {
    let Some(app) = PyTTYApplication::get() else {
        return false;
    };
    if !with_ws(|ws| ws.can_merge_tab(tab, target)) {
        return false;
    }
    if let Ok(page) = value.get::<adw::TabPage>() {
        // The core moves the panes when the page is back in its view.
        app.set_space_drop(Some(SpaceDrop {
            page,
            to: Some(SpaceDropTarget::Pane(target, side)),
            transfer: false,
        }));
        return true;
    }
    // The new layout arrives after the drop has finished.
    glib::idle_add_local_once(move || {
        if with_ws(|ws| ws.merge_tab(tab, target, side)) {
            app.pump();
        }
    });
    true
}

/// A space row dropped on row `index` of `list`: the space goes to that place. Only a space
/// of the window of the list moves.
fn drop_space(space: SpaceId, index: usize, list: &gtk::ListBox) -> bool {
    let window = list
        .root()
        .and_downcast::<PyTTYWindow>()
        .and_then(|w| w.id());
    if window.is_none() || with_ws(|ws| ws.window_of_space(space)) != window {
        return false;
    }
    if with_ws(|ws| ws.move_space_to(space, index))
        && let Some(app) = PyTTYApplication::get()
    {
        app.pump();
    }
    true
}

/// Opens `menu` for the row of `space`, at `x`, `y` of `list`.
fn show_menu(menu: &gtk::PopoverMenu, list: &gtk::ListBox, space: SpaceId, x: f64, y: f64) {
    enable_moves(list, space);
    pop_up(menu, list, &row_menu(space), x, y);
}

/// The context menu of a row of the agents list. A heading row and a pinned pane, which is in
/// no tab, have none.
fn agent_menu(list: &gtk::ListBox, target: Target) -> Option<gio::Menu> {
    let Target::Pane {
        pane,
        tab: Some(tab),
    } = target
    else {
        return None;
    };
    let window = list.root().and_downcast::<PyTTYWindow>()?;
    window.agent_menu(tab, pane)
}

/// Opens `menu` with the items of `model` at `x`, `y` of `list`.
fn pop_up(menu: &gtk::PopoverMenu, list: &gtk::ListBox, model: &gio::Menu, x: f64, y: f64) {
    let Some(parent) = menu.parent() else {
        return;
    };
    let at = list
        .compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32))
        .unwrap_or_else(|| gtk::graphene::Point::new(x as f32, y as f32));
    menu.set_menu_model(Some(model));
    let rect = gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1);
    menu.set_pointing_to(Some(&rect));
    menu.popup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_row_lands_below_a_later_row_and_above_an_earlier_one() {
        assert_eq!(DropPlace::reorder(Some(0), 2), DropPlace::After);
        assert_eq!(DropPlace::reorder(Some(2), 0), DropPlace::Before);
        assert_eq!(DropPlace::reorder(None, 2), DropPlace::Before);
    }

    #[test]
    fn focused_row_index_finds_only_matching_agent_pane() {
        let targets = [
            Target::Space(Some(SpaceId::from_raw(1))),
            Target::Pane {
                pane: PaneId::from_raw(10),
                tab: Some(TabId::from_raw(1)),
            },
            Target::Space(None),
            Target::Pane {
                pane: PaneId::from_raw(20),
                tab: None,
            },
        ];
        assert_eq!(
            focused_row_index(&targets, Some(PaneId::from_raw(10))),
            Some(1)
        );
        assert_eq!(
            focused_row_index(&targets, Some(PaneId::from_raw(20))),
            Some(3)
        );
        assert_eq!(
            focused_row_index(&targets, Some(PaneId::from_raw(30))),
            None
        );
        assert_eq!(focused_row_index(&targets, None), None);
        assert_eq!(focused_row_index(&[], Some(PaneId::from_raw(10))), None);
    }

    #[test]
    fn tier_divider_separates_attention_rows_from_others_in_priority_only() {
        use AgentPaneState::{Blocked, Done, Error, Idle, Unknown, Working};
        let mixed = [
            Some(Blocked),
            Some(Error),
            Some(Done),
            Some(Working),
            Some(Idle),
            Some(Unknown),
        ];
        let flags: Vec<bool> = (0..mixed.len())
            .map(|i| shows_tier_divider(true, &mixed, i))
            .collect();
        assert_eq!(flags, [false, false, false, true, false, false]);
        // Never in grouped order.
        assert!((0..mixed.len()).all(|i| !shows_tier_divider(false, &mixed, i)));
        // All attention or no attention: zero dividers.
        let all_attention = [Some(Blocked), Some(Error), Some(Done)];
        assert!((0..all_attention.len()).all(|i| !shows_tier_divider(true, &all_attention, i)));
        let no_attention = [Some(Working), Some(Idle), Some(Unknown)];
        assert!((0..no_attention.len()).all(|i| !shows_tier_divider(true, &no_attention, i)));
        // Heading rows (`None`) never trigger a divider.
        let with_heading = [Some(Blocked), None, Some(Working)];
        assert!((0..with_heading.len()).all(|i| !shows_tier_divider(true, &with_heading, i)));
        // A held Idle row between Blocked and Done keeps one divider after the last attention row.
        let with_held = [Some(Blocked), Some(Idle), Some(Done), Some(Working)];
        let held_flags: Vec<bool> = (0..with_held.len())
            .map(|i| shows_tier_divider(true, &with_held, i))
            .collect();
        assert_eq!(held_flags, [false, false, false, true]);
    }
}
