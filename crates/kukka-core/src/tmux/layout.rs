//! tmux window layouts (`#{window_layout}`, `%layout-change`): a checksum, then cells of
//! `WxH,X,Y` that are a pane (`,id`), side by side children (`{...}`) or stacked children
//! (`[...]`), separated by one-cell borders.

use crate::layout::{Axis, Node, PaneId, SplitId};

/// A rectangle of a tmux window: a pane or a group of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Pane(u32),
    /// Side by side, left to right.
    Columns(Vec<Cell>),
    /// Stacked, top to bottom.
    Rows(Vec<Cell>),
}

impl Cell {
    /// Parse a layout as tmux prints it (the checksum is not checked).
    pub(crate) fn parse(layout: &str) -> Option<Self> {
        let (_checksum, body) = layout.split_once(',')?;
        let mut parser = Parser {
            text: body.as_bytes(),
            at: 0,
        };
        let cell = parser.cell()?;
        (parser.at == parser.text.len()).then_some(cell)
    }

    /// The panes, left to right and top to bottom.
    pub(crate) fn panes(&self) -> Vec<(u32, u16, u16)> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<(u32, u16, u16)>) {
        match &self.kind {
            Kind::Pane(id) => out.push((*id, self.width, self.height)),
            Kind::Columns(cells) | Kind::Rows(cells) => {
                for cell in cells {
                    cell.collect(out);
                }
            }
        }
    }

    /// The same arrangement as a split tree, panes mapped by `pane`. A group of more than
    /// two nests to the right; each split's ratio puts its divider over tmux's border.
    pub(crate) fn to_node(&self, pane: &mut impl FnMut(u32) -> PaneId) -> Node {
        match &self.kind {
            Kind::Pane(id) => Node::Pane(pane(*id)),
            Kind::Columns(cells) => group(cells, Axis::Horizontal, |c| c.width, pane),
            Kind::Rows(cells) => group(cells, Axis::Vertical, |c| c.height, pane),
        }
    }
}

fn group(
    cells: &[Cell],
    axis: Axis,
    size: impl Fn(&Cell) -> u16 + Copy,
    pane: &mut impl FnMut(u32) -> PaneId,
) -> Node {
    let Some((first, rest)) = cells.split_first() else {
        unreachable!("the parser makes groups of two or more");
    };
    if rest.is_empty() {
        return first.to_node(pane);
    }
    // The rest takes its cells plus the borders between them.
    let rest_size: u32 =
        rest.iter().map(|c| u32::from(size(c))).sum::<u32>() + rest.len() as u32 - 1;
    let total = u32::from(size(first)) + 1 + rest_size;
    let ratio = (f32::from(size(first)) + 0.5) / total as f32;
    let first = first.to_node(pane);
    let second = group(rest, axis, size, pane);
    Node::Split {
        id: SplitId::new(),
        axis,
        ratio,
        first: Box::new(first),
        second: Box::new(second),
    }
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn cell(&mut self) -> Option<Cell> {
        let width = self.number()?;
        self.expect(b'x')?;
        let height = self.number()?;
        self.expect(b',')?;
        self.number()?;
        self.expect(b',')?;
        self.number()?;
        let kind = match self.text.get(self.at) {
            Some(b',') if self.text.get(self.at + 1).is_some_and(u8::is_ascii_digit) => {
                self.at += 1;
                Kind::Pane(self.number()?)
            }
            Some(b'{') => Kind::Columns(self.group(b'}')?),
            Some(b'[') => Kind::Rows(self.group(b']')?),
            _ => return None,
        };
        Some(Cell {
            width: u16::try_from(width).ok()?,
            height: u16::try_from(height).ok()?,
            kind,
        })
    }

    fn group(&mut self, close: u8) -> Option<Vec<Cell>> {
        self.at += 1;
        let mut cells = vec![self.cell()?];
        loop {
            match self.text.get(self.at)? {
                b',' => {
                    self.at += 1;
                    cells.push(self.cell()?);
                }
                &c if c == close => {
                    self.at += 1;
                    return (cells.len() >= 2).then_some(cells);
                }
                _ => return None,
            }
        }
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.at;
        while self.text.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at])
            .ok()?
            .parse()
            .ok()
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        (self.text.get(self.at) == Some(&byte)).then(|| self.at += 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_layouts() {
        assert_eq!(
            Cell::parse("b25d,80x24,0,0,1"),
            Some(Cell {
                width: 80,
                height: 24,
                kind: Kind::Pane(1)
            })
        );
        // Left pane, right column split top and bottom.
        let cell =
            Cell::parse("5b6d,159x48,0,0{79x48,0,0,1,79x48,80,0[79x24,80,0,2,79x23,80,25,3]}")
                .unwrap();
        assert_eq!(cell.panes(), vec![(1, 79, 48), (2, 79, 24), (3, 79, 23)]);
        assert!(Cell::parse("bad").is_none());
        assert!(
            Cell::parse("abcd,80x24,0,0{80x24,0,0,1}").is_none(),
            "a group of one"
        );
        assert!(Cell::parse("abcd,80x24,0,0,1trailing").is_none());
    }

    #[test]
    fn becomes_a_split_tree() {
        let cell = Cell::parse("aaaa,80x24,0,0{19x24,0,0,1,40x24,20,0,2,19x24,61,0,3}").unwrap();
        let ids: Vec<PaneId> = (0..3).map(|_| PaneId::new()).collect();
        let mut map = |tmux: u32| ids[tmux as usize - 1];
        let Node::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = cell.to_node(&mut map)
        else {
            panic!("a split");
        };
        assert_eq!(axis, Axis::Horizontal);
        assert_eq!(*first, Node::Pane(ids[0]));
        // 19 of 80 columns, the border shared.
        assert!((ratio - 19.5 / 80.0).abs() < 1e-6);
        let Node::Split { ratio, .. } = *second else {
            panic!("the rest nests");
        };
        assert!((ratio - 40.5 / 60.0).abs() < 1e-6);
    }
}
