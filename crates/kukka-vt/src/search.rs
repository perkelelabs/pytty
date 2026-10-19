//! Search over the screen and scrollback: literal text or a regular expression, smart case,
//! matching across soft-wrapped rows. Every match is kept (up to [`MAX_MATCHES`], the
//! newest) so all of them can be highlighted. Later output is searched incrementally:
//! scrollback rows never change, so only the active area and new rows are searched again,
//! and matches follow the content when old scrollback is dropped.

use libghostty_vt::fmt::Format;
use libghostty_vt::screen::{CellWide, Screen, TrackedGridRef};
use libghostty_vt::selection::{FormatOptions, Selection};
use libghostty_vt::terminal::{Mode, Point, PointCoordinate, PointSpace};
use libghostty_vt::{Terminal, ffi, unicode};
use regex::{Regex, RegexBuilder};
use std::collections::VecDeque;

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

impl MatchSpan {
    fn shifted(self, rows: impl Fn(u64) -> u64) -> Self {
        Self {
            start: (self.start.0, rows(self.start.1)),
            end: (self.end.0, rows(self.end.1)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchStatus {
    pub total_matches: usize,
    /// Index of the selected match, newest first (for "k of n").
    pub selected: Option<usize>,
    /// Caught up with the terminal as of now.
    pub complete: bool,
    /// There were more matches than are kept: `total_matches` are the newest ones.
    pub truncated: bool,
}

/// Only this many matches, the newest, are kept.
const MAX_MATCHES: usize = if cfg!(test) { 50 } else { 100_000 };

/// How far above the active area a rescan looks for the start of the logical line it
/// begins in.
const MAX_LOOKBACK_ROWS: u64 = 256;

pub(crate) struct SearchState {
    regex: Regex,
    matches: Matches,
    /// Rows dropped from the top of the scrollback since the search started. Counting
    /// rows from there keeps the matches valid as old scrollback goes.
    base: u64,
    /// A tracked cell and its row (from `base`); where it is now on the screen tells how
    /// many rows were dropped.
    anchor: Option<(TrackedGridRef, u64)>,
    /// First row (from `base`) of the last scanned logical line: output continuing it is
    /// scanned from here.
    resume_row: u64,
    /// The terminal generation, screen and width the matches describe.
    generation: u64,
    screen: Option<Screen>,
    cols: u16,
}

/// Matches top to bottom, rows counted from [`SearchState::base`] (screen row plus base).
#[derive(Default)]
struct Matches {
    spans: VecDeque<MatchSpan>,
    selected: Option<usize>,
    /// Older matches were dropped to stay within [`MAX_MATCHES`].
    truncated: bool,
}

impl Matches {
    /// Drop the oldest `count` matches.
    fn forget(&mut self, count: usize) {
        self.spans.drain(..count);
        self.selected = self.selected.and_then(|i| i.checked_sub(count));
    }

    /// Keep the newest [`MAX_MATCHES`].
    fn cap(&mut self) {
        let excess = self.spans.len().saturating_sub(MAX_MATCHES);
        if excess > 0 {
            self.forget(excess);
            self.truncated = true;
        }
    }

    /// Index of the first match starting at or below row `row`.
    fn first_from(&self, row: u64) -> usize {
        self.spans.partition_point(|m| m.start.1 < row)
    }
}

impl SearchState {
    pub(crate) fn new(query: &SearchQuery) -> Result<Self, regex::Error> {
        Ok(Self {
            regex: query.compile()?,
            matches: Matches::default(),
            base: 0,
            anchor: None,
            resume_row: 0,
            generation: u64::MAX,
            screen: None,
            cols: 0,
        })
    }

    pub(crate) fn status(&self) -> SearchStatus {
        let total = self.matches.spans.len();
        SearchStatus {
            total_matches: total,
            selected: self.matches.selected.map(|i| total - 1 - i),
            complete: true,
            truncated: self.matches.truncated,
        }
    }

    /// Bring the matches up to date with the terminal at `generation`. Rows in the
    /// scrollback never change, so only the active area, which programs rewrite in place,
    /// and the output after the last scanned line are searched again.
    pub(crate) fn sync(&mut self, term: &Terminal<'static, 'static>, generation: u64, cols: u16) {
        if self.generation == generation {
            return;
        }
        let screen = term.active_screen().ok();
        let incremental = self.screen == screen && self.cols == cols && self.follow_pruning();
        if incremental {
            let active_top = term
                .scrollback_rows()
                .map_or(0, |rows| u64::try_from(rows).unwrap_or(u64::MAX));
            let resume = self.resume_row.saturating_sub(self.base);
            self.scan(term, resume.min(line_start(term, active_top)));
        } else {
            self.matches = Matches::default();
            self.base = 0;
            self.scan(term, 0);
        }
        self.generation = generation;
        self.screen = screen;
        self.cols = cols;
    }

    /// Account for rows dropped from the top of the scrollback since the last scan.
    /// Returns false when the anchor is gone and everything must be searched again.
    fn follow_pruning(&mut self) -> bool {
        let Some((anchor, row)) = &self.anchor else {
            return false;
        };
        let Ok(Some(now)) = anchor.point(PointSpace::Screen) else {
            return false;
        };
        let Some(base) = row
            .checked_sub(u64::from(now.y))
            .filter(|&base| base >= self.base)
        else {
            return false;
        };
        self.base = base;
        self.matches.forget(self.matches.first_from(base));
        true
    }

    /// Search screen rows `from..` again, replacing the matches that started there. A
    /// selected match among them stays selected if it is found again.
    fn scan(&mut self, term: &Terminal<'static, 'static>, from: u64) {
        let matches = &mut self.matches;
        let keep = matches.first_from(from + self.base);
        let reselect = matches
            .selected
            .filter(|&i| i >= keep)
            .map(|i| matches.spans[i]);
        matches.spans.truncate(keep);
        if reselect.is_some() {
            matches.selected = None;
        }
        self.scan_rows(term, from);
        let matches = &mut self.matches;
        matches.cap();
        if let Some(old) = reselect {
            let key = |m: &MatchSpan| (m.start.1, m.start.0);
            let at = matches.spans.partition_point(|m| key(m) < key(&old));
            matches.selected = (matches.spans.get(at) == Some(&old)).then_some(at);
        }
    }

    fn scan_rows(&mut self, term: &Terminal<'static, 'static>, from: u64) {
        let Some(text) = rows_text(term, from) else {
            return;
        };
        let rows: Vec<&str> = text.split('\n').collect();
        let mut line = String::new();
        // (screen row, byte offset in `line`) for each row of the current logical line.
        let mut line_rows: Vec<(u64, usize)> = Vec::new();
        let mut last_line_start = from;
        let cols = term.cols().unwrap_or(self.cols);
        let mut cells = RowCells::new(term.mode(Mode::GRAPHEME_CLUSTER).unwrap_or(false));
        for (i, row_text) in rows.iter().enumerate() {
            let y = from + i as u64;
            if line_rows.is_empty() {
                last_line_start = y;
            }
            line_rows.push((y, line.len()));
            line.push_str(row_text);
            let continues = i + 1 < rows.len() && may_wrap(row_text, cols) && is_wrapped(term, y);
            if !continues {
                self.find(term, &line, &line_rows, &mut cells);
                line.clear();
                line_rows.clear();
            }
        }
        self.resume_row = last_line_start + self.base;
        self.anchor = point(term, 0, last_line_start)
            .and_then(|at| term.track_grid_ref(at).ok())
            .map(|anchor| (anchor, last_line_start + self.base));
    }

    /// Record the matches in one logical line.
    fn find(
        &mut self,
        term: &Terminal<'static, 'static>,
        line: &str,
        rows: &[(u64, usize)],
        cells: &mut RowCells,
    ) {
        let base = self.base;
        for found in self.regex.find_iter(line) {
            if found.is_empty() {
                continue;
            }
            let last = found.start()
                + line[found.range()]
                    .char_indices()
                    .last()
                    .map_or(0, |(i, _)| i);
            let start = locate(term, line, rows, found.start(), cells).0;
            let end = locate(term, line, rows, last, cells).1;
            let spans = &mut self.matches.spans;
            spans.push_back(MatchSpan { start, end }.shifted(|row| row + base));
            // Bounds memory while a search with very many matches runs.
            if spans.len() >= 2 * MAX_MATCHES {
                self.matches.cap();
            }
        }
    }

    /// The match after (`older` = false) or before the selected one, wrapping around.
    /// Without a selection, starts from the viewport (screen row `viewport_top`): the
    /// last match at or above its bottom row going up, the first at or below its top row
    /// going down.
    pub(crate) fn select(
        &mut self,
        older: bool,
        viewport_top: u64,
        rows: u16,
    ) -> Option<MatchSpan> {
        let len = self.matches.spans.len();
        if len == 0 {
            return None;
        }
        let top = viewport_top + self.base;
        let index = match self.matches.selected {
            Some(i) if older => (i + len - 1) % len,
            Some(i) => (i + 1) % len,
            None if older => self
                .matches
                .first_from(top + u64::from(rows))
                .checked_sub(1)
                .unwrap_or(len - 1),
            None => Some(self.matches.first_from(top))
                .filter(|&first| first < len)
                .unwrap_or(0),
        };
        self.matches.selected = Some(index);
        self.selected_match()
    }

    /// Matches overlapping screen rows `top..top + rows`, in screen coordinates.
    pub(crate) fn visible(&self, top: u64, rows: u16) -> impl Iterator<Item = MatchSpan> {
        let base = self.base;
        let top = top + base;
        let bottom = top + u64::from(rows);
        let spans = &self.matches.spans;
        let mut first = self.matches.first_from(top);
        // Multi-row matches may start above the viewport and end inside it.
        while first > 0 && spans[first - 1].end.1 >= top {
            first -= 1;
        }
        spans
            .range(first..)
            .take_while(move |m| m.start.1 < bottom)
            .filter(move |m| m.end.1 >= top)
            .map(move |m| m.shifted(|row| row - base))
    }

    /// The selected match in screen coordinates.
    pub(crate) fn selected_match(&self) -> Option<MatchSpan> {
        let base = self.base;
        self.matches
            .selected
            .map(|i| self.matches.spans[i].shifted(|row| row - base))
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
    let start = term.grid_ref(point(term, 0, from)?).ok()?;
    let end = term.grid_ref(point(term, cols - 1, total - 1)?).ok()?;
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
fn may_wrap(row_text: &str, cols: u16) -> bool {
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
fn line_start(term: &Terminal<'static, 'static>, y: u64) -> u64 {
    let mut start = y;
    while start > 0 && y - start < MAX_LOOKBACK_ROWS && is_wrapped(term, start - 1) {
        start -= 1;
    }
    start
}

fn is_wrapped(term: &Terminal<'static, 'static>, y: u64) -> bool {
    point(term, 0, y)
        .and_then(|at| term.grid_ref(at).ok())
        .and_then(|cell| cell.row().ok())
        .and_then(|row| row.is_wrapped().ok())
        .unwrap_or(false)
}

/// Column `x` of screen row `y`. Rows in the active area are addressed from its top:
/// resolving a screen row walks the scrollback from its oldest row, which is slow deep in
/// a long history.
fn point(term: &Terminal<'static, 'static>, x: u16, y: u64) -> Option<Point> {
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
        cells.columns(term, y, row_text, offset)
    };
    ((first, y), (last, y))
}

/// Where the cells of a row sit in the formatter's text, for rows that are not plain ASCII
/// (wide characters, grapheme clusters). The layout is predicted from the text with the
/// terminal's own width rules and checked against the terminal at each cell a match
/// touches. Reading every cell is only the fallback: a lookup deep in the scrollback walks
/// it from its oldest row.
struct RowCells {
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
    fn new(clusters: bool) -> Self {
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
    fn columns(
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
                let text = rows_text(&term, 0).unwrap();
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

    /// Past the cap the oldest matches go: the newest output matters most.
    #[test]
    fn keeps_the_newest_matches() {
        let lines = 3 * MAX_MATCHES;
        let mut term = Terminal::new(8, 4).unwrap();
        term.set_scrollback_max_bytes(None).unwrap();
        for i in 0..lines {
            term.vt_write(format!("x{i}\r\n").as_bytes());
        }
        let mut state = SearchState::new(&SearchQuery::literal("x")).unwrap();
        state.sync(&term, 0, 8);
        let status = state.status();
        assert_eq!(
            (status.total_matches, status.truncated),
            (MAX_MATCHES, true)
        );
        let rows = |m: Option<&MatchSpan>| m.map(|m| m.start.1);
        assert_eq!(
            rows(state.matches.spans.front()),
            Some((lines - MAX_MATCHES) as u64)
        );
        assert_eq!(rows(state.matches.spans.back()), Some(lines as u64 - 1));
    }

    /// A row printed under other width rules is read from the terminal instead.
    #[test]
    fn reads_rows_the_prediction_misses() {
        let mut term = terminal(true, "\u{2764}\u{fe0f}x".as_bytes());
        term.vt_write(b"\x1b[?2027l");
        let text = rows_text(&term, 0).unwrap();
        let mut cells = RowCells::new(false);
        assert_eq!(
            cells.columns(&term, 0, &text, text.find('x').unwrap()),
            (2, 2)
        );
        assert!(cells.exact);
    }
}
