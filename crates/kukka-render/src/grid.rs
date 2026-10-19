//! Turns [`Frame`] rows into backgrounds and quads. Rows are cached: only rows that are
//! dirty, gained or lost the cursor, or whose atlas positions went stale are rebuilt and
//! re-uploaded.

use kukka_frame::{
    Attrs, Cell, CellWidth, Cursor, CursorShape, Frame, OverlayKind, Rgb, Style, Underline, Z_BELOW_BACKGROUNDS,
};
use kukka_text::{CellMetrics, FaceId, Fit, FontStyle, Fonts, RunCell, ShapedGlyph, Sprite, symbol_cols};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::atlas::{AtlasFull, AtlasGlyph, GlyphAtlas, GlyphKey};
use crate::backend::{AtlasKind, Backend, ImageDraw, ImageLayer, Quad, quad_kind};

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
    /// Column where runs split for the cursor, so ligatures break around it.
    split: Option<u16>,
    block: Option<BlockCursor>,
}

#[derive(Default)]
struct RowCache {
    cells: Vec<Cell>,
    quads: Vec<Quad>,
    backgrounds: Vec<[u8; 4]>,
    /// `None` until built.
    key: Option<RowKey>,
    upload: bool,
}

pub(crate) struct Grid {
    cols: u16,
    rows: Vec<RowCache>,
    row_capacity: u32,
    /// Row slot capacity grew: the backend must reallocate before uploads.
    resized: bool,
    /// Last known cursor cell; runs keep splitting there while the cursor blinks off so
    /// ligatures do not flicker.
    split_at: Option<(u16, u16)>,
    background: (Rgb, u8),
    glyphs: Vec<ShapedGlyph>,
    row_lengths: Vec<u32>,
}

