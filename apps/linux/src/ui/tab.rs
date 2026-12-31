//! A container for one split tree, either a native tab page or the shared pinned group.
//! The core computes pane and divider rectangles within the widget's allocation.
//! Both uses retain live pane views and report divider drags to the same split IDs.
//! While the window's find panel searches a pane of this container, it is a child here too,
//! over the top right corner of that pane's terminal (ADR 0003).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use pytty_core::{
    Axis, Direction, LayoutNode, LayoutNodeKind, LayoutRects, PaneId, Rect, SplitId, TabId,
    TabSnapshot, WindowId,
};

use super::app::with_ws;
use super::composer::ComposerBar;
use super::pane::{DEFAULT_STRIP, PaneView};
use super::split::{Divider, GAP, allocation};
use super::terminal::TerminalWidget;

/// Gap between the find panel and the top and right edges of its pane.
pub const FIND_MARGIN: i32 = 8;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TabContent {
        pub tab: Cell<Option<TabId>>,
        pub pinned_window: Cell<Option<WindowId>>,
        pub focused: Cell<Option<PaneId>>,
        pub panes: RefCell<HashMap<PaneId, PaneView>>,
        pub dividers: RefCell<Vec<Divider>>,
        /// Rectangles of the last allocation, for divider drags.
        pub rects: RefCell<Option<LayoutRects>>,
        /// The window's find panel and the pane it searches (`set_find_panel`).
        pub find: RefCell<Option<(PaneId, gtk::Widget)>>,
        /// The split tree of the last sync, with the split ratios.
        pub nodes: RefCell<Vec<LayoutNode>>,
        pub title_bars: Cell<Option<bool>>,
        pub last_multi: Cell<bool>,
        /// Last applied tab indicator mark and attention state.
        pub status_mark: RefCell<Option<(Option<crate::ui::pane_status::StatusMark>, bool)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TabContent {
        const NAME: &'static str = "PyTTYTabContent";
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
                    let (m, n) = pane.measure(orientation, for_size);
                    (min.max(m), nat.max(n), -1, -1)
                })
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let area = Rect::new(0.0, 0.0, width as f32, height as f32);
            let strip = self
                .panes
                .borrow()
                .values()
                .filter_map(PaneView::bar_strip_height)
                .fold(0.0_f32, f32::max)
                .max(DEFAULT_STRIP);
            let Some(rects) = with_ws(|ws| match self.pinned_window.get() {
                Some(window) => ws.pinned_group_rects(window, area, GAP),
                None => ws.tab_rects(self.tab.get()?, area, GAP, strip),
            }) else {
                return;
            };
            for (id, pane) in self.panes.borrow().iter() {
                pane.place(rects.panes.iter().find(|r| r.pane == *id).map(|r| r.rect));
            }
            for divider in self.dividers.borrow().iter() {
                divider.place(rects.dividers.iter().find(|d| d.split == divider.split()));
            }
            if let Some((pane, panel)) = self.find.borrow().as_ref() {
                let area = rects
                    .panes
                    .iter()
                    .find(|r| r.pane == *pane && r.collapsed.is_none());
                panel.set_child_visible(area.is_some());
                if let (Some(area), Some(searched)) = (area, self.panes.borrow().get(pane)) {
                    // The terminal's area: the pane without its title bar.
                    let pane = allocation(area.rect, 0.0);
                    let bar = searched.bar_height().min(pane.height() - 1);
                    let area = gtk::Allocation::new(
                        pane.x(),
                        pane.y() + bar,
                        pane.width(),
                        pane.height() - bar,
                    );
                    let at = find_panel_allocation(panel, &area);
                    panel.size_allocate(&at, -1);
                    searched.terminal().set_search_cover(Some((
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

    pub fn for_pinned(window: WindowId) -> Self {
        let content: Self = glib::Object::new();
        content.imp().pinned_window.set(Some(window));
        content
    }

    pub fn tab(&self) -> Option<TabId> {
        self.imp().tab.get()
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        self.imp().focused.get()
    }

    /// The pane and its half that a drop of a tab at `at` takes ([`PaneView::drop_at`]).
    pub fn drop_at(
        &self,
        at: Option<(TabId, f64, f64)>,
        relative_to: &gtk::Widget,
    ) -> Option<(PaneId, Direction)> {
        let panes = self.imp().panes.borrow();
        // Each pane gets the point: the one that the pointer left hides its light.
        let hits: Vec<_> = panes
            .values()
            .filter_map(|pane| pane.drop_at(at, relative_to))
            .collect();
        hits.first().copied()
    }

    pub fn terminals(&self) -> Vec<TerminalWidget> {
        self.imp()
            .panes
            .borrow()
            .values()
            .map(|p| p.terminal().clone())
            .collect()
    }

    pub fn terminal(&self, pane: PaneId) -> Option<TerminalWidget> {
        self.imp()
            .panes
            .borrow()
            .get(&pane)
            .map(|p| p.terminal().clone())
    }

    pub fn composer(&self, pane: PaneId) -> Option<Rc<ComposerBar>> {
        self.imp()
            .panes
            .borrow()
            .get(&pane)
            .and_then(PaneView::composer)
    }

    pub fn focus_composer(&self, pane: PaneId) {
        if let Some(view) = self.imp().panes.borrow().get(&pane) {
            view.focus_composer();
        }
    }

    pub fn sync_composer(&self, pane: PaneId) {
        if let Some(view) = self.imp().panes.borrow().get(&pane) {
            view.sync_composer();
        }
    }

    pub fn sync_composers(&self) {
        self.imp()
            .panes
            .borrow()
            .values()
            .for_each(PaneView::sync_composer);
    }

    pub fn all_composers(&self) -> Vec<Rc<ComposerBar>> {
        self.imp()
            .panes
            .borrow()
            .values()
            .filter_map(PaneView::composer)
            .collect()
    }

    pub fn is_reading(&self, pane: PaneId) -> bool {
        self.imp()
            .panes
            .borrow()
            .get(&pane)
            .is_some_and(PaneView::is_reading)
    }

    pub fn focus_read(&self, pane: PaneId) {
        if let Some(view) = self.imp().panes.borrow().get(&pane) {
            view.focus_read();
        }
    }

    pub fn notify_read_screen(&self, pane: PaneId) {
        if let Some(view) = self.imp().panes.borrow().get(&pane) {
            view.notify_read_screen();
        }
    }

    pub fn set_reading(&self, pane: PaneId, agent: Option<pytty_read::Agent>) {
        if let Some(view) = self.imp().panes.borrow().get(&pane) {
            view.set_reading(agent);
        }
    }

    pub fn all_read_views(&self) -> Vec<Rc<super::read_view::ReadView>> {
        self.imp()
            .panes
            .borrow()
            .values()
            .filter_map(PaneView::read_view)
            .collect()
    }

    pub fn pane_ids(&self) -> Vec<PaneId> {
        self.imp().panes.borrow().keys().copied().collect()
    }

    /// Title bar height (logical px) above `pane`'s terminal widget.
    pub fn pane_bar_height(&self, pane: PaneId) -> i32 {
        self.imp()
            .panes
            .borrow()
            .get(&pane)
            .map_or(0, PaneView::bar_height)
    }

    /// A pane's program changed its title: the title bars show it.
    pub fn refresh_titles(&self) {
        self.imp()
            .panes
            .borrow()
            .values()
            .for_each(PaneView::refresh_title);
    }

    /// Updates a single pane's title bar.
    pub fn refresh_title(&self, pane: PaneId) {
        if let Some(view) = self.imp().panes.borrow().get(&pane) {
            view.refresh_title();
        }
    }

    /// Returns `true` and caches the new state when the tab indicator needs updating.
    pub fn update_status_mark(
        &self,
        mark: Option<super::pane_status::StatusMark>,
        needs_attention: bool,
    ) -> bool {
        let next = (mark, needs_attention);
        let mut slot = self.imp().status_mark.borrow_mut();
        if slot.as_ref() == Some(&next) {
            return false;
        }
        *slot = Some(next);
        true
    }

    /// Hands over the view of a pane that leaves this tab for the window's pinned place.
    pub fn take_pane(&self, pane: PaneId) -> Option<PaneView> {
        self.imp().panes.borrow_mut().remove(&pane)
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

    /// Reconcile one subtree. A pane moving between the tab and the dock brings its view.
    pub fn sync(
        &self,
        tab: &TabSnapshot,
        own: &[LayoutNode],
        multi: bool,
        spare: &mut Vec<PaneView>,
    ) -> bool {
        let imp = self.imp();
        let ids: Vec<PaneId> = own
            .iter()
            .filter_map(|n| match n.kind {
                LayoutNodeKind::Pane(id) => Some(id),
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
                    tab.imp()
                        .rects
                        .borrow()
                        .as_ref()?
                        .dividers
                        .iter()
                        .find(|d| d.split == split)
                        .copied()
                });
                imp.dividers.borrow_mut().push(divider);
            }
        }
        // The find panel stays above new dividers.
        if let Some((_, panel)) = imp.find.borrow().as_ref() {
            panel.insert_before(self, None::<&gtk::Widget>);
        }

        let nodes_changed = *imp.nodes.borrow() != own;
        if nodes_changed {
            imp.nodes.replace(own.to_vec());
        }
        let focus_changed = imp.focused.replace(Some(tab.focused)) != Some(tab.focused);
        let title_bars_changed =
            imp.title_bars.replace(Some(tab.title_bars)) != Some(tab.title_bars);
        let multi = multi || ids.len() > 1;
        let multi_changed = imp.last_multi.replace(multi) != multi;
        let is_pinned = imp.pinned_window.get().is_some();
        let mut pane_layout_changed = false;
        for (id, pane) in imp.panes.borrow().iter() {
            let collapsed = if is_pinned {
                None
            } else {
                with_ws(|ws| ws.pane_collapsed(*id))
            };
            pane.set_active(!multi || *id == tab.focused);
            if pane.sync(tab.title_bars, collapsed) {
                pane_layout_changed = true;
            }
        }
        if changed
            || nodes_changed
            || focus_changed
            || title_bars_changed
            || multi_changed
            || pane_layout_changed
        {
            self.queue_allocate();
        }
        changed
    }
}
