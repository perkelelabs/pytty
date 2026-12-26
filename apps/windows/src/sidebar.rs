//! Layout and hit testing of the sidebar: the machines list and, below it, the spaces of the
//! machine on screen. The coordinates are those of the content area (physical pixels, below
//! the tab strip). Platform independent, so it is unit-tested on every host; `win/window.rs`
//! fills it from the core and `win/paint.rs` draws it.

use crate::geometry::{Rect, Scale};

/// The narrowest sidebar (the core has the same limit).
const WIDTH_MIN_DIP: f32 = 140.0;
/// The panes keep at least this width next to the sidebar.
const PANES_MIN_DIP: f32 = 240.0;
/// The line between the sidebar and the panes (pixels at each scale).
const SEPARATOR: f32 = 1.0;
/// The edge can be grabbed within this distance of the line.
const EDGE_GRAB_DIP: f32 = 3.0;
/// Room at the sides of a row.
const PAD_DIP: f32 = 6.0;
/// Room above each heading.
const SECTION_GAP_DIP: f32 = 8.0;

/// What is at a point of the sidebar. The indexes are those of the rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarHit {
    /// Not on the sidebar.
    #[default]
    None,
    /// The edge that changes the width.
    Edge,
    Machine(usize),
    Space(usize),
    /// The button that makes a space.
    NewSpace,
    /// The sidebar, with nothing to click.
    Empty,
}

#[derive(Clone, Copy, Debug)]
pub struct SidebarParams {
    /// The size of the content area.
    pub size: (f32, f32),
    pub scale: Scale,
    /// The width that the core keeps for the window, in DIPs.
    pub width: u32,
    /// The font size in points.
    pub font_size: f32,
    pub machines: usize,
    pub spaces: usize,
    /// How far the lists are scrolled; the layout has the value in its limits.
    pub scroll: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidebarLayout {
    /// The sidebar without the line at its right edge.
    pub rect: Rect,
    pub separator: Rect,
    /// `None` with only this computer.
    pub machines_heading: Option<Rect>,
    pub machines: Vec<Rect>,
    pub spaces_heading: Rect,
    pub new_space: Rect,
    pub spaces: Vec<Rect>,
    pub scroll: f32,
    pub row_height: f32,
    grab: f32,
    content_height: f32,
}

/// The size of the sidebar font in pixels: as in the terminal.
pub fn font_px(points: f32, scale: Scale) -> f32 {
    (points * 96.0 / 72.0 * scale.0).max(1.0)
}

impl SidebarLayout {
    pub fn compute(p: &SidebarParams) -> Self {
        let s = p.scale;
        // The kept width stays with the core, so it comes back when the window is wide again.
        let room = p.size.0 - SEPARATOR - s.px(PANES_MIN_DIP);
        let width = s.px(p.width as f32).min(room).max(s.px(WIDTH_MIN_DIP));
        let width = width.min((p.size.0 - SEPARATOR).max(0.0)).floor();
        let rect = Rect::new(0.0, 0.0, width, p.size.1);
        let row = (font_px(p.font_size, s) * 1.4).ceil();
        let gap = s.px(SECTION_GAP_DIP);

        let machines_height = if p.machines > 0 {
            gap + row * (p.machines + 1) as f32
        } else {
            0.0
        };
        let content_height = machines_height + gap + row * (p.spaces + 1) as f32 + gap;
        let scroll = p.scroll.clamp(0.0, (content_height - p.size.1).max(0.0));

        let line = |y: f32| Rect::new(0.0, y - scroll, width, row);
        let rows = |heading: f32, count: usize| {
            (1..=count)
                .map(|i| line(heading + row * i as f32))
                .collect::<Vec<_>>()
        };
        let spaces_top = machines_height + gap;
        let spaces_heading = line(spaces_top);
        let button = row.min(width);
        Self {
            rect,
            separator: Rect::new(width, 0.0, SEPARATOR, p.size.1),
            machines_heading: (p.machines > 0).then(|| line(gap)),
            machines: rows(gap, p.machines),
            spaces_heading,
            new_space: Rect::new(
                (width - button - s.px(PAD_DIP)).max(0.0),
                spaces_heading.y,
                button,
                row,
            ),
            spaces: rows(spaces_top, p.spaces),
            scroll,
            row_height: row,
            grab: s.px(EDGE_GRAB_DIP),
            content_height,
        }
    }

