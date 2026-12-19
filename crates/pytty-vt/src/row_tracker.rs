//! Primary-screen row tracking without thousands of engine-tracked pins.
//!
//! libghostty-vt keeps tracked pins in a flat set and linearly scans it on every
//! row (and every cell of a pinned row) during column reflow, as well as on page
//! eviction and splits. Keeping one tracked pin per timestamp run or prompt mark
//! turns `resize` quadratic and stalls the UI thread for seconds.
//!
//! Instead, primary-screen metadata stores monotonic virtual row numbers
//! (`base + screen_row`) backed by a single tracked anchor pin. Normal output
//! and scrollback pruning update `base` in O(1); column reflow (`old_cols !=
//! new_cols`) remaps virtual rows across soft-wrap changes using one logical-line
//! pass over the formatted screen.

use libghostty_vt::Terminal;
use libghostty_vt::fmt::Format;
use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::selection::{FormatOptions, Selection};
use libghostty_vt::terminal::{Point, PointCoordinate, PointSpace};

use crate::text;

/// Result of syncing [`RowTracker`] against the terminal after output or height changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncOutcome {
    /// Rows with virtual index `< base` were pruned from scrollback.
    EvictedTo(u64),
    /// The anchor itself was evicted (massive scrollback overflow or clear);
    /// all rows tracked before this sync are gone and `base` is the new floor.
    LostAll { base: u64 },
}

/// Tracks the virtual-row floor (`base`) of the primary screen with a single
/// [`TrackedGridRef`] anchor.
#[derive(Default)]
pub(crate) struct RowTracker {
    /// Virtual row index of primary-screen `PointSpace::Screen` row 0.
    base: u64,
    /// One tracked pin on the primary screen and its virtual row index.
    anchor: Option<(TrackedGridRef, u64)>,
}

impl RowTracker {
    /// Virtual row index of primary-screen row 0 as last synced.
    pub(crate) fn base(&self) -> u64 {
        self.base
    }

    /// Convert a primary-screen `PointSpace::Screen` row into a virtual row.
    pub(crate) fn to_vrow(&self, screen_row: u64) -> u64 {
        self.base + screen_row
    }

    /// Convert a virtual row into a primary-screen `PointSpace::Screen` row,
    /// or `None` if it was pruned above row 0.
    pub(crate) fn to_screen(&self, vrow: u64) -> Option<u64> {
        vrow.checked_sub(self.base)
    }

    /// Forget all tracked state (full terminal reset).
    pub(crate) fn reset(&mut self) {
        self.base = 0;
        self.anchor = None;
    }

    /// Reconcile `base` with any scrollback pruning since the last sync.
    /// Caller must ensure the primary screen is active.
    pub(crate) fn sync(&mut self, term: &mut Terminal<'static, 'static>) -> SyncOutcome {
        let scrollback = scrollback_rows(term);
        self.sync_with_scrollback(term, scrollback)
    }

    /// Like [`RowTracker::sync`], using an already-read `scrollback` row count.
    /// Caller must ensure the primary screen is active.
    pub(crate) fn sync_with_scrollback(
        &mut self,
        term: &mut Terminal<'static, 'static>,
        scrollback: u64,
    ) -> SyncOutcome {
        let active_top = Point::Active(PointCoordinate { x: 0, y: 0 });
        if let Some((ref mut tracked, ref mut anchor_vrow)) = self.anchor {
            if let Some(now_y) = screen_row_of(tracked, scrollback) {
                let new_base = (*anchor_vrow).saturating_sub(now_y);
                if new_base > self.base {
                    self.base = new_base;
                }
                // Keep the anchor at the top of the active area so the next
                // `PointSpace::Active` lookup stays O(1).
                if now_y != scrollback && tracked.set(term, active_top).is_ok() {
                    *anchor_vrow = self.base + scrollback;
                }
                return SyncOutcome::EvictedTo(self.base);
            }
            // The anchor was evicted (scrollback overflowed past it, or reset).
            self.base = (*anchor_vrow).max(self.base).saturating_add(1);
            if tracked.set(term, active_top).is_ok() {
                *anchor_vrow = self.base + scrollback;
            } else {
                self.anchor = term
                    .track_grid_ref(active_top)
                    .ok()
                    .map(|t| (t, self.base + scrollback));
            }
            return SyncOutcome::LostAll { base: self.base };
        }
        self.anchor = term
            .track_grid_ref(active_top)
            .ok()
            .map(|t| (t, self.base + scrollback));
        SyncOutcome::EvictedTo(self.base)
    }

