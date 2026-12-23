//! `SidebarLists`: the lists of the sidebar. The spaces above and the agents below, each with
//! its heading and its own scrolled window, and between them a divider: a line, and over it a
//! grip that moves it. Above the spaces is the machines list, when it shows: it has the height
//! of its rows, and the divider divides the room below it.
//!
//! The core keeps the place of the divider for each window (`Workspace::sidebar_split`): the
//! share of the spaces list in parts of 1000. With no share, the divider is below the last
//! row of the spaces list, with a gap of [`GAP_ROWS`] rows between them. Each list keeps its
//! heading and two rows: the divider does not go nearer to a heading.
//!
//! The widget allocates its children itself, as `SidebarSplit` does. A `GtkPaned` takes the
//! keyboard focus and binds F6 and F8 on the ancestors of the terminals. A vertical `GtkBox`
//! for a heading and its list does not do either: it never gives the scrolled window less
//! than its minimum height, the minimum height of the scrollbar, which is more than two rows.

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{glib, graphene, gsk};

/// The grab area of the grip below the line, in logical pixels: the top margin of the
/// heading of the agents list. Nothing of the grip is above the line, so that it covers no
/// space row and not the end of the scrollbar of the spaces list.
const GRIP: i32 = 6;
/// The height of the line between the lists.
const SEPARATOR: i32 = 1;
/// The number of rows that each list keeps in view.
const LEAST_ROWS: i32 = 2;
/// The empty room between the last space row and the divider with no share, in space rows.
const GAP_ROWS: i32 = 5;

/// The heights of one list with its heading, in logical pixels.
#[derive(Clone, Copy, Debug)]
struct Extent {
    /// The first row; 0 with no rows.
    row: i32,
    /// The heading.
    heading: i32,
    /// The heading and the first [`LEAST_ROWS`] rows.
    least: i32,
    /// The heading and all rows.
    natural: i32,
}

/// The height of the upper list (with its heading) with no share, when the lists have the
/// room: all its rows and the gap.
fn default_top(top: Extent) -> i32 {
    top.natural + GAP_ROWS * top.row
}

/// The height of the upper list (with its heading) in lists `height` high: the `share` of the
/// core, or with no share [`default_top`].
fn divide(height: i32, share: Option<u32>, top: Extent, bottom: Extent) -> i32 {
    let room = height - SEPARATOR;
    if room < top.least + bottom.least {
        // Too short for two rows in each list: the spaces list keeps its rows as far as the
        // agents list keeps its heading.
        return top.least.min(room - bottom.heading).max(0);
    }
    let wanted = share.map_or(default_top(top), |share| (room * share as i32 + 500) / 1000);
    keep_least(height, wanted, top, bottom)
}

/// `wanted` as the height of the upper list, but each list keeps its least height.
fn keep_least(height: i32, wanted: i32, top: Extent, bottom: Extent) -> i32 {
    wanted.min(height - SEPARATOR - bottom.least).max(top.least)
}

/// The share in parts of 1000 that gives the upper list the height `top`.
fn share_of(height: i32, top: i32) -> u32 {
    let room = (height - SEPARATOR).max(1);
    ((top * 1000 + room / 2) / room).max(0) as u32
}

/// One list of the sidebar: its heading, and below it the list in a scrolled window.
pub struct Section {
    heading: gtk::Widget,
    list: gtk::ListBox,
    scrolled: gtk::ScrolledWindow,
}

impl Section {
    pub fn new(heading: &impl IsA<gtk::Widget>, list: &gtk::ListBox) -> Self {
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(list)
            .build();
        Self {
            heading: heading.clone().upcast(),
            list: list.clone(),
            scrolled,
        }
    }

    fn heading_height(&self) -> i32 {
        self.heading.measure(gtk::Orientation::Vertical, -1).1
    }

