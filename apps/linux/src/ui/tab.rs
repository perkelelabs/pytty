//! `TabContent`: the child of one `AdwTabPage`, mirroring one core tab.
//!
//! Panes and dividers are placed at the rectangles `Workspace::tab_rects` computes, so the
//! core is the only layout model (ratios, zoom, gaps). Dragging a divider sets the split ratio
//! in the core and re-reads the rectangles. Panes are created and dropped as the tab's
//! snapshot gains or loses them. The window's pinned pane is in every tab's snapshot but in
//! no `TabContent`: `PinnedSplit` shows it next to the tab view.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use kukka_core::{Axis, LayoutNodeKind, LayoutRects, PaneId, Rect, SplitId, TabId, TabSnapshot};

use super::app::with_ws;
use super::pane::PaneView;
use super::split::{Divider, GAP};
use super::terminal::TerminalWidget;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TabContent {
        pub tab: Cell<Option<TabId>>,
        pub focused: Cell<Option<PaneId>>,
        pub panes: RefCell<HashMap<PaneId, PaneView>>,
        pub dividers: RefCell<Vec<Divider>>,
        /// Rectangles of the last allocation, for divider drags.
        pub rects: RefCell<Option<LayoutRects>>,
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
            self.panes.borrow().values().fold((0, 0, -1, -1), |(min, nat, ..), pane| {
                let (m, n) = pane.measure(orientation, for_size);
                (min.max(m), nat.max(n), -1, -1)
            })
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(tab) = self.tab.get() else { return };
            let area = Rect::new(0.0, 0.0, width as f32, height as f32);
            let Some(rects) = with_ws(|ws| ws.tab_rects(tab, area, GAP)) else { return };
            for (id, pane) in self.panes.borrow().iter() {
                pane.place(rects.panes.iter().find(|r| r.pane == *id).map(|r| r.rect));
            }
            for divider in self.dividers.borrow().iter() {
                divider.place(rects.dividers.iter().find(|d| d.split == divider.split()));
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
        self.imp().panes.borrow().values().map(|p| p.terminal().clone()).collect()
    }

    pub fn terminal(&self, pane: PaneId) -> Option<TerminalWidget> {
        self.imp().panes.borrow().get(&pane).map(|p| p.terminal().clone())
    }

    /// A pane's program changed its title: the title bars show it.
    pub fn refresh_titles(&self) {
        self.imp().panes.borrow().values().for_each(PaneView::refresh_title);
    }

    /// Hands over the view of a pane that leaves this tab for the window's pinned place.
    pub fn take_pane(&self, pane: PaneId) -> Option<PaneView> {
        self.imp().panes.borrow_mut().remove(&pane)
    }

    /// Mirrors the tab's snapshot: creates and drops pane views and dividers. `pinned` is the
    /// window's pinned pane: the outermost split of the snapshot, shown by `PinnedSplit`.
    /// A pane that was pinned before comes with its view, from `spare`. Returns whether the
    /// tab's set of panes changed.
    pub fn sync(&self, tab: &TabSnapshot, pinned: Option<PaneId>, spare: &mut Vec<PaneView>) -> bool {
        let imp = self.imp();
        let own = &tab.nodes[usize::from(pinned.is_some()).min(tab.nodes.len())..];
        let ids: Vec<PaneId> = own
            .iter()
            .filter_map(|n| match n.kind {
                LayoutNodeKind::Pane(id) => Some(id).filter(|id| Some(*id) != pinned),
                LayoutNodeKind::Split { .. } => None,
            })
            .collect();
        let splits: Vec<(SplitId, Axis)> = own
            .iter()
            .filter_map(|n| match n.kind {
                LayoutNodeKind::Split { id, axis, .. } => Some((id, axis)),
                LayoutNodeKind::Pane(_) => None,
            })
            .collect();

        let mut changed = false;
        imp.panes.borrow_mut().retain(|id, pane| {
            let keep = ids.contains(id);
            if !keep {
                pane.detach();
                changed = true;
            }
            keep
        });
        for id in &ids {
            if !imp.panes.borrow().contains_key(id) {
                let view = match spare.iter().position(|v| v.id() == *id) {
                    Some(index) => spare.swap_remove(index),
                    None => PaneView::new(*id),
                };
                view.attach(self);
                imp.panes.borrow_mut().insert(*id, view);
                changed = true;
            }
        }

        imp.dividers.borrow_mut().retain(|d| {
            let keep = splits.iter().any(|(id, _)| *id == d.split());
            if !keep {
                d.detach();
            }
            keep
        });
        for (split, axis) in splits {
            if !imp.dividers.borrow().iter().any(|d| d.split() == split) {
                let divider = Divider::new(self, split, axis, move |tab: &Self| {
                    tab.imp().rects.borrow().as_ref()?.dividers.iter().find(|d| d.split == split).copied()
                });
                imp.dividers.borrow_mut().push(divider);
            }
        }

        imp.focused.set(Some(tab.focused));
        // The pinned pane is always next to the tab's panes, zoomed or not.
        let multi = pinned.is_some() || (ids.len() > 1 && !tab.zoomed);
        for (id, pane) in imp.panes.borrow().iter() {
            pane.set_active(!multi || *id == tab.focused);
            pane.sync(tab.title_bars);
        }
        self.queue_allocate();
        changed
    }
}
