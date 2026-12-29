//! Copy mode: a keyboard cursor over the screen and its history with vim motions and
//! selections, as in iTerm2's Copy Mode, tmux's copy mode and Alacritty's vi mode. The
//! terminal's cursor is hidden meanwhile and the program keeps running; the cursor and the
//! selection's anchor stay on their text while output scrolls it.

use libghostty_vt::Terminal;
use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::selection::Selection;
use libghostty_vt::terminal::{PointSpace, ScrollViewport};

use crate::text::{self, LineText, RowCells, ScreenPoint};
use crate::{KeyAction, KeyCode, KeyEvent, Mods, Vt};

/// What a key did in copy mode ([`Vt::copy_mode_key`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyModeKey {
    /// Moved, selected or nothing: keys without a use in copy mode are swallowed, so they
    /// never reach the program.
    Handled,
    /// `y` or Enter with a selection: copy this text. Copy mode ended.
    Copy(String),
    /// Copy mode ended (Escape without a selection, `q`, Ctrl-C, Enter without one).
    Exit,
    /// `/` or `?`: open the find bar. `n` and `N` then move to its matches.
    Find,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Selecting {
    Chars,
    /// Whole lines (soft-wrapped rows together).
    Lines,
    Block,
}

pub(crate) struct CopyMode {
    cursor: TrackedGridRef,
    /// Where the selection started, while selecting.
    anchor: Option<(TrackedGridRef, Selecting)>,
    /// The column `j` and `k` aim for, kept across shorter rows (vim's curswant).
    column: u16,
    /// A count being typed, as in `5j`.
    count: Option<u32>,
    /// `g` was typed: `gg` goes to the top.
    g: bool,
    /// Started on the alternate screen. Switching screens ends copy mode: its positions
    /// are on the other one.
    alt_screen: bool,
}

const MAX_COUNT: u32 = 9999;

/// A copy mode command, from a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Digit(u32),
    Left,
    Right,
    Up,
    Down,
    LineStart,
    FirstNonBlank,
    LineEnd,
    WordStart {
        big: bool,
    },
    WordBack {
        big: bool,
    },
    WordEnd {
        big: bool,
    },
    ViewTop,
    ViewMiddle,
    ViewBottom,
    G,
    Bottom,
    /// Viewport and cursor by this many half pages (negative: up).
    HalfPages(i8),
    /// The viewport by a row, the cursor kept in it (negative: up).
    ScrollRow(i8),
    Prompt {
        older: bool,
    },
    Select(Selecting),
    SwapEnds,
    Copy,
    CopyOrExit,
    Escape,
    Exit,
    Find,
    Match {
        older: bool,
    },
}

/// Whether copy mode has a command for `event` ([`Vt::copy_mode_key`]): a key sequence
/// does not start with it while copy mode is on.
pub fn is_copy_mode_command(event: &KeyEvent) -> bool {
    command(event).is_some()
}

fn command(event: &KeyEvent) -> Option<Command> {
    use Command::*;
    if event.mods.intersects(Mods::ALT | Mods::SUPER) {
        return None;
    }
    if event.mods.contains(Mods::CTRL) {
        let key = event
            .unshifted
            .or_else(|| event.text.as_deref()?.chars().next())?;
        return Some(match key.to_ascii_lowercase() {
            'u' => HalfPages(-1),
            'd' => HalfPages(1),
            'b' => HalfPages(-2),
            'f' => HalfPages(2),
            'y' => ScrollRow(-1),
            'e' => ScrollRow(1),
            'v' => Select(Selecting::Block),
            'c' => Exit,
            '[' => Escape,
            _ => return None,
        });
    }
    match event.code {
        KeyCode::ArrowLeft | KeyCode::Backspace => return Some(Left),
        KeyCode::ArrowRight => return Some(Right),
        KeyCode::ArrowUp => return Some(Up),
        KeyCode::ArrowDown => return Some(Down),
        KeyCode::Home => return Some(LineStart),
        KeyCode::End => return Some(LineEnd),
        KeyCode::PageUp => return Some(HalfPages(-2)),
        KeyCode::PageDown => return Some(HalfPages(2)),
        KeyCode::Escape => return Some(Escape),
        KeyCode::Enter | KeyCode::NumpadEnter => return Some(CopyOrExit),
        _ => {}
    }
    let mut chars = event.text.as_deref()?.chars();
    let key = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(match key {
        '0'..='9' => Digit(key.to_digit(10)?),
        'h' => Left,
        'l' | ' ' => Right,
        'j' => Down,
        'k' => Up,
        '^' => FirstNonBlank,
        '$' => LineEnd,
        'w' | 'W' => WordStart { big: key == 'W' },
        'b' | 'B' => WordBack { big: key == 'B' },
        'e' | 'E' => WordEnd { big: key == 'E' },
        'H' => ViewTop,
        'M' => ViewMiddle,
        'L' => ViewBottom,
        'g' => G,
        'G' => Bottom,
        '[' => Prompt { older: true },
        ']' => Prompt { older: false },
        'v' => Select(Selecting::Chars),
        'V' => Select(Selecting::Lines),
        'o' => SwapEnds,
        'y' => Copy,
        'q' => Exit,
        '/' | '?' => Find,
        'n' => Match { older: true },
        'N' => Match { older: false },
        _ => return None,
    })
}

