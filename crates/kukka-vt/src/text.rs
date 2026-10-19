//! The screen as text: rows and logical lines (soft-wrapped rows joined) as the formatter
//! writes them, and the way back from bytes of that text to cells. Shared by search and by
//! the queries that match text under the pointer.

use std::ops::Range;

use libghostty_vt::fmt::Format;
use libghostty_vt::screen::CellWide;
use libghostty_vt::selection::{FormatOptions, Selection};
use libghostty_vt::terminal::{Point, PointCoordinate};
use libghostty_vt::{Terminal, ffi, unicode};

/// How far above a row the start of the logical line holding it is looked for.
pub(crate) const MAX_LOOKBACK_ROWS: u64 = 256;

/// A cell by its place in the whole screen: column, and row counted from the oldest
/// scrollback row. Unlike viewport positions these stay put while the viewport scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScreenPoint {
    pub row: u64,
    pub col: u16,
}

impl ScreenPoint {
    pub const fn new(col: u16, row: u64) -> Self {
        Self { row, col }
    }
}

/// A logical line of the screen (soft-wrapped rows joined) as text, for matching what the
/// terminal shows; it remembers where each row starts to find the cells of its bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineText {
    text: String,
    /// (screen row, byte offset in `text`) per row.
    rows: Vec<(u64, usize)>,
}

impl LineText {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn push_row(&mut self, y: u64, row_text: &str) {
        self.rows.push((y, self.text.len()));
        self.text.push_str(row_text);
    }

    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.rows.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The first and the last screen row of the line.
    pub(crate) fn row_span(&self) -> Option<(u64, u64)> {
        Some((self.rows.first()?.0, self.rows.last()?.0))
    }

    /// Each row: its screen row and text.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (u64, &str)> {
        self.rows.iter().enumerate().map(|(i, &(y, start))| {
            let end = self
                .rows
                .get(i + 1)
                .map_or(self.text.len(), |&(_, next)| next);
            (y, &self.text[start..end])
        })
    }

    /// The row holding byte `byte`: its screen row, text and first byte.
    fn row_of(&self, byte: usize) -> (u64, &str, usize) {
        let index = self.rows.partition_point(|&(_, start)| start <= byte) - 1;
        let (y, start) = self.rows[index];
        let end = self
            .rows
            .get(index + 1)
            .map_or(self.text.len(), |&(_, next)| next);
        (y, &self.text[start..end], start)
    }

    /// The cell holding byte `byte`: its first and last column (a wide character takes two).
    fn locate(
        &self,
        term: &Terminal<'static, 'static>,
        byte: usize,
        cells: &mut RowCells,
    ) -> (ScreenPoint, ScreenPoint) {
        let (y, row_text, start) = self.row_of(byte);
        let offset = byte - start;
        let (first, last) = if row_text.is_ascii() {
            let col = u16::try_from(offset).unwrap_or(u16::MAX);
            (col, col)
        } else {
            cells.columns(term, y, row_text, offset)
        };
        (ScreenPoint::new(first, y), ScreenPoint::new(last, y))
    }

    /// The cells bytes `range` (not empty) cover: the first and the last.
    pub(crate) fn span(
        &self,
        term: &Terminal<'static, 'static>,
        range: Range<usize>,
        cells: &mut RowCells,
    ) -> (ScreenPoint, ScreenPoint) {
        let last = range.start
            + self.text[range.clone()]
                .char_indices()
                .last()
                .map_or(0, |(i, _)| i);
        (
            self.locate(term, range.start, cells).0,
            self.locate(term, last, cells).1,
        )
    }

    /// The cell holding byte `byte` (for a wide character, its first column).
    pub(crate) fn cell_of(
        &self,
        term: &Terminal<'static, 'static>,
        byte: usize,
        cells: &mut RowCells,
    ) -> ScreenPoint {
        self.locate(term, byte, cells).0
    }

    /// [`LineText::byte_at`], or past the end of the row's text the byte after it.
    pub(crate) fn byte_at_or_end(
        &self,
        term: &Terminal<'static, 'static>,
        y: u64,
        col: u16,
        cells: &mut RowCells,
    ) -> Option<usize> {
        self.byte_at(term, y, col, cells).or_else(|| {
            let index = self.rows.iter().position(|&(row, _)| row == y)?;
            Some(
                self.rows
                    .get(index + 1)
                    .map_or(self.text.len(), |&(_, next)| next),
            )
        })
    }

    /// Byte offset of the text in the cell at column `col` of screen row `y`; `None` past
    /// the end of that row's text or outside the line.
    pub(crate) fn byte_at(
        &self,
        term: &Terminal<'static, 'static>,
        y: u64,
        col: u16,
        cells: &mut RowCells,
    ) -> Option<usize> {
        let index = self.rows.iter().position(|&(row, _)| row == y)?;
        let start = self.rows[index].1;
        let end = self
            .rows
            .get(index + 1)
            .map_or(self.text.len(), |&(_, next)| next);
        let row_text = &self.text[start..end];
        let offset = if row_text.is_ascii() {
            Some(usize::from(col)).filter(|&col| col < row_text.len())
        } else {
            cells.cell_at(term, y, row_text, col).map(|cell| cell.start)
        };
        offset.map(|offset| start + offset)
    }
}

