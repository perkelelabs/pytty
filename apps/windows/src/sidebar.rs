//! Layout and hit testing of the sidebar: the machines list, below it the spaces of the
//! machine on screen, and below a divider the agents list. The coordinates are those of the content area (physical pixels, below
//! the tab strip). Platform independent, so it is unit-tested on every host; `win/window.rs`
//! fills it from the core and `win/paint.rs` draws it.

use crate::geometry::{Rect, Scale};
use pytty_core::SIDEBAR_SPLIT_DEFAULT;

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
/// The number of rows that the spaces list and the agents list keep in view.
const LEAST_ROWS: usize = 2;
/// The most lines that the title of an agent row gets.
pub const TITLE_LINES: usize = 2;
/// Room above and below the text of an agent row with a title, in the grouped order.
const TITLED_PAD_DIP: f32 = 2.0;
/// The same for each agent row in the priority order.
const PRIORITY_PAD_DIP: f32 = 4.0;
/// Room for the line between the agents that need the user and the others.
const TIER_DIP: f32 = 9.0;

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
    /// The divider between the spaces and the agents.
    Divider,
    /// The label with the order of the agents.
    Sort,
    /// A row of the agents list, a heading row too.
    Agent(usize),
    /// The sidebar, with nothing to click.
    Empty,
}

/// What gives a row of the agents list its height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentShape {
    /// The lines of the title, up to [`TITLE_LINES`]; 0 without a title.
    pub title_lines: usize,
    /// The line between the agents that need the user and the others is above this row.
    pub tier: bool,
}

/// The place of a row of the agents list.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AgentPlace {
    pub rect: Rect,
    /// The line with the place and the program.
    pub line: Rect,
    /// Empty without a title. Below `line` in the grouped order, above it in the priority
    /// order.
    pub title: Rect,
    /// The line above the row, see [`AgentShape::tier`].
    pub tier: Option<Rect>,
}

