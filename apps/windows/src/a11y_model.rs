//! Text-unit arithmetic for the UI Automation text provider (platform independent,
//! unit-tested). Positions are UTF-16 offsets into the core's `AccessibilityText::text`, with
//! `line_starts_utf16` giving where each viewport row starts.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Character,
    Word,
    Line,
    Document,
}

pub struct Text<'a> {
    pub units: &'a [u16],
    pub line_starts: &'a [usize],
}

impl Text<'_> {
    pub fn len(&self) -> usize {
        self.units.len()
    }

    /// The row a position is on and its column (UTF-16 units from the row start).
    pub fn row_col(&self, pos: usize) -> (usize, usize) {
        let row = match self.line_starts.binary_search(&pos) {
            Ok(row) => row,
            Err(next) => next.saturating_sub(1),
        };
        let start = self.line_starts.get(row).copied().unwrap_or(0);
        (row, pos - start)
    }

    fn line_end(&self, row: usize) -> usize {
        self.line_starts.get(row + 1).copied().unwrap_or(self.len())
    }

    fn is_space(&self, pos: usize) -> bool {
        self.units.get(pos).is_some_and(|&u| {
            u == u16::from(b' ') || u == u16::from(b'\n') || u == u16::from(b'\t')
        })
    }

    /// Whether `pos` starts a unit (UIA ranges move between unit starts).
    fn is_boundary(&self, pos: usize, unit: Unit) -> bool {
        if pos == 0 || pos >= self.len() {
            return true;
        }
        match unit {
            Unit::Character => !(0xDC00..=0xDFFF).contains(&self.units[pos]),
            // A word starts where non-space follows space (trailing spaces belong to the word).
            Unit::Word => !self.is_space(pos) && self.is_space(pos - 1),
            Unit::Line => self.line_starts.contains(&pos),
            Unit::Document => false,
        }
    }

    /// The unit enclosing `pos`: `[start, end)`.
    pub fn enclosing(&self, pos: usize, unit: Unit) -> (usize, usize) {
        let pos = pos.min(self.len());
        if unit == Unit::Document {
            return (0, self.len());
        }
        if unit == Unit::Line {
            let (row, _) = self.row_col(pos);
            return (
                self.line_starts.get(row).copied().unwrap_or(0),
                self.line_end(row),
            );
        }
        let mut start = pos;
        while start > 0 && !self.is_boundary(start, unit) {
            start -= 1;
        }
        let mut end = (pos + 1).min(self.len());
        while end < self.len() && !self.is_boundary(end, unit) {
            end += 1;
        }
        (start, end.max(start))
    }

    /// Move `pos` across `count` unit boundaries (negative: backwards). Returns the new
    /// position and how many units it actually moved.
    pub fn move_by(&self, pos: usize, unit: Unit, count: i32) -> (usize, i32) {
        let mut pos = pos.min(self.len());
        let mut moved = 0;
        if unit == Unit::Document {
            let target = if count > 0 { self.len() } else { 0 };
            let moved = if count == 0 || target == pos {
                0
            } else {
                count.signum()
            };
            return (target, moved);
        }
        while moved != count {
            let next = if count > 0 {
                if pos >= self.len() {
                    break;
                }
                let mut p = pos + 1;
                while p < self.len() && !self.is_boundary(p, unit) {
                    p += 1;
                }
                p
            } else {
                if pos == 0 {
                    break;
                }
                let mut p = pos - 1;
                while p > 0 && !self.is_boundary(p, unit) {
                    p -= 1;
                }
                p
            };
            pos = next;
            moved += count.signum();
        }
        (pos, moved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> (Vec<u16>, Vec<usize>) {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut starts = vec![0];
        for (i, &u) in units.iter().enumerate() {
            if u == u16::from(b'\n') {
                starts.push(i + 1);
            }
        }
        (units, starts)
    }

    #[test]
    fn rows_and_lines() {
        let (u, l) = text("ab cd\nef\n");
        let t = Text {
            units: &u,
            line_starts: &l,
        };
        assert_eq!(t.row_col(0), (0, 0));
        assert_eq!(t.row_col(7), (1, 1));
        assert_eq!(t.enclosing(7, Unit::Line), (6, 9));
        assert_eq!(t.move_by(0, Unit::Line, 1), (6, 1));
        assert_eq!(t.move_by(6, Unit::Line, -5), (0, -1));
    }

    #[test]
    fn words_include_trailing_space() {
        let (u, l) = text("ab cd ef");
        let t = Text {
            units: &u,
            line_starts: &l,
        };
        assert_eq!(t.enclosing(1, Unit::Word), (0, 3));
        assert_eq!(t.move_by(0, Unit::Word, 2), (6, 2));
        assert_eq!(t.move_by(8, Unit::Word, -1), (6, -1));
    }

    #[test]
    fn characters_skip_surrogate_halves() {
        let (u, l) = text("a\u{1F600}b");
        let t = Text {
            units: &u,
            line_starts: &l,
        };
        assert_eq!(t.move_by(1, Unit::Character, 1), (3, 1));
        assert_eq!(t.enclosing(1, Unit::Character), (1, 3));
        assert_eq!(t.move_by(0, Unit::Document, 1), (4, 1));
    }
}
