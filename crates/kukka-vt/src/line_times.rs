//! When each row was last written, for timestamps beside the output (iTerm2's Show
//! Timestamps). Rows written in the same second form a run that one tracked position marks,
//! so the cost follows the seconds a program printed, not its rows; the positions move with
//! their text as the history scrolls, is trimmed or reflows.

use std::collections::VecDeque;

use libghostty_vt::Terminal;
use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::terminal::{Point, PointCoordinate, PointSpace};

use crate::text;

/// At most this many runs: the oldest go first, their rows losing their times.
const MAX_RUNS: usize = 20_000;

struct Run {
    start: TrackedGridRef,
    /// Unix time, seconds.
    time: i64,
}

#[derive(Default)]
pub(crate) struct LineTimes {
    /// In screen order. A run's rows go from its start to the next run's start, the last
    /// run's to `end`.
    runs: VecDeque<Run>,
    /// The last row written.
    end: Option<TrackedGridRef>,
    /// The last [`LineTimes::record`]: (rows of history, cursor row, time). Output that
    /// left all three as they were changes nothing.
    last: Option<(u64, u16, i64)>,
    /// [`LineTimes::start_at_next_record`] was called.
    start_pending: bool,
}

impl LineTimes {
    /// Output was written at `time` and left the cursor on row `cursor_y` of the active
    /// area, below `scrollback` rows of history. The rows from where the last output ended
    /// (the top of the screen the first time) to the cursor's count as written.
    pub(crate) fn record(
        &mut self,
        term: &mut Terminal<'static, 'static>,
        scrollback: u64,
        cursor_y: u16,
        time: i64,
    ) {
        if std::mem::take(&mut self.start_pending) {
            self.start_at_cursor(term);
        }
        if self.last.replace((scrollback, cursor_y, time)) == Some((scrollback, cursor_y, time)) {
            return;
        }
        let to = scrollback + u64::from(cursor_y);
        self.forget_lost(term);
        let rows = Rows { scrollback };
        let end = self.end.as_ref().and_then(|end| rows.row(end));
        let from = end.map_or(0, |end| end.min(to));
        // Nothing written earlier lies below `to`: the usual case of output going down.
        let at_end = end.is_none_or(|end| to >= end);
        let last = self
            .runs
            .back()
            .and_then(|run| Some((rows.row(&run.start)?, run.time)));
        match last {
            Some((start, last)) if at_end && from >= start => {
                if last == time {
                    // Later in the same second: the last run grows.
                } else if from == start {
                    if let Some(run) = self.runs.back_mut() {
                        run.time = time;
                    }
                } else {
                    self.insert(term, self.runs.len(), from, time);
                }
            }
            _ => self.write(term, rows, from, to, end, time),
        }
        let new_end = end.map_or(to, |end| end.max(to));
        if end != Some(new_end) {
            // Moved rather than tracked anew: no allocation in the engine.
            let at = rows.point(0, new_end);
            let moved = match (&mut self.end, at) {
                (Some(tracked), Some(at)) => tracked.set(term, at).is_ok(),
                _ => false,
            };
            if !moved {
                self.end = at.and_then(|at| term.track_grid_ref(at).ok());
            }
        }
        while self.runs.len() > MAX_RUNS {
            self.runs.pop_front();
        }
    }

    /// The rows above the cursor's get no time: restored contents, written at a time not
    /// known. The next output starts at the cursor's row instead of the top of the screen.
    pub(crate) fn start_at_cursor(&mut self, term: &Terminal<'static, 'static>) {
        let rows = Rows::of(term);
        let Ok(y) = term.cursor_y() else {
            return;
        };
        let at = rows.point(0, rows.scrollback + u64::from(y));
        self.end = at.and_then(|at| term.track_grid_ref(at).ok());
    }

    /// [`LineTimes::start_at_cursor`] at the next [`LineTimes::record`]: for contents
    /// restored on the alternate screen, where the cursor of the primary screen is not
    /// known until the program goes back there. Lines that the same output writes above
    /// the cursor get no time either.
    pub(crate) fn start_at_next_record(&mut self) {
        self.start_pending = true;
    }

