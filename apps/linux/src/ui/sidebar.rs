//! The sidebar at the left edge of a window, for all tabs of the window: the list of its
//! spaces, one row for each space with its status, its number and its name, and below it
//! the agents list, one row for each agent pane (`Workspace::agent_panes`).
//!
//! The core decides when the sidebar shows (`Workspace::sidebar_shown`: two or more spaces,
//! or the override of `toggle_sidebar`). A click on a space row shows its space. The context
//! menu of a space row has Rename Space and Close Space (the window actions `space-rename`
//! and `space-close`). A click on an agent row gives the focus to its pane, also in another
//! space or window. The rows do not take the keyboard focus: it stays in the terminal.
//!
//! Navigation mode (`navigate_sidebar`, ADR 0032) is in the core: the core gets its keys and
//! keeps its selection (`Workspace::sidebar_navigation`). The sidebar draws the selected row
//! with a frame and tells it to the screen reader, which does not read the selection of a
//! list that has no keyboard focus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::{
    AgentPaneRow, AgentPaneState, PaneId, SidebarItem, SidebarNavigation, SpaceId, WindowId,
    Workspace,
};

use super::app::{KukkaApplication, with_ws};
use super::pane_status;

/// The width of the sidebar in logical pixels. The panes of the window get narrower by this
/// width (and the separator) when the sidebar shows.
const WIDTH: i32 = 200;

/// The CSS class of the row that navigation mode selects (the frame of `app.rs`).
const NAVIGATION_CLASS: &str = "kukka-navigation";

/// The widgets of one row.
struct Row {
    row: gtk::ListBoxRow,
    status: gtk::Image,
    number: gtk::Label,
    name: gtk::Label,
    /// The accessible label of the row.
    label: RefCell<String>,
}

/// What a row shows: the data of a space as plain values.
#[derive(Clone, Debug, PartialEq)]
pub struct RowData {
    pub space: SpaceId,
    pub number: usize,
    pub name: String,
    /// The state of the space from the core (`Workspace::space_state`).
    pub status: Option<AgentPaneState>,
}

/// The widgets of one row of the agents list.
struct AgentRow {
    row: gtk::ListBoxRow,
    state: gtk::Image,
    /// `<space> · <tab number> <tab title>`.
    heading: gtk::Label,
    /// The name of the agent program, and the OSC 21337 label when a program sends one.
    name: gtk::Label,
    /// The accessible label of the row (debug scripts read it).
    label: RefCell<String>,
}

/// The agents list below the spaces list.
struct Agents {
    list: gtk::ListBox,
    rows: RefCell<Vec<AgentRow>>,
    /// The pane of each row, in the order of the rows; the click reads it.
    panes: Rc<RefCell<Vec<PaneId>>>,
}

pub struct Sidebar {
    /// The sidebar and the separator at its right edge.
    pub root: gtk::Box,
    list: gtk::ListBox,
    /// The context menu of a row; it gets the menu of the row at each right click.
    menu: gtk::PopoverMenu,
    rows: RefCell<Vec<Row>>,
    /// The space of each row, in the order of the rows; the click and the context menu
    /// read it.
    spaces: Rc<RefCell<Vec<SpaceId>>>,
    agents: Agents,
    /// The `agent_panes_revision` of the rows that show. It changes also when the spaces
    /// change and when a pane reports a status, so it is the revision of the two lists.
    revision: Cell<Option<u64>>,
    /// The lists in the scrolled window: a selected row scrolls into view in it.
    content: gtk::Box,
    scrolled: gtk::ScrolledWindow,
    /// The selection of navigation mode that the sidebar draws. `None` while the mode is
    /// off.
    navigation: Cell<Option<SidebarItem>>,
    /// The last text that the screen reader got for the selection (debug scripts).
    announced: RefCell<String>,
}

