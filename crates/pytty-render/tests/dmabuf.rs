//! Linux: frames exported as dmabufs must hold exactly the pixels an offscreen render of the
//! same frame produces, and a pane keeps only the buffers it needs. Skips (passes) when the
//! Vulkan driver cannot export dmabufs, e.g. without /dev/udmabuf in the container.

#![cfg(target_os = "linux")]

mod support;

use std::os::fd::BorrowedFd;

use pytty_frame::Frame;
use pytty_render::{Padding, Renderer, SurfaceTarget};

const SCALE: f32 = 2.0;

/// A renderer for `target` sized to `frame`, which it has rendered once; `None` when the
/// target is not available here.
fn renderer(target: SurfaceTarget, frame: &Frame) -> Option<Renderer> {
    let mut renderer = match Renderer::new(target, (1, 1), SCALE, support::test_font()) {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping: {err}");
            return None;
        }
    };
    renderer.set_padding(Padding::uniform(4.0));
    let (cw, ch) = renderer.cell_size();
    renderer
        .resize(
            frame.cols as u32 * cw + 16,
            frame.row_count() as u32 * ch + 16,
            SCALE,
        )
        .unwrap();
    renderer.render(frame).unwrap();
    Some(renderer)
}

#[test]
fn dmabuf_matches_offscreen() {
    let frame = support::text_scene();
    let Some(mut exported) = renderer(SurfaceTarget::Dmabuf, &frame) else {
        return;
    };
    let expected = renderer(SurfaceTarget::Offscreen, &frame)
        .unwrap()
        .read_pixels()
        .unwrap();

    let dmabuf = exported.dmabuf().expect("a finished frame");
    eprintln!(
        "exported: modifier {:#x}, offset {}, stride {}, {}x{}",
        dmabuf.modifier, dmabuf.offset, dmabuf.stride, dmabuf.width, dmabuf.height
    );
    // The rows below are read in the LINEAR layout.
    assert_eq!(dmabuf.modifier, pytty_render::DMABUF_MODIFIER);
    assert_eq!(
        (dmabuf.width, dmabuf.height),
        (expected.width, expected.height)
    );
    assert_eq!(dmabuf.fourcc, u32::from_le_bytes(*b"AB24"));
    // SAFETY: the renderer keeps the fd open while the frame is held.
    let fd = unsafe { BorrowedFd::borrow_raw(dmabuf.fd) }
        .try_clone_to_owned()
        .unwrap();
    let len = dmabuf.offset as usize + dmabuf.stride as usize * dmabuf.height as usize;
    let map = unsafe {
        memmap2::MmapOptions::new()
            .len(len)
            .map(&std::fs::File::from(fd))
    }
    .unwrap();
    let mut rgba = Vec::with_capacity(expected.rgba.len());
    for y in 0..dmabuf.height as usize {
        let row = dmabuf.offset as usize + y * dmabuf.stride as usize;
        rgba.extend_from_slice(&map[row..row + dmabuf.width as usize * 4]);
    }
    pytty_text::unpremultiply(&mut rgba);
    assert!(
        rgba == expected.rgba,
        "dmabuf pixels differ from the offscreen render"
    );
    exported.release_dmabuf(dmabuf.id);
}

#[test]
fn trim_lets_go_of_the_dmabufs_a_burst_grew() {
    let frame = support::text_scene();
    let Some(mut renderer) = renderer(SurfaceTarget::Dmabuf, &frame) else {
        return;
    };
    // GTK holds every frame of a burst: the pool grows to four buffers.
    let mut held = vec![renderer.dmabuf().expect("a finished frame")];
    for _ in 0..3 {
        renderer.render(&frame).unwrap();
        held.push(renderer.dmabuf().expect("a finished frame"));
    }
    let shown = held.pop().unwrap();
    let frame_bytes = u64::from(shown.width) * u64::from(shown.height) * 4;
    for old in held {
        renderer.release_dmabuf(old.id);
    }
    let burst = renderer.gpu_memory().pane;

    renderer.trim();
    let trimmed = renderer.gpu_memory().pane;
    assert!(
        burst - trimmed >= 2 * frame_bytes,
        "trim let go of {} bytes, two frames are {}",
        burst - trimmed,
        2 * frame_bytes
    );

    // The next frame renders into the spare: only upload memory comes back.
    renderer.render(&frame).unwrap();
    assert!(renderer.gpu_memory().pane < trimmed + frame_bytes);
}

#[test]
fn drop_spare_keeps_only_the_dmabuf_gtk_shows() {
    let frame = support::text_scene();
    let Some(mut renderer) = renderer(SurfaceTarget::Dmabuf, &frame) else {
        return;
    };
    let first = renderer.dmabuf().expect("a finished frame");
    renderer.render(&frame).unwrap();
    let shown = renderer.dmabuf().expect("a finished frame");
    renderer.release_dmabuf(first.id);
    let frame_bytes = u64::from(shown.width) * u64::from(shown.height) * 4;
    renderer.trim();
    let trimmed = renderer.gpu_memory().pane;

    renderer.drop_spare();
    assert_eq!(trimmed - renderer.gpu_memory().pane, frame_bytes);

    // The next frame creates a buffer: GTK still shows the old one.
    renderer.render(&frame).unwrap();
    assert_ne!(renderer.dmabuf().expect("a finished frame").id, shown.id);
}
