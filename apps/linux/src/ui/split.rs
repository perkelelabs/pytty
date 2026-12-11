//! Split dividers and the geometry `TabContent` (a tab's panes) and `PinnedSplit` (the
//! window's pinned pane) share. Both place pane views (`pane.rs`) and dividers at rectangles
//! the core computes.

use gtk::prelude::*;
use gtk::{glib, graphene};
use kukka_core::{Axis, DividerRect, Rect, SplitId};

use super::app::with_ws;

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

/// The line between the halves of a split, with a wider grip; dragging it sets the split's
/// ratio in the core and re-allocates the container.
pub struct Divider {
    split: SplitId,
    line: gtk::Separator,
    grip: gtk::Box,
}

impl Divider {
    /// `rect` is the divider's rectangle in `parent`'s last allocation.
    pub fn new<P: IsA<gtk::Widget>>(
        parent: &P,
        split: SplitId,
        axis: Axis,
        rect: impl Fn(&P) -> Option<DividerRect> + 'static,
    ) -> Self {
        let (line_orientation, cursor) = match axis {
            Axis::Horizontal => (gtk::Orientation::Vertical, "col-resize"),
            Axis::Vertical => (gtk::Orientation::Horizontal, "row-resize"),
        };
        let line = gtk::Separator::new(line_orientation);
        line.set_parent(parent);
        let grip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        grip.set_cursor_from_name(Some(cursor));
        grip.set_parent(parent);

        // GTK gives the drag offset in the grip's coordinates, and the grip moves with the
        // divider: convert the pointer to the parent's coordinates instead, at each event.
        let drag = gtk::GestureDrag::new();
        let weak = ObjectExt::downgrade(parent);
        drag.connect_drag_update(glib::clone!(
            #[weak]
            grip,
            move |drag, dx, dy| {
                let Some(parent) = weak.upgrade() else { return };
                let ratio = drag.start_point().and_then(|(x, y)| {
                    let pointer = graphene::Point::new((x + dx) as f32, (y + dy) as f32);
                    let p = grip.compute_point(&parent, &pointer)?;
                    Some(rect(&parent)?.ratio_at(p.x(), p.y()))
                });
                if let Some(ratio) = ratio
                    && with_ws(|ws| ws.set_split_ratio(split, ratio))
                {
                    parent.queue_allocate();
                }
            }
        ));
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

    /// Allocates the line and its grip at `rect`; `None` hides them. Non-draggable dividers
    /// (outside the zoom root of a zoomed tab) keep their separator line without the grab
    /// target.
    pub fn place(&self, rect: Option<&DividerRect>) {
        self.line.set_child_visible(rect.is_some());
        self.grip
            .set_child_visible(rect.is_some_and(|d| d.draggable));
        if let Some(d) = rect {
            self.line.size_allocate(&allocation(d.rect, 0.0), -1);
            if d.draggable {
                self.grip.size_allocate(&allocation(d.rect, GRIP), -1);
            }
        }
    }
}
