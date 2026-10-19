//! Tabs and split panes as plain data, with the operations every frontend shares: split,
//! close, directional focus, resize, equalize and zoom. Frontends map [`PaneId`]s to
//! sessions and views and lay views out from [`Tab::layout`].

use std::sync::atomic::{AtomicU64, Ordering};

use crate::action::Direction;

/// Identifies a pane for the lifetime of the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaneId(u64);

impl PaneId {
    /// A new, process-wide unique id.
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl Default for PaneId {
    fn default() -> Self {
        Self::new()
    }
}

/// How a split arranges its two children.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side; the divider is vertical.
    Horizontal,
    /// Stacked; the divider is horizontal.
    Vertical,
}

impl Axis {
    fn of(dir: Direction) -> Self {
        match dir {
            Direction::Left | Direction::Right => Axis::Horizontal,
            Direction::Up | Direction::Down => Axis::Vertical,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Pane(PaneId),
    Split {
        axis: Axis,
        /// Share of the space taken by `first`, 0..1.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// A rectangle in whatever units the caller lays out in (pixels or cells).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn right(&self) -> f32 {
        self.x + self.width
    }

    fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// Split along `axis` into two parts with `gap` between them.
    fn split(&self, axis: Axis, ratio: f32, gap: f32) -> (Rect, Rect) {
        match axis {
            Axis::Horizontal => {
                let first = ((self.width - gap) * ratio).max(0.0);
                let second = (self.width - gap - first).max(0.0);
                (
                    Rect::new(self.x, self.y, first, self.height),
                    Rect::new(self.right() - second, self.y, second, self.height),
                )
            }
            Axis::Vertical => {
                let first = ((self.height - gap) * ratio).max(0.0);
                let second = (self.height - gap - first).max(0.0);
                (
                    Rect::new(self.x, self.y, self.width, first),
                    Rect::new(self.x, self.bottom() - second, self.width, second),
                )
            }
        }
    }
}

const MIN_RATIO: f32 = 0.05;

impl Node {
    fn contains(&self, pane: PaneId) -> bool {
        match self {
            Node::Pane(id) => *id == pane,
            Node::Split { first, second, .. } => first.contains(pane) || second.contains(pane),
        }
    }

    fn panes(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Pane(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.panes(out);
                second.panes(out);
            }
        }
    }

    fn layout(&self, area: Rect, gap: f32, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Pane(id) => out.push((*id, area)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b) = area.split(*axis, *ratio, gap);
                first.layout(a, gap, out);
                second.layout(b, gap, out);
            }
        }
    }

    /// Replace the leaf `target` with `make(leaf)`. Returns whether it was found.
    fn replace_leaf(&mut self, target: PaneId, make: &mut dyn FnMut(Node) -> Node) -> bool {
        match self {
            Node::Pane(id) if *id == target => {
                let leaf = std::mem::replace(self, Node::Pane(target));
                *self = make(leaf);
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                first.replace_leaf(target, make) || second.replace_leaf(target, make)
            }
        }
    }

    /// Remove the leaf `target`, collapsing its parent split. `None` if this node was the
    /// leaf itself.
    fn remove_leaf(self, target: PaneId) -> Option<Node> {
        match self {
            Node::Pane(id) if id == target => None,
            Node::Pane(_) => Some(self),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => match (first.remove_leaf(target), second.remove_leaf(target)) {
                (Some(first), Some(second)) => Some(Node::Split {
                    axis,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    /// Move the divider of the innermost `axis` split above `pane` by `delta` (positive
    /// moves right/down). Returns whether a split was found.
    fn resize(&mut self, pane: PaneId, axis: Axis, delta: f32) -> bool {
        let Node::Split {
            axis: split_axis,
            ratio,
            first,
            second,
        } = self
        else {
            return false;
        };
        let child = if first.contains(pane) {
            first
        } else if second.contains(pane) {
            second
        } else {
            return false;
        };
        if child.resize(pane, axis, delta) {
            return true;
        }
        if *split_axis == axis {
            *ratio = (*ratio + delta).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
            return true;
        }
        false
    }

    /// Panes this node spans along `axis` when evenly divided.
    fn weight(&self, axis: Axis) -> f32 {
        match self {
            Node::Pane(_) => 1.0,
            Node::Split {
                axis: split_axis,
                first,
                second,
                ..
            } if *split_axis == axis => first.weight(axis) + second.weight(axis),
            Node::Split { first, second, .. } => first.weight(axis).max(second.weight(axis)),
        }
    }

    fn equalize(&mut self) {
        if let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        {
            let (a, b) = (first.weight(*axis), second.weight(*axis));
            *ratio = a / (a + b);
            first.equalize();
            second.equalize();
        }
    }
}

/// One tab: a tree of split panes with one focused.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    root: Node,
    focused: PaneId,
    zoomed: bool,
    /// Title set by the user; `None` follows the focused session's title.
    pub title: Option<String>,
}

/// What closing a pane left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Closed {
    /// The pane was closed; focus is now here.
    Pane { focus: PaneId },
    /// It was the last pane; the tab is empty.
    Tab,
}

impl Tab {
    pub fn new(pane: PaneId) -> Self {
        Self {
            root: Node::Pane(pane),
            focused: pane,
            zoomed: false,
            title: None,
        }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn focused(&self) -> PaneId {
        self.focused
    }

    pub fn is_zoomed(&self) -> bool {
        self.zoomed
    }

    pub fn contains(&self, pane: PaneId) -> bool {
        self.root.contains(pane)
    }

    /// Panes in visual order (left to right, top to bottom within each split).
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.root.panes(&mut out);
        out
    }

    /// Pane rectangles inside `area`, with `gap` units between neighbours (for dividers).
    /// While zoomed only the focused pane is laid out, filling the area.
    pub fn layout(&self, area: Rect, gap: f32) -> Vec<(PaneId, Rect)> {
        if self.zoomed {
            return vec![(self.focused, area)];
        }
        let mut out = Vec::new();
        self.root.layout(area, gap, &mut out);
        out
    }

    /// Split `target`, putting `new` on the `dir` side with half the space, and focus it.
    pub fn split(&mut self, target: PaneId, dir: Direction, new: PaneId) -> bool {
        let axis = Axis::of(dir);
        let new_first = matches!(dir, Direction::Left | Direction::Up);
        let found = self.root.replace_leaf(target, &mut |leaf| {
            let (first, second) = if new_first {
                (Node::Pane(new), leaf)
            } else {
                (leaf, Node::Pane(new))
            };
            Node::Split {
                axis,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(second),
            }
        });
        if found {
            self.focused = new;
            self.zoomed = false;
        }
        found
    }

    /// Close `pane`. Focus moves to the nearest remaining pane in visual order.
    pub fn close(&mut self, pane: PaneId) -> Option<Closed> {
        if !self.contains(pane) {
            return None;
        }
        let order = self.panes();
        let root = std::mem::replace(&mut self.root, Node::Pane(pane));
        let Some(root) = root.remove_leaf(pane) else {
            return Some(Closed::Tab);
        };
        self.root = root;
        self.zoomed = false;
        if self.focused == pane || !self.contains(self.focused) {
            let index = order.iter().position(|p| *p == pane).unwrap_or(0);
            let remaining = self.panes();
            self.focused = remaining[index.saturating_sub(1).min(remaining.len() - 1)];
        }
        Some(Closed::Pane {
            focus: self.focused,
        })
    }

    pub fn focus(&mut self, pane: PaneId) -> bool {
        if !self.contains(pane) {
            return false;
        }
        if pane != self.focused {
            self.zoomed = false;
        }
        self.focused = pane;
        true
    }

    /// Focus the neighbour of the focused pane in `dir`: among panes on that side that
    /// overlap it, the closest, then the one sharing the most edge.
    pub fn focus_direction(&mut self, dir: Direction) -> Option<PaneId> {
        let rects = {
            let mut out = Vec::new();
            self.root
                .layout(Rect::new(0.0, 0.0, 1.0, 1.0), 0.0, &mut out);
            out
        };
        let (_, from) = *rects.iter().find(|(id, _)| *id == self.focused)?;
        const EPS: f32 = 1e-4;
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.0);
        let best = rects
            .iter()
            .filter(|(id, _)| *id != self.focused)
            .filter_map(|(id, r)| {
                let (distance, shared) = match dir {
                    Direction::Left if r.right() <= from.x + EPS => (
                        from.x - r.right(),
                        overlap(r.y, r.bottom(), from.y, from.bottom()),
                    ),
                    Direction::Right if r.x >= from.right() - EPS => (
                        r.x - from.right(),
                        overlap(r.y, r.bottom(), from.y, from.bottom()),
                    ),
                    Direction::Up if r.bottom() <= from.y + EPS => (
                        from.y - r.bottom(),
                        overlap(r.x, r.right(), from.x, from.right()),
                    ),
                    Direction::Down if r.y >= from.bottom() - EPS => (
                        r.y - from.bottom(),
                        overlap(r.x, r.right(), from.x, from.right()),
                    ),
                    _ => return None,
                };
                (shared > EPS).then_some((*id, distance, shared))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.2.total_cmp(&a.2)))?;
        self.focus(best.0);
        Some(best.0)
    }

    /// Focus the next (or previous) pane in visual order, wrapping around.
    pub fn focus_next(&mut self, forward: bool) -> PaneId {
        let panes = self.panes();
        let index = panes.iter().position(|p| *p == self.focused).unwrap_or(0);
        let next = if forward {
            (index + 1) % panes.len()
        } else {
            (index + panes.len() - 1) % panes.len()
        };
        self.focus(panes[next]);
        self.focused
    }

    /// Move the divider nearest the focused pane in `dir` by `amount` (a fraction of the
    /// split's size).
    pub fn resize(&mut self, dir: Direction, amount: f32) -> bool {
        let delta = match dir {
            Direction::Left | Direction::Up => -amount,
            Direction::Right | Direction::Down => amount,
        };
        self.root.resize(self.focused, Axis::of(dir), delta)
    }

    /// Give every pane an equal share along each axis.
    pub fn equalize(&mut self) {
        self.root.equalize();
    }

    pub fn toggle_zoom(&mut self) {
        // Zooming a lone pane would change nothing.
        self.zoomed = !self.zoomed && matches!(self.root, Node::Split { .. });
    }
}

/// The tabs of one window.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowLayout {
    tabs: Vec<Tab>,
    active: usize,
}

