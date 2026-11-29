//! Pane badges (iTerm2's): the text in the terminal font's bold face, as large as fits half
//! the pane's width and a fifth of its height, 10 px from its edges. The text is rasterized
//! into a texture only when it changes or the size it should have drifts out of a band
//! around the rasterized one (the texture is drawn scaled in between), so resizing a pane
//! does not rasterize it every frame.

use kukka_frame::{Badge, BadgePosition};
use kukka_text::{BitmapFormat, CellMetrics, FontConfig, FontStyle, Fonts, GlyphBitmap, RunCell};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::backend::Backend;

/// Largest share of the pane's width and height the badge takes (iTerm2's defaults).
const MAX_SHARE: [f32; 2] = [0.5, 0.2];
/// Distance from the pane's edges, logical px.
const MARGIN: f32 = 10.0;
/// Font size bounds in points (iTerm2's).
const POINTS: (f32, f32) = (4.0, 100.0);
/// The texture is rasterized this much larger than needed and drawn down to the size
/// needed while that stays within this factor below it.
const HEADROOM: f32 = 1.1;

#[derive(Default)]
pub(crate) struct BadgeCache {
    raster: Option<Raster>,
}

/// What the uploaded texture shows.
struct Raster {
    badge: Badge,
    font: FontConfig,
    scale_factor: f32,
    /// Font size in points it was rasterized at.
    points: f32,
    /// Texture size, px.
    size: [u32; 2],
}

/// One line of the badge, laid out in cells like terminal text.
struct Line<'a> {
    cells: Vec<RunCell<'a>>,
    cols: usize,
}

impl BadgeCache {
    /// Where the badge goes this frame, in surface px (x, y, width, height), after
    /// uploading a new texture if needed. `config` is the terminal font, `m` its metrics.
    pub fn update(
        &mut self,
        badge: Option<&Badge>,
        config: &FontConfig,
        m: &CellMetrics,
        scale_factor: f32,
        surface: (u32, u32),
        backend: &mut dyn Backend,
    ) -> Option<[f32; 4]> {
        let badge = badge.filter(|badge| badge.alpha > 0.0);
        let (cols, lines) = badge.map_or((0, 0), |badge| extent(&badge.text));
        let (Some(badge), 1..) = (badge, cols) else {
            if self.raster.take().is_some() {
                backend.set_badge(None);
            }
            return None;
        };
        // Cells scale with the font size, up to rounding.
        let max = [
            surface.0 as f32 * MAX_SHARE[0],
            surface.1 as f32 * MAX_SHARE[1],
        ];
        let fit = (max[0] / (cols * m.cell_width as usize) as f32)
            .min(max[1] / (lines * m.cell_height as usize) as f32);
        let points = (config.size * fit).clamp(POINTS.0, POINTS.1);
        let current = self.raster.as_ref().is_some_and(|r| {
            r.badge == *badge
                && r.font == *config
                && r.scale_factor == scale_factor
                && points <= r.points
                && points * HEADROOM * HEADROOM >= r.points
        });
        if !current {
            let raster_points = (points * HEADROOM).min(POINTS.1);
            let lines = layout(&badge.text);
            let Some((size, rgba)) =
                rasterize(badge, &lines, cols, config, raster_points, scale_factor)
            else {
                self.raster = None;
                backend.set_badge(None);
                return None;
            };
            backend.set_badge(Some((size, &rgba)));
            self.raster = Some(Raster {
                badge: badge.clone(),
                font: config.clone(),
                scale_factor,
                points: raster_points,
                size,
            });
        }
        let raster = self.raster.as_ref()?;
        let shrink = (points / raster.points).min(1.0);
        let (w, h) = (
            raster.size[0] as f32 * shrink,
            raster.size[1] as f32 * shrink,
        );
        let margin = (MARGIN * scale_factor).round();
        let (left, top) = match badge.position {
            BadgePosition::TopLeft => (true, true),
            BadgePosition::TopRight => (false, true),
            BadgePosition::BottomLeft => (true, false),
            BadgePosition::BottomRight => (false, false),
        };
        let x = if left {
            margin
        } else {
            (surface.0 as f32 - margin - w).round()
        };
        let y = if top {
            margin
        } else {
            (surface.1 as f32 - margin - h).round()
        };
        Some([x, y, w, h])
    }
}

/// The widest line of `text` in cells, and its number of lines, as [`layout`] lays it out
/// (without allocating, for every frame).
fn extent(text: &str) -> (usize, usize) {
    let width = |line: &str| -> usize {
        line.graphemes(true)
            .filter(|g| !g.chars().all(char::is_control))
            .map(|g| 1 + usize::from(g.width() >= 2))
            .sum()
    };
    text.lines().fold((0, 0), |(cols, lines), line| {
        (cols.max(width(line)), lines + 1)
    })
}

