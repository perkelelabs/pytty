//! The menu bar of a terminal window: File, Edit, View, Profiles, Window and Help, which
//! `menus::menu_bar` builds from the core's layout (`pytty_core::menu_bar`). With
//! `window.menu_bar = "alt"` a tap of Alt ([`AltTap`]) shows it over the top row (a
//! `GtkOverlay` child), so the grid keeps its size and programs get no resize. With
//! `"always"` it is the first top bar of the toolbar view. A tap opens its first menu, as F10
//! does in GTK; the window hides the bar again when its menu closes.
//!
//! The titles share one menu (a `GtkPopoverMenu`): a move to the next menu changes the
//! content and the place of the open menu, and opens no new one (ADR 0024). Left and Right go
//! round the titles, a motion of the pointer onto a title opens its menu, and a click on the
//! bar keeps a menu open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use pytty_core::MenuBarMode;

/// A key or pointer event for [`AltTap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Alt_L or Alt_R went down; `alone`: no other modifier and no mouse button was held.
    AltDown {
        alone: bool,
    },
    AltUp,
    /// Any other key went down, AltGr too.
    OtherKey,
    /// A mouse button, a touch, a scroll, or the pointer that leaves the window.
    Pointer,
    /// The window lost the keyboard focus.
    FocusLost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TapState {
    #[default]
    Idle,
    /// Alt is down alone, nothing else happened since.
    Down,
    /// Alt is down, but the release is no tap.
    Spoiled,
}

/// A press and a release of Alt with no other key and no mouse button between them. A long
/// hold is a tap too: modifier keys do not repeat.
#[derive(Clone, Copy, Debug, Default)]
pub struct AltTap(TapState);

impl AltTap {
    /// True when `input` ends a tap.
    pub fn feed(&mut self, input: Input) -> bool {
        let (state, tap) = match (self.0, input) {
            (TapState::Idle, Input::AltDown { alone: true }) => (TapState::Down, false),
            // The other Alt key while one is down.
            (_, Input::AltDown { .. }) => (TapState::Spoiled, false),
            (state, Input::AltUp) => (TapState::Idle, state == TapState::Down),
            (TapState::Idle, Input::OtherKey | Input::Pointer) => (TapState::Idle, false),
            (_, Input::OtherKey | Input::Pointer) => (TapState::Spoiled, false),
            (_, Input::FocusLost) => (TapState::Idle, false),
        };
        self.0 = state;
        tap
    }
}

const MODIFIERS: gdk::ModifierType = gdk::ModifierType::SHIFT_MASK
    .union(gdk::ModifierType::CONTROL_MASK)
    .union(gdk::ModifierType::ALT_MASK)
    .union(gdk::ModifierType::SUPER_MASK)
    .union(gdk::ModifierType::HYPER_MASK)
    .union(gdk::ModifierType::META_MASK);

/// The modifiers and mouse buttons that, held at the press of Alt, make it no tap (a mouse
/// button: a block selection). Alt's own masks are not in it: a state can show Alt before
/// its press (GNOME 46 does so in an open menu), and a second Alt key spoils the tap in
/// [`AltTap`].
const NOT_ALONE: gdk::ModifierType = MODIFIERS
    .difference(gdk::ModifierType::ALT_MASK)
    .difference(gdk::ModifierType::META_MASK)
    .union(gdk::ModifierType::BUTTON1_MASK)
    .union(gdk::ModifierType::BUTTON2_MASK)
    .union(gdk::ModifierType::BUTTON3_MASK)
    .union(gdk::ModifierType::BUTTON4_MASK)
    .union(gdk::ModifierType::BUTTON5_MASK);

fn is_alt(key: gdk::Key) -> bool {
    matches!(key, gdk::Key::Alt_L | gdk::Key::Alt_R)
}

/// The input of a key press. `state` has the modifiers before the press. AltGr
/// (`ISO_Level3_Shift`) is another key.
pub fn key_pressed(key: gdk::Key, state: gdk::ModifierType) -> Input {
    if is_alt(key) {
        Input::AltDown {
            alone: !state.intersects(NOT_ALONE),
        }
    } else {
        Input::OtherKey
    }
}