impl Vt {
    /// Start copy mode at the cursor, or at the start of the viewport's last row while the
    /// cursor is out of view. Returns whether it started (it was not on already).
    pub fn enter_copy_mode(&mut self) -> bool {
        if self.copy_mode.is_some() {
            return false;
        }
        let Some(active_top) = self.active_top() else {
            return false;
        };
        let top = self.viewport_top();
        let rows = u64::from(self.size.rows);
        let cursor = self.cursor();
        let row = active_top + u64::from(cursor.row);
        let at = if (top..top + rows).contains(&row) {
            ScreenPoint::new(cursor.col, row)
        } else {
            ScreenPoint::new(0, top + rows - 1)
        };
        let Some(cursor) = text::point(&self.term, at.col, at.row)
            .and_then(|point| self.term.track_grid_ref(point).ok())
        else {
            return false;
        };
        self.copy_mode = Some(CopyMode {
            cursor,
            anchor: None,
            column: at.col,
            count: None,
            g: false,
            alt_screen: self.alt_screen(),
        });
        true
    }

    pub fn copy_mode(&self) -> bool {
        self.copy_mode.is_some()
    }

    /// End copy mode; a selection made in it goes too.
    pub fn exit_copy_mode(&mut self) {
        if self
            .copy_mode
            .take()
            .is_some_and(|mode| mode.anchor.is_some())
        {
            let _ = self.clear_selection();
        }
    }

    /// Where copy mode's cursor is, while it is on.
    pub fn copy_mode_cursor(&self) -> Option<ScreenPoint> {
        let mode = self
            .copy_mode
            .as_ref()
            .filter(|mode| mode.alt_screen == self.alt_screen())?;
        screen_point(&mode.cursor)
    }

