//! macOS: the real presentation path into a `CAMetalLayer` (created without a window):
//! configure, colour space, display sync, backdrop, drawables fetched ahead and presented,
//! presentation traces, translucency and resize.

#![cfg(target_vendor = "apple")]

mod support;

use std::ptr::NonNull;
use std::time::Duration;

use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGColorSpace, kCGColorSpaceSRGB};
use objc2_quartz_core::CAMetalLayer;
use pytty_render::{MetalLayer, Renderer, SurfaceTarget};

#[test]
fn renders_and_presents_to_a_metal_layer() {
    let layer = CAMetalLayer::new();
    layer.setContentsScale(2.0);
    layer.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(320.0, 120.0)));
    // SAFETY: the layer outlives the renderer (dropped at the end of the test).
    let target =
        SurfaceTarget::MetalLayer(unsafe { MetalLayer::new(NonNull::from(&*layer).cast()) });
    let mut renderer = Renderer::new(target, (640, 240), 2.0, support::test_font()).unwrap();
    let mut frame = support::text_scene();
    // Traced presentation: a layer outside any window shows nothing, so its time is 0.
    let (sender, presented) = std::sync::mpsc::channel();
    renderer.trace_next_present(move |time| sender.send(time).unwrap());
    renderer.render(&frame).unwrap();
    assert_eq!(
        presented.recv_timeout(Duration::from_secs(1)),
        Ok(0.0),
        "the trace reports the presentation"
    );

    assert!(layer.isOpaque());
    assert_eq!(
        (layer.drawableSize().width, layer.drawableSize().height),
        (640.0, 240.0)
    );
    assert_eq!(layer.maximumDrawableCount(), 2, "frame latency 1");
    assert!(
        !layer.displaySyncEnabled(),
        "Immediate: no wait for a vblank before compositing"
    );
    let bg = frame.background;
    let backdrop = [bg.r, bg.g, bg.b].map(|c| c as f64 / 255.0);
    let color = layer.backgroundColor().expect("a backdrop");
    let n = CGColor::number_of_components(Some(&color));
    // SAFETY: CGColorGetComponents points at the colour's `n` components.
    let components = unsafe { std::slice::from_raw_parts(CGColor::components(Some(&color)), n) };
    assert!(
        n == 4
            && components[3] == 1.0
            && components
                .iter()
                .zip(backdrop)
                .all(|(a, b)| (a - b).abs() < 1e-6),
        "uncovered parts of the layer (live resize) show the terminal background, got {components:?}"
    );
    let name = |space: Option<&CGColorSpace>| CGColorSpace::name(space).map(|n| n.to_string());
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    assert_eq!(
        name(layer.colorspace().as_deref()),
        name(srgb.as_deref()),
        "colour-matched as sRGB"
    );

    frame.background_opacity = 0.5;
    renderer.render(&frame).unwrap();
    assert!(
        !layer.isOpaque(),
        "translucent frames make the layer non-opaque"
    );
    assert!(
        layer.backgroundColor().is_none(),
        "a backdrop would show through translucent pixels"
    );

    layer.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(400.0, 150.0)));
    renderer.resize(800, 300, 2.0).unwrap();
    renderer.render(&frame).unwrap();
    assert_eq!(
        (layer.drawableSize().width, layer.drawableSize().height),
        (800.0, 300.0)
    );
    assert_eq!(
        name(layer.colorspace().as_deref()),
        name(srgb.as_deref()),
        "still sRGB after reconfiguring"
    );
}
