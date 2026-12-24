//! Renderers share one GPU device. Different panes must be usable from different threads at
//! the same time: one thread drawing pane A while another resizes and draws pane B (live
//! resize on a UI thread while a render thread draws the other panes).

mod support;

use std::sync::Barrier;
use std::thread;

use pytty_render::{Renderer, SurfaceTarget};

const FRAMES: u32 = 60;

/// Draws pane A on one thread while another thread keeps resizing and drawing pane B.
fn render_while_resizing(
    mut a: Renderer,
    mut b: Renderer,
    resize_b: impl Fn(&mut Renderer, u32) + Sync,
) {
    let frame = support::text_scene();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            for _ in 0..FRAMES {
                a.render(&frame).unwrap();
            }
        });
        scope.spawn(|| {
            start.wait();
            for i in 0..FRAMES {
                resize_b(&mut b, i);
                b.render(&frame).unwrap();
            }
        });
    });
}

#[test]
fn offscreen_panes_on_two_threads() {
    let pane = || {
        Renderer::new(
            SurfaceTarget::Offscreen,
            (640, 240),
            2.0,
            support::test_font(),
        )
        .unwrap()
    };
    render_while_resizing(pane(), pane(), |b, i| {
        b.resize(600 + i * 3, 200 + i, 2.0).unwrap()
    });
}

#[cfg(target_vendor = "apple")]
#[test]
fn metal_layer_panes_on_two_threads() {
    use std::ptr::NonNull;

    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_quartz_core::CAMetalLayer;
    use pytty_render::MetalLayer;

    let layers = [CAMetalLayer::new(), CAMetalLayer::new()];
    let panes: Vec<Renderer> = layers
        .iter()
        .map(|layer| {
            layer.setContentsScale(2.0);
            layer.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(320.0, 120.0)));
            // SAFETY: the layers outlive the renderers.
            let target = SurfaceTarget::MetalLayer(unsafe {
                MetalLayer::new(NonNull::from(&**layer).cast())
            });
            Renderer::new(target, (640, 240), 2.0, support::test_font()).unwrap()
        })
        .collect();
    let [a, b]: [Renderer; 2] = panes.try_into().ok().unwrap();
    render_while_resizing(a, b, |b, i| b.resize(600 + i * 3, 200 + i, 2.0).unwrap());
}