impl WindowLayout {
    pub fn new(first: PaneId) -> Self {
        Self {
            tabs: vec![Tab::new(first)],
            active: 0,
        }
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// The tab holding `pane`.
    pub fn tab_of(&self, pane: PaneId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.contains(pane))
    }

    /// Open a tab with one pane right after the active tab and select it.
    pub fn add_tab(&mut self, pane: PaneId) -> usize {
        let index = self.active + 1;
        self.tabs.insert(index, Tab::new(pane));
        self.active = index;
        index
    }

    /// Close tab `index`; returns its panes so their sessions can be closed. `None` if the
    /// index is invalid. Closing the last tab leaves the layout empty (see
    /// [`WindowLayout::is_empty`]); the frontend then closes the window, and must not call
    /// the `active_tab` accessors on it.
    pub fn close_tab(&mut self, index: usize) -> Option<Vec<PaneId>> {
        if index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if self.active > index || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        Some(tab.panes())
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// Close a pane; an emptied tab is removed. Returns the pane to focus next, if any is
    /// left in this window.
    pub fn close_pane(&mut self, pane: PaneId) -> Option<PaneId> {
        let index = self.tab_of(pane)?;
        match self.tabs[index].close(pane)? {
            Closed::Pane { focus } => Some(focus),
            Closed::Tab => {
                self.close_tab(index);
                (!self.is_empty()).then(|| self.active_tab().focused())
            }
        }
    }

    pub fn select_tab(&mut self, index: usize) -> bool {
        if index < self.tabs.len() {
            self.active = index;
            true
        } else {
            false
        }
    }

    /// `n` is 1-based; 0 selects the last tab (as the `select_tab` action does).
    pub fn select_tab_number(&mut self, n: u8) -> bool {
        let index = match n {
            0 => self.tabs.len().saturating_sub(1),
            n => usize::from(n) - 1,
        };
        self.select_tab(index)
    }

    /// Select the next (or previous) tab, wrapping around.
    pub fn cycle_tab(&mut self, forward: bool) {
        let len = self.tabs.len();
        if len > 0 {
            self.active = if forward {
                (self.active + 1) % len
            } else {
                (self.active + len - 1) % len
            };
        }
    }

    /// Move the active tab by `delta` places, clamped to the ends.
    pub fn move_tab(&mut self, delta: isize) {
        let len = self.tabs.len();
        if len < 2 {
            return;
        }
        let target = self.active.saturating_add_signed(delta).min(len - 1);
        let tab = self.tabs.remove(self.active);
        self.tabs.insert(target, tab);
        self.active = target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Rect {
        Rect::new(0.0, 0.0, 100.0, 50.0)
    }

    #[test]
    fn splits_and_lays_out() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        assert!(tab.split(a, Direction::Right, b));
        assert!(tab.split(b, Direction::Down, c));
        assert_eq!(tab.focused(), c);
        assert_eq!(tab.panes(), vec![a, b, c]);
        let rects = tab.layout(full(), 0.0);
        assert_eq!(rects[0], (a, Rect::new(0.0, 0.0, 50.0, 50.0)));
        assert_eq!(rects[1], (b, Rect::new(50.0, 0.0, 50.0, 25.0)));
        assert_eq!(rects[2], (c, Rect::new(50.0, 25.0, 50.0, 25.0)));
        // Splitting left puts the new pane first.
        let d = PaneId::new();
        tab.split(a, Direction::Left, d);
        assert_eq!(tab.panes(), vec![d, a, b, c]);
        // A gap leaves room for dividers.
        let gapped = Tab::new(a);
        assert_eq!(gapped.layout(full(), 2.0)[0].1, full());
    }

    #[test]
    fn moves_focus_by_direction() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        tab.split(b, Direction::Down, c);
        assert_eq!(tab.focus_direction(Direction::Left), Some(a));
        assert_eq!(tab.focus_direction(Direction::Left), None);
        assert_eq!(tab.focus_direction(Direction::Right), Some(b));
        assert_eq!(tab.focus_direction(Direction::Down), Some(c));
        assert_eq!(tab.focus_direction(Direction::Up), Some(b));
        assert_eq!(tab.focus_next(true), c);
        assert_eq!(tab.focus_next(true), a);
        assert_eq!(tab.focus_next(false), c);
    }

