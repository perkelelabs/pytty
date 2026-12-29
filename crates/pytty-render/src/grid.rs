//! Turns [`Frame`] rows into backgrounds and quads. Rows are cached: only rows that are
//! dirty, gained or lost the cursor, or whose atlas positions went stale are rebuilt and
//! re-uploaded. A row whose content is already cached under another row (output scrolled,
//! the view scrolled through history) is moved, not rebuilt: its quads are relative to the
//! row and live in a GPU slot of their own, so scrolling uploads one new row's quads and the
//! (small) cell backgrounds.

use std::hash::{Hash, Hasher};

use pytty_frame::{
    Attrs, Cell, CellWidth, Cursor, CursorShape, Frame, Rgb, RowTimestamp, Style,
    TIMESTAMP_COLUMNS, TIMESTAMP_MAX_CHARS, Underline,
};
use pytty_text::{
    CellMetrics, FaceId, Fit, FontConfig, FontStyle, Fonts, RunCell, ShapedGlyph, Sprite,
    symbol_cols,
};
use rustc_hash::FxHasher;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::atlas::{AtlasFull, AtlasGlyph, GlyphAtlas, GlyphKey};
use crate::backend::{AtlasKind, Backend, Quad, quad_kind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockCursor {
    col: u16,
    cols: u16,
    color: Rgb,
    text: Rgb,
}

/// What a cached row was built against, besides its cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowKey {
    epoch: u64,
    /// The frame's background and opacity, which cells with that background take.
    background: (Rgb, u8),
    /// Column where runs split for the cursor, so ligatures break around it.
    split: Option<u16>,
    block: Option<BlockCursor>,
}

#[derive(Default)]
struct RowCache {
    cells: Vec<Cell>,
    /// Relative to the row's top-left corner.
    quads: Vec<Quad>,
    backgrounds: Vec<[u8; 4]>,
    /// `None` until built.
    key: Option<RowKey>,
    /// [`fingerprint`] of `cells`.
    fingerprint: u64,
    /// The GPU slot holding `quads`; rows keep theirs when they move.
    slot: u32,
    /// `quads` must go to the slot.
    upload: bool,
}

pub(crate) struct Grid {
    cols: u16,
    rows: Vec<RowCache>,
    /// The previous frame's rows while the new frame takes over those it can (scratch).
    previous: Vec<RowCache>,
    /// Per previous row: taken by a row of the new frame (scratch).
    taken: Vec<bool>,
    /// Per row: the previous row it continues, or `None` to build (scratch).
    sources: Vec<Option<u16>>,
    /// Per row: fingerprint of `frame.rows[r].cells` for dirty rows (scratch).
    fingerprints: Vec<u64>,
    row_capacity: u32,
    /// Row slot capacity grew: the backend must reallocate before uploads.
    resized: bool,
    /// Last known cursor cell; runs keep splitting there while the cursor blinks off so
    /// ligatures do not flicker.
    split_at: Option<(u16, u16)>,
    background: (Rgb, u8),
    glyphs: Vec<ShapedGlyph>,
    /// Per row: its backgrounds must be uploaded (rebuilt or moved).
    backgrounds_stale: Vec<bool>,
    /// Per row: its slot and quad count, for drawing.
    draws: Vec<(u32, u32)>,
    /// Row owning each slot (scratch).
    slot_rows: Vec<u16>,
    /// Text drawn over the grid (the IME composition) is built here (scratch).
    over_grid: RowCache,
    /// Rows built and moved by the last update.
    pub built: u32,
    pub moved: u32,
}

/// Rows of unchanged backgrounds between two stale ones that are re-uploaded with them, so
/// one copy covers both.
const BACKGROUND_GAP: usize = 8;

/// Smallest font size of timestamps, in logical px, for legibility.
const TIMESTAMP_MIN_PX: f32 = 9.0;