/// F10 without a modifier: the key that opens the menus of a GTK window.
pub fn is_f10(key: gdk::Key, state: gdk::ModifierType) -> bool {
    key == gdk::Key::F10 && !state.intersects(MODIFIERS)
}

/// The input of a key release: only the release of Alt counts. With Shift down the Alt key
/// gives Meta_L in most layouts, so the release of Meta also ends a press of Alt. A press of
/// Meta is another key: some layouts give it to the Windows key.
pub fn key_released(key: gdk::Key) -> Option<Input> {
    (is_alt(key) || matches!(key, gdk::Key::Meta_L | gdk::Key::Meta_R)).then_some(Input::AltUp)
}

/// Where the bar is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Its own row above the top row.
    Row,
    /// Over the top row, shown only after a tap of Alt.
    Overlay,
}

/// `always` gives the bar a row, but full screen hides the rows at the top, as it hides the
/// top row: there a tap shows the bar over the terminal.
pub fn placement(mode: MenuBarMode, fullscreen: bool) -> Placement {
    match mode {
        MenuBarMode::Always if !fullscreen => Placement::Row,
        MenuBarMode::Always | MenuBarMode::Alt | MenuBarMode::Never => Placement::Overlay,
    }
}

pub struct MenuBar {
    menus: Rc<Menus>,
    /// The row of the bar: its empty part moves the window, as the top row does.
    row: gtk::WindowHandle,
    overlay: gtk::Overlay,
    /// The first top bar of the toolbar view: it holds the row with [`Placement::Row`].
    slot: gtk::Box,
    placement: Cell<Placement>,
    tap: Cell<AltTap>,
    /// The focus before the bar took it, to give back when the bar closes.
    return_focus: glib::WeakRef<gtk::Widget>,
}

type SubmenuHook = Box<dyn Fn(&gtk::Popover)>;

/// The titles and the one menu that they share.
struct Menus {
    titles: gtk::Box,
    menu: gtk::PopoverMenu,
    model: RefCell<Option<gio::MenuModel>>,
    /// The title of the content of the menu, also after the menu closed.
    current: Cell<Option<usize>>,
    /// The position of the last pointer motion over the bar or its menus, in `titles`.
    pointer: Cell<Option<(f64, f64)>>,
    /// The menu closes on purpose: a key (Escape, an item) or [`MenuBar::disengage`].
    closing: Cell<bool>,
    /// For each submenu that the menu makes (the window watches its keys).
    submenu_hook: RefCell<Option<SubmenuHook>>,
}

impl Menus {
    fn titles(&self) -> impl Iterator<Item = gtk::Widget> + use<> {
        std::iter::successors(self.titles.first_child(), |title| title.next_sibling())
            .filter(|child| !child.is::<gtk::Popover>())
    }

    fn title(&self, index: usize) -> Option<gtk::Widget> {
        self.titles().nth(index)
    }

    /// The title at `x`, `y` of `titles`.
    fn index_at(&self, x: f64, y: f64) -> Option<usize> {
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        self.titles().position(|title| {
            title
                .compute_bounds(&self.titles)
                .is_some_and(|bounds| bounds.contains_point(&at))
        })
    }

