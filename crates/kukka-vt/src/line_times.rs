//! When each row was last written, for timestamps beside the output (iTerm2's Show
//! Timestamps). Rows written in the same second form a run indexed by monotonic virtual
//! row numbers (see [`crate::row_tracker::RowTracker`]), so recording and lookup are O(1)
//! / O(log N) in memory with zero per-run engine-tracked pins.

use std::collections::VecDeque;

use crate::row_tracker::ReflowMap;

/// At most this many runs: the oldest go first, their rows losing their times.
const MAX_RUNS: usize = 20_000;

struct Run {
    /// Virtual row index where this run starts.
    start: u64,
    /// Unix time, seconds.
    time: i64,
}

#[derive(Default)]
pub(crate) struct LineTimes {
    /// In screen order. A run's rows go from its start to the next run's start, the last
    /// run's to `end`.
    runs: VecDeque<Run>,
    /// The last virtual row written.
    end: Option<u64>,
    /// The last [`LineTimes::record`]: (virtual row of active top, cursor row, time).
    /// Output that left all three as they were changes nothing.
    last: Option<(u64, u16, i64)>,
    /// [`LineTimes::start_at_next_record`] was called.
    start_pending: bool,
}

impl LineTimes {
    /// Number of stored timestamp runs (for diagnostics).
    pub(crate) fn run_count(&self) -> usize {
        self.runs.len()
    }

    /// Output was written at `time` and left the cursor on row `cursor_y` of the active
    /// area, below `scrollback` rows of history, with primary-screen row 0 at virtual row
    /// `base`. The rows from where the last output ended (row 0 the first time) to the
    /// cursor's count as written.
    pub(crate) fn record(&mut self, base: u64, scrollback: u64, cursor_y: u16, time: i64) {
        let active_top = base + scrollback;
        if std::mem::take(&mut self.start_pending) {
            self.start_at_row(active_top + u64::from(cursor_y));
        }
        if self.last.replace((active_top, cursor_y, time)) == Some((active_top, cursor_y, time)) {
            return;
        }
        let to = active_top + u64::from(cursor_y);
        self.evict_before(base);
        let end = self.end;
        let from = end.map_or(base, |end| end.min(to));
        // Nothing written earlier lies below `to`: the usual case of output going down.
        let at_end = end.is_none_or(|end| to >= end);
        let last = self.runs.back().map(|run| (run.start, run.time));
        match last {
            Some((start, last)) if at_end && from >= start => {
                if last == time {
                    // Later in the same second: the last run grows.
                } else if from == start {
                    if let Some(run) = self.runs.back_mut() {
                        run.time = time;
                    }
                } else {
                    self.runs.push_back(Run { start: from, time });
                }
            }
            _ => self.write(from, to, end, time),
        }
        self.end = Some(end.map_or(to, |end| end.max(to)));
        while self.runs.len() > MAX_RUNS {
            self.runs.pop_front();
        }
    }

    /// The rows above `vrow` get no time: restored contents, written at a time not known.
    /// The next output starts at `vrow` instead of the top of the screen.
    pub(crate) fn start_at_row(&mut self, vrow: u64) {
        self.runs.clear();
        self.end = Some(vrow);
        self.last = None;
    }

    /// [`LineTimes::start_at_row`] at the next [`LineTimes::record`]: for contents
    /// restored on the alternate screen, where the cursor of the primary screen is not
    /// known until the program goes back there. Lines that the same output writes above
    /// the cursor get no time either.
    pub(crate) fn start_at_next_record(&mut self) {
        self.start_pending = true;
    }

    /// Drop all recorded times (full reset or complete scrollback loss).
    pub(crate) fn clear(&mut self) {
        self.runs.clear();
        self.end = None;
        self.last = None;
    }