impl Grid {
    pub fn new() -> Self {
        Self {
            cols: 0,
            rows: Vec::new(),
            previous: Vec::new(),
            taken: Vec::new(),
            sources: Vec::new(),
            fingerprints: Vec::new(),
            row_capacity: 0,
            resized: true,
            split_at: None,
            background: (Rgb::default(), 0),
            glyphs: Vec::new(),
            backgrounds_stale: Vec::new(),
            draws: Vec::new(),
            slot_rows: Vec::new(),
            over_grid: RowCache::default(),
            built: 0,
            moved: 0,
        }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows.len() as u16)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows.clear();
        self.rows.resize_with(rows as usize, RowCache::default);
        for (slot, row) in self.rows.iter_mut().enumerate() {
            row.slot = slot as u32;
        }
        self.row_capacity = self.row_capacity.max(u32::from(cols) * 2 + 8);
        self.resized = true;
    }

    /// Forgets all rows, e.g. after a font change.
    pub fn invalidate(&mut self) {
        for row in &mut self.rows {
            row.key = None;
        }
    }

    /// Rebuilds the rows that need it. With `strict`, a full atlas aborts so the caller can
    /// evict and retry; otherwise glyphs that do not fit are skipped.
    pub fn update(
        &mut self,
        frame: &Frame,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
        strict: bool,
    ) -> Result<(), AtlasFull> {
        let background = (frame.background, unit_to_u8(frame.background_opacity));
        let full = frame.full_redraw || background != self.background;
        self.background = background;
        if let Some(cursor) = frame.cursor {
            self.split_at = Some((cursor.col, cursor.row));
        }
        self.backgrounds_stale.resize(self.rows.len(), false);
        self.moved = 0;
        self.built = 0;
        self.take_over_rows(frame, full);
        let metrics = *fonts.metrics();
        for (r, cache) in self.rows.iter_mut().enumerate() {
            let r = r as u16;
            let key = RowKey {
                epoch: atlas.epoch,
                background,
                split: self
                    .split_at
                    .filter(|&(_, row)| row == r)
                    .map(|(col, _)| col),
                block: frame
                    .cursor
                    .filter(|c| c.row == r && c.shape == CursorShape::Block)
                    .map(block_cursor),
            };
            if cache.key != Some(key) {
                let mut builder = RowBuilder {
                    y: 0,
                    cols: self.cols,
                    metrics,
                    key,
                    strict,
                    glyphs: &mut self.glyphs,
                };
                builder.build(cache, fonts, atlas)?;
                cache.key = Some(key);
                cache.upload = true;
                self.backgrounds_stale[r as usize] = true;
                if cache.quads.len() as u32 > self.row_capacity {
                    self.row_capacity = (cache.quads.len() as u32).next_power_of_two();
                    self.resized = true;
                }
                self.built += 1;
            }
        }
        Ok(())
    }

    /// Gives every row whose content arrived (dirty rows; all of them in a full redraw) the
    /// cached row of the previous frame with the same cells if there is one, else a cached
    /// row to rebuild with the new cells. Content moves as a whole when output scrolls, so
    /// candidates are the row's own index, then the shift the previous match had, then
    /// previous rows with the same fingerprint.
    fn take_over_rows(&mut self, frame: &Frame, full: bool) {
        let count = self.rows.len().min(frame.rows.len());
        // Clean rows may come without cells: the cached ones are theirs.
        let arrived = |r: usize| full || frame.rows[r].dirty;
        if !(0..count).any(arrived) {
            return;
        }
        std::mem::swap(&mut self.rows, &mut self.previous);
        self.rows.clear();
        let previous = &mut self.previous;
        self.taken.clear();
        self.taken.resize(previous.len(), false);
        self.sources.clear();
        // Rows whose content did not arrive keep their cache.
        for (r, taken) in self.taken.iter_mut().enumerate() {
            let keep = r >= count || !arrived(r);
            self.sources.push(keep.then_some(r as u16));
            *taken |= keep;
        }
        self.fingerprints.clear();
        self.fingerprints.resize(count, 0);
        let mut shift = 0isize;
        for r in 0..count {
            if self.sources[r].is_some() {
                continue;
            }
            let cells = &frame.rows[r].cells;
            let print = fingerprint(cells);
            self.fingerprints[r] = print;
            let same = |j: usize| previous[j].fingerprint == print && previous[j].cells == *cells;
            let shifted = r.checked_add_signed(shift).filter(|&j| j < previous.len());
            let found = [Some(r), shifted]
                .into_iter()
                .flatten()
                .find(|&j| !self.taken[j] && same(j))
                .or_else(|| (0..previous.len()).find(|&j| !self.taken[j] && same(j)));
            if let Some(j) = found {
                self.taken[j] = true;
                self.sources[r] = Some(j as u16);
                shift = j as isize - r as isize;
                self.moved += u32::from(j != r);
            }
        }
        // Rows to rebuild get the caches nobody took, with their allocations and slots.
        let mut spare = (0..previous.len()).filter(|&j| !self.taken[j]);
        for r in 0..previous.len() {
            let (j, moved) = match self.sources[r] {
                Some(j) => (j as usize, j as usize != r),
                None => (spare.next().expect("as many caches as rows"), true),
            };
            let mut cache = std::mem::take(&mut previous[j]);
            if self.sources[r].is_none() {
                cache.cells.clone_from(&frame.rows[r].cells);
                cache.fingerprint = self.fingerprints[r];
                cache.key = None;
            }
            // The backgrounds texture is indexed by row.
            self.backgrounds_stale[r] |= moved;
            self.rows.push(cache);
        }
    }

    /// The IME composition, drawn over everything: its graphemes laid out and shaped like a
    /// row of cells on an opaque background, underlined, with a caret. It shifts left if it
    /// would run past the last column.
    pub fn preedit_quads(
        &mut self,
        frame: &Frame,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
        out: &mut Vec<Quad>,
    ) {
        let Some(preedit) = frame.preedit.as_ref().filter(|p| !p.text.is_empty()) else {
            return;
        };
        if preedit.row as usize >= self.rows.len() {
            return;
        }
        let (fg, bg) = (preedit.fg, preedit.bg);
        let style = Style {
            fg,
            bg,
            underline: Underline::Single,
            ..Style::default()
        };
        let len = cell_count(&preedit.text);
        let caret = preedit
            .text
            .get(..preedit.cursor_byte)
            .map_or(len, cell_count);
        let start = (preedit.col as usize).min((self.cols as usize).saturating_sub(len));
        let m = *fonts.metrics();
        let (cw, ch, y) = (
            m.cell_width as i32,
            m.cell_height as i32,
            preedit.row as i32 * m.cell_height as i32,
        );
        out.push(solid(start as i32 * cw, y, len as i32 * cw, ch, bg, 255));
        self.text_over_grid(preedit.row, start, &preedit.text, style, fonts, atlas, out);
        let caret_color = frame.cursor.map_or(fg, |cursor| cursor.color);
        let caret_width = (m.box_thickness as i32).max(2);
        out.push(solid(
            (start + caret) as i32 * cw,
            y,
            caret_width,
            ch,
            caret_color,
            255,
        ));
    }

    /// Row timestamps in the timestamp column right of the grid ([`TIMESTAMP_COLUMNS`]
    /// wide): right-aligned, on their row's baseline, at [`timestamp_percent`] of the font
    /// size. A row with the same time as the row right above it gets no time: with
    /// `repeat_mark`, a ditto mark under the middle of a time of day.
    pub fn timestamp_quads(
        &mut self,
        frame: &Frame,
        scale_factor: f32,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
        out: &mut Vec<Quad>,
    ) {
        let Some(timestamps) = frame.timestamps.as_ref() else {
            return;
        };
        let percent = timestamp_percent(fonts.config());
        let m = *fonts.metrics();
        let right = (i32::from(self.cols) + i32::from(TIMESTAMP_COLUMNS)) * m.cell_width as i32;
        // Under the middle of a time of day ("14:03:59", the usual time), right-aligned like
        // the times; nearer the edge of the pane the marks of a burst look like a scrollbar.
        let mark_center = right - 4 * (m.cell_width as i32 * i32::from(percent) / 100);
        let mut above: Option<&RowTimestamp> = None;
        for stamp in &timestamps.rows {
            let repeat =
                above.is_some_and(|above| above.row + 1 == stamp.row && above.text == stamp.text);
            above = Some(stamp);
            if stamp.row as usize >= self.rows.len() {
                continue;
            }
            if repeat {
                if timestamps.repeat_mark {
                    let row = (stamp.row, m.cell_height);
                    repeat_mark(row, mark_center, scale_factor, timestamps.color, out);
                }
                continue;
            }
            let baseline = i32::from(stamp.row) * m.cell_height as i32 + m.baseline as i32;
            let colors = (timestamps.color, frame.background);
            self.small_text(
                &stamp.text,
                right,
                baseline,
                percent,
                colors,
                fonts,
                atlas,
                out,
            );
        }
    }

    /// The glyph quads of `text` (text colour, background) at `percent` % of the font size,
    /// in cells that much narrower, ending at `right` px with the baseline at `baseline` px.
    #[allow(clippy::too_many_arguments)]
    fn small_text(
        &mut self,
        text: &str,
        right: i32,
        baseline: i32,
        percent: u8,
        (fg, bg): (Rgb, Rgb),
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
        out: &mut Vec<Quad>,
    ) {
        let scale = |px: i32| px * i32::from(percent) / 100;
        let cw = scale(fonts.metrics().cell_width as i32);
        let left = right - cw * cell_count(text) as i32;
        let mut col = 0;
        let mut graphemes = text.grapheme_indices(true).peekable();
        while let Some((start, first)) = graphemes.next() {
            // A run of graphemes that one face draws, shaped together.
            let face = fonts.face_for(first, FontStyle::Regular);
            let mut end = start + first.len();
            while let Some(&(at, next)) = graphemes.peek()
                && fonts.face_for(next, FontStyle::Regular) == face
            {
                end = at + next.len();
                graphemes.next();
            }
            let run = &text[start..end];
            let mut glyphs = std::mem::take(&mut self.glyphs);
            glyphs.clear();
            glyphs.extend_from_slice(fonts.shape_cells(
                face,
                run.graphemes(true).map(|text| RunCell {
                    text,
                    wide: text.width() >= 2,
                }),
            ));
            for g in &glyphs {
                let key = GlyphKey::Scaled {
                    face,
                    glyph: g.glyph,
                    percent,
                };
                // A full atlas skips the glyph.
                if let Ok(Some(glyph)) = atlas.get(key, fonts) {
                    let pen_x = left + (col + i32::from(g.col)) * cw + scale(g.x);
                    out.push(glyph_at(glyph, pen_x, baseline - scale(g.y), fg, bg));
                }
            }
            self.glyphs = glyphs;
            col += cell_count(run) as i32;
        }
    }

    /// The glyph quads of `text` in `style`, drawn over the grid from column `start` of
    /// `row` and shaped like a row of cells.
    #[allow(clippy::too_many_arguments)]
    fn text_over_grid(
        &mut self,
        row: u16,
        start: usize,
        text: &str,
        style: Style,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
        out: &mut Vec<Quad>,
    ) {
        let mut cache = std::mem::take(&mut self.over_grid);
        cache.cells.clear();
        cache.cells.resize(start, Cell::default());
        text_cells(text, style, &mut cache.cells);
        let metrics = *fonts.metrics();
        let mut builder = RowBuilder {
            // Over the grid, not in a row slot: positions relative to the grid.
            y: i32::from(row) * metrics.cell_height as i32,
            cols: self.cols,
            metrics,
            key: RowKey {
                epoch: atlas.epoch,
                background: self.background,
                split: None,
                block: None,
            },
            strict: false,
            glyphs: &mut self.glyphs,
        };
        // Not strict: a full atlas skips glyphs instead of failing.
        let _ = builder.build(&mut cache, fonts, atlas);
        out.extend_from_slice(&cache.quads);
        self.over_grid = cache;
    }

    /// Sends rebuilt rows and the backgrounds of rebuilt and moved rows to the GPU, a run of
    /// consecutive slots or rows per copy. Returns every row's slot and quad count.
    pub fn upload(&mut self, backend: &mut dyn Backend) -> &[(u32, u32)] {
        let rows = self.rows.len();
        self.backgrounds_stale.resize(rows, false);
        if self.resized {
            backend.resize_grid(self.cols, rows as u16, self.row_capacity);
            for (row, stale) in self.rows.iter_mut().zip(&mut self.backgrounds_stale) {
                row.upload = row.key.is_some();
                *stale = row.upload;
            }
            self.resized = false;
        }
        // Quads, by slot.
        self.slot_rows.clear();
        self.slot_rows.resize(rows, 0);
        for (r, row) in self.rows.iter().enumerate() {
            self.slot_rows[row.slot as usize] = r as u16;
        }
        let mut slot = 0;
        while slot < rows {
            if !self.rows[self.slot_rows[slot] as usize].upload {
                slot += 1;
                continue;
            }
            let end = (slot..rows)
                .find(|&s| !self.rows[self.slot_rows[s] as usize].upload)
                .unwrap_or(rows);
            let (cache, owners) = (&self.rows, &self.slot_rows[slot..end]);
            backend.upload_slots(
                slot as u32,
                &mut owners.iter().map(|&r| cache[r as usize].quads.as_slice()),
            );
            slot = end;
        }
        for row in &mut self.rows {
            row.upload = false;
        }
        // Backgrounds, by row; short gaps go along.
        let mut r = 0;
        while r < rows {
            if !self.backgrounds_stale[r] {
                r += 1;
                continue;
            }
            let mut end = r + 1;
            while let Some(next) =
                (end..rows.min(end + BACKGROUND_GAP + 1)).find(|&n| self.backgrounds_stale[n])
            {
                end = next + 1;
            }
            let cache = &self.rows[r..end];
            backend.upload_backgrounds(
                r as u16,
                &mut cache.iter().map(|row| row.backgrounds.as_slice()),
            );
            self.backgrounds_stale[r..end].fill(false);
            r = end;
        }
        self.draws.clear();
        self.draws.extend(
            self.rows
                .iter()
                .map(|row| (row.slot, row.quads.len() as u32)),
        );
        &self.draws
    }
}

