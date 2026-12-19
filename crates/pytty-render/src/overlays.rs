//! What a frame draws over and under its rows besides text: the cursor, overlays (search
//! matches, the cursor guide, prompt marks), the visual bell, and inline image placements.

use pytty_frame::{CursorShape, Frame, OverlayKind, Rgb, Z_BELOW_BACKGROUNDS};
use pytty_text::CellMetrics;

use crate::backend::{ImageDraw, ImageLayer, Quad, quad_kind};
use crate::grid::{solid, unit_to_u8};

/// Stripes over a pane getting broadcast input (iTerm2 stripes those red). Fills blend in
/// linear light, so dark backgrounds need a much smaller alpha than light ones to stay a
/// subtle tint that leaves dim text readable.
const BROADCAST_COLOR: Rgb = Rgb::new(0xe0, 0x38, 0x38);
const BROADCAST_DARK_ALPHA: u8 = 0x05;
const BROADCAST_LIGHT_ALPHA: u8 = 0x16;

/// Peak opacity of the visual bell's flash. Fills blend in linear light, so this is about
/// what a quarter of white blended in sRGB (Core Animation, GTK) looks like on a dark
/// background.
const FLASH_ALPHA: f32 = 0.1;

/// Appends the cursor, overlay and prompt-mark quads, drawn below (`under`) or above (`over`)
/// text. `surface` is the whole surface relative to the grid origin: x, y, width, height.
pub(crate) fn overlay_quads(
    frame: &Frame,
    m: &CellMetrics,
    surface: [i32; 4],
    under: &mut Vec<Quad>,
    over: &mut Vec<Quad>,
) {
    if frame.broadcast {
        let dark = Rgb::WHITE.contrast(frame.background) >= Rgb::BLACK.contrast(frame.background);
        let alpha = if dark {
            BROADCAST_DARK_ALPHA
        } else {
            BROADCAST_LIGHT_ALPHA
        };
        under.push(Quad {
            kind: quad_kind::STRIPES,
            ..solid(
                surface[0],
                surface[1],
                surface[2],
                surface[3],
                BROADCAST_COLOR,
                alpha,
            )
        });
    }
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
                let width =
                    (m.box_thickness as i32 * 2).min((gutter - 2).max(m.box_thickness as i32));
                let x = if gutter >= width + 2 {
                    -(width + (gutter - width) / 2)
                } else {
                    0
                };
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
    let color = if Rgb::WHITE.contrast(bg) >= Rgb::BLACK.contrast(bg) {
        Rgb::WHITE
    } else {
        Rgb::BLACK
    };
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
            pos: [
                p.col as f32 * cw + p.offset[0] as f32,
                p.row as f32 * ch + p.offset[1] as f32,
            ],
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
    layers
        .iter_mut()
        .for_each(|layer| layer.sort_by_key(|d| d.z));
}
