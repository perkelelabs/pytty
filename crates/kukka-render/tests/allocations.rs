//! Frames that only change content allocate no GPU memory: uploads go through persistent
//! staging buffers, not wgpu's per-call staging.

mod support;

use kukka_render::{Renderer, SurfaceTarget};

#[test]
fn sustained_output_allocates_nothing() {
    let (width, height) = (1600, 900);
    let mut renderer = Renderer::new(SurfaceTarget::Offscreen, (width, height), 2.0, support::test_font()).unwrap();
    let (cols, rows) = renderer.grid_size_for(width, height);
    let mut frame = support::busy_scene(cols, rows);
    // Scrolling output: every row changes every frame.
    let scroll = |frame: &mut kukka_frame::Frame| {
        frame.rows.rotate_left(1);
        frame.full_redraw = true;
    };
    // Warm up: glyphs, the staging ring, frames in flight.
    for _ in 0..10 {
        scroll(&mut frame);
        renderer.render(&frame).unwrap();
    }
    let before = renderer.gpu_allocations();
    for _ in 0..100 {
        scroll(&mut frame);
        renderer.render(&frame).unwrap();
    }
    assert_eq!(renderer.gpu_allocations(), before, "steady-state frames created GPU buffers or textures");
}
