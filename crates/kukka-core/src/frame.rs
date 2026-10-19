//! Turns the engine's render state into a [`Frame`]: every colour resolved against the
//! theme (palette, bold-as-bright, inverse, faint, selection, minimum contrast), cursor and
//! overlays placed, and rows that did not change left untouched.

use kukka_frame::{
    Attrs, Cell, CellRect, Cursor, CursorShape, Frame, Overlay, OverlayKind, Rgb, Row, Style,
};
use kukka_vt::{CellFlags, Dirty, RenderFrame, TermColors, VtCell, VtColor};

use crate::theme::{Theme, ensure_contrast, mix};

/// Per-call state the frame depends on besides the terminal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameInputs {
    pub(crate) focused: bool,
    /// Blink phase of a blinking cursor.
    pub(crate) cursor_blink_on: bool,
    /// Redraw everything (theme change, first frame).
    pub(crate) force_full: bool,
}

/// Update `frame` from `render`. Returns whether anything visible changed.
pub(crate) fn fill(
    frame: &mut Frame,
    render: &mut RenderFrame<'_>,
    theme: &Theme,
    inputs: FrameInputs,
) -> kukka_vt::Result<bool> {
    let cols = render.cols();
    let rows = render.rows();
    let geometry_changed = frame.cols != cols || frame.rows.len() != usize::from(rows);
    let dirty = render.dirty();
    let full = inputs.force_full || geometry_changed || dirty == Dirty::Full;

    // Inline images arrive in M3; until then there are none to place, upload or free.
    frame.images.clear();
    frame.new_images.clear();
    frame.dropped_images.clear();
    frame.cols = cols;
    frame.rows.resize_with(usize::from(rows), Row::default);
    frame.full_redraw = full;
    for row in &mut frame.rows {
        row.dirty = full;
    }
    let colors = render.colors();
    let mut any_row = false;
    if full || dirty != Dirty::Clean {
        render.for_each_row(!full, |view| {
            let Some(row) = frame.rows.get_mut(usize::from(view.y)) else {
                return;
            };
            any_row = true;
            row.dirty = true;
            row.wrapped = view.wrapped;
            row.cells.clear();
            row.cells
                .extend(view.cells.iter().enumerate().map(|(x, cell)| {
                    let x = u16::try_from(x).unwrap_or(u16::MAX);
                    let selected = view.selection.is_some_and(|(s, e)| (s..=e).contains(&x));
                    resolve_cell(cell, selected, &colors, theme)
                }));
            row.cells.resize(usize::from(cols), blank_cell(&colors));
        })?;
    }
    render.mark_clean()?;

    let cursor = cursor(frame, render, theme, &colors, inputs);
    let overlays = overlays(render, theme);
    let background = colors.background;
    let changed = full
        || any_row
        || cursor != frame.cursor
        || overlays != frame.overlays
        || background != frame.background
        || theme.background_opacity != frame.background_opacity;
    frame.cursor = cursor;
    frame.overlays = overlays;
    frame.background = background;
    frame.background_opacity = theme.background_opacity;
    Ok(changed)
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

fn resolve_cell(cell: &VtCell, selected: bool, colors: &TermColors, theme: &Theme) -> Cell {
    let flags = cell.flags;
    let fg_index = match cell.fg {
        VtColor::Palette(i) if i < 8 && theme.bold_is_bright && flags.contains(CellFlags::BOLD) => {
            VtColor::Palette(i + 8)
        }
        other => other,
    };
    let mut fg = color(fg_index, colors.foreground, &colors.palette);
    let mut bg = color(cell.bg, colors.background, &colors.palette);
    if flags.contains(CellFlags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if flags.contains(CellFlags::FAINT) {
        fg = mix(bg, fg, theme.faint_opacity);
    }
    if selected {
        match theme.selection_background {
            Some(selection) => {
                bg = selection;
                fg = theme.selection_foreground.unwrap_or(fg);
            }
            None => std::mem::swap(&mut fg, &mut bg),
        }
    }
    fg = ensure_contrast(fg, bg, theme.minimum_contrast);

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
    inputs: FrameInputs,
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
    Some(Cursor {
        col: at.col,
        row: at.row,
        shape: if inputs.focused {
            state.shape
        } else {
            CursorShape::HollowBlock
        },
        color: theme.cursor.or(colors.cursor).unwrap_or(cell_fg),
        text_color: theme.cursor_text.unwrap_or(cell_bg),
        wide: state.on_wide_char
            || under.is_some_and(|cell| cell.width == kukka_frame::CellWidth::Wide),
    })
}

fn overlays(render: &RenderFrame<'_>, theme: &Theme) -> Vec<Overlay> {
    let marks = render.prompt_marks().iter().map(|&(row, exit_code)| {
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
    let matches = render.search_highlights().into_iter().map(|h| Overlay {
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
    marks.chain(matches).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kukka_frame::{CellWidth, CompactString, Underline};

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
            &colors,
            &theme,
        );
        assert_eq!((c.style.fg, c.style.bg), (red, theme.background));

        let c = resolve_cell(
            &cell(VtColor::Palette(1), VtColor::Default, CellFlags::INVERSE),
            false,
            &colors,
            &theme,
        );
        assert_eq!((c.style.fg, c.style.bg), (theme.background, red));

        let c = resolve_cell(
            &cell(VtColor::Default, VtColor::Default, CellFlags::empty()),
            true,
            &colors,
            &theme,
        );
        assert_eq!(c.style.bg, theme.selection_background.unwrap());

        let mut bright = theme.clone();
        bright.bold_is_bright = true;
        let c = resolve_cell(
            &cell(VtColor::Palette(1), VtColor::Default, CellFlags::BOLD),
            false,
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
            &colors,
            &theme,
        );
        assert_eq!(c.style.fg, mix(theme.background, theme.foreground, 0.5));

        theme.minimum_contrast = 7.0;
        let dark = VtColor::Rgb(Rgb::new(40, 40, 40));
        let c = resolve_cell(
            &cell(dark, VtColor::Default, CellFlags::empty()),
            false,
            &colors,
            &theme,
        );
        assert!(crate::theme::contrast(c.style.fg, theme.background) >= 7.0);
    }
}
