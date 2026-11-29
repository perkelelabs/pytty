//! Box drawing, U+2500..U+257F.

use tiny_skia::PathBuilder;

use super::canvas::Canvas;
use crate::CellMetrics;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    None,
    Light,
    Heavy,
    Double,
}

/// Line weights `up, right, down, left` per codepoint from U+2500; `....` marks characters
/// drawn by dedicated code (dashes, arcs, diagonals).
const LINES: [&str; 128] = [
    "-L-L", "-H-H", "L-L-", "H-H-", "....", "....", "....", "....", // 2500
    "....", "....", "....", "....", "-LL-", "-HL-", "-LH-", "-HH-", // 2508
    "--LL", "--LH", "--HL", "--HH", "LL--", "LH--", "HL--", "HH--", // 2510
    "L--L", "L--H", "H--L", "H--H", "LLL-", "LHL-", "HLL-", "LLH-", // 2518
    "HLH-", "HHL-", "LHH-", "HHH-", "L-LL", "L-LH", "H-LL", "L-HL", // 2520
    "H-HL", "H-LH", "L-HH", "H-HH", "-LLL", "-LLH", "-HLL", "-HLH", // 2528
    "-LHL", "-LHH", "-HHL", "-HHH", "LL-L", "LL-H", "LH-L", "LH-H", // 2530
    "HL-L", "HL-H", "HH-L", "HH-H", "LLLL", "LLLH", "LHLL", "LHLH", // 2538
    "HLLL", "LLHL", "HLHL", "HLLH", "HHLL", "LLHH", "LHHL", "HHLH", // 2540
    "LHHH", "HLHH", "HHHL", "HHHH", "....", "....", "....", "....", // 2548
    "-D-D", "D-D-", "-DL-", "-LD-", "-DD-", "--LD", "--DL", "--DD", // 2550
    "LD--", "DL--", "DD--", "L--D", "D--L", "D--D", "LDL-", "DLD-", // 2558
    "DDD-", "L-LD", "D-DL", "D-DD", "-DLD", "-LDL", "-DDD", "LD-D", // 2560
    "DL-L", "DD-D", "LDLD", "DLDL", "DDDD", "....", "....", "....", // 2568
    "....", "....", "....", "....", "---L", "L---", "-L--", "--L-", // 2570
    "---H", "H---", "-H--", "--H-", "-H-L", "L-H-", "-L-H", "H-L-", // 2578
];

pub(super) fn draw(c: char, canvas: &mut Canvas, m: &CellMetrics) -> bool {
    let cp = c as u32;
    if !(0x2500..=0x257F).contains(&cp) {
        return false;
    }
    let light = m.box_thickness as i32;
    let heavy = light * 2;
    match cp {
        // Triple, quadruple and double dashes.
        0x2504 => dash_horizontal(canvas, 3, light),
        0x2505 => dash_horizontal(canvas, 3, heavy),
        0x2506 => dash_vertical(canvas, 3, light),
        0x2507 => dash_vertical(canvas, 3, heavy),
        0x2508 => dash_horizontal(canvas, 4, light),
        0x2509 => dash_horizontal(canvas, 4, heavy),
        0x250A => dash_vertical(canvas, 4, light),
        0x250B => dash_vertical(canvas, 4, heavy),
        0x254C => dash_horizontal(canvas, 2, light),
        0x254D => dash_horizontal(canvas, 2, heavy),
        0x254E => dash_vertical(canvas, 2, light),
        0x254F => dash_vertical(canvas, 2, heavy),
        0x256D..=0x2570 => arc(canvas, cp, light),
        0x2571..=0x2573 => diagonals(canvas, cp, light),
        _ => {
            let spec = LINES[(cp - 0x2500) as usize].as_bytes();
            let w = |i: usize| match spec[i] {
                b'L' => Weight::Light,
                b'H' => Weight::Heavy,
                b'D' => Weight::Double,
                _ => Weight::None,
            };
            lines(canvas, [w(0), w(1), w(2), w(3)], light);
        }
    }
    true
}