/// Appends `text` laid out in cells of `style` to `cells`: a grapheme per cell, wide ones
/// taking two.
fn text_cells(text: &str, style: Style, cells: &mut Vec<Cell>) {
    for grapheme in text.graphemes(true) {
        let wide = grapheme.width() >= 2;
        let width = if wide {
            CellWidth::Wide
        } else {
            CellWidth::Narrow
        };
        cells.push(Cell {
            text: grapheme.into(),
            width,
            style,
        });
        if wide {
            cells.push(Cell {
                text: Default::default(),
                width: CellWidth::Spacer,
                style,
            });
        }
    }
}

/// How many cells [`text_cells`] lays `text` out in.
fn cell_count(text: &str) -> usize {
    text.graphemes(true)
        .map(|grapheme| if grapheme.width() >= 2 { 2 } else { 1 })
        .sum()
}

fn block_cursor(cursor: Cursor) -> BlockCursor {
    BlockCursor {
        col: cursor.col,
        cols: if cursor.wide { 2 } else { 1 },
        color: cursor.color,
        text: cursor.text_color,
    }
}

struct RowBuilder<'a> {
    /// Top of the row in the quads' coordinates.
    y: i32,
    cols: u16,
    metrics: CellMetrics,
    key: RowKey,
    strict: bool,
    glyphs: &'a mut Vec<ShapedGlyph>,
}

