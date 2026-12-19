//! Times what a frontend pays before its first frame: font discovery, the shared GPU device,
//! pipelines, the renderer and the first frame, then the same for a second pane. Run it as
//! a fresh process each time (startup costs are once per process):
//!
//! ```text
//! cargo run --release -p pytty-render --example startup -- [--warm-up] [--font FAMILY] [--size PT] [--scale F]
//! ```
//!
//! `--warm-up` starts `pytty_render::warm_up` first and waits for it, as if the app created
//! its window meanwhile: what remains is the critical path once the window exists. On macOS
//! the renderers draw into windowless `CAMetalLayer`s (the app's path, Metal device
//! included); elsewhere offscreen.

#[path = "../tests/support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use pytty_frame::Frame;
use pytty_render::{FontConfig, Renderer, SurfaceTarget};

/// A shell's first screen: a prompt with the cursor after it in a 120x40 window.
fn prompt_frame() -> Frame {
    let mut b = support::FrameBuilder::new(120, 40);
    let col = b.put_fg(
        0,
        0,
        "Last login: Fri Nov  6 09:12:44 on ttys004",
        support::theme::FG,
    );
    let _ = col;
    let col = b.put_fg(
        1,
        0,
        "dev@perkelelabs ~/dev/pytty % ",
        support::theme::GREEN,
    );
    b.cursor(col, 1, pytty_frame::CursorShape::Block);
    b.finish()
}

#[cfg(target_os = "macos")]
struct Layer(objc2::rc::Retained<objc2_quartz_core::CAMetalLayer>);

#[cfg(target_os = "macos")]
impl Layer {
    fn new(size: (u32, u32), scale: f32) -> Self {
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        let layer = objc2_quartz_core::CAMetalLayer::new();
        layer.setContentsScale(scale as f64);
        let bounds = CGSize::new(size.0 as f64 / scale as f64, size.1 as f64 / scale as f64);
        layer.setBounds(CGRect::new(CGPoint::ZERO, bounds));
        Self(layer)
    }

    fn target(&self) -> SurfaceTarget {
        // SAFETY: the layer outlives the renderers (dropped at the end of `main`).
        SurfaceTarget::MetalLayer(unsafe {
            pytty_render::MetalLayer::new(std::ptr::NonNull::from(&*self.0).cast())
        })
    }
}

#[cfg(not(target_os = "macos"))]
struct Layer;

#[cfg(not(target_os = "macos"))]
impl Layer {
    fn new(_: (u32, u32), _: f32) -> Self {
        Self
    }

    fn target(&self) -> SurfaceTarget {
        SurfaceTarget::Offscreen
    }
}

fn ms(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1000.0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let mut font = FontConfig::default();
    let mut scale = 2.0;
    let mut warm = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--warm-up" => warm = true,
            "--font" => font.families = vec![value()?],
            "--size" => font.size = value()?.parse()?,
            "--scale" => scale = value()?.parse()?,
            "--test-font" => font = support::test_font(),
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    let frame = prompt_frame();
    if warm {
        let t = Instant::now();
        pytty_render::warm_up(&font, scale).wait();
        println!(
            "warm-up (concurrent with creating the window): {}",
            ms(t.elapsed())
        );
    }

    let t = Instant::now();
    let fonts = pytty_text::Fonts::new(&font, scale)?;
    let fonts_first = t.elapsed();
    let (cw, ch) = (fonts.metrics().cell_width, fonts.metrics().cell_height);
    drop(fonts);
    let t = Instant::now();
    drop(pytty_text::Fonts::new(&font, scale)?);
    let fonts_again = t.elapsed();

    let size = (
        u32::from(frame.cols) * cw,
        u32::from(frame.row_count()) * ch,
    );
    let layers = [Layer::new(size, scale), Layer::new(size, scale)];
    let mut times = Vec::new();
    let mut renderers = Vec::new();
    for layer in &layers {
        let t = Instant::now();
        let mut renderer = Renderer::new(layer.target(), size, scale, font.clone())?;
        let created = t.elapsed();
        let t = Instant::now();
        renderer.render(&frame)?;
        times.push((created, t.elapsed()));
        renderers.push(renderer);
    }
    let total = started.elapsed();
    println!(
        "fonts: first {} (system font scan + faces), again {}",
        ms(fonts_first),
        ms(fonts_again)
    );
    for (pane, (created, first)) in times.iter().enumerate() {
        println!(
            "pane {}: Renderer::new {}, first frame {}",
            pane + 1,
            ms(*created),
            ms(*first)
        );
    }
    println!("process to second pane's first frame: {}", ms(total));
    Ok(())
}