/// `text` split into lines of cells; control characters are dropped.
fn layout(text: &str) -> Vec<Line<'_>> {
    text.lines()
        .map(|line| {
            let cells: Vec<RunCell<'_>> = line
                .graphemes(true)
                .filter(|g| !g.chars().all(char::is_control))
                .map(|g| RunCell {
                    text: g,
                    wide: g.width() >= 2,
                })
                .collect();
            let cols = cells.iter().map(|cell| 1 + usize::from(cell.wide)).sum();
            Line { cells, cols }
        })
        .collect()
}

/// The badge in the bold face of `font` at `points`: sRGB RGBA, straight alpha. Lines align
/// to the side of the pane the badge sits on.
fn rasterize(
    badge: &Badge,
    lines: &[Line<'_>],
    cols: usize,
    font: &FontConfig,
    points: f32,
    scale_factor: f32,
) -> Option<([u32; 2], Vec<u8>)> {
    let config = FontConfig {
        size: points,
        ..font.clone()
    };
    let mut fonts = Fonts::new(&config, scale_factor)
        .inspect_err(|err| log::warn!("badge font: {err}"))
        .ok()?;
    let m = *fonts.metrics();
    let (cw, ch) = (m.cell_width as usize, m.cell_height as usize);
    let size = [(cols * cw) as u32, (lines.len() * ch) as u32];
    let mut canvas = vec![0; size[0] as usize * size[1] as usize * 4];
    let right = matches!(
        badge.position,
        BadgePosition::TopRight | BadgePosition::BottomRight
    );
    let color = [badge.color.r, badge.color.g, badge.color.b];
    for (row, line) in lines.iter().enumerate() {
        let mut col = if right { cols - line.cols } else { 0 };
        let mut rest = &line.cells[..];
        while let Some(first) = rest.first() {
            let face = fonts.face_for(first.text, FontStyle::Bold);
            let len = 1 + rest[1..]
                .iter()
                .take_while(|cell| fonts.face_for(cell.text, FontStyle::Bold) == face)
                .count();
            let (run, next) = rest.split_at(len);
            let glyphs = fonts.shape(face, run).to_vec();
            for glyph in glyphs {
                let Some(bitmap) = fonts.rasterize(face, glyph.glyph, glyph.fit) else {
                    continue;
                };
                let pen = (col + glyph.col as usize) as i32 * cw as i32 + glyph.x;
                let baseline = (row * ch) as i32 + m.baseline as i32 - glyph.y;
                draw(
                    &mut canvas,
                    size[0] as usize,
                    &bitmap,
                    [pen + bitmap.left, baseline - bitmap.top],
                    color,
                );
            }
            col += run
                .iter()
                .map(|cell| 1 + usize::from(cell.wide))
                .sum::<usize>();
            rest = next;
        }
    }
    let alpha = badge.alpha.clamp(0.0, 1.0);
    for px in canvas.as_chunks_mut::<4>().0 {
        px[3] = (f32::from(px[3]) * alpha).round() as u8;
    }
    Some((size, canvas))
}

/// Draws `bitmap` (coverage in `color`, or colour) over `canvas` with its top-left at `at`.
fn draw(canvas: &mut [u8], width: usize, bitmap: &GlyphBitmap, at: [i32; 2], color: [u8; 3]) {
    let height = canvas.len() / 4 / width;
    let bpp = bitmap.format.bytes_per_pixel();
    for (r, src_row) in bitmap
        .data
        .chunks_exact(bitmap.width as usize * bpp)
        .enumerate()
    {
        let Some(y) = usize::try_from(at[1] + r as i32)
            .ok()
            .filter(|&y| y < height)
        else {
            continue;
        };
        for (c, texel) in src_row.chunks_exact(bpp).enumerate() {
            let Some(x) = usize::try_from(at[0] + c as i32)
                .ok()
                .filter(|&x| x < width)
            else {
                continue;
            };
            let src = match bitmap.format {
                BitmapFormat::Alpha => [color[0], color[1], color[2], texel[0]],
                BitmapFormat::Rgba => [texel[0], texel[1], texel[2], texel[3]],
            };
            let i = (y * width + x) * 4;
            over(&mut canvas[i..i + 4], src);
        }
    }
}

/// Straight-alpha `src` over `dst`.
fn over(dst: &mut [u8], src: [u8; 4]) {
    let (sa, da) = (f32::from(src[3]) / 255.0, f32::from(dst[3]) / 255.0);
    let a = sa + da * (1.0 - sa);
    if a <= 0.0 {
        return;
    }
    for (d, s) in dst[..3].iter_mut().zip(src) {
        *d = ((f32::from(s) * sa + f32::from(*d) * da * (1.0 - sa)) / a).round() as u8;
    }
    dst[3] = (a * 255.0).round() as u8;
}
