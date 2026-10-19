//! Split-pane tree for one tab.
//!
//! STOPGAP: the layout model belongs to `kukka-core` (see docs/architecture.md). This module
//! exists so the Windows shell can be built and exercised before core lands; phase 2 replaces
//! it with the core model and keeps only the `Rect` mapping in the frontend.

use crate::geometry::Rect;

pub type PaneId = u32;

/// `Row` places children side by side (vertical divider), `Column` stacks them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug)]
enum Node {
    Leaf(PaneId),
    Split { axis: Axis, ratio: f32, first: Box<Node>, second: Box<Node> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    pub panes: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Rect>,
}

#[derive(Clone, Debug)]
pub struct SplitTree {
    root: Node,
    focused: PaneId,
}

impl SplitTree {
    pub fn new(pane: PaneId) -> Self {
        Self { root: Node::Leaf(pane), focused: pane }
    }

    pub fn focused(&self) -> PaneId {
        self.focused
    }

    pub fn set_focused(&mut self, pane: PaneId) {
        if self.panes().contains(&pane) {
            self.focused = pane;
        }
    }

    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        collect(&self.root, &mut out);
        out
    }

    /// Split `target` in two; `new_pane` takes the second half and focus.
    pub fn split(&mut self, target: PaneId, axis: Axis, new_pane: PaneId) -> bool {
        let done = split_node(&mut self.root, target, axis, new_pane);
        if done {
            self.focused = new_pane;
        }
        done
    }

    /// Remove a pane. Returns `false` when it was the last one (the tab should close).
    pub fn remove(&mut self, pane: PaneId) -> bool {
        if matches!(self.root, Node::Leaf(id) if id == pane) {
            return false;
        }
        if let Some(sibling) = remove_node(&mut self.root, pane)
            && self.focused == pane
        {
            self.focused = sibling;
        }
        true
    }

    pub fn place(&self, area: Rect, gap: f32) -> Placement {
        let mut out = Placement::default();
        place_node(&self.root, area, gap, &mut out);
        out
    }

    /// Nearest pane in `dir` from the focused pane, probing just past its edge.
    pub fn neighbor(&self, dir: Direction, area: Rect, gap: f32) -> Option<PaneId> {
        let placement = self.place(area, gap);
        let (_, from) = *placement.panes.iter().find(|(id, _)| *id == self.focused)?;
        let probe = gap + 1.0;
        let (cx, cy) = from.center();
        let (x, y) = match dir {
            Direction::Left => (from.x - probe, cy),
            Direction::Right => (from.right() + probe, cy),
            Direction::Up => (cx, from.y - probe),
            Direction::Down => (cx, from.bottom() + probe),
        };
        placement.panes.iter().find(|(_, r)| r.contains(x, y)).map(|(id, _)| *id)
    }
}

fn collect(node: &Node, out: &mut Vec<PaneId>) {
    match node {
        Node::Leaf(id) => out.push(*id),
        Node::Split { first, second, .. } => {
            collect(first, out);
            collect(second, out);
        }
    }
}

fn split_node(node: &mut Node, target: PaneId, axis: Axis, new_pane: PaneId) -> bool {
    match node {
        Node::Leaf(id) if *id == target => {
            *node = Node::Split {
                axis,
                ratio: 0.5,
                first: Box::new(Node::Leaf(target)),
                second: Box::new(Node::Leaf(new_pane)),
            };
            true
        }
        Node::Leaf(_) => false,
        Node::Split { first, second, .. } => {
            split_node(first, target, axis, new_pane) || split_node(second, target, axis, new_pane)
        }
    }
}

/// Replace the split holding `pane` by its other child; returns a pane of that sibling.
fn remove_node(node: &mut Node, pane: PaneId) -> Option<PaneId> {
    let Node::Split { first, second, .. } = node else {
        return None;
    };
    let survivor = match (&**first, &**second) {
        (Node::Leaf(id), _) if *id == pane => Some(std::mem::replace(&mut **second, Node::Leaf(0))),
        (_, Node::Leaf(id)) if *id == pane => Some(std::mem::replace(&mut **first, Node::Leaf(0))),
        _ => None,
    };
    if let Some(survivor) = survivor {
        *node = survivor;
        let mut ids = Vec::new();
        collect(node, &mut ids);
        return ids.first().copied();
    }
    remove_node(first, pane).or_else(|| remove_node(second, pane))
}

fn place_node(node: &Node, area: Rect, gap: f32, out: &mut Placement) {
    match node {
        Node::Leaf(id) => out.panes.push((*id, area.snapped())),
        Node::Split { axis, ratio, first, second } => {
            let (a, divider, b) = match axis {
                Axis::Row => {
                    let w = ((area.w - gap) * ratio).round();
                    (
                        Rect::new(area.x, area.y, w, area.h),
                        Rect::new(area.x + w, area.y, gap, area.h),
                        Rect::new(area.x + w + gap, area.y, area.w - w - gap, area.h),
                    )
                }
                Axis::Column => {
                    let h = ((area.h - gap) * ratio).round();
                    (
                        Rect::new(area.x, area.y, area.w, h),
                        Rect::new(area.x, area.y + h, area.w, gap),
                        Rect::new(area.x, area.y + h + gap, area.w, area.h - h - gap),
                    )
                }
            };
            place_node(first, a, gap, out);
            out.dividers.push(divider.snapped());
            place_node(second, b, gap, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0.0, 0.0, 1001.0, 600.0);

    #[test]
    fn split_and_place() {
        let mut t = SplitTree::new(1);
        assert!(t.split(1, Axis::Row, 2));
        assert!(t.split(2, Axis::Column, 3));
        assert_eq!(t.focused(), 3);
        let p = t.place(AREA, 1.0);
        assert_eq!(p.panes.len(), 3);
        assert_eq!(p.dividers.len(), 2);
        let r1 = p.panes[0].1;
        let r2 = p.panes[1].1;
        assert_eq!(r1.w, 500.0);
        assert_eq!(r2.x, 501.0);
        assert_eq!(r1.w + 1.0 + r2.w, AREA.w);
    }

    #[test]
    fn remove_moves_focus_to_sibling() {
        let mut t = SplitTree::new(1);
        t.split(1, Axis::Row, 2);
        t.split(2, Axis::Column, 3);
        assert!(t.remove(3));
        assert_eq!(t.focused(), 2);
        assert_eq!(t.panes(), vec![1, 2]);
        assert!(t.remove(1));
        assert_eq!(t.panes(), vec![2]);
        assert!(!t.remove(2));
    }

    #[test]
    fn neighbors() {
        let mut t = SplitTree::new(1);
        t.split(1, Axis::Row, 2);
        t.split(2, Axis::Column, 3);
        assert_eq!(t.neighbor(Direction::Left, AREA, 1.0), Some(1));
        assert_eq!(t.neighbor(Direction::Up, AREA, 1.0), Some(2));
        assert_eq!(t.neighbor(Direction::Right, AREA, 1.0), None);
    }
}