    /// Handle a key in copy mode, vim style. Moving: `h` `j` `k` `l` and the arrows, `w`
    /// `b` `e` (`W` `B` `E`: words between blanks), `0` `^` `$`, `H` `M` `L` (top, middle,
    /// bottom of the view), `gg` `G` (oldest line, the cursor's line), Ctrl-U/D (half a
    /// page), Ctrl-B/F and Page Up/Down (a page), Ctrl-Y/E (scroll a row), `[` `]` (shell
    /// prompts), `n` `N` (find bar matches, older and newer); counts as in `5j`.
    /// Selecting: `v` characters, `V` lines, Ctrl-V a block, `o` the other end. `y` or
    /// Enter copies and ends; Escape drops the selection, then ends; `q` and Ctrl-C end.
    pub fn copy_mode_key(&mut self, event: &KeyEvent) -> CopyModeKey {
        if event.action == KeyAction::Release || event.composing {
            return CopyModeKey::Handled;
        }
        let Some(at) = self.copy_mode_cursor() else {
            self.exit_copy_mode();
            return CopyModeKey::Exit;
        };
        let Some(mode) = self.copy_mode.as_mut() else {
            return CopyModeKey::Exit;
        };
        let Some(command) = command(event) else {
            mode.count = None;
            mode.g = false;
            return CopyModeKey::Handled;
        };
        if let Command::Digit(digit) = command
            && (digit > 0 || mode.count.is_some())
        {
            mode.count = Some((mode.count.unwrap_or(0) * 10 + digit).min(MAX_COUNT));
            return CopyModeKey::Handled;
        }
        let count = mode.count.take().unwrap_or(1);
        let g = std::mem::take(&mut mode.g);
        let column = mode.column;
        let count_rows = u64::from(count);
        let last_row = self.last_row();
        let top = self.viewport_top();
        let rows = u64::from(self.size.rows);
        let bottom = (top + rows - 1).min(last_row);
        let term = &self.term;
        let mut cells = text::row_cells(term);
        // The new position and whether its column is the one to keep for `j` and `k`.
        let (target, keep_column) = match command {
            Command::Digit(_) | Command::LineStart => (line_start_of(term, at), true),
            Command::Left => (
                ScreenPoint::new(at.col.saturating_sub(clamp_u16(count)), at.row),
                true,
            ),
            Command::Right => (
                ScreenPoint::new(at.col.saturating_add(clamp_u16(count)), at.row),
                true,
            ),
            Command::Up => (
                ScreenPoint::new(column, at.row.saturating_sub(count_rows)),
                false,
            ),
            Command::Down => (ScreenPoint::new(column, at.row + count_rows), false),
            Command::FirstNonBlank => (first_non_blank(term, at, &mut cells), true),
            Command::LineEnd => (last_non_blank(term, at, &mut cells), true),
            Command::WordStart { big } => (
                repeat(at, count, |p| word_start(term, p, big, &mut cells)),
                true,
            ),
            Command::WordBack { big } => (
                repeat(at, count, |p| word_back(term, p, big, &mut cells)),
                true,
            ),
            Command::WordEnd { big } => (
                repeat(at, count, |p| word_end(term, p, big, &mut cells)),
                true,
            ),
            Command::ViewTop => (
                ScreenPoint::new(column, (top + count_rows - 1).min(bottom)),
                false,
            ),
            Command::ViewMiddle => (ScreenPoint::new(column, top + (bottom - top) / 2), false),
            Command::ViewBottom => (
                ScreenPoint::new(column, bottom.saturating_sub(count_rows - 1).max(top)),
                false,
            ),
            Command::G if g => (ScreenPoint::new(0, 0), true),
            Command::G => {
                if let Some(mode) = self.copy_mode.as_mut() {
                    mode.g = true;
                }
                return CopyModeKey::Handled;
            }
            Command::Bottom => {
                let row = self.active_top().unwrap_or(0) + u64::from(self.cursor().row);
                (ScreenPoint::new(0, row), true)
            }
            Command::HalfPages(halves) => {
                let page = i64::try_from((rows / 2).max(1)).unwrap_or(1);
                let delta = i64::from(halves) * i64::from(count) * page;
                self.term
                    .scroll_viewport(ScrollViewport::Delta(delta.try_into().unwrap_or(0)));
                let row = at.row.saturating_add_signed(delta).min(last_row);
                (ScreenPoint::new(column, row), false)
            }
            Command::ScrollRow(delta) => {
                let delta = i64::from(delta) * i64::from(count);
                self.term
                    .scroll_viewport(ScrollViewport::Delta(delta.try_into().unwrap_or(0)));
                let top = self.viewport_top();
                let bottom = (top + rows - 1).min(last_row);
                (ScreenPoint::new(column, at.row.clamp(top, bottom)), false)
            }
            Command::Prompt { older } => match self.prompt_from(at.row, older, count) {
                Some(row) => (ScreenPoint::new(0, row), true),
                None => return CopyModeKey::Handled,
            },
            Command::Match { older } => {
                if !self.search_active() {
                    return CopyModeKey::Handled;
                }
                self.search_select(older);
                match self.search.as_ref().and_then(|s| s.selected_match()) {
                    Some(found) => (found.start, true),
                    None => return CopyModeKey::Handled,
                }
            }
            Command::Select(kind) => {
                self.toggle_selecting(kind, at);
                return CopyModeKey::Handled;
            }
            Command::SwapEnds => match self.swap_ends(at) {
                Some(target) => (target, true),
                None => return CopyModeKey::Handled,
            },
            Command::Copy | Command::CopyOrExit => {
                if !self.has_selection() {
                    if command == Command::Copy {
                        return CopyModeKey::Handled;
                    }
                    self.exit_copy_mode();
                    return CopyModeKey::Exit;
                }
                let text = self.selection_text().unwrap_or_default();
                self.copy_mode = None;
                let _ = self.clear_selection();
                return CopyModeKey::Copy(text);
            }
            Command::Escape => {
                let selecting = self
                    .copy_mode
                    .as_mut()
                    .and_then(|mode| mode.anchor.take())
                    .is_some();
                if selecting || self.has_selection() {
                    let _ = self.clear_selection();
                    return CopyModeKey::Handled;
                }
                self.exit_copy_mode();
                return CopyModeKey::Exit;
            }
            Command::Exit => {
                self.exit_copy_mode();
                return CopyModeKey::Exit;
            }
            Command::Find => return CopyModeKey::Find,
        };
        self.place_copy_cursor(target, keep_column);
        CopyModeKey::Handled
    }

