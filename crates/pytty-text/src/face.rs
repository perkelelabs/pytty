use std::path::PathBuf;
use std::sync::Arc;

use fontique::Blob;
use harfrust::font::Variation;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};

use crate::Error;
use crate::metrics::FaceMetrics;
use crate::raster::{FaceSource, Rasterizer};

/// Index of a loaded face within one [`Fonts`](crate::Fonts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(pub(crate) u16);

impl FaceId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// One font instance: data, variation location, synthesis, plus the shaping and
/// rasterization objects built from them.
pub(crate) struct Face<F> {
    pub data: Blob<u8>,
    /// The file `data` was mapped from; `None` for fonts only in memory.
    pub path: Option<PathBuf>,
    pub index: u32,
    /// Shaping font at the instance's variation location.
    pub font: harfrust::Font,
    /// Has colour glyph tables (COLR, CBDT, sbix).
    pub color: bool,
    pub raster: F,
    /// Shape plans, one per script seen so far.
    pub plans: Vec<harfrust::ShapePlan>,
}

const COLOR_TABLES: [Tag; 3] = [Tag::new(b"COLR"), Tag::new(b"CBDT"), Tag::new(b"sbix")];

pub(crate) const WGHT: Tag = Tag::new(b"wght");

/// A name from a font's `name` table, English if it has one.
pub(crate) fn font_name(font: &FontRef<'_>, id: skrifa::string::StringId) -> Option<String> {
    Some(
        font.localized_strings(id)
            .english_or_first()?
            .chars()
            .collect(),
    )
}

/// Whether a font has colour glyph tables.
pub(crate) fn has_color_tables(font: &FontRef<'_>) -> bool {
    COLOR_TABLES
        .iter()
        .any(|&tag| font.table_data(tag).is_some())
}

impl<F> Face<F> {
    pub fn load<R: Rasterizer<Face = F>>(
        rasterizer: &mut R,
        source: FaceSource<'_>,
    ) -> Result<Self, Error> {
        let font_ref = FontRef::from_index(source.data.as_ref(), source.index)
            .map_err(|_| Error::InvalidFont)?;
        // The complete location: every axis, at the requested value or its default. Platform
        // APIs may otherwise start from a named instance other than the default (CoreText
        // lists JetBrains Mono's Thin first).
        let variations: Vec<(Tag, f32)> = font_ref
            .axes()
            .iter()
            .map(|axis| {
                let requested = source
                    .variations
                    .iter()
                    .find(|(tag, _)| *tag == axis.tag())
                    .map(|&(_, v)| v);
                let value = requested.unwrap_or(axis.default_value());
                (axis.tag(), value.clamp(axis.min_value(), axis.max_value()))
            })
            .collect();
        let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(source.data.clone());
        let font = harfrust::Font::new(shared, source.index).ok_or(Error::InvalidFont)?;
        let font = if variations.is_empty() {
            font
        } else {
            font.instance_builder()
                .variations(
                    variations
                        .iter()
                        .map(|&(tag, value)| Variation::new(tag, value)),
                )
                .build()
        };
        let raster = rasterizer.load_face(&FaceSource {
            variations: &variations,
            ..source
        })?;
        Ok(Self {
            data: source.data.clone(),
            path: source.path.map(PathBuf::from),
            index: source.index,
            font,
            color: has_color_tables(&font_ref),
            raster,
            plans: Vec::new(),
        })
    }