    /// Capture the logical-line layout before a column resize on the primary screen.
    pub(crate) fn begin_reflow(
        &mut self,
        term: &mut Terminal<'static, 'static>,
        old_cols: u16,
    ) -> Option<ReflowBefore> {
        self.sync(term);
        let old_base = self.base;
        let total = total_rows(term)?;
        let (layout, last_non_blank) = LineLayout::capture(term, old_cols, total)?;
        let anchor_row = last_non_blank.min(total.saturating_sub(1));
        let anchor_ref =
            text::point(term, 0, anchor_row).and_then(|at| term.track_grid_ref(at).ok())?;
        // Release the primary anchor during resize so Ghostty only tracks one extra pin.
        self.anchor = None;
        Some(ReflowBefore {
            old_base,
            layout,
            anchor_row,
            anchor_ref,
        })
    }

    /// Complete a column resize on the primary screen, returning a [`ReflowMap`]
    /// that maps pre-resize virtual rows to post-resize virtual rows.
    pub(crate) fn finish_reflow(
        &mut self,
        term: &Terminal<'static, 'static>,
        new_cols: u16,
        before: ReflowBefore,
    ) -> ReflowMap {
        let total_after = total_rows(term).unwrap_or(0);
        let scrollback_after = scrollback_rows(term);
        let anchor_after = screen_row_of(&before.anchor_ref, scrollback_after);
        drop(before.anchor_ref);

        // Reset virtual-row origin cleanly after reflow and re-establish the single anchor.
        self.base = 0;
        let active_top = Point::Active(PointCoordinate { x: 0, y: 0 });
        self.anchor = term
            .track_grid_ref(active_top)
            .ok()
            .map(|t| (t, scrollback_after));

        let Some(anchor_row_after) = anchor_after else {
            return ReflowMap::LostAll;
        };
        let Some((layout_after, _)) = LineLayout::capture(term, new_cols, total_after) else {
            return ReflowMap::LostAll;
        };
        let (anchor_line_before, _, _) = before.layout.line_of(before.anchor_row);
        let (anchor_line_after, _, _) = layout_after.line_of(anchor_row_after);
        let logical_delta = (anchor_line_after as i64) - (anchor_line_before as i64);

        ReflowMap::Mapped {
            old_base: before.old_base,
            before: before.layout,
            after: layout_after,
            logical_delta,
        }
    }
}

/// Snapshot captured immediately before `term.resize()` changes column width.
pub(crate) struct ReflowBefore {
    old_base: u64,
    layout: LineLayout,
    anchor_row: u64,
    anchor_ref: TrackedGridRef,
}

/// Maps pre-resize virtual rows to post-resize virtual rows (`base == 0`).
pub(crate) enum ReflowMap {
    /// Exact logical-line remap.
    Mapped {
        old_base: u64,
        before: LineLayout,
        after: LineLayout,
        logical_delta: i64,
    },
    /// The reflow anchor was lost (entire screen/scrollback replaced).
    LostAll,
}

impl ReflowMap {
    /// Remap a pre-resize virtual row.
    ///
    /// Returns `Some(new_vrow)` if the logical line survived, or `None` if it was
    /// evicted from the top of scrollback (or dropped). When `pin_to_end` is true
    /// and the old row was the last physical row of its logical line, the result
    /// lands on the last physical row of the reflowed logical line (so wrapped
    /// continuation rows keep the line's end marker).
    pub(crate) fn map(&self, old_vrow: u64, pin_to_end: bool) -> Option<u64> {
        let Self::Mapped {
            old_base,
            before,
            after,
            logical_delta,
        } = self
        else {
            return None;
        };
        let y_before = old_vrow.checked_sub(*old_base)?;
        if y_before >= before.total_rows {
            return None;
        }
        let (line_before, offset, old_len) = before.line_of(y_before);
        let line_after = (line_before as i64) + *logical_delta;
        if line_after < 0 {
            return None;
        }
        let pin_end = pin_to_end && offset + 1 >= old_len;
        after.row_of(line_after as u64, offset, pin_end)
    }
}

/// Partition of `0..total_rows` physical rows into logical (hard-newline) lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LineLayout {
    total_rows: u64,
    /// Start physical row of each logical line plus sentinel `total_rows`.
    /// `None` means every physical row is a 1-row logical line (no wraps).
    starts: Option<Vec<u64>>,
}

