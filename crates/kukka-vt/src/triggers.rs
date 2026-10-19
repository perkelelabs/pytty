//! What triggers need from the terminal: the output lines completed since the last look
//! (and the line being written, for instant triggers), and the highlights they leave.
//! Positions are tracked engine references, so they survive scrolling and scrollback
//! trimming; a line scanned out of view or trimmed away is simply gone.

use std::collections::VecDeque;
use std::ops::Range;

use kukka_frame::Rgb;
use libghostty_vt::Terminal;
use libghostty_vt::screen::{Screen, TrackedGridRef};
use libghostty_vt::terminal::PointSpace;

use crate::search::MatchSpan;
use crate::text::{
    LineText, ScreenPoint, is_wrapped, line_start, line_through, may_wrap, point, row_cells,
    rows_text,
};

/// Highlights kept per terminal; the oldest go first.
const MAX_HIGHLIGHTS: usize = 2_000;

/// A line of output for triggers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputLine {
    line: LineText,
    /// The line the cursor is on, not finished yet (for instant triggers).
    pub partial: bool,
}

impl OutputLine {
    /// The logical line's text (soft-wrapped rows joined).
    pub fn text(&self) -> &str {
        self.line.text()
    }
}

/// Lines from [`crate::Vt::trigger_lines`].
#[derive(Debug, Default)]
pub struct TriggerLines {
    /// Completed lines, oldest first, then the partial line if asked for and changed.
    pub lines: Vec<OutputLine>,
    /// Rows not handed out because more arrived than the budget allowed.
    pub skipped_rows: u64,
    /// Identifies this batch for highlights and marks.
    pub batch: u64,
}

/// A highlight a trigger left, with its colours.
struct Highlight {
    start: TrackedGridRef,
    end: TrackedGridRef,
    color: Rgb,
    text: Option<Rgb>,
}

/// Visible trigger highlights in screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TriggerSpan {
    pub(crate) span: MatchSpan,
    pub(crate) color: Rgb,
    pub(crate) text: Option<Rgb>,
}

#[derive(Default)]
pub(crate) struct TriggerState {
    /// The first row not handed out yet (column 0).
    next: Option<TrackedGridRef>,
    /// Lines were handed out (or skipped) before: without `next`, start at the cursor's
    /// line rather than the top.
    started: bool,
    screen: Option<Screen>,
    cols: u16,
    batch: u64,
    /// Where the current batch started and its row then: how far rows moved since.
    batch_anchor: Option<(TrackedGridRef, u64)>,
    /// The partial line last handed out: its first row and text.
    partial_seen: Option<(u64, String)>,
    highlights: VecDeque<Highlight>,
}

impl TriggerState {
    /// The output lines completed since the last call, at most about `budget` rows (older
    /// rows beyond it are skipped and counted), then with `partial` the cursor's line if it
    /// changed since it was last handed out. The alternate screen is not scanned.
    pub(crate) fn lines(
        &mut self,
        term: &Terminal<'static, 'static>,
        alt_screen: bool,
        budget: u64,
        partial: bool,
    ) -> TriggerLines {
        self.batch += 1;
        let mut out = TriggerLines {
            batch: self.batch,
            ..TriggerLines::default()
        };
        self.batch_anchor = None;
        if alt_screen {
            self.next = None;
            return out;
        }
        let Some(cursor) = cursor_row(term) else {
            return out;
        };
        let cols = term.cols().unwrap_or(0);
        let screen = term.active_screen().ok();
        let current = line_start(term, cursor);
        let fresh = self.screen != screen || self.cols != cols;
        self.screen = screen;
        self.cols = cols;
        let start = match self.next.as_ref().filter(|_| !fresh) {
            Some(next) => match next.point(PointSpace::Screen) {
                Ok(Some(at)) => u64::from(at.y),
                // Trimmed away with the scrollback: everything since is gone too.
                _ => current,
            },
            // A new terminal: everything it showed so far. Otherwise (the screen or width
            // changed) from the line being written.
            None if !self.started => 0,
            None => current,
        };
        self.started = true;
        let mut from = start.min(current);
        if current - from > budget {
            out.skipped_rows = current - budget - from;
            from = line_start(term, current - budget);
        }
        if from < current {
            out.lines = complete_lines(term, from..current, cols);
            self.batch_anchor = point(term, 0, from)
                .and_then(|at| term.track_grid_ref(at).ok())
                .map(|anchor| (anchor, from));
        }
        self.next = point(term, 0, current).and_then(|at| term.track_grid_ref(at).ok());
        if partial
            && let Some(line) = line_through(term, cursor)
            && !line.text().trim().is_empty()
        {
            let seen = Some((current, line.text().to_owned()));
            if self.partial_seen != seen {
                self.partial_seen = seen;
                if self.batch_anchor.is_none() {
                    self.batch_anchor = point(term, 0, current)
                        .and_then(|at| term.track_grid_ref(at).ok())
                        .map(|anchor| (anchor, current));
                }
                out.lines.push(OutputLine {
                    line,
                    partial: true,
                });
            }
        }
        out
    }