impl RowBuilder<'_> {
    fn build(
        &mut self,
        cache: &mut RowCache,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
    ) -> Result<(), AtlasFull> {
        let RowCache {
            cells,
            quads,
            backgrounds,
            ..
        } = cache;
        let cells = &cells[..cells.len().min(self.cols as usize)];
        let (frame_bg, opacity) = self.key.background;
        backgrounds.clear();
        backgrounds.extend((0..self.cols as usize).map(|col| {
            let bg = cells.get(col).map_or(frame_bg, |cell| cell.style.bg);
            rgba(bg, if bg == frame_bg { opacity } else { 255 })
        }));
        quads.clear();
        // Room for a glyph and a decoration per cell up front, so recycled rows rarely grow.
        quads.reserve(2 * self.cols as usize);
        self.text(cells, quads, fonts, atlas)?;
        self.decorations(cells, quads, fonts, atlas)
    }

    fn text(
        &mut self,
        cells: &[Cell],
        quads: &mut Vec<Quad>,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
    ) -> Result<(), AtlasFull> {
        let mut col = 0;
        while col < cells.len() {
            let cell = &cells[col];
            if cell.width == CellWidth::Spacer
                || cell.text.is_empty()
                || cell.style.attrs.contains(Attrs::INVISIBLE)
            {
                col += 1;
                continue;
            }
            let style = font_style(cell.style.attrs);
            if let Some(sprite) = sprite_of(cell, fonts) {
                self.glyph(
                    quads,
                    cells,
                    GlyphKey::Sprite(sprite),
                    col,
                    0,
                    0,
                    fonts,
                    atlas,
                )?;
                col += span(cell);
                continue;
            }
            let face = fonts.face_for(&cell.text, style);
            let start = col;
            col += span(cell);
            if self.key.split != Some(start as u16) {
                while let Some(next) = cells.get(col) {
                    let joins = self.key.split != Some(col as u16)
                        && next.width != CellWidth::Spacer
                        && !next.text.is_empty()
                        && next.style == cell.style
                        && sprite_of(next, fonts).is_none()
                        && fonts.face_for(&next.text, style) == face;
                    if !joins {
                        break;
                    }
                    col += span(next);
                }
            }
            self.shape_run(quads, cells, face, start..col, fonts, atlas)?;
        }
        Ok(())
    }

    /// Shapes the run of cells `run` (a wide cell's spacer is not part of it).
    fn shape_run(
        &mut self,
        quads: &mut Vec<Quad>,
        cells: &[Cell],
        face: FaceId,
        run: std::ops::Range<usize>,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
    ) -> Result<(), AtlasFull> {
        let start = run.start;
        let mut glyphs = std::mem::take(self.glyphs);
        glyphs.clear();
        glyphs.extend_from_slice(fonts.shape_cells(
            face,
            RunCells {
                cells,
                col: run.start,
                end: run.end,
            },
        ));
        let result = glyphs.iter().try_for_each(|g| {
            let col = start + g.col as usize;
            let fit = g.fit.map(|fit| self.room(fit, cells, col));
            self.glyph(
                quads,
                cells,
                GlyphKey::Glyph {
                    face,
                    glyph: g.glyph,
                    fit,
                },
                col,
                g.x,
                g.y,
                fonts,
                atlas,
            )
        });
        *self.glyphs = glyphs;
        result
    }

    /// `fit` for the glyph in `col`: a one-cell symbol may draw into a blank cell after it.
    fn room(&self, fit: Fit, cells: &[Cell], col: usize) -> Fit {
        if fit.cols != 1 {
            return fit;
        }
        let base = |cell: &Cell| cell.text.chars().next().unwrap_or(' ');
        let Some(c) = cells.get(col).map(base) else {
            return fit;
        };
        let previous = col.checked_sub(1).and_then(|p| cells.get(p)).map(base);
        let next = (col + 1 < self.cols as usize).then(|| cells.get(col + 1).map_or(' ', base));
        fit.with_room(symbol_cols(c, previous, next))
    }

    /// Adds the quad of one glyph whose pen sits `x` px right of the left edge of `col`
    /// and `y` px above the baseline.
    #[allow(clippy::too_many_arguments)]
    fn glyph(
        &self,
        quads: &mut Vec<Quad>,
        cells: &[Cell],
        key: GlyphKey,
        col: usize,
        x: i32,
        y: i32,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
    ) -> Result<(), AtlasFull> {
        if let Some(glyph) = self.lookup(key, fonts, atlas)? {
            let cell = &cells[col.min(cells.len() - 1)];
            let (fg, bg) = self.colors(col, cell);
            quads.push(self.glyph_quad(glyph, col, x, y, fg, bg));
        }
        Ok(())
    }

    /// The atlas entry for `key`. A full atlas is an error only in strict mode; otherwise
    /// the glyph is skipped.
    fn lookup(
        &self,
        key: GlyphKey,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
    ) -> Result<Option<AtlasGlyph>, AtlasFull> {
        match atlas.get(key, fonts) {
            Err(_) if !self.strict => Ok(None),
            result => result,
        }
    }

    fn glyph_quad(&self, glyph: AtlasGlyph, col: usize, x: i32, y: i32, fg: Rgb, bg: Rgb) -> Quad {
        let m = &self.metrics;
        let pen_x = col as i32 * m.cell_width as i32 + x;
        let baseline = self.y + m.baseline as i32 - y;
        glyph_at(glyph, pen_x, baseline, fg, bg)
    }

    /// Text and background colour of a column, with the block cursor applied.
    fn colors(&self, col: usize, cell: &Cell) -> (Rgb, Rgb) {
        match self.key.block {
            Some(b) if (b.col as usize..(b.col + b.cols) as usize).contains(&col) => {
                (b.text, b.color)
            }
            _ => (cell.style.fg, cell.style.bg),
        }
    }

    fn decorations(
        &mut self,
        cells: &[Cell],
        quads: &mut Vec<Quad>,
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
    ) -> Result<(), AtlasFull> {
        const LINES: Attrs = Attrs::STRIKETHROUGH
            .union(Attrs::OVERLINE)
            .union(Attrs::HOVERED_LINK);
        for (col, cell) in cells.iter().enumerate() {
            let attrs = cell.style.attrs;
            if attrs.contains(Attrs::INVISIBLE)
                || (cell.style.underline == Underline::None && !attrs.intersects(LINES))
            {
                continue;
            }
            let (fg, bg) = self.colors(col, cell);
            let underline = match cell.style.underline {
                Underline::None if attrs.contains(Attrs::HOVERED_LINK) => Underline::Single,
                underline => underline,
            };
            let mut sprites = [None; 3];
            if underline != Underline::None {
                sprites[0] = Some((
                    Sprite::Underline(underline),
                    cell.style.underline_color.unwrap_or(fg),
                ));
            }
            if attrs.contains(Attrs::STRIKETHROUGH) {
                sprites[1] = Some((Sprite::Strikethrough, fg));
            }
            if attrs.contains(Attrs::OVERLINE) {
                sprites[2] = Some((Sprite::Overline, fg));
            }
            for (sprite, color) in sprites.into_iter().flatten() {
                if let Some(glyph) = self.lookup(GlyphKey::Sprite(sprite), fonts, atlas)? {
                    quads.push(self.glyph_quad(glyph, col, 0, 0, color, bg));
                }
            }
        }
        Ok(())
    }
}

