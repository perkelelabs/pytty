//! What triggers need from the terminal: the lines at the bottom of the screen, to find
//! where a match the trigger worker saw in the output stream is shown, and the highlights
//! triggers leave. Highlights are tracked engine references, so they follow scrolling and
//! go with the scrollback.

use std::collections::VecDeque;
use std::ops::Range;

use kukka_frame::Rgb;
use libghostty_vt::Terminal;
use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::terminal::PointSpace;

use crate::search::MatchSpan;
use crate::text::{
    LineText, ScreenPoint, is_wrapped, line_start, may_wrap, point, row_cells, rows_text,
};

/// Highlights kept per terminal; the oldest go first.
const MAX_HIGHLIGHTS: usize = 2_000;

/// A logical line of the screen (soft-wrapped rows joined) with where it is. Valid while
/// the terminal lock that produced it is held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenLine {
    line: LineText,
}

impl ScreenLine {
    pub fn text(&self) -> &str {
        self.line.text()
    }

    /// The screen row the line starts on.
    pub fn first_row(&self) -> Option<u64> {
        self.line.rows().next().map(|(row, _)| row)
    }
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
    highlights: VecDeque<Highlight>,
}

impl TriggerState {
    pub(crate) fn add_highlight(
        &mut self,
        term: &Terminal<'static, 'static>,
        line: &ScreenLine,
        bytes: Range<usize>,
        color: Rgb,
        text: Option<Rgb>,
    ) -> bool {
        if bytes.is_empty() || bytes.end > line.text().len() {
            return false;
        }
        let (start, end) = line.line.span(term, bytes, &mut row_cells(term));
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

    /// Number of tracked highlights (for diagnostics).
    pub(crate) fn highlight_count(&self) -> usize {
        self.highlights.len()
    }

    /// Forget highlights (reset).
    pub(crate) fn clear_highlights(&mut self) {
        self.highlights.clear();
    }
}

/// The screen row of the cursor.
pub(crate) fn cursor_row(term: &Terminal<'static, 'static>) -> Option<u64> {
    let scrollback = u64::try_from(term.scrollback_rows().ok()?).ok()?;
    Some(scrollback + u64::from(term.cursor_y().ok()?))
}

/// The logical lines in screen rows `rows` (no further down than the cursor's
/// line), oldest first. Empty lines are left out.
pub(crate) fn lines_in(term: &Terminal<'static, 'static>, rows: Range<u64>) -> Vec<ScreenLine> {
    let Some(cursor) = cursor_row(term) else {
        return Vec::new();
    };
    let end = rows.end.min(cursor + 1);
    if rows.start >= end {
        return Vec::new();
    }
    let from = line_start(term, rows.start);
    let Some(text) = rows_text(term, from..end) else {
        return Vec::new();
    };
    let cols = term.cols().unwrap_or(0);
    let row_texts: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut line = LineText::default();
    for (i, row_text) in row_texts.iter().enumerate() {
        let y = from + i as u64;
        line.push_row(y, row_text);
        let continues = i + 1 < row_texts.len() && may_wrap(row_text, cols) && is_wrapped(term, y);
        if !continues {
            out.push(ScreenLine {
                line: std::mem::take(&mut line),
            });
        }
    }
    out.retain(|l| !l.text().trim().is_empty());
    out
}
