//! Linux: frames exported as dmabufs must hold exactly the pixels an offscreen render of the
//! same frame produces. Skips (passes) when the Vulkan driver cannot export dmabufs, e.g.
//! without /dev/udmabuf in the container.

#![cfg(target_os = "linux")]

mod support;

use std::os::fd::BorrowedFd;

use kukka_render::{Padding, Renderer, SurfaceTarget};

#[test]
fn dmabuf_matches_offscreen() {
    let frame = support::text_scene();
    let scale = 2.0;
    let make = |target| -> Option<Renderer> {
        let mut renderer = match Renderer::new(target, (1, 1), scale, support::test_font()) {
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
                scale,
            )
            .unwrap();
        renderer.render(&frame).unwrap();
        Some(renderer)
    };
    let Some(mut exported) = make(SurfaceTarget::Dmabuf) else {
        return;
    };
    let expected = make(SurfaceTarget::Offscreen)
        .unwrap()
        .read_pixels()
        .unwrap();

    let dmabuf = exported.dmabuf().expect("a finished frame");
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
    kukka_text::unpremultiply(&mut rgba);
    assert!(
        rgba == expected.rgba,
        "dmabuf pixels differ from the offscreen render"
    );
    exported.release_dmabuf(dmabuf.id);
}
