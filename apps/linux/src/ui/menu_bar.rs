//! The menu bar of a terminal window: File, Edit, View, Profiles, Window and Help, which
//! `menus::menu_bar` builds from the core's layout (`kukka_core::menu_bar`). With
//! `window.menu_bar = "alt"` a tap of Alt ([`AltTap`]) shows it over the top row (a
//! `GtkOverlay` child), so the grid keeps its size and programs get no resize. With
//! `"always"` it is the first top bar of the toolbar view. A tap opens its first menu, as F10
//! does in GTK; the window hides the bar again when its last menu closes.
//!
//! GTK moves to the next menu itself (Left and Right go round, a pointer over a title opens
//! its menu). GNOME Shell 46 refuses that next menu: it accepts a menu only with the serial
//! of an input event after the last change of the keyboard focus, and the close of the old
//! menu is such a change. Then the bar keeps the title highlighted with no menu
//! ([`MenuBar::switch_refused`]) and opens it at the next key or click
//! ([`MenuBar::open_highlighted`]).
//!
//! GTK makes up crossing events, with no motion, each time a menu opens or closes (its grab
//! changes), and `GtkPopoverMenuBar` opens the menu of the title that the pointer "enters".
//! So a pointer that rests on a title would take the menu back from each arrow key. After a
//! menu opens, the titles take no pointer events until the pointer really moves
//! ([`MenuBar::menu_shown`], [`MenuBar::pointer_at`]): a crossing event is no motion.

use std::cell::Cell;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::MenuBarMode;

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
    pub bar: gtk::PopoverMenuBar,
    /// The row of the bar: its empty part moves the window, as the top row does.
    row: gtk::WindowHandle,
    overlay: gtk::Overlay,
    /// The first top bar of the toolbar view: it holds the row with [`Placement::Row`].
    slot: gtk::Box,
    placement: Cell<Placement>,
    tap: Cell<AltTap>,
    /// The focus before the bar took it, to give back when the bar closes.
    return_focus: glib::WeakRef<gtk::Widget>,
    /// The compositor refused the menu of the highlighted title (see the module docs).
    refused: Cell<bool>,
    /// The last position of the pointer over the bar, for [`Self::pointer_at`].
    pointer: Cell<Option<(f64, f64)>>,
}

impl MenuBar {
    /// A bar over `overlay` (the window's content), hidden. `top` is the top row: the bar
    /// covers it while it shows over it.
    pub fn new(overlay: &gtk::Overlay, slot: &gtk::Box, top: &gtk::Widget) -> Self {
        let bar = gtk::PopoverMenuBar::from_model(None::<&gio::MenuModel>);
        let row = gtk::WindowHandle::builder()
            .child(&bar)
            .css_classes(["kukka-menu-row"])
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
        Self {
            bar,
            row,
            overlay: overlay.clone(),
            slot: slot.clone(),
            placement: Cell::new(Placement::Overlay),
            tap: Cell::new(AltTap::default()),
            return_focus: glib::WeakRef::new(),
            refused: Cell::new(false),
            pointer: Cell::new(None),
        }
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

    /// The menus of the bar, one popover for each item.
    pub fn menus(&self) -> Vec<gtk::Popover> {
        let mut menus = Vec::new();
        let mut item = self.bar.first_child();
        while let Some(widget) = item {
            let mut child = widget.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                if let Ok(popover) = c.downcast::<gtk::Popover>() {
                    menus.push(popover);
                }
            }
            item = widget.next_sibling();
        }
        menus
    }

    /// The submenus of the menus (Edit > Find): `GtkPopoverMenuBar` makes each a popover of
    /// its own, with its own grab.
    pub fn submenus(&self) -> Vec<gtk::Popover> {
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
        for menu in self.menus() {
            collect(menu.upcast_ref(), &mut submenus);
        }
        submenus
    }

