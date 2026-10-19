//! Two-phase rendering. [`crate::Vt::begin_render`] copies what changed into a
//! [`RenderView`] while the caller holds the terminal; [`PendingRender::finish`] and reading
//! the [`RenderFrame`] need only the view, so the terminal lock is held briefly.

use bitflags::bitflags;
use kukka_frame::{CellWidth, CompactString, CursorShape, Rgb, Underline};
use libghostty_vt::Terminal;
use libghostty_vt::render::{
    CellIterator, CursorVisualStyle, Dirty as GhosttyDirty, RenderState, RowIterator, Snapshot,
    Update,
};
use libghostty_vt::screen::{CellContentTag, CellWide, RowSemanticPrompt};
use libghostty_vt::style::{self, StyleColor};

use crate::images::{ImageFrame, ImageSync};
use crate::search::MatchSpan;
use crate::triggers::TriggerSpan;
use crate::{CellPoint, Result, Scrollbar, TermColors, from_rgb};

/// Render state for one [`crate::Vt`], reused across frames.
pub struct RenderView {
    state: RenderState<'static>,
    rows: RowIterator<'static>,
    cells: CellIterator<'static>,
    row_cells: Vec<VtCell>,
    text: String,
    images: ImageSync,
}

// SAFETY: as for `Vt`: no thread-local engine state, and the handles are only reachable
// through this value, which is never shared without `&mut`.
unsafe impl Send for RenderView {}

impl RenderView {
    pub fn new() -> Result<Self> {
        Ok(Self {
            state: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            row_cells: Vec::new(),
            text: String::new(),
            images: ImageSync::default(),
        })
    }

    /// Give every image to the renderer again, as for a new one: frames from here on list
    /// all visible images in [`RenderFrame::take_images`] uploads.
    pub fn forget_images(&mut self) {
        self.images.forget();
    }
}

/// Terminal-derived extras captured with the render state.
#[derive(Clone, Debug, Default)]
pub(crate) struct Overlays {
    pub(crate) scrollbar: Scrollbar,
    /// Viewport rows that start a prompt, with the exit code of the command run from it.
    pub(crate) prompts: Vec<(u16, Option<i32>)>,
    pub(crate) matches: Vec<MatchSpan>,
    pub(crate) active_match: Option<MatchSpan>,
    /// Copy mode is on: its cursor (in the viewport, `None` out of view) replaces the
    /// terminal's.
    pub(crate) copy_mode: bool,
    pub(crate) copy_cursor: Option<CellPoint>,
    pub(crate) triggers: Vec<TriggerSpan>,
}

pub(crate) fn begin<'a>(
    view: &'a mut RenderView,
    term: &Terminal<'static, 'static>,
    overlays: Overlays,
) -> Result<PendingRender<'a>> {
    let RenderView {
        state,
        rows,
        cells,
        row_cells,
        text,
        images,
    } = view;
    let images = images.collect(term)?;
    Ok(PendingRender {
        update: state.begin_update(term)?,
        parts: Parts {
            rows,
            cells,
            row_cells,
            text,
            overlays,
            images,
        },
    })
}

struct Parts<'a> {
    rows: &'a mut RowIterator<'static>,
    cells: &'a mut CellIterator<'static>,
    row_cells: &'a mut Vec<VtCell>,
    text: &'a mut String,
    overlays: Overlays,
    images: ImageFrame,
}

/// A render update that has captured the terminal state but not finished processing it.
pub struct PendingRender<'a> {
    update: Update<'static, 'a>,
    parts: Parts<'a>,
}

impl<'a> PendingRender<'a> {
    /// Finish the update. Does not touch the terminal.
    pub fn finish(self) -> Result<RenderFrame<'a>> {
        Ok(RenderFrame {
            snapshot: self.update.end()?,
            parts: self.parts,
        })
    }
}

/// How much of the frame changed since the last [`RenderFrame::mark_clean`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dirty {
    Clean,
    /// Only rows flagged dirty changed.
    Partial,
    /// Everything must be redrawn (resize, colours, scroll, screen switch).
    Full,
}

