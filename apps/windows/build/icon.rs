//! Procedural app icon matching the Linux (`com.perkelelabs.PyTTY.svg`) and macOS
//! (`apps/macos/scripts/make-icon.swift`) Pyjama TTY icons: a midnight-indigo pyjama-striped
//! terminal body with a `>_` prompt and a wooden sauna bucket ("pytty" in Finnish) wearing a
//! red-and-cream striped nightcap. Rendered at build time so no binary assets live in the repo.

const SUPERSAMPLE: u32 = 4;

type Rgba = [f32; 4];

const BG_TOP: Rgba = [0.18, 0.24, 0.44, 1.0];
const BG_BOTTOM: Rgba = [0.10, 0.13, 0.25, 1.0];
const STRIPE: Rgba = [0.29, 0.38, 0.66, 1.0];
const SCREEN_TOP: Rgba = [0.08, 0.11, 0.19, 1.0];
const SCREEN_BOTTOM: Rgba = [0.05, 0.07, 0.13, 1.0];
const PROMPT: Rgba = [0.97, 0.95, 0.89, 1.0];
const CURSOR: Rgba = [0.55, 0.91, 0.60, 1.0];
const WOOD_DARK: Rgba = [0.55, 0.33, 0.14, 1.0];
const WOOD_LIGHT: Rgba = [0.85, 0.59, 0.33, 1.0];
const HOOP: Rgba = [0.33, 0.37, 0.43, 1.0];
const CAP_RED: Rgba = [0.85, 0.31, 0.26, 1.0];
const CAP_CREAM: Rgba = [0.97, 0.95, 0.89, 1.0];
const POM: Rgba = [0.99, 0.90, 0.54, 1.0];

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
    // Subtle vertical pyjama stripes on the outer bezel.
    let stripe_phase = ((x - 0.08) / 0.14).rem_euclid(1.0);
    if stripe_phase < 0.36 {
        c = lerp(c, STRIPE, 0.35);
    }
    if in_rounded_square(x, y, SCREEN_MARGIN, SCREEN_RADIUS) {
        c = lerp(SCREEN_TOP, SCREEN_BOTTOM, y);
    } else {
        return c;
    }

    // Window dots.
    for (cx, dot) in [(0.20, CAP_RED), (0.28, POM), (0.36, CURSOR)] {
        if dist(x, y, cx, 0.20) <= 0.023 {
            c = dot;
        }
    }

    // Prompt chevron `>` and mint underscore cursor `_`.
    if segment_dist((x, y), (0.19, 0.37), (0.31, 0.47)) <= 0.027
        || segment_dist((x, y), (0.31, 0.47), (0.19, 0.57)) <= 0.027
    {
        c = PROMPT;
    }
    if segment_dist((x, y), (0.35, 0.56), (0.43, 0.56)) <= 0.025 {
        c = CURSOR;
    }

    // Wooden pytty (tapered bucket).
    let by_top = 0.54;
    let by_bot = 0.84;
    if (by_top..=by_bot).contains(&y) {
        let t = (y - by_top) / (by_bot - by_top);
        let half_w = 0.165 - 0.03 * t;
        let cx = 0.67;
        if (x - cx).abs() <= half_w {
            let u = ((x - (cx - half_w)) / (2.0 * half_w)).clamp(0.0, 1.0);
            c = lerp(WOOD_DARK, WOOD_LIGHT, (u * 1.4).min(1.0));
            if (0.61..=0.65).contains(&y) || (0.73..=0.77).contains(&y) {
                c = HOOP;
            }
        }
    }

    // Red-and-cream striped pyjama nightcap dome.
    let cap_cx = 0.67;
    let cap_cy = 0.51;
    let dx = (x - cap_cx) / 0.185;
    let dy = (y - cap_cy) / 0.19;
    if y <= cap_cy && dx * dx + dy * dy <= 1.0 {
        let stripe = ((x * 5.0 - y * 3.0) * 1.3).rem_euclid(1.0);
        c = if stripe < 0.42 { CAP_CREAM } else { CAP_RED };
    }

    // Fluffy cream cuff.
    if segment_dist((x, y), (0.50, 0.51), (0.83, 0.51)) <= 0.035 {
        c = CAP_CREAM;
    }

    // Pom-pom.
    if dist(x, y, 0.85, 0.49) <= 0.047 {
        c = POM;
    }

    c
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
