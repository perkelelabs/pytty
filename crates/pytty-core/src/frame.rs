//! Turns the engine's render state into a [`Frame`]: every colour resolved against the
//! theme (palette, bold-as-bright, inverse, faint, selection, minimum contrast), cursor and
//! overlays placed, and rows that did not change left untouched.

use pytty_frame::{
    Attrs, Badge, Cell, CellRect, Cursor, CursorShape, Frame, Overlay, OverlayKind, Preedit, Rgb,
    Row, RowTimestamp, Style, Timestamps,
};
use pytty_vt::{CellFlags, Dirty, RenderFrame, ScreenPoint, TermColors, Vt, VtCell, VtColor};

use crate::theme::Theme;

/// How much of the foreground timestamps take, over the background: dimmed, still legible.
const TIMESTAMP_ALPHA: u8 = 0x99;

/// Per-call state the frame depends on besides the terminal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameInputs<'a> {
    pub(crate) focused: bool,
    /// Blink phase of a blinking cursor.
    pub(crate) cursor_blink_on: bool,
    /// Redraw everything (theme change, first frame).
    pub(crate) force_full: bool,
    /// The link under the pointer, and the one the frame shows now.
    pub(crate) hover: Option<HoverSpan>,
    pub(crate) hover_drawn: Option<HoverSpan>,
    /// Text the input method is composing, with the caret as a byte offset.
    pub(crate) preedit: Option<(&'a str, usize)>,
    /// How many cells before the cursor `preedit` starts: a predicted echo can replace text.
    pub(crate) preedit_back: u16,
    /// `preedit` is a predicted echo.
    pub(crate) preedit_echo: bool,
    /// The badge text, interpolated.
    pub(crate) badge: Option<&'a str>,
    /// The visual bell's flash, 0.0 to 1.0.
    pub(crate) flash: f32,
    /// The pane is in its window's broadcast group.
    pub(crate) broadcast: bool,
    /// While timestamps are shown: (viewport row, local time) for rows with a time.
    pub(crate) timestamps: Option<&'a [(u16, String)]>,
    /// Rows that repeat the time above get a mark.
    pub(crate) repeat_mark: bool,
    /// Show prompt marks in the left gutter.
    pub(crate) prompt_marks: bool,
}

/// Cells from `start` to `end` (inclusive, viewport rows and columns), reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HoverSpan {
    start: (u16, u16),
    end: (u16, u16),
}

impl HoverSpan {
    /// The visible part of the cells from `start` to `end`.
    pub(crate) fn visible(vt: &Vt, start: ScreenPoint, end: ScreenPoint) -> Option<Self> {
        let top = vt.viewport_top();
        let size = vt.size();
        let bottom = top + u64::from(size.rows);
        if end.row < top || start.row >= bottom {
            return None;
        }
        let row = |r: u64| u16::try_from(r - top).unwrap_or(u16::MAX);
        let start = if start.row < top {
            (0, 0)
        } else {
            (row(start.row), start.col)
        };
        let end = if end.row >= bottom {
            (size.rows - 1, size.cols.saturating_sub(1))
        } else {
            (row(end.row), end.col)
        };
        Some(Self { start, end })
    }

    fn contains(self, row: u16, col: u16) -> bool {
        (self.start..=self.end).contains(&(row, col))
    }

    fn rows(self) -> std::ops::RangeInclusive<u16> {
        self.start.0..=self.end.0
    }
}