/// A colour as the terminal stores it, before the theme resolves it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VtColor {
    #[default]
    Default,
    Palette(u8),
    Rgb(Rgb),
}

bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct CellFlags: u16 {
        const BOLD = 1 << 0;
        const ITALIC = 1 << 1;
        const FAINT = 1 << 2;
        const BLINK = 1 << 3;
        const INVERSE = 1 << 4;
        const INVISIBLE = 1 << 5;
        const STRIKETHROUGH = 1 << 6;
        const OVERLINE = 1 << 7;
        /// Part of an OSC 8 hyperlink.
        const HYPERLINK = 1 << 8;
    }
}

/// One cell with its attributes as the terminal stores them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VtCell {
    /// One grapheme cluster; empty for a blank cell.
    pub text: CompactString,
    pub width: CellWidth,
    pub fg: VtColor,
    pub bg: VtColor,
    /// `Default` means the foreground colour.
    pub underline_color: VtColor,
    pub underline: Underline,
    pub flags: CellFlags,
}

/// Shell-integration role of a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RowPrompt {
    #[default]
    None,
    Prompt,
    Continuation,
}

/// One viewport row.
#[derive(Debug)]
pub struct RowView<'r> {
    pub y: u16,
    pub dirty: bool,
    /// The row continues on the next one (soft wrap).
    pub wrapped: bool,
    pub prompt: RowPrompt,
    /// Selected columns, inclusive.
    pub selection: Option<(u16, u16)>,
    pub cells: &'r [VtCell],
}

/// Cursor as the program left it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorState {
    /// Viewport position; `None` when scrolled out of view.
    pub position: Option<CellPoint>,
    /// DECTCEM: `false` when the program hid the cursor.
    pub visible: bool,
    pub blinking: bool,
    pub shape: CursorShape,
    /// The cursor is on the right half of a wide character (`position` is the left half).
    pub on_wide_char: bool,
    /// The cursor sits in a password prompt (no echo).
    pub password_input: bool,
}

/// A search highlight on one viewport row, columns inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Highlight {
    pub row: u16,
    pub start: u16,
    pub end: u16,
    /// The currently selected match.
    pub active: bool,
}

/// A trigger's highlight on one viewport row, columns inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerHighlight {
    pub row: u16,
    pub start: u16,
    pub end: u16,
    pub color: Rgb,
    /// Text colour of the highlighted cells; `None` keeps theirs.
    pub text: Option<Rgb>,
}

/// A frame's images; see [`RenderFrame::take_images`].
#[derive(Debug, Default)]
pub struct FrameImages {
    pub placements: Vec<kukka_frame::ImagePlacement>,
    pub new: Vec<kukka_frame::ImageData>,
    pub dropped: Vec<u64>,
}

/// A finished render update, read to build a frame.
pub struct RenderFrame<'a> {
    snapshot: Snapshot<'static, 'a>,
    parts: Parts<'a>,
}