    /// The times of viewport rows `top..top + rows` that have one: (viewport row, time).
    pub(crate) fn visible(
        &self,
        term: &Terminal<'static, 'static>,
        top: u64,
        count: u16,
    ) -> Vec<(u16, i64)> {
        let rows = Rows::of(term);
        let Some(end) = self.end.as_ref().and_then(|end| rows.row(end)) else {
            return Vec::new();
        };
        let mut next = self.first_after(rows, top);
        let mut current = next
            .checked_sub(1)
            .and_then(|i| self.runs.get(i))
            .map(|run| run.time);
        let mut next_start = self.start_of(rows, next);
        let mut times = Vec::new();
        for (row, y) in (top..=end).take(usize::from(count)).enumerate() {
            while next_start.is_some_and(|start| start <= y) {
                current = self.runs.get(next).map(|run| run.time);
                next += 1;
                next_start = self.start_of(rows, next);
            }
            if let (Some(time), Ok(row)) = (current, u16::try_from(row)) {
                times.push((row, time));
            }
        }
        times
    }

    /// The time screen row `y` was last written, if known.
    #[cfg(test)]
    fn at(&self, term: &Terminal<'static, 'static>, y: u64) -> Option<i64> {
        self.time_of(Rows::of(term), y)
    }

    fn time_of(&self, rows: Rows, y: u64) -> Option<i64> {
        let end = self.end.as_ref().and_then(|end| rows.row(end))?;
        if y > end {
            return None;
        }
        let index = self.first_after(rows, y).checked_sub(1)?;
        Some(self.runs.get(index)?.time)
    }

    /// Rows `from..=to` were written at `time`; the rows below them keep their times.
    fn write(
        &mut self,
        term: &Terminal<'static, 'static>,
        rows: Rows,
        from: u64,
        to: u64,
        end: Option<u64>,
        time: i64,
    ) {
        let below = end
            .filter(|&end| to < end)
            .and_then(|_| self.time_of(rows, to + 1));
        // Runs starting on the written rows go; the one before them keeps the rows above.
        let first = from
            .checked_sub(1)
            .map_or(0, |above| self.first_after(rows, above));
        let last = self.first_after(rows, to);
        self.runs.drain(first..last);
        let mut next = first;
        let before = first.checked_sub(1).and_then(|i| self.runs.get(i));
        if before.is_none_or(|run| run.time != time) {
            self.insert(term, next, from, time);
            next += 1;
        }
        if let Some(below) = below
            && below != time
            && self.start_of(rows, next) != Some(to + 1)
        {
            self.insert(term, next, to + 1, below);
        }
    }

    fn insert(&mut self, term: &Terminal<'static, 'static>, index: usize, row: u64, time: i64) {
        if let Some(start) = text::point(term, 0, row).and_then(|at| term.track_grid_ref(at).ok()) {
            self.runs.insert(index, Run { start, time });
        }
    }

    /// Runs whose start row is gone (the history was trimmed or cleared) go; the rows left
    /// of the last of them now start the screen, and keep its time.
    fn forget_lost(&mut self, term: &mut Terminal<'static, 'static>) {
        let lost = self
            .runs
            .iter()
            .take_while(|run| !run.start.has_value())
            .count();
        let Some(mut run) = self.runs.drain(..lost).next_back() else {
            return;
        };
        if self.start_of(Rows::of(term), 0) != Some(0)
            && let Some(top) = text::point(term, 0, 0)
            && run.start.set(term, top).is_ok()
        {
            self.runs.push_front(run);
        }
    }