/// The quad of `glyph` with its pen at (`pen_x`, `baseline`).
fn glyph_at(glyph: AtlasGlyph, pen_x: i32, baseline: i32, fg: Rgb, bg: Rgb) -> Quad {
    Quad {
        pos: [
            clamp_i16(pen_x + glyph.left),
            clamp_i16(baseline - glyph.top),
        ],
        size: glyph.size,
        uv: glyph.uv,
        color: rgba(fg, 255),
        bg: rgba(bg, 255),
        kind: match glyph.kind {
            AtlasKind::Alpha => quad_kind::ALPHA,
            AtlasKind::Color => quad_kind::COLOR,
        },
    }
}

/// How much of the time's colour the repeat mark takes over the background: solid lines
/// look heavier than text of the same colour, and a burst should stay quiet.
const REPEAT_MARK_ALPHA: u8 = 0x80;

/// iTerm2's ditto mark on row `row` (index, height in px): two vertical lines the height of
/// the row, one logical px wide and one apart in whole device px, centred on `center` px. The
/// marks of consecutive rows join into two thin lines down the burst.
fn repeat_mark(row: (u16, u32), center: i32, scale_factor: f32, color: Rgb, out: &mut Vec<Quad>) {
    let px = (scale_factor.round() as i32).max(1);
    let (y, height) = (i32::from(row.0) * row.1 as i32, row.1 as i32);
    let left = center - px * 3 / 2;
    out.push(solid(left, y, px, height, color, REPEAT_MARK_ALPHA));
    out.push(solid(
        left + 2 * px,
        y,
        px,
        height,
        color,
        REPEAT_MARK_ALPHA,
    ));
}

