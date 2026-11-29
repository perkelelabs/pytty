//! `FindPanel`: the find field and its controls in one row, in a small panel that
//! `TabContent` shows over the top right corner of the searched pane (ADR 0003). The panel
//! is `WIDTH` wide where the pane permits. The first control (the text field) takes the
//! width that the others leave; in a pane too narrow for all of them with a field of
//! `FIELD`, controls go in the given order until the rest fits.

use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

/// Natural width of the controls (logical pixels): the panel's fixed width less its padding.
const WIDTH: i32 = 420;
/// The field keeps this width (or the panel's, when less) before the other controls go.
const FIELD: i32 = 100;
/// Gap between two controls.
const SPACING: i32 = 6;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FindPanel {
        /// The controls that go first when the panel is narrow, the first first.
        pub drop_order: RefCell<Vec<gtk::Widget>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FindPanel {
        const NAME: &'static str = "KukkaFindPanel";
        type Type = super::FindPanel;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("findpanel");
            klass.set_accessible_role(gtk::AccessibleRole::Search);
        }
    }

    impl ObjectImpl for FindPanel {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.add_css_class("kukka-find-panel");
            // Clips a field that does not fit even alone, and the rounded corners.
            obj.set_overflow(gtk::Overflow::Hidden);
        }

        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for FindPanel {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let controls = self.obj().controls();
            if orientation == gtk::Orientation::Vertical {
                return controls.iter().fold((0, 0, -1, -1), |(min, nat, ..), c| {
                    let (m, n, ..) = c.measure(orientation, -1);
                    (min.max(m), nat.max(n), -1, -1)
                });
            }
            let all: i32 = controls
                .iter()
                .map(|c| c.measure(orientation, -1).0)
                .sum::<i32>()
                + SPACING * (controls.len() as i32 - 1).max(0);
            // As narrow as the field alone; the fixed width, or all controls at their least.
            let field = controls.first().map_or(0, |c| c.measure(orientation, -1).0);
            (field, WIDTH.max(all), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let controls = self.obj().controls();
            let mut sizes: Vec<(i32, i32)> = controls
                .iter()
                .map(|c| {
                    let (min, nat, ..) = c.measure(gtk::Orientation::Horizontal, -1);
                    (min, nat)
                })
                .collect();
            if let Some(field) = sizes.first_mut() {
                field.0 = FIELD.min(width).max(field.0);
            }
            let mut shown = vec![true; controls.len()];
            let needed = |shown: &[bool]| {
                let count = shown.iter().filter(|s| **s).count() as i32;
                let mins: i32 = sizes
                    .iter()
                    .zip(shown)
                    .filter(|(_, s)| **s)
                    .map(|(z, _)| z.0)
                    .sum();
                mins + SPACING * (count - 1).max(0)
            };
            for dropped in self.drop_order.borrow().iter() {
                if needed(&shown) <= width {
                    break;
                }
                if let Some(i) = controls.iter().position(|c| c == dropped) {
                    shown[i] = false;
                }
            }
            let widths = super::widths(&sizes, &shown, width);
            let mut x = 0;
            for ((control, show), w) in controls.iter().zip(&shown).zip(widths) {
                control.set_child_visible(*show);
                if *show {
                    control.size_allocate(&gtk::Allocation::new(x, 0, w, height), -1);
                    x += w + SPACING;
                }
            }
        }
    }
}

/// Widths of the shown controls within `width`: each its natural width, the first one what
/// the others leave. Where that is less than the first one's least width, the others give
/// up their natural width down to their least, in order.
fn widths(sizes: &[(i32, i32)], shown: &[bool], width: i32) -> Vec<i32> {
    let count = shown.iter().filter(|s| **s).count() as i32;
    let mut widths: Vec<i32> = sizes
        .iter()
        .zip(shown)
        .map(|(size, s)| if *s { size.1 } else { 0 })
        .collect();
    let Some(first) = sizes.first() else {
        return widths;
    };
    let others: i32 = widths.iter().skip(1).sum();
    widths[0] = width - SPACING * (count - 1).max(0) - others;
    let mut lacking = first.0 - widths[0];
    widths[0] = widths[0].max(first.0);
    for (w, size) in widths.iter_mut().zip(sizes).skip(1) {
        if lacking <= 0 {
            break;
        }
        let give = (*w - size.0).clamp(0, lacking);
        *w -= give;
        lacking -= give;
    }
    widths
}

glib::wrapper! {
    pub struct FindPanel(ObjectSubclass<imp::FindPanel>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FindPanel {
    /// A panel with `controls` from left to right; in a narrow pane the controls of
    /// `drop_order` go, the first first.
    pub fn new(controls: &[&gtk::Widget], drop_order: &[&gtk::Widget]) -> Self {
        let panel: Self = glib::Object::new();
        for control in controls {
            control.set_valign(gtk::Align::Center);
            control.set_parent(&panel);
        }
        panel
            .imp()
            .drop_order
            .replace(drop_order.iter().map(|c| (*c).clone()).collect());
        panel
    }

    fn controls(&self) -> Vec<gtk::Widget> {
        std::iter::successors(self.first_child(), gtk::Widget::next_sibling).collect()
    }

    /// Translucent while the selected match is under the panel (ADR 0003).
    pub fn set_see_through(&self, see_through: bool) {
        if see_through {
            self.add_css_class("see-through");
        } else {
            self.remove_css_class("see-through");
        }
    }

    pub fn is_see_through(&self) -> bool {
        self.has_css_class("see-through")
    }
}

#[cfg(test)]
mod tests {
    use super::widths;

    #[test]
    fn the_field_takes_what_the_others_leave() {
        let sizes = [(50, 150), (10, 70), (34, 34), (34, 34)];
        let all = [true; 4];
        // Room for all at their natural widths: the field gets the rest.
        assert_eq!(widths(&sizes, &all, 400), vec![244, 70, 34, 34]);
        // Less room: the field shrinks to its least, then the label.
        assert_eq!(widths(&sizes, &all, 200), vec![50, 64, 34, 34]);
        // Dropped controls get nothing.
        let some = [true, false, true, true];
        assert_eq!(widths(&sizes, &some, 200), vec![120, 0, 34, 34]);
    }
}
