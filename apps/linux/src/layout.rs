//! Split-pane tree of one tab. Pure data, no GTK: the UI rebuilds its `GtkPaned` tree from it.
//!
//! Interim model owned by the Linux frontend until `kukka-core` ships the shared layout model;
//! the API is deliberately small so swapping it out only touches `ui/tab.rs`.

pub type PaneId = u64;

/// Orientation of the divider's *children*: `Horizontal` puts panes side by side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(PaneId),
    Split {
        axis: Axis,
        /// Share of the first child, 0.0..1.0.
        ratio: f64,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// Result of [`Layout::remove`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    /// The pane was removed; focus this one next.
    Focus(PaneId),
    /// The last pane was removed; the tab should close.
    Empty,
    NotFound,
}

#[derive(Clone, Debug)]
pub struct Layout {
    root: Node,
    zoomed: Option<PaneId>,
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Node {
    fn first_leaf(&self) -> PaneId {
        match self {
            Node::Leaf(id) => *id,
            Node::Split { first, .. } => first.first_leaf(),
        }
    }

    fn contains(&self, pane: PaneId) -> bool {
        match self {
            Node::Leaf(id) => *id == pane,
            Node::Split { first, second, .. } => first.contains(pane) || second.contains(pane),
        }
    }

    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    fn rects(&self, area: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Leaf(id) => out.push((*id, area)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b) = match axis {
                    Axis::Horizontal => {
                        let mid = area.x0 + (area.x1 - area.x0) * ratio;
                        (Rect { x1: mid, ..area }, Rect { x0: mid, ..area })
                    }
                    Axis::Vertical => {
                        let mid = area.y0 + (area.y1 - area.y0) * ratio;
                        (Rect { y1: mid, ..area }, Rect { y0: mid, ..area })
                    }
                };
                first.rects(a, out);
                second.rects(b, out);
            }
        }
    }

    fn split(&mut self, target: PaneId, axis: Axis, new: PaneId) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(target)),
                    second: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => {
                first.split(target, axis, new) || second.split(target, axis, new)
            }
        }
    }

    /// Removes `pane` from a split below `self`; returns the leaf to focus next.
    fn remove(&mut self, pane: PaneId) -> Option<PaneId> {
        let Node::Split { first, second, .. } = self else {
            return None;
        };
        let keep = if **first == Node::Leaf(pane) {
            Some(std::mem::replace(second.as_mut(), Node::Leaf(0)))
        } else if **second == Node::Leaf(pane) {
            Some(std::mem::replace(first.as_mut(), Node::Leaf(0)))
        } else {
            None
        };
        match keep {
            Some(sibling) => {
                *self = sibling;
                Some(self.first_leaf())
            }
            None => first.remove(pane).or_else(|| second.remove(pane)),
        }
    }

    fn at_path_mut(&mut self, path: &[bool]) -> Option<&mut Node> {
        match (path.split_first(), self) {
            (None, node) => Some(node),
            (Some((&second_child, rest)), Node::Split { first, second, .. }) => {
                if second_child { second } else { first }.at_path_mut(rest)
            }
            (Some(_), Node::Leaf(_)) => None,
        }
    }
}

impl Layout {
    pub fn new(pane: PaneId) -> Self {
        Self {
            root: Node::Leaf(pane),
            zoomed: None,
        }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn zoomed(&self) -> Option<PaneId> {
        self.zoomed
    }

    pub fn toggle_zoom(&mut self, pane: PaneId) {
        let single = matches!(self.root, Node::Leaf(_));
        self.zoomed = match self.zoomed {
            Some(_) => None,
            None if single || !self.root.contains(pane) => None,
            None => Some(pane),
        };
    }

    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.root.collect(&mut out);
        out
    }

    /// Splits `target`, placing `new` after it (right of or below). Unzooms.
    pub fn split(&mut self, target: PaneId, axis: Axis, new: PaneId) -> bool {
        self.zoomed = None;
        self.root.split(target, axis, new)
    }

    pub fn remove(&mut self, pane: PaneId) -> Removed {
        if self.root == Node::Leaf(pane) {
            return Removed::Empty;
        }
        match self.root.remove(pane) {
            Some(next) => {
                if self.zoomed == Some(pane) {
                    self.zoomed = None;
                }
                Removed::Focus(next)
            }
            None => Removed::NotFound,
        }
    }

