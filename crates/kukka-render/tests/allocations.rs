//! Frames that only change content allocate no GPU memory: uploads go through persistent
//! staging buffers, not wgpu's per-call staging, and the ring keeps the buffers its frames
//! need (a burst's larger ones until a small frame lets them go).

mod support;

use kukka_frame::Frame;
use kukka_render::{Renderer, SurfaceTarget};

/// The frames of `frames` that `step` prepares on a `width` x `height` px pane, after ten to
/// warm up (glyphs, the staging ring, frames in flight), that create GPU buffers or textures:
/// (frame, how many).
fn creating(
    (width, height): (u32, u32),
    frames: u32,
    step: impl Fn(&mut Frame, u32),
) -> Vec<(u32, u64)> {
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
    let mut creating = Vec::new();
    for i in 10..10 + frames {
        let before = renderer.gpu_allocations();
        step(&mut frame, i);
        renderer.render(&frame).unwrap();
        let created = renderer.gpu_allocations() - before;
        if created > 0 {
            creating.push((i, created));
        }
    }
    creating
}

#[test]
fn sustained_output_allocates_nothing() {
    // Scrolling output: every row moves every frame.
    let frames = creating((1600, 900), 100, |frame, _| {
        frame.rows.rotate_left(1);
        frame.full_redraw = true;
    });
    assert_eq!(
        frames,
        [],
        "scrolling frames that created GPU buffers or textures (frame, how many)"
    );
}

#[test]
fn new_content_in_every_row_allocates_nothing() {
    // Output faster than the frame rate: every row is new every frame, about 800 KB of
    // uploads at 200x60.
    let screens: Vec<_> = (1..=4u16)
        .map(|seed| support::busy_rows(200, 62, seed))
        .collect();
    let frames = creating((3200, 1920), 100, |frame, i| {
        let rows = &screens[i as usize % screens.len()];
        for (row, new) in frame.rows.iter_mut().zip(rows) {
            row.cells.clone_from(&new.cells);
        }
        frame.full_redraw = true;
    });
    assert_eq!(
        frames,
        [],
        "frames of new content that created GPU buffers or textures (frame, how many)"
    );
}
