//! Procedural app icon, the same design as the macOS (`apps/macos/scripts/make-icon.swift`) and
//! Linux icons: a dark rounded body with a prompt chevron and a five-petal flower ("pytty" is
//! Finnish for flower). Rendered at build time so no binary assets live in the repository.
//! Coordinates are taken from the macOS 1024-point design and mapped onto the fuller Windows
//! icon body.

use std::f32::consts::TAU;

const SUPERSAMPLE: u32 = 4;

type Rgba = [f32; 4];

const BG_TOP: Rgba = [0.16, 0.17, 0.22, 1.0];
const BG_BOTTOM: Rgba = [0.06, 0.06, 0.09, 1.0];
const PETAL: Rgba = [0.98, 0.62, 0.75, 1.0];
const CENTER: Rgba = [1.0, 0.85, 0.35, 1.0];
const PROMPT: Rgba = [0.92, 0.92, 0.92, 1.0];

/// Windows icon body: fills more of the canvas than the macOS grid does.
const MARGIN: f32 = 0.04;
const RADIUS: f32 = 0.2;
/// macOS design body: 824 of 1024 points, starting at 100.
const MAC_BODY_START: f32 = 100.0;
const MAC_BODY_SIZE: f32 = 824.0;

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
                    // Accumulate premultiplied so edges blend correctly.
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

/// Map a point of the macOS design (1024 canvas, y up) to our normalized space (y down).
fn mac(x: f32, y: f32) -> (f32, f32) {
    let k = (1.0 - 2.0 * MARGIN) / MAC_BODY_SIZE;
    (
        MARGIN + (x - MAC_BODY_START) * k,
        MARGIN + (1024.0 - y - MAC_BODY_START) * k,
    )
}

/// Map a macOS design length to normalized space.
fn mac_len(v: f32) -> f32 {
    v * (1.0 - 2.0 * MARGIN) / MAC_BODY_SIZE
}

/// Colour at normalized coordinates (0..1, y down).
fn shade(x: f32, y: f32) -> Rgba {
    if !in_rounded_square(x, y, MARGIN, RADIUS) {
        return [0.0; 4];
    }
    let mut c = lerp(BG_TOP, BG_BOTTOM, y);

    let (cx, cy) = mac(600.0, 420.0);
    for i in 0..5 {
        // y is flipped relative to the macOS drawing, so the angle is negated.
        let angle = -(i as f32 * TAU / 5.0 + TAU / 4.0);
        let (px, py) = (
            cx + angle.cos() * mac_len(95.0),
            cy + angle.sin() * mac_len(95.0),
        );
        if dist(x, y, px, py) <= mac_len(72.0) {
            c = PETAL;
        }
    }
    if dist(x, y, cx, cy) <= mac_len(58.0) {
        c = CENTER;
    }

    let (a, b, d) = (mac(230.0, 760.0), mac(360.0, 660.0), mac(230.0, 560.0));
    let half_width = mac_len(28.0);
    if segment_dist((x, y), a, b) <= half_width || segment_dist((x, y), b, d) <= half_width {
        c = PROMPT;
    }
    c
}

fn dist(x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    ((x0 - x1).powi(2) + (y0 - y1).powi(2)).sqrt()
}

/// Distance from `p` to the segment `a`-`b` (round caps and joins for free).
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
