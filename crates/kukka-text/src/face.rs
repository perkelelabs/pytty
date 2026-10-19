use std::sync::Arc;

use fontique::Blob;
use harfrust::font::Variation;
use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};

use crate::Error;
use crate::metrics::FaceMetrics;
use crate::raster::{FaceSource, Rasterizer};

/// Index of a loaded face within one [`Fonts`](crate::Fonts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(pub(crate) u16);

impl FaceId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One font instance: data, variation location, synthesis, plus the shaping and
/// rasterization objects built from them.
pub(crate) struct Face<F> {
    pub data: Blob<u8>,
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

/// Whether a font has colour glyph tables.
pub(crate) fn has_color_tables(font: &FontRef<'_>) -> bool {
    COLOR_TABLES.iter().any(|&tag| font.table_data(tag).is_some())
}

impl<F> Face<F> {
    pub fn load<R: Rasterizer<Face = F>>(rasterizer: &mut R, source: FaceSource<'_>) -> Result<Self, Error> {
        let font_ref = FontRef::from_index(source.data.as_ref(), source.index).map_err(|_| Error::InvalidFont)?;
        // The complete location: every axis, at the requested value or its default. Platform
        // APIs may otherwise start from a named instance other than the default (CoreText
        // lists JetBrains Mono's Thin first).
        let variations: Vec<(Tag, f32)> = font_ref
            .axes()
            .iter()
            .map(|axis| {
                let requested = source.variations.iter().find(|(tag, _)| *tag == axis.tag()).map(|&(_, v)| v);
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
                .variations(variations.iter().map(|&(tag, value)| Variation::new(tag, value)))
                .build()
        };
        let raster = rasterizer.load_face(&FaceSource { variations: &variations, ..source })?;
        Ok(Self {
            data: source.data.clone(),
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
        font.color_glyphs().get(id).is_some() || font.bitmap_strikes().glyph_for_size(Size::new(size), id).is_some()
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
            advance: if advance > 0.0 { advance } else { m.average_width.unwrap_or(size * 0.6) },
            underline: m.underline.map(|d| (d.offset, d.thickness)),
            strikeout: m.strikeout.map(|d| (d.offset, d.thickness)),
            x_height: m.x_height,
        }
    }
}
