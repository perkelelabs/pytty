//! Frames that only change content allocate no GPU memory: uploads go through persistent
//! staging buffers, not wgpu's per-call staging, and the ring keeps the buffers its frames
//! need (a burst's larger ones until a small frame lets them go).

mod support;

use kukka_frame::Frame;
use kukka_render::{Renderer, SurfaceTarget};

/// GPU buffers and textures `frames` frames that `step` prepares create on a `width` x
/// `height` px pane, after ten to warm up (glyphs, the staging ring, frames in flight).
fn created((width, height): (u32, u32), frames: u32, step: impl Fn(&mut Frame, u32)) -> u64 {
    let mut renderer = Renderer::new(
        SurfaceTarget::Offscreen,
        (width, height),
        2.0,
        support::test_font(),
    )
    .unwrap();
    let (cols, rows) = renderer.grid_size_for(width, height);
    let mut frame = support::busy_scene(cols, rows);
    for i in 0..10 {
        step(&mut frame, i);
        renderer.render(&frame).unwrap();
    }
    let before = renderer.gpu_allocations();
    for i in 10..10 + frames {
        step(&mut frame, i);
        renderer.render(&frame).unwrap();
    }
    renderer.gpu_allocations() - before
}

#[test]
fn sustained_output_allocates_nothing() {
    // Scrolling output: every row moves every frame.
    let n = created((1600, 900), 100, |frame, _| {
        frame.rows.rotate_left(1);
        frame.full_redraw = true;
    });
    assert_eq!(n, 0, "scrolling frames created GPU buffers or textures");
}

#[test]
fn new_content_in_every_row_allocates_nothing() {
    // Output faster than the frame rate: every row is new every frame, about 800 KB of
    // uploads at 200x60.
    let screens: Vec<_> = (1..=4u16)
        .map(|seed| support::busy_rows(200, 62, seed))
        .collect();
    let n = created((3200, 1920), 100, |frame, i| {
        let rows = &screens[i as usize % screens.len()];
        for (row, new) in frame.rows.iter_mut().zip(rows) {
            row.cells.clone_from(&new.cells);
        }
        frame.full_redraw = true;
    });
    assert_eq!(
        n, 0,
        "frames of new content created GPU buffers or textures"
    );
}
