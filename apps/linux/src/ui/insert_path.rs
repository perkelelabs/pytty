//! Insert Path (`insert_path`, docs/core-api.md "Insert Path"): a small list of the folder
//! of a pane's shell, at its text cursor. Typed text filters the rows; Up and Down select;
//! Tab or Right completes a file name into the filter (from its start, like a shell) or goes
//! into a folder, Left goes up; Enter types the selected path, quoted for the shell
//! (`insert_path_commit`); Escape closes. The list also closes when the
//! focus leaves it or the pane goes out of view. While the input method of the filter
//! composes, it gets every key. When the core has no folder for the pane, the same popup
//! says why: Escape, Enter and Space close it, and any other key closes it and goes to the
//! pane.
//!
//! The popup is a child of the window (`PyTTYWindow::popup_layer`), not a `GtkPopover`: a
//! popover is a surface of its own, and when it takes the keyboard the window becomes
//! inactive, which hides the hotkey window (issue 30). In the window it takes the keyboard as
//! the find panel does.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use pytty_core::{PaneId, PathCompletion, PathItem, PathItemKind, PathList};

use super::app::{PyTTYApplication, with_ws};
use super::palette::highlight;
use super::terminal::TerminalWidget;
use super::window::PyTTYWindow;

/// The width of the list (logical pixels), less in a narrower window.
const WIDTH: i32 = 360;
/// The rows scroll above this height.
const ROWS_HEIGHT: i32 = 260;
/// The least gap between the popup and the edges of the panes.
pub const MARGIN: i32 = 6;

thread_local! {
    /// The open popup. One at a time: the core reads one folder at a time.
    static OPEN: RefCell<Option<Rc<Popup>>> = const { RefCell::new(None) };
}

struct Popup {
    pane: PaneId,
    root: gtk::Box,
    terminal: glib::WeakRef<TerminalWidget>,
    /// The cursor cell when the popup opened, in the coordinates of the terminal.
    anchor: gdk::Rectangle,
    unmap: RefCell<Option<glib::SignalHandlerId>>,
    /// `None` when the popup only says why there is no list.
    list: Option<List>,
}

struct List {
    directory: RefCell<PathBuf>,
    /// The input method of the filter has a pre-edit.
    composing: Rc<Cell<bool>>,
    folder: gtk::Label,
    entry: gtk::SearchEntry,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    view: gtk::ListView,
    rows: gtk::ScrolledWindow,
    status: gtk::Label,
}

/// `AppUi::InsertPath`: opens the list at the cursor of `terminal` (or says why there is
/// none), in place of an open one.
pub fn open(win: &PyTTYWindow, terminal: &TerminalWidget, pane: PaneId) {
    if let Some(open) = OPEN.with_borrow(Clone::clone) {
        close(&open);
    }
    // A pane out of view (another tab, a hidden window) has no cursor to show it at.
    if !terminal.is_mapped() {
        return;
    }
    let anchor = terminal
        .cursor_rect()
        .unwrap_or_else(|| gdk::Rectangle::new(terminal.width() / 2, terminal.height() / 2, 1, 1));
    let start = with_ws(|ws| ws.insert_path_start(pane));
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["pytty-insert-path"])
        .accessible_role(match start {
            Ok(_) => gtk::AccessibleRole::Group,
            Err(_) => gtk::AccessibleRole::Alert,
        })
        .build();
    let list = match start {
        Ok(start) => {
            root.update_property(&[gtk::accessible::Property::Label("Insert Path")]);
            Some(List::new(&root, start.directory))
        }
        Err(why) => {
            let why = why.to_string();
            root.update_property(&[gtk::accessible::Property::Label(&why)]);
            root.append(
                &gtk::Label::builder()
                    .label(why)
                    .margin_start(6)
                    .margin_end(6)
                    .build(),
            );
            // It takes the keys, so that the first one closes it.
            root.set_focusable(true);
            None
        }
    };
    let popup = Rc::new(Popup {
        pane,
        root: root.clone(),
        terminal: terminal.downgrade(),
        anchor,
        unmap: RefCell::default(),
        list,
    });
    let weak = Rc::downgrade(&popup);
    let id = terminal.connect_unmap(glib::clone!(
        #[strong]
        weak,
        move |_| close_weak(&weak)
    ));
    popup.unmap.replace(Some(id));
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(glib::clone!(
        #[strong]
        weak,
        move |_| close_weak(&weak)
    ));
    root.add_controller(focus);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |keys, key, _, state| {
        let modifier = keys
            .current_event()
            .and_then(|event| event.downcast::<gdk::KeyEvent>().ok())
            .is_some_and(|event| event.is_modifier());
        match weak.upgrade() {
            Some(popup) => popup.key(keys, key, state, modifier),
            None => glib::Propagation::Proceed,
        }
    });
    root.add_controller(keys);

    OPEN.with_borrow_mut(|open| *open = Some(popup.clone()));
    win.popup_layer().add_overlay(&root);
    match &popup.list {
        Some(list) => {
            popup.refresh();
            list.entry.grab_focus();
        }
        None => {
            root.grab_focus();
        }
    }
}