    /// Shows the menu of title `index`. An open menu stays open and gets the new content and
    /// place: GNOME Shell 46 would refuse a new menu after a key (ADR 0024).
    fn open(self: &Rc<Self>, index: usize) {
        let submenu = self
            .model
            .borrow()
            .as_ref()
            .and_then(|model| model.item_link(index as i32, gio::MENU_LINK_SUBMENU));
        let (Some(submenu), Some(title)) = (submenu, self.title(index)) else {
            return;
        };
        if self.current.replace(Some(index)) != Some(index) || self.menu.menu_model().is_none() {
            self.close_submenus();
            self.menu.set_menu_model(Some(&submenu));
            for popover in self.submenus() {
                self.watch_submenu(&popover);
            }
            // The focused item went with the old content. Without this, GTK moves the focus
            // to the first widget of the window that takes it, and the keys reach no item.
            if self.menu.is_visible() {
                self.menu.child_focus(gtk::DirectionType::TabForward);
            }
        }
        if let Some(bounds) = title.compute_bounds(&self.titles) {
            self.menu.set_pointing_to(Some(&gdk::Rectangle::new(
                bounds.x() as i32,
                bounds.y() as i32,
                bounds.width() as i32,
                bounds.height() as i32,
            )));
        }
        self.highlight();
        if !self.menu.is_visible() {
            self.menu.popup();
        }
    }

    /// Opens the title before (`-1`) or after (`1`) the current one; the ends go round.
    fn step(self: &Rc<Self>, delta: isize) {
        let count = self.titles().count();
        if count > 0 {
            self.open(neighbour(self.current.get().unwrap_or(0), count, delta));
        }
    }

    /// The title of the open menu has the look of a selected title.
    fn highlight(&self) {
        let open = self.menu.is_visible().then(|| self.current.get()).flatten();
        for (index, title) in self.titles().enumerate() {
            if Some(index) == open {
                title.set_state_flags(gtk::StateFlags::SELECTED, false);
            } else {
                title.unset_state_flags(gtk::StateFlags::SELECTED);
            }
        }
    }

    /// The pointer moved to `x`, `y` of `titles`. A motion to the last position is no move: a
    /// pointer that rests on a title does not take the menu from the keys. While a menu is
    /// open, a move onto another title opens its menu.
    fn pointer_at(self: &Rc<Self>, x: f64, y: f64) {
        let moved = self
            .pointer
            .replace(Some((x, y)))
            .is_none_or(|(px, py)| (x - px).abs() >= 1.0 || (y - py).abs() >= 1.0);
        if moved
            && self.menu.is_visible()
            && let Some(index) = self.index_at(x, y)
            && Some(index) != self.current.get()
        {
            log::debug!("menu bar: the pointer moves onto title {index}");
            self.open(index);
        }
    }

    /// The submenus of the open menu (Edit > Find): popovers of their own, with grabs.
    /// Closes the open submenus before the menu changes its content. GTK forgets an open
    /// submenu only at Left in it (`gtk_popover_menu_focus`); else the menu keeps a pointer
    /// to the submenu that the new content frees, and the next key crashes. So, for each
    /// open submenu from the deepest: the focus goes into it (a fast key can come before
    /// the submenu takes it), then the menu moves the focus Left, as the Left key does.
    /// Meanwhile no menu has `cascade-popdown`, so that the menu stays open (see
    /// [`close_only_submenu_on_left`]).
    fn close_submenus(&self) {
        let submenus = self.submenus();
        if !submenus.iter().any(|s| s.is_visible()) {
            return;
        }
        let menus: Vec<gtk::Popover> = std::iter::once(self.menu.clone().upcast())
            .chain(submenus.iter().cloned())
            .collect();
        let cascades: Vec<bool> = menus.iter().map(|m| m.is_cascade_popdown()).collect();
        for menu in &menus {
            menu.set_cascade_popdown(false);
        }
        while let Some(deepest) = submenus.iter().rev().find(|s| s.is_visible()) {
            deepest.child_focus(gtk::DirectionType::TabForward);
            self.menu.child_focus(gtk::DirectionType::Left);
            if deepest.is_visible() {
                break;
            }
        }
        for (menu, cascade) in menus.iter().zip(cascades) {
            menu.set_cascade_popdown(cascade);
        }
    }

    fn submenus(&self) -> Vec<gtk::Popover> {
        fn collect(widget: &gtk::Widget, out: &mut Vec<gtk::Popover>) {
            let mut child = widget.first_child();
            while let Some(c) = child {
                if let Some(popover) = c.downcast_ref::<gtk::Popover>() {
                    out.push(popover.clone());
                }
                collect(&c, out);
                child = c.next_sibling();
            }
        }
        let mut submenus = Vec::new();
        collect(self.menu.upcast_ref(), &mut submenus);
        submenus
    }

