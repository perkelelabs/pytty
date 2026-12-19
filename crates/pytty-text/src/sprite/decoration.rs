//! Text decorations. Each pattern repeats with the cell width, so a run of decorated
//! cells forms one continuous line.

use pytty_frame::Underline;
use tiny_skia::PathBuilder;

use super::canvas::Canvas;
use crate::CellMetrics;

pub(super) fn underline(canvas: &mut Canvas, m: &CellMetrics, style: Underline) {
    let (w, h) = (canvas.width(), canvas.height());
    let t = m.underline_thickness as i32;
    // Keep `extent` px starting at the underline position inside the cell.
    let top = |extent: i32| (m.underline_position as i32).min(h - extent).max(0);
    match style {
        Underline::None => {}
        Underline::Single => {
            let y = top(t);
            canvas.rect(0, y, w, y + t);
        }
        Underline::Double => {
            let y = top(3 * t);
            canvas.rect(0, y, w, y + t);
            canvas.rect(0, y + 2 * t, w, y + 3 * t);
        }
        Underline::Dotted => {
            let y = top(t);
            let count = (w / (2 * t)).max(1);
            let pitch = w as f32 / count as f32;
            for i in 0..count {
                let x = (i as f32 * pitch + (pitch - t as f32) / 2.0).round() as i32;
                canvas.rect(x, y, x + t, y + t);
            }
        }
        Underline::Dashed => {
            let y = top(t);
            let dash = (w as f32 / 4.0).round().max(1.0) as i32;
            for start in [
                (w as f32 / 8.0).round() as i32,
                (w as f32 * 5.0 / 8.0).round() as i32,
            ] {
                canvas.rect(start, y, start + dash, y + t);
            }
        }
        Underline::Curly => curly(canvas, m),
    }
}

/// One sine period per cell, so neighbouring cells continue the wave.
fn curly(canvas: &mut Canvas, m: &CellMetrics) {
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let t = m.underline_thickness as f32;
    let amplitude = (2.0 * t).max(w / 4.0).min(h / 4.0).max(1.0);
    let half = (amplitude + t) / 2.0;
    let center = (m.underline_position as f32 + half).min(h - half);
    let mut pb = PathBuilder::new();
    // Overshoot both edges by a stroke width so the ends join the neighbours seamlessly.
    let (from, to) = (-t, w + t);
    let steps = ((to - from) * 2.0).ceil().max(8.0) as usize;
    for i in 0..=steps {
        let x = from + (to - from) * i as f32 / steps as f32;
        let y = center - amplitude / 2.0 * (x / w * std::f32::consts::TAU).sin();
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if let Some(path) = pb.finish() {
        canvas.stroke(&path, t);
    }
}

pub(super) fn strikethrough(canvas: &mut Canvas, m: &CellMetrics) {
    let y = m.strikethrough_position as i32;
    canvas.rect(0, y, canvas.width(), y + m.strikethrough_thickness as i32);
}

pub(super) fn overline(canvas: &mut Canvas, m: &CellMetrics) {
    canvas.rect(0, 0, canvas.width(), m.underline_thickness as i32);
}