impl RenderFrame<'_> {
    pub fn dirty(&self) -> Dirty {
        match self.snapshot.dirty() {
            Ok(GhosttyDirty::Clean) => Dirty::Clean,
            Ok(GhosttyDirty::Partial) => Dirty::Partial,
            Ok(GhosttyDirty::Full) | Err(_) => Dirty::Full,
        }
    }

    pub fn cols(&self) -> u16 {
        self.snapshot.cols().unwrap_or(0)
    }

    pub fn rows(&self) -> u16 {
        self.snapshot.rows().unwrap_or(0)
    }

    /// The effective colours (theme defaults with the program's OSC overrides).
    pub fn colors(&self) -> TermColors {
        match self.snapshot.colors() {
            Ok(colors) => TermColors {
                foreground: from_rgb(colors.foreground),
                background: from_rgb(colors.background),
                cursor: colors.cursor.map(from_rgb),
                palette: colors.palette.map(from_rgb),
            },
            Err(_) => TermColors::default(),
        }
    }

    pub fn cursor(&self) -> CursorState {
        if self.parts.overlays.copy_mode {
            return CursorState {
                position: self.parts.overlays.copy_cursor,
                visible: true,
                blinking: false,
                shape: CursorShape::Block,
                on_wide_char: false,
                password_input: false,
            };
        }
        let Ok(cursor) = self.snapshot.cursor() else {
            return CursorState {
                position: None,
                visible: false,
                blinking: false,
                shape: CursorShape::Block,
                on_wide_char: false,
                password_input: false,
            };
        };
        let position = cursor.viewport.map(|v| CellPoint {
            col: if v.at_wide_tail {
                v.x.saturating_sub(1)
            } else {
                v.x
            },
            row: v.y,
        });
        CursorState {
            position,
            visible: cursor.visible,
            blinking: cursor.blinking,
            shape: match cursor.visual_style {
                CursorVisualStyle::Bar => CursorShape::Bar,
                CursorVisualStyle::Underline => CursorShape::Underline,
                CursorVisualStyle::BlockHollow => CursorShape::HollowBlock,
                _ => CursorShape::Block,
            },
            on_wide_char: cursor.viewport.is_some_and(|v| v.at_wide_tail),
            password_input: cursor.password_input,
        }
    }

    pub fn scrollbar(&self) -> Scrollbar {
        self.parts.overlays.scrollbar
    }

    /// The visible image placements, bottom to top, with the images the renderer does not
    /// have yet and the ids of those it can free. Taken once per frame.
    pub fn take_images(&mut self) -> FrameImages {
        let images = std::mem::take(&mut self.parts.images);
        FrameImages {
            placements: images.placements,
            new: images.uploads,
            dropped: images.dropped,
        }
    }

    /// Viewport rows where a prompt starts, with the exit code of the command run from it
    /// (`None` while it runs or without OSC 133 D).
    pub fn prompt_marks(&self) -> &[(u16, Option<i32>)] {
        &self.parts.overlays.prompts
    }

    /// Search matches visible in the viewport, split into per-row spans.
    pub fn search_highlights(&self) -> Vec<Highlight> {
        let overlays = &self.parts.overlays;
        let mut out = Vec::new();
        for span in &overlays.matches {
            if Some(*span) != overlays.active_match {
                self.split_rows(span, |row, start, end| {
                    out.push(Highlight {
                        row,
                        start,
                        end,
                        active: false,
                    });
                });
            }
        }
        if let Some(span) = &overlays.active_match {
            self.split_rows(span, |row, start, end| {
                out.push(Highlight {
                    row,
                    start,
                    end,
                    active: true,
                });
            });
        }
        out
    }

    /// Highlights triggers left in the viewport, split into per-row spans.
    pub fn trigger_highlights(&self) -> Vec<TriggerHighlight> {
        let mut out = Vec::new();
        for trigger in &self.parts.overlays.triggers {
            self.split_rows(&trigger.span, |row, start, end| {
                out.push(TriggerHighlight {
                    row,
                    start,
                    end,
                    color: trigger.color,
                    text: trigger.text,
                });
            });
        }
        out
    }

    /// Call `f` with (viewport row, first column, last column) for each visible row of
    /// `span`.
    fn split_rows(&self, span: &MatchSpan, mut f: impl FnMut(u16, u16, u16)) {
        let (cols, rows) = (self.cols(), self.rows());
        let top = self.parts.overlays.scrollbar.offset;
        for y in span.start.row..=span.end.row {
            let Some(row) = y
                .checked_sub(top)
                .and_then(|row| u16::try_from(row).ok())
                .filter(|&row| row < rows)
            else {
                continue;
            };
            let start = if y == span.start.row {
                span.start.col
            } else {
                0
            };
            let end = if y == span.end.row {
                span.end.col
            } else {
                cols.saturating_sub(1)
            };
            f(row, start, end);
        }
    }

    /// Call `f` for each viewport row, top to bottom, or only for rows that changed.
    pub fn for_each_row(&mut self, only_dirty: bool, mut f: impl FnMut(RowView<'_>)) -> Result<()> {
        let Parts {
            rows,
            cells,
            row_cells,
            text,
            ..
        } = &mut self.parts;
        let mut iteration = rows.update(&self.snapshot)?;
        loop {
            let row = if only_dirty {
                iteration.next_dirty().map(|(_, row)| row)
            } else {
                iteration.next()
            };
            let Some(row) = row else { break };
            let Ok(y) = u16::try_from(row.viewport_y()?) else {
                continue;
            };
            let raw_row = row.raw_row()?;
            row_cells.clear();
            let mut cell_iteration = cells.update(row)?;
            for (x, raw) in row.cells_raw()?.enumerate() {
                let x = u16::try_from(x).unwrap_or(u16::MAX);
                let mut cell = VtCell {
                    width: match raw.wide()? {
                        CellWide::Wide => CellWidth::Wide,
                        CellWide::SpacerTail => CellWidth::Spacer,
                        _ => CellWidth::Narrow,
                    },
                    ..VtCell::default()
                };
                let tag = raw.content_tag()?;
                if raw.has_text()? {
                    if tag == CellContentTag::CodepointGrapheme {
                        cell_iteration.select(x)?;
                        cell_iteration.graphemes_utf8(text)?;
                        cell.text = CompactString::from(text.as_str());
                    } else if let Some(c) = char::from_u32(raw.codepoint()?) {
                        cell.text.push(c);
                    }
                }
                match tag {
                    CellContentTag::BgColorPalette => {
                        cell.bg = VtColor::Palette(raw.bg_color_palette()?.0);
                    }
                    CellContentTag::BgColorRgb => {
                        cell.bg = VtColor::Rgb(from_rgb(raw.bg_color_rgb()?))
                    }
                    _ => {}
                }
                if raw.has_styling()? {
                    cell_iteration.select(x)?;
                    apply_style(&mut cell, &cell_iteration.style()?);
                }
                if raw.has_hyperlink()? {
                    cell.flags |= CellFlags::HYPERLINK;
                }
                row_cells.push(cell);
            }
            f(RowView {
                y,
                dirty: row.dirty()?,
                wrapped: raw_row.is_wrapped()?,
                prompt: match raw_row.semantic_prompt()? {
                    RowSemanticPrompt::Prompt => RowPrompt::Prompt,
                    RowSemanticPrompt::Continuation => RowPrompt::Continuation,
                    _ => RowPrompt::None,
                },
                selection: row.selection()?.map(|s| (s.start_x, s.end_x)),
                cells: row_cells,
            });
        }
        Ok(())
    }

    /// Mark everything in this frame as drawn; the next frame reports only new changes.
    pub fn mark_clean(&self) -> Result<()> {
        self.snapshot.clean()?;
        Ok(())
    }
}

