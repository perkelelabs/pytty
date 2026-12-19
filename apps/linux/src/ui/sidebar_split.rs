//! `SidebarSplit`: the sidebar of a window at the left, the panes next to it, and over the
//! line between them the grip that changes the width of the sidebar.
//!
//! The sidebar shows the width of the core (`Workspace::sidebar_width`), but never so wide
//! that the panes get less than [`PANES_MIN_WIDTH`]: in a narrow window it shows narrower,
//! and the core keeps its width for a wider window. So the width of the sidebar does not
//! make the window wider, also when the sidebar shows in navigation mode or after a restore.

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{glib, graphene, gsk};
use pytty_core::SIDEBAR_WIDTH;

/// The grab area of the grip on each side of the line at the edge of the sidebar, in
/// logical pixels (as the grip of a split divider).
const GRIP: i32 = 3;
/// The panes keep at least this width next to the sidebar, in logical pixels.
pub const PANES_MIN_WIDTH: i32 = 240;
/// The width of the line at the edge of the sidebar (as `GAP` of `split.rs`).
const SEPARATOR: i32 = 1;

/// The width of the sidebar (its lists and the separator) in a split `width` wide, for
/// lists `wanted` wide: at most the width that leaves the panes [`PANES_MIN_WIDTH`], and at
/// least `least`, the minimum width of the sidebar (the lists need at least
/// `SIDEBAR_WIDTH_MIN`, and more with large text).
fn fit(wanted: i32, width: i32, least: i32) -> i32 {
    (wanted + SEPARATOR).min(width - PANES_MIN_WIDTH).max(least)
}

mod imp {
    use super::*;

    pub struct SidebarSplit {
        pub sidebar: OnceCell<gtk::Widget>,
        pub content: OnceCell<gtk::Widget>,
        pub grip: OnceCell<gtk::Widget>,
        /// The width of the lists of the sidebar that the core gives.
        pub wanted: Cell<i32>,
    }

    impl Default for SidebarSplit {
        fn default() -> Self {
            Self {
                sidebar: OnceCell::new(),
                content: OnceCell::new(),
                grip: OnceCell::new(),
                wanted: Cell::new(SIDEBAR_WIDTH as i32),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SidebarSplit {
        const NAME: &'static str = "PyTTYSidebarSplit";
        type Type = super::SidebarSplit;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for SidebarSplit {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for SidebarSplit {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (sidebar, content) = (self.sidebar(), self.content());
            let (content_min, content_nat, ..) = content.measure(orientation, -1);
            if !sidebar.is_visible() {
                return (content_min, content_nat, -1, -1);
            }
            let (sidebar_min, sidebar_nat, ..) = sidebar.measure(orientation, -1);
            if orientation == gtk::Orientation::Vertical {
                return (
                    sidebar_min.max(content_min),
                    sidebar_nat.max(content_nat),
                    -1,
                    -1,
                );
            }
            let wanted = self.wanted.get() + SEPARATOR;
            (sidebar_min + content_min, wanted + content_nat, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let (sidebar, content) = (self.sidebar(), self.content());
            let mut x = 0;
            if sidebar.is_visible() {
                x = fit(self.wanted.get(), width, self.sidebar_min());
                sidebar.allocate(x, height, -1, None);
            }
            content.allocate(width - x, height, -1, Some(at(x)));
            let grip = self.grip.get().expect("built");
            if grip.is_visible() {
                // Over the separator, the last pixel of the sidebar.
                grip.allocate(1 + 2 * GRIP, height, -1, Some(at(x - 1 - GRIP)));
            }
        }
    }

    impl SidebarSplit {
        fn sidebar(&self) -> &gtk::Widget {
            self.sidebar.get().expect("built")
        }

        fn content(&self) -> &gtk::Widget {
            self.content.get().expect("built")
        }

        /// The minimum width of the sidebar: its lists and the separator.
        pub fn sidebar_min(&self) -> i32 {
            let (min, ..) = self.sidebar().measure(gtk::Orientation::Horizontal, -1);
            min
        }
    }

    fn at(x: i32) -> gsk::Transform {
        gsk::Transform::new().translate(&graphene::Point::new(x as f32, 0.0))
    }
}

glib::wrapper! {
    pub struct SidebarSplit(ObjectSubclass<imp::SidebarSplit>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SidebarSplit {
    /// `sidebar` at the left, `content` in the rest of the width, `grip` over the edge
    /// between them (on top, so that it gets the pointer first).
    pub fn new(sidebar: &gtk::Widget, content: &gtk::Widget, grip: &gtk::Widget) -> Self {
        let split: Self = glib::Object::new();
        let imp = split.imp();
        for (cell, child) in [
            (&imp.sidebar, sidebar),
            (&imp.content, content),
            (&imp.grip, grip),
        ] {
            child.set_parent(&split);
            cell.set(child.clone()).expect("once");
        }
        split
    }

    /// Show the lists of the sidebar `width` logical pixels wide, when the window has room.
    pub fn set_list_width(&self, width: i32) {
        if self.imp().wanted.replace(width) != width {
            self.queue_resize();
        }
    }

    /// The width that the lists of the sidebar get for the width `wanted`, in the width that
    /// this split has now.
    pub fn fit(&self, wanted: i32) -> i32 {
        fit(wanted, self.width(), self.imp().sidebar_min()) - SEPARATOR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sidebar_leaves_the_panes_their_least_width() {
        // A wide window: the width of the core and the separator.
        assert_eq!(fit(480, 912, 141), 481);
        assert_eq!(fit(200, 912, 141), 201);
        // A narrow window: the panes keep 240 px.
        assert_eq!(fit(480, 590, 141), 350);
        assert_eq!(fit(480, 590, 141) + PANES_MIN_WIDTH, 590);
        // A very narrow window: the sidebar keeps its minimum width.
        assert_eq!(fit(480, 300, 141), 141);
    }

    #[test]
    fn with_large_text_the_sidebar_is_as_wide_as_its_lists_need() {
        // With a terminal font of 28 pt the lists need 208 px (preset `sidebar-width`): the
        // sidebar is 209 px wide for a smaller width of the core, and the width of the core
        // when it is larger.
        assert_eq!(fit(140, 912, 209), 209);
        assert_eq!(fit(200, 912, 209), 209);
        assert_eq!(fit(218, 912, 209), 219);
        assert_eq!(fit(280, 912, 209), 281);
    }
}
