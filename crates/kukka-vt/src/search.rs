//! Search over the screen and scrollback: literal text or a regular expression, smart case,
//! matching across soft-wrapped rows. Every match is kept in screen coordinates so all of
//! them can be highlighted. Output that arrives later is searched incrementally, and
//! matches follow the content when old scrollback is dropped.

use libghostty_vt::Terminal;
use libghostty_vt::fmt::Format;
use libghostty_vt::screen::{CellWide, Screen, TrackedGridRef};
use libghostty_vt::selection::{FormatOptions, Selection};
use libghostty_vt::terminal::{Point, PointCoordinate, PointSpace};
use regex::{Regex, RegexBuilder};

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchQuery {
    pub pattern: String,
    /// `pattern` is a regular expression (Rust `regex` syntax, linear time) rather than
    /// literal text.
    pub regex: bool,
    pub case: SearchCase,
}

impl SearchQuery {
    pub fn literal(text: impl Into<String>) -> Self {
        Self {
            pattern: text.into(),
            ..Self::default()
        }
    }

    pub fn regex(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            regex: true,
            ..Self::default()
        }
    }

    fn compile(&self) -> Result<Regex, regex::Error> {
        let source = if self.regex {
            self.pattern.clone()
        } else {
            regex::escape(&self.pattern)
        };
        let insensitive = match self.case {
            SearchCase::Smart => !self.pattern.chars().any(char::is_uppercase),
            SearchCase::Sensitive => false,
            SearchCase::Insensitive => true,
        };
        RegexBuilder::new(&source)
            .case_insensitive(insensitive)
            .size_limit(16 << 20)
            .build()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SearchCase {
    /// Case-insensitive unless the pattern contains an uppercase letter.
    #[default]
    Smart,
    Sensitive,
    Insensitive,
}

/// A match in screen coordinates (column, row counted from the oldest scrollback row),
/// both ends inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MatchSpan {
    pub(crate) start: (u16, u64),
    pub(crate) end: (u16, u64),
}

/// Matches beyond this many are counted as truncated and not kept.
const MAX_MATCHES: usize = 100_000;

pub(crate) struct SearchState {
    regex: Regex,
    /// Top to bottom.
    pub(crate) matches: Vec<MatchSpan>,
    pub(crate) selected: Option<usize>,
    pub(crate) truncated: bool,
    /// A tracked cell and the screen row it had when the matches were last adjusted;
    /// when old scrollback is dropped its row shrinks by the number of rows removed.
    anchor: Option<(TrackedGridRef, u64)>,
    /// First row of the last scanned logical line: output after it is scanned from here.
    resume_row: u64,
    /// The terminal generation, screen and width the matches describe.
    generation: u64,
    screen: Option<Screen>,
    cols: u16,
}

impl SearchState {
    pub(crate) fn new(query: &SearchQuery) -> Result<Self, regex::Error> {
        Ok(Self {
            regex: query.compile()?,
            matches: Vec::new(),
            selected: None,
            truncated: false,
            anchor: None,
            resume_row: 0,
            generation: u64::MAX,
            screen: None,
            cols: 0,
        })
    }

    /// Bring the matches up to date with the terminal at `generation`.
    pub(crate) fn sync(&mut self, term: &Terminal<'static, 'static>, generation: u64, cols: u16) {
        if self.generation == generation {
            return;
        }
        let screen = term.active_screen().ok();
        let incremental = self.screen == screen && self.cols == cols && self.follow_pruning();
        if incremental {
            self.scan(term, self.resume_row);
        } else {
            self.matches.clear();
            self.selected = None;
            self.truncated = false;
            self.scan(term, 0);
        }
        self.generation = generation;
        self.screen = screen;
        self.cols = cols;
    }

    /// Shift matches up by the rows dropped from the top of the scrollback since the last
    /// scan. Returns false when the anchor is gone and everything must be rescanned.
    fn follow_pruning(&mut self) -> bool {
        let Some((anchor, row)) = &mut self.anchor else {
            return false;
        };
        let Ok(Some(now)) = anchor.point(PointSpace::Screen) else {
            return false;
        };
        let now = u64::from(now.y);
        let shift = row.saturating_sub(now);
        *row = now;
        if shift > 0 {
            let before = self.matches.len();
            self.matches.retain(|m| m.start.1 >= shift);
            let dropped = before - self.matches.len();
            for m in &mut self.matches {
                m.start.1 -= shift;
                m.end.1 -= shift;
            }
            self.selected = self.selected.and_then(|i| i.checked_sub(dropped));
            self.resume_row = self.resume_row.saturating_sub(shift);
        }
        true
    }