impl Grid {
    pub fn new() -> Self {
        Self {
            cols: 0,
            rows: Vec::new(),
            row_capacity: 0,
            resized: true,
            split_at: None,
            background: (Rgb::default(), 0),
            glyphs: Vec::new(),
            row_lengths: Vec::new(),
        }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows.len() as u16)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows.clear();
        self.rows.resize_with(rows as usize, RowCache::default);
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
        let metrics = *fonts.metrics();
        for (r, (src, cache)) in frame.rows.iter().zip(&mut self.rows).enumerate() {
            let r = r as u16;
            let changed = full || src.dirty || cache.key.is_none();
            if changed {
                cache.cells.clone_from(&src.cells);
            }
            let key = RowKey {
                epoch: atlas.epoch,
                split: self.split_at.filter(|&(_, row)| row == r).map(|(col, _)| col),
                block: frame.cursor.filter(|c| c.row == r && c.shape == CursorShape::Block).map(block_cursor),
            };
            if changed || cache.key != Some(key) {
                let mut builder = RowBuilder {
                    row: r,
                    cols: self.cols,
                    metrics,
                    key,
                    background,
                    strict,
                    glyphs: &mut self.glyphs,
                };
                builder.build(cache, fonts, atlas)?;
                cache.key = Some(key);
                cache.upload = true;
                if cache.quads.len() as u32 > self.row_capacity {
                    self.row_capacity = (cache.quads.len() as u32).next_power_of_two();
                    self.resized = true;
                }
            }
        }
        Ok(())
    }

    /// The IME composition, drawn over everything: its graphemes laid out and shaped like a
    /// row of cells on an opaque background, underlined, with a caret. It shifts left if it
    /// would run past the last column.
    pub fn preedit_quads(&mut self, frame: &Frame, fonts: &mut Fonts, atlas: &mut GlyphAtlas, out: &mut Vec<Quad>) {
        let Some(preedit) = frame.preedit.as_ref().filter(|p| !p.text.is_empty()) else { return };
        if preedit.row as usize >= self.rows.len() {
            return;
        }
        let (fg, bg) = (preedit.fg, preedit.bg);
        let style = Style { fg, bg, underline: Underline::Single, ..Style::default() };
        let mut cells = Vec::new();
        let mut caret = None;
        for (byte, grapheme) in preedit.text.grapheme_indices(true) {
            if caret.is_none() && byte >= preedit.cursor_byte {
                caret = Some(cells.len());
            }
            let wide = grapheme.width() >= 2;
            let width = if wide { CellWidth::Wide } else { CellWidth::Narrow };
            cells.push(Cell { text: grapheme.into(), width, style });
            if wide {
                cells.push(Cell { text: Default::default(), width: CellWidth::Spacer, style });
            }
        }
        let caret = caret.unwrap_or(cells.len());
        let len = cells.len();
        let start = (preedit.col as usize).min((self.cols as usize).saturating_sub(len));
        let mut cache = RowCache { cells: vec![Cell::default(); start], ..RowCache::default() };
        cache.cells.extend(cells);
        let mut builder = RowBuilder {
            row: preedit.row,
            cols: self.cols,
            metrics: *fonts.metrics(),
            key: RowKey { epoch: atlas.epoch, split: None, block: None },
            background: self.background,
            strict: false,
            glyphs: &mut self.glyphs,
        };
        // Not strict: a full atlas skips glyphs instead of failing.
        let _ = builder.build(&mut cache, fonts, atlas);
        let m = fonts.metrics();
        let (cw, ch, y) = (m.cell_width as i32, m.cell_height as i32, preedit.row as i32 * m.cell_height as i32);
        out.push(solid(start as i32 * cw, y, len as i32 * cw, ch, bg, 255));
        out.append(&mut cache.quads);
        let caret_color = frame.cursor.map_or(fg, |cursor| cursor.color);
        let caret_width = (m.box_thickness as i32).max(2);
        out.push(solid((start + caret) as i32 * cw, y, caret_width, ch, caret_color, 255));
    }

    /// Sends rebuilt rows to the GPU and returns the quad count of every row slot.
    pub fn upload(&mut self, backend: &mut dyn Backend) -> &[u32] {
        if self.resized {
            backend.resize_grid(self.cols, self.rows.len() as u16, self.row_capacity);
            for row in &mut self.rows {
                row.upload = row.key.is_some();
            }
            self.resized = false;
        }
        self.row_lengths.clear();
        for (r, row) in self.rows.iter_mut().enumerate() {
            if row.upload {
                backend.upload_backgrounds(r as u16, &row.backgrounds);
                backend.upload_row(r as u16, &row.quads);
                row.upload = false;
            }
            self.row_lengths.push(row.quads.len() as u32);
        }
        &self.row_lengths
    }
}

fn block_cursor(cursor: Cursor) -> BlockCursor {
    BlockCursor { col: cursor.col, cols: if cursor.wide { 2 } else { 1 }, color: cursor.color, text: cursor.text_color }
}

struct RowBuilder<'a> {
    row: u16,
    cols: u16,
    metrics: CellMetrics,
    key: RowKey,
    background: (Rgb, u8),
    strict: bool,
    glyphs: &'a mut Vec<ShapedGlyph>,
}

