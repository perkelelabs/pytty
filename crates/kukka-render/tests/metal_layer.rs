//! macOS: the real surface path into a `CAMetalLayer` (created without a window): configure,
//! colour space, acquire and present, translucency and resize.

#![cfg(target_os = "macos")]

mod support;

use std::ptr::NonNull;

use kukka_render::{MetalLayer, Renderer, SurfaceTarget};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
use objc2_quartz_core::CAMetalLayer;

#[test]
fn renders_and_presents_to_a_metal_layer() {
    let layer = CAMetalLayer::new();
    layer.setContentsScale(2.0);
    layer.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(320.0, 120.0)));
    // SAFETY: the layer outlives the renderer (dropped at the end of the test).
    let target = SurfaceTarget::MetalLayer(unsafe { MetalLayer::new(NonNull::from(&*layer).cast()) });
    let mut renderer = Renderer::new(target, (640, 240), 2.0, support::test_font()).unwrap();
    let mut frame = support::text_scene();
    renderer.render(&frame).unwrap();

    assert!(layer.isOpaque());
    assert_eq!((layer.drawableSize().width, layer.drawableSize().height), (640.0, 240.0));
    assert_eq!(layer.maximumDrawableCount(), 2, "frame latency 1");
    let name = |space: Option<&CGColorSpace>| CGColorSpace::name(space).map(|n| n.to_string());
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    assert_eq!(name(layer.colorspace().as_deref()), name(srgb.as_deref()), "colour-matched as sRGB");

    frame.background_opacity = 0.5;
    renderer.render(&frame).unwrap();
    assert!(!layer.isOpaque(), "translucent frames make the layer non-opaque");

    layer.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(400.0, 150.0)));
    renderer.resize(800, 300, 2.0).unwrap();
    renderer.render(&frame).unwrap();
    assert_eq!((layer.drawableSize().width, layer.drawableSize().height), (800.0, 300.0));
    assert_eq!(name(layer.colorspace().as_deref()), name(srgb.as_deref()), "still sRGB after reconfiguring");
}
