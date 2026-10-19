use std::hash::{Hash, Hasher};
use std::str::FromStr;

use harfrust::{Buffer, BufferFlags, Direction, Feature, ShapeOptions, ShapePlan, ShaperFont};
use rustc_hash::{FxHashMap, FxHasher};

use crate::face::{Face, FaceId};

/// One cell handed to the shaper.
#[derive(Clone, Copy, Debug)]
pub struct RunCell<'a> {
    /// The cell's grapheme cluster.
    pub text: &'a str,
    /// Double-width cell (its spacer column is not part of the run).
    pub wide: bool,
}

/// A positioned glyph, snapped to the cell grid: each cluster starts at the left edge of
/// its first cell, so glyph advances never accumulate across cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapedGlyph {
    pub glyph: u32,
    /// Column of the glyph's cluster, relative to the first column of the run.
    pub col: u16,
    /// Pen position right of the cluster's left cell edge, px.
    pub x: i32,
    /// Pen position above the baseline, px.
    pub y: i32,
    /// Scale the glyph down to fit and centre it in this many cells (colour glyphs, and
    /// fallback glyphs wider than their cells; then `x` is 0). Pass it on to
    /// [`Fonts::rasterize`](crate::Fonts::rasterize).
    pub fit: Option<u8>,
}

struct CachedRun {
    face: FaceId,
    key: Box<str>,
    glyphs: Box<[ShapedGlyph]>,
}

/// Runs kept before the cache is flushed. Shaping visible runs again is cheap.
const CACHE_LIMIT: usize = 8192;

/// harfrust shaping with a cache keyed by face and cell contents.
pub(crate) struct Shaper {
    buffer: Buffer,
    features: Vec<Feature>,
    cache: FxHashMap<u64, CachedRun>,
    key: String,
    columns: Vec<u16>,
}

impl Shaper {
    pub fn new(features: &[String]) -> Self {
        let features = features
            .iter()
            .filter_map(|f| match Feature::from_str(f) {
                Ok(feature) => Some(feature),
                Err(_) => {
                    log::warn!("ignoring invalid font feature {f:?}");
                    None
                }
            })
            .collect();
        Self {
            buffer: Buffer::new(),
            features,
            cache: FxHashMap::default(),
            key: String::new(),
            columns: Vec::new(),
        }
    }

    /// Shapes `cells` with `face`. `fallback` adapts single-glyph clusters of fonts with
    /// other proportions to the grid: narrower glyphs are centred in their cells, wider ones
    /// marked to be scaled down to them.
    pub fn shape<F>(
        &mut self,
        face_id: FaceId,
        face: &mut Face<F>,
        cells: &[RunCell<'_>],
        size: f32,
        cell_width: u32,
        fallback: bool,
    ) -> &[ShapedGlyph] {
        self.key.clear();
        for cell in cells {
            self.key.push(if cell.wide { '\u{2}' } else { '\u{1}' });
            self.key.push_str(cell.text);
        }
        let mut hasher = FxHasher::default();
        face_id.hash(&mut hasher);
        self.key.hash(&mut hasher);
        let hash = hasher.finish();
        let hit = self
            .cache
            .get(&hash)
            .is_some_and(|run| run.face == face_id && *run.key == *self.key);
        if !hit {
            if self.cache.len() >= CACHE_LIMIT {
                self.cache.clear();
            }
            let glyphs = self.shape_uncached(face, cells, size, cell_width, fallback);
            let run = CachedRun { face: face_id, key: self.key.as_str().into(), glyphs };
            self.cache.insert(hash, run);
        }
        &self.cache[&hash].glyphs
    }

    fn shape_uncached<F>(
        &mut self,
        face: &mut Face<F>,
        cells: &[RunCell<'_>],
        size: f32,
        cell_width: u32,
        fallback: bool,
    ) -> Box<[ShapedGlyph]> {
        let buffer = &mut self.buffer;
        buffer.clear();
        // Variation selectors, joiners and other default ignorables never draw on their own
        // (a zero-width space glyph would also split the cluster).
        buffer.set_flags(BufferFlags::REMOVE_DEFAULT_IGNORABLES);
        self.columns.clear();
        let mut col = 0u16;
        for (i, cell) in cells.iter().enumerate() {
            self.columns.push(col);
            col += if cell.wide { 2 } else { 1 };
            let text = if cell.text.is_empty() { " " } else { cell.text };
            for c in text.chars() {
                buffer.push(c as u32, i as u32);
            }
        }
        // The grid is laid out left to right; bidi reordering is not done here.
        buffer.set_direction(Direction::LeftToRight);
        buffer.guess_segment_properties();
        let script = buffer.script();
        let plan_index = match face.plans.iter().position(|p| p.script() == script) {
            Some(i) => i,
            None => {
                let plan = ShapePlan::new(&face.font, Direction::LeftToRight, script, None, &self.features);
                face.plans.push(plan);
                face.plans.len() - 1
            }
        };
        let shaper_font = ShaperFont::new(&face.font);
        let options = ShapeOptions::new().plan(Some(&face.plans[plan_index])).features(&self.features);
        if let Err(err) = harfrust::shape(&shaper_font, buffer, options) {
            log::warn!("shaping failed: {err}");
            return Box::new([]);
        }

        let scale = size / face.font.units_per_em() as f32;
        let infos = buffer.glyph_infos();
        let positions = buffer.glyph_positions();
        let mut out = Vec::with_capacity(infos.len());
        let mut pen = 0i32;
        let mut i = 0;
        while i < infos.len() {
            let cluster = infos[i].cluster;
            let end = infos[i..].iter().position(|g| g.cluster != cluster).map_or(infos.len(), |n| i + n);
            let cell = (cluster as usize).min(cells.len() - 1);
            let cols = if cells[cell].wide { 2u8 } else { 1 };
            let span = (cols as u32 * cell_width) as f32;
            let advance = positions[i].x_advance as f32 * scale;
            // Colour glyphs and too-wide fallback glyphs are fitted and centred by their pixels
            // at rasterization; narrower fallback glyphs are centred here.
            let single_fallback = fallback && end - i == 1;
            let (shift, fit) = if face.color || (single_fallback && advance > span + 0.5) {
                (0.0, Some(cols))
            } else if single_fallback {
                ((span - advance) / 2.0, None)
            } else {
                (0.0, None)
            };
            let start = pen;
            for (info, pos) in infos[i..end].iter().zip(&positions[i..end]) {
                out.push(ShapedGlyph {
                    glyph: info.glyph_id,
                    col: self.columns[cell],
                    x: (((pen - start + pos.x_offset) as f32) * scale + shift).round() as i32,
                    y: (pos.y_offset as f32 * scale).round() as i32,
                    fit,
                });
                pen += pos.x_advance;
            }
            i = end;
        }
        out.into_boxed_slice()
    }
}
