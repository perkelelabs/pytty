//! Search over the screen and scrollback: literal text or a regular expression, smart case,
//! matching across soft-wrapped rows. Every match is kept (up to [`MAX_MATCHES`], the
//! newest) so all of them can be highlighted.
//!
//! The work stays off the hot path. A sync, which frames and status calls do, searches only
//! the rows that can have changed: the active area, which programs rewrite in place, and
//! new output. Scrollback rows never change, so the history above is searched once, in
//! chunks of [`HISTORY_CHUNK_ROWS`] by [`SearchState::step`], which the session runs on a
//! worker thread. Matches follow the content when old scrollback is dropped.

use std::collections::VecDeque;
use std::ops::Range;

use libghostty_vt::Terminal;
use libghostty_vt::screen::{Screen, TrackedGridRef};
use libghostty_vt::terminal::PointSpace;
use regex::{Match, Regex, RegexBuilder};

use crate::GridSize;
use crate::text::{
    LineText, RowCells, ScreenPoint, is_wrapped, line_start, line_through, may_wrap, point,
    row_cells, rows_text,
};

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

    /// Check the pattern: [`Error::InvalidPattern`] if it is not a valid regular expression.
    pub fn validate(&self) -> crate::Result<()> {
        self.compile().map(drop)
    }

    fn compile(&self) -> crate::Result<Regex> {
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
            .map_err(|err| crate::Error::InvalidPattern(err.to_string()))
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

/// A match in screen coordinates, both ends inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MatchSpan {
    pub(crate) start: ScreenPoint,
    pub(crate) end: ScreenPoint,
}

impl MatchSpan {
    fn shifted(self, rows: impl Fn(u64) -> u64) -> Self {
        let shift = |p: ScreenPoint| ScreenPoint::new(p.col, rows(p.row));
        Self {
            start: shift(self.start),
            end: shift(self.end),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchStatus {
    pub total_matches: usize,
    /// Index of the selected match, newest first (for "k of n").
    pub selected: Option<usize>,
    /// The whole scrollback has been searched; while false, older matches are still being
    /// found in the background and `total_matches` grows.
    pub complete: bool,
    /// There were more matches than are kept: `total_matches` are the newest ones.
    pub truncated: bool,
}

/// A match in its line, for lists of results (Find Globally).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MatchPreview {
    /// The logical line around the match (soft wraps joined), cut to some context on each
    /// side.
    pub text: String,
    /// The match within `text`, in bytes.
    pub range: Range<usize>,
}

/// The find panel over the top right corner of a pane (ADR 0003), in device pixels from the
/// top left corner of the pane's surface: it hides what is right of `left` and above
/// `bottom`. Find next and previous scroll the selected match clear of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchCover {
    pub left: u32,
    pub bottom: u32,
}

impl SearchCover {
    /// The cells that it hides in a grid of `size`, also those that it hides in part.
    pub(crate) fn cells(self, size: GridSize) -> CoveredCells {
        if size.cell_width == 0 || size.cell_height == 0 {
            return CoveredCells::default();
        }
        let first_col = self.left.saturating_sub(size.padding_x) / size.cell_width;
        let rows = self
            .bottom
            .saturating_sub(size.padding_y)
            .div_ceil(size.cell_height);
        CoveredCells {
            rows: u16::try_from(rows).unwrap_or(u16::MAX).min(size.rows),
            cols: size
                .cols
                .saturating_sub(u16::try_from(first_col).unwrap_or(u16::MAX)),
        }
    }
}

/// A block of cells at the top right of the viewport: `rows` rows from the top, `cols`
/// columns from the right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CoveredCells {
    pub(crate) rows: u16,
    pub(crate) cols: u16,
}

impl CoveredCells {
    /// Whether a cell of `span` is under the block, with the viewport from screen row `top`
    /// in a grid `cols` wide.
    pub(crate) fn hides(self, span: MatchSpan, top: u64, cols: u16) -> bool {
        if self.rows == 0 || self.cols == 0 {
            return false;
        }
        let first_col = cols.saturating_sub(self.cols);
        let rows = span.start.row.max(top)..=span.end.row.min(top + u64::from(self.rows) - 1);
        // Only the last row of a match can end left of the block.
        rows.into_iter()
            .any(|row| row < span.end.row || span.end.col >= first_col)
    }
}

