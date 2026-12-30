//! Procedural app icon matching the Linux (`com.perkelelabs.PyTTY.svg`) and macOS
//! (`apps/macos/scripts/make-icon.swift`) PyTTY icons: a clean dark terminal body with a `>`
//! prompt and a wooden Finnish sauna bucket ("pytty" / kiulu) with a tall upright stave handle,
//! water inside, and slim graphite hoops following the bucket's elliptical curvature. Rendered at
//! build time so no binary assets live in the repo.

const SUPERSAMPLE: u32 = 4;

type Rgba = [f32; 4];

const BG_TOP: Rgba = [0.19, 0.23, 0.34, 1.0];
const BG_BOTTOM: Rgba = [0.10, 0.13, 0.20, 1.0];
const BEZEL_HI: Rgba = [0.30, 0.36, 0.52, 1.0];
const SCREEN_TOP: Rgba = [0.07, 0.10, 0.16, 1.0];
const SCREEN_BOTTOM: Rgba = [0.05, 0.06, 0.11, 1.0];
const DOT_RED: Rgba = [0.88, 0.35, 0.28, 1.0];
const DOT_YELLOW: Rgba = [0.99, 0.90, 0.54, 1.0];
const DOT_GREEN: Rgba = [0.55, 0.91, 0.60, 1.0];
const PROMPT: Rgba = [0.97, 0.95, 0.89, 1.0];
const WOOD_DARK: Rgba = [0.55, 0.33, 0.14, 1.0];
const WOOD_LIGHT: Rgba = [0.87, 0.62, 0.36, 1.0];
const WOOD_MID: Rgba = [0.77, 0.50, 0.24, 1.0];
const WOOD_EDGE: Rgba = [0.46, 0.27, 0.11, 1.0];
const WOOD_INSIDE_TOP: Rgba = [0.24, 0.13, 0.04, 1.0];
const WOOD_INSIDE_BOT: Rgba = [0.42, 0.24, 0.09, 1.0];
const WOOD_SEAM: Rgba = [0.41, 0.23, 0.09, 1.0];
const RIM_LIP: Rgba = [0.92, 0.72, 0.49, 1.0];
const RIM_TOP: Rgba = [0.85, 0.60, 0.35, 1.0];
const WATER_DARK: Rgba = [0.17, 0.36, 0.56, 1.0];
const WATER_LIGHT: Rgba = [0.40, 0.72, 0.91, 1.0];
const WATER_GLINT: Rgba = [0.74, 0.89, 0.98, 1.0];
const HOOP_LEFT: Rgba = [0.16, 0.19, 0.24, 1.0];
const HOOP_HI: Rgba = [0.48, 0.53, 0.59, 1.0];
const HOOP_MID: Rgba = [0.33, 0.38, 0.44, 1.0];
const HOOP_RIGHT: Rgba = [0.15, 0.17, 0.21, 1.0];
const SHADOW: Rgba = [0.02, 0.04, 0.07, 1.0];

const MARGIN: f32 = 0.04;
const RADIUS: f32 = 0.16;
const SCREEN_MARGIN: f32 = 0.10;
const SCREEN_RADIUS: f32 = 0.10;

pub fn render_png(size: u32) -> Vec<u8> {
    let rgba = render(size);
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&rgba).expect("png data");
    writer.finish().expect("png finish");
    out
}

fn render(size: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    let n = (SUPERSAMPLE * SUPERSAMPLE) as f32;
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let x = (px as f32 + (sx as f32 + 0.5) / SUPERSAMPLE as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SUPERSAMPLE as f32) / size as f32;
                    let c = shade(x, y);
                    for i in 0..3 {
                        acc[i] += c[i] * c[3];
                    }
                    acc[3] += c[3];
                }
            }
            let a = acc[3] / n;
            for value in &acc[..3] {
                let straight = if acc[3] > 0.0 { value / acc[3] } else { 0.0 };
                pixels.push(to_u8(straight));
            }
            pixels.push(to_u8(a));
        }
    }
    pixels
}

