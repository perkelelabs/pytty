//! Powerline separators, U+E0B0..U+E0BF, drawn edge to edge so they meet the neighbouring
//! cell backgrounds exactly.

use tiny_skia::PathBuilder;

use super::canvas::Canvas;
use crate::CellMetrics;

pub(super) fn draw(c: char, canvas: &mut Canvas, m: &CellMetrics) -> bool {
    let cp = c as u32;
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let t = m.box_thickness as f32;
    let (tl, tr, br, bl) = ((0.0, 0.0), (w, 0.0), (w, h), (0.0, h));
    match cp {
        0xE0B0 => canvas.polygon(&[tl, (w, h / 2.0), bl]),
        0xE0B2 => canvas.polygon(&[tr, (0.0, h / 2.0), br]),
        0xE0B1 | 0xE0B3 => {
            // Thin chevrons: inset by half a stroke so the stroke stays inside the cell.
            let (from, tip) = if cp == 0xE0B1 {
                (0.0, w - t / 2.0)
            } else {
                (w, t / 2.0)
            };
            let mut pb = PathBuilder::new();
            pb.move_to(from, 0.0);
            pb.line_to(tip, h / 2.0);
            pb.line_to(from, h);
            if let Some(path) = pb.finish() {
                canvas.stroke(&path, t);
            }
        }
        0xE0B4..=0xE0B7 => half_circle(canvas, cp, t),
        0xE0B8 => canvas.polygon(&[tl, br, bl]),
        0xE0BA => canvas.polygon(&[tr, br, bl]),
        0xE0BC => canvas.polygon(&[tl, tr, bl]),
        0xE0BE => canvas.polygon(&[tl, tr, br]),
        0xE0B9 | 0xE0BF => canvas.line((0.0, 0.0), (w, h), t),
        0xE0BB | 0xE0BD => canvas.line((0.0, h), (w, 0.0), t),
        _ => return false,
    }
    true
}

/// Half ellipses spanning the full cell height: U+E0B4 solid right, U+E0B5 thin right,
/// U+E0B6 solid left, U+E0B7 thin left.
fn half_circle(canvas: &mut Canvas, cp: u32, t: f32) {
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let solid = cp == 0xE0B4 || cp == 0xE0B6;
    let right = cp == 0xE0B4 || cp == 0xE0B5;
    // Outlines stay inside the cell: shrink the ellipse by half a stroke.
    let inset = if solid { 0.0 } else { t / 2.0 };
    let (rx, ry) = (w - inset, h / 2.0 - inset);
    let (x0, dir) = if right { (0.0, 1.0) } else { (w, -1.0) };
    let cy = h / 2.0;
    let k = 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x0, cy - ry);
    pb.cubic_to(
        x0 + dir * rx * k,
        cy - ry,
        x0 + dir * rx,
        cy - ry * k,
        x0 + dir * rx,
        cy,
    );
    pb.cubic_to(
        x0 + dir * rx,
        cy + ry * k,
        x0 + dir * rx * k,
        cy + ry,
        x0,
        cy + ry,
    );
    if solid {
        pb.close();
    }
    if let Some(path) = pb.finish() {
        if solid {
            canvas.fill(&path);
        } else {
            canvas.stroke(&path, t);
        }
    }
}