    /// Search rows `from..` again, replacing the matches that started there.
    fn scan(&mut self, term: &Terminal<'static, 'static>, from: u64) {
        let keep = self.matches.partition_point(|m| m.start.1 < from);
        self.matches.truncate(keep);
        if self.selected.is_some_and(|i| i >= keep) {
            self.selected = None;
        }
        let Some(text) = rows_text(term, from) else {
            return;
        };
        let rows: Vec<&str> = text.split('\n').collect();
        let mut line = String::new();
        // (screen row, byte offset in `line`) for each row of the current logical line.
        let mut line_rows: Vec<(u64, usize)> = Vec::new();
        let mut last_line_start = from;
        let cols = term.cols().unwrap_or(self.cols);
        for (i, row_text) in rows.iter().enumerate() {
            let y = from + i as u64;
            if line_rows.is_empty() {
                last_line_start = y;
            }
            line_rows.push((y, line.len()));
            line.push_str(row_text);
            let continues = i + 1 < rows.len() && may_wrap(row_text, cols) && is_wrapped(term, y);
            if !continues {
                self.find(term, &line, &line_rows);
                line.clear();
                line_rows.clear();
            }
        }
        self.resume_row = last_line_start;
        self.anchor = term
            .track_grid_ref(Point::Screen(PointCoordinate {
                x: 0,
                y: u32::try_from(last_line_start).unwrap_or(u32::MAX),
            }))
            .ok()
            .map(|anchor| (anchor, last_line_start));
    }

    /// Record the matches in one logical line.
    fn find(&mut self, term: &Terminal<'static, 'static>, line: &str, rows: &[(u64, usize)]) {
        let mut cells = RowCells::default();
        for found in self.regex.find_iter(line) {
            if found.is_empty() {
                continue;
            }
            if self.matches.len() >= MAX_MATCHES {
                self.truncated = true;
                return;
            }
            let last = found.start()
                + line[found.range()]
                    .char_indices()
                    .last()
                    .map_or(0, |(i, _)| i);
            let start = locate(term, line, rows, found.start(), &mut cells).0;
            let end = locate(term, line, rows, last, &mut cells).1;
            self.matches.push(MatchSpan { start, end });
        }
    }

    /// The match after (`older` = false) or before the selected one, wrapping around.
    /// Without a selection, starts from the viewport: the last match at or above its bottom
    /// row going up, the first at or below its top row going down.
    pub(crate) fn select(
        &mut self,
        older: bool,
        viewport_top: u64,
        rows: u16,
    ) -> Option<MatchSpan> {
        let len = self.matches.len();
        if len == 0 {
            return None;
        }
        let index = match self.selected {
            Some(i) if older => (i + len - 1) % len,
            Some(i) => (i + 1) % len,
            None if older => {
                let bottom = viewport_top + u64::from(rows);
                self.matches
                    .partition_point(|m| m.start.1 < bottom)
                    .checked_sub(1)
                    .unwrap_or(len - 1)
            }
            None => {
                let first = self.matches.partition_point(|m| m.start.1 < viewport_top);
                if first < len { first } else { 0 }
            }
        };
        self.selected = Some(index);
        Some(self.matches[index])
    }

    /// Matches overlapping rows `top..top + rows`.
    pub(crate) fn visible(&self, top: u64, rows: u16) -> impl Iterator<Item = &MatchSpan> {
        let bottom = top + u64::from(rows);
        let mut first = self.matches.partition_point(|m| m.start.1 < top);
        // Multi-row matches may start above the viewport and end inside it.
        while first > 0 && self.matches[first - 1].end.1 >= top {
            first -= 1;
        }
        self.matches[first..]
            .iter()
            .take_while(move |m| m.start.1 < bottom)
            .filter(move |m| m.end.1 >= top)
    }

    pub(crate) fn selected_match(&self) -> Option<MatchSpan> {
        self.selected.map(|i| self.matches[i])
    }
}

