//! Renders a sample frame offscreen and writes it as a PNG for visual inspection.
//!
//! ```text
//! cargo run -p pytty-render --example frame_png -- [OUT.png] [--scene NAME] [--scale F]
//!     [--font FAMILY] [--size PT] [--test-font] [--timestamps] [--bench N]
//! ```
//! Scenes: showcase (default), text, wide, presentation, preedit, box, decoration, cursor,
//! overlay, contrast, badge, flash, cursor_guide, background, transparent, image,
//! image_layers, image_kitty, icons, parity, busy (200x60 of code). `--timestamps` gives
//! the scene's rows times, a new one every fourth row. `--bench N` then times N frames each
//! of new content in every row, scrolling by a line, one changed row and cursor moves, and
//! prints mean, median and 99th percentile CPU time and the heap allocations per frame,
//! wgpu's included (use `--release`).

#[path = "../tests/support/mod.rs"]
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use pytty_frame::{CursorShape, Frame, ImageFit};
use pytty_render::{FontConfig, Padding, Renderer, SurfaceTarget};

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
    let mut out = PathBuf::from("pytty-frame.png");
    let mut scene_name = String::from("showcase");
    let mut scale = 2.0;
    let mut font = FontConfig::default();
    let mut bench = 0;
    let mut timestamps = false;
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
            "--timestamps" => timestamps = true,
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
    let mut frame =
        scene(&scene_name, (cw, ch)).ok_or_else(|| format!("unknown scene {scene_name}"))?;
    if timestamps {
        frame.timestamps = Some(support::burst_timestamps(frame.row_count()));
    }
    let pad = (padding * scale).round() as u32 * 2;
    let size = (
        support::pane_cols(&frame) as u32 * cw + pad,
        frame.row_count() as u32 * ch + pad,
    );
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

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

/// Counts heap allocations per thread, for the allocations per frame `--bench` reports
/// (wgpu's included).
struct Counting;

// SAFETY: forwards to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// CPU time of `render` (building and submitting; waits for a GPU that fell behind do not
/// count): mean, median and 99th percentile, and the heap allocations per frame.
fn run_bench(
    renderer: &mut Renderer,
    mut frame: Frame,
    n: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let time = |renderer: &mut Renderer,
                frame: &mut Frame,
                step: &dyn Fn(&mut Frame, u32)|
     -> Result<String, Box<dyn std::error::Error>> {
        let mut times = Vec::with_capacity(n as usize);
        let mut allocations = 0;
        for i in 0..n {
            step(frame, i);
            let (started, before) = (cpu_time::ThreadTime::now(), ALLOCATIONS.with(Cell::get));
            renderer.render(frame)?;
            allocations += ALLOCATIONS.with(Cell::get) - before;
            times.push(started.elapsed());
        }
        let mean = times.iter().sum::<Duration>() / n;
        times.sort();
        let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
        let per_frame = allocations as f64 / f64::from(n);
        Ok(format!(
            "mean {mean:.2?}, p50 {:.2?}, p99 {:.2?}, {per_frame:.0} allocations",
            at(0.5),
            at(0.99)
        ))
    };
    let mut rows = frame.rows.clone();
    // Every row has new content: rows of ten other screens of code, in turn.
    let fresh: Vec<_> = (1..=10u16)
        .flat_map(|seed| support::busy_rows(frame.cols, frame.row_count(), seed))
        .collect();
    let full = time(renderer, &mut frame, &|f, i| {
        f.full_redraw = true;
        let screen = (i as usize % 10) * f.rows.len();
        for (r, row) in f.rows.iter_mut().enumerate() {
            row.cells.clone_from(&fresh[screen + r].cells);
            row.dirty = true;
        }
    })?;
    let memory = renderer.gpu_memory();
    let burst = format!(
        "pane {:.1} MB, shared atlas {:.1} MB",
        memory.pane as f64 / 1e6,
        memory.shared_atlas as f64 / 1e6
    );
    frame.rows.clone_from(&rows);
    // Output scrolling up by a line: every row moves, one is new. The core reports a scroll
    // as a full redraw.
    let scroll = time(renderer, &mut frame, &|f, i| {
        f.full_redraw = true;
        f.rows.rotate_left(1);
        let last = f.rows.len() - 1;
        f.rows[last]
            .cells
            .clone_from(&fresh[(i as usize * 13) % fresh.len()].cells);
        f.rows.iter_mut().for_each(|r| r.dirty = true);
    })?;
    rows.clone_from(&frame.rows);
    let one_row = time(renderer, &mut frame, &|f, i| {
        f.full_redraw = false;
        f.rows.iter_mut().for_each(|r| r.dirty = false);
        let index = (i as usize * 7) % f.rows.len();
        let row = &mut f.rows[index];
        row.dirty = true;
        row.cells.rotate_left(1);
    })?;
    let cursor = time(renderer, &mut frame, &|f, i| {
        f.rows.iter_mut().for_each(|r| r.dirty = false);
        if let Some(cursor) = &mut f.cursor {
            cursor.col = (i % 2) as u16;
        }
    })?;
    println!("render CPU time per frame ({n} frames each):");
    println!(
        "  full redraw    {full}\n  scroll         {scroll}\n  one dirty row  {one_row}\n  cursor move    {cursor}"
    );
    let memory = renderer.gpu_memory();
    println!(
        "GPU memory after the full redraws: {burst}; after the small frames: pane {:.1} MB, shared atlas {:.1} MB",
        memory.pane as f64 / 1e6,
        memory.shared_atlas as f64 / 1e6
    );
    renderer.read_pixels()?;
    Ok(())
}