    /// Move copy mode's cursor (clamped to the screen, off the right half of a wide
    /// character), stretch the selection to it and scroll it into view.
    fn place_copy_cursor(&mut self, target: ScreenPoint, keep_column: bool) {
        let row = target.row.min(self.last_row());
        let mut col = target.col.min(self.size.cols.saturating_sub(1));
        if col > 0 && text::is_wide_tail(&self.term, col, row) {
            col -= 1;
        }
        let Some(point) = text::point(&self.term, col, row) else {
            return;
        };
        let Some(mode) = self.copy_mode.as_mut() else {
            return;
        };
        if mode.cursor.set(&mut self.term, point).is_err() {
            return;
        }
        if keep_column {
            mode.column = col;
        }
        self.select_to_copy_cursor();
        let top = self.viewport_top();
        let rows = u64::from(self.size.rows);
        let new_top = if row < top {
            row
        } else if row >= top + rows {
            row + 1 - rows
        } else {
            return;
        };
        self.term.scroll_viewport(ScrollViewport::Row(
            usize::try_from(new_top).unwrap_or(usize::MAX),
        ));
    }

    /// `v`, `V`, Ctrl-V: start selecting this way, switch to it, or stop when it is the
    /// current way.
    fn toggle_selecting(&mut self, kind: Selecting, at: ScreenPoint) {
        let Some(mode) = self.copy_mode.as_mut() else {
            return;
        };
        match &mut mode.anchor {
            Some((_, current)) if *current == kind => {
                mode.anchor = None;
                let _ = self.clear_selection();
                return;
            }
            Some((_, current)) => *current = kind,
            None => {
                let Some(anchor) = text::point(&self.term, at.col, at.row)
                    .and_then(|point| self.term.track_grid_ref(point).ok())
                else {
                    return;
                };
                mode.anchor = Some((anchor, kind));
            }
        }
        self.select_to_copy_cursor();
    }

    /// `o`: the cursor goes to the selection's other end, which stays at the cursor's.
    /// Returns where the cursor goes.
    fn swap_ends(&mut self, at: ScreenPoint) -> Option<ScreenPoint> {
        let point = text::point(&self.term, at.col, at.row)?;
        let mode = self.copy_mode.as_mut()?;
        let (anchor, _) = mode.anchor.as_mut()?;
        let other = screen_point(anchor)?;
        anchor.set(&mut self.term, point).ok()?;
        Some(other)
    }

    /// Select from the anchor to the cursor, the way the selection goes.
    fn select_to_copy_cursor(&self) {
        let Some(mode) = &self.copy_mode else {
            return;
        };
        let Some((anchor, kind)) = &mode.anchor else {
            return;
        };
        let (Some(from), Some(to)) = (screen_point(anchor), screen_point(&mode.cursor)) else {
            return;
        };
        let (from, to) = match kind {
            Selecting::Chars | Selecting::Block => (from, to),
            Selecting::Lines => (
                ScreenPoint::new(0, text::line_start(&self.term, from.row.min(to.row))),
                ScreenPoint::new(
                    self.size.cols.saturating_sub(1),
                    text::line_end(&self.term, from.row.max(to.row)),
                ),
            ),
        };
        let cell = |p: ScreenPoint| {
            let point = text::point(&self.term, p.col, p.row)?;
            self.term.grid_ref(point).ok()
        };
        if let (Some(from), Some(to)) = (cell(from), cell(to)) {
            let selection = Selection::new(from, to, *kind == Selecting::Block);
            let _ = self.term.set_selection(Some(&selection));
        }
    }