/// Update `frame` from `render`. Returns whether anything visible changed.
pub(crate) fn fill(
    frame: &mut Frame,
    render: &mut RenderFrame<'_>,
    theme: &Theme,
    inputs: FrameInputs<'_>,
) -> pytty_vt::Result<bool> {
    let cols = render.cols();
    let rows = render.rows();
    let geometry_changed = frame.cols != cols || frame.rows.len() != usize::from(rows);
    let dirty = render.dirty();
    let full = inputs.force_full || geometry_changed || dirty == Dirty::Full;

    let images = render.take_images();
    let images_changed =
        images.placements != frame.images || !images.new.is_empty() || !images.dropped.is_empty();
    frame.images = images.placements;
    frame.new_images = images.new;
    frame.dropped_images = images.dropped;
    frame.cols = cols;
    frame.rows.resize_with(usize::from(rows), Row::default);
    frame.full_redraw = full;
    for row in &mut frame.rows {
        row.dirty = full;
    }
    let colors = render.colors();
    let triggers = render.trigger_highlights();
    let overlays = overlays(render, theme, &triggers, inputs.prompt_marks);
    // Trigger highlights can recolour text: (row, first column, last column, colour).
    let trigger_text: Vec<(u16, u16, u16, Rgb)> = if triggers.is_empty() {
        Vec::new()
    } else {
        triggers
            .iter()
            .filter_map(|h| Some((h.row, h.start, h.end, h.text?)))
            .collect()
    };
    // Minimum contrast holds against what fills leave under the text, and highlights may
    // recolour it, so rows whose fills changed are resolved again.
    let contrast = theme.minimum_contrast > 1.0;
    let has_fills = contrast && overlays.iter().any(|o| o.kind.fill_alpha().is_some());
    let highlighted = overlays
        .iter()
        .chain(&frame.overlays)
        .any(|o| o.kind == OverlayKind::TriggerHighlight);
    let refills: Vec<u16> = if (contrast || highlighted) && !full {
        (0..rows)
            .filter(|&y| fills(&overlays, y).ne(fills(&frame.overlays, y)))
            .collect()
    } else {
        Vec::new()
    };
    let mut any_row = false;
    if full || dirty != Dirty::Clean || !refills.is_empty() {
        let only_dirty = !full && refills.is_empty();
        render.for_each_row(only_dirty, |view| {
            if !(full || view.dirty || refills.contains(&view.y)) {
                return;
            }
            let Some(row) = frame.rows.get_mut(usize::from(view.y)) else {
                return;
            };
            any_row = true;
            row.dirty = true;
            row.wrapped = view.wrapped;
            row.cells.clear();
            let row_fills: Vec<_> = if has_fills {
                fills(&overlays, view.y).collect()
            } else {
                Vec::new()
            };
            row.cells
                .extend(view.cells.iter().enumerate().map(|(x, cell)| {
                    let x = u16::try_from(x).unwrap_or(u16::MAX);
                    let selected = view.selection.is_some_and(|(s, e)| (s..=e).contains(&x));
                    let fill = if row_fills.is_empty() {
                        None
                    } else {
                        row_fills
                            .iter()
                            .rev()
                            .find(|(start, end, ..)| (*start..*end).contains(&x))
                            .map(|&(_, _, color, alpha)| (color, alpha))
                    };
                    let mut cell = resolve_cell(cell, selected, fill, &colors, theme);
                    if !trigger_text.is_empty()
                        && let Some(&(.., text)) =
                            trigger_text.iter().rev().find(|&&(row, start, end, _)| {
                                row == view.y && (start..=end).contains(&x)
                            })
                    {
                        cell.style.fg = text;
                    }
                    cell
                }));
            row.cells.resize(usize::from(cols), blank_cell(&colors));
        })?;
    }
    render.mark_clean()?;
    let hover_changed = underline_hover(frame, inputs.hover, inputs.hover_drawn);

    let cursor = cursor(frame, render, theme, &colors, inputs);
    let mut overlays = overlays;
    // The cursor guide marks the cursor's row, also while a blinking cursor is off.
    if let Some(guide) = theme.cursor_guide
        && let state = render.cursor()
        && state.visible
        && let Some(at) = state.position
    {
        overlays.push(Overlay {
            kind: OverlayKind::CursorGuide,
            rect: CellRect {
                col: 0,
                row: at.row,
                cols,
                rows: 1,
            },
            color: guide,
        });
    }
    let badge = inputs
        .badge
        .filter(|text| !text.is_empty())
        .map(|text| Badge {
            text: text.to_owned(),
            color: theme.badge_color.unwrap_or(colors.foreground),
            alpha: theme.badge_alpha,
            position: theme.badge_position,
        });
    // The composition sits at the cursor, also while the program hides it.
    let preedit = inputs.preedit.and_then(|(text, caret)| {
        let at = render.cursor().position?;
        let col = at.col.checked_sub(inputs.preedit_back)?;
        // The renderer moves a composition to the left when it is too long. A predicted echo
        // stays in its place, and the rest of it shows when the program wrapped the line.
        let room = usize::from(render.cols().saturating_sub(col));
        let end = (text.char_indices().nth(room)).filter(|_| inputs.preedit_echo);
        let text = end.map_or(text, |(end, _)| &text[..end]);
        Some(Preedit {
            text: text.to_owned(),
            cursor_byte: caret.min(text.len()),
            col,
            row: at.row,
            fg: colors.foreground,
            bg: colors.background,
        })
    });
    // Blank rows go without: nothing to date there, and a cleared screen shows no old times.
    let has_text = |row: u16| {
        frame
            .rows
            .get(usize::from(row))
            .is_some_and(|row| row.cells.iter().any(|cell| !cell.text.trim().is_empty()))
    };
    let timestamps = inputs.timestamps.map(|rows| Timestamps {
        color: colors.foreground.over(colors.background, TIMESTAMP_ALPHA),
        repeat_mark: inputs.repeat_mark,
        rows: rows
            .iter()
            .filter(|(row, _)| has_text(*row))
            .map(|(row, text)| RowTimestamp {
                row: *row,
                text: text.as_str().into(),
            })
            .collect(),
    });
    let background = colors.background;
    let changed = full
        || any_row
        || images_changed
        || hover_changed
        || preedit != frame.preedit
        || cursor != frame.cursor
        || overlays != frame.overlays
        || background != frame.background
        || theme.background_opacity != frame.background_opacity
        || badge != frame.badge
        || inputs.flash != frame.flash
        || inputs.broadcast != frame.broadcast
        || timestamps != frame.timestamps;
    frame.cursor = cursor;
    frame.preedit = preedit;
    frame.overlays = overlays;
    frame.background = background;
    frame.background_opacity = theme.background_opacity;
    frame.badge = badge;
    frame.flash = inputs.flash;
    frame.broadcast = inputs.broadcast;
    frame.timestamps = timestamps;
    Ok(changed)
}