/// `WorkspaceEvent::InsertPathReady`: the folder that the list of `pane` asked for is read.
pub fn ready(pane: PaneId) {
    if let Some(popup) = OPEN.with_borrow(Clone::clone).filter(|p| p.pane == pane) {
        popup.refresh();
    }
}

/// `GtkOverlay::get-child-position` of the popup layer: the popup under the cursor cell, or
/// over it where there is no room under it, inside the layer.
pub fn position(layer: &gtk::Overlay, child: &gtk::Widget) -> Option<gdk::Rectangle> {
    let popup = OPEN.with_borrow(Clone::clone)?;
    if popup.root.upcast_ref::<gtk::Widget>() != child {
        return None;
    }
    let anchor = popup.anchor_in(layer)?;
    let (min, natural, ..) = child.measure(gtk::Orientation::Horizontal, -1);
    // The reason is as wide as its text.
    let wanted = if popup.list.is_some() { WIDTH } else { natural };
    let width = wanted.min(layer.width() - 2 * MARGIN).max(min);
    let (min, natural, ..) = child.measure(gtk::Orientation::Vertical, width);
    let height = natural.min(layer.height() - 2 * MARGIN).max(min);
    let (x, y) = place(anchor, (width, height), (layer.width(), layer.height()));
    Some(gdk::Rectangle::new(x, y, width, height))
}

/// Where a popup of `size` goes for the cursor cell `anchor` in an area of `area`: its left
/// edge at the cell, under the row of the cell, or over it when only that fits; moved in
/// from the edges by `MARGIN`.
fn place(anchor: gdk::Rectangle, size: (i32, i32), area: (i32, i32)) -> (i32, i32) {
    let fit = |start: i32, length: i32, room: i32| start.min(room - MARGIN - length).max(MARGIN);
    let below = anchor.y() + anchor.height();
    let above = anchor.y() - size.1;
    let y = if below + size.1 <= area.1 - MARGIN || above < MARGIN {
        below
    } else {
        above
    };
    (fit(anchor.x(), size.0, area.0), fit(y, size.1, area.1))
}

/// The popup is open in `win`.
pub fn is_open(win: &PyTTYWindow) -> bool {
    let layer = win.popup_layer().upcast_ref::<gtk::Widget>().clone();
    OPEN.with_borrow(|open| {
        open.as_ref()
            .is_some_and(|popup| popup.root.parent() == Some(layer))
    })
}

/// The open popup of `win`: its root and the cursor cell in the coordinates of the popup
/// layer (debug scripts).
pub fn debug_open(win: &PyTTYWindow) -> Option<(gtk::Widget, gdk::Rectangle)> {
    let popup = OPEN.with_borrow(Clone::clone)?;
    let layer = win.popup_layer();
    if popup.root.parent().as_ref() != Some(layer.upcast_ref()) {
        return None;
    }
    Some((popup.root.clone().upcast(), popup.anchor_in(layer)?))
}