    /// The row of the `count`th prompt above (`older`) or below `row`.
    fn prompt_from(&self, row: u64, older: bool, count: u32) -> Option<u64> {
        let mut rows: Vec<u64> = if self.alt_screen() {
            self.alt_marks.iter().map(|m| m.row).collect()
        } else {
            self.primary_marks
                .iter()
                .filter_map(|m| self.primary_rows.to_screen(m.row))
                .collect()
        };
        rows.sort_unstable();
        rows.dedup();
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        if older {
            let before = rows.partition_point(|&r| r < row);
            before.checked_sub(count).map(|i| rows[i])
        } else {
            let after = rows.partition_point(|&r| r <= row);
            rows.get(after + count - 1).copied()
        }
    }

    fn active_top(&self) -> Option<u64> {
        u64::try_from(self.term.scrollback_rows().ok()?).ok()
    }

    fn last_row(&self) -> u64 {
        self.term
            .total_rows()
            .ok()
            .and_then(|total| u64::try_from(total).ok())
            .unwrap_or(1)
            .saturating_sub(1)
    }
}

fn screen_point(r: &TrackedGridRef) -> Option<ScreenPoint> {
    let point = r.point(PointSpace::Screen).ok()??;
    Some(ScreenPoint::new(point.x, u64::from(point.y)))
}

fn clamp_u16(count: u32) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

/// `step` up to `count` times from `at`, as far as it goes.
fn repeat(
    at: ScreenPoint,
    count: u32,
    mut step: impl FnMut(ScreenPoint) -> Option<ScreenPoint>,
) -> ScreenPoint {
    let mut at = at;
    for _ in 0..count {
        match step(at) {
            Some(next) => at = next,
            None => break,
        }
    }
    at
}

/// The logical line through `row`; a blank one has no text.
fn logical_line(term: &Terminal<'static, 'static>, row: u64) -> LineText {
    text::line_through(term, row).unwrap_or_else(|| {
        let mut line = LineText::default();
        line.push_row(row, "");
        line
    })
}

fn line_rows(line: &LineText, row: u64) -> (u64, u64) {
    line.row_span().unwrap_or((row, row))
}

fn total_rows(term: &Terminal<'static, 'static>) -> u64 {
    term.total_rows()
        .ok()
        .and_then(|total| u64::try_from(total).ok())
        .unwrap_or(0)
}

/// Word characters, other non-blanks, blanks: vim's classes (WORDs only tell blanks apart).
fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn line_start_of(term: &Terminal<'static, 'static>, at: ScreenPoint) -> ScreenPoint {
    ScreenPoint::new(0, text::line_start(term, at.row))
}

fn first_non_blank(
    term: &Terminal<'static, 'static>,
    at: ScreenPoint,
    cells: &mut RowCells,
) -> ScreenPoint {
    let line = logical_line(term, at.row);
    match line.text().char_indices().find(|(_, c)| !c.is_whitespace()) {
        Some((byte, _)) => line.cell_of(term, byte, cells),
        None => line_start_of(term, at),
    }
}

fn last_non_blank(
    term: &Terminal<'static, 'static>,
    at: ScreenPoint,
    cells: &mut RowCells,
) -> ScreenPoint {
    let line = logical_line(term, at.row);
    match line
        .text()
        .char_indices()
        .rfind(|(_, c)| !c.is_whitespace())
    {
        Some((byte, _)) => line.cell_of(term, byte, cells),
        None => line_start_of(term, at),
    }
}