impl LineLayout {
    /// Build the logical-line partition of `0..total_rows` in O(bytes).
    /// Also returns the 0-based screen row of the last non-blank row.
    fn capture(
        term: &Terminal<'static, 'static>,
        cols: u16,
        total_rows: u64,
    ) -> Option<(Self, u64)> {
        if total_rows == 0 || cols == 0 {
            return Some((
                Self {
                    total_rows,
                    starts: None,
                },
                0,
            ));
        }
        let raw = format_plain(term, total_rows, cols, false)?;
        if raw.is_empty() {
            return Some((
                Self {
                    total_rows,
                    starts: None,
                },
                0,
            ));
        }
        let last_non_blank = raw.iter().filter(|&&b| b == b'\n').count() as u64;
        if !any_may_wrap(&raw, cols) {
            return Some((
                Self {
                    total_rows,
                    starts: None,
                },
                last_non_blank,
            ));
        }
        let unw = format_plain(term, total_rows, cols, true)?;
        let starts = build_line_starts(&raw, &unw, total_rows)
            .unwrap_or_else(|| fallback_line_starts(term, &raw, cols, total_rows));
        let starts = if starts.len() as u64 == total_rows + 1 {
            None
        } else {
            Some(starts)
        };
        Some((Self { total_rows, starts }, last_non_blank))
    }

    /// `(logical_line, offset_in_line, line_len)` for physical row `row`.
    fn line_of(&self, row: u64) -> (u64, u64, u64) {
        let Some(starts) = &self.starts else {
            return (row, 0, 1);
        };
        // `starts` has a sentinel `total_rows` at the end; clamp to the last line.
        let idx = starts
            .partition_point(|&s| s <= row)
            .saturating_sub(1)
            .min(starts.len().saturating_sub(2));
        let start = starts[idx];
        let end = starts[idx + 1];
        (
            idx as u64,
            row.saturating_sub(start),
            end.saturating_sub(start).max(1),
        )
    }

    /// Physical row for `(logical_line, offset)` after reflow.
    fn row_of(&self, logical_line: u64, offset: u64, pin_to_end: bool) -> Option<u64> {
        let Some(starts) = &self.starts else {
            return (logical_line < self.total_rows).then_some(logical_line);
        };
        let idx = usize::try_from(logical_line).ok()?;
        if idx + 1 >= starts.len() {
            return None;
        }
        let start = starts[idx];
        let len = starts[idx + 1].saturating_sub(start).max(1);
        if pin_to_end {
            Some(start + len - 1)
        } else {
            Some(start + offset.min(len - 1))
        }
    }
}

fn scrollback_rows(term: &Terminal<'static, 'static>) -> u64 {
    term.scrollback_rows()
        .ok()
        .and_then(|n| u64::try_from(n).ok())
        .unwrap_or(0)
}

fn total_rows(term: &Terminal<'static, 'static>) -> Option<u64> {
    u64::try_from(term.total_rows().ok()?).ok()
}

fn screen_row_of(tracked: &TrackedGridRef, scrollback: u64) -> Option<u64> {
    if let Ok(Some(point)) = tracked.point(PointSpace::Active) {
        return Some(scrollback + u64::from(point.y));
    }
    Some(u64::from(tracked.point(PointSpace::Screen).ok()??.y))
}

fn format_plain(
    term: &Terminal<'static, 'static>,
    total_rows: u64,
    cols: u16,
    unwrap: bool,
) -> Option<libghostty_vt::alloc::Bytes<'static>> {
    let start = term
        .grid_ref(Point::Screen(PointCoordinate { x: 0, y: 0 }))
        .ok()?;
    let end_y = u32::try_from(total_rows - 1).ok()?;
    let end = term
        .grid_ref(Point::Screen(PointCoordinate {
            x: cols - 1,
            y: end_y,
        }))
        .ok()?;
    let selection = Selection::new(start, end, false);
    let options = FormatOptions::new()
        .with_emit_format(Format::Plain)
        .with_unwrap(unwrap)
        .with_trim(true)
        .with_selection(&selection);
    term.format_selection_alloc(None, options).ok()?
}