    /// Left in `submenu` closes only the submenu, as GTK means it to. GTK 4.22 closes the
    /// whole menu: its menus have `cascade-popdown`, so the close of the submenu also closes
    /// each menu above it.
    pub fn close_only_submenu_on_left(submenu: &gtk::Popover) {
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

    /// Keeps `focus`, the focus widget of the window before the bar opens, unless it is in
    /// the bar.
    pub fn remember_focus(&self, focus: Option<gtk::Widget>) {
        if let Some(focus) = focus.filter(|f| !self.contains(f)) {
            self.return_focus.set(Some(&focus));
        }
    }

    /// `widget` is the bar, one of its titles, or in one of its menus.
    pub fn contains(&self, widget: &gtk::Widget) -> bool {
        widget == self.bar.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.bar)
    }

    /// The widget of [`Self::remember_focus`], once, while it is on screen. A later open of
    /// the bar from a click on a title remembers nothing (the click moved the focus into
    /// the bar first), and then the focus goes to the pane.
    pub fn take_return_focus(&self) -> Option<gtk::Widget> {
        let widget = self.return_focus.upgrade();
        self.return_focus.set(None);
        widget.filter(|w| w.is_mapped())
    }

    /// Mapped, not only visible: GTK keeps a menu visible that the compositor refused.
    pub fn menu_open(&self) -> bool {
        self.menus().iter().any(|m| m.is_mapped())
    }