    /// Runs whose start row is gone (`< base`, history trimmed or cleared) go; the rows
    /// left of the last of them now start the screen at `base`, and keep its time.
    pub(crate) fn evict_before(&mut self, base: u64) {
        if self.end.is_some_and(|end| end < base) {
            self.runs.clear();
            self.end = None;
            return;
        }
        let lost = self.runs.iter().take_while(|run| run.start < base).count();
        let Some(mut run) = self.runs.drain(..lost).next_back() else {
            return;
        };
        if self.runs.front().map(|r| r.start) != Some(base) {
            run.start = base;
            self.runs.push_front(run);
        }
    }

    /// Remap all runs across a column reflow (`new_base == 0`).
    pub(crate) fn remap(&mut self, map: &ReflowMap) {
        self.last = None;
        let Some(new_end) = self.end.and_then(|end| map.map(end, true)) else {
            self.runs.clear();
            self.end = None;
            return;
        };
        let mut next: VecDeque<Run> = VecDeque::with_capacity(self.runs.len());
        let mut last_evicted_time: Option<i64> = None;
        for run in self.runs.drain(..) {
            match map.map(run.start, false) {
                None => {
                    last_evicted_time = Some(run.time);
                }
                Some(start) if start <= new_end => {
                    if let Some(prev) = next.back_mut() {
                        if prev.start == start {
                            prev.time = run.time;
                            continue;
                        }
                        if prev.time == run.time {
                            continue;
                        }
                    }
                    next.push_back(Run {
                        start,
                        time: run.time,
                    });
                }
                Some(_) => {}
            }
        }
        if let Some(time) = last_evicted_time
            && next.front().is_none_or(|r| r.start > 0)
        {
            if next.front().is_some_and(|r| r.time == time) {
                if let Some(front) = next.front_mut() {
                    front.start = 0;
                }
            } else {
                next.push_front(Run { start: 0, time });
            }
        }
        self.runs = next;
        self.end = Some(new_end);
    }

    /// The times of viewport screen rows `top..top + count` that have one:
    /// `(viewport row, time)`. `base` is the virtual row of screen row 0.
    pub(crate) fn visible(&self, base: u64, top: u64, count: u16) -> Vec<(u16, i64)> {
        let Some(end) = self.end else {
            return Vec::new();
        };
        let vtop = base + top;
        if vtop > end {
            return Vec::new();
        }
        let mut next = self.first_after(vtop);
        let mut current = next
            .checked_sub(1)
            .and_then(|i| self.runs.get(i))
            .map(|run| run.time);
        let mut next_start = self.runs.get(next).map(|r| r.start);
        let mut times = Vec::new();
        for (row, y) in (vtop..=end).take(usize::from(count)).enumerate() {
            while next_start.is_some_and(|start| start <= y) {
                current = self.runs.get(next).map(|run| run.time);
                next += 1;
                next_start = self.runs.get(next).map(|r| r.start);
            }
            if let (Some(time), Ok(row)) = (current, u16::try_from(row)) {
                times.push((row, time));
            }
        }
        times
    }

    /// The time screen row `y` (relative to `base`) was last written, if known.
    #[cfg(test)]
    fn at(&self, base: u64, y: u64) -> Option<i64> {
        self.time_of(base + y)
    }

    fn time_of(&self, vrow: u64) -> Option<i64> {
        let end = self.end?;
        if vrow > end {
            return None;
        }
        let index = self.first_after(vrow).checked_sub(1)?;
        Some(self.runs.get(index)?.time)
    }

    /// Virtual rows `from..=to` were written at `time`; rows below them keep their times.
    fn write(&mut self, from: u64, to: u64, end: Option<u64>, time: i64) {
        let below = end
            .filter(|&end| to < end)
            .and_then(|_| self.time_of(to + 1));
        // Runs starting on the written rows go; the one before them keeps the rows above.
        let first = from
            .checked_sub(1)
            .map_or(0, |above| self.first_after(above));
        let last = self.first_after(to);
        self.runs.drain(first..last);
        let mut next = first;
        let before = first.checked_sub(1).and_then(|i| self.runs.get(i));
        if before.is_none_or(|run| run.time != time) {
            self.runs.insert(next, Run { start: from, time });
            next += 1;
        }
        if let Some(below) = below
            && below != time
            && self.runs.get(next).map(|r| r.start) != Some(to + 1)
        {
            self.runs.insert(
                next,
                Run {
                    start: to + 1,
                    time: below,
                },
            );
        }
    }