/// Timestamps' size in percent of the font size: 80 %, more for small fonts so that they
/// are at least [`TIMESTAMP_MIN_PX`] logical px, but no more than lets the longest time
/// leave one column of the timestamp column free (90 %).
pub(crate) fn timestamp_percent(font: &FontConfig) -> u8 {
    let max = 100 * (usize::from(TIMESTAMP_COLUMNS) - 1) / TIMESTAMP_MAX_CHARS;
    let legible = (100.0 * TIMESTAMP_MIN_PX / font.pixel_size(1.0)).ceil() as usize;
    legible.clamp(80, max) as u8
}

/// A rectangle in one colour, relative to the grid origin.
pub(crate) fn solid(x: i32, y: i32, w: i32, h: i32, color: Rgb, alpha: u8) -> Quad {
    Quad {
        pos: [clamp_i16(x), clamp_i16(y)],
        size: [
            w.clamp(0, u16::MAX as i32) as u16,
            h.clamp(0, u16::MAX as i32) as u16,
        ],
        uv: [0, 0],
        color: rgba(color, alpha),
        bg: rgba(color, 255),
        kind: quad_kind::SOLID,
    }
}

fn font_style(attrs: Attrs) -> FontStyle {
    FontStyle::new(attrs.contains(Attrs::BOLD), attrs.contains(Attrs::ITALIC))
}