    /// GTK has shown `menu`. GTK keeps a menu that the compositor refused visible but not
    /// mapped, and then a click on its title cannot show it: it closes. Its title stays
    /// highlighted until [`Self::open_highlighted`]. When a menu shows, the titles take no
    /// pointer events until the pointer moves (see the module docs).
    pub fn menu_shown(&self, menu: &gtk::Popover) {
        let refused = !menu.is_mapped();
        self.refused.set(refused);
        if refused {
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                menu,
                move || menu.popdown()
            ));
        } else {
            titles_take_pointer(self.bar.upcast_ref(), false);
        }
    }

    /// A title is highlighted, and the compositor refused its menu.
    pub fn switch_refused(&self) -> bool {
        self.refused.get() && !self.menu_open()
    }

    /// Opens the menu of the highlighted title, after [`Self::switch_refused`]. Left and
    /// Right with no menu open only move the highlight.
    pub fn open_highlighted(&self) {
        if let Some(title) = self.highlighted() {
            title.activate();
        }
    }

    /// Opens the menu of the title that has `widget` (its label); false when `widget` is not
    /// on a title.
    pub fn open_title_of(&self, widget: &gtk::Widget) -> bool {
        match self.title_of(widget) {
            Some(title) => {
                title.activate();
                true
            }
            None => false,
        }
    }

    /// The title that is `widget` or has it.
    fn title_of(&self, widget: &gtk::Widget) -> Option<gtk::Widget> {
        self.titles()
            .find(|title| widget == title || widget.is_ancestor(title))
    }

    /// The title that GTK highlights: the one of the open menu, or the one under the
    /// pointer or with the keyboard focus.
    fn highlighted(&self) -> Option<gtk::Widget> {
        self.titles()
            .find(|title| title.state_flags().contains(gtk::StateFlags::SELECTED))
    }

    fn titles(&self) -> impl Iterator<Item = gtk::Widget> {
        titles(self.bar.upcast_ref())
    }

    /// The bar shows over the top row after a tap, or one of its menus is open.
    pub fn engaged(&self) -> bool {
        self.menu_open() || (self.placement.get() == Placement::Overlay && self.row.is_visible())
    }

    /// Shows the bar and opens its first menu once the bar has its place on screen (ticks
    /// come before the layout of their frame).
    pub fn engage(&self) {
        self.row.set_visible(true);
        let laid_out = Cell::new(false);
        self.bar.add_tick_callback(move |bar, _| {
            if !laid_out.replace(true) {
                return glib::ControlFlow::Continue;
            }
            if bar.is_mapped()
                && let Some(first) = bar.first_child()
            {
                first.activate();
            }
            glib::ControlFlow::Break
        });
    }

    /// Opens the first menu when the bar has its own row; false when it has none.
    pub fn open_in_row(&self) -> bool {
        let in_row = self.placement.get() == Placement::Row;
        if in_row && let Some(first) = self.bar.first_child() {
            first.activate();
        }
        in_row
    }

    /// The titles take pointer events again, also from a pointer that did not move: a click.
    pub fn follow_pointer(&self) {
        titles_take_pointer(self.bar.upcast_ref(), true);
    }

    /// The pointer moved to `x`, `y` of the bar. A motion to the last position is no move: a
    /// compositor can send one after a grab. After a real move the titles take the pointer
    /// again. GTK did not see this motion on a title, so the bar opens the menu of the title
    /// under the pointer, as GTK does on hover while a menu is open.
    pub fn pointer_at(&self, x: f64, y: f64) {
        let moved = self
            .pointer
            .replace(Some((x, y)))
            .is_none_or(|(px, py)| (x - px).abs() >= 1.0 || (y - py).abs() >= 1.0);
        if !moved || self.titles().all(|title| title.can_target()) {
            return;
        }
        self.follow_pointer();
        if self.menu_open()
            && let Some(title) = self
                .bar
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .and_then(|widget| self.title_of(&widget))
                .filter(|title| Some(title) != self.highlighted().as_ref())
        {
            title.activate();
        }
    }

    /// Closes the open menu, and hides the bar when it shows over the top row.
    pub fn disengage(&self) {
        self.follow_pointer();
        // The bar sees no motion outside it: the next motion over it is a move.
        self.pointer.set(None);
        if self.refused.replace(false)
            && let Some(title) = self.highlighted()
        {
            // GTK has no call that removes the highlight.
            title.unset_state_flags(gtk::StateFlags::SELECTED);
        }
        for menu in self.menus() {
            menu.popdown();
        }
        if self.placement.get() == Placement::Overlay {
            self.row.set_visible(false);
        }
    }

    /// The state for the `menu-bar` debug step: `hidden`, `overlay` or `row`, then the title
    /// of the open menu and of its open submenu (`overlay View > Scroll`), or the highlighted
    /// title in parentheses after [`Self::switch_refused`] (`overlay (Edit)`). Two open menus,
    /// which must not happen, show as `overlay File+Edit`.
    pub fn debug_state(&self) -> String {
        let place = match (self.row.is_visible(), self.placement.get()) {
            (false, _) => "hidden",
            (true, Placement::Overlay) => "overlay",
            (true, Placement::Row) => "row",
        };
        let open: Vec<_> = self
            .menus()
            .into_iter()
            .filter(|m| m.is_mapped())
            .filter_map(|m| m.parent()?.first_child().and_downcast::<gtk::Label>())
            .map(|label| label.text())
            .collect();
        let open = (!open.is_empty()).then(|| open.join("+"));
        let submenu = self
            .submenus()
            .into_iter()
            .find(|m| m.is_mapped())
            .and_then(|m| m.parent())
            .map(|button| {
                button
                    .property::<Option<String>>("text")
                    .unwrap_or_default()
            });
        let refused = self
            .highlighted()
            .filter(|_| self.switch_refused())
            .and_then(|item| item.first_child())
            .and_downcast::<gtk::Label>()
            .map(|label| label.text());
        match (open, submenu, refused) {
            (Some(title), Some(sub), _) => format!("{place} {title} > {sub}"),
            (Some(title), None, _) => format!("{place} {title}"),
            (None, _, Some(title)) => format!("{place} ({title})"),
            (None, _, None) => place.to_owned(),
        }
    }
}

/// Turns the pointer events of the titles of `bar` on or off: with them off, the pointer is
/// on the bar itself, and GTK opens no menu for it.
fn titles_take_pointer(bar: &gtk::Widget, take: bool) {
    for title in titles(bar) {
        title.set_can_target(take);
    }
}

fn titles(bar: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> + use<> {
    std::iter::successors(bar.first_child(), |title| title.next_sibling())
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
    fn always_has_a_row_but_not_in_full_screen() {
        assert_eq!(placement(MenuBarMode::Alt, false), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Alt, true), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Always, false), Placement::Row);
        assert_eq!(placement(MenuBarMode::Always, true), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Never, false), Placement::Overlay);
        assert_eq!(placement(MenuBarMode::Never, true), Placement::Overlay);
    }
}