    /// The index of the first run starting below row `y`.
    fn first_after(&self, rows: Rows, y: u64) -> usize {
        let (mut low, mut high) = (0, self.runs.len());
        while low < high {
            let mid = (low + high) / 2;
            if self.start_of(rows, mid).is_some_and(|start| start <= y) {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    fn start_of(&self, rows: Rows, index: usize) -> Option<u64> {
        // A run whose rows are gone sorts first.
        self.runs
            .get(index)
            .map(|run| rows.row(&run.start).unwrap_or(0))
    }
}

/// Screen rows of tracked positions. Counting from the active area, where output lands, is
/// quicker: the engine walks pages from the start of the area asked for.
#[derive(Clone, Copy)]
struct Rows {
    scrollback: u64,
}

impl Rows {
    fn of(term: &Terminal<'static, 'static>) -> Self {
        let scrollback = term
            .scrollback_rows()
            .ok()
            .and_then(|n| u64::try_from(n).ok());
        Self {
            scrollback: scrollback.unwrap_or(0),
        }
    }

    fn row(self, at: &TrackedGridRef) -> Option<u64> {
        if let Ok(Some(point)) = at.point(PointSpace::Active) {
            return Some(self.scrollback + u64::from(point.y));
        }
        Some(u64::from(at.point(PointSpace::Screen).ok()??.y))
    }

    /// Column `x` of screen row `y`, as [`text::point`] without asking the engine again.
    fn point(self, x: u16, y: u64) -> Option<Point> {
        Some(match y.checked_sub(self.scrollback) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor_row(term: &Terminal<'static, 'static>) -> u64 {
        let scrollback = u64::try_from(term.scrollback_rows().unwrap()).unwrap();
        scrollback + u64::from(term.cursor_y().unwrap())
    }

    /// Write `bytes`, then record them as written at `time`.
    fn write(term: &mut Terminal<'static, 'static>, times: &mut LineTimes, bytes: &str, time: i64) {
        term.vt_write(bytes.as_bytes());
        let scrollback = u64::try_from(term.scrollback_rows().unwrap()).unwrap();
        let y = term.cursor_y().unwrap();
        times.record(term, scrollback, y, time);
    }

    fn rows(
        term: &Terminal<'static, 'static>,
        times: &LineTimes,
        rows: std::ops::Range<u64>,
    ) -> Vec<Option<i64>> {
        rows.map(|y| times.at(term, y)).collect()
    }

    #[test]
    fn rows_take_the_time_they_were_written() {
        let mut term = Terminal::new(10, 4).unwrap();
        let mut times = LineTimes::default();
        write(&mut term, &mut times, "line 0\r\nline 1\r\n", 100);
        assert_eq!(
            rows(&term, &times, 0..4),
            [Some(100), Some(100), Some(100), None]
        );

        // Later output; the same second again adds no run.
        write(&mut term, &mut times, "line 2\r\n", 105);
        write(&mut term, &mut times, "line 3\r\n", 105);
        assert_eq!(times.runs.len(), 2);
        assert_eq!(
            rows(&term, &times, 0..5),
            [Some(100), Some(100), Some(105), Some(105), Some(105)]
        );

        // The cursor's line rewritten (a progress bar): it takes the new time alone.
        write(&mut term, &mut times, "\r50%", 107);
        assert_eq!(
            rows(&term, &times, 2..6),
            [Some(105), Some(105), Some(107), None]
        );

        // Visible rows of a scrolled view: (viewport row, time).
        assert_eq!(times.visible(&term, 3, 4), [(0, 105), (1, 107)]);
        assert_eq!(times.visible(&term, 0, 2), [(0, 100), (1, 100)]);
    }

    #[test]
    fn rewriting_above_keeps_the_rows_below() {
        let mut term = Terminal::new(10, 4).unwrap();
        let mut times = LineTimes::default();
        for (i, time) in [10, 20, 30].into_iter().enumerate() {
            write(&mut term, &mut times, &format!("line {i}\r\n"), time);
        }
        assert_eq!(
            rows(&term, &times, 0..4),
            [Some(10), Some(20), Some(30), Some(30)]
        );
        // Up to row 1 and over it, as a program redrawing a line does.
        write(&mut term, &mut times, "\x1b[2;1Hredrawn", 40);
        assert_eq!(
            rows(&term, &times, 0..4),
            [Some(10), Some(40), Some(30), Some(30)]
        );
        // Over it again in the same second as the row above: one run.
        write(&mut term, &mut times, "\x1b[1;1Hagain\x1b[2;1Hagain", 10);
        assert_eq!(
            rows(&term, &times, 0..4),
            [Some(10), Some(10), Some(30), Some(30)]
        );
    }

    #[test]
    fn rows_keep_their_times_when_the_history_goes() {
        let mut term = Terminal::new(10, 4).unwrap();
        let mut times = LineTimes::default();
        write(&mut term, &mut times, "a\r\n", 1);
        write(&mut term, &mut times, "b\r\nc\r\nd\r\ne\r\n", 2);
        assert_eq!(cursor_row(&term), 5, "a and b in the history");
        // Clearing the history takes the rows where both runs start.
        write(&mut term, &mut times, "\x1b[3J", 2);
        write(&mut term, &mut times, "f\r\n", 3);
        assert_eq!(
            rows(&term, &times, 0..6),
            [Some(2), Some(2), Some(2), Some(3), Some(3), None],
            "c, d, e, f and the cursor's row"
        );
    }
}