/// Draws up to four lines meeting in the middle of the cell, with joins that match how
/// fonts with well-designed box drawing do it (heavy wins, doubles leave the gap open).
fn lines(canvas: &mut Canvas, [up, right, down, left]: [Weight; 4], light: i32) {
    use Weight::*;
    let (width, height) = (canvas.width(), canvas.height());
    let heavy = light * 2;

    let h_light_top = (height - light).max(0) / 2;
    let h_light_bottom = h_light_top + light;
    let h_heavy_top = (height - heavy).max(0) / 2;
    let h_heavy_bottom = h_heavy_top + heavy;
    let h_double_top = h_light_top - light;
    let h_double_bottom = h_light_bottom + light;

    let v_light_left = (width - light).max(0) / 2;
    let v_light_right = v_light_left + light;
    let v_heavy_left = (width - heavy).max(0) / 2;
    let v_heavy_right = v_heavy_left + heavy;
    let v_double_left = v_light_left - light;
    let v_double_right = v_light_right + light;

    // Where the vertical lines stop, given the horizontal lines they meet.
    let up_bottom = if left == Heavy || right == Heavy {
        h_heavy_bottom
    } else if left != right || down == up {
        if left == Double || right == Double {
            h_double_bottom
        } else {
            h_light_bottom
        }
    } else if left == None && right == None {
        h_light_bottom
    } else {
        h_light_top
    };
    let down_top = if left == Heavy || right == Heavy {
        h_heavy_top
    } else if left != right || up == down {
        if left == Double || right == Double {
            h_double_top
        } else {
            h_light_top
        }
    } else if left == None && right == None {
        h_light_top
    } else {
        h_light_bottom
    };
    // Where the horizontal lines stop, given the vertical lines they meet.
    let left_right = if up == Heavy || down == Heavy {
        v_heavy_right
    } else if up != down || left == right {
        if up == Double || down == Double {
            v_double_right
        } else {
            v_light_right
        }
    } else if up == None && down == None {
        v_light_right
    } else {
        v_light_left
    };
    let right_left = if up == Heavy || down == Heavy {
        v_heavy_left
    } else if up != down || right == left {
        if up == Double || down == Double {
            v_double_left
        } else {
            v_light_left
        }
    } else if up == None && down == None {
        v_light_left
    } else {
        v_light_right
    };

    match up {
        None => {}
        Light => canvas.rect(v_light_left, 0, v_light_right, up_bottom),
        Heavy => canvas.rect(v_heavy_left, 0, v_heavy_right, up_bottom),
        Double => {
            let left_bottom = if left == Double {
                h_light_top
            } else {
                up_bottom
            };
            let right_bottom = if right == Double {
                h_light_top
            } else {
                up_bottom
            };
            canvas.rect(v_double_left, 0, v_light_left, left_bottom);
            canvas.rect(v_light_right, 0, v_double_right, right_bottom);
        }
    }
    match right {
        None => {}
        Light => canvas.rect(right_left, h_light_top, width, h_light_bottom),
        Heavy => canvas.rect(right_left, h_heavy_top, width, h_heavy_bottom),
        Double => {
            let top_left = if up == Double {
                v_light_right
            } else {
                right_left
            };
            let bottom_left = if down == Double {
                v_light_right
            } else {
                right_left
            };
            canvas.rect(top_left, h_double_top, width, h_light_top);
            canvas.rect(bottom_left, h_light_bottom, width, h_double_bottom);
        }
    }
    match down {
        None => {}
        Light => canvas.rect(v_light_left, down_top, v_light_right, height),
        Heavy => canvas.rect(v_heavy_left, down_top, v_heavy_right, height),
        Double => {
            let left_top = if left == Double {
                h_light_bottom
            } else {
                down_top
            };
            let right_top = if right == Double {
                h_light_bottom
            } else {
                down_top
            };
            canvas.rect(v_double_left, left_top, v_light_left, height);
            canvas.rect(v_light_right, right_top, v_double_right, height);
        }
    }
    match left {
        None => {}
        Light => canvas.rect(0, h_light_top, left_right, h_light_bottom),
        Heavy => canvas.rect(0, h_heavy_top, left_right, h_heavy_bottom),
        Double => {
            let top_right = if up == Double {
                v_light_left
            } else {
                left_right
            };
            let bottom_right = if down == Double {
                v_light_left
            } else {
                left_right
            };
            canvas.rect(0, h_double_top, top_right, h_light_top);
            canvas.rect(0, h_light_bottom, bottom_right, h_double_bottom);
        }
    }
}