    /// The keys and the pointer motion of `popover`, the menu or a submenu: an open popover
    /// grabs the input, so the bar gets no motion then.
    fn watch_popover(self: &Rc<Self>, popover: &gtk::Popover, submenu: bool) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = menus)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |keys, key, _, _| menus.key_pressed(keys, key, submenu)
        ));
        popover.add_controller(keys);
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = menus)]
            self,
            move |motion, x, y| {
                let at = gtk::graphene::Point::new(x as f32, y as f32);
                if let Some(at) = motion
                    .widget()
                    .and_then(|widget| widget.compute_point(&menus.titles, &at))
                {
                    menus.pointer_at(at.x().into(), at.y().into());
                }
            }
        ));
        popover.add_controller(motion);
    }

    fn watch_submenu(self: &Rc<Self>, submenu: &gtk::Popover) {
        self.watch_popover(submenu, true);
        close_only_submenu_on_left(submenu);
        if let Some(hook) = self.submenu_hook.borrow().as_ref() {
            hook(submenu);
        }
    }

    /// Left and Right move to the next menu, except on an item with a submenu (Right opens
    /// it) and in a submenu (Left closes it). Escape and the keys that choose an item close
    /// the menu on purpose.
    fn key_pressed(
        self: &Rc<Self>,
        keys: &gtk::EventControllerKey,
        key: gdk::Key,
        submenu: bool,
    ) -> glib::Propagation {
        let on_submenu_item = || {
            keys.widget()
                .and_then(|popover| popover.root())
                .and_then(|root| root.focus())
                .is_some_and(|item| {
                    item.find_property("popover").is_some()
                        && item.property::<Option<gtk::Popover>>("popover").is_some()
                })
        };
        match key {
            gdk::Key::Right | gdk::Key::KP_Right if !on_submenu_item() => self.step(1),
            gdk::Key::Left | gdk::Key::KP_Left if !submenu => self.step(-1),
            gdk::Key::Escape
            | gdk::Key::Return
            | gdk::Key::KP_Enter
            | gdk::Key::ISO_Enter
            | gdk::Key::space => {
                self.closing.set(true);
                return glib::Propagation::Proceed;
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }
}

/// The index `delta` steps from `index` among `count` titles; the ends go round.
fn neighbour(index: usize, count: usize, delta: isize) -> usize {
    (index as isize + delta).rem_euclid(count as isize) as usize
}

/// Left in `submenu` closes only the submenu, as GTK means it to. GTK 4.22 closes the whole
/// menu: its menus have `cascade-popdown`, so the close of the submenu also closes each menu
/// above it.
fn close_only_submenu_on_left(submenu: &gtk::Popover) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|keys, key, _, _| {
        let parent = keys
            .widget()
            .and_then(|submenu| submenu.parent())
            .and_then(|button| button.ancestor(gtk::Popover::static_type()))
            .and_downcast::<gtk::Popover>();
        if matches!(key, gdk::Key::Left | gdk::Key::KP_Left)
            && let Some(parent) = parent
        {
            parent.set_cascade_popdown(false);
            glib::idle_add_local_once(move || parent.set_cascade_popdown(true));
        }
        glib::Propagation::Proceed
    });
    submenu.add_controller(keys);
}