    /// The width that the sidebar takes from the panes, with its line.
    pub fn width(&self) -> f32 {
        self.separator.right()
    }

    pub fn hit(&self, x: f32, y: f32) -> SidebarHit {
        let edge = &self.separator;
        if edge.is_empty() || x < 0.0 || y < 0.0 || y >= edge.bottom() {
            return SidebarHit::None;
        }
        if x >= edge.x - self.grab && x < edge.right() + self.grab {
            return SidebarHit::Edge;
        }
        if !self.rect.contains(x, y) {
            return SidebarHit::None;
        }
        if self.new_space.contains(x, y) {
            return SidebarHit::NewSpace;
        }
        let row = |rows: &[Rect]| rows.iter().position(|r| r.contains(x, y));
        if let Some(i) = row(&self.machines) {
            SidebarHit::Machine(i)
        } else if let Some(i) = row(&self.spaces) {
            SidebarHit::Space(i)
        } else {
            SidebarHit::Empty
        }
    }

    /// The place among the spaces where a space dragged to `y` lands.
    pub fn space_slot(&self, y: f32) -> Option<usize> {
        let first = self.spaces.first()?;
        let slot = ((y - first.y) / self.row_height).floor().max(0.0) as usize;
        Some(slot.min(self.spaces.len() - 1))
    }

    /// The scroll position that shows row `index` of the spaces.
    pub fn scroll_to_space(&self, index: usize) -> f32 {
        let Some(row) = self.spaces.get(index) else {
            return self.scroll;
        };
        if row.y < 0.0 {
            self.scroll + row.y
        } else if row.bottom() > self.rect.h {
            self.scroll + (row.bottom() - self.rect.h).min(row.y)
        } else {
            self.scroll
        }
    }

    /// The width in DIPs for the core when the line is dragged to `x`.
    pub fn width_at(x: f32, scale: Scale) -> u32 {
        (x / scale.0).round().max(0.0) as u32
    }