fn close_weak(popup: &Weak<Popup>) {
    if let Some(popup) = popup.upgrade() {
        close(&popup);
    }
}

/// Closes `popup` if it is the open one: the core forgets the folder, and the pane gets the
/// focus back.
fn close(popup: &Rc<Popup>) {
    let open = OPEN.with_borrow_mut(|open| match open {
        Some(current) if Rc::ptr_eq(current, popup) => open.take(),
        _ => None,
    });
    if open.is_none() {
        return;
    }
    with_ws(|ws| ws.insert_path_end(popup.pane));
    let terminal = popup.terminal.upgrade();
    if let (Some(terminal), Some(id)) = (&terminal, popup.unmap.take()) {
        terminal.disconnect(id);
    }
    // Before the popup goes: a focus widget that goes gives the focus to the window. A click
    // in another pane keeps the focus there.
    let root = popup.root.upcast_ref::<gtk::Widget>();
    let focused = root
        .root()
        .and_then(|window| window.focus())
        .is_some_and(|focus| &focus == root || focus.is_ancestor(root));
    if let Some(terminal) = terminal.filter(|t| focused && t.is_mapped()) {
        terminal.grab_focus();
    }
    // Hidden now, out of the window after this event: the focus change that closes it still
    // walks the widgets that had the focus.
    popup.root.set_visible(false);
    glib::idle_add_local_once(glib::clone!(
        #[strong(rename_to = root)]
        popup.root,
        move || {
            if let Some(layer) = root.parent().and_downcast::<gtk::Overlay>() {
                layer.remove_overlay(&root);
            }
        }
    ));
}

impl Popup {
    /// The cursor cell when the popup opened, in the coordinates of `layer`.
    fn anchor_in(&self, layer: &gtk::Overlay) -> Option<gdk::Rectangle> {
        let a = self.anchor;
        let at = self
            .terminal
            .upgrade()?
            .compute_point(layer, &graphene::Point::new(a.x() as f32, a.y() as f32))?;
        Some(gdk::Rectangle::new(
            at.x() as i32,
            at.y() as i32,
            a.width(),
            a.height(),
        ))
    }

    /// A key pressed in the popup (`keys` has its event) with the modifiers `state`;
    /// `modifier`: a key such as Shift alone.
    fn key(
        self: &Rc<Self>,
        keys: &gtk::EventControllerKey,
        key: gdk::Key,
        state: gdk::ModifierType,
        modifier: bool,
    ) -> glib::Propagation {
        let composing = self.list.as_ref().is_some_and(|list| list.composing.get());
        match key_use(key, state, self.list.is_some(), composing, modifier) {
            KeyUse::Pass => return glib::Propagation::Proceed,
            KeyUse::Keep => {}
            KeyUse::Close => close(self),
            KeyUse::CloseAndPass => {
                close(self);
                // GTK goes on with the widgets that the key had at its start: the pane is
                // not among them.
                let typed = self.terminal.upgrade().is_some_and(|t| keys.forward(&t));
                if !typed {
                    return glib::Propagation::Proceed;
                }
            }
            KeyUse::Select(step) => self.list.iter().for_each(|list| list.select_by(step)),
            KeyUse::Complete => self.complete(),
            KeyUse::Up => {
                let parent = self
                    .list
                    .as_ref()
                    .and_then(|list| list.directory.borrow().parent().map(PathBuf::from));
                if let Some(parent) = parent {
                    self.go(parent);
                }
            }
            KeyUse::Commit => self.commit(),
        }
        glib::Propagation::Stop
    }

    /// Tab or Right: completes a file name into the filter (keeping the list open) or goes
    /// into a folder (`Workspace::insert_path_complete`).
    fn complete(self: &Rc<Self>) {
        let Some(list) = &self.list else { return };
        let directory = list.directory.borrow().clone();
        let query = list.entry.text();
        let selected = usize::try_from(list.selection.selected()).unwrap_or(usize::MAX);
        match with_ws(|ws| ws.insert_path_complete(&directory, &query, selected)) {
            PathCompletion::None => {}
            PathCompletion::Query(text) => {
                // `changed` refreshes the list; move the cursor to the end so typing continues.
                list.entry.set_text(&text);
                list.entry.set_position(-1);
            }
            PathCompletion::Folder(folder) => self.go(folder),
        }
    }