    /// Hand out nothing written so far: the next lines start at the cursor's line (triggers
    /// configured for a terminal that already has output).
    pub(crate) fn skip_existing(&mut self, term: &Terminal<'static, 'static>) {
        self.started = true;
        self.next = cursor_row(term)
            .map(|cursor| line_start(term, cursor))
            .and_then(|row| point(term, 0, row))
            .and_then(|at| term.track_grid_ref(at).ok());
    }

    /// How many rows the current batch moved up since it was taken (scrollback trimmed);
    /// `None` when `batch` is not the current one or its rows are gone.
    fn shift(&self, batch: u64) -> Option<u64> {
        if batch != self.batch {
            return None;
        }
        let (anchor, row) = self.batch_anchor.as_ref()?;
        let now = u64::from(anchor.point(PointSpace::Screen).ok()??.y);
        row.checked_sub(now)
    }

    /// The cells of bytes `bytes` of `line` from batch `batch`, where they are now.
    pub(crate) fn locate(
        &self,
        term: &Terminal<'static, 'static>,
        batch: u64,
        line: &OutputLine,
        bytes: Range<usize>,
    ) -> Option<(ScreenPoint, ScreenPoint)> {
        let shift = self.shift(batch)?;
        if bytes.is_empty() || bytes.end > line.text().len() {
            return None;
        }
        let mut cells = row_cells(term);
        let mut moved = LineText::default();
        for (row, text) in line.line.rows() {
            moved.push_row(row.checked_sub(shift)?, text);
        }
        Some(moved.span(term, bytes, &mut cells))
    }

    pub(crate) fn add_highlight(
        &mut self,
        term: &Terminal<'static, 'static>,
        (start, end): (ScreenPoint, ScreenPoint),
        color: Rgb,
        text: Option<Rgb>,
    ) -> bool {
        let track =
            |p: ScreenPoint| point(term, p.col, p.row).and_then(|at| term.track_grid_ref(at).ok());
        let (Some(start), Some(end)) = (track(start), track(end)) else {
            return false;
        };
        self.highlights
            .retain(|h| h.start.has_value() && h.end.has_value());
        if self.highlights.len() >= MAX_HIGHLIGHTS {
            self.highlights.pop_front();
        }
        self.highlights.push_back(Highlight {
            start,
            end,
            color,
            text,
        });
        true
    }

    /// Highlights overlapping screen rows `top..top + rows`.
    pub(crate) fn visible(&self, top: u64, rows: u16) -> Vec<TriggerSpan> {
        let bottom = top + u64::from(rows);
        self.highlights
            .iter()
            .filter_map(|h| {
                let start = h.start.point(PointSpace::Screen).ok()??;
                let end = h.end.point(PointSpace::Screen).ok()??;
                let span = MatchSpan {
                    start: ScreenPoint::new(start.x, u64::from(start.y)),
                    end: ScreenPoint::new(end.x, u64::from(end.y)),
                };
                (span.end.row >= top && span.start.row < bottom).then_some(TriggerSpan {
                    span,
                    color: h.color,
                    text: h.text,
                })
            })
            .collect()
    }

    /// Forget highlights (reset, clear scrollback).
    pub(crate) fn clear_highlights(&mut self) {
        self.highlights.clear();
    }
}

/// The screen row of the cursor.
fn cursor_row(term: &Terminal<'static, 'static>) -> Option<u64> {
    let scrollback = u64::try_from(term.scrollback_rows().ok()?).ok()?;
    Some(scrollback + u64::from(term.cursor_y().ok()?))
}

/// The logical lines of screen rows `rows`, which start and end at line boundaries.
fn complete_lines(
    term: &Terminal<'static, 'static>,
    rows: Range<u64>,
    cols: u16,
) -> Vec<OutputLine> {
    let Some(text) = rows_text(term, rows.clone()) else {
        return Vec::new();
    };
    let row_texts: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut line = LineText::default();
    for (i, row_text) in row_texts.iter().enumerate() {
        let y = rows.start + i as u64;
        line.push_row(y, row_text);
        let continues = i + 1 < row_texts.len() && may_wrap(row_text, cols) && is_wrapped(term, y);
        if !continues {
            out.push(OutputLine {
                line: std::mem::take(&mut line),
                partial: false,
            });
        }
    }
    // Rows the formatter did not emit (trailing blank rows) are empty lines: nothing to match.
    out.retain(|l| !l.text().is_empty());
    out
}
