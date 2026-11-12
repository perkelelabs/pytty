//! `PinnedSplit`: the window's content area, shared between the tab view and the window's
//! pinned pane (`pin_pane`, "Show Pane in All Tabs").
//!
//! The pinned pane is one view outside the `AdwTabView`: it stays put while tabs are
//! switched, dragged between windows or shown in the overview, and it is never reparented
//! between pages. The core says where it goes (`Workspace::pinned_rects`); the tab view gets
//! what is left, and each `TabContent` lays its own panes out there. Without a pinned pane
//! the tab view fills the area.

use std::cell::{Cell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use kukka_core::{Axis, PaneId, PinnedRects, Rect, SplitId};

use super::app::with_ws;
use super::pane::PaneView;
use super::split::{Divider, GAP, allocation};
use super::terminal::TerminalWidget;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PinnedSplit {
        pub child: RefCell<Option<gtk::Widget>>,
        pub pane: RefCell<Option<PaneView>>,
        pub divider: RefCell<Option<(Divider, Axis)>>,
        /// Rectangles of the last allocation, for divider drags.
        pub rects: Cell<Option<PinnedRects>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PinnedSplit {
        const NAME: &'static str = "KukkaPinnedSplit";
        type Type = super::PinnedSplit;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for PinnedSplit {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for PinnedSplit {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (mut min, mut nat, ..) = self.child.borrow().as_ref().map_or((0, 0, -1, -1), |c| c.measure(orientation, for_size));
            if let (Some(pane), Some((_, axis))) = (self.pane.borrow().as_ref(), self.divider.borrow().as_ref()) {
                let (pane_min, _) = pane.measure(orientation, for_size);
                let along = matches!((axis, orientation), (Axis::Horizontal, gtk::Orientation::Horizontal) | (Axis::Vertical, gtk::Orientation::Vertical));
                if along {
                    min += pane_min + GAP as i32;
                    nat += pane_min + GAP as i32;
                } else {
                    min = min.max(pane_min);
                    nat = nat.max(min);
                }
            }
            (min, nat, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let area = Rect::new(0.0, 0.0, width as f32, height as f32);
            let pane = self.pane.borrow();
            let rects = pane.as_ref().and_then(|view| {
                let id = view.id();
                with_ws(|ws| ws.pinned_rects(ws.window_of(id)?, area, GAP)).filter(|r| r.pane.pane == id)
            });
            if let Some(child) = self.child.borrow().as_ref() {
                child.size_allocate(&allocation(rects.map_or(area, |r| r.tabs), 0.0), -1);
            }
            if let Some(view) = pane.as_ref() {
                view.place(rects.map(|r| r.pane.rect));
            }
            if let Some((divider, _)) = self.divider.borrow().as_ref() {
                divider.place(rects.as_ref().map(|r| &r.divider));
            }
            self.rects.set(rects);
        }
    }
}

glib::wrapper! {
    pub struct PinnedSplit(ObjectSubclass<imp::PinnedSplit>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PinnedSplit {
    /// `child` (the tab view) fills whatever the pinned pane leaves.
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let split: Self = glib::Object::new();
        child.set_parent(&split);
        split.imp().child.replace(Some(child.clone().upcast()));
        split
    }

    pub fn pane(&self) -> Option<PaneId> {
        self.imp().pane.borrow().as_ref().map(PaneView::id)
    }

    pub fn terminal(&self) -> Option<TerminalWidget> {
        self.imp().pane.borrow().as_ref().map(|p| p.terminal().clone())
    }

    pub fn refresh_title(&self) {
        self.imp().pane.borrow().iter().for_each(PaneView::refresh_title);
    }

    /// Mirrors the window's pinned pane: `pinned` is the pane, its divider and the divider's
    /// axis; `active` and `title_bar` are for its view (focused, showing its title bar).
    /// A pane newly pinned brings its view along (`take` finds it in its tab) or gets
    /// a new one. Returns the view of the pane that was pinned before, detached, for the
    /// tab that shows it now.
    pub fn sync(
        &self,
        pinned: Option<(PaneId, SplitId, Axis)>,
        active: bool,
        title_bar: bool,
        take: impl FnOnce(PaneId) -> Option<PaneView>,
    ) -> Option<PaneView> {
        let imp = self.imp();
        if imp.divider.borrow().as_ref().map(|(d, _)| d.split()) != pinned.map(|p| p.1) {
            if let Some((old, _)) = imp.divider.take() {
                old.detach();
            }
            let divider = pinned.map(|(_, split, axis)| {
                (Divider::new(self, split, axis, |dock: &Self| dock.imp().rects.get().map(|r| r.divider)), axis)
            });
            imp.divider.replace(divider);
        }
        let before = if self.pane() == pinned.map(|p| p.0) {
            None
        } else {
            let view = pinned.map(|(pane, ..)| {
                let view = take(pane).unwrap_or_else(|| PaneView::new(pane));
                view.attach(self);
                view
            });
            let old = imp.pane.replace(view);
            old.inspect(PaneView::detach)
        };
        if let Some(view) = imp.pane.borrow().as_ref() {
            view.set_active(active);
            view.sync(title_bar);
        }
        self.queue_resize();
        before
    }
}