    /// Shows `folder` with an empty filter.
    fn go(self: &Rc<Self>, folder: PathBuf) {
        let Some(list) = &self.list else { return };
        list.directory.replace(folder);
        if list.entry.text().is_empty() {
            self.refresh();
        } else {
            // `changed` refreshes.
            list.entry.set_text("");
        }
    }

    /// Types the path of the selected row (asking first when the core says so) and closes.
    fn commit(self: &Rc<Self>) {
        let Some(list) = &self.list else { return };
        let Some(item) = list.selected() else { return };
        let path = list.directory.borrow().join(&item.name);
        let pane = self.pane;
        close(self);
        let typed = with_ws(|ws| ws.insert_path_commit(pane, &path));
        if let Some(app) = PyTTYApplication::get() {
            app.paste_quoted(pane, typed);
        }
    }

    /// Asks the core for the rows of the folder and the filter again.
    fn refresh(&self) {
        let Some(list) = &self.list else { return };
        let directory = list.directory.borrow().clone();
        list.folder.set_label(&directory.to_string_lossy());
        let query = list.entry.text();
        let (items, status) =
            match with_ws(|ws| ws.insert_path_items(self.pane, &directory, &query)) {
                PathList::Loading => (Vec::new(), "Loading…".to_owned()),
                PathList::Failed(text) => (Vec::new(), text),
                PathList::Ready(items) if items.is_empty() && query.is_empty() => {
                    (items, "No files".to_owned())
                }
                PathList::Ready(items) if items.is_empty() => (items, "No match".to_owned()),
                PathList::Ready(items) => (items, String::new()),
            };
        let rows: Vec<glib::BoxedAnyObject> =
            items.into_iter().map(glib::BoxedAnyObject::new).collect();
        list.store.splice(0, list.store.n_items(), &rows);
        list.selection.set_selected(0);
        list.rows.set_visible(status.is_empty());
        list.status.set_visible(!status.is_empty());
        list.status.set_label(&status);
    }
}

/// What a key does in the popup.
#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyUse {
    /// Not for the popup: the filter field and its input method get it.
    Pass,
    /// Taken, and nothing happens.
    Keep,
    Close,
    /// Close, and the pane gets the key.
    CloseAndPass,
    /// Move the selection by this many rows.
    Select(i64),
    /// Complete a file name into the filter or go into a folder.
    Complete,
    /// To the folder above.
    Up,
    /// Type the path of the selected row.
    Commit,
}

/// What `key` with the modifiers `state` does in the list (`list`) or in the popup that says
/// why there is none. `composing`: the input method of the filter has a pre-edit, and it gets
/// every key (Enter accepts the text, not the row). `modifier`: a key such as Shift alone.
fn key_use(
    key: gdk::Key,
    state: gdk::ModifierType,
    list: bool,
    composing: bool,
    modifier: bool,
) -> KeyUse {
    use gdk::Key;
    if !list {
        return match key {
            _ if modifier => KeyUse::Pass,
            Key::Escape | Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::space => {
                KeyUse::Close
            }
            _ => KeyUse::CloseAndPass,
        };
    }
    if composing {
        return KeyUse::Pass;
    }
    // With Shift, Ctrl, Alt or Super, Left and Right edit the filter (Shift+Left selects,
    // Ctrl+Left goes back a word), as on macOS and Windows, and Tab does nothing: it would
    // take the focus out of the list.
    let held = state.intersects(
        gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    );
    match key {
        Key::Escape => KeyUse::Close,
        Key::Up | Key::KP_Up => KeyUse::Select(-1),
        Key::Down | Key::KP_Down => KeyUse::Select(1),
        Key::Left | Key::KP_Left | Key::Right | Key::KP_Right if held => KeyUse::Pass,
        Key::Tab if held => KeyUse::Keep,
        Key::Tab | Key::Right | Key::KP_Right => KeyUse::Complete,
        Key::Left | Key::KP_Left => KeyUse::Up,
        Key::Return | Key::KP_Enter | Key::ISO_Enter => KeyUse::Commit,
        // Shift+Tab: the focus stays in the list.
        Key::ISO_Left_Tab => KeyUse::Keep,
        _ => KeyUse::Pass,
    }
}

