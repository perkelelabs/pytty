//! Renders a sample frame offscreen and writes it as a PNG for visual inspection.
//!
//! ```text
//! cargo run -p kukka-render --example frame_png -- [OUT.png] [--scene NAME] [--scale F]
//!     [--font FAMILY] [--size PT] [--test-font] [--bench N]
//! ```
//! Scenes: showcase (default), text, wide, presentation, preedit, box, decoration, cursor,
//! overlay, contrast, badge, flash, cursor_guide, background, transparent, image,
//! image_layers, image_kitty, icons, parity, busy (200x60 of code). `--bench N` then times N
//! full redraws, N one-row updates and N cursor-only frames (use `--release`).

#[path = "../tests/support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use kukka_frame::{CursorShape, Frame, ImageFit};
use kukka_render::{FontConfig, Padding, Renderer, SurfaceTarget};

/// Scene `name` for cells of `cell` px.
fn scene(name: &str, cell: (u32, u32)) -> Option<Frame> {
    Some(match name {
        "showcase" => support::showcase(),
        "text" => support::text_scene(),
        "wide" => support::wide_scene(),
        "presentation" => support::presentation_scene(),
        "preedit" => support::preedit_scene(),
        "box" => support::box_scene(),
        "decoration" => support::decoration_scene(),
        "cursor" => support::cursor_scene(CursorShape::Block),
        "overlay" => support::overlay_scene(),
        "contrast" => support::contrast_scene(),
        "badge" => support::badge_scene(),
        "flash" => support::flash_scene(),
        "cursor_guide" => support::cursor_guide_scene(),
        "background" => support::background_scene(1, ImageFit::Cover),
        "transparent" => support::transparent_scene(),
        "image" => support::image_scene(cell),
        "image_layers" => support::image_layers_scene(cell),
        "image_kitty" => support::image_kitty_scene(cell),
        "icons" => support::icons_scene(),
        "parity" => support::parity_scene(),
        "busy" => support::busy_scene(200, 60),
        _ => return None,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = PathBuf::from("kukka-frame.png");
    let mut scene_name = String::from("showcase");
    let mut scale = 2.0;
    let mut font = FontConfig::default();
    let mut bench = 0;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--scene" => scene_name = value()?,
            "--scale" => scale = value()?.parse()?,
            "--font" => font.families = vec![value()?],
            "--size" => font.size = value()?.parse()?,
            "--test-font" => font = support::test_font(),
            "--bench" => bench = value()?.parse()?,
            _ if !arg.starts_with("--") => out = PathBuf::from(arg),
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    let started = Instant::now();
    let mut renderer = Renderer::new(SurfaceTarget::Offscreen, (1, 1), scale, font)?;
    let created = started.elapsed();
    let padding = 8.0;
    renderer.set_padding(Padding::uniform(padding));
    let (cw, ch) = renderer.cell_size();
    let frame = scene(&scene_name, (cw, ch)).ok_or_else(|| format!("unknown scene {scene_name}"))?;
    let pad = (padding * scale).round() as u32 * 2;
    let size = (frame.cols as u32 * cw + pad, frame.row_count() as u32 * ch + pad);
    renderer.resize(size.0, size.1, scale)?;
    let started = Instant::now();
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
    if bench > 0 {
        run_bench(&mut renderer, frame, bench)?;
    }
    Ok(())
}

/// Average CPU time of `render` (building and submitting; waits for a GPU that fell
/// behind do not count).
fn run_bench(renderer: &mut Renderer, mut frame: Frame, n: u32) -> Result<(), Box<dyn std::error::Error>> {
    let mut time = |frame: &mut Frame, step: &dyn Fn(&mut Frame, u32)| -> Result<Duration, Box<dyn std::error::Error>> {
        let mut total = Duration::ZERO;
        for i in 0..n {
            step(frame, i);
            let started = cpu_time::ThreadTime::now();
            renderer.render(frame)?;
            total += started.elapsed();
        }
        Ok(total / n)
    };
    let full = time(&mut frame, &|f, _| {
        f.full_redraw = true;
        f.rows.iter_mut().for_each(|r| r.dirty = true);
    })?;
    let one_row = time(&mut frame, &|f, i| {
        f.full_redraw = false;
        f.rows.iter_mut().for_each(|r| r.dirty = false);
        let index = (i as usize * 7) % f.rows.len();
        let row = &mut f.rows[index];
        row.dirty = true;
        row.cells.rotate_left(1);
    })?;
    let cursor = time(&mut frame, &|f, i| {
        f.rows.iter_mut().for_each(|r| r.dirty = false);
        if let Some(cursor) = &mut f.cursor {
            cursor.col = (i % 2) as u16;
        }
    })?;
    println!("render: full redraw {full:.2?}, one dirty row {one_row:.2?}, cursor move {cursor:.2?}");
    renderer.read_pixels()?;
    Ok(())
}