    /// The index of the first run starting strictly below virtual row `vrow`.
    fn first_after(&self, vrow: u64) -> usize {
        self.runs.partition_point(|run| run.start <= vrow)
    }
}

#[cfg(test)]
mod tests {
    use libghostty_vt::Terminal;

    use super::*;
    use crate::row_tracker::{RowTracker, SyncOutcome};

    fn cursor_row(term: &Terminal<'static, 'static>) -> u64 {
        let scrollback = u64::try_from(term.scrollback_rows().unwrap()).unwrap();
        scrollback + u64::from(term.cursor_y().unwrap())
    }

    /// Write `bytes`, sync the tracker, then record them as written at `time`.
    fn write(
        term: &mut Terminal<'static, 'static>,
        tracker: &mut RowTracker,
        times: &mut LineTimes,
        bytes: &str,
        time: i64,
    ) {
        let scrollback_before = u64::try_from(term.scrollback_rows().unwrap()).unwrap();
        let _ = tracker.sync_with_scrollback(term, scrollback_before);
        term.vt_write(bytes.as_bytes());
        let scrollback = u64::try_from(term.scrollback_rows().unwrap()).unwrap();
        match tracker.sync_with_scrollback(term, scrollback) {
            SyncOutcome::EvictedTo(base) => times.evict_before(base),
            SyncOutcome::LostAll { .. } => times.clear(),
        }
        let y = term.cursor_y().unwrap();
        times.record(tracker.base(), scrollback, y, time);
    }

    fn rows(
        tracker: &RowTracker,
        times: &LineTimes,
        rows: std::ops::Range<u64>,
    ) -> Vec<Option<i64>> {
        rows.map(|y| times.at(tracker.base(), y)).collect()
    }

    #[test]
    fn rows_take_the_time_they_were_written() {
        let mut term = Terminal::new(10, 4).unwrap();
        let mut tracker = RowTracker::default();
        let mut times = LineTimes::default();
        write(
            &mut term,
            &mut tracker,
            &mut times,
            "line 0\r\nline 1\r\n",
            100,
        );
        assert_eq!(
            rows(&tracker, &times, 0..4),
            [Some(100), Some(100), Some(100), None]
        );

        // Later output; the same second again adds no run.
        write(&mut term, &mut tracker, &mut times, "line 2\r\n", 105);
        write(&mut term, &mut tracker, &mut times, "line 3\r\n", 105);
        assert_eq!(times.runs.len(), 2);
        assert_eq!(
            rows(&tracker, &times, 0..5),
            [Some(100), Some(100), Some(105), Some(105), Some(105)]
        );

        // The cursor's line rewritten (a progress bar): it takes the new time alone.
        write(&mut term, &mut tracker, &mut times, "\r50%", 107);
        assert_eq!(
            rows(&tracker, &times, 2..6),
            [Some(105), Some(105), Some(107), None]
        );

        // Visible rows of a scrolled view: (viewport row, time).
        assert_eq!(times.visible(tracker.base(), 3, 4), [(0, 105), (1, 107)]);
        assert_eq!(times.visible(tracker.base(), 0, 2), [(0, 100), (1, 100)]);
    }

    #[test]
    fn rewriting_above_keeps_the_rows_below() {
        let mut term = Terminal::new(10, 4).unwrap();
        let mut tracker = RowTracker::default();
        let mut times = LineTimes::default();
        for (i, time) in [10, 20, 30].into_iter().enumerate() {
            write(
                &mut term,
                &mut tracker,
                &mut times,
                &format!("line {i}\r\n"),
                time,
            );
        }
        assert_eq!(
            rows(&tracker, &times, 0..4),
            [Some(10), Some(20), Some(30), Some(30)]
        );
        // Up to row 1 and over it, as a program redrawing a line does.
        write(&mut term, &mut tracker, &mut times, "\x1b[2;1Hredrawn", 40);
        assert_eq!(
            rows(&tracker, &times, 0..4),
            [Some(10), Some(40), Some(30), Some(30)]
        );
        // Over it again in the same second as the row above: one run.
        write(
            &mut term,
            &mut tracker,
            &mut times,
            "\x1b[1;1Hagain\x1b[2;1Hagain",
            10,
        );
        assert_eq!(
            rows(&tracker, &times, 0..4),
            [Some(10), Some(10), Some(30), Some(30)]
        );
    }

