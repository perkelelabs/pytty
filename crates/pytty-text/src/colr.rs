//! COLR colour glyphs (v0 layers and v1 paint graphs) painted with tiny-skia through
//! skrifa's `ColorPainter`. swash only draws COLRv0, and Noto Color Emoji ships only COLRv1.

use skrifa::color::{
    Brush, ColorPainter, ColorStop, CompositeMode, Extend, Transform as ColrTransform,
};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::types::BoundingBox;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, Path,
    PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode,
    SweepGradient, Transform,
};

use crate::raster::{BitmapFormat, GlyphBitmap, unpremultiply};

/// CPAL index meaning "the text colour"; colour glyphs are cached independent of it.
const FOREGROUND: u16 = 0xFFFF;

/// Paints COLR glyph `glyph` at `size` px, sheared by `skew` (synthetic italic). `None`
/// when the glyph has no colour data or paints nothing.
pub(crate) fn paint(
    font: &FontRef<'_>,
    location: LocationRef<'_>,
    glyph: u32,
    size: f32,
    skew: f32,
) -> Option<GlyphBitmap> {
    let id = GlyphId::new(glyph);
    let color_glyph = font.color_glyphs().get(id)?;
    let metrics = font.metrics(Size::new(size), location);
    let bounds = color_glyph
        .bounding_box(location, Size::new(size))
        .or_else(|| font.glyph_metrics(Size::new(size), location).bounds(id))
        .unwrap_or(BoundingBox {
            x_min: 0.0,
            y_min: metrics.descent,
            x_max: metrics.average_width.unwrap_or(size),
            y_max: metrics.ascent,
        });
    // Shear moves the top right and the bottom left.
    let x0 = (bounds.x_min + skew * bounds.y_min.min(0.0)).floor() - 1.0;
    let x1 = (bounds.x_max + skew * bounds.y_max.max(0.0)).ceil() + 1.0;
    let y0 = bounds.y_min.floor() - 1.0;
    let y1 = bounds.y_max.ceil() + 1.0;
    let (width, height) = ((x1 - x0) as u32, (y1 - y0) as u32);
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return None;
    }
    let scale = size / metrics.units_per_em.max(1) as f32;
    // Font units (y up) to bitmap pixels (y down).
    let base = Transform::from_row(scale, 0.0, skew * scale, -scale, -x0, y1);
    let palette = font
        .color_palettes()
        .get(0)
        .map(|p| p.colors().to_vec())
        .unwrap_or_default();
    let mut painter = Painter {
        font,
        location,
        palette,
        width,
        height,
        transforms: vec![base],
        clips: Vec::new(),
        layers: vec![Pixmap::new(width, height)?],
    };
    color_glyph.paint(location, &mut painter).ok()?;
    let pixmap = painter.layers.pop()?;
    let mut data = pixmap.take();
    if data.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
        return None;
    }
    unpremultiply(&mut data);
    Some(GlyphBitmap {
        width,
        height,
        left: x0 as i32,
        top: y1 as i32,
        format: BitmapFormat::Rgba,
        data,
    })
}

struct Painter<'a> {
    font: &'a FontRef<'a>,
    location: LocationRef<'a>,
    palette: Vec<skrifa::color::Color>,
    width: u32,
    height: u32,
    transforms: Vec<Transform>,
    /// Intersected clips; empty means unclipped.
    clips: Vec<Mask>,
    layers: Vec<Pixmap>,
}