/// The logical line through screen row `y`: from its first row (at most
/// [`MAX_LOOKBACK_ROWS`] up) to its last.
pub(crate) fn line_through(term: &Terminal<'static, 'static>, y: u64) -> Option<LineText> {
    let total = u64::try_from(term.total_rows().ok()?).ok()?;
    let first = line_start(term, y);
    let mut last = y;
    while last + 1 < total && last - first < 2 * MAX_LOOKBACK_ROWS && is_wrapped(term, last) {
        last += 1;
    }
    let text = rows_text(term, first..last + 1)?;
    let mut line = LineText::default();
    for (i, row_text) in text.split('\n').enumerate() {
        line.push_row(first + i as u64, row_text);
    }
    Some(line)
}

/// A [`RowCells`] for the terminal's current width rules.
pub(crate) fn row_cells(term: &Terminal<'static, 'static>) -> RowCells {
    RowCells::new(
        term.mode(libghostty_vt::terminal::Mode::GRAPHEME_CLUSTER)
            .unwrap_or(false),
    )
}

/// Plain text of screen rows `rows` (ending at the bottom of the screen at most), one line
/// per row: blank cells between text are spaces, trailing blank rows are omitted.
pub(crate) fn rows_text(term: &Terminal<'static, 'static>, rows: Range<u64>) -> Option<String> {
    let total = u64::try_from(term.total_rows().ok()?).ok()?;
    let cols = term.cols().ok()?;
    let end = rows.end.min(total);
    if rows.start >= end || cols == 0 {
        return None;
    }
    let start = term.grid_ref(point(term, 0, rows.start)?).ok()?;
    let end = term.grid_ref(point(term, cols - 1, end - 1)?).ok()?;
    let selection = Selection::new(start, end, false);
    let options = FormatOptions::new()
        .with_emit_format(Format::Plain)
        .with_unwrap(false)
        .with_trim(false)
        .with_selection(&selection);
    let bytes = term.format_selection_alloc(None, options).ok()??;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Whether a row's text could continue on the next row. A soft-wrapped row is full: it has
/// text up to its last cell, or up to the cell before when a wide character did not fit
/// (the formatter writes that spacer as nothing). Bounding the width from the text skips
/// the row lookup for nearly every row.
pub(crate) fn may_wrap(row_text: &str, cols: u16) -> bool {
    max_width(row_text) + 1 >= usize::from(cols)
}

/// The most columns a row's text can take: wide characters take two, and a zero-width
/// character can at most widen its cluster by one.
fn max_width(row_text: &str) -> usize {
    if row_text.is_ascii() {
        return row_text.len();
    }
    row_text
        .chars()
        .map(|c| usize::from(char_width(c).max(1)))
        .sum()
}

fn char_width(c: char) -> u8 {
    if c.is_ascii() {
        1
    } else {
        unicode::codepoint_width(c)
    }
}

/// The first row of the logical line holding row `y`, looking at most
/// [`MAX_LOOKBACK_ROWS`] up.
pub(crate) fn line_start(term: &Terminal<'static, 'static>, y: u64) -> u64 {
    let mut start = y;
    while start > 0 && y - start < MAX_LOOKBACK_ROWS && is_wrapped(term, start - 1) {
        start -= 1;
    }
    start
}

/// The last row of the logical line holding row `y`, looking at most
/// [`MAX_LOOKBACK_ROWS`] down.
pub(crate) fn line_end(term: &Terminal<'static, 'static>, y: u64) -> u64 {
    let total = term
        .total_rows()
        .ok()
        .and_then(|total| u64::try_from(total).ok())
        .unwrap_or(0);
    let mut end = y;
    while end + 1 < total && end - y < MAX_LOOKBACK_ROWS && is_wrapped(term, end) {
        end += 1;
    }
    end
}

/// Whether the cell at column `x` of row `y` is the right half of a wide character.
pub(crate) fn is_wide_tail(term: &Terminal<'static, 'static>, x: u16, y: u64) -> bool {
    point(term, x, y)
        .and_then(|at| term.grid_ref(at).ok())
        .and_then(|cell| cell.cell().ok())
        .is_some_and(|cell| matches!(cell.wide(), Ok(CellWide::SpacerTail)))
}

pub(crate) fn is_wrapped(term: &Terminal<'static, 'static>, y: u64) -> bool {
    point(term, 0, y)
        .and_then(|at| term.grid_ref(at).ok())
        .and_then(|cell| cell.row().ok())
        .and_then(|row| row.is_wrapped().ok())
        .unwrap_or(false)
}

/// Column `x` of screen row `y`. Rows in the active area are addressed from its top:
/// resolving a screen row walks the scrollback from its oldest row, which is slow deep in
/// a long history.
pub(crate) fn point(term: &Terminal<'static, 'static>, x: u16, y: u64) -> Option<Point> {
    let active_top = u64::try_from(term.scrollback_rows().ok()?).ok()?;
    Some(match y.checked_sub(active_top) {
        Some(row) => Point::Active(PointCoordinate {
            x,
            y: u32::try_from(row).ok()?,
        }),
        None => Point::Screen(PointCoordinate {
            x,
            y: u32::try_from(y).ok()?,
        }),
    })
}

/// Where the cells of a row sit in the formatter's text, for rows that are not plain ASCII
/// (wide characters, grapheme clusters). The layout is predicted from the text with the
/// terminal's own width rules and checked against the terminal at each cell a match
/// touches. Reading every cell is only the fallback: a lookup deep in the scrollback walks
/// it from its oldest row.
pub(crate) struct RowCells {
    /// Rows are laid out in grapheme clusters (mode 2027).
    clusters: bool,
    row: Option<u64>,
    /// (first byte, column, width) per cell, left to right.
    cells: Vec<(usize, u16, u8)>,
    /// `cells` was read from the terminal rather than predicted.
    exact: bool,
    codepoints: Vec<u32>,
    text: Vec<char>,
}

impl RowCells {
    pub(crate) fn new(clusters: bool) -> Self {
        Self {
            clusters,
            row: None,
            cells: Vec::new(),
            exact: false,
            codepoints: Vec::new(),
            text: Vec::new(),
        }
    }

    /// First and last column of the cell holding byte `byte` of row `y`, whose text is
    /// `text`.
    pub(crate) fn columns(
        &mut self,
        term: &Terminal<'static, 'static>,
        y: u64,
        text: &str,
        byte: usize,
    ) -> (u16, u16) {
        if self.row != Some(y) {
            self.row = Some(y);
            self.predict(text);
        }
        let mut index = self.index(byte);
        if !self.exact && !self.check(term, y, text, index) {
            self.load(term, y);
            index = self.index(byte);
        }
        self.cells
            .get(index)
            .map_or((0, 0), |&(_, col, width)| (col, col + u16::from(width) - 1))
    }

    /// The bytes (in `text`, the text of row `y`) of the cell covering column `col`; `None`
    /// past the end of the text.
    pub(crate) fn cell_at(
        &mut self,
        term: &Terminal<'static, 'static>,
        y: u64,
        text: &str,
        col: u16,
    ) -> Option<Range<usize>> {
        if self.row != Some(y) {
            self.row = Some(y);
            self.predict(text);
        }
        let covering = |cells: &[(usize, u16, u8)]| {
            cells
                .iter()
                .position(|&(_, start, width)| start <= col && col < start + u16::from(width))
        };
        let mut index = covering(&self.cells);
        if !self.exact && index.is_none_or(|i| !self.check(term, y, text, i)) {
            self.load(term, y);
            index = covering(&self.cells);
        }
        let index = index?;
        let start = self.cells[index].0;
        let end = self
            .cells
            .get(index + 1)
            .map_or(text.len(), |&(next, ..)| next)
            .min(text.len());
        (start < text.len()).then_some(start..end)
    }

    fn index(&self, byte: usize) -> usize {
        self.cells
            .partition_point(|&(start, ..)| start <= byte)
            .saturating_sub(1)
    }

    /// Lay `text` out the way the terminal prints it: a zero-width character or cluster
    /// joins the cell before it.
    fn predict(&mut self, text: &str) {
        self.exact = false;
        self.cells.clear();
        let mut col = 0;
        if !self.clusters {
            for (byte, c) in text.char_indices() {
                push_cell(&mut self.cells, &mut col, byte, char_width(c));
            }
            return;
        }
        self.codepoints.clear();
        self.codepoints.extend(text.chars().map(u32::from));
        let (mut byte, mut i) = (0, 0);
        while i < self.codepoints.len() {
            let rest = &self.codepoints[i..];
            let mut width = 0;
            // SAFETY: the pointer and length describe the live slice `rest`, which the
            // function only reads, and `width` is a valid place for its output.
            let consumed = unsafe {
                ffi::ghostty_unicode_grapheme_width(rest.as_ptr(), rest.len(), &raw mut width)
            }
            .clamp(1, rest.len());
            push_cell(&mut self.cells, &mut col, byte, width);
            byte += text[byte..]
                .chars()
                .take(consumed)
                .map(char::len_utf8)
                .sum::<usize>();
            i += consumed;
        }
    }

    /// Whether the terminal has cell `index` where it was predicted: same column, width
    /// and text.
    fn check(
        &mut self,
        term: &Terminal<'static, 'static>,
        y: u64,
        text: &str,
        index: usize,
    ) -> bool {
        let Some(&(start, col, width)) = self.cells.get(index) else {
            return false;
        };
        let end = self
            .cells
            .get(index + 1)
            .map_or(text.len(), |&(next, ..)| next);
        read_cell(term, col, y, &mut self.text) == Some(width)
            && self.text.iter().copied().eq(text[start..end].chars())
    }

    /// Read the layout of row `y` from the terminal, cell by cell.
    fn load(&mut self, term: &Terminal<'static, 'static>, y: u64) {
        self.exact = true;
        self.cells.clear();
        let mut byte = 0;
        for x in 0..term.cols().unwrap_or(0) {
            if let Some(width) = read_cell(term, x, y, &mut self.text) {
                self.cells.push((byte, x, width));
                byte += self.text.iter().map(|c| c.len_utf8()).sum::<usize>();
            }
        }
    }
}

fn push_cell(cells: &mut Vec<(usize, u16, u8)>, col: &mut u16, byte: usize, width: u8) {
    if width == 0 && !cells.is_empty() {
        return;
    }
    let width = width.max(1);
    cells.push((byte, *col, width));
    *col = col.saturating_add(u16::from(width));
}

/// The width of the cell at column `x` of row `y`, with its text as the formatter writes
/// it (a blank cell is one space) left in `text`. `None` for spacers.
fn read_cell(
    term: &Terminal<'static, 'static>,
    x: u16,
    y: u64,
    text: &mut Vec<char>,
) -> Option<u8> {
    let grid_ref = term.grid_ref(point(term, x, y)?).ok()?;
    let cell = grid_ref.cell().ok()?;
    let width = match cell.wide().ok()? {
        CellWide::Narrow => 1,
        CellWide::Wide => 2,
        CellWide::SpacerTail | CellWide::SpacerHead => return None,
    };
    text.clear();
    if cell.has_text().unwrap_or(false) {
        text.resize(8, '\0');
        loop {
            match grid_ref.graphemes(text) {
                Ok(n) => break text.truncate(n),
                Err(libghostty_vt::Error::OutOfSpace { required }) if required > text.len() => {
                    text.resize(required, '\0');
                }
                Err(_) => return None,
            }
        }
    }
    if text.is_empty() {
        text.push(' ');
    }
    Some(width)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(clusters: bool, bytes: &[u8]) -> Terminal<'static, 'static> {
        let mut term = Terminal::new(8, 4).unwrap();
        if clusters {
            term.vt_write(b"\x1b[?2027h");
        }
        term.vt_write(bytes);
        term
    }

    /// The predicted layout is the one the terminal printed, with grapheme clustering on and
    /// off: blanks, wide characters (also one that wrapped), combining marks, emoji
    /// sequences, flags.
    #[test]
    fn predicts_printed_layout() {
        let samples = [
            "a\x1b[3Cb  \r\n  x",
            "abcdefg\u{65e5}xy",
            "e\u{301}\u{65e5}\u{2764}\u{fe0f}z",
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}k\tq",
            "x\u{1f1eb}\u{1f1ee}y\u{1f44d}\u{1f3fd}",
            "\x1b[5Gab\x1b[1G\u{65e5}",
            "\u{915}\u{94d}\u{937}a\u{e01}\u{e33}b",
        ];
        for clusters in [false, true] {
            for sample in samples {
                let term = terminal(clusters, sample.as_bytes());
                let text = rows_text(&term, 0..u64::MAX).unwrap();
                for (y, row) in text.split('\n').enumerate() {
                    let mut predicted = RowCells::new(clusters);
                    predicted.predict(row);
                    let mut exact = RowCells::new(clusters);
                    exact.load(&term, y as u64);
                    exact.cells.retain(|&(byte, ..)| byte < row.len());
                    assert_eq!(
                        predicted.cells, exact.cells,
                        "{sample:?} row {y}, clusters {clusters}"
                    );
                }
            }
        }
    }

    /// A row printed under other width rules is read from the terminal instead.
    #[test]
    fn reads_rows_the_prediction_misses() {
        let mut term = terminal(true, "\u{2764}\u{fe0f}x".as_bytes());
        term.vt_write(b"\x1b[?2027l");
        let text = rows_text(&term, 0..u64::MAX).unwrap();
        let mut cells = RowCells::new(false);
        assert_eq!(
            cells.columns(&term, 0, &text, text.find('x').unwrap()),
            (2, 2)
        );
        assert!(cells.exact);
    }
}