    /// Sets the ratio of the split reached by `path` (`false` = first child, `true` = second).
    pub fn set_ratio(&mut self, path: &[bool], ratio: f64) {
        if let Some(Node::Split { ratio: r, .. }) = self.root.at_path_mut(path) {
            *r = ratio.clamp(0.05, 0.95);
        }
    }

    /// The pane geometrically adjacent to `from` in `dir`: largest shared edge wins, ties go to
    /// the topmost/leftmost pane.
    pub fn neighbor(&self, from: PaneId, dir: Direction) -> Option<PaneId> {
        const EPS: f64 = 1e-9;
        let mut rects = Vec::new();
        self.root.rects(
            Rect {
                x0: 0.0,
                y0: 0.0,
                x1: 1.0,
                y1: 1.0,
            },
            &mut rects,
        );
        let (_, src) = *rects.iter().find(|(id, _)| *id == from)?;
        let overlap = |a0: f64, a1: f64, b0: f64, b1: f64| (a1.min(b1) - a0.max(b0)).max(0.0);
        rects
            .iter()
            .filter(|(id, _)| *id != from)
            .filter_map(|&(id, r)| {
                let (adjacent, shared) = match dir {
                    Direction::Left => (
                        (r.x1 - src.x0).abs() < EPS,
                        overlap(r.y0, r.y1, src.y0, src.y1),
                    ),
                    Direction::Right => (
                        (r.x0 - src.x1).abs() < EPS,
                        overlap(r.y0, r.y1, src.y0, src.y1),
                    ),
                    Direction::Up => (
                        (r.y1 - src.y0).abs() < EPS,
                        overlap(r.x0, r.x1, src.x0, src.x1),
                    ),
                    Direction::Down => (
                        (r.y0 - src.y1).abs() < EPS,
                        overlap(r.x0, r.x1, src.x0, src.x1),
                    ),
                };
                (adjacent && shared > EPS).then_some((id, shared))
            })
            .fold(None, |best: Option<(PaneId, f64)>, cand| match best {
                Some(b) if b.1 >= cand.1 => Some(b),
                _ => Some(cand),
            })
            .map(|(id, _)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 | 2
    ///   | -
    ///   | 3
    fn three() -> Layout {
        let mut l = Layout::new(1);
        assert!(l.split(1, Axis::Horizontal, 2));
        assert!(l.split(2, Axis::Vertical, 3));
        l
    }

    #[test]
    fn split_and_order() {
        assert_eq!(three().panes(), vec![1, 2, 3]);
        assert!(!three().split(9, Axis::Vertical, 10));
    }

    #[test]
    fn remove_collapses_parent() {
        let mut l = three();
        assert_eq!(l.remove(2), Removed::Focus(3));
        assert_eq!(l.panes(), vec![1, 3]);
        assert_eq!(l.remove(1), Removed::Focus(3));
        assert_eq!(l.root(), &Node::Leaf(3));
        assert_eq!(l.remove(3), Removed::Empty);
        assert_eq!(l.remove(7), Removed::NotFound);
    }

    #[test]
    fn neighbors() {
        let l = three();
        assert_eq!(l.neighbor(1, Direction::Right), Some(2));
        assert_eq!(l.neighbor(3, Direction::Left), Some(1));
        assert_eq!(l.neighbor(2, Direction::Down), Some(3));
        assert_eq!(l.neighbor(3, Direction::Up), Some(2));
        assert_eq!(l.neighbor(1, Direction::Left), None);
        assert_eq!(l.neighbor(2, Direction::Up), None);
    }

    #[test]
    fn ratio_moves_neighbors() {
        let mut l = three();
        l.set_ratio(&[true], 0.9);
        // Pane 2 now covers the top 90% of the right column; 1 still borders both.
        assert_eq!(l.neighbor(1, Direction::Right), Some(2));
        l.set_ratio(&[true], 0.1);
        assert_eq!(l.neighbor(1, Direction::Right), Some(3));
    }

    #[test]
    fn zoom() {
        let mut l = three();
        l.toggle_zoom(2);
        assert_eq!(l.zoomed(), Some(2));
        l.toggle_zoom(2);
        assert_eq!(l.zoomed(), None);
        l.toggle_zoom(3);
        assert_eq!(l.remove(3), Removed::Focus(2));
        assert_eq!(l.zoomed(), None);
        let mut single = Layout::new(1);
        single.toggle_zoom(1);
        assert_eq!(single.zoomed(), None);
    }
}