    pub fn font_ref(&self) -> FontRef<'_> {
        FontRef::from_index(self.data.as_ref(), self.index).expect("validated in Face::load")
    }

    fn location(&self) -> LocationRef<'_> {
        LocationRef::new(self.font.normalized_coords())
    }

    pub fn covers(&self, c: char) -> bool {
        self.font.charmap().map_unicode(c).is_some()
    }

    /// Whether `glyph` is drawn from colour data (COLR layers or an embedded bitmap).
    pub fn is_color_glyph(&self, glyph: u32, size: f32) -> bool {
        if !self.color {
            return false;
        }
        let font = self.font_ref();
        let id = GlyphId::new(glyph);
        font.color_glyphs().get(id).is_some()
            || font
                .bitmap_strikes()
                .glyph_for_size(Size::new(size), id)
                .is_some()
    }

    /// Ink bounds of `glyph`'s outline at `size` px: left, bottom, right, top, y up from the
    /// baseline. `None` for glyphs without an outline (bitmaps) or ink.
    pub fn glyph_bounds(&self, glyph: u32, size: f32) -> Option<[f32; 4]> {
        let font = self.font_ref();
        let outline = font.outline_glyphs().get(GlyphId::new(glyph))?;
        let mut pen = BoundsPen::default();
        outline
            .draw(
                DrawSettings::unhinted(Size::new(size), self.location()),
                &mut pen,
            )
            .ok()?;
        pen.bounds
    }

    /// Line and decoration metrics at `size` px.
    pub fn metrics(&self, size: f32) -> FaceMetrics {
        let font = self.font_ref();
        let m = font.metrics(Size::new(size), self.location());
        let glyphs = font.glyph_metrics(Size::new(size), self.location());
        let charmap = font.charmap();
        let advance = (' '..='~')
            .filter_map(|c| charmap.map(c))
            .filter_map(|g| glyphs.advance_width(g))
            .fold(0.0f32, f32::max);
        FaceMetrics {
            ascent: m.ascent,
            descent: -m.descent,
            line_gap: m.leading.max(0.0),
            advance: if advance > 0.0 {
                advance
            } else {
                m.average_width.unwrap_or(size * 0.6)
            },
            underline: m.underline.map(|d| (d.offset, d.thickness)),
            strikeout: m.strikeout.map(|d| (d.offset, d.thickness)),
            x_height: m.x_height,
            cap_height: m.cap_height,
        }
    }
}

/// Exact bounds of an outline: curve extremes count, control points outside the curve do not.
#[derive(Default)]
struct BoundsPen {
    bounds: Option<[f32; 4]>,
    last: [f32; 2],
}

impl BoundsPen {
    fn add(&mut self, x: f32, y: f32) {
        let b = self.bounds.get_or_insert([x, y, x, y]);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }

    fn end_at(&mut self, x: f32, y: f32) {
        self.add(x, y);
        self.last = [x, y];
    }
}

impl OutlinePen for BoundsPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.end_at(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.end_at(x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let [x0, y0] = self.last;
        let at = |t: f32, p0: f32, p1: f32, p2: f32| {
            (1.0 - t) * (1.0 - t) * p0 + 2.0 * (1.0 - t) * t * p1 + t * t * p2
        };
        // Where an axis's derivative is zero: t = (p0 - p1) / (p0 - 2 p1 + p2).
        for (p0, p1, p2) in [(x0, cx, x), (y0, cy, y)] {
            let d = p0 - 2.0 * p1 + p2;
            let t = (p0 - p1) / d;
            if d != 0.0 && t > 0.0 && t < 1.0 {
                self.add(at(t, x0, cx, x), at(t, y0, cy, y));
            }
        }
        self.end_at(x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let [x0, y0] = self.last;
        let at = |t: f32, p0: f32, p1: f32, p2: f32, p3: f32| {
            let u = 1.0 - t;
            u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
        };
        // Roots of the derivative a t^2 + b t + c on each axis.
        for (p0, p1, p2, p3) in [(x0, cx0, cx1, x), (y0, cy0, cy1, y)] {
            let (a, b, c) = (
                p3 - 3.0 * p2 + 3.0 * p1 - p0,
                2.0 * (p2 - 2.0 * p1 + p0),
                p1 - p0,
            );
            let roots = if a.abs() < 1e-6 {
                [-c / b, f32::NAN]
            } else {
                let disc = (b * b - 4.0 * a * c).sqrt();
                [(-b + disc) / (2.0 * a), (-b - disc) / (2.0 * a)]
            };
            for t in roots.into_iter().filter(|t| *t > 0.0 && *t < 1.0) {
                self.add(at(t, x0, cx0, cx1, x), at(t, y0, cy0, cy1, y));
            }
        }
        self.end_at(x, y);
    }

    fn close(&mut self) {}
}