impl Sidebar {
    pub fn new() -> Self {
        let heading = section_heading("Spaces");
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .focusable(false)
            .css_classes(["navigation-sidebar"])
            .build();
        list.update_property(&[gtk::accessible::Property::Label("Spaces")]);
        let agents = Agents::new();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        content.append(&heading);
        content.append(&list);
        content.append(&section_heading("Agents"));
        content.append(&agents.list);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(WIDTH)
            .vexpand(true)
            .child(&content)
            .build();
        let scrolled_window = scrolled.clone();
        let root = gtk::Box::builder()
            .css_classes(["kukka-sidebar"])
            .visible(false)
            .build();
        root.append(&scrolled);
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
        Self {
            root,
            list,
            menu,
            rows: RefCell::default(),
            spaces,
            agents,
            revision: Cell::default(),
            content,
            scrolled: scrolled_window,
            navigation: Cell::default(),
            announced: RefCell::default(),
        }
    }

    /// Shows or hides the sidebar of `window` as the core says, and reads the rows again
    /// when the spaces or the agent panes changed since the last read
    /// (`agent_panes_revision`). It never asks the PTY.
    pub fn refresh(&self, window: WindowId) {
        let (shown, revision) = with_ws(|ws| (ws.sidebar_shown(window), ws.agent_panes_revision()));
        self.root.set_visible(shown);
        if !shown {
            // A hidden sidebar does not follow the lists: it reads them when it shows.
            self.revision.set(None);
            self.draw_navigation(None);
            return;
        }
        if self.revision.get() != Some(revision) {
            self.revision.set(Some(revision));
            self.update(window);
            self.agents.update(window);
        }
        self.draw_navigation(with_ws(|ws| ws.sidebar_navigation(window)));
    }