    /// The bar that shows the part on screen, when not all rows fit.
    pub fn scroll_thumb(&self, scale: Scale) -> Option<Rect> {
        let height = self.rect.h;
        if height <= 0.0 || self.content_height <= height {
            return None;
        }
        let w = scale.px(3.0);
        let h = (height * height / self.content_height)
            .max(scale.px(16.0))
            .min(height);
        let y = (height - h) * self.scroll / (self.content_height - height);
        Some(Rect::new(self.rect.right() - w, y, w, h))
    }
}

/// The columns of a row: the state symbol (two cells of the font), the text, and a word of
/// `trailing` characters at the right end.
pub fn row_columns(row: Rect, font_px: f32, scale: Scale, trailing: usize) -> (Rect, Rect, Rect) {
    let cell = font_px * 0.6;
    let pad = scale.px(PAD_DIP);
    let symbol = Rect::new(row.x + pad, row.y, (cell * 2.0).ceil(), row.h);
    let end = (row.right() - pad).max(symbol.right());
    let word = if trailing == 0 {
        0.0
    } else {
        // One more cell, because the advance of a font can be more than 0.6.
        ((trailing + 1) as f32 * cell)
            .ceil()
            .min((end - symbol.right()) / 2.0)
    };
    (
        symbol,
        Rect::new(symbol.right(), row.y, end - symbol.right() - word, row.h),
        Rect::new(end - word, row.y, word, row.h),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(machines: usize, spaces: usize) -> SidebarParams {
        SidebarParams {
            size: (1000.0, 600.0),
            scale: Scale(1.0),
            width: 200,
            font_size: 12.0,
            machines,
            spaces,
            scroll: 0.0,
        }
    }

    fn layout(machines: usize, spaces: usize) -> SidebarLayout {
        SidebarLayout::compute(&params(machines, spaces))
    }

    fn hit(layout: &SidebarLayout, rect: Rect) -> SidebarHit {
        layout.hit(rect.x + 20.0, rect.y + rect.h / 2.0)
    }

    #[test]
    fn the_machines_are_above_the_spaces() {
        let l = layout(3, 2);
        assert_eq!(l.width(), 201.0, "with the line");
        assert_eq!((l.machines.len(), l.spaces.len()), (3, 2));
        assert!(l.machines[2].bottom() < l.spaces_heading.y);
        for (i, row) in l.machines.iter().enumerate() {
            assert_eq!(hit(&l, *row), SidebarHit::Machine(i));
        }
        for (i, row) in l.spaces.iter().enumerate() {
            assert_eq!(hit(&l, *row), SidebarHit::Space(i));
        }
        assert_eq!(hit(&l, l.machines_heading.unwrap()), SidebarHit::Empty);
        assert_eq!(hit(&l, l.spaces_heading), SidebarHit::Empty);
        let (x, y) = l.new_space.center();
        assert_eq!(l.hit(x, y), SidebarHit::NewSpace);
        assert_eq!(l.hit(500.0, 100.0), SidebarHit::None);
    }

    #[test]
    fn one_computer_has_no_machines_list() {
        let l = layout(0, 1);
        assert_eq!(l.machines_heading, None);
        assert!(l.machines.is_empty());
        assert!(l.spaces_heading.y < 10.0);
    }

    #[test]
    fn no_sidebar_takes_no_room_and_no_clicks() {
        let l = SidebarLayout::default();
        assert_eq!(l.width(), 0.0);
        assert_eq!(l.hit(0.0, 0.0), SidebarHit::None);
        assert_eq!(l.space_slot(10.0), None);
    }

    #[test]
    fn the_edge_can_be_grabbed_on_both_sides() {
        let l = layout(0, 1);
        for x in [197.0, 200.0, 203.0] {
            assert_eq!(l.hit(x, 300.0), SidebarHit::Edge, "{x}");
        }
        assert_eq!(l.hit(196.0, 300.0), SidebarHit::Empty);
        assert_eq!(l.hit(204.0, 300.0), SidebarHit::None);
        assert_eq!(SidebarLayout::width_at(450.0, Scale(1.5)), 300);
        assert_eq!(SidebarLayout::width_at(-20.0, Scale(1.5)), 0);
    }

    #[test]
    fn a_narrow_window_keeps_room_for_the_panes() {
        let at = |window: f32, width: u32| {
            SidebarLayout::compute(&SidebarParams {
                size: (window, 600.0),
                width,
                ..params(0, 1)
            })
            .rect
            .w
        };
        assert_eq!(at(1000.0, 500), 500.0);
        assert_eq!(at(480.0, 500), 239.0);
        assert_eq!(at(300.0, 500), 140.0, "never below the minimum");
        assert_eq!(at(100.0, 500), 99.0, "never wider than the window");
    }

    #[test]
    fn long_lists_scroll_in_their_limits() {
        let at = |scroll: f32| {
            SidebarLayout::compute(&SidebarParams {
                scroll,
                ..params(5, 60)
            })
        };
        assert_eq!(at(-50.0).scroll, 0.0);
        let end = at(1e6);
        assert!(end.scroll > 0.0);
        assert!(end.spaces[59].bottom() <= 600.0);
        assert!(end.scroll_thumb(Scale(1.0)).unwrap().bottom() <= 600.0);
        // The last space is out of sight at the top, and one step brings it into view.
        let top = at(0.0);
        let shown = at(top.scroll_to_space(59));
        assert!(shown.spaces[59].bottom() <= 600.0);
        assert_eq!(shown.scroll_to_space(59), shown.scroll);
        assert!(at(end.scroll_to_space(0)).spaces[0].y >= 0.0);
        assert_eq!(layout(1, 1).scroll_thumb(Scale(1.0)), None);
    }

    #[test]
    fn a_dragged_space_lands_on_a_row() {
        let l = layout(2, 3);
        assert_eq!(l.space_slot(0.0), Some(0));
        assert_eq!(l.space_slot(l.spaces[1].center().1), Some(1));
        assert_eq!(l.space_slot(599.0), Some(2));
    }

    #[test]
    fn scales_with_dpi() {
        let l = SidebarLayout::compute(&SidebarParams {
            size: (2000.0, 1200.0),
            scale: Scale(2.0),
            ..params(1, 1)
        });
        assert_eq!(l.rect.w, 400.0);
        assert_eq!(font_px(12.0, Scale(2.0)), 32.0);
    }

    #[test]
    fn the_columns_of_a_row_do_not_overlap() {
        let row = Rect::new(0.0, 0.0, 140.0, 22.0);
        for trailing in [0, 3, 7, 40] {
            let (symbol, text, word) = row_columns(row, 16.0, Scale(1.0), trailing);
            assert!(symbol.right() <= text.x);
            assert!(text.w > 0.0);
            assert!(text.right() <= word.x);
            assert!(word.right() <= row.right());
        }
    }
}