/// The viewport top (a screen row) that shows `span` clear of `covered`, or `None` when the
/// viewport from `top`, `rows` rows high in a grid `cols` wide, shows it so already. A
/// match out of view comes to the middle, a match under the block to the row below it.
/// Near the top of the scrollback the result is 0, and the match can stay under the block.
pub(crate) fn reveal_top(
    span: MatchSpan,
    top: u64,
    rows: u16,
    cols: u16,
    covered: CoveredCells,
) -> Option<u64> {
    let in_view = span.start.row >= top && span.end.row < top + u64::from(rows);
    if in_view && !covered.hides(span, top, cols) {
        return None;
    }
    let at = if in_view {
        covered.rows
    } else {
        (rows / 2).max(covered.rows)
    };
    Some(
        span.start
            .row
            .saturating_sub(u64::from(at.min(rows.saturating_sub(1)))),
    )
}

/// Only this many matches, the newest, are kept.
const MAX_MATCHES: usize = if cfg!(test) { 50 } else { 100_000 };

/// History rows searched per background step: about a millisecond under the terminal lock.
pub(crate) const HISTORY_CHUNK_ROWS: u64 = 2_000;

/// When more rows than this changed since the last sync (a flood of output while nothing
/// rendered), the search starts over: the active area now, the rest in the background.
const MAX_SYNC_ROWS: u64 = 10_000;

/// Characters of context on each side of a match in a [`MatchPreview`].
const PREVIEW_CONTEXT: usize = 40;

pub(crate) struct SearchState {
    regex: Regex,
    matches: Matches,
    /// Rows dropped from the top of the scrollback since the search started. Counting
    /// rows from there keeps the matches valid as old scrollback goes.
    base: u64,
    /// A tracked cell and its row (from `base`); where it is now on the screen tells how
    /// many rows were dropped.
    anchor: Option<(TrackedGridRef, u64)>,
    /// First row (from `base`) of the last searched logical line: output continuing it is
    /// searched from here.
    resume_row: u64,
    /// Rows from here (counted from `base`) down are searched; the history above is still
    /// to be searched by [`SearchState::step`].
    searched_top: u64,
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

    /// Add matches older than all others, as many as fit under the cap.
    fn prepend(&mut self, older: Vec<MatchSpan>) {
        let room = MAX_MATCHES.saturating_sub(self.spans.len());
        let skip = older.len().saturating_sub(room);
        if skip > 0 {
            self.truncated = true;
        }
        let added = older.len() - skip;
        for span in older.into_iter().skip(skip).rev() {
            self.spans.push_front(span);
        }
        self.selected = self.selected.map(|i| i + added);
    }

    /// Index of the first match starting at or below row `row`.
    fn first_from(&self, row: u64) -> usize {
        self.spans.partition_point(|m| m.start.row < row)
    }
}

