//! `TabContent`: the child of one `AdwTabPage`, mirroring one core tab.
//!
//! Panes and dividers are placed at the rectangles `Workspace::layout_rects` computes, so the
//! core is the only layout model (ratios, zoom, gaps). Dragging a divider sets the split ratio
//! in the core and re-reads the rectangles. Panes are created and dropped as the tab's
//! snapshot gains or loses them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{glib, graphene};
use kukka_core::{Axis, LayoutNodeKind, LayoutRects, PaneId, Rect, SplitId, TabId, TabSnapshot};

use super::app::with_ws;
use super::terminal::TerminalWidget;

/// Gap between panes (the divider line), logical pixels.
const GAP: f32 = 1.0;
/// Extra grab area on each side of a divider line.
const GRIP: f32 = 3.0;

pub struct Pane {
    offload: gtk::GraphicsOffload,
    terminal: TerminalWidget,
}

pub struct Divider {
    split: SplitId,
    line: gtk::Separator,
    grip: gtk::Box,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TabContent {
        pub tab: Cell<Option<TabId>>,
        pub focused: Cell<Option<PaneId>>,
        pub panes: RefCell<HashMap<PaneId, Pane>>,
        pub dividers: RefCell<Vec<Divider>>,
        /// Rectangles of the last allocation, for divider drags.
        pub rects: RefCell<Option<LayoutRects>>,
        /// Divider drag start in tab coordinates.
        pub drag_start: Cell<(f64, f64)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TabContent {
        const NAME: &'static str = "KukkaTabContent";
        type Type = super::TabContent;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for TabContent {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for TabContent {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            // A new window has one pane: its natural size (the configured grid) sizes the window.
            self.panes
                .borrow()
                .values()
                .fold((0, 0, -1, -1), |(min, nat, ..), pane| {
                    let (m, n, ..) = pane.offload.measure(orientation, for_size);
                    (min.max(m), nat.max(n), -1, -1)
                })
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(tab) = self.tab.get() else { return };
            let area = Rect::new(0.0, 0.0, width as f32, height as f32);
            let Some(rects) = with_ws(|ws| ws.layout_rects(tab, area, GAP)) else {
                return;
            };
            for (id, pane) in self.panes.borrow().iter() {
                match rects.panes.iter().find(|r| r.pane == *id) {
                    Some(r) => {
                        pane.offload.set_child_visible(true);
                        pane.offload.size_allocate(&allocation(r.rect, 0.0), -1);
                    }
                    None => pane.offload.set_child_visible(false),
                }
            }
            for divider in self.dividers.borrow().iter() {
                let visible = rects.dividers.iter().find(|d| d.split == divider.split);
                divider.line.set_child_visible(visible.is_some());
                divider.grip.set_child_visible(visible.is_some());
                if let Some(d) = visible {
                    divider.line.size_allocate(&allocation(d.rect, 0.0), -1);
                    divider.grip.size_allocate(&allocation(d.rect, GRIP), -1);
                }
            }
            self.rects.replace(Some(rects));
        }
    }
}

glib::wrapper! {
    pub struct TabContent(ObjectSubclass<imp::TabContent>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn allocation(rect: Rect, grow: f32) -> gtk::Allocation {
    let x0 = (rect.x - grow).round() as i32;
    let y0 = (rect.y - grow).round() as i32;
    let x1 = (rect.x + rect.width + grow).round() as i32;
    let y1 = (rect.y + rect.height + grow).round() as i32;
    gtk::Allocation::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
}

impl TabContent {
    pub fn new(tab: TabId) -> Self {
        let content: Self = glib::Object::new();
        content.imp().tab.set(Some(tab));
        content
    }

    pub fn tab(&self) -> Option<TabId> {
        self.imp().tab.get()
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        self.imp().focused.get()
    }

    pub fn terminals(&self) -> Vec<TerminalWidget> {
        self.imp()
            .panes
            .borrow()
            .values()
            .map(|p| p.terminal.clone())
            .collect()
    }

    pub fn terminal(&self, pane: PaneId) -> Option<TerminalWidget> {
        self.imp()
            .panes
            .borrow()
            .get(&pane)
            .map(|p| p.terminal.clone())
    }

    /// Moves keyboard focus to the core's focused pane.
    pub fn focus_terminal(&self) {
        if let Some(term) = self.focused_pane().and_then(|p| self.terminal(p))
            && !term.has_focus()
        {
            term.grab_focus();
        }
    }

    /// Mirrors the tab's snapshot: creates and drops pane views and dividers.
    pub fn sync(&self, tab: &TabSnapshot) {
        let imp = self.imp();
        let ids: Vec<PaneId> = tab
            .nodes
            .iter()
            .filter_map(|n| match n.kind {
                LayoutNodeKind::Pane(id) => Some(id),
                LayoutNodeKind::Split { .. } => None,
            })
            .collect();
        let splits: Vec<(SplitId, Axis)> = tab
            .nodes
            .iter()
            .filter_map(|n| match n.kind {
                LayoutNodeKind::Split { id, axis, .. } => Some((id, axis)),
                LayoutNodeKind::Pane(_) => None,
            })
            .collect();

        imp.panes.borrow_mut().retain(|id, pane| {
            let keep = ids.contains(id);
            if !keep {
                pane.offload.unparent();
            }
            keep
        });
        for id in &ids {
            if !imp.panes.borrow().contains_key(id) {
                let terminal = TerminalWidget::new(*id);
                let offload = gtk::GraphicsOffload::new(Some(&terminal));
                // Panes go below the dividers.
                offload.insert_after(self, None::<&gtk::Widget>);
                imp.panes
                    .borrow_mut()
                    .insert(*id, Pane { offload, terminal });
            }
        }

        imp.dividers.borrow_mut().retain(|d| {
            let keep = splits.iter().any(|(id, _)| *id == d.split);
            if !keep {
                d.line.unparent();
                d.grip.unparent();
            }
            keep
        });
        for (split, axis) in splits {
            if !imp.dividers.borrow().iter().any(|d| d.split == split) {
                let divider = self.divider(split, axis);
                imp.dividers.borrow_mut().push(divider);
            }
        }

        imp.focused.set(Some(tab.focused));
        let multi = ids.len() > 1 && !tab.zoomed;
        for (id, pane) in imp.panes.borrow().iter() {
            pane.terminal.set_active(!multi || *id == tab.focused);
        }
        self.queue_allocate();
    }

    fn divider(&self, split: SplitId, axis: Axis) -> Divider {
        let (line_orientation, cursor) = match axis {
            Axis::Horizontal => (gtk::Orientation::Vertical, "col-resize"),
            Axis::Vertical => (gtk::Orientation::Horizontal, "row-resize"),
        };
        let line = gtk::Separator::new(line_orientation);
        line.set_parent(self);
        let grip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        grip.set_cursor_from_name(Some(cursor));
        grip.set_parent(self);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            #[weak]
            grip,
            move |_, x, y| {
                let start = grip.compute_point(&tab, &graphene::Point::new(x as f32, y as f32));
                if let Some(p) = start {
                    tab.imp()
                        .drag_start
                        .set((f64::from(p.x()), f64::from(p.y())));
                }
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move |_, dx, dy| {
                let (x, y) = tab.imp().drag_start.get();
                let ratio = tab.imp().rects.borrow().as_ref().and_then(|r| {
                    let divider = r.dividers.iter().find(|d| d.split == split)?;
                    Some(divider.ratio_at((x + dx) as f32, (y + dy) as f32))
                });
                if let Some(ratio) = ratio
                    && with_ws(|ws| ws.set_split_ratio(split, ratio))
                {
                    tab.queue_allocate();
                }
            }
        ));
        grip.add_controller(drag);
        Divider { split, line, grip }
    }
}
