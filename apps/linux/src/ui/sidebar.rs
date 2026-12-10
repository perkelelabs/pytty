//! The sidebar at the left edge of a window, for all tabs of the window: the list of its
//! spaces, one row for each space with its status, its number and its name. The agents
//! list goes below the spaces list.
//!
//! The core decides when the sidebar shows (`Workspace::sidebar_shown`: two or more spaces,
//! or the override of `toggle_sidebar`). A click on a row shows its space. The context menu
//! of a row has Rename Space and Close Space (the window actions `space-rename` and
//! `space-close`). The rows do not take the keyboard focus: it stays in the terminal.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::{LayoutNodeKind, PaneId, SpaceId, SpaceSnapshot, WindowId, Workspace};

use super::app::{KukkaApplication, with_ws};
use super::pane_status::{self, StatusMark};

/// The width of the sidebar in logical pixels. The panes of the window get narrower by this
/// width (and the separator) when the sidebar shows.
const WIDTH: i32 = 200;

/// The widgets of one row.
struct Row {
    row: gtk::ListBoxRow,
    status: gtk::Image,
    number: gtk::Label,
    name: gtk::Label,
}

/// What a row shows: the data of a space as plain values.
#[derive(Clone, Debug, PartialEq)]
pub struct RowData {
    pub space: SpaceId,
    pub number: usize,
    pub name: String,
    pub status: Option<StatusMark>,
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
    /// The `spaces_revision` of the rows that show.
    revision: Cell<Option<u64>>,
}

impl Sidebar {
    pub fn new() -> Self {
        let heading = gtk::Label::builder()
            .label("Spaces")
            .xalign(0.0)
            .margin_start(12)
            .margin_top(8)
            .margin_bottom(2)
            .css_classes(["heading", "dim-label"])
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .focusable(false)
            .css_classes(["navigation-sidebar"])
            .build();
        list.update_property(&[gtk::accessible::Property::Label("Spaces")]);
        // The agents list comes here, below the spaces.
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        content.append(&heading);
        content.append(&list);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(WIDTH)
            .vexpand(true)
            .child(&content)
            .build();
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
            revision: Cell::default(),
        }
    }

    /// Shows or hides the sidebar of `window` as the core says, and reads the rows again
    /// when the spaces changed since the last read (`spaces_revision`).
    pub fn refresh(&self, window: WindowId) {
        let (shown, revision) = with_ws(|ws| (ws.sidebar_shown(window), ws.spaces_revision()));
        self.root.set_visible(shown);
        if !shown {
            // A hidden sidebar does not follow the spaces: it reads them when it shows.
            self.revision.set(None);
            return;
        }
        if self.revision.get() != Some(revision) {
            self.revision.set(Some(revision));
            self.update(window);
        }
    }

    /// Reads the status of the spaces again: a pane of `window` reported a new status.
    pub fn refresh_status(&self, window: WindowId) {
        if self.root.get_visible() {
            self.update(window);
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
            status: pane_status::most_urgent(ws, &panes_of(space)),
        })
        .collect();
    Some((rows, all.active_space))
}

/// The panes of all tabs of `space`.
fn panes_of(space: &SpaceSnapshot) -> Vec<PaneId> {
    let nodes = space.tabs.iter().flat_map(|tab| &tab.nodes);
    nodes
        .filter_map(|node| match node.kind {
            LayoutNodeKind::Pane(pane) => Some(pane),
            LayoutNodeKind::Split { .. } => None,
        })
        .collect()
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
    row.status
        .set_icon_name(data.status.as_ref().map(|status| status.icon));
    let tooltip = match &data.status {
        Some(status) => format!("{}\n{}", data.name, status.tooltip),
        None => data.name.clone(),
    };
    row.row.set_tooltip_text(Some(&tooltip));
    let label = match &data.status {
        Some(status) => format!("Space {}, {}, {}", data.number, data.name, status.tooltip),
        None => format!("Space {}, {}", data.number, data.name),
    };
    row.row
        .update_property(&[gtk::accessible::Property::Label(&label)]);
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
