//! `TabContent`: the child of one `AdwTabPage`, mirroring one core tab.
//!
//! Panes and dividers are placed at the rectangles `Workspace::layout_rects` computes, so the
//! core is the only layout model (ratios, zoom, gaps). Dragging a divider sets the split ratio
//! in the core and re-reads the rectangles. Panes are created and dropped as the tab's
//! snapshot gains or loses them. While the window's find panel searches a pane of this tab,
//! it is a child here too, over the top right corner of that pane (ADR 0003).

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
/// Gap between the find panel and the top and right edges of its pane.
pub const FIND_MARGIN: i32 = 8;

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
        /// The window's find panel and the pane it searches (`set_find_panel`).
        pub find: RefCell<Option<(PaneId, gtk::Widget)>>,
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
            if let Some((pane, panel)) = self.find.borrow().as_ref() {
                let area = rects.panes.iter().find(|r| r.pane == *pane);
                panel.set_child_visible(area.is_some());
                if let (Some(area), Some(searched)) = (area, self.panes.borrow().get(pane)) {
                    let area = allocation(area.rect, 0.0);
                    let at = find_panel_allocation(panel, &area);
                    panel.size_allocate(&at, -1);
                    searched.terminal.set_search_cover(Some((
                        at.x() - area.x(),
                        at.y() + at.height() - area.y(),
                    )));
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

/// The find panel at the top right corner of `pane`: as wide as it wants where the pane
/// leaves room for it and the margins, else as wide as the room (at least its minimum).
fn find_panel_allocation(panel: &gtk::Widget, pane: &gtk::Allocation) -> gtk::Allocation {
    let (min, natural, ..) = panel.measure(gtk::Orientation::Horizontal, -1);
    let width = natural.min(pane.width() - 2 * FIND_MARGIN).max(min);
    let (_, height, ..) = panel.measure(gtk::Orientation::Vertical, width);
    gtk::Allocation::new(
        pane.x() + pane.width() - FIND_MARGIN - width,
        pane.y() + FIND_MARGIN,
        width,
        height,
    )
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

    /// Shows `panel`, the window's find panel, over the top right corner of `pane`, above the
    /// panes and dividers, and gives the pane the area that it covers (ADR 0003). `None`
    /// takes the panel away. A panel in another tab leaves that tab.
    pub fn set_find_panel(&self, find: Option<(PaneId, &gtk::Widget)>) {
        let imp = self.imp();
        if let Some((pane, panel)) = imp.find.take() {
            if let Some(terminal) = self.terminal(pane) {
                terminal.set_search_cover(None);
            }
            if find.is_none_or(|(_, new)| *new != panel) {
                panel.unparent();
            }
        }
        if let Some((pane, panel)) = find {
            if panel.parent().as_ref() != Some(self.upcast_ref()) {
                if let Some(other) = panel.parent().and_downcast::<TabContent>() {
                    other.set_find_panel(None);
                }
                panel.set_parent(self);
            }
            imp.find.replace(Some((pane, panel.clone())));
        }
        self.queue_allocate();
    }

    /// The pane that the find panel in this tab searches.
    pub fn find_pane(&self) -> Option<PaneId> {
        self.imp().find.borrow().as_ref().map(|(pane, _)| *pane)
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
        // The find panel stays above new dividers.
        if let Some((_, panel)) = imp.find.borrow().as_ref() {
            panel.insert_before(self, None::<&gtk::Widget>);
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

        // GTK gives the drag offset in the grip's coordinates, and the grip moves with the
        // divider: convert the pointer to tab coordinates instead, at each event.
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            #[weak]
            grip,
            move |drag, dx, dy| {
                let ratio = drag.start_point().and_then(|(x, y)| {
                    let pointer = graphene::Point::new((x + dx) as f32, (y + dy) as f32);
                    let p = grip.compute_point(&tab, &pointer)?;
                    let rects = tab.imp().rects.borrow();
                    let divider = rects.as_ref()?.dividers.iter().find(|d| d.split == split)?;
                    Some(divider.ratio_at(p.x(), p.y()))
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