/// The fills (overlays drawn under the text) on row `y`, in drawing order: start and end
/// column (exclusive), colour and opacity.
fn fills(overlays: &[Overlay], y: u16) -> impl Iterator<Item = (u16, u16, Rgb, u8)> + '_ {
    overlays.iter().filter_map(move |overlay| {
        let alpha = overlay.kind.fill_alpha()?;
        let rect = overlay.rect;
        (rect.row..rect.row.saturating_add(rect.rows))
            .contains(&y)
            .then(|| {
                (
                    rect.col,
                    rect.col.saturating_add(rect.cols),
                    overlay.color,
                    alpha,
                )
            })
    })
}

/// Mark the cells of the link under the pointer `HOVERED_LINK` (again, on rows the engine
/// rewrote) and unmark the previous one; rows that change are flagged dirty.
fn underline_hover(frame: &mut Frame, now: Option<HoverSpan>, drawn: Option<HoverSpan>) -> bool {
    let mut changed = false;
    let rows = now.into_iter().chain(drawn).flat_map(HoverSpan::rows);
    for y in rows {
        let Some(row) = frame.rows.get_mut(usize::from(y)) else {
            continue;
        };
        for (x, cell) in row.cells.iter_mut().enumerate() {
            let x = u16::try_from(x).unwrap_or(u16::MAX);
            let hovered = now.is_some_and(|span| span.contains(y, x));
            if cell.style.attrs.contains(Attrs::HOVERED_LINK) != hovered {
                cell.style.attrs.set(Attrs::HOVERED_LINK, hovered);
                row.dirty = true;
                changed = true;
            }
        }
    }
    changed
}

fn blank_cell(colors: &TermColors) -> Cell {
    Cell {
        style: Style {
            fg: colors.foreground,
            bg: colors.background,
            ..Style::default()
        },
        ..Cell::default()
    }
}

fn color(color: VtColor, default: Rgb, palette: &[Rgb; 256]) -> Rgb {
    match color {
        VtColor::Default => default,
        VtColor::Palette(i) => palette[usize::from(i)],
        VtColor::Rgb(rgb) => rgb,
    }
}