/// Colour at normalized coordinates (0..1, y down).
fn shade(x: f32, y: f32) -> Rgba {
    if !in_rounded_square(x, y, MARGIN, RADIUS) {
        return [0.0; 4];
    }
    let mut c = lerp(BG_TOP, BG_BOTTOM, y);
    if !in_rounded_square(x, y, MARGIN + 0.01, (RADIUS - 0.01).max(0.0)) {
        c = lerp(c, BEZEL_HI, 0.45);
    }
    if in_rounded_square(x, y, SCREEN_MARGIN, SCREEN_RADIUS) {
        c = lerp(SCREEN_TOP, SCREEN_BOTTOM, y);
    } else {
        return c;
    }

    // Window dots.
    for (cx, dot) in [(0.20, DOT_RED), (0.275, DOT_YELLOW), (0.35, DOT_GREEN)] {
        if dist(x, y, cx, 0.195) <= 0.022 {
            c = dot;
        }
    }

    // Prompt chevron `>`.
    if segment_dist((x, y), (0.195, 0.42), (0.335, 0.53)) <= 0.030
        || segment_dist((x, y), (0.335, 0.53), (0.195, 0.64)) <= 0.030
    {
        c = PROMPT;
    }

    // Wooden Finnish sauna kiulu (pytty) centered at x = 0.615.
    let cx = 0.615;
    let rim_y = 0.42;
    let rim_rx = 0.200;
    let rim_ry = 0.0517;
    let ratio = rim_ry / rim_rx;
    let bot_y = 0.805;
    let bot_rx = 0.152;
    let bot_ry = bot_rx * ratio;

    // Ground shadow beneath bucket.
    if in_ellipse(x, y, cx, bot_y + bot_ry + 0.004, 0.160, 0.028) {
        c = lerp(c, SHADOW, 0.78);
    }

    // Tall upright single-stave handle on the right side of the kiulu.
    let handle_bot = rim_y;
    let handle_top = 0.205;
    if (handle_top - 0.04..=handle_bot).contains(&y) {
        let t = ((handle_bot - y) / (handle_bot - handle_top)).clamp(0.0, 1.0);
        let h_cx = 0.770 + 0.023 * t;
        let h_hw = 0.045;
        let in_stem = y >= handle_top && (x - h_cx).abs() <= h_hw;
        let in_cap = in_ellipse(x, y, 0.793, handle_top, h_hw, 0.038);
        if in_stem || in_cap {
            let u = ((x - (h_cx - h_hw)) / (2.0 * h_hw)).clamp(0.0, 1.0);
            let wood_col = shade_wood(u);
            // Finger-grip hole near top of the handle.
            let hole_cx = 0.784;
            let hole_cy = 0.262;
            if in_ellipse(x, y, hole_cx, hole_cy, 0.018, 0.031) {
                c = lerp(SCREEN_TOP, SCREEN_BOTTOM, y);
            } else if in_ellipse(x, y, hole_cx, hole_cy, 0.024, 0.036) {
                c = lerp(wood_col, WOOD_SEAM, 0.7);
            } else {
                c = wood_col;
            }
        }
    }

    // Open rim and water surface inside the kiulu.
    if in_ellipse(x, y, cx, rim_y, rim_rx, rim_ry) {
        c = RIM_TOP;
        let inner_rx = rim_rx * 0.86;
        let inner_ry = rim_ry * 0.68;
        if in_ellipse(x, y, cx, rim_y + 0.002, inner_rx, inner_ry) {
            let ty = ((y - (rim_y - inner_ry)) / (2.0 * inner_ry)).clamp(0.0, 1.0);
            c = lerp(WOOD_INSIDE_TOP, WOOD_INSIDE_BOT, ty);
            if in_ellipse(x, y, cx, rim_y + 0.019, inner_rx * 0.96, inner_ry * 0.84) {
                let wu = ((x - (cx - inner_rx)) / (2.0 * inner_rx)).clamp(0.0, 1.0);
                let w = if wu < 0.45 {
                    lerp(WATER_DARK, WATER_LIGHT, wu / 0.45)
                } else {
                    lerp(WATER_LIGHT, WATER_DARK, (wu - 0.45) / 0.55)
                };
                c = w;
                let glint_y = rim_y + 0.011 - 0.005 * (1.0 - ((x - (cx - 0.02)) / 0.065).powi(2));
                if (x - (cx - 0.02)).abs() <= 0.06 && (y - glint_y).abs() <= 0.0048 {
                    c = lerp(c, WATER_GLINT, 0.75);
                }
            }
        }
    }

    // Bucket front body with matching elliptical curvature at top, hoops, and bottom.
    let front_rim_y = lower_arc_y(x, cx, rim_y, rim_rx, rim_ry);
    let bot_curve_y = lower_arc_y(x, cx, bot_y, bot_rx, bot_ry);
    let t_wall = ((y - rim_y) / (bot_y - rim_y)).clamp(0.0, 1.0);
    let half_w = rim_rx - (rim_rx - bot_rx) * t_wall;
    if y >= front_rim_y && y <= bot_curve_y && (x - cx).abs() <= half_w {
        let u = ((x - (cx - half_w)) / (2.0 * half_w)).clamp(0.0, 1.0);
        c = shade_wood(u);

        // Four subtle stave seam lines converging along the bucket taper.
        for seam_u in [0.20f32, 0.40, 0.60, 0.80] {
            let seam_x = cx + (seam_u * 2.0 - 1.0) * half_w;
            if (x - seam_x).abs() <= 0.0055 {
                c = lerp(c, WOOD_SEAM, 0.45);
            }
        }

        // Two slim graphite hoops wrapping with the same elliptical perspective ratio, no shadow.
        for (h_top, h_bot) in [(0.525f32, 0.551f32), (0.690f32, 0.716f32)] {
            let r_top = rim_rx - (rim_rx - bot_rx) * ((h_top - rim_y) / (bot_y - rim_y));
            let r_bot = rim_rx - (rim_rx - bot_rx) * ((h_bot - rim_y) / (bot_y - rim_y));
            let y_top = lower_arc_y(x, cx, h_top, r_top, r_top * ratio);
            let y_bot = lower_arc_y(x, cx, h_bot, r_bot, r_bot * ratio);
            if y >= y_top && y <= y_bot {
                c = shade_hoop(u);
            }
        }
    }

    // Front rim highlight lip.
    if (x - cx).abs() <= rim_rx && (y - front_rim_y).abs() <= 0.008 {
        c = RIM_LIP;
    }

    c
}