impl List {
    fn new(root: &gtk::Box, directory: PathBuf) -> Self {
        let folder = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Start)
            .css_classes(["caption", "dim-label"])
            .build();
        let entry = gtk::SearchEntry::builder()
            .placeholder_text("Filter")
            .build();
        entry.update_property(&[gtk::accessible::Property::Label("Filter files and folders")]);
        let composing = Rc::new(Cell::new(false));
        if let Some(text) = entry.delegate().and_downcast::<gtk::Text>() {
            text.connect_preedit_changed(glib::clone!(
                #[strong]
                composing,
                move |_, preedit| composing.set(!preedit.is_empty())
            ));
        }
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(true)
            .build();
        let view = gtk::ListView::builder()
            .model(&selection)
            .factory(&row_factory())
            .css_classes(["navigation-sidebar"])
            .build();
        let rows = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(ROWS_HEIGHT)
            .child(&view)
            .build();
        let status = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .margin_start(6)
            .margin_end(6)
            .margin_bottom(6)
            .build();
        root.append(&folder);
        root.append(&entry);
        root.append(&rows);
        root.append(&status);
        // Typing on a row goes to the filter.
        entry.set_key_capture_widget(Some(root));
        let list = Self {
            directory: RefCell::new(directory),
            composing,
            folder,
            entry,
            store,
            selection,
            view,
            rows,
            status,
        };
        list.entry.connect_changed(glib::clone!(
            #[weak]
            root,
            move |_| {
                if let Some(popup) = OPEN.with_borrow(Clone::clone).filter(|p| p.root == root) {
                    popup.refresh();
                }
            }
        ));
        // A double click (or Enter on a row) types its path, as Enter in the filter does.
        list.view.connect_activate(glib::clone!(
            #[weak]
            root,
            move |_, _| {
                if let Some(popup) = OPEN.with_borrow(Clone::clone).filter(|p| p.root == root) {
                    popup.commit();
                }
            }
        ));
        list
    }

    fn selected(&self) -> Option<PathItem> {
        let row = self.selection.selected_item()?;
        let row = row.downcast_ref::<glib::BoxedAnyObject>()?;
        Some(row.borrow::<PathItem>().clone())
    }

    fn select_by(&self, step: i64) {
        let n = i64::from(self.selection.n_items());
        if n > 0 {
            let next = (i64::from(self.selection.selected()) + step).clamp(0, n - 1) as u32;
            self.selection.set_selected(next);
            self.view.scroll_to(next, gtk::ListScrollFlags::NONE, None);
        }
    }
}

