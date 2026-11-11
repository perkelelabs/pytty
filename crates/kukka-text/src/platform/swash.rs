//! Linux: swash rasterization; COLR glyphs go through [`crate::colr`].

use fontique::Blob;
use skrifa::instance::{Location, LocationRef};
use skrifa::{FontRef, MetadataProvider};
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform, Vector};

use crate::raster::{
    BitmapFormat, FaceSource, GlyphBitmap, RasterOptions, Rasterizer, SYNTHETIC_ITALIC_SKEW,
    synthetic_bold_width,
};
use crate::{Error, colr};

pub(crate) struct SwashRasterizer {
    context: ScaleContext,
}

pub(crate) struct SwashFace {
    data: Blob<u8>,
    offset: u32,
    key: swash::CacheKey,
    index: u32,
    location: Location,
    synthetic_bold: bool,
    synthetic_italic: bool,
}

impl Rasterizer for SwashRasterizer {
    type Face = SwashFace;

    fn new() -> Result<Self, Error> {
        Ok(Self {
            context: ScaleContext::new(),
        })
    }

    fn load_face(&mut self, source: &FaceSource<'_>) -> Result<Self::Face, Error> {
        let font = swash::FontRef::from_index(source.data.as_ref(), source.index as usize)
            .ok_or(Error::InvalidFont)?;
        let skrifa_font = FontRef::from_index(source.data.as_ref(), source.index)
            .map_err(|_| Error::InvalidFont)?;
        let location = skrifa_font
            .axes()
            .location(source.variations.iter().copied());
        Ok(SwashFace {
            data: source.data.clone(),
            offset: font.offset,
            key: font.key,
            index: source.index,
            location,
            synthetic_bold: source.synthetic_bold,
            synthetic_italic: source.synthetic_italic,
        })
    }

    fn rasterize(
        &mut self,
        face: &SwashFace,
        glyph: u32,
        size: f32,
        options: RasterOptions,
    ) -> Option<GlyphBitmap> {
        let skew = if face.synthetic_italic {
            SYNTHETIC_ITALIC_SKEW
        } else {
            0.0
        };
        if options.color {
            let font = FontRef::from_index(face.data.as_ref(), face.index).ok()?;
            if let Some(bitmap) =
                colr::paint(&font, LocationRef::from(&face.location), glyph, size, skew)
            {
                return Some(bitmap);
            }
        }
        let font = swash::FontRef {
            data: face.data.as_ref(),
            offset: face.offset,
            key: face.key,
        };
        let coords: Vec<i16> = face.location.coords().iter().map(|c| c.to_bits()).collect();
        let mut scaler = self
            .context
            .builder(font)
            .size(size)
            .hint(!options.color)
            .normalized_coords(&coords)
            .build();
        let sources: &[Source] = if options.color {
            &[
                Source::ColorBitmap(StrikeWith::BestFit),
                Source::ColorOutline(0),
                Source::Outline,
            ]
        } else {
            &[Source::Outline, Source::Bitmap(StrikeWith::BestFit)]
        };
        let mut render = Render::new(sources);
        render.format(Format::Alpha);
        let embolden = match (face.synthetic_bold, options.thicken) {
            (true, _) => synthetic_bold_width(size) / 2.0,
            (false, true) => size / 120.0,
            (false, false) => 0.0,
        };
        if embolden > 0.0 {
            render.embolden(embolden);
        }
        // Stretched before the synthetic italic skew.
        let stretch = (options.x_scale != 1.0).then(|| Transform::scale(options.x_scale, 1.0));
        let italic =
            (skew != 0.0).then(|| Transform::skew(Angle::from_radians(skew.atan()), Angle::ZERO));
        render.transform(match (stretch, italic) {
            (Some(stretch), Some(italic)) => Some(stretch.then(&italic)),
            (stretch, italic) => stretch.or(italic),
        });
        render.offset(Vector::new(options.offset[0], options.offset[1]));
        let image = render.render(&mut scaler, u16::try_from(glyph).ok()?)?;
        let placement = image.placement;
        if placement.width == 0 || placement.height == 0 {
            return None;
        }
        let format = match image.content {
            swash::scale::image::Content::Color => BitmapFormat::Rgba,
            _ => BitmapFormat::Alpha,
        };
        Some(GlyphBitmap {
            width: placement.width,
            height: placement.height,
            left: placement.left,
            top: placement.top,
            format,
            data: image.data,
        })
    }
}