fn lower_arc_y(x: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    let dx = ((x - cx) / rx).clamp(-1.0, 1.0);
    cy + ry * (1.0 - dx * dx).sqrt()
}

fn shade_wood(u: f32) -> Rgba {
    if u < 0.30 {
        lerp(WOOD_DARK, WOOD_LIGHT, u / 0.30)
    } else if u < 0.62 {
        lerp(WOOD_LIGHT, WOOD_MID, (u - 0.30) / 0.32)
    } else {
        lerp(WOOD_MID, WOOD_EDGE, (u - 0.62) / 0.38)
    }
}

fn shade_hoop(u: f32) -> Rgba {
    if u < 0.36 {
        lerp(HOOP_LEFT, HOOP_HI, u / 0.36)
    } else if u < 0.70 {
        lerp(HOOP_HI, HOOP_MID, (u - 0.36) / 0.34)
    } else {
        lerp(HOOP_MID, HOOP_RIGHT, (u - 0.70) / 0.30)
    }
}

fn in_ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> bool {
    let dx = (x - cx) / rx;
    let dy = (y - cy) / ry;
    dx * dx + dy * dy <= 1.0
}

fn dist(x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    ((x0 - x1).powi(2) + (y0 - y1).powi(2)).sqrt()
}

fn segment_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * abx + (p.1 - a.1) * aby) / (abx * abx + aby * aby)).clamp(0.0, 1.0);
    dist(p.0, p.1, a.0 + abx * t, a.1 + aby * t)
}

fn in_rounded_square(x: f32, y: f32, margin: f32, radius: f32) -> bool {
    let (lo, hi) = (margin, 1.0 - margin);
    if x < lo || x > hi || y < lo || y > hi {
        return false;
    }
    let qx = (x - lo).min(hi - x);
    let qy = (y - lo).min(hi - y);
    if qx >= radius || qy >= radius {
        return true;
    }
    let (dx, dy) = (radius - qx, radius - qy);
    dx * dx + dy * dy <= radius * radius
}

fn lerp(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}