    fn extent(&self, width: i32) -> Extent {
        let for_width = if width > 0 { width } else { -1 };
        let height = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Vertical, for_width).1;
        let heading = self.heading_height();
        let list = height(self.list.upcast_ref());
        // With no rows the list shows its placeholder.
        let first: Vec<i32> = (0..LEAST_ROWS)
            .map_while(|i| self.list.row_at_index(i))
            .map(|row| height(row.upcast_ref()))
            .collect();
        let least = if first.is_empty() {
            list
        } else {
            first.iter().sum()
        };
        Extent {
            row: first.first().copied().unwrap_or(0),
            heading,
            least: heading + least,
            natural: heading + list,
        }
    }

    /// The heading and the list in the height `height` at `y`: the list gets the height
    /// below the heading, also when it is less than the minimum height of its scrolled
    /// window.
    fn allocate(&self, width: i32, y: i32, height: i32) {
        let height = height.max(0);
        let heading = self.heading_height().min(height);
        self.heading.allocate(width, heading, -1, Some(at(y)));
        self.scrolled
            .allocate(width, height - heading, -1, Some(at(y + heading)));
    }

    /// The minimum and the natural width.
    fn width(&self) -> (i32, i32) {
        let measure = |widget: &gtk::Widget| {
            let (min, nat, ..) = widget.measure(gtk::Orientation::Horizontal, -1);
            (min, nat)
        };
        let (heading, list) = (measure(&self.heading), measure(self.scrolled.upcast_ref()));
        (heading.0.max(list.0), heading.1.max(list.1))
    }

    fn set_parent(&self, parent: &impl IsA<gtk::Widget>) {
        self.heading.set_parent(parent);
        self.scrolled.set_parent(parent);
    }

    /// The rows that show complete in the scrolled window, and all rows.
    fn rows_in_view(&self) -> (usize, usize) {
        let mut rows = 0;
        let mut in_view = 0;
        while let Some(row) = self.list.row_at_index(rows) {
            rows += 1;
            in_view += usize::from(self.shows(&row));
        }
        (in_view, rows as usize)
    }

    /// Whether `row` of the list shows complete in the scrolled window.
    fn shows(&self, row: &gtk::ListBoxRow) -> bool {
        row.compute_bounds(&self.scrolled)
            .is_some_and(|b| b.y() >= 0.0 && b.y() + b.height() <= self.scrolled.height() as f32)
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SidebarLists {
        /// The machines list with its heading and a line below it: hidden with one machine.
        pub machines: OnceCell<gtk::Widget>,
        pub top: OnceCell<Section>,
        pub bottom: OnceCell<Section>,
        pub separator: OnceCell<gtk::Separator>,
        pub grip: OnceCell<gtk::Widget>,
        /// The share of the spaces list that the core gives, none for [`default_top`].
        pub share: Cell<Option<u32>>,
        /// The place of the divider at the last allocation.
        pub divider: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SidebarLists {
        const NAME: &'static str = "PyTTYSidebarLists";
        type Type = super::SidebarLists;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for SidebarLists {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for SidebarLists {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (top, bottom) = (self.top(), self.bottom());
            let separator = self.separator().measure(orientation, -1);
            if orientation == gtk::Orientation::Horizontal {
                let (top_min, top_nat) = top.width();
                let (bottom_min, bottom_nat) = bottom.width();
                let machines = self.machines();
                let (machines_min, machines_nat) = if machines.is_visible() {
                    let (min, nat, ..) = machines.measure(orientation, -1);
                    (min, nat)
                } else {
                    (0, 0)
                };
                return (
                    top_min.max(bottom_min).max(separator.0).max(machines_min),
                    top_nat.max(bottom_nat).max(machines_nat),
                    -1,
                    -1,
                );
            }
            let machines = self.machines_height(for_size);
            // The rows of the lists do not make the window taller: they limit only where
            // the divider can go.
            let (top, bottom) = (top.extent(for_size), bottom.extent(for_size));
            (
                machines + top.heading + SEPARATOR + bottom.heading,
                machines + default_top(top) + SEPARATOR + bottom.natural,
                -1,
                -1,
            )
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let (top, bottom) = (self.top(), self.bottom());
            let machines = self.machines_height(width).min(height);
            if self.machines().is_visible() {
                self.machines().allocate(width, machines, -1, None);
            }
            let y = machines
                + divide(
                    height - machines,
                    self.share.get(),
                    top.extent(width),
                    bottom.extent(width),
                );
            self.divider.set(y);
            top.allocate(width, machines, y - machines);
            self.separator().allocate(width, SEPARATOR, -1, Some(at(y)));
            let below = y + SEPARATOR;
            bottom.allocate(width, below, height - below);
            let grip = self.grip.get().expect("built");
            grip.allocate(width, SEPARATOR + GRIP, -1, Some(at(y)));
        }
    }

    impl SidebarLists {
        pub fn top(&self) -> &Section {
            self.top.get().expect("built")
        }

        pub fn bottom(&self) -> &Section {
            self.bottom.get().expect("built")
        }

        pub fn machines(&self) -> &gtk::Widget {
            self.machines.get().expect("built")
        }

        /// The height of the machines list; 0 while it is hidden.
        pub fn machines_height(&self, width: i32) -> i32 {
            let machines = self.machines();
            if !machines.is_visible() {
                return 0;
            }
            let for_width = if width > 0 { width } else { -1 };
            machines.measure(gtk::Orientation::Vertical, for_width).1
        }

        fn separator(&self) -> &gtk::Separator {
            self.separator.get().expect("built")
        }
    }
}

fn at(y: i32) -> gsk::Transform {
    gsk::Transform::new().translate(&graphene::Point::new(0.0, y as f32))
}

glib::wrapper! {
    pub struct SidebarLists(ObjectSubclass<imp::SidebarLists>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SidebarLists {
    /// `machines` first, `top` below it, then `bottom`, and `grip` over the line between the
    /// last two (on top, so that it gets the pointer first).
    pub fn new(machines: &gtk::Widget, top: Section, bottom: Section, grip: &gtk::Widget) -> Self {
        let lists: Self = glib::Object::new();
        let imp = lists.imp();
        let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
        machines.set_parent(&lists);
        top.set_parent(&lists);
        separator.set_parent(&lists);
        bottom.set_parent(&lists);
        grip.set_parent(&lists);
        let _ = imp.machines.set(machines.clone());
        let _ = imp.top.set(top);
        let _ = imp.bottom.set(bottom);
        let _ = imp.separator.set(separator);
        let _ = imp.grip.set(grip.clone());
        lists
    }

    /// Puts the divider at the share of the core, or for none below the last row of the
    /// spaces list and the gap.
    pub fn set_share(&self, share: Option<u32>) {
        if self.imp().share.replace(share) != share {
            self.queue_resize();
        }
    }

    /// The place of the divider, from the top of the sidebar.
    pub fn divider(&self) -> i32 {
        self.imp().divider.get()
    }

    /// The share for a divider at `y`, where the lists can show it: each list keeps its
    /// heading and two rows.
    pub fn share_at(&self, y: i32) -> u32 {
        let imp = self.imp();
        let width = self.width();
        let machines = imp.machines_height(width);
        let height = self.height() - machines;
        let y = keep_least(
            height,
            y - machines,
            imp.top().extent(width),
            imp.bottom().extent(width),
        );
        share_of(height, y)
    }

    /// The row of the spaces list at the point `x`, `y` of the lists: none where the
    /// scrolled window of the spaces list does not show the list (over the other list, or
    /// over a row that is scrolled out).
    pub fn spaces_row_at(&self, x: f64, y: f64) -> Option<gtk::ListBoxRow> {
        self.section_row_at(self.imp().top(), x, y)
    }

    /// The row of the agents list at the point `x`, `y` of the lists: none where the
    /// scrolled window of the agents list does not show the list.
    pub fn agents_row_at(&self, x: f64, y: f64) -> Option<gtk::ListBoxRow> {
        self.section_row_at(self.imp().bottom(), x, y)
    }

    fn section_row_at(&self, section: &Section, x: f64, y: f64) -> Option<gtk::ListBoxRow> {
        let point = graphene::Point::new(x as f32, y as f32);
        let in_view = self.compute_point(&section.scrolled, &point)?;
        if !section
            .scrolled
            .contains(f64::from(in_view.x()), f64::from(in_view.y()))
        {
            return None;
        }
        let at = self.compute_point(&section.list, &point)?;
        section.list.row_at_y(at.y() as i32)
    }

    /// Scrolls the list of `row` so that `row` shows.
    pub fn scroll_to(&self, row: &gtk::ListBoxRow) {
        let imp = self.imp();
        let Some(section) = [imp.top(), imp.bottom()]
            .into_iter()
            .find(|s| row.parent().as_ref() == Some(s.list.upcast_ref()))
        else {
            return;
        };
        let Some(bounds) = row.compute_bounds(&section.list) else {
            return;
        };
        let adjustment = section.scrolled.vadjustment();
        let top = f64::from(bounds.y());
        let bottom = top + f64::from(bounds.height());
        if top < adjustment.value() {
            adjustment.set_value(top);
        } else if bottom > adjustment.value() + adjustment.page_size() {
            adjustment.set_value(bottom - adjustment.page_size());
        }
    }

    /// Whether `row` of one of the lists shows complete in its scrolled window (debug
    /// scripts).
    pub fn debug_shows(&self, row: &gtk::ListBoxRow) -> bool {
        let imp = self.imp();
        [imp.top(), imp.bottom()]
            .into_iter()
            .find(|s| row.parent().as_ref() == Some(s.list.upcast_ref()))
            .is_some_and(|s| s.shows(row))
    }

    /// `spaces <in view>/<rows> agents <in view>/<rows> divider=<y>` (debug scripts): the
    /// rows that show complete in each list, and the place of the divider.
    pub fn debug_state(&self) -> String {
        let imp = self.imp();
        let (spaces, all_spaces) = imp.top().rows_in_view();
        let (agents, all_agents) = imp.bottom().rows_in_view();
        format!(
            "spaces {spaces}/{all_spaces} agents {agents}/{all_agents} divider={}",
            self.divider()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACES: Extent = Extent {
        row: 20,
        heading: 20,
        least: 60,
        natural: 80,
    };
    const AGENTS: Extent = Extent {
        row: 32,
        heading: 25,
        least: 90,
        natural: 200,
    };

    #[test]
    fn with_no_share_the_divider_is_five_rows_below_the_last_space_row() {
        assert_eq!(divide(501, None, SPACES, AGENTS), 80 + 5 * 20);
        // The gap follows the height of a row.
        let large = Extent { row: 30, ..SPACES };
        assert_eq!(divide(501, None, large, AGENTS), 80 + 5 * 30);
        // A short window: the gap gives way to the two rows of the agents list.
        assert_eq!(divide(251, None, SPACES, AGENTS), 250 - 90);
        // Many spaces: the agents list keeps its heading and two rows.
        let many = Extent {
            natural: 900,
            ..SPACES
        };
        assert_eq!(divide(501, None, many, AGENTS), 500 - 90);
    }

    #[test]
    fn the_share_divides_the_height_and_each_list_keeps_two_rows() {
        assert_eq!(divide(501, Some(500), SPACES, AGENTS), 250);
        assert_eq!(divide(1001, Some(333), SPACES, AGENTS), 333);
        // The limits of the core can be nearer to a heading than two rows.
        assert_eq!(divide(501, Some(100), SPACES, AGENTS), 60);
        assert_eq!(divide(501, Some(900), SPACES, AGENTS), 410);
        assert_eq!(divide(1001, Some(100), SPACES, AGENTS), 100);
        assert_eq!(divide(1001, Some(900), SPACES, AGENTS), 900);
        // The least height of the window holds the two lists with their two rows.
        assert_eq!(divide(151, Some(500), SPACES, AGENTS), 60);
    }

    #[test]
    fn a_short_window_keeps_the_heading_of_the_agents_list_before_the_space_rows() {
        // Room for the two rows of the spaces list and the heading of the agents list.
        assert_eq!(divide(101, Some(500), SPACES, AGENTS), 60);
        assert_eq!(divide(101, None, SPACES, AGENTS), 60);
        // Less room: the spaces list gets what the heading of the agents list leaves.
        assert_eq!(divide(71, Some(900), SPACES, AGENTS), 45);
        assert_eq!(divide(46, None, SPACES, AGENTS), 20);
        // No room at all: no negative height.
        assert_eq!(divide(20, None, SPACES, AGENTS), 0);
        assert_eq!(divide(0, Some(100), SPACES, AGENTS), 0);
    }

    #[test]
    fn a_drag_gives_the_share_of_the_place_where_the_divider_can_show() {
        assert_eq!(share_of(501, 250), 500);
        assert_eq!(share_of(1001, 333), 333);
        for y in [60, 61, 123, 250, 409, 410] {
            let y = keep_least(501, y, SPACES, AGENTS);
            assert_eq!(divide(501, Some(share_of(501, y)), SPACES, AGENTS), y);
        }
        assert_eq!(keep_least(501, 10, SPACES, AGENTS), 60);
        assert_eq!(keep_least(501, 480, SPACES, AGENTS), 410);
        assert_eq!(share_of(501, 0), 0);
    }
}
