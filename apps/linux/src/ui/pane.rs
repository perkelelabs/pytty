//! `PaneView`: the view of one pane. Its terminal (in a `GtkGraphicsOffload`) and, when the
//! core says so (`TabSnapshot::title_bars`), a title bar above it: the pane's title, a close
//! button (`close_pane`) and a pin button (`pin_pane`), double-click to zoom/unzoom, and the
//! handle to drag the pane by.
//! While the zoom of its tab shows other panes, this pane collapses to a thin strip (its
//! title bar for stacked panes, or a rotated vertical strip for side-by-side panes) and
//! hides its terminal so its program is not resized down to a sliver.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use pytty_core::{Action, Axis, Direction, PaneId, PaneRect, Rect, TabId};

use super::access::AccessCard;
use super::app::{PyTTYApplication, with_ws};
use super::composer::ComposerBar;
use super::menus;
use super::read_view::ReadView;
use super::sidebar::{AgentTabDrag, dragged_tab, drop_tab_on_pane};
use super::split::allocation;
use super::terminal::TerminalWidget;
use super::window::SingleTabDrag;

/// Fallback thickness (logical px) for collapsed pane strips when no bar has measured yet.
pub const DEFAULT_STRIP: f32 = 25.0;

mod strip_imp {
    use super::*;