    #[test]
    fn close_collapses_the_parent_split() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        tab.split(b, Direction::Down, c);
        assert_eq!(tab.close(b), Some(Closed::Pane { focus: c }));
        assert_eq!(
            tab.root(),
            &Node::Split {
                axis: Axis::Horizontal,
                ratio: 0.5,
                first: Box::new(Node::Pane(a)),
                second: Box::new(Node::Pane(c)),
            }
        );
        assert_eq!(tab.close(c), Some(Closed::Pane { focus: a }));
        assert_eq!(tab.close(a), Some(Closed::Tab));
        assert_eq!(tab.close(PaneId::new()), None);
    }

    #[test]
    fn resizes_equalizes_and_zooms() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        tab.split(b, Direction::Right, c);
        // Focus is on c (second of the inner split): growing left moves the inner divider.
        assert!(tab.resize(Direction::Left, 0.1));
        assert!(!tab.resize(Direction::Up, 0.1), "no vertical split to move");
        tab.equalize();
        let widths: Vec<f32> = tab
            .layout(full(), 0.0)
            .iter()
            .map(|(_, r)| r.width)
            .collect();
        for w in widths {
            assert!((w - 100.0 / 3.0).abs() < 0.01);
        }
        tab.toggle_zoom();
        assert_eq!(tab.layout(full(), 0.0), vec![(c, full())]);
        tab.focus(a);
        assert!(!tab.is_zoomed(), "focusing another pane unzooms");
    }

    #[test]
    fn manages_tabs() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut window = WindowLayout::new(a);
        assert_eq!(window.add_tab(b), 1);
        assert_eq!(window.add_tab(c), 2);
        assert!(window.select_tab_number(1));
        assert_eq!(window.active_tab().focused(), a);
        assert!(window.select_tab_number(0));
        assert_eq!(window.active_index(), 2);
        window.cycle_tab(true);
        assert_eq!(window.active_index(), 0);
        window.move_tab(5);
        assert_eq!(window.active_index(), 2);
        assert_eq!(window.tabs()[2].focused(), a);
        // Closing the only pane of the active tab removes the tab.
        assert_eq!(window.close_pane(a), Some(c));
        assert_eq!(window.tabs().len(), 2);
        assert_eq!(window.close_tab(0), Some(vec![b]));
        assert_eq!(window.close_pane(c), None);
        assert!(window.is_empty());
    }
}