impl Painter<'_> {
    fn transform(&self) -> Transform {
        *self.transforms.last().expect("base transform")
    }

    fn glyph_path(&self, glyph: GlyphId) -> Option<Path> {
        let outline = self.font.outline_glyphs().get(glyph)?;
        let mut pen = PathPen(PathBuilder::new());
        outline
            .draw(
                DrawSettings::unhinted(Size::unscaled(), self.location),
                &mut pen,
            )
            .ok()?;
        pen.0.finish()
    }

    fn push_clip_path(&mut self, path: Option<Path>) {
        let mut mask = Mask::new(self.width, self.height).expect("non-empty canvas");
        if let Some(path) = path {
            mask.fill_path(&path, FillRule::Winding, true, self.transform());
        }
        if let Some(outer) = self.clips.last() {
            for (m, o) in mask.data_mut().iter_mut().zip(outer.data()) {
                *m = ((*m as u16 * *o as u16 + 127) / 255) as u8;
            }
        }
        self.clips.push(mask);
    }

    fn color(&self, palette_index: u16, alpha: f32) -> Color {
        let (r, g, b, a) = match self.palette.get(palette_index as usize) {
            Some(c) if palette_index != FOREGROUND => (c.red, c.green, c.blue, c.alpha),
            _ => (0, 0, 0, 255),
        };
        Color::from_rgba8(r, g, b, (a as f32 * alpha.clamp(0.0, 1.0)).round() as u8)
    }

    fn stops(&self, stops: &[ColorStop]) -> Vec<GradientStop> {
        stops
            .iter()
            .map(|s| GradientStop::new(s.offset, self.color(s.palette_index, s.alpha)))
            .collect()
    }

    fn shader(&self, brush: &Brush<'_>, transform: Transform) -> Option<Shader<'static>> {
        let point = |p: skrifa::raw::types::Point<f32>| Point::from_xy(p.x, p.y);
        match *brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(Shader::SolidColor(self.color(palette_index, alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => LinearGradient::new(
                point(p0),
                point(p1),
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => RadialGradient::new(
                point(c0),
                r0.max(0.0),
                point(c1),
                r1.max(0.0),
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => SweepGradient::new(
                point(c0),
                start_angle,
                end_angle,
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
        }
        // Degenerate gradients: fall back to their first colour.
        .or_else(|| match brush {
            Brush::LinearGradient { color_stops, .. }
            | Brush::RadialGradient { color_stops, .. }
            | Brush::SweepGradient { color_stops, .. } => color_stops
                .first()
                .map(|s| Shader::SolidColor(self.color(s.palette_index, s.alpha))),
            Brush::Solid { .. } => None,
        })
    }

    fn paint(&self, shader: Shader<'static>) -> Paint<'static> {
        Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        }
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, t: ColrTransform) {
        let t = Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy);
        self.transforms.push(self.transform().pre_concat(t));
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let path = self.glyph_path(glyph);
        self.push_clip_path(path);
    }

    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        let path = Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max).map(PathBuilder::from_rect);
        self.push_clip_path(path);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let Some(shader) = self.shader(&brush, self.transform()) else {
            return;
        };
        let paint = self.paint(shader);
        let rect = Rect::from_xywh(0.0, 0.0, self.width as f32, self.height as f32)
            .expect("non-empty canvas");
        let mask = self.clips.last();
        if let Some(layer) = self.layers.last_mut() {
            layer.fill_rect(rect, &paint, Transform::identity(), mask);
        }
    }

    fn fill_glyph(
        &mut self,
        glyph: GlyphId,
        brush_transform: Option<ColrTransform>,
        brush: Brush<'_>,
    ) {
        let Some(path) = self.glyph_path(glyph) else {
            return;
        };
        let transform = self.transform();
        let brush_space = match brush_transform {
            Some(t) => {
                transform.pre_concat(Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy))
            }
            None => transform,
        };
        let Some(shader) = self.shader(&brush, brush_space) else {
            return;
        };
        let paint = self.paint(shader);
        let mask = self.clips.last();
        if let Some(layer) = self.layers.last_mut() {
            layer.fill_path(&path, &paint, FillRule::Winding, transform, mask);
        }
    }

    fn push_layer(&mut self, _mode: CompositeMode) {
        if let Some(layer) = Pixmap::new(self.width, self.height) {
            self.layers.push(layer);
        }
    }

    fn pop_layer_with_mode(&mut self, mode: CompositeMode) {
        if self.layers.len() < 2 {
            return;
        }
        let layer = self.layers.pop().expect("checked above");
        let paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: blend_mode(mode),
            quality: FilterQuality::Nearest,
        };
        if let Some(parent) = self.layers.last_mut() {
            parent.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), None);
        }
    }
}

struct PathPen(PathBuilder);

impl OutlinePen for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}

fn blend_mode(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::SrcOver => BlendMode::SourceOver,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}
