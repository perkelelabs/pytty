//! GPU-composited overlay that slides the current tab and its neighbor 1:1 with the fingers
//! during a horizontal touchpad or touchscreen swipe. Hidden when idle (zero CPU/GPU cost).

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use pytty_core::PaneId;

use super::tab_swipe::Direction;

/// One rendered pane inside a tab preview snapshot.
pub struct PaneVisual {
    pub pane: PaneId,
    pub rect: graphene::Rect,
    pub texture: gdk::Texture,
    pub dim: Option<gdk::RGBA>,
}

/// Complete visual snapshot of one tab (background + all its panes).
pub struct TabVisual {
    pub background: gdk::RGBA,
    pub panes: Vec<PaneVisual>,
    /// True when textures were rendered on demand for an unmapped neighbor tab.
    pub rendered_on_demand: bool,
}

impl TabVisual {
    fn draw(&self, snapshot: &gtk::Snapshot, width: f32, height: f32) {
        let full = graphene::Rect::new(0.0, 0.0, width, height);
        snapshot.append_color(&self.background, &full);
        for pane in &self.panes {
            snapshot.append_texture(&pane.texture, &pane.rect);
            if let Some(dim) = pane.dim {
                snapshot.append_color(&dim, &pane.rect);
            }
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SwipeOverlay {
        pub offset_px: Cell<f64>,
        pub current: RefCell<Option<TabVisual>>,
        pub prev: RefCell<Option<TabVisual>>,
        pub next: RefCell<Option<TabVisual>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SwipeOverlay {
        const NAME: &'static str = "PyTTYSwipeOverlay";
        type Type = super::SwipeOverlay;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for SwipeOverlay {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_can_target(false);
            obj.set_focusable(false);
            obj.set_visible(false);
            obj.set_overflow(gtk::Overflow::Hidden);
        }
    }

    impl WidgetImpl for SwipeOverlay {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let w = obj.width() as f32;
            let h = obj.height() as f32;
            if w <= 1.0 || h <= 1.0 {
                return;
            }
            let offset = self.offset_px.get() as f32;
            let bounds = graphene::Rect::new(0.0, 0.0, w, h);
            snapshot.push_clip(&bounds);

            // Base backdrop behind rubber-band edges.
            if let Some(cur) = self.current.borrow().as_ref() {
                snapshot.append_color(&cur.background, &bounds);
            }

            // Current tab translated by `offset`.
            if let Some(cur) = self.current.borrow().as_ref() {
                snapshot.save();
                snapshot.translate(&graphene::Point::new(offset, 0.0));
                cur.draw(snapshot, w, h);
                snapshot.restore();
            }

            // Neighbor tab entering from the right (Next) or left (Previous).
            if offset < 0.0 {
                if let Some(next) = self.next.borrow().as_ref() {
                    let seam_x = offset + w;
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(seam_x, 0.0));
                    next.draw(snapshot, w, h);
                    snapshot.restore();
                    draw_seam_shadow(snapshot, seam_x, h, true);
                }
            } else if offset > 0.0
                && let Some(prev) = self.prev.borrow().as_ref()
            {
                let seam_x = offset;
                snapshot.save();
                snapshot.translate(&graphene::Point::new(offset - w, 0.0));
                prev.draw(snapshot, w, h);
                snapshot.restore();
                draw_seam_shadow(snapshot, seam_x, h, false);
            }

            snapshot.pop();
        }
    }
}

fn draw_seam_shadow(snapshot: &gtk::Snapshot, seam_x: f32, height: f32, on_left_of_seam: bool) {
    const SHADOW_W: f32 = 18.0;
    let (rect, start, end) = if on_left_of_seam {
        (
            graphene::Rect::new(seam_x - SHADOW_W, 0.0, SHADOW_W, height),
            graphene::Point::new(seam_x - SHADOW_W, 0.0),
            graphene::Point::new(seam_x, 0.0),
        )
    } else {
        (
            graphene::Rect::new(seam_x, 0.0, SHADOW_W, height),
            graphene::Point::new(seam_x + SHADOW_W, 0.0),
            graphene::Point::new(seam_x, 0.0),
        )
    };
    let stops = [
        gsk::ColorStop::new(0.0, gdk::RGBA::new(0.0, 0.0, 0.0, 0.0)),
        gsk::ColorStop::new(1.0, gdk::RGBA::new(0.0, 0.0, 0.0, 0.28)),
    ];
    snapshot.append_linear_gradient(&rect, &start, &end, &stops);
    // Crisp 1 px hairline divider right on the seam.
    snapshot.append_color(
        &gdk::RGBA::new(1.0, 1.0, 1.0, 0.08),
        &graphene::Rect::new(seam_x - 0.5, 0.0, 1.0, height),
    );
}

glib::wrapper! {
    pub struct SwipeOverlay(ObjectSubclass<imp::SwipeOverlay>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SwipeOverlay {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn has_current(&self) -> bool {
        self.imp().current.borrow().is_some()
    }

    pub fn has_neighbor(&self, dir: Direction) -> bool {
        match dir {
            Direction::Next => self.imp().next.borrow().is_some(),
            Direction::Previous => self.imp().prev.borrow().is_some(),
        }
    }

    pub fn set_current(&self, visual: TabVisual) {
        self.imp().current.replace(Some(visual));
    }

    pub fn set_neighbor(&self, dir: Direction, visual: TabVisual) {
        match dir {
            Direction::Next => {
                self.imp().next.replace(Some(visual));
            }
            Direction::Previous => {
                self.imp().prev.replace(Some(visual));
            }
        }
    }

    pub fn set_offset(&self, offset_px: f64) {
        self.imp().offset_px.set(offset_px);
        if !self.is_visible() {
            self.set_visible(true);
        }
        self.queue_draw();
    }

    /// Takes the visual for `dir` (so its rendered textures can be handed to the newly
    /// selected tab for zero-flicker handoff) and returns all other visuals for cleanup.
    pub fn finish(&self, committed: Option<Direction>) -> (Option<TabVisual>, Vec<TabVisual>) {
        let imp = self.imp();
        let cur = imp.current.take();
        let prev = imp.prev.take();
        let next = imp.next.take();
        imp.offset_px.set(0.0);
        self.set_visible(false);
        let mut unused = Vec::new();
        if let Some(c) = cur {
            unused.push(c);
        }
        match committed {
            Some(Direction::Next) => {
                if let Some(p) = prev {
                    unused.push(p);
                }
                (next, unused)
            }
            Some(Direction::Previous) => {
                if let Some(n) = next {
                    unused.push(n);
                }
                (prev, unused)
            }
            None => {
                if let Some(p) = prev {
                    unused.push(p);
                }
                if let Some(n) = next {
                    unused.push(n);
                }
                (None, unused)
            }
        }
    }
}