/// Fast check: could ANY physical row in `raw` have soft-wrapped at `cols`?
fn any_may_wrap(raw: &[u8], cols: u16) -> bool {
    let threshold = usize::from(cols).saturating_sub(1);
    for line in raw.split(|&b| b == b'\n') {
        if line.is_ascii() {
            if line.len() >= threshold {
                return true;
            }
        } else if let Ok(s) = std::str::from_utf8(line) {
            if text::may_wrap(s, cols) {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

/// Derive logical-line start rows from `raw` (`unwrap = false`) and `unw` (`unwrap = true`).
/// Returns `None` if the two formatted streams ever fail to align (caller falls back).
fn build_line_starts(raw: &[u8], unw: &[u8], total_rows: u64) -> Option<Vec<u64>> {
    let mut starts = Vec::new();
    let mut j = 0usize;
    let mut prev_wrapped = false;
    let mut row = 0u64;

    for line in raw.split(|&b| b == b'\n') {
        if !prev_wrapped {
            starts.push(row);
        }
        if line.is_empty() {
            if prev_wrapped {
                // Blank row continuing a wrap: only ends the logical line when `unw` has '\n' or EOF.
                match unw.get(j) {
                    Some(&b'\n') => {
                        j += 1;
                        prev_wrapped = false;
                    }
                    None => {
                        prev_wrapped = false;
                    }
                    Some(_) => {
                        prev_wrapped = true;
                    }
                }
            } else {
                match unw.get(j) {
                    Some(&b'\n') => {
                        j += 1;
                        prev_wrapped = false;
                    }
                    None => {
                        prev_wrapped = false;
                    }
                    Some(_) => return None,
                }
            }
        } else {
            if prev_wrapped {
                // When a wrapped row ended with empty/space cells, `unw` emits those
                // spaces before the next row's text while `raw` trimmed them.
                let lead_spaces = line.iter().take_while(|&&b| b == b' ').count();
                let unw_spaces = unw[j..].iter().take_while(|&&b| b == b' ').count();
                if unw_spaces < lead_spaces {
                    return None;
                }
                j += unw_spaces - lead_spaces;
            }
            if unw.get(j..j + line.len()) != Some(line) {
                return None;
            }
            j += line.len();
            match unw.get(j) {
                Some(&b'\n') => {
                    j += 1;
                    prev_wrapped = false;
                }
                None => {
                    prev_wrapped = false;
                }
                Some(_) => {
                    prev_wrapped = true;
                }
            }
        }
        row += 1;
    }

    // Trailing blank rows omitted by the formatter are each single-row logical lines.
    while row < total_rows {
        starts.push(row);
        row += 1;
    }
    starts.push(total_rows);
    Some(starts)
}

/// Fallback when `build_line_starts` sees an unexpected mismatch: query `is_wrapped`
/// only for rows that could possibly wrap.
fn fallback_line_starts(
    term: &Terminal<'static, 'static>,
    raw: &[u8],
    cols: u16,
    total_rows: u64,
) -> Vec<u64> {
    let mut starts = Vec::new();
    let mut prev_wrapped = false;
    let mut row = 0u64;
    let threshold = usize::from(cols).saturating_sub(1);
    for line in raw.split(|&b| b == b'\n') {
        if !prev_wrapped {
            starts.push(row);
        }
        let could_wrap = if line.is_ascii() {
            line.len() >= threshold
        } else {
            std::str::from_utf8(line).map_or(true, |s| text::may_wrap(s, cols))
        };
        prev_wrapped = could_wrap && text::is_wrapped(term, row);
        row += 1;
    }
    while row < total_rows {
        starts.push(row);
        row += 1;
    }
    starts.push(total_rows);
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brute_force_starts(term: &Terminal<'static, 'static>) -> Vec<u64> {
        let total = total_rows(term).unwrap();
        let mut starts = Vec::new();
        let mut prev_wrapped = false;
        for row in 0..total {
            if !prev_wrapped {
                starts.push(row);
            }
            prev_wrapped = text::is_wrapped(term, row);
        }
        starts.push(total);
        starts
    }

    #[test]
    fn line_layout_matches_brute_force_with_wraps_and_wide_chars() {
        let mut term = Terminal::new(10, 8).unwrap();
        term.vt_write(
            concat!(
                "short\r\n",
                "\r\n",
                "1234567890wrapped_line\r\n",
                "   spaced_1234567890   indented\r\n",
                "日本語テスト文字列です\r\n",
                "tail",
            )
            .as_bytes(),
        );
        let total = total_rows(&term).unwrap();
        let (layout, _) = LineLayout::capture(&term, 10, total).unwrap();
        let expected = brute_force_starts(&term);
        let got = layout.starts.unwrap_or_else(|| (0..=total).collect());
        assert_eq!(got, expected);
    }

    #[test]
    fn line_layout_fast_path_when_nothing_wraps() {
        let mut term = Terminal::new(40, 8).unwrap();
        term.vt_write(b"line 0\r\nline 1\r\nline 2\r\n");
        let total = total_rows(&term).unwrap();
        let (layout, last_non_blank) = LineLayout::capture(&term, 40, total).unwrap();
        assert!(layout.starts.is_none());
        assert_eq!(last_non_blank, 2);
    }

    #[test]
    fn build_line_starts_handles_wrapped_spaces_and_blanks() {
        let raw = b"abc\n  def\n\nghi";
        let unw = b"abc     def\n\nghi";
        assert_eq!(build_line_starts(raw, unw, 5), Some(vec![0, 2, 3, 4, 5]));
    }
}