impl MenuBar {
    /// A bar over `overlay` (the window's content), hidden. `top` is the top row: the bar
    /// covers it while it shows over it.
    pub fn new(overlay: &gtk::Overlay, slot: &gtk::Box, top: &gtk::Widget) -> Self {
        // Focusable: when the menu closes, GTK gives the focus to the nearest ancestor of the
        // menu that takes it, and the window then knows that the focus was in the bar.
        let titles = gtk::Box::builder()
            .css_classes(["pytty-menu-bar"])
            .accessible_role(gtk::AccessibleRole::MenuBar)
            .focusable(true)
            .build();
        let menu = gtk::PopoverMenu::builder()
            .flags(gtk::PopoverMenuFlags::NESTED)
            .position(gtk::PositionType::Bottom)
            .has_arrow(false)
            .halign(gtk::Align::Start)
            .build();
        menu.set_parent(&titles);
        let row = gtk::WindowHandle::builder()
            .child(&titles)
            .css_classes(["pytty-menu-row"])
            .visible(false)
            .build();
        overlay.add_overlay(&row);
        let top = top.downgrade();
        overlay.connect_get_child_position(move |overlay, child| {
            let (_, natural) = child.preferred_size();
            let covered = top
                .upgrade()
                .filter(|top| top.is_visible())
                .and_then(|top| top.compute_bounds(overlay))
                .map_or(0, |b| (b.y() + b.height()).ceil() as i32);
            Some(gdk::Rectangle::new(
                0,
                0,
                overlay.width(),
                natural.height().max(covered),
            ))
        });
        slot.set_visible(false);
        let menus = Rc::new(Menus {
            titles,
            menu,
            model: RefCell::new(None),
            current: Cell::new(None),
            pointer: Cell::new(None),
            closing: Cell::new(false),
            submenu_hook: RefCell::new(None),
        });
        menus.watch_popover(menus.menu.upcast_ref(), false);
        menus.menu.connect_closed(glib::clone!(
            #[weak]
            menus,
            move |_| menus.highlight()
        ));
        // A click on a title opens its menu. While a menu is open the click does not come
        // here: GTK closes the menu at the press ([`MenuBar::reopen_at`]).
        let click = gtk::GestureClick::new();
        click.connect_pressed(glib::clone!(
            #[weak]
            menus,
            move |click, _, x, y| {
                if let Some(index) = menus.index_at(x, y) {
                    click.set_state(gtk::EventSequenceState::Claimed);
                    menus.open(index);
                }
            }
        ));
        menus.titles.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak]
            menus,
            move |_, x, y| menus.pointer_at(x, y)
        ));
        menus.titles.add_controller(motion);
        Self {
            menus,
            row,
            overlay: overlay.clone(),
            slot: slot.clone(),
            placement: Cell::new(Placement::Overlay),
            tap: Cell::new(AltTap::default()),
            return_focus: glib::WeakRef::new(),
        }
    }

    /// The titles and the content of the menus.
    pub fn set_model(&self, model: &gio::MenuModel) {
        let menus = &self.menus;
        for title in menus.titles().collect::<Vec<_>>() {
            menus.titles.remove(&title);
        }
        for index in 0..model.n_items() {
            let label = model
                .item_attribute_value(index, gio::MENU_ATTRIBUTE_LABEL, None)
                .and_then(|label| label.get::<String>())
                .unwrap_or_default();
            let title = gtk::Label::builder()
                .label(label)
                .css_classes(["pytty-menu-title"])
                .accessible_role(gtk::AccessibleRole::MenuItem)
                .build();
            menus.titles.append(&title);
        }
        menus.model.replace(Some(model.clone()));
        if let Some(open) = menus.current.take().filter(|_| menus.menu.is_visible()) {
            menus.open(open);
        } else {
            menus.menu.set_menu_model(None::<&gio::MenuModel>);
        }
    }

    pub fn model(&self) -> Option<gio::MenuModel> {
        self.menus.model.borrow().clone()
    }

    /// The one menu of the bar.
    pub fn menu(&self) -> gtk::PopoverMenu {
        self.menus.menu.clone()
    }

    /// `hook` runs for each submenu that a menu makes, now and later.
    pub fn connect_submenu(&self, hook: impl Fn(&gtk::Popover) + 'static) {
        for submenu in self.menus.submenus() {
            hook(&submenu);
        }
        self.menus.submenu_hook.replace(Some(Box::new(hook)));
    }

    /// Moves the bar to `placement`; over the top row it hides until the next tap.
    pub fn place(&self, placement: Placement) {
        if self.placement.replace(placement) != placement {
            match placement {
                Placement::Row => {
                    self.overlay.remove_overlay(&self.row);
                    self.slot.append(&self.row);
                }
                Placement::Overlay => {
                    self.slot.remove(&self.row);
                    self.overlay.add_overlay(&self.row);
                }
            }
        }
        self.slot.set_visible(placement == Placement::Row);
        self.row.set_visible(placement == Placement::Row);
    }

    /// True when `input` ends a tap of Alt.
    pub fn feed(&self, input: Input) -> bool {
        let mut tap = self.tap.get();
        let done = tap.feed(input);
        self.tap.set(tap);
        done
    }

    /// Keeps `focus`, the focus widget of the window before the bar opens, unless it is in
    /// the bar.
    pub fn remember_focus(&self, focus: Option<gtk::Widget>) {
        if let Some(focus) = focus.filter(|f| !self.contains(f)) {
            self.trace(format_args!(
                "the focus goes back to {} later",
                focus.type_().name()
            ));
            self.return_focus.set(Some(&focus));
        }
    }

    /// `widget` is the bar, one of its titles, or in its menu.
    pub fn contains(&self, widget: &gtk::Widget) -> bool {
        widget == self.row.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.row)
    }

    /// The bar keeps a widget of [`Self::remember_focus`].
    pub fn keeps_return_focus(&self) -> bool {
        self.return_focus.upgrade().is_some()
    }

    /// The widget of [`Self::remember_focus`], once, while it is on screen. The window
    /// takes it at each close of the bar, also when it does not use it.
    pub fn take_return_focus(&self) -> Option<gtk::Widget> {
        let widget = self.return_focus.upgrade();
        self.return_focus.set(None);
        widget.filter(|w| w.is_mapped())
    }

    pub fn menu_open(&self) -> bool {
        self.menus.menu.is_visible()
    }

    /// The menu closed on purpose (a key or [`Self::disengage`]), not from a click; once.
    pub fn take_closing(&self) -> bool {
        self.menus.closing.replace(false)
    }

    /// A click at `x`, `y` of the window closed the menu (GTK closes it at the press, also
    /// on the bar). On the bar the menu opens again: the menu of the title there, else the
    /// menu that was open. False when the click was not on the bar.
    pub fn reopen_at(&self, window: &gtk::Widget, x: f64, y: f64) -> bool {
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        let on_bar = window
            .compute_point(&self.row, &at)
            .is_some_and(|p| self.row.contains(p.x().into(), p.y().into()));
        if !on_bar {
            return false;
        }
        let index = window
            .compute_point(&self.menus.titles, &at)
            .and_then(|p| self.menus.index_at(p.x().into(), p.y().into()))
            .or(self.menus.current.get());
        match index {
            Some(index) => {
                self.menus.open(index);
                true
            }
            None => false,
        }
    }

    /// The bar shows over the top row after a tap, or its menu is open.
    pub fn engaged(&self) -> bool {
        self.menu_open() || (self.placement.get() == Placement::Overlay && self.row.is_visible())
    }

    /// Shows the bar and opens its first menu once the bar has its place on screen (ticks
    /// come before the layout of their frame).
    pub fn engage(&self) {
        self.row.set_visible(true);
        let laid_out = Cell::new(false);
        let menus = Rc::downgrade(&self.menus);
        self.menus.titles.add_tick_callback(move |titles, _| {
            if !laid_out.replace(true) {
                return glib::ControlFlow::Continue;
            }
            if titles.is_mapped()
                && let Some(menus) = menus.upgrade()
            {
                menus.open(0);
            }
            glib::ControlFlow::Break
        });
    }

    /// Opens the first menu when the bar has its own row; false when it has none.
    pub fn open_in_row(&self) -> bool {
        let in_row = self.placement.get() == Placement::Row;
        if in_row {
            self.menus.open(0);
        }
        in_row
    }

    /// Closes the open menu, and hides the bar when it shows over the top row.
    pub fn disengage(&self) {
        // The bar sees no motion outside it: the next motion over it is a move.
        self.menus.pointer.set(None);
        if self.menus.menu.is_visible() {
            self.menus.closing.set(true);
            self.menus.menu.popdown();
        }
        if self.placement.get() == Placement::Overlay {
            self.row.set_visible(false);
        }
    }

    /// A record of the debug log (`PYTTY_LOG=debug`): `what` happened, then
    /// [`Self::debug_state`].
    pub fn trace(&self, what: std::fmt::Arguments) {
        if log::log_enabled!(log::Level::Debug) {
            log::debug!("menu bar: {what}: {}", self.debug_state());
        }
    }

    /// The state for the `menu-bar` debug step: `hidden`, `overlay` or `row`, then the title
    /// of the open menu and of its open submenu (`overlay View > Scroll`).
    pub fn debug_state(&self) -> String {
        let place = match (self.row.is_visible(), self.placement.get()) {
            (false, _) => "hidden",
            (true, Placement::Overlay) => "overlay",
            (true, Placement::Row) => "row",
        };
        let open = self
            .menus
            .menu
            .is_mapped()
            .then(|| self.menus.current.get())
            .flatten()
            .and_then(|index| self.menus.title(index))
            .and_downcast::<gtk::Label>()
            .map(|label| label.text());
        let submenu = self
            .menus
            .submenus()
            .into_iter()
            .find(|m| m.is_mapped())
            .and_then(|m| m.parent())
            .map(|button| {
                button
                    .property::<Option<String>>("text")
                    .unwrap_or_default()
            });
        match (open, submenu) {
            (Some(title), Some(sub)) => format!("{place} {title} > {sub}"),
            (Some(title), None) => format!("{place} {title}"),
            (None, _) => place.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taps(inputs: &[Input]) -> Vec<bool> {
        let mut tap = AltTap::default();
        inputs.iter().map(|i| tap.feed(*i)).collect()
    }

    const DOWN: Input = Input::AltDown { alone: true };

    #[test]
    fn a_press_and_a_release_of_alt_is_a_tap() {
        assert_eq!(taps(&[DOWN, Input::AltUp]), [false, true]);
        assert_eq!(
            taps(&[DOWN, Input::AltUp, DOWN, Input::AltUp]),
            [false, true, false, true],
            "a second tap"
        );
    }

    #[test]
    fn another_key_or_a_mouse_button_between_is_no_tap() {
        // Alt+f for readline, Alt+click and Alt+drag go to the pane.
        assert_eq!(taps(&[DOWN, Input::OtherKey, Input::AltUp]), [false; 3]);
        assert_eq!(taps(&[DOWN, Input::Pointer, Input::AltUp]), [false; 3]);
        // The next tap counts again.
        assert_eq!(
            taps(&[DOWN, Input::OtherKey, Input::AltUp, DOWN, Input::AltUp]),
            [false, false, false, false, true]
        );
    }

    /// The other Alt key while one is down. A long hold of one Alt key is a tap: modifier
    /// keys do not repeat.
    #[test]
    fn a_second_alt_press_before_the_release_is_no_tap() {
        assert_eq!(taps(&[DOWN, DOWN, Input::AltUp]), [false; 3]);
    }

    /// A block selection: the user drags with the mouse button down, then presses Alt.
    #[test]
    fn alt_pressed_during_a_mouse_drag_is_no_tap() {
        use gdk::ModifierType as M;
        for button in [
            M::BUTTON1_MASK,
            M::BUTTON2_MASK,
            M::BUTTON3_MASK,
            M::BUTTON4_MASK,
            M::BUTTON5_MASK,
        ] {
            assert_eq!(
                key_pressed(gdk::Key::Alt_L, button),
                Input::AltDown { alone: false },
                "{button:?}"
            );
        }
    }

    /// With Shift down, the Alt key gives the keysym Meta_L in most layouts: its release
    /// must end the press, so that the next tap counts.
    #[test]
    fn alt_released_as_meta_ends_the_press() {
        let none = gdk::ModifierType::empty();
        let alt = gdk::ModifierType::ALT_MASK;
        let inputs = [
            key_pressed(gdk::Key::Alt_L, none),
            key_pressed(gdk::Key::Shift_L, alt),
            key_released(gdk::Key::Meta_L).expect("the release of Alt"),
            DOWN,
            Input::AltUp,
        ];
        assert_eq!(taps(&inputs), [false, false, false, false, true]);
        // Some layouts give the Windows key Meta: its press is another key.
        assert_eq!(key_pressed(gdk::Key::Meta_L, none), Input::OtherKey);
        assert_eq!(key_pressed(gdk::Key::Meta_R, none), Input::OtherKey);
        assert_eq!(key_released(gdk::Key::Meta_R), Some(Input::AltUp));
    }

    #[test]
    fn alt_with_another_modifier_or_a_focus_loss_is_no_tap() {
        let shifted = Input::AltDown { alone: false };
        assert_eq!(taps(&[shifted, Input::AltUp]), [false; 2]);
        // Alt+Tab of the desktop: the window loses the focus while Alt is down.
        assert_eq!(taps(&[DOWN, Input::FocusLost, Input::AltUp]), [false; 3]);
        assert_eq!(taps(&[Input::OtherKey, Input::Pointer]), [false; 2]);
    }

    #[test]
    fn left_and_right_alt_count_and_altgr_does_not() {
        let none = gdk::ModifierType::empty();
        assert_eq!(key_pressed(gdk::Key::Alt_L, none), DOWN);
        assert_eq!(key_pressed(gdk::Key::Alt_R, none), DOWN);
        assert_eq!(key_released(gdk::Key::Alt_R), Some(Input::AltUp));
        assert_eq!(
            key_pressed(gdk::Key::ISO_Level3_Shift, none),
            Input::OtherKey
        );
        assert_eq!(key_released(gdk::Key::ISO_Level3_Shift), None);
        assert_eq!(key_pressed(gdk::Key::f, none), Input::OtherKey);
        assert_eq!(key_released(gdk::Key::f), None);
        assert!(is_f10(gdk::Key::F10, gdk::ModifierType::LOCK_MASK));
        assert!(!is_f10(gdk::Key::F10, gdk::ModifierType::ALT_MASK));
        assert!(!is_f10(gdk::Key::F9, gdk::ModifierType::empty()));
        // Caps Lock and Num Lock (Mod2 on X11) do not matter; Shift does.
        let locks = gdk::ModifierType::LOCK_MASK;
        assert_eq!(key_pressed(gdk::Key::Alt_L, locks), DOWN);
        assert_eq!(
            key_pressed(gdk::Key::Alt_L, gdk::ModifierType::SHIFT_MASK),
            Input::AltDown { alone: false }
        );
        // GNOME 46 gives an open menu the press of Alt with Alt (and Meta, the same key in
        // most keymaps) already in the state.
        let alt = gdk::ModifierType::ALT_MASK | gdk::ModifierType::META_MASK;
        assert_eq!(key_pressed(gdk::Key::Alt_L, alt), DOWN);
    }

    #[test]
    fn left_and_right_go_round_the_titles() {
        assert_eq!(neighbour(0, 6, 1), 1);
        assert_eq!(neighbour(5, 6, 1), 0, "Help to File");
        assert_eq!(neighbour(0, 6, -1), 5, "File to Help");
        assert_eq!(neighbour(3, 6, -1), 2);
        assert_eq!(neighbour(0, 1, 1), 0);
    }

    #[test]
    fn always_has_a_row_but_not_in_full_screen() {
        assert_eq!(placement(MenuBarMode::Alt, false), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Alt, true), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Always, false), Placement::Row);
        assert_eq!(placement(MenuBarMode::Always, true), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Never, false), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Never, true), Placement::Overlay);
    }
}