/// A cell's final colours and attributes; `fill` is a translucent fill drawn under its text
/// (colour and opacity), which the text keeps its minimum contrast against.
fn resolve_cell(
    cell: &VtCell,
    selected: bool,
    fill: Option<(Rgb, u8)>,
    colors: &TermColors,
    theme: &Theme,
) -> Cell {
    let flags = cell.flags;
    let fg_index = match cell.fg {
        VtColor::Palette(i) => {
            VtColor::Palette(theme.text_index(i, flags.contains(CellFlags::BOLD)))
        }
        other => other,
    };
    let mut fg = color(fg_index, colors.foreground, &colors.palette);
    let mut bg = color(cell.bg, colors.background, &colors.palette);
    if flags.contains(CellFlags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if flags.contains(CellFlags::FAINT) {
        fg = bg.mix(fg, theme.faint_opacity);
    }
    if selected {
        (fg, bg) = theme.selected(fg, bg);
    }
    if theme.minimum_contrast > 1.0 {
        let under = fill.map_or(bg, |(color, alpha)| color.over(bg, alpha));
        fg = theme.ensure_contrast(fg, under);
    }

    let mut attrs = Attrs::empty();
    for (flag, attr) in [
        (CellFlags::BOLD, Attrs::BOLD),
        (CellFlags::ITALIC, Attrs::ITALIC),
        (CellFlags::STRIKETHROUGH, Attrs::STRIKETHROUGH),
        (CellFlags::OVERLINE, Attrs::OVERLINE),
        (CellFlags::INVISIBLE, Attrs::INVISIBLE),
        (CellFlags::HYPERLINK, Attrs::HYPERLINK),
    ] {
        attrs.set(attr, flags.contains(flag));
    }
    Cell {
        text: cell.text.clone(),
        width: cell.width,
        style: Style {
            fg,
            bg,
            underline_color: (cell.underline_color != VtColor::Default)
                .then(|| color(cell.underline_color, fg, &colors.palette)),
            underline: cell.underline,
            attrs,
        },
    }
}

fn cursor(
    frame: &Frame,
    render: &RenderFrame<'_>,
    theme: &Theme,
    colors: &TermColors,
    inputs: FrameInputs<'_>,
) -> Option<Cursor> {
    let state = render.cursor();
    let at = state.position?;
    if !state.visible || (state.blinking && !inputs.cursor_blink_on && inputs.focused) {
        return None;
    }
    let under = frame
        .rows
        .get(usize::from(at.row))
        .and_then(|row| row.cells.get(usize::from(at.col)));
    let (cell_fg, cell_bg) = under.map_or((colors.foreground, colors.background), |cell| {
        (cell.style.fg, cell.style.bg)
    });
    let (color, text_color) = theme.cursor_colors(colors.cursor.unwrap_or(cell_fg), cell_bg);
    Some(Cursor {
        col: at.col,
        row: at.row,
        shape: if inputs.focused {
            state.shape
        } else {
            CursorShape::HollowBlock
        },
        color,
        text_color,
        wide: state.on_wide_char
            || under.is_some_and(|cell| cell.width == pytty_frame::CellWidth::Wide),
    })
}

fn overlays(
    render: &RenderFrame<'_>,
    theme: &Theme,
    triggers: &[pytty_vt::TriggerHighlight],
    show_prompt_marks: bool,
) -> Vec<Overlay> {
    let prompt_slice = if show_prompt_marks {
        render.prompt_marks()
    } else {
        &[]
    };
    let search_matches = render.search_highlights();
    if prompt_slice.is_empty() && triggers.is_empty() && search_matches.is_empty() {
        return Vec::new();
    }
    let marks = prompt_slice.iter().map(|&(row, exit_code)| {
        let success = exit_code.map(|code| code == 0);
        Overlay {
            kind: OverlayKind::PromptMark { success },
            rect: CellRect {
                col: 0,
                row,
                cols: 1,
                rows: 1,
            },
            color: match success {
                Some(true) => theme.prompt_mark_success,
                Some(false) => theme.prompt_mark_failure,
                None => theme.prompt_mark,
            },
        }
    });
    let matches = search_matches.into_iter().map(|h| Overlay {
        kind: if h.active {
            OverlayKind::ActiveSearchMatch
        } else {
            OverlayKind::SearchMatch
        },
        rect: CellRect {
            col: h.start,
            row: h.row,
            cols: h.end.saturating_sub(h.start) + 1,
            rows: 1,
        },
        color: if h.active {
            theme.search_match_active
        } else {
            theme.search_match
        },
    });
    // Trigger highlights under search matches, so a found match stays visible.
    let highlights = triggers.iter().map(|h| Overlay {
        kind: OverlayKind::TriggerHighlight,
        rect: CellRect {
            col: h.start,
            row: h.row,
            cols: h.end.saturating_sub(h.start) + 1,
            rows: 1,
        },
        color: h.color,
    });
    marks.chain(highlights).chain(matches).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pytty_frame::{CellWidth, CompactString, Underline};

    fn cell(fg: VtColor, bg: VtColor, flags: CellFlags) -> VtCell {
        VtCell {
            text: CompactString::from("x"),
            width: CellWidth::Narrow,
            fg,
            bg,
            underline_color: VtColor::Default,
            underline: Underline::None,
            flags,
        }
    }

    #[test]
    fn resolves_palette_inverse_and_selection() {
        let theme = Theme::default();
        let colors = theme.term_colors();
        let red = colors.palette[1];

        let c = resolve_cell(
            &cell(VtColor::Palette(1), VtColor::Default, CellFlags::empty()),
            false,
            None,
            &colors,
            &theme,
        );
        assert_eq!((c.style.fg, c.style.bg), (red, theme.background));

        let c = resolve_cell(
            &cell(VtColor::Palette(1), VtColor::Default, CellFlags::INVERSE),
            false,
            None,
            &colors,
            &theme,
        );
        assert_eq!((c.style.fg, c.style.bg), (theme.background, red));

        let c = resolve_cell(
            &cell(VtColor::Default, VtColor::Default, CellFlags::empty()),
            true,
            None,
            &colors,
            &theme,
        );
        assert_eq!(c.style.bg, theme.selection_background.unwrap());

        let mut bright = theme.clone();
        bright.bold_is_bright = true;
        let c = resolve_cell(
            &cell(VtColor::Palette(1), VtColor::Default, CellFlags::BOLD),
            false,
            None,
            &colors,
            &bright,
        );
        assert_eq!(c.style.fg, colors.palette[9]);
        assert!(c.style.attrs.contains(Attrs::BOLD));
    }

    #[test]
    fn faint_and_minimum_contrast() {
        let mut theme = Theme::default();
        let colors = theme.term_colors();
        let c = resolve_cell(
            &cell(VtColor::Default, VtColor::Default, CellFlags::FAINT),
            false,
            None,
            &colors,
            &theme,
        );
        assert_eq!(c.style.fg, theme.background.mix(theme.foreground, 0.5));

        theme.minimum_contrast = 7.0;
        let dark = VtColor::Rgb(Rgb::new(40, 40, 40));
        let c = resolve_cell(
            &cell(dark, VtColor::Default, CellFlags::empty()),
            false,
            None,
            &colors,
            &theme,
        );
        assert!(c.style.fg.contrast(theme.background) >= 7.0);
    }

    #[test]
    fn text_keeps_its_contrast_under_fills() {
        let theme = Theme {
            minimum_contrast: 4.5,
            ..Theme::default()
        };
        let colors = TermColors {
            foreground: Rgb::new(0x90, 0x90, 0x90),
            background: Rgb::new(0x10, 0x10, 0x10),
            ..TermColors::default()
        };
        let plain = cell(VtColor::Default, VtColor::Default, CellFlags::empty());
        // Grey text is fine on the dark background...
        let c = resolve_cell(&plain, false, None, &colors, &theme);
        assert_eq!(c.style.fg, colors.foreground);
        // ...but not on a bright fill drawn under it, so it changes to keep 4.5:1 there.
        let fill = (Rgb::new(0xff, 0xff, 0x00), 0xA0);
        let c = resolve_cell(&plain, false, Some(fill), &colors, &theme);
        let under = fill.0.over(colors.background, fill.1);
        assert!(
            c.style.fg.contrast(under) >= 4.5,
            "{:?} on {under:?}",
            c.style.fg
        );
        assert_eq!(
            c.style.bg, colors.background,
            "the cell keeps its own background"
        );
    }

    #[test]
    fn finds_the_fills_of_a_row() {
        let overlay = |kind, col, cols| Overlay {
            kind,
            rect: CellRect {
                col,
                row: 2,
                cols,
                rows: 1,
            },
            color: Rgb::new(1, 1, 1),
        };
        let overlays = [
            overlay(OverlayKind::PromptMark { success: None }, 0, 1),
            overlay(OverlayKind::SearchMatch, 3, 4),
        ];
        assert_eq!(
            fills(&overlays, 2).collect::<Vec<_>>(),
            vec![(3, 7, Rgb::new(1, 1, 1), 0x60)]
        );
        assert_eq!(fills(&overlays, 1).count(), 0);
    }
}