/// Plain text of the screen from row `from` to the end, one line per row: blank cells
/// between text are spaces, trailing blank rows are omitted.
fn rows_text(term: &Terminal<'static, 'static>, from: u64) -> Option<String> {
    let total = u64::try_from(term.total_rows().ok()?).ok()?;
    let cols = term.cols().ok()?;
    if from >= total || cols == 0 {
        return None;
    }
    let row = |y: u64| u32::try_from(y).unwrap_or(u32::MAX);
    let start = term
        .grid_ref(Point::Screen(PointCoordinate { x: 0, y: row(from) }))
        .ok()?;
    let end = term
        .grid_ref(Point::Screen(PointCoordinate {
            x: cols - 1,
            y: row(total - 1),
        }))
        .ok()?;
    let selection = Selection::new(start, end, false);
    let options = FormatOptions::new()
        .with_emit_format(Format::Plain)
        .with_unwrap(false)
        .with_trim(false)
        .with_selection(&selection);
    let bytes = term.format_selection_alloc(None, options).ok()??;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Whether a row's text could continue on the next row. A soft-wrapped row has text in
/// its last cell, so an ASCII row shorter than the grid cannot be wrapped; this skips the
/// row lookup for nearly every row.
fn may_wrap(row_text: &str, cols: u16) -> bool {
    !row_text.is_ascii() || row_text.len() >= usize::from(cols)
}

fn is_wrapped(term: &Terminal<'static, 'static>, y: u64) -> bool {
    let Ok(y) = u32::try_from(y) else {
        return false;
    };
    term.grid_ref(Point::Screen(PointCoordinate { x: 0, y }))
        .and_then(|r| r.row())
        .and_then(|row| row.is_wrapped())
        .unwrap_or(false)
}

/// The cell (first and last column, screen row) holding byte `byte` of a logical line.
fn locate(
    term: &Terminal<'static, 'static>,
    line: &str,
    rows: &[(u64, usize)],
    byte: usize,
    cells: &mut RowCells,
) -> ((u16, u64), (u16, u64)) {
    let index = rows.partition_point(|&(_, start)| start <= byte) - 1;
    let (y, start) = rows[index];
    let end = rows.get(index + 1).map_or(line.len(), |&(_, next)| next);
    let row_text = &line[start..end];
    let offset = byte - start;
    let (first, last) = if row_text.is_ascii() {
        let col = u16::try_from(offset).unwrap_or(u16::MAX);
        (col, col)
    } else {
        cells.columns(term, y, offset)
    };
    ((first, y), (last, y))
}

/// Byte layout of the cells of one row in the formatter's text, for rows that are not
/// plain ASCII (wide characters, grapheme clusters).
#[derive(Default)]
struct RowCells {
    row: Option<u64>,
    /// (first byte, byte length, column, wide) per non-spacer cell.
    spans: Vec<(usize, usize, u16, bool)>,
}

impl RowCells {
    fn columns(&mut self, term: &Terminal<'static, 'static>, y: u64, byte: usize) -> (u16, u16) {
        if self.row != Some(y) {
            self.load(term, y);
        }
        let index = self
            .spans
            .partition_point(|&(start, ..)| start <= byte)
            .saturating_sub(1);
        match self.spans.get(index) {
            Some(&(_, _, col, wide)) => (col, col + u16::from(wide)),
            None => (0, 0),
        }
    }

    fn load(&mut self, term: &Terminal<'static, 'static>, y: u64) {
        self.row = Some(y);
        self.spans.clear();
        let (Ok(cols), Ok(y)) = (term.cols(), u32::try_from(y)) else {
            return;
        };
        let mut byte = 0;
        let mut graphemes = ['\0'; 32];
        for x in 0..cols {
            let Ok(grid_ref) = term.grid_ref(Point::Screen(PointCoordinate { x, y })) else {
                continue;
            };
            let Ok(cell) = grid_ref.cell() else { continue };
            let wide = match cell.wide() {
                Ok(CellWide::SpacerTail | CellWide::SpacerHead) => continue,
                Ok(CellWide::Wide) => true,
                _ => false,
            };
            // Blank cells are written as one space.
            let len = match grid_ref.graphemes(&mut graphemes) {
                Ok(n) if n > 0 && cell.has_text().unwrap_or(false) => {
                    graphemes[..n].iter().map(|c| c.len_utf8()).sum()
                }
                _ => 1,
            };
            self.spans.push((byte, len, x, wide));
            byte += len;
        }
    }
}
