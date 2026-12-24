use std::path::Path;

use fontique::Blob;
use skrifa::Tag;

use crate::Error;

/// Pixel layout of a [`GlyphBitmap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BitmapFormat {
    /// One byte of linear coverage per pixel.
    Alpha,
    /// sRGB-encoded RGBA with straight (not premultiplied) alpha.
    Rgba,
}

impl BitmapFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            BitmapFormat::Alpha => 1,
            BitmapFormat::Rgba => 4,
        }
    }
}

/// A rasterized glyph or sprite. Its top-left pixel sits `left` px right of and `top` px
/// above the pen origin on the baseline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphBitmap {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub format: BitmapFormat,
    /// Tightly packed rows of `width * format.bytes_per_pixel()` bytes.
    pub data: Vec<u8>,
}

/// A font instance as the rasterizers need it.
#[derive(Clone, Copy)]
pub(crate) struct FaceSource<'a> {
    pub data: &'a Blob<u8>,
    /// The file `data` was mapped from, for platform APIs that prefer to open fonts
    /// themselves. `None` for fonts that only exist in memory.
    #[cfg_attr(
        not(any(target_vendor = "apple", windows)),
        allow(dead_code, reason = "swash reads the mapped data")
    )]
    pub path: Option<&'a Path>,
    pub index: u32,
    /// Size in px the face is mostly rasterized at (CoreText fonts carry a size).
    #[cfg_attr(
        not(target_vendor = "apple"),
        allow(dead_code, reason = "only CoreText fonts carry a size")
    )]
    pub size: f32,
    /// User-space variation axis values.
    pub variations: &'a [(Tag, f32)],
    pub synthetic_bold: bool,
    pub synthetic_italic: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RasterOptions {
    /// Use the colour path (COLR, sbix, CBDT); otherwise produce coverage.
    pub color: bool,
    /// Thicken strokes (macOS font smoothing, emboldening elsewhere).
    #[cfg_attr(
        windows,
        allow(dead_code, reason = "DirectWrite has no stem darkening")
    )]
    pub thicken: bool,
    /// Horizontal scale on top of the size, for glyphs stretched to their cells. Coverage
    /// only, like `offset`.
    pub x_scale: f32,
    /// Pen position in px (y up), for glyphs placed at fractional positions; the bitmap's
    /// `left` and `top` stay relative to the unmoved pen.
    pub offset: [f32; 2],
}

impl RasterOptions {
    pub fn new(color: bool, thicken: bool) -> Self {
        Self {
            color,
            thicken,
            x_scale: 1.0,
            offset: [0.0; 2],
        }
    }
}

/// How the platform's own text rendering turns coverage into weight beyond blending in gamma
/// space: DirectWrite's grayscale enhanced contrast and gamma-dependent alpha correction,
/// which Windows Terminal applies too. Zero values (CoreText, swash) change nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextContrast {
    /// Alpha correction ratios for the display gamma (see `DWrite_GetGammaRatios`).
    pub gamma_ratios: [f32; 4],
    /// Grayscale enhanced contrast, applied in full to dark text and fading out for light.
    pub enhanced_contrast: f32,
}

/// Platform glyph rasterizer: CoreText on macOS, DirectWrite on Windows, swash elsewhere.
pub(crate) trait Rasterizer: Sized {
    /// Platform font object for one [`FaceSource`], independent of size.
    type Face;

    fn new() -> Result<Self, Error>;

    fn load_face(&mut self, source: &FaceSource<'_>) -> Result<Self::Face, Error>;

    /// Rasterizes `glyph` at `size` px. `None` for glyphs without visible pixels.
    fn rasterize(
        &mut self,
        face: &Self::Face,
        glyph: u32,
        size: f32,
        options: RasterOptions,
    ) -> Option<GlyphBitmap>;

    /// How the platform blends text beyond gamma-space blending (see [`TextContrast`]).
    fn text_contrast(&self) -> TextContrast {
        TextContrast::default()
    }
}

/// Synthetic italic shear (x offset per unit of height), about 12 degrees.
#[cfg_attr(
    windows,
    allow(dead_code, reason = "DirectWrite simulates italic itself")
)]
pub(crate) const SYNTHETIC_ITALIC_SKEW: f32 = 0.21;

/// Stroke width used for synthetic bold, in px for a font size in px.
#[cfg_attr(
    windows,
    allow(dead_code, reason = "DirectWrite simulates bold itself")
)]
pub(crate) fn synthetic_bold_width(size: f32) -> f32 {
    (size / 28.0).max(0.5)
}

/// Converts premultiplied RGBA to straight alpha in place.
pub fn unpremultiply(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}
