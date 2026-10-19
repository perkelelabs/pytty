//! Renders a sample frame offscreen and writes it as a PNG for visual inspection.
//!
//! ```text
//! cargo run -p kukka-render --example frame_png -- [OUT.png] [--scene NAME] [--scale F]
//!     [--font FAMILY] [--size PT] [--test-font]
//! ```
//! Scenes: showcase (default), text, wide, box, decoration, cursor, overlay, transparent,
//! image.

#[path = "../tests/support/mod.rs"]
mod support;

use std::path::PathBuf;

use kukka_frame::{CursorShape, Frame};
use kukka_render::{FontConfig, Padding, Renderer, SurfaceTarget};

fn scene(name: &str) -> Option<Frame> {
    Some(match name {
        "showcase" => support::showcase(),
        "text" => support::text_scene(),
        "wide" => support::wide_scene(),
        "box" => support::box_scene(),
        "decoration" => support::decoration_scene(),
        "cursor" => support::cursor_scene(CursorShape::Block),
        "overlay" => support::overlay_scene(),
        "transparent" => support::transparent_scene(),
        "image" => support::image_scene(),
        _ => return None,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("kukka-frame.png");
    let mut scene_name = String::from("showcase");
    let mut scale = 2.0;
    let mut font = FontConfig::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--scene" => scene_name = value()?,
            "--scale" => scale = value()?.parse()?,
            "--font" => font.families = vec![value()?],
            "--size" => font.size = value()?.parse()?,
            "--test-font" => font = support::test_font(),
            _ if !arg.starts_with("--") => out = PathBuf::from(arg),
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    let frame = scene(&scene_name).ok_or_else(|| format!("unknown scene {scene_name}"))?;

    let started = std::time::Instant::now();
    let mut renderer = Renderer::new(SurfaceTarget::Offscreen, (1, 1), scale, font)?;
    let created = started.elapsed();
    let padding = 8.0;
    renderer.set_padding(Padding::uniform(padding));
    let (cw, ch) = renderer.cell_size();
    let pad = (padding * scale).round() as u32 * 2;
    let size = (frame.cols as u32 * cw + pad, frame.row_count() as u32 * ch + pad);
    renderer.resize(size.0, size.1, scale)?;
    let started = std::time::Instant::now();
    renderer.render(&frame)?;
    let image = renderer.read_pixels()?;
    let rendered = started.elapsed();
    support::write_png(&out, &image);
    println!("{:?}", renderer.metrics());
    println!(
        "{} ({}x{}, cell {cw}x{ch}): renderer {created:.1?}, first frame {rendered:.1?}",
        out.display(),
        image.width,
        image.height
    );
    Ok(())
}