fn sprite_of(cell: &Cell, fonts: &Fonts) -> Option<Sprite> {
    // ASCII (one byte) has no sprites.
    if cell.text.len() < 2 {
        return None;
    }
    let mut chars = cell.text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => fonts.sprite_for_char(c),
        _ => None,
    }
}

fn span(cell: &Cell) -> usize {
    if cell.width == CellWidth::Wide { 2 } else { 1 }
}

/// The cells of a run as the shaper takes them: from `col` to `end`, a wide cell's spacer
/// skipped.
#[derive(Clone)]
struct RunCells<'a> {
    cells: &'a [Cell],
    col: usize,
    end: usize,
}

impl<'a> Iterator for RunCells<'a> {
    type Item = RunCell<'a>;

    fn next(&mut self) -> Option<RunCell<'a>> {
        let cell = self.cells.get(self.col).filter(|_| self.col < self.end)?;
        self.col += span(cell);
        Some(RunCell {
            text: &cell.text,
            wide: cell.width == CellWidth::Wide,
        })
    }
}

fn rgba(c: Rgb, a: u8) -> [u8; 4] {
    [c.r, c.g, c.b, a]
}

pub(crate) fn unit_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn clamp_i16(v: i32) -> i16 {
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

/// A cheap hash of a few cells spread over the row, to find rows that may hold the same
/// cells without comparing every row.
fn fingerprint(cells: &[Cell]) -> u64 {
    let mut hasher = FxHasher::default();
    cells.len().hash(&mut hasher);
    let step = (cells.len() / 8).max(1);
    for cell in cells.iter().step_by(step).chain(cells.last()) {
        cell.text.as_str().hash(&mut hasher);
        cell.style.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_smaller_but_legible_and_fit_their_column() {
        let percent = |size| {
            timestamp_percent(&FontConfig {
                size,
                ..FontConfig::default()
            })
        };
        // FontConfig::size is in points: 96 dpi outside macOS, 1 pt = 1 px on macOS.
        let px = FontConfig::default().pixel_size(1.0) / FontConfig::default().size;
        assert_eq!(percent(16.0 / px), 80, "a usual size: 80 %");
        assert_eq!(percent(10.0 / px), 90, "a small font: at least 9 px");
        assert_eq!(percent(6.0 / px), 90, "a tiny font: no more than fits");
        // The longest time leaves a column of the timestamp column free.
        let cells = TIMESTAMP_MAX_CHARS * 90 / 100;
        assert!(cells < usize::from(TIMESTAMP_COLUMNS));
    }
}
