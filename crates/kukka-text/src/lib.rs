//! Fonts for kukka: discovery (fontique) with the platform's per-codepoint fallback, shaping
//! (harfrust) snapped to the cell grid, the platform rasterizer (CoreText, DirectWrite,
//! swash), integer cell metrics, and procedurally drawn sprites for box drawing, blocks,
//! braille, legacy computing, powerline and text decorations.

mod collection;
#[cfg(not(any(target_os = "macos", windows)))]
mod colr;
mod config;
mod face;
mod metrics;
mod platform;
mod raster;
mod shape;
mod sprite;

use collection::FaceSet;
pub use config::{DEFAULT_FAMILIES, FontConfig, PX_PER_PT};
pub use face::FaceId;
pub use metrics::CellMetrics;
use platform::PlatformRasterizer;
pub use raster::{BitmapFormat, GlyphBitmap, unpremultiply};
use raster::{RasterOptions, Rasterizer};
use shape::Shaper;
pub use shape::{RunCell, ShapedGlyph};
pub use sprite::Sprite;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no usable font found")]
    NoFont,
    #[error("invalid or unsupported font data")]
    InvalidFont,
    #[error("too many font faces")]
    TooManyFaces,
    #[error("platform font API failed: {0}")]
    Platform(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular = 0,
    Bold = 1,
    Italic = 2,
    BoldItalic = 3,
}

impl FontStyle {
    pub const ALL: [FontStyle; 4] = [FontStyle::Regular, FontStyle::Bold, FontStyle::Italic, FontStyle::BoldItalic];

    pub fn new(bold: bool, italic: bool) -> Self {
        match (bold, italic) {
            (false, false) => FontStyle::Regular,
            (true, false) => FontStyle::Bold,
            (false, true) => FontStyle::Italic,
            (true, true) => FontStyle::BoldItalic,
        }
    }

    pub fn bold(self) -> bool {
        matches!(self, FontStyle::Bold | FontStyle::BoldItalic)
    }

    pub fn italic(self) -> bool {
        matches!(self, FontStyle::Italic | FontStyle::BoldItalic)
    }
}

/// Everything text for one font configuration at one pixel size: faces, metrics, shaping
/// and rasterization. Rebuild it when the configuration or display scale changes.
pub struct Fonts {
    config: FontConfig,
    size: f32,
    metrics: CellMetrics,
    faces: FaceSet<PlatformRasterizer>,
    rasterizer: PlatformRasterizer,
    shaper: Shaper,
}

impl Fonts {
    pub fn new(config: &FontConfig, scale_factor: f32) -> Result<Self, Error> {
        let size = config.pixel_size(scale_factor);
        let mut rasterizer = PlatformRasterizer::new()?;
        let faces = FaceSet::new(config, size, &mut rasterizer)?;
        let regular = &faces.faces[faces.primary[FontStyle::Regular as usize].index()];
        let metrics = CellMetrics::new(&regular.metrics(size), size, config.line_height, config.cell_width);
        Ok(Self { config: config.clone(), size, metrics, faces, rasterizer, shaper: Shaper::new(&config.features) })
    }

    pub fn config(&self) -> &FontConfig {
        &self.config
    }

    /// Font size in device pixels.
    pub fn size(&self) -> f32 {
        self.size
    }

    pub fn metrics(&self) -> &CellMetrics {
        &self.metrics
    }

    /// The face that draws grapheme cluster `cluster` in `style`, loading a fallback font
    /// from the platform if the primary face lacks it.
    pub fn face_for(&mut self, cluster: &str, style: FontStyle) -> FaceId {
        self.faces.resolve(cluster, style, &mut self.rasterizer)
    }

    /// Shapes a run of cells that all use `face`. Results are cached by content.
    pub fn shape(&mut self, face: FaceId, cells: &[RunCell<'_>]) -> &[ShapedGlyph] {
        let fallback = !self.faces.is_primary(face);
        let width = self.metrics.cell_width;
        self.shaper.shape(face, &mut self.faces.faces[face.index()], cells, self.size, width, fallback)
    }

    /// Rasterizes `glyph` of `face`. With `fit` (from [`ShapedGlyph::fit`]) the glyph is
    /// scaled down to that many cells and centred in them: colour glyphs (emoji) in both
    /// directions, others to the width only, keeping their baseline. `None` for glyphs
    /// without visible pixels.
    pub fn rasterize(&mut self, face: FaceId, glyph: u32, fit: Option<u8>) -> Option<GlyphBitmap> {
        let face = &self.faces.faces[face.index()];
        let color = face.is_color_glyph(glyph, self.size);
        let options = RasterOptions { color, thicken: self.config.thicken };
        let bitmap = self.rasterizer.rasterize(&face.raster, glyph, self.size, options)?;
        let Some(cols) = fit else { return Some(bitmap) };
        let m = self.metrics;
        let (span, height) = ((m.cell_width * cols.max(1) as u32) as f32, m.cell_height as f32);
        let mut scale = span / bitmap.width as f32;
        if color {
            scale = scale.min(height / bitmap.height as f32);
        }
        let mut bitmap = if scale < 1.0 {
            self.rasterizer.rasterize(&face.raster, glyph, self.size * scale, options)?
        } else {
            bitmap
        };
        bitmap.left = ((span - bitmap.width as f32) / 2.0).round() as i32;
        if color {
            bitmap.top = m.baseline as i32 - ((height - bitmap.height as f32) / 2.0).round() as i32;
        }
        Some(bitmap)
    }

    /// Draws `sprite` at the current cell size.
    pub fn sprite(&self, sprite: Sprite) -> Option<GlyphBitmap> {
        sprite.draw(&self.metrics)
    }

    /// Whether `c` is drawn as a sprite with this configuration.
    pub fn sprite_for_char(&self, c: char) -> Option<Sprite> {
        if self.config.builtin_sprites { Sprite::for_char(c) } else { None }
    }
}
