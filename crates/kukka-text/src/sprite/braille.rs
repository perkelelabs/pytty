//! Braille patterns, U+2800..U+28FF: square dots on a 2x4 grid, evenly spaced so that dots
//! keep their spacing across cell boundaries.

use super::canvas::Canvas;

pub(super) fn draw(c: char, canvas: &mut Canvas) -> bool {
    let cp = c as u32;
    if !(0x2800..=0x28FF).contains(&cp) {
        return false;
    }
    let (w, h) = (canvas.width(), canvas.height());
    let mut dot = (w / 4).min(h / 8);
    let mut x_spacing = w / 4;
    let mut y_spacing = h / 8;
    let mut x_margin = x_spacing / 2;
    let mut y_margin = y_spacing / 2;
    let mut x_left = w - 2 * x_margin - x_spacing - 2 * dot;
    let mut y_left = h - 2 * y_margin - 3 * y_spacing - 4 * dot;
    // Hand out leftover pixels: a visible dot first, then margins, spacing, dot size.
    if dot == 0 && x_left >= 2 && y_left >= 4 {
        dot = 1;
        x_left -= 2;
        y_left -= 4;
    }
    if x_margin == 0 && x_left >= 2 {
        x_margin = 1;
        x_left -= 2;
    }
    if y_margin == 0 && y_left >= 2 {
        y_margin = 1;
        y_left -= 2;
    }
    if x_left >= 1 {
        x_spacing += 1;
        x_left -= 1;
    }
    if y_left >= 3 {
        y_spacing += 1;
        y_left -= 3;
    }
    if x_left >= 2 {
        x_margin += 1;
        x_left -= 2;
    }
    if y_left >= 2 {
        y_margin += 1;
        y_left -= 2;
    }
    if x_left >= 2 && y_left >= 4 {
        dot += 1;
    }
    let dot = dot.max(1);
    let xs = [x_margin, x_margin + dot + x_spacing];
    let ys: [i32; 4] = std::array::from_fn(|i| y_margin + i as i32 * (dot + y_spacing));
    // Dots 1-3 and 4-6 run down the left and right columns, 7 and 8 are the bottom row.
    const DOTS: [(usize, usize); 8] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (1, 0),
        (1, 1),
        (1, 2),
        (0, 3),
        (1, 3),
    ];
    let bits = cp - 0x2800;
    for (i, &(col, row)) in DOTS.iter().enumerate() {
        if bits & (1 << i) != 0 {
            let (x, y) = (xs[col], ys[row]);
            canvas.rect(x, y, x + dot, y + dot);
        }
    }
    true
}
