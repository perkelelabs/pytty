//! Block elements (U+2580..U+259F) and the block-like Symbols for Legacy Computing:
//! sextants, wedges, triangles and eighths (U+1FB00..U+1FB9B) and octants (U+1CD00..).

use super::canvas::Canvas;
use super::tables::{OCTANTS, SEXTANTS, WEDGES};

const LIGHT_SHADE: u8 = 0x40;
const MEDIUM_SHADE: u8 = 0x80;
const DARK_SHADE: u8 = 0xC0;

pub(super) fn draw(c: char, canvas: &mut Canvas) -> bool {
    let cp = c as u32;
    let (w, h) = (canvas.width(), canvas.height());
    match cp {
        0x2580 => upper(canvas, 4),
        0x2581..=0x2587 => lower(canvas, (cp - 0x2580) as i32),
        0x2588 => canvas.rect(0, 0, w, h),
        0x2589..=0x258F => left(canvas, (0x2590 - cp) as i32),
        0x2590 => right(canvas, 4),
        0x2591 => canvas.rect_alpha(0, 0, w, h, LIGHT_SHADE),
        0x2592 => canvas.rect_alpha(0, 0, w, h, MEDIUM_SHADE),
        0x2593 => canvas.rect_alpha(0, 0, w, h, DARK_SHADE),
        0x2594 => upper(canvas, 1),
        0x2595 => right(canvas, 1),
        // Quadrants, bits row by row from the top left like sextants and octants.
        0x2596..=0x259F => {
            const QUADRANTS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            grid(canvas, QUADRANTS[(cp - 0x2596) as usize], 2);
        }
        0x1FB00..=0x1FB3B => grid(canvas, SEXTANTS[(cp - 0x1FB00) as usize], 3),
        0x1FB3C..=0x1FB67 => {
            let points: Vec<_> = WEDGES[(cp - 0x1FB3C) as usize]
                .iter()
                .map(|&(x, y)| {
                    (
                        fraction(w, x as i32, 2) as f32,
                        fraction(h, y as i32, 3) as f32,
                    )
                })
                .collect();
            canvas.polygon(&points);
        }
        0x1FB68..=0x1FB6F | 0x1FB9A | 0x1FB9B => triangles(canvas, cp),
        0x1FB70..=0x1FB75 => {
            let n = (cp - 0x1FB70) as i32 + 1;
            canvas.rect(fraction(w, n, 8), 0, fraction(w, n + 1, 8), h);
        }
        0x1FB76..=0x1FB7B => {
            let n = (cp - 0x1FB76) as i32 + 1;
            canvas.rect(0, fraction(h, n, 8), w, fraction(h, n + 1, 8));
        }
        0x1FB7C => {
            left(canvas, 1);
            lower(canvas, 1);
        }
        0x1FB7D => {
            left(canvas, 1);
            upper(canvas, 1);
        }
        0x1FB7E => {
            right(canvas, 1);
            upper(canvas, 1);
        }
        0x1FB7F => {
            right(canvas, 1);
            lower(canvas, 1);
        }
        0x1FB80 => {
            upper(canvas, 1);
            lower(canvas, 1);
        }
        0x1FB81 => {
            for n in [0, 2, 4, 7] {
                canvas.rect(0, fraction(h, n, 8), w, fraction(h, n + 1, 8));
            }
        }
        0x1FB82..=0x1FB86 => upper(canvas, [2, 3, 5, 6, 7][(cp - 0x1FB82) as usize]),
        0x1FB87..=0x1FB8B => right(canvas, [2, 3, 5, 6, 7][(cp - 0x1FB87) as usize]),
        0x1FB8C => canvas.rect_alpha(0, 0, fraction(w, 1, 2), h, MEDIUM_SHADE),
        0x1FB8D => canvas.rect_alpha(fraction(w, 1, 2), 0, w, h, MEDIUM_SHADE),
        0x1FB8E => canvas.rect_alpha(0, 0, w, fraction(h, 1, 2), MEDIUM_SHADE),
        0x1FB8F => canvas.rect_alpha(0, fraction(h, 1, 2), w, h, MEDIUM_SHADE),
        0x1FB90 => canvas.rect_alpha(0, 0, w, h, MEDIUM_SHADE),
        0x1FB91 => {
            upper(canvas, 4);
            canvas.rect_alpha(0, fraction(h, 1, 2), w, h, MEDIUM_SHADE);
        }
        0x1FB92 => {
            canvas.rect_alpha(0, 0, w, fraction(h, 1, 2), MEDIUM_SHADE);
            lower(canvas, 4);
        }
        0x1FB94 => {
            canvas.rect_alpha(0, 0, fraction(w, 1, 2), h, MEDIUM_SHADE);
            right(canvas, 4);
        }
        0x1CD00..=0x1CDE5 => grid(canvas, OCTANTS[(cp - 0x1CD00) as usize], 4),
        _ => return false,
    }
    true
}

/// `size * n / d`, rounded, so that shared boundaries land on the same pixel everywhere.
fn fraction(size: i32, n: i32, d: i32) -> i32 {
    (size * n + d / 2) / d
}

fn upper(canvas: &mut Canvas, eighths: i32) {
    let h = fraction(canvas.height(), eighths, 8);
    canvas.rect(0, 0, canvas.width(), h);
}

fn lower(canvas: &mut Canvas, eighths: i32) {
    let h = canvas.height();
    canvas.rect(0, h - fraction(h, eighths, 8), canvas.width(), h);
}

fn left(canvas: &mut Canvas, eighths: i32) {
    let w = fraction(canvas.width(), eighths, 8);
    canvas.rect(0, 0, w, canvas.height());
}

fn right(canvas: &mut Canvas, eighths: i32) {
    let w = canvas.width();
    canvas.rect(w - fraction(w, eighths, 8), 0, w, canvas.height());
}

/// Fills cells of a 2-column grid with `rows` rows; bit `i` is cell `i` row by row.
fn grid(canvas: &mut Canvas, mask: u8, rows: i32) {
    let (w, h) = (canvas.width(), canvas.height());
    for i in 0..rows * 2 {
        if mask & (1 << i) != 0 {
            let (col, row) = (i % 2, i / 2);
            canvas.rect(
                fraction(w, col, 2),
                fraction(h, row, rows),
                fraction(w, col + 1, 2),
                fraction(h, row + 1, rows),
            );
        }
    }
}

/// Triangles meeting in the cell centre. Unions are drawn as one polygon so shared
/// anti-aliased edges do not leave seams.
fn triangles(canvas: &mut Canvas, cp: u32) {
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let c = (w / 2.0, h / 2.0);
    let (tl, tr, br, bl) = ((0.0, 0.0), (w, 0.0), (w, h), (0.0, h));
    match cp {
        0x1FB68 => canvas.polygon(&[tl, tr, br, bl, c]),
        0x1FB69 => canvas.polygon(&[tl, c, tr, br, bl]),
        0x1FB6A => canvas.polygon(&[tl, tr, c, br, bl]),
        0x1FB6B => canvas.polygon(&[tl, tr, br, c, bl]),
        0x1FB6C => canvas.polygon(&[tl, c, bl]),
        0x1FB6D => canvas.polygon(&[tl, tr, c]),
        0x1FB6E => canvas.polygon(&[tr, br, c]),
        0x1FB6F => canvas.polygon(&[bl, c, br]),
        0x1FB9A => {
            canvas.polygon(&[tl, tr, c]);
            canvas.polygon(&[bl, c, br]);
        }
        _ => {
            canvas.polygon(&[tl, c, bl]);
            canvas.polygon(&[tr, br, c]);
        }
    }
}