impl SearchState {
    pub(crate) fn new(query: &SearchQuery) -> crate::Result<Self> {
        Ok(Self {
            regex: query.compile()?,
            matches: Matches::default(),
            base: 0,
            anchor: None,
            resume_row: 0,
            searched_top: u64::MAX,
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
            complete: !self.pending(),
            truncated: self.matches.truncated,
        }
    }

    /// History above the searched rows is left to [`SearchState::step`]. Once matches were
    /// dropped for the cap, older ones would be dropped too.
    pub(crate) fn pending(&self) -> bool {
        self.searched_top > self.base && !self.matches.truncated
    }

    /// Bring the matches up to date with the terminal at `generation`: search the rows that
    /// can have changed since the last sync.
    pub(crate) fn sync(&mut self, term: &Terminal<'static, 'static>, generation: u64, cols: u16) {
        if self.generation == generation {
            return;
        }
        let screen = term.active_screen().ok();
        let total = term
            .total_rows()
            .map_or(0, |rows| u64::try_from(rows).unwrap_or(u64::MAX));
        let active_top = line_start(
            term,
            term.scrollback_rows()
                .map_or(0, |rows| u64::try_from(rows).unwrap_or(u64::MAX)),
        );
        let same = self.screen == screen && self.cols == cols && self.follow_pruning();
        let from = self.resume_row.saturating_sub(self.base).min(active_top);
        let from = if same && total.saturating_sub(from) <= MAX_SYNC_ROWS {
            from
        } else {
            // The layout changed (reflow, other screen) or too much is new.
            self.matches = Matches::default();
            self.base = 0;
            self.searched_top = u64::MAX;
            active_top
        };
        self.scan(term, from);
        self.searched_top = self.searched_top.min(from + self.base);
        self.generation = generation;
        self.screen = screen;
        self.cols = cols;
    }

    /// Account for rows dropped from the top of the scrollback since the last sync.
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
        let keep = self.matches.first_from(from + self.base);
        let reselect = self
            .matches
            .selected
            .filter(|&i| i >= keep)
            .map(|i| self.matches.spans[i]);
        self.matches.spans.truncate(keep);
        if reselect.is_some() {
            self.matches.selected = None;
        }
        let mut found = Vec::new();
        let (last_line, dropped) = self.find_rows(term, from..u64::MAX, &mut found);
        self.matches.spans.extend(found);
        self.matches.truncated |= dropped;
        self.matches.cap();
        self.resume_row = last_line + self.base;
        self.anchor = point(term, 0, last_line)
            .and_then(|at| term.track_grid_ref(at).ok())
            .map(|anchor| (anchor, last_line + self.base));
        if let Some(old) = reselect {
            let at = self.matches.spans.partition_point(|m| m.start < old.start);
            self.matches.selected = (self.matches.spans.get(at) == Some(&old)).then_some(at);
        }
    }

    /// Search about `rows` rows of the history above the searched part. Call after
    /// [`SearchState::sync`]. Returns whether more remains.
    pub(crate) fn step(&mut self, term: &Terminal<'static, 'static>, rows: u64) -> bool {
        if !self.pending() {
            return false;
        }
        let to = self.searched_top - self.base;
        let from = line_start(term, to.saturating_sub(rows.max(1)));
        let mut found = Vec::new();
        let (_, dropped) = self.find_rows(term, from..to, &mut found);
        self.matches.truncated |= dropped;
        self.matches.prepend(found);
        self.searched_top = from + self.base;
        self.pending()
    }

    /// Append the matches in screen rows `rows` (to the end of the screen at most), rows
    /// counted from `base`, to `out`. Returns the first row of the last logical line and
    /// whether older matches had to be dropped to bound memory.
    fn find_rows(
        &self,
        term: &Terminal<'static, 'static>,
        rows: Range<u64>,
        out: &mut Vec<MatchSpan>,
    ) -> (u64, bool) {
        let mut dropped = false;
        let mut last_line_start = rows.start;
        let Some(text) = rows_text(term, rows.clone()) else {
            return (last_line_start, dropped);
        };
        let row_texts: Vec<&str> = text.split('\n').collect();
        let cols = term.cols().unwrap_or(self.cols);
        let mut cells = row_cells(term);
        let mut line = LineText::default();
        for (i, row_text) in row_texts.iter().enumerate() {
            let y = rows.start + i as u64;
            if line.is_empty() {
                last_line_start = y;
            }
            line.push_row(y, row_text);
            let continues =
                i + 1 < row_texts.len() && may_wrap(row_text, cols) && is_wrapped(term, y);
            if continues {
                continue;
            }
            for found in self.regex.find_iter(line.text()).filter(|m| !m.is_empty()) {
                let span = match_span(term, &line, &found, &mut cells);
                out.push(span.shifted(|row| row + self.base));
                // Bounds memory while a search with very many matches runs.
                if out.len() >= 2 * MAX_MATCHES {
                    out.drain(..out.len() - MAX_MATCHES);
                    dropped = true;
                }
            }
            line.clear();
        }
        (last_line_start, dropped)
    }

