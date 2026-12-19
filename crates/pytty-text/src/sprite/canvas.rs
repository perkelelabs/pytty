use tiny_skia::{FillRule, LineCap, LineJoin, Mask, Path, PathBuilder, Stroke, Transform};

use crate::raster::{BitmapFormat, GlyphBitmap};

/// A cell-sized coverage canvas. Axis-aligned rectangles are written pixel-exact so that
/// lines in neighbouring cells meet without seams; curves and diagonals are anti-aliased by
/// tiny-skia.
pub(super) struct Canvas {
    mask: Mask,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        let mask = Mask::new(width.max(1), height.max(1)).expect("non-zero canvas size");
        Self { mask }
    }

    pub fn width(&self) -> i32 {
        self.mask.width() as i32
    }

    pub fn height(&self) -> i32 {
        self.mask.height() as i32
    }

    /// Fills `[x0, x1) x [y0, y1)` (clipped) with full coverage.
    pub fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.rect_alpha(x0, y0, x1, y1, 255);
    }

    /// Fills `[x0, x1) x [y0, y1)` (clipped), keeping the higher coverage per pixel.
    pub fn rect_alpha(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, alpha: u8) {
        let (w, h) = (self.width(), self.height());
        let (x0, x1) = (x0.clamp(0, w), x1.clamp(0, w));
        let (y0, y1) = (y0.clamp(0, h), y1.clamp(0, h));
        let stride = w as usize;
        let data = self.mask.data_mut();
        for y in y0..y1 {
            let row = &mut data[y as usize * stride..][x0 as usize..x1 as usize];
            for px in row {
                *px = (*px).max(alpha);
            }
        }
    }

    /// Fills a closed polygon with anti-aliased edges.
    pub fn polygon(&mut self, points: &[(f32, f32)]) {
        let mut pb = PathBuilder::new();
        for (i, &(x, y)) in points.iter().enumerate() {
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        pb.close();
        if let Some(path) = pb.finish() {
            self.fill(&path);
        }
    }

    pub fn fill(&mut self, path: &Path) {
        self.mask
            .fill_path(path, FillRule::Winding, true, Transform::identity());
    }

    /// Strokes `path` with butt caps and round joins.
    pub fn stroke(&mut self, path: &Path, width: f32) {
        let stroke = Stroke {
            width,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        if let Some(outline) = path.stroke(&stroke, 1.0) {
            self.fill(&outline);
        }
    }

    /// Strokes the straight line `a -> b`.
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32) {
        let mut pb = PathBuilder::new();
        pb.move_to(a.0, a.1);
        pb.line_to(b.0, b.1);
        if let Some(path) = pb.finish() {
            self.stroke(&path, width);
        }
    }

    /// Converts to a bitmap trimmed to its non-empty pixels, placed so that the canvas
    /// top-left sits at the cell origin when the pen is on a baseline `baseline` px below the
    /// cell top. Returns `None` when nothing was drawn.
    pub fn into_bitmap(self, baseline: u32) -> Option<GlyphBitmap> {
        let (w, h) = (self.mask.width() as usize, self.mask.height() as usize);
        let data = self.mask.data();
        let rows_used = |y: usize| data[y * w..(y + 1) * w].iter().any(|&a| a != 0);
        let top = (0..h).find(|&y| rows_used(y))?;
        let bottom = (0..h).rfind(|&y| rows_used(y))? + 1;
        let col_used = |x: usize| (top..bottom).any(|y| data[y * w + x] != 0);
        let left = (0..w).find(|&x| col_used(x))?;
        let right = (0..w).rfind(|&x| col_used(x))? + 1;
        let mut out = Vec::with_capacity((right - left) * (bottom - top));
        for y in top..bottom {
            out.extend_from_slice(&data[y * w + left..y * w + right]);
        }
        Some(GlyphBitmap {
            width: (right - left) as u32,
            height: (bottom - top) as u32,
            left: left as i32,
            top: baseline as i32 - top as i32,
            format: BitmapFormat::Alpha,
            data: out,
        })
    }
}