fn apply_style(cell: &mut VtCell, style: &style::Style) {
    cell.fg = vt_color(style.fg_color);
    if style.bg_color != StyleColor::None {
        cell.bg = vt_color(style.bg_color);
    }
    cell.underline_color = vt_color(style.underline_color);
    cell.underline = match style.underline {
        style::Underline::Single => Underline::Single,
        style::Underline::Double => Underline::Double,
        style::Underline::Curly => Underline::Curly,
        style::Underline::Dotted => Underline::Dotted,
        style::Underline::Dashed => Underline::Dashed,
        _ => Underline::None,
    };
    for (on, flag) in [
        (style.bold, CellFlags::BOLD),
        (style.italic, CellFlags::ITALIC),
        (style.faint, CellFlags::FAINT),
        (style.blink, CellFlags::BLINK),
        (style.inverse, CellFlags::INVERSE),
        (style.invisible, CellFlags::INVISIBLE),
        (style.strikethrough, CellFlags::STRIKETHROUGH),
        (style.overline, CellFlags::OVERLINE),
    ] {
        cell.flags.set(flag, on);
    }
}

fn vt_color(color: StyleColor) -> VtColor {
    match color {
        StyleColor::None => VtColor::Default,
        StyleColor::Palette(index) => VtColor::Palette(index.0),
        StyleColor::Rgb(rgb) => VtColor::Rgb(from_rgb(rgb)),
    }
}