impl AgentPlace {
    /// The place of a picture of the row, `by` away from it.
    pub fn moved(&self, by: (f32, f32)) -> Self {
        let moved = |r: Rect| Rect::new(r.x + by.0, r.y + by.1, r.w, r.h);
        Self {
            rect: moved(self.rect),
            line: moved(self.line),
            title: moved(self.title),
            tier: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SidebarParams<'a> {
    /// The size of the content area.
    pub size: (f32, f32),
    pub scale: Scale,
    /// The width that the core keeps for the window, in DIPs.
    pub width: u32,
    /// The font size in points.
    pub font_size: f32,
    pub machines: usize,
    pub spaces: usize,
    /// How far the machines and spaces are scrolled; the layout has the value in its limits.
    pub scroll: f32,
    pub agents: &'a [AgentShape],
    /// The agents are in the priority order.
    pub priority: bool,
    /// The characters of the label with the order of the agents.
    pub sort_label: usize,
    /// The share of the spaces that the core keeps (`Workspace::sidebar_split`).
    pub split: Option<u32>,
    pub agents_scroll: f32,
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
    /// The part above the divider; the machines and spaces show only there.
    pub upper: Rect,
    pub divider: Rect,
    pub agents_heading: Rect,
    pub sort: Rect,
    /// The part below the heading of the agents; their rows show only there.
    pub agents_view: Rect,
    pub agents: Vec<AgentPlace>,
    pub agents_scroll: f32,
    grab: f32,
    upper_height: f32,
    agents_height: f32,
    /// The top of the part that the divider divides, and its limits.
    split_top: f32,
    split_least: (f32, f32),
}

/// The size of the sidebar font in pixels: as in the terminal.
pub fn font_px(points: f32, scale: Scale) -> f32 {
    (points * 96.0 / 72.0 * scale.0).max(1.0)
}

/// The width of a sidebar in a content area `window` wide, without its line. The kept `width`
/// stays with the core, so it comes back when the window is wide again.
pub fn shown_width(window: f32, width: u32, s: Scale) -> f32 {
    let room = window - SEPARATOR - s.px(PANES_MIN_DIP);
    let width = s.px(width as f32).min(room).max(s.px(WIDTH_MIN_DIP));
    width.min((window - SEPARATOR).max(0.0)).floor()
}

/// The height of one line of the title of an agent.
pub fn title_line(font_px: f32) -> f32 {
    (font_px * 1.25).ceil()
}

/// The bar that shows the part of a list on screen, when not all rows fit in `view`.
fn thumb(view: Rect, content: f32, scroll: f32, scale: Scale) -> Option<Rect> {
    if view.h <= 0.0 || content <= view.h {
        return None;
    }
    let w = scale.px(3.0);
    let h = (view.h * view.h / content).max(scale.px(16.0)).min(view.h);
    let y = view.y + (view.h - h) * scroll / (content - view.h);
    Some(Rect::new(view.right() - w, y, w, h))
}

/// The scroll position that shows `row`, now at `scroll` in `view`.
fn scroll_to(row: Rect, view: Rect, scroll: f32) -> f32 {
    let top = row.y - view.y;
    if top < 0.0 {
        scroll + top
    } else if row.bottom() > view.bottom() {
        scroll + (row.bottom() - view.bottom()).min(top)
    } else {
        scroll
    }
}

impl SidebarLayout {
    pub fn compute(p: &SidebarParams<'_>) -> Self {
        let s = p.scale;
        let width = shown_width(p.size.0, p.width, s);
        let rect = Rect::new(0.0, 0.0, width, p.size.1);
        let row = (font_px(p.font_size, s) * 1.4).ceil();
        let gap = s.px(SECTION_GAP_DIP);

        let machines_height = if p.machines > 0 {
            gap + row * (p.machines + 1) as f32
        } else {
            0.0
        };
        let upper_height = machines_height + gap + row * (p.spaces + 1) as f32 + gap;

        // The divider divides the room below the machines, as on the other systems.
        let least = gap + row * (LEAST_ROWS + 1) as f32;
        let split_least = (machines_height + least, p.size.1 - SEPARATOR - least);
        let share = p.split.unwrap_or(SIDEBAR_SPLIT_DEFAULT);
        let room = p.size.1 - machines_height - SEPARATOR;
        let wanted = machines_height + room * share as f32 / 1000.0;
        let divider = keep_least(wanted, split_least);
        let upper = Rect::new(0.0, 0.0, width, divider);
        let scroll = p.scroll.clamp(0.0, (upper_height - divider).max(0.0));

        let line = |y: f32| Rect::new(0.0, y - scroll, width, row);
        let rows = |heading: f32, count: usize| {
            (1..=count)
                .map(|i| line(heading + row * i as f32))
                .collect::<Vec<_>>()
        };
        let spaces_top = machines_height + gap;
        let spaces_heading = line(spaces_top);
        let button = row.min(width);

        let agents_heading = Rect::new(0.0, divider + SEPARATOR + gap, width, row);
        let below = agents_heading.bottom();
        let agents_view = Rect::new(0.0, below, width, (p.size.1 - below).max(0.0));
        let (mut agents, agents_height) = agent_places(p, width, row);
        let agents_scroll = p
            .agents_scroll
            .clamp(0.0, (agents_height - agents_view.h).max(0.0));
        for place in &mut agents {
            let AgentPlace {
                rect,
                line,
                title,
                tier,
            } = place;
            for part in [rect, line, title].into_iter().chain(tier) {
                part.y += below - agents_scroll;
            }
        }
        let (_, _, sort) = row_columns(agents_heading, font_px(p.font_size, s), s, p.sort_label);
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
            upper,
            divider: Rect::new(0.0, divider, width, SEPARATOR),
            agents_heading,
            sort,
            agents_view,
            agents,
            agents_scroll,
            grab: s.px(EDGE_GRAB_DIP),
            upper_height,
            agents_height,
            split_top: machines_height,
            split_least,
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
        let line = &self.divider;
        if y >= line.y - self.grab && y < line.bottom() + self.grab {
            return SidebarHit::Divider;
        }
        if self.sort.contains(x, y) {
            return SidebarHit::Sort;
        }
        if self.agents_view.contains(x, y) {
            let agent = self.agents.iter().position(|a| a.rect.contains(x, y));
            return agent.map_or(SidebarHit::Empty, SidebarHit::Agent);
        }
        if !self.upper.contains(x, y) {
            return SidebarHit::Empty;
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
        let row = self.spaces.get(index);
        row.map_or(self.scroll, |row| scroll_to(*row, self.upper, self.scroll))
    }

    /// The scroll position of the agents that shows row `index`.
    pub fn scroll_to_agent(&self, index: usize) -> f32 {
        let at = self.agents_scroll;
        let place = self.agents.get(index);
        place.map_or(at, |place| scroll_to(place.rect, self.agents_view, at))
    }

    /// The share for the core when the divider is dragged to `y`.
    pub fn split_at(&self, y: f32) -> u32 {
        let room = (self.rect.h - self.split_top - SEPARATOR).max(1.0);
        let y = keep_least(y, self.split_least);
        ((y - self.split_top) * 1000.0 / room).round().max(0.0) as u32
    }

    /// The width in DIPs for the core when the line is dragged to `x`.
    pub fn width_at(x: f32, scale: Scale) -> u32 {
        (x / scale.0).round().max(0.0) as u32
    }

    /// The bars that show the parts of the lists on screen, where not all rows fit.
    pub fn scroll_thumbs(&self, scale: Scale) -> [Option<Rect>; 2] {
        [
            thumb(self.upper, self.upper_height, self.scroll, scale),
            thumb(
                self.agents_view,
                self.agents_height,
                self.agents_scroll,
                scale,
            ),
        ]
    }
}

/// `y` as the place of the divider, in the limits `least` that keep some rows of both lists.
/// In a window too short for that the agents keep theirs, and the part above scrolls.
fn keep_least(y: f32, least: (f32, f32)) -> f32 {
    y.max(least.0).min(least.1).max(0.0).round()
}

/// The places of the agents from the top of their list, and the height of all.
fn agent_places(p: &SidebarParams<'_>, width: f32, row: f32) -> (Vec<AgentPlace>, f32) {
    let s = p.scale;
    let font = font_px(p.font_size, s);
    let mut y = 0.0;
    let place = |shape: &AgentShape| {
        let tier = shape.tier.then(|| {
            let line = Rect::new(0.0, y + s.px(TIER_DIP / 2.0), width, SEPARATOR);
            y += s.px(TIER_DIP);
            line
        });
        let pad = match (p.priority, shape.title_lines) {
            (true, _) => s.px(PRIORITY_PAD_DIP),
            (false, 0) => 0.0,
            (false, _) => s.px(TITLED_PAD_DIP),
        };
        let title_height = title_line(font) * shape.title_lines.min(TITLE_LINES) as f32;
        let rect = Rect::new(0.0, y, width, pad * 2.0 + row + title_height);
        y = rect.bottom();
        let (line_y, title_y) = if p.priority {
            (rect.y + pad + title_height, rect.y + pad)
        } else {
            (rect.y + pad, rect.y + pad + row)
        };
        AgentPlace {
            rect,
            line: Rect::new(0.0, line_y, width, row),
            title: Rect::new(0.0, title_y, width, title_height),
            tier,
        }
    };
    let places = p.agents.iter().map(place).collect();
    (places, y)
}

/// Whether the line between the agents that need the user and the others goes above each row
/// of the priority order, from whether each row needs the user.
pub fn tiers(attention: &[bool]) -> Vec<bool> {
    let divider = attention
        .iter()
        .rposition(|&a| a)
        .map(|i| i + 1)
        .filter(|&i| i < attention.len());
    (0..attention.len()).map(|i| divider == Some(i)).collect()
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

/// Reserve a square icon slot at the left of `area` (for a project favicon or agent icon),
/// returning `(icon_rect, remaining_text_rect)`.
pub fn icon_column(area: Rect, font_px: f32, scale: Scale) -> (Rect, Rect) {
    let size = font_px.round().min((area.h - scale.px(2.0)).max(1.0));
    let gap = (font_px * 0.35).round().max(scale.px(4.0));
    let step = size + gap;
    if area.w <= step {
        return (Rect::new(area.x, area.y, 0.0, 0.0), area);
    }
    let y = area.y + ((area.h - size) / 2.0).round();
    (
        Rect::new(area.x, y, size, size),
        Rect::new(area.x + step, area.y, area.w - step, area.h),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: AgentShape = AgentShape {
        title_lines: 0,
        tier: false,
    };

    fn params(machines: usize, spaces: usize) -> SidebarParams<'static> {
        SidebarParams {
            size: (1000.0, 600.0),
            scale: Scale(1.0),
            width: 200,
            font_size: 12.0,
            machines,
            spaces,
            scroll: 0.0,
            agents: &[],
            priority: false,
            sort_label: 7,
            split: None,
            agents_scroll: 0.0,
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
        assert!(end.spaces[59].bottom() <= end.divider.y);
        let [thumb, agents] = end.scroll_thumbs(Scale(1.0));
        assert!(thumb.unwrap().bottom() <= end.divider.y);
        assert_eq!(agents, None);
        // The last space is out of sight at the top, and one step brings it into view.
        let top = at(0.0);
        let shown = at(top.scroll_to_space(59));
        assert!(shown.spaces[59].bottom() <= shown.divider.y);
        assert_eq!(shown.scroll_to_space(59), shown.scroll);
        assert!(at(end.scroll_to_space(0)).spaces[0].y >= 0.0);
        assert_eq!(layout(1, 1).scroll_thumbs(Scale(1.0)), [None, None]);
        // A row that is scrolled out of its list takes no clicks in the other one.
        let hidden = top.spaces[40];
        assert!(!matches!(hit(&top, hidden), SidebarHit::Space(_)));
    }

    #[test]
    fn the_agents_are_below_the_divider() {
        let agents = [PLAIN; 3];
        let l = SidebarLayout::compute(&SidebarParams {
            agents: &agents,
            ..params(2, 2)
        });
        // With no drag, the number of spaces does not move the divider.
        let many = SidebarLayout::compute(&params(2, 20));
        assert_eq!(l.divider.y, many.divider.y);
        assert!(l.divider.y >= l.spaces[1].bottom());
        assert!(l.agents_heading.y > l.divider.bottom());
        assert_eq!(l.agents[0].rect.y, l.agents_heading.bottom());
        for (i, place) in l.agents.iter().enumerate() {
            assert_eq!(hit(&l, place.rect), SidebarHit::Agent(i));
        }
        let (x, y) = l.sort.center();
        assert_eq!(l.hit(x, y), SidebarHit::Sort);
        assert_eq!(hit(&l, l.divider), SidebarHit::Divider);
        assert_eq!(l.hit(20.0, 599.0), SidebarHit::Empty);
    }

    #[test]
    fn the_divider_follows_a_drag_and_both_lists_keep_two_rows() {
        let at = |split: Option<u32>, height: f32| {
            SidebarLayout::compute(&SidebarParams {
                size: (1000.0, height),
                split,
                ..params(2, 2)
            })
        };
        let l = at(None, 800.0);
        for y in [250.0, 400.0, 600.0] {
            let moved = at(Some(l.split_at(y)), 800.0);
            assert!((moved.divider.y - y).abs() <= 1.0, "{y}");
        }
        for y in [-100.0, 5000.0] {
            let moved = at(Some(l.split_at(y)), 800.0);
            assert!(moved.divider.y >= moved.spaces[1].bottom());
            assert!(moved.agents_view.h >= 2.0 * moved.row_height);
        }
        // Too short for both: the agents keep their rows.
        let short = at(None, 150.0);
        assert!(short.agents_view.h >= 2.0 * short.row_height);
        assert_eq!(at(Some(500), 20.0).divider.y, 0.0);
    }

    #[test]
    fn a_title_makes_an_agent_row_higher() {
        let titled = AgentShape {
            title_lines: 2,
            tier: false,
        };
        let below = AgentShape {
            title_lines: 0,
            tier: true,
        };
        let shapes = [PLAIN, titled, below];
        let at = |priority: bool| {
            SidebarLayout::compute(&SidebarParams {
                agents: &shapes,
                priority,
                ..params(0, 1)
            })
        };
        for priority in [false, true] {
            let l = at(priority);
            let [a, b, c] = &l.agents[..] else {
                panic!("three rows");
            };
            assert!(a.title.is_empty());
            assert!(b.rect.h > a.rect.h + b.title.h - 1.0);
            assert_eq!(b.title.y < b.line.y, priority);
            assert!(b.title.bottom() <= b.rect.bottom());
            assert!(b.line.bottom() <= b.rect.bottom());
            let tier = c.tier.unwrap();
            assert!(b.rect.bottom() < tier.y && tier.bottom() < c.rect.y);
        }
        assert_eq!(
            tiers(&[true, true, false, false]),
            [false, false, true, false]
        );
        assert_eq!(
            tiers(&[true, false, true, false]),
            [false, false, false, true]
        );
        assert_eq!(tiers(&[false, false]), [false, false]);
        assert!(tiers(&[]).is_empty());
    }

    #[test]
    fn the_agents_scroll_on_their_own() {
        let agents = [PLAIN; 80];
        let at = |agents_scroll: f32| {
            SidebarLayout::compute(&SidebarParams {
                agents: &agents,
                agents_scroll,
                ..params(1, 1)
            })
        };
        let top = at(0.0);
        let end = at(top.scroll_to_agent(79));
        assert!(end.agents_scroll > 0.0);
        assert_eq!(end.spaces, top.spaces);
        assert!(end.agents[79].rect.bottom() <= 600.0);
        assert!(end.scroll_thumbs(Scale(1.0))[1].is_some());
        // The row under the heading is hidden, so it takes no clicks.
        assert_eq!(hit(&end, end.agents_heading), SidebarHit::Empty);
        assert_eq!(at(end.scroll_to_agent(0)).agents_scroll, 0.0);
    }

    #[test]
    fn the_picture_of_a_dragged_agent_keeps_the_shape_of_its_row() {
        let place = AgentPlace {
            rect: Rect::new(0.0, 100.0, 200.0, 40.0),
            line: Rect::new(4.0, 100.0, 196.0, 20.0),
            title: Rect::new(4.0, 120.0, 196.0, 20.0),
            tier: Some(Rect::new(0.0, 99.0, 200.0, 1.0)),
        };
        let moved = place.moved((10.0, -50.0));
        assert_eq!(moved.rect, Rect::new(10.0, 50.0, 200.0, 40.0));
        assert_eq!(moved.line, Rect::new(14.0, 50.0, 196.0, 20.0));
        assert_eq!(moved.title, Rect::new(14.0, 70.0, 196.0, 20.0));
        assert_eq!(moved.tier, None);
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

    #[test]
    fn icon_column_splits_square_icon_and_text_without_overlap() {
        let row = Rect::new(0.0, 10.0, 200.0, 22.0);
        let size = font_px(12.0, Scale(1.0));
        let (_, name, _) = row_columns(row, size, Scale(1.0), 0);
        let (icon, text) = icon_column(name, size, Scale(1.0));
        assert_eq!(icon.w, icon.h);
        assert!(icon.w > 0.0);
        assert!(icon.y >= name.y && icon.bottom() <= name.bottom());
        assert!(text.x > icon.right());
        assert_eq!(text.right(), name.right());
    }
}
