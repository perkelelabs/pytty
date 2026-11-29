//! `PaneView`: the view of one pane. Its terminal (in a `GtkGraphicsOffload`) and, when the
//! core says so (`TabSnapshot::title_bars`), a title bar above it: the pane's title, a pin
//! button (`pin_pane`), and the handle to drag the pane by. Dropping a dragged pane on
//! another one moves it to the side the pointer is nearest to (`Workspace::move_pane`).

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use kukka_core::{Action, Direction, PaneId, PaneRect, Rect};

use super::app::{KukkaApplication, with_ws};
use super::menus;
use super::split::allocation;
use super::terminal::TerminalWidget;

/// What a dragged title bar carries: the pane's id. A boxed type of our own, so only kukka's
/// panes (of any window of this process) take the drop.
#[derive(Clone, Copy, glib::Boxed)]
#[boxed_type(name = "KukkaPaneDrag")]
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
    }
    .drop_side(x, y)
}

/// A pane dropped on `target` at (`x`, `y`), in fractions of the target's view: the core moves
/// it to that side (or refuses: the same pane, a pinned target, tmux panes). The caller pumps.
pub fn drop_pane(source: PaneId, target: PaneId, x: f32, y: f32) -> bool {
    let side = drop_side(target, x, y);
    with_ws(|ws| ws.move_pane(source, target, side))
}

/// Whether the pane being dragged may land on `target`: not on itself, not on the pinned pane.
fn accepts_drop(target: PaneId) -> bool {
    DRAGGED.get().is_some_and(|source| source != target)
        && with_ws(|ws| !ws.action_info(kukka_core::Action::PinPane, target).checked)
}

/// The title bar's pin button of the pane view `terminal` is in.
pub fn pin_button(terminal: &TerminalWidget) -> Option<gtk::ToggleButton> {
    let bar = terminal
        .parent()?
        .prev_sibling()
        .and_downcast::<gtk::CenterBox>()?;
    bar.end_widget().and_downcast()
}

/// The pane view's title bar as shown: `None` without one, else whether its pin button is
/// shown and lit (debug scripts).
pub fn bar_state(terminal: &TerminalWidget) -> Option<(bool, bool)> {
    let pin = pin_button(terminal)?;
    pin.parent().filter(gtk::Widget::is_visible)?;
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
    if let Some(app) = KukkaApplication::get() {
        app.pump();
    }
}

/// It moves between containers whole (pinning, unpinning), keeping the renderer, frame and
/// input state.
pub struct PaneView {
    id: PaneId,
    root: gtk::Overlay,
    bar: gtk::CenterBox,
    title: gtk::Label,
    pin: gtk::ToggleButton,
    terminal: TerminalWidget,
}

impl PaneView {
    pub fn new(id: PaneId) -> Self {
        let terminal = TerminalWidget::new(id);
        let offload = gtk::GraphicsOffload::new(Some(&terminal));
        offload.set_vexpand(true);

        let title = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption"])
            .build();
        let pin = gtk::ToggleButton::builder()
            .icon_name("view-pin-symbolic")
            .tooltip_text(Action::PinPane.title())
            .css_classes(["flat", "circular"])
            .focus_on_click(false)
            .focusable(false)
            .build();
        let bar = gtk::CenterBox::builder()
            .css_classes(["kukka-pane-title"])
            .visible(false)
            .build();
        bar.set_center_widget(Some(&title));
        bar.set_end_widget(Some(&pin));

        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.append(&bar);
        column.append(&offload);
        // Over the half of the pane a dragged pane would take.
        let highlight = gtk::Box::builder()
            .css_classes(["kukka-pane-drop"])
            .can_target(false)
            .visible(false)
            .build();
        let root = gtk::Overlay::builder().child(&column).build();
        root.add_overlay(&highlight);

        let view = Self {
            id,
            root,
            bar,
            title,
            pin,
            terminal,
        };
        view.setup_bar();
        view.setup_drop(&highlight);
        view
    }