/// `w`: the start of the next word, on a later line when this one has no more (a blank
/// line counts as a word, as in vim).
fn word_start(
    term: &Terminal<'static, 'static>,
    at: ScreenPoint,
    big: bool,
    cells: &mut RowCells,
) -> Option<ScreenPoint> {
    let line = logical_line(term, at.row);
    let text = line.text();
    let byte = line.byte_at_or_end(term, at.row, at.col, cells)?;
    let mut chars = text[byte..]
        .char_indices()
        .map(|(i, c)| (byte + i, class(c, big)))
        .peekable();
    if let Some(&(_, under)) = chars.peek()
        && under != 0
    {
        while chars.next_if(|&(_, c)| c == under).is_some() {}
    }
    while chars.next_if(|&(_, c)| c == 0).is_some() {}
    if let Some((next, _)) = chars.next() {
        return Some(line.cell_of(term, next, cells));
    }
    let row = line_rows(&line, at.row).1 + 1;
    if row >= total_rows(term) {
        return None;
    }
    let line = logical_line(term, row);
    Some(
        match line.text().char_indices().find(|(_, c)| !c.is_whitespace()) {
            Some((byte, _)) => line.cell_of(term, byte, cells),
            None => ScreenPoint::new(0, line_rows(&line, row).0),
        },
    )
}

/// The start of the word that ends before `byte` in `text`, if any.
fn word_start_before(text: &str, byte: usize, big: bool) -> Option<usize> {
    let mut chars = text[..byte]
        .char_indices()
        .rev()
        .map(|(i, c)| (i, class(c, big)))
        .peekable();
    while chars.next_if(|&(_, c)| c == 0).is_some() {}
    let (mut start, word) = chars.next()?;
    while let Some((i, _)) = chars.next_if(|&(_, c)| c == word) {
        start = i;
    }
    Some(start)
}

/// `b`: the start of this word, or of the one before, on an earlier line when this one has
/// none before (a blank line counts as a word).
fn word_back(
    term: &Terminal<'static, 'static>,
    at: ScreenPoint,
    big: bool,
    cells: &mut RowCells,
) -> Option<ScreenPoint> {
    let line = logical_line(term, at.row);
    let byte = line.byte_at_or_end(term, at.row, at.col, cells)?;
    if let Some(start) = word_start_before(line.text(), byte, big) {
        return Some(line.cell_of(term, start, cells));
    }
    let first = line_rows(&line, at.row).0;
    let line = logical_line(term, first.checked_sub(1)?);
    let text = line.text();
    Some(match word_start_before(text, text.len(), big) {
        Some(start) => line.cell_of(term, start, cells),
        None => ScreenPoint::new(0, line_rows(&line, first - 1).0),
    })
}

/// The last character of the word starting at or after `byte` in `text`, if any.
fn word_end_from(text: &str, byte: usize, big: bool) -> Option<usize> {
    let mut chars = text[byte..]
        .char_indices()
        .map(|(i, c)| (byte + i, class(c, big)))
        .peekable();
    while chars.next_if(|&(_, c)| c == 0).is_some() {}
    let (mut end, word) = chars.next()?;
    while let Some((i, _)) = chars.next_if(|&(_, c)| c == word) {
        end = i;
    }
    Some(end)
}

/// `e`: the end of this word, or of the next, on a later line when this one has no more
/// (blank lines are passed over, as in vim).
fn word_end(
    term: &Terminal<'static, 'static>,
    at: ScreenPoint,
    big: bool,
    cells: &mut RowCells,
) -> Option<ScreenPoint> {
    let line = logical_line(term, at.row);
    let text = line.text();
    let byte = line.byte_at_or_end(term, at.row, at.col, cells)?;
    // From the character after the cursor, so a cursor at a word's end moves on.
    let after = text[byte..]
        .chars()
        .next()
        .map_or(byte, |c| byte + c.len_utf8());
    if let Some(end) = word_end_from(text, after, big) {
        return Some(line.cell_of(term, end, cells));
    }
    let total = total_rows(term);
    let mut row = line_rows(&line, at.row).1 + 1;
    while row < total {
        let line = logical_line(term, row);
        if let Some(end) = word_end_from(line.text(), 0, big) {
            return Some(line.cell_of(term, end, cells));
        }
        row = line_rows(&line, row).1 + 1;
    }
    None
}