    /// Draws the selection of navigation mode, and tells each newly selected item to the
    /// screen reader: the accessible label of its row, after a hint at the start of the mode.
    fn draw_navigation(&self, navigation: Option<SidebarNavigation>) {
        let rows = self.rows.borrow();
        let agent_rows = self.agents.rows.borrow();
        let selected = navigation.and_then(|n| match n.item {
            SidebarItem::Space(_) => rows.get(n.row).map(|r| (&r.row, &r.label)),
            SidebarItem::AgentPane(_) => agent_rows.get(n.row).map(|r| (&r.row, &r.label)),
        });
        let all = rows.iter().map(|r| &r.row);
        for row in all.chain(agent_rows.iter().map(|r| &r.row)) {
            if Some(row) == selected.map(|(row, _)| row) {
                row.add_css_class(NAVIGATION_CLASS);
            } else {
                row.remove_css_class(NAVIGATION_CLASS);
            }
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
        let label = label.borrow().clone();
        let text = match before {
            Some(_) => label,
            None => format!("Navigate the sidebar: {label}. Enter goes there, Escape goes back"),
        };
        self.scroll_to(row);
        row.announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
        self.announced.replace(text);
    }

    /// Scrolls the lists so that `row` shows.
    fn scroll_to(&self, row: &gtk::ListBoxRow) {
        let Some(bounds) = row.compute_bounds(&self.content) else {
            return;
        };
        let adjustment = self.scrolled.vadjustment();
        let top = f64::from(bounds.y());
        let bottom = top + f64::from(bounds.height());
        if top < adjustment.value() {
            adjustment.set_value(top);
        } else if bottom > adjustment.value() + adjustment.page_size() {
            adjustment.set_value(bottom - adjustment.page_size());
        }
    }

    /// The selection of navigation mode as the sidebar draws it (debug scripts): `space N`
    /// or `agent N` (rows from 1) and the text of the screen reader, or `none`.
    pub fn debug_navigation(&self) -> String {
        let rows = self.rows.borrow();
        let agent_rows = self.agents.rows.borrow();
        let framed = |row: &gtk::ListBoxRow| row.has_css_class(NAVIGATION_CLASS);
        let space = rows.iter().position(|r| framed(&r.row));
        let agent = agent_rows.iter().position(|r| framed(&r.row));
        let text = self.announced.borrow().clone();
        match (space, agent) {
            (Some(n), None) => format!("space {}: {text}", n + 1),
            (None, Some(n)) => format!("agent {}: {text}", n + 1),
            (None, None) => "none".to_owned(),
            _ => "two rows".to_owned(),
        }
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
                let status = r.status.icon_name().map(|i| format!(" ({i})"));
                format!(
                    "{} {}{}",
                    r.number.label(),
                    r.name.label(),
                    status.unwrap_or_default()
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
            return activate_item(&self.list, &row_menu(space), label);
        }
        let Some(bounds) = row.compute_bounds(&self.list) else {
            return false;
        };
        let y = bounds.y() + bounds.height() / 2.0;
        show_menu(&self.menu, &self.list, space, 40.0, f64::from(y));
        true
    }

    /// The rows of the agents list as it shows them (debug scripts): `None` while the sidebar
    /// is hidden.
    pub fn debug_agent_rows(&self) -> Option<Vec<String>> {
        if !self.root.get_visible() {
            return None;
        }
        let rows = self.agents.rows.borrow();
        let texts = rows.iter().map(|r| {
            let state = r.state.icon_name().map(|i| format!(" ({i})"));
            format!(
                "{} / {}{}",
                r.heading.label(),
                r.name.label(),
                state.unwrap_or_default()
            )
        });
        Some(texts.collect())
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
}

/// The rows of the sidebar of `window` and the index of the space on screen.
pub fn rows_of(ws: &Workspace, window: WindowId) -> Option<(Vec<RowData>, usize)> {
    let all = ws.spaces(window)?;
    let rows = all
        .spaces
        .iter()
        .enumerate()
        .map(|(index, space)| RowData {
            space: space.id,
            number: index + 1,
            name: space.name.clone(),
            status: ws.space_state(window, space.id),
        })
        .collect();
    Some((rows, all.active_space))
}

fn new_row() -> Row {
    let status = gtk::Image::builder().pixel_size(16).build();
    let number = gtk::Label::builder()
        .width_chars(1)
        .css_classes(["dim-label", "numeric"])
        .build();
    let name = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let content = gtk::Box::builder().spacing(8).build();
    content.append(&status);
    content.append(&number);
    content.append(&name);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .focusable(false)
        .build();
    Row {
        row,
        status,
        number,
        name,
        label: RefCell::default(),
    }
}

fn fill_row(row: &Row, data: &RowData) {
    // Only spaces 1 to 9 have a number: their shortcuts select them.
    let number = if data.number <= 9 {
        data.number.to_string()
    } else {
        String::new()
    };
    row.number.set_label(&number);
    row.name.set_label(&data.name);
    set_icon(&row.status, data.status.and_then(pane_status::state_icon));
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

impl Agents {
    fn new() -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .focusable(false)
            .css_classes(["navigation-sidebar"])
            .build();
        list.update_property(&[gtk::accessible::Property::Label("Agents")]);
        list.set_placeholder(Some(
            &gtk::Label::builder()
                .label("No agents")
                .xalign(0.0)
                .margin_start(12)
                .margin_top(4)
                .css_classes(["dim-label"])
                .build(),
        ));
        let panes = Rc::new(RefCell::new(Vec::<PaneId>::new()));
        list.connect_row_activated(glib::clone!(
            #[strong]
            panes,
            move |_, row| {
                let Some(pane) = usize::try_from(row.index())
                    .ok()
                    .and_then(|i| panes.borrow().get(i).copied())
                else {
                    return;
                };
                go_to(pane);
            }
        ));
        Self {
            list,
            rows: RefCell::default(),
            panes,
        }
    }

    /// Reads the rows of the agents list of `window` again (`[sidebar] agents_scope` and
    /// `agents_sort` decide them).
    fn update(&self, window: WindowId) {
        let data = with_ws(|ws| ws.agent_panes(window));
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
            fill_agent_row(row, data);
        }
        *self.panes.borrow_mut() = data.iter().map(|d| d.pane).collect();
    }
}

/// The title above a list of the sidebar.
fn section_heading(title: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .margin_start(12)
        .margin_top(8)
        .margin_bottom(2)
        .css_classes(["heading", "dim-label"])
        .build()
}

fn new_agent_row() -> AgentRow {
    // A row with no icon keeps the place of the icon, so the texts of all rows align.
    let state = gtk::Image::builder()
        .pixel_size(16)
        .width_request(16)
        .valign(gtk::Align::Start)
        .build();
    let label = |classes: &[&str]| {
        gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(classes)
            .build()
    };
    // Two lines at most: with two windows and two spaces the heading is long.
    let heading = label(&[]);
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    heading.set_lines(2);
    let name = label(&["dim-label", "caption"]);
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .build();
    texts.append(&heading);
    texts.append(&name);
    let content = gtk::Box::builder().spacing(8).build();
    content.append(&state);
    content.append(&texts);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .focusable(false)
        .build();
    AgentRow {
        row,
        state,
        heading,
        name,
        label: RefCell::default(),
    }
}

fn fill_agent_row(row: &AgentRow, data: &AgentPaneRow) {
    let agent = &data.agent;
    let name = match &agent.label {
        Some(label) => format!("{} \u{b7} {label}", agent.name),
        None => agent.name.clone(),
    };
    row.heading.set_label(&data.heading);
    row.name.set_label(&name);
    set_icon(&row.state, pane_status::state_icon(agent.state));
    // The state in words; an OSC 21337 label says more than "Unknown".
    let state = match (&agent.label, agent.state) {
        (Some(label), AgentPaneState::Unknown) => Some(label.as_str()),
        (_, AgentPaneState::Unknown) => None,
        (_, state) => Some(state.title()),
    };
    let tooltip = match state {
        Some(state) => format!("{}\n{}\n{state}", data.heading, agent.name),
        None => format!("{}\n{}", data.heading, agent.name),
    };
    row.row.set_tooltip_text(Some(&tooltip));
    // The name first: it is what the user looks for.
    let label = match state {
        Some(state) => format!("{}, {state}, {}", agent.name, data.heading),
        None => format!("{}, {}", agent.name, data.heading),
    };
    set_label(&row.row, &row.label, label);
}

/// Gives `image` the icon `icon`, only when it changed: GTK draws the window again at each
/// `set_icon_name`, also with the same name, and the rows are filled again at each title
/// change.
fn set_icon(image: &gtk::Image, icon: Option<&str>) {
    if image.icon_name().as_deref() != icon {
        image.set_icon_name(icon);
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
/// window comes to the front, as with `kukka focus --pane`.
fn go_to(pane: PaneId) {
    with_ws(Workspace::end_sidebar_navigation);
    if !with_ws(|ws| ws.activate_pane(pane)) {
        return;
    }
    if let Some(app) = KukkaApplication::get() {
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
    if let Some(app) = KukkaApplication::get() {
        app.pump();
        // The space shows already: the focus goes back to its terminal.
        if !changed
            && let Some(win) = with_ws(|ws| ws.window_of_space(space)).and_then(|w| app.window(w))
        {
            win.focus_terminal();
        }
    }
}

/// The items of the context menu of the row of `space`.
fn row_menu(space: SpaceId) -> gio::Menu {
    let target = space.get().to_variant();
    let menu = gio::Menu::new();
    let rename = gio::MenuItem::new(Some("Rename Space…"), None);
    rename.set_action_and_target_value(Some("win.space-rename"), Some(&target));
    menu.append_item(&rename);
    let close = gio::MenuItem::new(Some("Close Space"), None);
    close.set_action_and_target_value(Some("win.space-close"), Some(&target));
    menu.append_item(&close);
    menu
}

/// Runs the action of the item of `menu` with the label `label`, as a click on it does.
fn activate_item(widget: &impl IsA<gtk::Widget>, menu: &gio::Menu, label: &str) -> bool {
    let attribute = |i: i32, name: &str| menu.item_attribute_value(i, name, None);
    (0..menu.n_items()).any(|i| {
        let found = attribute(i, "label").and_then(|l| l.get::<String>()) == Some(label.into());
        let action = attribute(i, "action").and_then(|a| a.get::<String>());
        match (found, action) {
            (true, Some(action)) => widget
                .activate_action(&action, attribute(i, "target").as_ref())
                .is_ok(),
            _ => false,
        }
    })
}

/// Opens `menu` for the row of `space`, at `x`, `y` of `list`.
fn show_menu(menu: &gtk::PopoverMenu, list: &gtk::ListBox, space: SpaceId, x: f64, y: f64) {
    let Some(parent) = menu.parent() else {
        return;
    };
    let at = list
        .compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32))
        .unwrap_or_else(|| gtk::graphene::Point::new(x as f32, y as f32));
    menu.set_menu_model(Some(&row_menu(space)));
    let rect = gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1);
    menu.set_pointing_to(Some(&rect));
    menu.popup();
}