    #[derive(Default)]
    pub struct VerticalStrip {
        pub title: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VerticalStrip {
        const NAME: &'static str = "PyTTYPaneStrip";
        type Type = super::VerticalStrip;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for VerticalStrip {}

    impl WidgetImpl for VerticalStrip {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let title = self.title.borrow();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if title.is_empty() || w <= 0.0 || h <= 0.0 {
                return;
            }
            let layout = obj.create_pango_layout(Some(&title));
            layout.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let pad = 8.0_f32;
            let avail = (h - 2.0 * pad).max(1.0);
            layout.set_width((avail * gtk::pango::SCALE as f32).round() as i32);
            layout.set_alignment(gtk::pango::Alignment::Center);
            let (_, text_h) = layout.pixel_size();
            let color = obj.color();
            let dim = gdk::RGBA::new(
                color.red(),
                color.green(),
                color.blue(),
                color.alpha() * 0.55,
            );
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                ((w - text_h as f32) / 2.0).round(),
                (h - pad).round(),
            ));
            snapshot.rotate(-90.0);
            snapshot.append_layout(&layout, &dim);
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    /// Collapsed vertical strip for side-by-side panes when another pane in the tab is
    /// zoomed: draws the pane's title rotated bottom-to-top in the title bar's colours.
    pub struct VerticalStrip(ObjectSubclass<strip_imp::VerticalStrip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VerticalStrip {
    fn new() -> Self {
        let strip: Self = glib::Object::new();
        strip.set_css_classes(&["pytty-pane-strip", "caption"]);
        strip.set_vexpand(true);
        strip.set_hexpand(true);
        strip.set_visible(false);
        strip
    }

    fn set_title(&self, title: &str) {
        let mut current = self.imp().title.borrow_mut();
        if *current != title {
            current.clear();
            current.push_str(title);
            self.set_tooltip_text((!title.is_empty()).then_some(title));
            self.queue_draw();
        }
    }
}

/// What a dragged title bar carries: the pane's id. A boxed type of our own, so only pytty's
/// panes (of any window of this process) take the drop.
#[derive(Clone, Copy, glib::Boxed)]
#[boxed_type(name = "PyTTYPaneDrag")]
pub struct PaneDrag(u64);

thread_local! {
    /// The pane being dragged by its title bar, for feedback before the drop delivers it.
    static DRAGGED: Cell<Option<PaneId>> = const { Cell::new(None) };
}

/// The side of `target` a pointer at (`x`, `y`), in fractions of its view, is nearest to.
fn drop_side(target: PaneId, x: f32, y: f32) -> Direction {
    PaneRect {
        pane: target,
        rect: Rect::new(0.0, 0.0, 1.0, 1.0),
        collapsed: None,
    }
    .drop_side(x, y)
}

/// A pane dropped on `target` at (`x`, `y`), in fractions of the target's view: the core moves
/// it to that side (or refuses: the same pane, a pinned target, tmux panes). The caller pumps.
pub fn drop_pane(source: PaneId, target: PaneId, x: f32, y: f32) -> bool {
    let side = drop_side(target, x, y);
    with_ws(|ws| ws.move_pane(source, target, side))
}

/// Whether what is dragged may land on `target`: a tab (`value`, see [`dragged_tab`]) of
/// another tab than that of `target`, or a pane, not on itself and not on the pinned pane.
fn accepts_drop(target: PaneId, value: Option<&glib::Value>) -> bool {
    if let Some(tab) = value.and_then(dragged_tab) {
        return with_ws(|ws| ws.can_merge_tab(tab, target));
    }
    DRAGGED.get().is_some_and(|source| source != target)
        && with_ws(|ws| !ws.action_info(pytty_core::Action::PinPane, target).checked)
}

/// The title bar's trailing action box (pin, then close) of the pane view `terminal` is in.
fn bar_actions(terminal: &TerminalWidget) -> Option<gtk::Box> {
    let bar = terminal
        .parent()?
        .parent()?
        .prev_sibling()
        .and_downcast::<gtk::CenterBox>()?;
    bar.end_widget().and_downcast()
}

/// The title bar's pin button of the pane view `terminal` is in.
pub fn pin_button(terminal: &TerminalWidget) -> Option<gtk::ToggleButton> {
    bar_actions(terminal)?.first_child().and_downcast()
}

/// The title bar's close button of the pane view `terminal` is in.
pub fn close_button(terminal: &TerminalWidget) -> Option<gtk::Button> {
    bar_actions(terminal)?.last_child().and_downcast()
}

fn graphics_offload_enabled() -> bool {
    std::env::var_os("PYTTY_GRAPHICS_OFFLOAD").is_some_and(|v| v == "1")
}

/// The pane view's outer widget (`gtk::Overlay`) around `terminal`, for debug bounds when
/// the terminal itself is hidden in a collapsed strip.
pub fn pane_bounds(
    terminal: &TerminalWidget,
    relative_to: &impl IsA<gtk::Widget>,
) -> graphene::Rect {
    terminal
        .parent()
        .and_then(|offload| offload.parent())
        .and_then(|screen| screen.parent())
        .and_then(|column| column.parent())
        .and_then(|root| root.compute_bounds(relative_to))
        .unwrap_or_else(graphene::Rect::zero)
}

/// The pane view's title bar as shown: `None` without one, else whether its pin button is
/// shown and lit (debug scripts).
pub fn bar_state(terminal: &TerminalWidget) -> Option<(bool, bool)> {
    let bar = terminal
        .parent()?
        .prev_sibling()
        .and_downcast::<gtk::CenterBox>()?;
    if !bar.is_visible() {
        return None;
    }
    let pin = bar
        .end_widget()
        .and_downcast::<gtk::Box>()?
        .first_child()
        .and_downcast::<gtk::ToggleButton>()?;
    Some((pin.is_visible(), pin.is_active()))
}

/// Shows the pin button as the core has `pin_pane` for the pane: lit while pinned, hidden
/// while the action does not apply (tmux panes).
fn refresh_pin(pin: &gtk::ToggleButton, pane: PaneId) {
    let info = with_ws(|ws| ws.action_info(Action::PinPane, pane));
    pin.set_visible(info.enabled);
    pin.set_active(info.checked);
}

fn focus(pane: PaneId) {
    with_ws(|ws| ws.focus_pane(pane));
    if let Some(app) = PyTTYApplication::get() {
        app.pump();
    }
}

fn popup_bar_menu(parent: &impl IsA<gtk::Widget>, pane: PaneId, x: f64, y: f64) {
    let (model, actions) = menus::pane_bar_context(pane);
    let menu = gtk::PopoverMenu::from_model(Some(&model));
    menu.insert_action_group(menus::PANE_BAR_GROUP, Some(&actions));
    menu.set_parent(parent);
    menu.set_has_arrow(false);
    menu.set_halign(gtk::Align::Start);
    menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    menu.connect_closed(|menu| {
        // After the item's action ran.
        glib::idle_add_local_once(glib::clone!(
            #[strong]
            menu,
            move || menu.unparent()
        ));
    });
    menu.popup();
}

/// It moves between containers whole (pinning, unpinning), keeping the renderer, frame and
/// input state.
pub struct PaneView {
    id: PaneId,
    root: gtk::Overlay,
    column: gtk::Box,
    bar: gtk::CenterBox,
    title: gtk::Label,
    actions: gtk::Box,
    close: gtk::Button,
    pin: gtk::ToggleButton,
    /// The terminal, and over it what its agent asks for.
    screen: gtk::Overlay,
    _access: Rc<AccessCard>,
    strip: VerticalStrip,
    composer: RefCell<Option<Rc<ComposerBar>>>,
    read_view: RefCell<Option<Rc<ReadView>>>,
    reading: Cell<bool>,
    collapsed: Rc<Cell<Option<Axis>>>,
    ignore_double: Rc<Cell<bool>>,
    terminal: TerminalWidget,
    /// The box over the half that a drop takes, and that half.
    highlight: gtk::Box,
    drop_side: Rc<Cell<Option<Direction>>>,
}

/// Shows `highlight` over the half `to`, or hides it.
fn show_drop(highlight: &gtk::Box, side: &Cell<Option<Direction>>, to: Option<Direction>) {
    if side.replace(to) != to {
        highlight.set_visible(to.is_some());
        highlight.queue_resize();
    }
}

impl PaneView {
    pub fn new(id: PaneId) -> Self {
        let terminal = TerminalWidget::new(id);
        let offload = gtk::GraphicsOffload::new(Some(&terminal));
        offload.set_vexpand(true);
        // GTK 4.24 Wayland subsurface bugs: `gdk_wayland_subsurface_attach` overwrites
        // `parent->has_pending_subsurface_commits` (`=` instead of `|=`) so multi-pane
        // windows drop parent commits when a later pane is unchanged, and GTK <= 4.24.2
        // requests `wl_surface.frame` on bufferless subsurfaces (GTK #6993). Keep zero-copy
        // `GdkDmabufTexture` compositing through GSK unless opted in explicitly.
        if !graphics_offload_enabled() {
            offload.set_enabled(gtk::GraphicsOffloadEnabled::Disabled);
        }
        let access = AccessCard::new(id);
        let screen = gtk::Overlay::builder()
            .child(&offload)
            .vexpand(true)
            .build();
        screen.add_overlay(access.root());

        let title = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption"])
            .build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(Action::ClosePane.title())
            .css_classes(["flat", "circular", "pytty-pane-close"])
            .focus_on_click(false)
            .focusable(false)
            .build();
        close.update_property(&[gtk::accessible::Property::Label(&Action::ClosePane.title())]);
        let pin = gtk::ToggleButton::builder()
            .icon_name("view-pin-symbolic")
            .tooltip_text(Action::PinPane.title())
            .css_classes(["flat", "circular", "pytty-pane-pin"])
            .focus_on_click(false)
            .focusable(false)
            .build();
        pin.update_property(&[gtk::accessible::Property::Label(&Action::PinPane.title())]);
        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .css_classes(["pytty-pane-actions"])
            .build();
        actions.append(&pin);
        actions.append(&close);
        let bar = gtk::CenterBox::builder()
            .css_classes(["pytty-pane-title"])
            .visible(false)
            .build();
        bar.set_center_widget(Some(&title));
        bar.set_end_widget(Some(&actions));

        let strip = VerticalStrip::new();

        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.append(&bar);
        column.append(&screen);
        column.append(&strip);
        // Over the half of the pane a dragged pane would take.
        let highlight = gtk::Box::builder()
            .css_classes(["pytty-pane-drop"])
            .can_target(false)
            .visible(false)
            .build();
        let root = gtk::Overlay::builder().child(&column).build();
        root.add_overlay(&highlight);

        let view = Self {
            id,
            root,
            column,
            bar,
            title,
            actions,
            close,
            pin,
            screen,
            _access: access,
            strip,
            highlight,
            drop_side: Rc::default(),
            composer: RefCell::new(None),
            read_view: RefCell::new(None),
            reading: Cell::new(false),
            collapsed: Rc::new(Cell::new(None)),
            ignore_double: Rc::new(Cell::new(false)),
            terminal,
        };
        view.setup_bar();
        view.setup_strip();
        view.setup_drop();
        view
    }

    /// The bar's own gestures: close, pin, click to focus (or expand when collapsed), double
    /// click to toggle zoom, right click for the menu, drag to move.
    fn setup_bar(&self) {
        let id = self.id;
        self.close.connect_clicked(move |_| {
            if let Some(app) = PyTTYApplication::get() {
                app.perform(&Action::ClosePane.id(), Some(id));
            }
        });
        // `clicked`, not `toggled`: the core decides; the button shows what it says.
        self.pin.connect_clicked(move |pin| {
            if let Some(app) = PyTTYApplication::get() {
                app.perform(&Action::PinPane.id(), Some(id));
            }
            refresh_pin(pin, id);
        });

        let pressed_collapsed = Rc::new(Cell::new(false));
        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = bar)]
            self.bar,
            #[weak(rename_to = actions)]
            self.actions,
            #[strong(rename_to = collapsed)]
            self.collapsed,
            #[strong(rename_to = ignore_double)]
            self.ignore_double,
            #[strong]
            pressed_collapsed,
            move |gesture, n_press, x, y| {
                if bar
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|w| w == actions || w.is_ancestor(&actions))
                {
                    return;
                }
                let button = gesture.current_button();
                if button == gdk::BUTTON_SECONDARY {
                    pressed_collapsed.set(false);
                    if collapsed.get().is_none() {
                        focus(id);
                    }
                    popup_bar_menu(&bar, id, x, y);
                    return;
                }
                if button != gdk::BUTTON_PRIMARY {
                    return;
                }
                if collapsed.get().is_some() {
                    // Wait for release so a drag from a collapsed bar still works.
                    pressed_collapsed.set(true);
                    return;
                }
                pressed_collapsed.set(false);
                if n_press == 2 {
                    if ignore_double.replace(false) {
                        return;
                    }
                    if let Some(app) = PyTTYApplication::get() {
                        app.perform(&Action::ToggleZoom.id(), Some(id));
                    }
                } else {
                    ignore_double.set(false);
                    focus(id);
                }
            }
        ));
        click.connect_released(glib::clone!(
            #[weak(rename_to = bar)]
            self.bar,
            #[strong(rename_to = ignore_double)]
            self.ignore_double,
            #[strong]
            pressed_collapsed,
            move |gesture, _, x, y| {
                if gesture.current_button() != gdk::BUTTON_PRIMARY
                    || !pressed_collapsed.replace(false)
                {
                    return;
                }
                if x >= 0.0 && y >= 0.0 && x <= bar.width() as f64 && y <= bar.height() as f64 {
                    // Suppress click 2 if the user double-clicked a collapsed bar to expand it.
                    ignore_double.set(true);
                    focus(id);
                }
            }
        ));
        click.connect_cancel(glib::clone!(
            #[strong]
            pressed_collapsed,
            move |_, _| pressed_collapsed.set(false)
        ));
        self.bar.add_controller(click);

        self.attach_drag(self.bar.upcast_ref());
    }

    /// Collapsed vertical strip gestures: click to expand into zoom, right click for menu,
    /// drag to move.
    fn setup_strip(&self) {
        let id = self.id;
        let pressed = Rc::new(Cell::new(false));
        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = strip)]
            self.strip,
            #[strong]
            pressed,
            move |gesture, _, x, y| {
                let button = gesture.current_button();
                if button == gdk::BUTTON_SECONDARY {
                    pressed.set(false);
                    popup_bar_menu(&strip, id, x, y);
                } else if button == gdk::BUTTON_PRIMARY {
                    pressed.set(true);
                }
            }
        ));
        click.connect_released(glib::clone!(
            #[weak(rename_to = strip)]
            self.strip,
            #[strong(rename_to = ignore_double)]
            self.ignore_double,
            #[strong]
            pressed,
            move |gesture, _, x, y| {
                if gesture.current_button() != gdk::BUTTON_PRIMARY || !pressed.replace(false) {
                    return;
                }
                if x >= 0.0 && y >= 0.0 && x <= strip.width() as f64 && y <= strip.height() as f64 {
                    ignore_double.set(true);
                    focus(id);
                }
            }
        ));
        click.connect_cancel(glib::clone!(
            #[strong]
            pressed,
            move |_, _| pressed.set(false)
        ));
        self.strip.add_controller(click);
        self.attach_drag(self.strip.upcast_ref());
    }

    fn attach_drag(&self, widget: &gtk::Widget) {
        let id = self.id;
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        drag.connect_prepare(move |_, _, _| {
            Some(gdk::ContentProvider::for_value(
                &PaneDrag(id.get()).to_value(),
            ))
        });
        drag.connect_drag_begin(glib::clone!(
            #[weak]
            widget,
            move |source, _| {
                DRAGGED.set(Some(id));
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&widget))), 0, 0);
            }
        ));
        drag.connect_drag_end(|_, _, _| DRAGGED.set(None));
        widget.add_controller(drag);
    }

    /// Panes take other panes and tabs: the half nearest the pointer lights up, and the drop
    /// moves the pane, or all panes of the tab, there. A tab that cannot land here is not
    /// taken: then it opens a new window, as it does outside the windows. A page of a tab view
    /// comes through [`PaneView::drop_at`].
    fn setup_drop(&self) {
        let id = self.id;
        let highlight = &self.highlight;
        let side = self.drop_side.clone();
        self.root.connect_get_child_position(glib::clone!(
            #[strong]
            side,
            move |root, _| {
                let (w, h) = (root.width(), root.height());
                Some(match side.get()? {
                    Direction::Left => gdk::Rectangle::new(0, 0, w / 2, h),
                    Direction::Right => gdk::Rectangle::new(w - w / 2, 0, w / 2, h),
                    Direction::Up => gdk::Rectangle::new(0, 0, w, h / 2),
                    Direction::Down => gdk::Rectangle::new(0, h - h / 2, w, h / 2),
                })
            }
        ));
        let show = glib::clone!(
            #[weak]
            highlight,
            #[strong]
            side,
            move |to: Option<Direction>| show_drop(&highlight, &side, to)
        );
        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::MOVE);
        drop.set_types(&[
            PaneDrag::static_type(),
            SingleTabDrag::static_type(),
            AgentTabDrag::static_type(),
        ]);
        // The value of a local drag is there during the motion, so the pane can ask the core.
        drop.set_preload(true);
        let hover = glib::clone!(
            #[weak(rename_to = root)]
            self.root,
            #[strong]
            show,
            #[upgrade_or]
            gdk::DragAction::empty(),
            move |target: &gtk::DropTarget, x: f64, y: f64| {
                if !accepts_drop(id, target.value().as_ref()) {
                    show(None);
                    return gdk::DragAction::empty();
                }
                show(Some(drop_side(
                    id,
                    x as f32 / root.width().max(1) as f32,
                    y as f32 / root.height().max(1) as f32,
                )));
                gdk::DragAction::MOVE
            }
        );
        drop.connect_enter(hover.clone());
        drop.connect_motion(hover);
        drop.connect_leave(glib::clone!(
            #[strong]
            show,
            move |_| show(None)
        ));
        drop.connect_drop(glib::clone!(
            #[weak(rename_to = root)]
            self.root,
            #[upgrade_or]
            false,
            move |_, value, x, y| {
                show(None);
                let (x, y) = (
                    x as f32 / root.width().max(1) as f32,
                    y as f32 / root.height().max(1) as f32,
                );
                if let Some(tab) = dragged_tab(value) {
                    return drop_tab_on_pane(value, tab, id, drop_side(id, x, y));
                }
                let Ok(source) = value.get::<PaneDrag>() else {
                    return false;
                };
                let moved = drop_pane(PaneId::from_raw(source.0), id, x, y);
                // The new layout arrives after the drop has finished.
                glib::idle_add_local_once(|| {
                    if let Some(app) = PyTTYApplication::get() {
                        app.pump();
                    }
                });
                moved
            }
        ));
        self.root.add_controller(drop);
    }

    pub fn id(&self) -> PaneId {
        self.id
    }

    /// The pointer drags a tab at a point of `relative_to` (`at`; `None`: not over it): lights
    /// up the half of this pane that the tab would take, and returns it.
    pub fn drop_at(
        &self,
        at: Option<(TabId, f64, f64)>,
        relative_to: &gtk::Widget,
    ) -> Option<(PaneId, Direction)> {
        let side = at.and_then(|(tab, x, y)| {
            let bounds = self.root.compute_bounds(relative_to)?;
            let point = graphene::Point::new(x as f32, y as f32);
            let inside = self.root.is_mapped() && bounds.contains_point(&point);
            (inside && with_ws(|ws| ws.can_merge_tab(tab, self.id))).then(|| {
                let x = (point.x() - bounds.x()) / bounds.width().max(1.0);
                let y = (point.y() - bounds.y()) / bounds.height().max(1.0);
                drop_side(self.id, x, y)
            })
        });
        show_drop(&self.highlight, &self.drop_side, side);
        side.map(|side| (self.id, side))
    }

    pub fn terminal(&self) -> &TerminalWidget {
        &self.terminal
    }

    pub fn composer(&self) -> Option<Rc<ComposerBar>> {
        self.composer.borrow().clone()
    }

    pub fn is_reading(&self) -> bool {
        self.reading.get() && self.collapsed.get().is_none()
    }

    pub fn read_view(&self) -> Option<Rc<ReadView>> {
        self.read_view.borrow().clone()
    }

    pub fn focus_read(&self) {
        if let Some(view) = self.read_view.borrow().as_ref() {
            view.grab_focus();
        }
    }

    pub fn notify_read_screen(&self) {
        if self.is_reading()
            && let Some(view) = self.read_view.borrow().clone()
        {
            view.screen_changed();
        }
    }

    pub fn set_reading(&self, agent: Option<pytty_read::Agent>) {
        if !self.reading.get() && agent.is_none() && self.read_view.borrow().is_none() {
            return;
        }
        let show = self.collapsed.get().is_none() && agent.is_some();
        self.reading.set(agent.is_some());
        if let Some(agent) = agent
            && show
        {
            let mut slot = self.read_view.borrow_mut();
            let view = if let Some(existing) = slot.as_ref() {
                existing.set_agent(agent);
                existing.clone()
            } else {
                let pane = self.id;
                let root_for_term = self.root.clone();
                let view = ReadView::new(pane, agent, move || {
                    if let Some(win) = root_for_term
                        .root()
                        .and_downcast::<super::window::PyTTYWindow>()
                    {
                        win.set_reading_for(pane, false);
                    }
                });
                self.column.append(&view.root);
                slot.replace(view.clone());
                view
            };
            drop(slot);
            self.screen.set_visible(false);
            if let Some(bar) = self.composer.borrow().as_ref() {
                bar.set_visible(false);
            }
            view.root.set_visible(true);
        } else {
            if let Some(view) = self.read_view.borrow_mut().take() {
                view.close();
                self.column.remove(&view.root);
            }
            if self.collapsed.get().is_none() {
                self.screen.set_visible(true);
            }
            self.sync_composer();
        }
    }

    pub fn focus_composer(&self) {
        self.sync_composer();
        if let Some(bar) = self.composer.borrow().as_ref() {
            bar.grab_focus();
        }
    }

    /// Show or hide the pane's docked bottom composer from the core state, pushing the
    /// pane's terminal upward without changing sibling splits.
    pub fn sync_composer(&self) {
        let pane = self.id;
        let open = self.collapsed.get().is_none()
            && !self.reading.get()
            && with_ws(|ws| ws.composer_open(pane));
        if open {
            let mut slot = self.composer.borrow_mut();
            let bar = slot
                .get_or_insert_with(|| {
                    let bar = ComposerBar::new();
                    self.column.append(&bar.root);
                    let root_widget = bar.root.clone();
                    let root_for_close = bar.root.clone();
                    bar.connect_callbacks(
                        move |submit| {
                            if let Some(win) = root_widget
                                .root()
                                .and_downcast::<super::window::PyTTYWindow>()
                            {
                                win.send_composer_for(pane, submit);
                            }
                        },
                        move || {
                            if let Some(win) = root_for_close
                                .root()
                                .and_downcast::<super::window::PyTTYWindow>()
                            {
                                win.close_composer_for(pane);
                            }
                        },
                        move |text| {
                            with_ws(|ws| ws.set_composer_draft(pane, text));
                        },
                        move || {
                            if with_ws(|ws| {
                                ws.window_of(pane).and_then(|w| ws.focused_pane(w)) == Some(pane)
                            }) {
                                return;
                            }
                            with_ws(|ws| ws.focus_pane(pane));
                            if let Some(app) = PyTTYApplication::get() {
                                app.pump();
                            }
                        },
                    );
                    bar
                })
                .clone();
            drop(slot);
            let draft = with_ws(|ws| ws.composer_draft(pane).to_owned());
            if bar.text() != draft {
                bar.set_text(&draft);
            }
            bar.set_visible(true);
        } else if let Some(bar) = self.composer.borrow().as_ref() {
            bar.set_visible(false);
        }
    }

    /// Mirrors the core: whether the pane shows its title bar, whether another pane's zoom
    /// collapsed it, its title and its pin. Returns `true` when title-bar or collapse layout
    /// state changed.
    pub fn sync(&self, title_bar: bool, collapsed: Option<Axis>) -> bool {
        let prev_collapsed = self.collapsed.replace(collapsed);
        let prev_bar = self.bar.is_visible();
        match collapsed {
            None => {
                self.bar.remove_css_class("collapsed");
                self.bar.set_vexpand(false);
                self.bar.set_visible(title_bar);
                self.bar.set_tooltip_text(None);
                let reading = self.reading.get() && self.read_view.borrow().is_some();
                self.screen.set_visible(!reading);
                if let Some(view) = self.read_view.borrow().as_ref() {
                    view.root.set_visible(reading);
                }
                self.strip.set_visible(false);
            }
            Some(Axis::Vertical) => {
                self.bar.add_css_class("collapsed");
                self.bar.set_vexpand(true);
                self.bar.set_visible(true);
                self.screen.set_visible(false);
                if let Some(view) = self.read_view.borrow().as_ref() {
                    view.root.set_visible(false);
                }
                self.strip.set_visible(false);
            }
            Some(Axis::Horizontal) => {
                self.bar.remove_css_class("collapsed");
                self.bar.set_vexpand(false);
                self.bar.set_visible(false);
                self.screen.set_visible(false);
                if let Some(view) = self.read_view.borrow().as_ref() {
                    view.root.set_visible(false);
                }
                self.strip.set_visible(true);
            }
        }
        let layout_changed = prev_collapsed != collapsed || prev_bar != self.bar.is_visible();
        if self.bar.is_visible() || self.strip.is_visible() {
            self.refresh_title();
        }
        if self.bar.is_visible() {
            refresh_pin(&self.pin, self.id);
        }
        self.sync_composer();
        layout_changed
    }

    /// The pane's program changed its title.
    pub fn refresh_title(&self) {
        if self.bar.is_visible() || self.strip.is_visible() {
            let title = with_ws(|ws| ws.pane_title(self.id));
            if self.bar.is_visible() {
                self.title.set_label(&title);
                if self.collapsed.get().is_some() {
                    self.bar
                        .set_tooltip_text((!title.is_empty()).then_some(title.as_str()));
                }
            }
            if self.strip.is_visible() {
                self.strip.set_title(&title);
            }
        }
    }

    /// The focused pane (or the only one); others are dimmed, their titles too.
    pub fn set_active(&self, active: bool) {
        self.terminal.set_active(active);
        if active {
            self.title.remove_css_class("dim-label");
        } else {
            self.title.add_css_class("dim-label");
        }
    }

    /// Makes `parent` the container, below its other children (dividers).
    pub fn attach(&self, parent: &impl IsA<gtk::Widget>) {
        if self.root.parent().as_ref() != Some(parent.upcast_ref()) {
            self.root.unparent();
            self.root.insert_after(parent, None::<&gtk::Widget>);
        }
    }

    pub fn detach(&self) {
        self.root.unparent();
    }

    /// Allocates the pane at `rect` (container coordinates); `None` hides it.
    pub fn place(&self, rect: Option<Rect>) {
        self.root.set_child_visible(rect.is_some());
        if let Some(rect) = rect {
            self.root.size_allocate(&allocation(rect, 0.0), -1);
        }
    }

    /// The height of the title bar above the terminal as allocated; 0 when hidden or
    /// collapsed (no terminal is shown below it).
    pub fn bar_height(&self) -> i32 {
        if self.bar.is_visible() && self.collapsed.get().is_none() {
            self.bar.height()
        } else {
            0
        }
    }

    /// Minimum/natural vertical height of a visible title bar, for sizing collapsed strips
    /// cleanly at any GNOME text scale.
    pub fn bar_strip_height(&self) -> Option<f32> {
        if !self.bar.is_visible() {
            return None;
        }
        let (min, nat, ..) = self.bar.measure(gtk::Orientation::Vertical, -1);
        Some(min.max(nat) as f32)
    }

    /// Minimum and natural size.
    pub fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32) {
        let (min, nat, ..) = self.root.measure(orientation, for_size);
        (min, nat)
    }
}

impl Drop for PaneView {
    fn drop(&mut self) {
        if let Some(view) = self.read_view.borrow_mut().take() {
            view.close();
        }
    }
}