/// Splits `len` px into `count` dashes separated by gaps, starting and ending with half a
/// gap so the pattern continues across cells. Returns `(start, end)` pairs.
fn dashes(len: i32, count: i32, thickness: i32) -> Vec<(i32, i32)> {
    let desired_gap = thickness.max(4);
    // Each dash is followed by one gap (the last one wraps into the next cell).
    if len < count * 2 {
        return vec![(0, len)];
    }
    let gap = desired_gap.min(len / (2 * count));
    let total_dash = len - gap * count;
    let (dash, mut extra) = (total_dash / count, total_dash % count);
    let mut pos = gap / 2;
    (0..count)
        .map(|_| {
            let mut d = dash;
            if extra > 0 {
                d += 1;
                extra -= 1;
            }
            let span = (pos, pos + d);
            pos += d + gap;
            span
        })
        .collect()
}

fn dash_horizontal(canvas: &mut Canvas, count: i32, thickness: i32) {
    let y = (canvas.height() - thickness).max(0) / 2;
    for (x0, x1) in dashes(canvas.width(), count, thickness) {
        canvas.rect(x0, y, x1, y + thickness);
    }
}

fn dash_vertical(canvas: &mut Canvas, count: i32, thickness: i32) {
    let x = (canvas.width() - thickness).max(0) / 2;
    for (y0, y1) in dashes(canvas.height(), count, thickness) {
        canvas.rect(x, y0, x + thickness, y1);
    }
}

/// Rounded corners: a quarter circle joining the centre lines of two edges, with straight
/// segments so the ends line up with ordinary light lines.
fn arc(canvas: &mut Canvas, cp: u32, light: i32) {
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let t = light as f32;
    // Centre lines of light strokes, matching `lines()`.
    let cx = ((canvas.width() - light).max(0) / 2) as f32 + t / 2.0;
    let cy = ((canvas.height() - light).max(0) / 2) as f32 + t / 2.0;
    let r = (w.min(h) / 2.0).min(cx).min(cy).max(t);
    // Distance of the cubic control points for a quarter circle.
    let k = r * 0.552_284_8;
    // (vertical edge y, horizontal edge x, vertical direction, horizontal direction)
    let (vy, hx, dy, dx) = match cp {
        0x256D => (h, w, 1.0, 1.0),       // down and right
        0x256E => (h, 0.0, 1.0, -1.0),    // down and left
        0x256F => (0.0, 0.0, -1.0, -1.0), // up and left
        _ => (0.0, w, -1.0, 1.0),         // up and right
    };
    let mut pb = PathBuilder::new();
    pb.move_to(cx, vy);
    pb.line_to(cx, cy + dy * r);
    pb.cubic_to(
        cx,
        cy + dy * (r - k),
        cx + dx * (r - k),
        cy,
        cx + dx * r,
        cy,
    );
    pb.line_to(hx, cy);
    if let Some(path) = pb.finish() {
        canvas.stroke(&path, t);
    }
}

/// Diagonals reach past the corners so that diagonals in neighbouring cells connect.
fn diagonals(canvas: &mut Canvas, cp: u32, light: i32) {
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let t = light as f32;
    let (ex, ey) = (w / h * t, t);
    if cp == 0x2571 || cp == 0x2573 {
        canvas.line((w + ex, -ey), (-ex, h + ey), t);
    }
    if cp == 0x2572 || cp == 0x2573 {
        canvas.line((-ex, -ey), (w + ex, h + ey), t);
    }
}
