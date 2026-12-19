//! The visible screen as plain text for screen readers (VoiceOver, UI Automation, AT-SPI):
//! one line per viewport row, with the cursor and the selection as offsets into it.

use std::ops::Range;

use libghostty_vt::Terminal;

use crate::text::{RowCells, ScreenPoint, row_cells, rows_text};

/// The viewport as text. Offsets count Unicode scalar values (AT-SPI); the `_utf16`
/// variants count UTF-16 code units (NSAccessibility, UI Automation).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessibilityText {
    /// The rows top to bottom, each a line ending in `\n` except the last; trailing blanks
    /// are left out, except up to the cursor.
    pub text: String,
    /// Where each row starts in `text`, one entry per viewport row.
    pub line_starts: Vec<usize>,
    pub line_starts_utf16: Vec<usize>,
    /// The cursor, when it is in the viewport.
    pub cursor: Option<usize>,
    pub cursor_utf16: Option<usize>,
    /// The visible part of the selection, in reading order.
    pub selection: Option<Range<usize>>,
    pub selection_utf16: Option<Range<usize>>,
}

/// One viewport row: its text and where it starts in the whole text.
struct Line {
    y: u64,
    text: String,
    start: usize,
    start_utf16: usize,
}

pub(crate) fn accessibility_text(
    term: &Terminal<'static, 'static>,
    top: u64,
    rows: u16,
    cursor: Option<ScreenPoint>,
    selection: Option<(ScreenPoint, ScreenPoint)>,
) -> AccessibilityText {
    let bottom = top + u64::from(rows);
    let text = rows_text(term, top..bottom).unwrap_or_default();
    let mut row_texts: Vec<String> = text
        .split('\n')
        .map(|row| row.trim_end().to_owned())
        .collect();
    row_texts.resize(usize::from(rows), String::new());
    let mut cells = row_cells(term);
    // Spaces up to the cursor, so its place exists in the text.
    if let Some(cursor) = cursor.filter(|c| (top..bottom).contains(&c.row)) {
        let row = &mut row_texts[usize::try_from(cursor.row - top).unwrap_or(0)];
        let width = row_width(term, cursor.row, row, &mut cells);
        for _ in width..usize::from(cursor.col) {
            row.push(' ');
        }
    }

    let mut out = AccessibilityText::default();
    let mut lines = Vec::with_capacity(row_texts.len());
    let (mut chars, mut utf16) = (0, 0);
    for (i, row) in row_texts.into_iter().enumerate() {
        if i > 0 {
            out.text.push('\n');
            chars += 1;
            utf16 += 1;
        }
        out.line_starts.push(chars);
        out.line_starts_utf16.push(utf16);
        chars += row.chars().count();
        utf16 += row.encode_utf16().count();
        out.text.push_str(&row);
        lines.push(Line {
            y: top + i as u64,
            text: row,
            start: out.line_starts[i],
            start_utf16: out.line_starts_utf16[i],
        });
    }

    let line_of = |y: u64| lines.get(usize::try_from(y.checked_sub(top)?).ok()?);
    if let Some(cursor) = cursor
        && let Some(line) = line_of(cursor.row)
    {
        let byte = cell_of(term, line, cursor.col, &mut cells).start;
        (out.cursor, out.cursor_utf16) = offsets(line, byte);
    }
    if let Some((start, end)) = selection {
        // The visible part: from the top row when it starts above, to the end of the
        // bottom row when it ends below.
        let first = line_of(start.row.max(top));
        let last = line_of(end.row.min(bottom.saturating_sub(1)));
        if let (Some(first), Some(last)) = (first, last)
            && start.row < bottom
            && end.row >= top
        {
            let from = if start.row < top {
                0
            } else {
                cell_of(term, first, start.col, &mut cells).start
            };
            let to = if end.row >= bottom {
                last.text.len()
            } else {
                cell_of(term, last, end.col, &mut cells).end
            };
            let (from, from_utf16) = offsets(first, from);
            let (to, to_utf16) = offsets(last, to);
            if let (Some(from), Some(from_utf16), Some(to), Some(to_utf16)) =
                (from, from_utf16, to, to_utf16)
            {
                out.selection = Some(from..to.max(from));
                out.selection_utf16 = Some(from_utf16..to_utf16.max(from_utf16));
            }
        }
    }
    out
}

/// Columns the row's text takes.
fn row_width(term: &Terminal<'static, 'static>, y: u64, text: &str, cells: &mut RowCells) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    (0..u16::MAX)
        .take_while(|&col| cells.cell_at(term, y, text, col).is_some())
        .count()
}

/// The bytes of the line's text in the cell at `col`; empty at the end of the text past
/// it.
fn cell_of(
    term: &Terminal<'static, 'static>,
    line: &Line,
    col: u16,
    cells: &mut RowCells,
) -> Range<usize> {
    let end = line.text.len();
    if line.text.is_ascii() {
        let col = usize::from(col);
        return if col < end { col..col + 1 } else { end..end };
    }
    cells
        .cell_at(term, line.y, &line.text, col)
        .unwrap_or(end..end)
}

/// Scalar and UTF-16 offsets in the whole text of a byte in a line.
fn offsets(line: &Line, byte: usize) -> (Option<usize>, Option<usize>) {
    let before = &line.text[..byte.min(line.text.len())];
    (
        Some(line.start + before.chars().count()),
        Some(line.start_utf16 + before.encode_utf16().count()),
    )
}