    #[test]
    fn rows_keep_their_times_when_the_history_goes() {
        let mut term = Terminal::new(10, 4).unwrap();
        let mut tracker = RowTracker::default();
        let mut times = LineTimes::default();
        write(&mut term, &mut tracker, &mut times, "a\r\n", 1);
        write(
            &mut term,
            &mut tracker,
            &mut times,
            "b\r\nc\r\nd\r\ne\r\n",
            2,
        );
        assert_eq!(cursor_row(&term), 5, "a and b in the history");
        // Clearing the history takes the rows where both runs start.
        write(&mut term, &mut tracker, &mut times, "\x1b[3J", 2);
        write(&mut term, &mut tracker, &mut times, "f\r\n", 3);
        assert_eq!(
            rows(&tracker, &times, 0..6),
            [Some(2), Some(2), Some(2), Some(3), Some(3), None],
            "c, d, e, f and the cursor's row"
        );
    }

    #[test]
    fn reflow_preserves_timestamps_when_lines_wrap_and_unwrap() {
        let mut term = Terminal::new(20, 6).unwrap();
        let mut tracker = RowTracker::default();
        let mut times = LineTimes::default();
        write(&mut term, &mut tracker, &mut times, "short\r\n", 10);
        write(
            &mut term,
            &mut tracker,
            &mut times,
            "1234567890abcdefghij\r\n",
            20,
        );
        write(&mut term, &mut tracker, &mut times, "tail_line_12345", 30);
        // Narrow to 10 cols: line 1 wraps to 2 rows, line 2 wraps to 2 rows.
        let before = tracker.begin_reflow(&mut term, 20).unwrap();
        term.resize(10, 6, 8, 16).unwrap();
        let map = tracker.finish_reflow(&term, 10, before);
        times.remap(&map);
        assert_eq!(
            rows(&tracker, &times, 0..5),
            [Some(10), Some(20), Some(20), Some(30), Some(30)]
        );
        // Widen back to 20 cols: back to 3 rows.
        let before = tracker.begin_reflow(&mut term, 10).unwrap();
        term.resize(20, 6, 8, 16).unwrap();
        let map = tracker.finish_reflow(&term, 20, before);
        times.remap(&map);
        assert_eq!(rows(&tracker, &times, 0..3), [Some(10), Some(20), Some(30)]);
    }

    #[test]
    fn resize_stays_fast_with_many_runs() {
        use std::time::Instant;
        let mut term = Terminal::new(100, 40).unwrap();
        term.set_scrollback_max_bytes(Some(64 << 20)).unwrap();
        let mut tracker = RowTracker::default();
        let mut times = LineTimes::default();
        for i in 0..10_000usize {
            let line =
                format!("64 bytes from 1.1.1.1: icmp_seq={i} ttl=58 time=1.23 ms padding text\r\n");
            write(&mut term, &mut tracker, &mut times, &line, i as i64 + 1000);
        }
        assert_eq!(times.run_count(), 10_000);
        let start = Instant::now();
        let before = tracker.begin_reflow(&mut term, 100).unwrap();
        term.resize(90, 40, 8, 16).unwrap();
        let map = tracker.finish_reflow(&term, 90, before);
        times.remap(&map);
        let elapsed = start.elapsed();
        assert!(
            elapsed.as_millis() < 500,
            "10k-run resize took {}ms (expected < 500ms)",
            elapsed.as_millis()
        );
        let scrollback = u64::try_from(term.scrollback_rows().unwrap()).unwrap();
        let visible = times.visible(tracker.base(), scrollback, 40);
        assert!(!visible.is_empty());
    }
}
