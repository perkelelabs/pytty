//! Times live resizing: the window grows from FROM to TO device pixels in STEPS steps, and
//! every step resizes the renderer and draws a full screen of code for the new grid, as the
//! macOS frontend does synchronously inside each Core Animation transaction while the user
//! drags. A step slower than the display's refresh interval would show up as the window
//! edge lagging the pointer.
//!
//! ```text
//! cargo run --release -p pytty-render --example resize_bench -- [FROMxH] [TOxH] [--steps N] [--transaction] [--offscreen]
//! ```
//!
//! Defaults: 2560x1440 to 5120x2880 (5K) in 120 steps. On macOS it draws into a windowless
//! `CAMetalLayer` (each new size makes Core Animation allocate new drawables, as in a
//! window); `--transaction` presents as during live resize (`presentsWithTransaction`).
//! Without a window Core Animation hands out drawables at its own pace (about 60 per second),
//! so the wall time per step there is not the app's; the CPU time is. `--offscreen` (the
//! default elsewhere) renders into a texture instead: frames then go as fast as the GPU
//! draws them, so the wall time per step is about the GPU time of a frame at that size.

#[path = "../tests/support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use pytty_render::{FontConfig, Padding, Renderer, SurfaceTarget};

fn size(arg: &str) -> Result<(u32, u32), Box<dyn std::error::Error>> {
    let (w, h) = arg.split_once('x').ok_or("size as WIDTHxHEIGHT")?;
    Ok((w.parse()?, h.parse()?))
}

fn report(name: &str, mut samples: Vec<Duration>) {
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let at = |q: f64| ms(samples[((samples.len() - 1) as f64 * q).round() as usize]);
    let mean = ms(samples.iter().sum::<Duration>()) / samples.len() as f64;
    println!(
        "{name}: mean {mean:.2} ms, p50 {:.2}, p95 {:.2}, max {:.2} ms",
        at(0.5),
        at(0.95),
        at(1.0)
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (mut from, mut to, mut steps, mut transaction, mut offscreen) =
        ((2560, 1440), (5120, 2880), 120u32, false, false);
    let mut sizes = 0;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--steps" => steps = args.next().ok_or("--steps needs a value")?.parse()?,
            "--transaction" => transaction = true,
            "--offscreen" => offscreen = true,
            _ if sizes == 0 => (from, sizes) = (size(&arg)?, 1),
            _ if sizes == 1 => (to, sizes) = (size(&arg)?, 2),
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let scale = 2.0;
    let surface = Surface::new(from, scale, transaction);
    let target = if offscreen {
        SurfaceTarget::Offscreen
    } else {
        surface.target()
    };
    let mut renderer = Renderer::new(target, from, scale, FontConfig::default())?;
    renderer.set_padding(Padding::uniform(8.0));
    let frame_for = |renderer: &Renderer, (w, h): (u32, u32)| {
        let (cols, rows) = renderer.grid_size_for(w, h);
        support::busy_scene(cols, rows)
    };
    // Warm up: glyphs, pipelines.
    for _ in 0..5 {
        renderer.render(&frame_for(&renderer, from))?;
    }
    let (mut wall, mut cpu) = (Vec::new(), Vec::new());
    for i in 1..=steps {
        let t = |a: u32, b: u32| {
            a + ((b as f64 - a as f64) * f64::from(i) / f64::from(steps)).round() as u32
        };
        let px = (t(from.0, to.0), t(from.1, to.1));
        let frame = frame_for(&renderer, px);
        let (started, thread) = (Instant::now(), cpu_time::ThreadTime::now());
        surface.resize(px, scale);
        renderer.resize(px.0, px.1, scale)?;
        renderer.render(&frame)?;
        cpu.push(thread.elapsed());
        wall.push(started.elapsed());
    }
    let (cols, rows) = renderer.grid_size_for(to.0, to.1);
    println!(
        "{steps} steps from {}x{} to {}x{} px ({cols}x{rows} cells at the end){}{}:",
        from.0,
        from.1,
        to.0,
        to.1,
        if offscreen { ", offscreen" } else { "" },
        if transaction {
            ", presented with the transaction"
        } else {
            ""
        }
    );
    report("  resize + render, wall", wall);
    report("  resize + render, CPU", cpu);
    let memory = renderer.gpu_memory();
    println!(
        "  GPU memory at the end: pane {:.1} MB, shared atlas {:.1} MB",
        memory.pane as f64 / 1e6,
        memory.shared_atlas as f64 / 1e6
    );
    Ok(())
}

#[cfg(target_os = "macos")]
struct Surface(objc2::rc::Retained<objc2_quartz_core::CAMetalLayer>);

#[cfg(target_os = "macos")]
impl Surface {
    fn new(size: (u32, u32), scale: f32, transaction: bool) -> Self {
        let layer = objc2_quartz_core::CAMetalLayer::new();
        layer.setContentsScale(f64::from(scale));
        layer.setPresentsWithTransaction(transaction);
        let surface = Self(layer);
        surface.resize(size, scale);
        surface
    }

    fn resize(&self, (w, h): (u32, u32), scale: f32) {
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        let bounds = CGSize::new(
            f64::from(w) / f64::from(scale),
            f64::from(h) / f64::from(scale),
        );
        self.0.setBounds(CGRect::new(CGPoint::ZERO, bounds));
    }

    fn target(&self) -> SurfaceTarget {
        // SAFETY: the layer outlives the renderer (dropped after it at the end of `main`).
        SurfaceTarget::MetalLayer(unsafe {
            pytty_render::MetalLayer::new(std::ptr::NonNull::from(&*self.0).cast())
        })
    }
}

#[cfg(not(target_os = "macos"))]
struct Surface;

#[cfg(not(target_os = "macos"))]
impl Surface {
    fn new(_: (u32, u32), _: f32, _: bool) -> Self {
        Self
    }

    fn resize(&self, _: (u32, u32), _: f32) {}

    fn target(&self) -> SurfaceTarget {
        SurfaceTarget::Offscreen
    }
}