/// Rows: a folder or file icon and the name with the matched characters in bold.
fn row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row = gtk::Box::builder().spacing(8).build();
        row.append(&gtk::Image::new());
        row.append(
            &gtk::Label::builder()
                .xalign(0.0)
                .use_markup(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build(),
        );
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(data), Some(row)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child(),
        ) else {
            return;
        };
        let data = data.borrow::<PathItem>();
        let (Some(icon), Some(name)) = (
            row.first_child().and_downcast::<gtk::Image>(),
            row.last_child().and_downcast::<gtk::Label>(),
        ) else {
            return;
        };
        icon.set_icon_name(Some(match data.kind {
            PathItemKind::Folder => "folder-symbolic",
            PathItemKind::File => "text-x-generic-symbolic",
        }));
        name.set_markup(&highlight(&data.name, &data.matched));
    });
    factory
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_popup_goes_under_the_cursor_or_over_it() {
        let cell = |x, y| gdk::Rectangle::new(x, y, 8, 16);
        // Room under the cursor row.
        assert_eq!(place(cell(80, 100), (360, 200), (800, 600)), (80, 116));
        // No room under it: over the row.
        assert_eq!(place(cell(80, 500), (360, 200), (800, 600)), (80, 300));
        // Room on neither side: under it, moved up into the area.
        assert_eq!(place(cell(80, 150), (360, 500), (800, 600)), (80, 94));
        // At the right edge: moved to the left.
        assert_eq!(place(cell(700, 100), (360, 200), (800, 600)), (434, 116));
        // A window narrower than the popup: at the margin.
        assert_eq!(place(cell(10, 10), (360, 100), (300, 600)), (MARGIN, 26));
    }

    #[test]
    fn keys_of_the_list() {
        let none = gdk::ModifierType::empty();
        let list = |key| key_use(key, none, true, false, false);
        assert_eq!(list(gdk::Key::Return), KeyUse::Commit);
        assert_eq!(list(gdk::Key::Escape), KeyUse::Close);
        assert_eq!(list(gdk::Key::Tab), KeyUse::Complete);
        assert_eq!(list(gdk::Key::Right), KeyUse::Complete);
        assert_eq!(list(gdk::Key::KP_Right), KeyUse::Complete);
        assert_eq!(list(gdk::Key::Left), KeyUse::Up);
        assert_eq!(list(gdk::Key::Down), KeyUse::Select(1));
        assert_eq!(list(gdk::Key::a), KeyUse::Pass);
    }

    #[test]
    fn with_a_modifier_left_and_right_edit_the_filter() {
        use gdk::ModifierType as M;
        let list = |key, state| key_use(key, state, true, false, false);
        for state in [M::SHIFT_MASK, M::CONTROL_MASK, M::ALT_MASK, M::SUPER_MASK] {
            for key in [gdk::Key::Left, gdk::Key::Right, gdk::Key::KP_Left] {
                assert_eq!(list(key, state), KeyUse::Pass, "{key:?} {state:?}");
            }
            // Tab would move the focus out of the list.
            assert_eq!(list(gdk::Key::Tab, state), KeyUse::Keep, "{state:?}");
        }
        // Shift+Tab is a key of its own.
        assert_eq!(list(gdk::Key::ISO_Left_Tab, M::SHIFT_MASK), KeyUse::Keep);
        // Caps Lock is no modifier.
        assert_eq!(list(gdk::Key::Left, M::LOCK_MASK), KeyUse::Up);
    }

    #[test]
    fn the_input_method_gets_every_key_while_it_composes() {
        let none = gdk::ModifierType::empty();
        for key in [
            gdk::Key::Return,
            gdk::Key::Escape,
            gdk::Key::Tab,
            gdk::Key::Left,
            gdk::Key::Right,
            gdk::Key::Up,
            gdk::Key::Down,
        ] {
            assert_eq!(
                key_use(key, none, true, true, false),
                KeyUse::Pass,
                "{key:?}"
            );
        }
    }

    #[test]
    fn keys_of_the_reason() {
        let none = gdk::ModifierType::empty();
        let reason = |key| key_use(key, none, false, false, false);
        assert_eq!(reason(gdk::Key::Escape), KeyUse::Close);
        assert_eq!(reason(gdk::Key::Return), KeyUse::Close);
        assert_eq!(reason(gdk::Key::space), KeyUse::Close);
        // Typing goes on in the pane, a shortcut runs.
        assert_eq!(reason(gdk::Key::l), KeyUse::CloseAndPass);
        assert_eq!(reason(gdk::Key::T), KeyUse::CloseAndPass);
        // Shift alone, before a capital letter, keeps the popup.
        let shift = gdk::ModifierType::SHIFT_MASK;
        assert_eq!(
            key_use(gdk::Key::Shift_L, shift, false, false, true),
            KeyUse::Pass
        );
    }
}
