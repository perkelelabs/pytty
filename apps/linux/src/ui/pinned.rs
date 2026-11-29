//! The window's outer split. A single group of pane views sits beside the native tab
//! control, so selecting or reordering tabs keeps their pinned terminals in place.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use kukka_core::{Axis, PinnedRects, Rect, SplitId, WindowId};

use super::app::with_ws;
use super::split::{Divider, GAP, allocation};
use super::tab::TabContent;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PinnedSplit {
        pub child: RefCell<Option<gtk::Widget>>,
        pub group: OnceCell<TabContent>,
        pub window: Cell<Option<WindowId>>,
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
            let (mut min, mut nat, ..) = self
                .child
                .borrow()
                .as_ref()
                .map_or((0, 0, -1, -1), |c| c.measure(orientation, for_size));
            if let (Some(pane), Some((_, axis))) =
                (self.group.get(), self.divider.borrow().as_ref())
            {
                let (pane_min, ..) = pane.measure(orientation, for_size);
                let along = matches!(
                    (axis, orientation),
                    (Axis::Horizontal, gtk::Orientation::Horizontal)
                        | (Axis::Vertical, gtk::Orientation::Vertical)
                );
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
            let rects = self
                .window
                .get()
                .and_then(|window| with_ws(|ws| ws.pinned_rects(window, area, GAP)));
            if let Some(child) = self.child.borrow().as_ref() {
                child.size_allocate(&allocation(rects.map_or(area, |r| r.tabs), 0.0), -1);
            }
            if let (Some(group), Some(rects)) = (self.group.get(), rects) {
                group.size_allocate(&allocation(rects.group, 0.0), -1);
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

    pub fn group(&self) -> Option<&TabContent> {
        self.imp().group.get()
    }

    /// The shared group is a sibling of the native tab control and stays in place on tab switches.
    pub fn sync(&self, window: WindowId, pinned: Option<(SplitId, Axis)>) -> &TabContent {
        let imp = self.imp();
        imp.window.set(Some(window));
        let group = imp.group.get_or_init(|| {
            let group = TabContent::for_pinned(window);
            group.set_parent(self);
            group
        });
        group.set_visible(pinned.is_some());
        if imp.divider.borrow().as_ref().map(|(d, _)| d.split()) != pinned.map(|p| p.0) {
            if let Some((old, _)) = imp.divider.take() {
                old.detach();
            }
            let divider = pinned.map(|(split, axis)| {
                (
                    Divider::new(self, split, axis, |dock: &Self| {
                        dock.imp().rects.get().map(|r| r.divider)
                    }),
                    axis,
                )
            });
            imp.divider.replace(divider);
        }
        self.queue_resize();
        group
    }
}