    /// The bar's own gestures: the pin, click to focus, right click for the menu, drag to move.
    fn setup_bar(&self) {
        let id = self.id;
        // `clicked`, not `toggled`: the core decides; the button shows what it says.
        self.pin.connect_clicked(move |pin| {
            if let Some(app) = KukkaApplication::get() {
                app.perform(&Action::PinPane.id(), Some(id));
            }
            refresh_pin(pin, id);
        });

        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = bar)]
            self.bar,
            move |gesture, _, x, y| {
                focus(id);
                if gesture.current_button() == gdk::BUTTON_SECONDARY {
                    // The window's toggles follow the focused pane, which is this one now.
                    let menu = gtk::PopoverMenu::from_model(Some(&menus::pane_bar_context()));
                    menu.set_parent(&bar);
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
            }
        ));
        self.bar.add_controller(click);

        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        drag.connect_prepare(move |_, _, _| {
            Some(gdk::ContentProvider::for_value(
                &PaneDrag(id.get()).to_value(),
            ))
        });
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = bar)]
            self.bar,
            move |source, _| {
                DRAGGED.set(Some(id));
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&bar))), 0, 0);
            }
        ));
        drag.connect_drag_end(|_, _, _| DRAGGED.set(None));
        self.bar.add_controller(drag);
    }

    /// Panes take other panes: the half nearest the pointer lights up, the drop moves the pane.
    fn setup_drop(&self, highlight: &gtk::Box) {
        let id = self.id;
        let side: Rc<Cell<Option<Direction>>> = Rc::default();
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
            move |to: Option<Direction>| {
                if side.replace(to) != to {
                    highlight.set_visible(to.is_some());
                    highlight.queue_resize();
                }
            }
        );
        let drop = gtk::DropTarget::new(PaneDrag::static_type(), gdk::DragAction::MOVE);
        let hover = glib::clone!(
            #[weak(rename_to = root)]
            self.root,
            #[strong]
            show,
            #[upgrade_or]
            gdk::DragAction::empty(),
            move |_: &gtk::DropTarget, x: f64, y: f64| {
                if !accepts_drop(id) {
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
                let Ok(source) = value.get::<PaneDrag>() else {
                    return false;
                };
                let moved = drop_pane(
                    PaneId::from_raw(source.0),
                    id,
                    x as f32 / root.width().max(1) as f32,
                    y as f32 / root.height().max(1) as f32,
                );
                // The new layout arrives after the drop has finished.
                glib::idle_add_local_once(|| {
                    if let Some(app) = KukkaApplication::get() {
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

    pub fn terminal(&self) -> &TerminalWidget {
        &self.terminal
    }

    /// Mirrors the core: whether the pane shows its title bar, its title and its pin.
    pub fn sync(&self, title_bar: bool) {
        self.bar.set_visible(title_bar);
        if title_bar {
            self.refresh_title();
            refresh_pin(&self.pin, self.id);
        }
    }

    /// The pane's program changed its title.
    pub fn refresh_title(&self) {
        if self.bar.is_visible() {
            self.title.set_label(&with_ws(|ws| ws.pane_title(self.id)));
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

    /// Allocates the pane at `rect` (container coordinates); `None` hides it (zoom).
    pub fn place(&self, rect: Option<Rect>) {
        self.root.set_child_visible(rect.is_some());
        if let Some(rect) = rect {
            self.root.size_allocate(&allocation(rect, 0.0), -1);
        }
    }

    /// The height of the title bar as allocated; 0 without one.
    pub fn bar_height(&self) -> i32 {
        if self.bar.is_visible() {
            self.bar.height()
        } else {
            0
        }
    }

    /// Minimum and natural size.
    pub fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32) {
        let (min, nat, ..) = self.root.measure(orientation, for_size);
        (min, nat)
    }
}
