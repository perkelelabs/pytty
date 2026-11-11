//! Pane views and split dividers, the parts `TabContent` (a tab's panes) and `PinnedSplit`
//! (the window's pinned pane) are made of. Both place them at rectangles the core computes.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, graphene};
use kukka_core::{Axis, DividerRect, PaneId, Rect, SplitId};

use super::app::with_ws;
use super::terminal::TerminalWidget;

/// Gap between panes (the divider line), logical pixels.
pub const GAP: f32 = 1.0;
/// Extra grab area on each side of a divider line.
const GRIP: f32 = 3.0;

pub fn allocation(rect: Rect, grow: f32) -> gtk::Allocation {
    let x0 = (rect.x - grow).round() as i32;
    let y0 = (rect.y - grow).round() as i32;
    let x1 = (rect.x + rect.width + grow).round() as i32;
    let y1 = (rect.y + rect.height + grow).round() as i32;
    gtk::Allocation::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
}

/// The view of one pane: its terminal inside a `GtkGraphicsOffload`. It moves between
/// containers whole (pinning, unpinning), keeping the renderer, frame and input state.
pub struct PaneView {
    id: PaneId,
    offload: gtk::GraphicsOffload,
    terminal: TerminalWidget,
}

impl PaneView {
    pub fn new(id: PaneId) -> Self {
        let terminal = TerminalWidget::new(id);
        let offload = gtk::GraphicsOffload::new(Some(&terminal));
        Self { id, offload, terminal }
    }

    pub fn id(&self) -> PaneId {
        self.id
    }

    pub fn terminal(&self) -> &TerminalWidget {
        &self.terminal
    }

    /// Makes `parent` the container, below its other children (dividers).
    pub fn attach(&self, parent: &impl IsA<gtk::Widget>) {
        if self.offload.parent().as_ref() != Some(parent.upcast_ref()) {
            self.offload.unparent();
            self.offload.insert_after(parent, None::<&gtk::Widget>);
        }
    }

    pub fn detach(&self) {
        self.offload.unparent();
    }

    /// Allocates the pane at `rect` (container coordinates); `None` hides it (zoom).
    pub fn place(&self, rect: Option<Rect>) {
        self.offload.set_child_visible(rect.is_some());
        if let Some(rect) = rect {
            self.offload.size_allocate(&allocation(rect, 0.0), -1);
        }
    }

    /// Minimum and natural size.
    pub fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32) {
        let (min, nat, ..) = self.offload.measure(orientation, for_size);
        (min, nat)
    }
}

/// The line between the halves of a split, with a wider grip; dragging it sets the split's
/// ratio in the core and re-allocates the container.
pub struct Divider {
    split: SplitId,
    line: gtk::Separator,
    grip: gtk::Box,
}

impl Divider {
    /// `rect` is the divider's rectangle in `parent`'s last allocation.
    pub fn new<P: IsA<gtk::Widget>>(parent: &P, split: SplitId, axis: Axis, rect: impl Fn(&P) -> Option<DividerRect> + 'static) -> Self {
        let (line_orientation, cursor) = match axis {
            Axis::Horizontal => (gtk::Orientation::Vertical, "col-resize"),
            Axis::Vertical => (gtk::Orientation::Horizontal, "row-resize"),
        };
        let line = gtk::Separator::new(line_orientation);
        line.set_parent(parent);
        let grip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        grip.set_cursor_from_name(Some(cursor));
        grip.set_parent(parent);

        // Drag start in the parent's coordinates.
        let start = Rc::new(Cell::new((0.0, 0.0)));
        let drag = gtk::GestureDrag::new();
        let weak = ObjectExt::downgrade(parent);
        drag.connect_drag_begin(glib::clone!(
            #[strong]
            weak,
            #[weak]
            grip,
            #[strong]
            start,
            move |_, x, y| {
                let point = weak.upgrade().and_then(|parent| grip.compute_point(&parent, &graphene::Point::new(x as f32, y as f32)));
                if let Some(p) = point {
                    start.set((f64::from(p.x()), f64::from(p.y())));
                }
            }
        ));
        drag.connect_drag_update(move |_, dx, dy| {
            let Some(parent) = weak.upgrade() else { return };
            let (x, y) = start.get();
            if let Some(ratio) = rect(&parent).map(|d| d.ratio_at((x + dx) as f32, (y + dy) as f32))
                && with_ws(|ws| ws.set_split_ratio(split, ratio))
            {
                parent.queue_allocate();
            }
        });
        grip.add_controller(drag);
        Self { split, line, grip }
    }

    pub fn split(&self) -> SplitId {
        self.split
    }

    pub fn detach(&self) {
        self.line.unparent();
        self.grip.unparent();
    }

    /// Allocates the line and its grip at `rect`; `None` hides them (zoom).
    pub fn place(&self, rect: Option<&DividerRect>) {
        self.line.set_child_visible(rect.is_some());
        self.grip.set_child_visible(rect.is_some());
        if let Some(d) = rect {
            self.line.size_allocate(&allocation(d.rect, 0.0), -1);
            self.grip.size_allocate(&allocation(d.rect, GRIP), -1);
        }
    }
}