    /// The match after (`older` = false) or before the selected one, wrapping around.
    /// Without a selection, starts from the viewport (screen row `viewport_top`): the
    /// last match at or above its bottom row going up, the first at or below its top row
    /// going down. Past the matches found so far, the history is searched further first.
    pub(crate) fn select(
        &mut self,
        term: &Terminal<'static, 'static>,
        older: bool,
        viewport_top: u64,
        rows: u16,
    ) -> Option<MatchSpan> {
        loop {
            let len = self.matches.spans.len();
            let top = viewport_top + self.base;
            let next = match (self.matches.selected, older) {
                (Some(i), true) => i.checked_sub(1),
                (Some(i), false) => Some(i + 1).filter(|&j| j < len),
                (None, true) => self
                    .matches
                    .first_from(top + u64::from(rows))
                    .checked_sub(1),
                (None, false) => Some(self.matches.first_from(top)).filter(|&j| j < len),
            };
            let index = match next {
                Some(index) => index,
                None if self.pending() => {
                    self.step(term, HISTORY_CHUNK_ROWS);
                    continue;
                }
                None if len == 0 => return None,
                None if older => len - 1,
                None => 0,
            };
            self.matches.selected = Some(index);
            return self.selected_match();
        }
    }

    /// Select match `index`, counted from the newest like [`SearchStatus::selected`].
    pub(crate) fn select_index(&mut self, index: usize) -> Option<MatchSpan> {
        let len = self.matches.spans.len();
        self.matches.selected = Some(len.checked_sub(index + 1)?);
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
        while first > 0 && spans[first - 1].end.row >= top {
            first -= 1;
        }
        spans
            .range(first..)
            .take_while(move |m| m.start.row < bottom)
            .filter(move |m| m.end.row >= top)
            .map(move |m| m.shifted(|row| row - base))
    }

    /// The selected match in screen coordinates.
    pub(crate) fn selected_match(&self) -> Option<MatchSpan> {
        let base = self.base;
        self.matches
            .selected
            .map(|i| self.matches.spans[i].shifted(|row| row - base))
    }

    /// Match `index` (counted from the newest) in its line.
    pub(crate) fn preview(
        &self,
        term: &Terminal<'static, 'static>,
        index: usize,
    ) -> Option<MatchPreview> {
        let len = self.matches.spans.len();
        let base = self.base;
        let span = self
            .matches
            .spans
            .get(len.checked_sub(index + 1)?)?
            .shifted(|row| row - base);
        let line = line_through(term, span.start.row)?;
        let mut cells = row_cells(term);
        let range = self
            .regex
            .find_iter(line.text())
            .filter(|m| !m.is_empty())
            .find(|m| match_span(term, &line, m, &mut cells) == span)?
            .range();
        Some(preview_window(line.text(), range))
    }
}

/// `line` cut to [`PREVIEW_CONTEXT`] characters on each side of `range`, trimmed.
fn preview_window(line: &str, range: Range<usize>) -> MatchPreview {
    let before = &line[..range.start];
    let start = before
        .char_indices()
        .rev()
        .nth(PREVIEW_CONTEXT - 1)
        .map_or(0, |(i, _)| i);
    let after = &line[range.end..];
    let end = after
        .char_indices()
        .nth(PREVIEW_CONTEXT)
        .map_or(line.len(), |(i, _)| range.end + i);
    let window = &line[start..end];
    let lead = window.len() - window.trim_start().len();
    let text = window.trim().to_owned();
    let match_start = range.start - start - lead.min(range.start - start);
    MatchPreview {
        range: match_start..match_start + range.len(),
        text,
    }
}