impl RowBuilder<'_> {
    fn build(&mut self, cache: &mut RowCache, fonts: &mut Fonts, atlas: &mut GlyphAtlas) -> Result<(), AtlasFull> {
        let RowCache { cells, quads, backgrounds, .. } = cache;
        let cells = &cells[..cells.len().min(self.cols as usize)];
        let (frame_bg, opacity) = self.background;
        backgrounds.clear();
        backgrounds.extend((0..self.cols as usize).map(|col| {
            let bg = cells.get(col).map_or(frame_bg, |cell| cell.style.bg);
            rgba(bg, if bg == frame_bg { opacity } else { 255 })
        }));
        quads.clear();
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
        let mut run: Vec<RunCell<'_>> = Vec::new();
        let mut col = 0;
        while col < cells.len() {
            let cell = &cells[col];
            if cell.width == CellWidth::Spacer || cell.text.is_empty() || cell.style.attrs.contains(Attrs::INVISIBLE) {
                col += 1;
                continue;
            }
            let style = font_style(cell.style.attrs);
            if let Some(sprite) = sprite_of(cell, fonts) {
                self.glyph(quads, cells, GlyphKey::Sprite(sprite), col, 0, 0, fonts, atlas)?;
                col += span(cell);
                continue;
            }
            let face = fonts.face_for(&cell.text, style);
            let start = col;
            run.clear();
            run.push(RunCell { text: &cell.text, wide: cell.width == CellWidth::Wide });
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
                    run.push(RunCell { text: &next.text, wide: next.width == CellWidth::Wide });
                    col += span(next);
                }
            }
            self.shape_run(quads, cells, face, start, &run, fonts, atlas)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_run(
        &mut self,
        quads: &mut Vec<Quad>,
        cells: &[Cell],
        face: FaceId,
        start: usize,
        run: &[RunCell<'_>],
        fonts: &mut Fonts,
        atlas: &mut GlyphAtlas,
    ) -> Result<(), AtlasFull> {
        let mut glyphs = std::mem::take(self.glyphs);
        glyphs.clear();
        glyphs.extend_from_slice(fonts.shape(face, run));
        let result = glyphs.iter().try_for_each(|g| {
            let col = start + g.col as usize;
            let fit = g.fit.map(|fit| self.room(fit, cells, col));
            self.glyph(quads, cells, GlyphKey::Glyph { face, glyph: g.glyph, fit }, col, g.x, g.y, fonts, atlas)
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
        let Some(c) = cells.get(col).map(base) else { return fit };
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
    fn lookup(&self, key: GlyphKey, fonts: &mut Fonts, atlas: &mut GlyphAtlas) -> Result<Option<AtlasGlyph>, AtlasFull> {
        match atlas.get(key, fonts) {
            Err(_) if !self.strict => Ok(None),
            result => result,
        }
    }

    fn glyph_quad(&self, glyph: AtlasGlyph, col: usize, x: i32, y: i32, fg: Rgb, bg: Rgb) -> Quad {
        let m = &self.metrics;
        let pen_x = col as i32 * m.cell_width as i32 + x;
        let baseline = self.row as i32 * m.cell_height as i32 + m.baseline as i32 - y;
        Quad {
            pos: [clamp_i16(pen_x + glyph.left), clamp_i16(baseline - glyph.top)],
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

    /// Text and background colour of a column, with the block cursor applied.
    fn colors(&self, col: usize, cell: &Cell) -> (Rgb, Rgb) {
        match self.key.block {
            Some(b) if (b.col as usize..(b.col + b.cols) as usize).contains(&col) => (b.text, b.color),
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
        for (col, cell) in cells.iter().enumerate() {
            let attrs = cell.style.attrs;
            if attrs.contains(Attrs::INVISIBLE) {
                continue;
            }
            let (fg, bg) = self.colors(col, cell);
            let underline = match cell.style.underline {
                Underline::None if attrs.contains(Attrs::HOVERED_LINK) => Underline::Single,
                underline => underline,
            };
            let mut sprites = [None; 3];
            if underline != Underline::None {
                sprites[0] = Some((Sprite::Underline(underline), cell.style.underline_color.unwrap_or(fg)));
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

/// Peak opacity of the visual bell's flash. Fills blend in linear light, so this is about
/// what a quarter of white blended in sRGB (Core Animation, GTK) looks like on a dark
/// background.
const FLASH_ALPHA: f32 = 0.1;

/// Cursor, overlay and prompt-mark quads, drawn below (`under`) or above (`over`) text.
/// `surface` is the whole surface relative to the grid origin: x, y, width, height.
pub(crate) fn overlay_quads(frame: &Frame, m: &CellMetrics, surface: [i32; 4], under: &mut Vec<Quad>, over: &mut Vec<Quad>) {
    under.clear();
    over.clear();
    let (cw, ch) = (m.cell_width as i32, m.cell_height as i32);
    let gutter = -surface[0];
    for overlay in &frame.overlays {
        let r = overlay.rect;
        let (x, y) = (r.col as i32 * cw, r.row as i32 * ch);
        let (w, h) = (r.cols as i32 * cw, r.rows as i32 * ch);
        match overlay.kind.fill_alpha() {
            Some(alpha) if overlay.kind == OverlayKind::CursorGuide => {
                under.push(solid(surface[0], y, surface[2], h, overlay.color, alpha));
            }
            Some(alpha) => under.push(solid(x, y, w, h, overlay.color, alpha)),
            None => {
                // A prompt mark: a bar in the left padding, or along the first column without
                // padding.
                let width = (m.box_thickness as i32 * 2).min((gutter - 2).max(m.box_thickness as i32));
                let x = if gutter >= width + 2 { -(width + (gutter - width) / 2) } else { 0 };
                over.push(solid(x, y, width, h, overlay.color, 255));
            }
        }
    }
    let Some(cursor) = frame.cursor else { return };
    let x = cursor.col as i32 * cw;
    let y = cursor.row as i32 * ch;
    let w = cw * if cursor.wide { 2 } else { 1 };
    let t = m.box_thickness as i32;
    let color = cursor.color;
    match cursor.shape {
        CursorShape::Block => under.push(solid(x, y, w, ch, color, 255)),
        CursorShape::HollowBlock => over.extend([
            solid(x, y, w, t, color, 255),
            solid(x, y + ch - t, w, t, color, 255),
            solid(x, y + t, t, ch - 2 * t, color, 255),
            solid(x + w - t, y + t, t, ch - 2 * t, color, 255),
        ]),
        CursorShape::Bar => over.push(solid(x, y, t.max(2).min(cw), ch, color, 255)),
        CursorShape::Underline => {
            let h = (t * 2).min(ch);
            let top = (m.underline_position as i32).min(ch - h);
            over.push(solid(x, y + top, w, h, color, 255));
        }
    }
}

/// The visual bell over the whole `surface` (relative to the grid origin): white, or black
/// on light backgrounds, as strong as `frame.flash`.
pub(crate) fn flash_quad(frame: &Frame, surface: [i32; 4]) -> Option<Quad> {
    let bg = frame.background;
    let color = if Rgb::WHITE.contrast(bg) >= Rgb::BLACK.contrast(bg) { Rgb::WHITE } else { Rgb::BLACK };
    let alpha = unit_to_u8(frame.flash * FLASH_ALPHA);
    (alpha > 0).then(|| solid(surface[0], surface[1], surface[2], surface[3], color, alpha))
}

/// Inline image placements in px relative to the grid origin, per [`ImageLayer`], each
/// sorted by `z` (stable, so equal `z` keeps the frame's order).
pub(crate) fn image_draws(frame: &Frame, m: &CellMetrics, layers: &mut [Vec<ImageDraw>; 3]) {
    layers.iter_mut().for_each(Vec::clear);
    let (cw, ch) = (m.cell_width as f32, m.cell_height as f32);
    for p in &frame.images {
        let draw = ImageDraw {
            id: p.image_id,
            pos: [p.col as f32 * cw + p.offset[0] as f32, p.row as f32 * ch + p.offset[1] as f32],
            size: [p.size[0] as f32, p.size[1] as f32],
            source: p.source,
            z: p.z,
        };
        let layer = match p.z {
            z if z < Z_BELOW_BACKGROUNDS => ImageLayer::BelowBackgrounds,
            z if z < 0 => ImageLayer::BelowText,
            _ => ImageLayer::AboveText,
        };
        layers[layer as usize].push(draw);
    }
    layers.iter_mut().for_each(|layer| layer.sort_by_key(|d| d.z));
}

fn solid(x: i32, y: i32, w: i32, h: i32, color: Rgb, alpha: u8) -> Quad {
    Quad {
        pos: [clamp_i16(x), clamp_i16(y)],
        size: [w.clamp(0, u16::MAX as i32) as u16, h.clamp(0, u16::MAX as i32) as u16],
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
    let mut chars = cell.text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => fonts.sprite_for_char(c),
        _ => None,
    }
}

fn span(cell: &Cell) -> usize {
    if cell.width == CellWidth::Wide { 2 } else { 1 }
}

fn rgba(c: Rgb, a: u8) -> [u8; 4] {
    [c.r, c.g, c.b, a]
}

fn unit_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn clamp_i16(v: i32) -> i16 {
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}