/// The cells a match covers in its logical line.
fn match_span(
    term: &Terminal<'static, 'static>,
    line: &LineText,
    found: &Match<'_>,
    cells: &mut RowCells,
) -> MatchSpan {
    let (start, end) = line.span(term, found.range(), cells);
    MatchSpan { start, end }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // Small steps: the history arrives in several chunks, newest first.
        let mut steps = 0;
        while state.step(&term, 16) {
            steps += 1;
        }
        assert!(steps > 1, "{steps} steps");
        let status = state.status();
        assert_eq!(
            (status.total_matches, status.truncated),
            (MAX_MATCHES, true)
        );
        let rows = |m: Option<&MatchSpan>| m.map(|m| m.start.row);
        assert_eq!(
            rows(state.matches.spans.front()),
            Some((lines - MAX_MATCHES) as u64)
        );
        assert_eq!(rows(state.matches.spans.back()), Some(lines as u64 - 1));
    }

    fn span(start: (u16, u64), end: (u16, u64)) -> MatchSpan {
        MatchSpan {
            start: ScreenPoint::new(start.0, start.1),
            end: ScreenPoint::new(end.0, end.1),
        }
    }

    #[test]
    fn the_find_panel_covers_the_cells_it_touches() {
        let size = GridSize {
            cell_width: 10,
            cell_height: 20,
            padding_x: 4,
            padding_y: 6,
            ..GridSize::new(80, 24)
        };
        let cells = |left, bottom| SearchCover { left, bottom }.cells(size);
        // From the left edge of column 70, down to the bottom edge of row 1.
        assert_eq!(cells(704, 46), CoveredCells { rows: 2, cols: 10 });
        // One pixel more on each side touches column 69 and row 2.
        assert_eq!(cells(703, 47), CoveredCells { rows: 3, cols: 11 });
        // Only padding: no cell. Past the grid: all of it.
        assert_eq!(cells(900, 6), CoveredCells { rows: 0, cols: 0 });
        assert_eq!(cells(0, 9999), CoveredCells { rows: 24, cols: 80 });
        // Before the frontend knows its font metrics.
        let unknown = SearchCover {
            left: 1,
            bottom: 99,
        };
        assert_eq!(
            unknown.cells(GridSize::new(80, 24)),
            CoveredCells::default()
        );
    }

    #[test]
    fn a_match_is_hidden_when_one_of_its_cells_is_under_the_panel() {
        let covered = CoveredCells { rows: 2, cols: 10 };
        let hides = |start, end| covered.hides(span(start, end), 100, 80);
        assert!(hides((70, 101), (75, 101)));
        assert!(!hides((60, 101), (69, 101)));
        assert!(!hides((70, 102), (79, 102)));
        // Above the view: not hidden.
        assert!(!hides((70, 99), (79, 99)));
        // A wrapped match: its first row runs to the right edge.
        assert!(hides((60, 101), (5, 102)));
        // It ends left of the panel on a covered row, and starts above the view.
        assert!(!hides((60, 99), (5, 100)));
        assert!(hides((60, 99), (75, 100)));
        // Nothing is covered while the panel is closed.
        let closed = CoveredCells::default();
        assert!(!closed.hides(span((70, 100), (79, 100)), 100, 80));
    }

    #[test]
    fn reveals_a_match_clear_of_the_panel() {
        let covered = CoveredCells { rows: 2, cols: 10 };
        let reveal = |start, end, covered| reveal_top(span(start, end), 100, 24, 80, covered);
        // In view and clear of the panel: no scroll.
        assert_eq!(reveal((70, 102), (75, 102), covered), None);
        // In view under the panel: to the row below it.
        assert_eq!(reveal((70, 101), (75, 101), covered), Some(99));
        // Out of view: to the middle, as without a panel.
        assert_eq!(reveal((0, 50), (3, 50), covered), Some(38));
        assert_eq!(reveal((0, 50), (3, 50), CoveredCells::default()), Some(38));
        // Near the top of the scrollback: row 0, where it stays under the panel.
        assert_eq!(
            reveal_top(span((70, 1), (75, 1)), 0, 24, 80, covered),
            Some(0)
        );
        // A panel over most of a small pane: below it, not in the middle.
        let tall = CoveredCells { rows: 3, cols: 10 };
        assert_eq!(
            reveal_top(span((70, 50), (75, 50)), 0, 4, 80, tall),
            Some(47)
        );
    }

    #[test]
    fn previews_keep_some_context() {
        let line = format!("{} needle {}", "a".repeat(100), "b".repeat(100));
        let at = line.find("needle").unwrap();
        let preview = preview_window(&line, at..at + 6);
        let context = PREVIEW_CONTEXT - 1;
        assert_eq!(
            preview.text,
            format!("{} needle {}", "a".repeat(context), "b".repeat(context))
        );
        assert_eq!(&preview.text[preview.range], "needle");
        let preview = preview_window("   needle   x  ", 3..9);
        assert_eq!((preview.text.as_str(), preview.range), ("needle   x", 0..6));
    }
}
