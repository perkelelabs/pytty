//! macOS: pytty-render presenting into a real window's `CAMetalLayer`, to measure what
//! matters for keypress-to-photon latency and live resize:
//!
//! - typing: one changed row per frame at keystroke pace (a drawable is always free), so the
//!   time is the whole render path (build, acquire, encode, submit, present);
//! - streaming: back-to-back full redraws, paced by Fifo presentation (frame interval);
//! - resize: the window grows step by step while a second thread keeps capturing it. With a
//!   magenta layer background, a capture whose bottom-right corner is magenta caught the grown
//!   window still showing the previous, smaller drawable (a visible gap). Runs without
//!   redrawing (the detector's control), drawing right after the resize, drawing on the next
//!   display refresh like the app's render thread, and with `presentsWithTransaction` (the new
//!   size and its frame commit together). A last run uses the layer background the renderer
//!   sets (the terminal background) instead of magenta;
//! - panes: four panes rendered from one thread at 120 Hz with every row changing (`render`
//!   waits for each pane's drawable in turn; the frontends give each pane its own thread);
//! - present latency: Metal clears into the same layer (wgpu's drawable count, format and
//!   sync), timestamped by Metal's presented handler, from commit to the frame being on
//!   screen. wgpu presents through the same `presentDrawable`, so this is the display
//!   pipeline both share. Compared with display sync off (wgpu's `Immediate`) and with
//!   `presentsWithTransaction`.
//!
//! The window never activates or becomes key (accessory app, `orderFrontRegardless`).
//!
//! ```text
//! cargo run --release -p pytty-render --example window_bench [render|resize|panes|latency]
//! ```
//!
//! A section name runs only that section.

#[cfg(target_os = "macos")]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("window_bench needs macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSWindow,
        NSWindowOcclusionState, NSWindowStyleMask,
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    #[allow(
        deprecated,
        reason = "ScreenCaptureKit needs a permission; capturing our own window does not"
    )]
    use objc2_core_graphics::CGWindowListCreateImage;
    use objc2_core_graphics::{
        CGColor, CGDataProvider, CGImage, CGWindowImageOption, CGWindowListOption,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
    use objc2_metal::{
        MTLClearColor, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue, MTLDevice,
        MTLDrawable, MTLLoadAction, MTLRenderPassDescriptor, MTLStoreAction,
    };
    use objc2_quartz_core::{
        CACurrentMediaTime, CALayer, CAMetalDrawable, CAMetalLayer, CATransaction,
        kCAGravityTopLeft,
    };
    use pytty_frame::Frame;
    use pytty_render::{FontConfig, MetalLayer, Padding, Renderer, SurfaceTarget};

    use super::support;

    const BASE: (f64, f64) = (800.0, 500.0);

    struct Pane {
        window: Retained<NSWindow>,
        layer: Retained<CAMetalLayer>,
        renderer: Renderer,
        scale: f64,
    }

    impl Pane {
        fn pixels(&self) -> (u32, u32) {
            let size = self.window.contentView().unwrap().frame().size;
            (
                (size.width * self.scale) as u32,
                (size.height * self.scale) as u32,
            )
        }

        /// A full screen of coloured code sized to the current window.
        fn frame(&self) -> Frame {
            let (w, h) = self.pixels();
            let (cols, rows) = self.renderer.grid_size_for(w, h);
            support::busy_scene(cols, rows)
        }

        fn resize(&mut self, width: f64, height: f64) {
            self.window.setContentSize(CGSize::new(width, height));
            let (w, h) = self.pixels();
            self.renderer.resize(w, h, self.scale as f32).unwrap();
        }

        fn draw(&mut self) {
            self.renderer.render(&self.frame()).unwrap();
        }
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        // Accessory: no Dock icon, never takes focus from the user's app.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let rect = CGRect::new(CGPoint::new(120.0, 120.0), CGSize::new(BASE.0, BASE.1));
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let scale = window.backingScaleFactor();
        let layer = CAMetalLayer::new();
        layer.setContentsScale(scale);
        // Like the app: never stretch an outdated drawable.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });
        let view = window.contentView().unwrap();
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        app.finishLaunching();
        window.orderFrontRegardless();
        pump(0.5);
        let visible = window
            .occlusionState()
            .contains(NSWindowOcclusionState::Visible);
        println!("window visible (not occluded): {visible}");

        let size = view.frame().size;
        let px = ((size.width * scale) as u32, (size.height * scale) as u32);
        // SAFETY: the layer outlives the renderer (both in `Pane`, the renderer dropped first).
        let target =
            SurfaceTarget::MetalLayer(unsafe { MetalLayer::new(NonNull::from(&*layer).cast()) });
        let mut renderer = Renderer::new(target, px, scale as f32, FontConfig::default()).unwrap();
        renderer.set_padding(Padding::uniform(8.0));
        let mut pane = Pane {
            window,
            layer,
            renderer,
            scale,
        };
        println!(
            "window {}x{} pt at {scale}x, cell {:?}",
            size.width,
            size.height,
            pane.renderer.cell_size()
        );

        // Warm up: glyph atlas, pipelines, drawables.
        let mut frame = pane.frame();
        for _ in 0..10 {
            pane.renderer.render(&frame).unwrap();
        }
        let only = std::env::args().nth(1);
        let section = |name: &str| only.as_deref().is_none_or(|o| o == name);
        if section("render") {
            typing(&mut pane, &mut frame);
            streaming(&mut pane, &mut frame);
        }
        if section("resize") {
            for mode in [
                Resize::NoRedraw,
                Resize::Async,
                Resize::NextRefresh,
                Resize::Transaction,
            ] {
                resizing(&mut pane, mode, Backdrop::Magenta);
            }
            resizing(&mut pane, Resize::NextRefresh, Backdrop::Terminal);
        }
        drop(pane.renderer);
        if section("panes") {
            panes(&pane.window);
            pane.window
                .contentView()
                .unwrap()
                .setLayer(Some(&pane.layer));
        }
        if section("latency") {
            let keystrokes = Some(Duration::from_millis(40));
            for present in [Present::Vsync, Present::NoVsync, Present::Transaction] {
                present_latency(&pane.layer, present, keystrokes);
            }
            present_latency(&pane.layer, Present::Vsync, None);
            present_latency(&pane.layer, Present::NoVsync, None);
        }
        pane.window.close();
    }

    /// Dispatches AppKit events (occlusion, window server updates) and runs the run loop
    /// (Core Animation commits) for `seconds`.
    fn pump(seconds: f64) {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        let until = NSDate::dateWithTimeIntervalSinceNow(seconds);
        let mode = unsafe { NSDefaultRunLoopMode };
        while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&until),
            mode,
            true,
        ) {
            app.sendEvent(&event);
        }
    }

    fn stats(name: &str, mut samples: Vec<Duration>) {
        if samples.is_empty() {
            println!("{name}: no samples");
            return;
        }
        samples.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let mean = samples.iter().sum::<Duration>() / samples.len() as u32;
        let p = |q: f64| samples[((samples.len() - 1) as f64 * q) as usize];
        println!(
            "{name}: mean {:.3} ms, p50 {:.3}, p95 {:.3}, max {:.3} ({} frames)",
            ms(mean),
            ms(p(0.5)),
            ms(p(0.95)),
            ms(p(1.0)),
            samples.len()
        );
    }

    /// One edited row per frame, at keystroke pace (every 40 ms), so a drawable is free.
    fn typing(pane: &mut Pane, frame: &mut Frame) {
        let mut times = Vec::new();
        for i in 0..40 {
            std::thread::sleep(Duration::from_millis(40));
            frame.full_redraw = false;
            frame.rows.iter_mut().for_each(|r| r.dirty = false);
            let index = i % frame.rows.len();
            let row = &mut frame.rows[index];
            row.cells.rotate_left(1);
            row.dirty = true;
            let start = Instant::now();
            pane.renderer.render(frame).unwrap();
            times.push(start.elapsed());
        }
        stats("typing, render() incl. acquire+submit+present", times);
    }

    /// Back-to-back full redraws: Fifo paces render() to the display refresh.
    fn streaming(pane: &mut Pane, frame: &mut Frame) {
        let mut intervals = Vec::new();
        let mut last = Instant::now();
        for _ in 0..120 {
            frame.full_redraw = true;
            pane.renderer.render(frame).unwrap();
            let now = Instant::now();
            intervals.push(now - last);
            last = now;
        }
        intervals.remove(0);
        stats("streaming, frame interval", intervals);
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Resize {
        /// Grows without drawing: every step must show a gap, or the detector is blind.
        NoRedraw,
        /// Draws right after the resize commits.
        Async,
        /// Like the app's render thread: the resize commits, the frame follows on the next
        /// display refresh.
        NextRefresh,
        Transaction,
    }

    /// The layer's background colour during a resize run.
    #[derive(Clone, Copy, Debug)]
    enum Backdrop {
        /// Unmistakable in captures.
        Magenta,
        /// What the renderer sets: the frame's background.
        Terminal,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Corner {
        Painted,
        Gap,
        Other,
    }

    /// Grows the window step by step while another thread keeps capturing it, and counts the
    /// steps in which a capture shows the grown window with a gap at its corner.
    fn resizing(pane: &mut Pane, mode: Resize, backdrop: Backdrop) {
        pane.resize(BASE.0, BASE.1);
        pane.draw();
        pump(0.1);
        let bg = support::theme::BG;
        let (r, g, b) = match backdrop {
            Backdrop::Magenta => (1.0, 0.0, 1.0),
            Backdrop::Terminal => (
                bg.r as f64 / 255.0,
                bg.g as f64 / 255.0,
                bg.b as f64 / 255.0,
            ),
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        pane.layer
            .setBackgroundColor(Some(&CGColor::new_srgb(r, g, b, 1.0)));
        CATransaction::commit();
        set_layer(&pane.layer, true, mode == Resize::Transaction);
        let id = pane.window.windowNumber() as u32;
        let fps = pane
            .window
            .screen()
            .map_or(60, |s| s.maximumFramesPerSecond())
            .max(1);
        let refresh = Duration::from_secs_f64(1.0 / fps as f64);
        let stop = AtomicBool::new(false);
        let samples = Mutex::new(Vec::new());
        let steps = 20;
        let mut starts = Vec::new();
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(corner) = corner(id) {
                        samples.lock().unwrap().push((Instant::now(), corner));
                    }
                }
            });
            for i in 1..=steps {
                let (w, h) = (BASE.0 + i as f64 * 24.0, BASE.1 + i as f64 * 14.0);
                starts.push(Instant::now());
                match mode {
                    Resize::NoRedraw => pane.resize(w, h),
                    Resize::Async | Resize::NextRefresh => {
                        pane.resize(w, h);
                        CATransaction::flush();
                        if mode == Resize::NextRefresh {
                            std::thread::sleep(refresh);
                        }
                        pane.draw();
                    }
                    Resize::Transaction => {
                        // The new size and the frame drawn for it commit together.
                        CATransaction::begin();
                        pane.resize(w, h);
                        pane.draw();
                        CATransaction::commit();
                    }
                }
                pump(0.06);
            }
            starts.push(Instant::now());
            stop.store(true, Ordering::Relaxed);
        });
        set_layer(&pane.layer, true, false);

        let samples = samples.into_inner().unwrap();
        let per_step: Vec<Vec<Corner>> = starts
            .windows(2)
            .map(|span| {
                samples
                    .iter()
                    .filter(|(t, _)| *t > span[0] && *t <= span[1])
                    .map(|&(_, c)| c)
                    .collect()
            })
            .collect();
        let gaps = per_step
            .iter()
            .filter(|step| step.contains(&Corner::Gap))
            .count();
        let stale = per_step
            .iter()
            .filter(|step| step.last() != Some(&Corner::Painted))
            .count();
        let other = samples.iter().filter(|(_, c)| *c == Corner::Other).count();
        println!(
            "resize, {mode:?}, {backdrop:?} backdrop: gap caught in {gaps}/{steps} steps, not painted 60 ms later in {stale}/{steps} ({} captures, {other} unrecognised)",
            samples.len()
        );
    }

    /// Layer changes take effect when Core Animation commits them: flush, so the next present
    /// already sees them. Presenting while a `presentsWithTransaction` change is uncommitted
    /// drops frames, and transactions nested in an open implicit one never reach the screen.
    fn set_layer(layer: &CAMetalLayer, display_sync: bool, transaction: bool) {
        layer.setDisplaySyncEnabled(display_sync);
        layer.setPresentsWithTransaction(transaction);
        CATransaction::flush();
    }

    /// The window as the window server composites it: width, height, row stride, bytes per
    /// pixel and the pixels.
    fn capture(id: u32) -> Option<(usize, usize, usize, usize, Vec<u8>)> {
        let options =
            CGWindowImageOption::BoundsIgnoreFraming | CGWindowImageOption::BestResolution;
        let null = CGRect::new(CGPoint::new(f64::INFINITY, f64::INFINITY), CGSize::ZERO);
        #[allow(deprecated)]
        let image =
            CGWindowListCreateImage(null, CGWindowListOption::OptionIncludingWindow, id, options)?;
        let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
        let stride = CGImage::bytes_per_row(Some(&image));
        let bpp = CGImage::bits_per_pixel(Some(&image)) / 8;
        let data =
            CGImage::data_provider(Some(&image)).and_then(|p| CGDataProvider::data(Some(&p)))?;
        Some((w, h, stride, bpp, data.to_vec()))
    }

    /// What the bottom-right corner of the window shows: the terminal background, or the
    /// magenta layer background where the presented drawable does not reach.
    fn corner(id: u32) -> Option<Corner> {
        let (w, h, stride, bpp, bytes) = capture(id)?;
        // A few pixels in from the corner (rounded window corners are transparent).
        let (x, y) = (w.checked_sub(12)?, h.checked_sub(12)?);
        let px = bytes.get(y * stride + x * bpp..)?.get(..4)?;
        // Captures are BGRA or RGBA, possibly in the display's colour space.
        let bg = support::theme::BG;
        let close = |a: u8, b: u8| a.abs_diff(b) <= 12;
        let painted = (close(px[0], bg.b) && close(px[1], bg.g) && close(px[2], bg.r))
            || (close(px[0], bg.r) && close(px[1], bg.g) && close(px[2], bg.b));
        let magenta = px[0] > 180 && px[1] < 100 && px[2] > 180;
        Some(if painted {
            Corner::Painted
        } else if magenta {
            Corner::Gap
        } else {
            Corner::Other
        })
    }

    /// Four panes rendered from one thread at 120 Hz, every row changing every frame.
    fn panes(window: &NSWindow) {
        let scale = window.backingScaleFactor();
        let view = window.contentView().unwrap();
        let root = CALayer::new();
        view.setLayer(Some(&root));
        let size = view.frame().size;
        let (w, h) = (size.width / 2.0, size.height / 2.0);
        let mut panes = Vec::new();
        for i in 0..4 {
            let layer = CAMetalLayer::new();
            layer.setContentsScale(scale);
            layer.setFrame(CGRect::new(
                CGPoint::new((i % 2) as f64 * w, (i / 2) as f64 * h),
                CGSize::new(w, h),
            ));
            root.addSublayer(&layer);
            let px = ((w * scale) as u32, (h * scale) as u32);
            // SAFETY: the layers outlive their renderers (dropped together, renderer first).
            let target = SurfaceTarget::MetalLayer(unsafe {
                MetalLayer::new(NonNull::from(&*layer).cast())
            });
            let renderer = Renderer::new(target, px, scale as f32, FontConfig::default()).unwrap();
            let (cols, rows) = renderer.grid_size_for(px.0, px.1);
            panes.push((renderer, support::busy_scene(cols, rows), layer));
        }
        pump(0.2);
        let tick = Duration::from_secs_f64(1.0 / 120.0);
        let mut busy = Vec::new();
        let start = Instant::now();
        for t in 1..=240 {
            let begin = Instant::now();
            for (renderer, frame, _) in &mut panes {
                frame.rows.rotate_left(1);
                frame.full_redraw = true;
                renderer.render(frame).unwrap();
            }
            busy.push(begin.elapsed());
            if let Some(left) = (start + tick * t).checked_duration_since(Instant::now()) {
                std::thread::sleep(left);
            }
        }
        let elapsed = start.elapsed().as_secs_f64();
        stats("4 panes on one thread, time per 120 Hz tick", busy);
        println!("  {:.0} frames per pane per second", 240.0 / elapsed);
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Present {
        /// wgpu's `Fifo`: `displaySyncEnabled`, the drawable waits for a refresh.
        Vsync,
        /// wgpu's `Immediate`: display sync off.
        NoVsync,
        /// `presentsWithTransaction`: shown when the Core Animation transaction commits.
        Transaction,
    }

    /// Commit-to-screen time of the display pipeline: Metal clears into the layer wgpu used,
    /// timestamped by Metal's presented handler. `pace` idles between frames like typing;
    /// `None` presents back to back like streaming output.
    fn present_latency(layer: &CAMetalLayer, present: Present, pace: Option<Duration>) {
        set_layer(
            layer,
            present != Present::NoVsync,
            present == Present::Transaction,
        );
        let device = layer.device().expect("set by wgpu");
        let queue = device.newCommandQueue().unwrap();
        // (committed, presented) in host seconds; presented 0 means dropped (replaced).
        let times = Arc::new(Mutex::new(Vec::new()));
        let frames = if pace.is_some() { 40 } else { 120 };
        let mut acquire = Vec::new();
        for i in 0..frames {
            if let Some(pace) = pace {
                std::thread::sleep(pace);
            }
            let start = Instant::now();
            let drawable = layer.nextDrawable().expect("drawable");
            acquire.push(start.elapsed());
            let pass = MTLRenderPassDescriptor::renderPassDescriptor();
            let attachment = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            attachment.setTexture(Some(&*drawable.texture()));
            attachment.setLoadAction(MTLLoadAction::Clear);
            attachment.setStoreAction(MTLStoreAction::Store);
            let shade = if i % 2 == 0 { 0.1 } else { 0.15 };
            attachment.setClearColor(MTLClearColor {
                red: shade,
                green: shade,
                blue: shade,
                alpha: 1.0,
            });
            let buffer = queue.commandBuffer().unwrap();
            buffer
                .renderCommandEncoderWithDescriptor(&pass)
                .unwrap()
                .endEncoding();
            let drawable: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(&*drawable);
            let committed = CACurrentMediaTime();
            let results = times.clone();
            let handler =
                RcBlock::new(move |drawable: NonNull<ProtocolObject<dyn MTLDrawable>>| {
                    let presented = unsafe { drawable.as_ref() }.presentedTime();
                    results.lock().unwrap().push((committed, presented));
                });
            unsafe { drawable.addPresentedHandler(RcBlock::as_ptr(&handler)) };
            if present == Present::Transaction {
                CATransaction::begin();
                buffer.commit();
                buffer.waitUntilScheduled();
                drawable.present();
                CATransaction::commit();
            } else {
                buffer.presentDrawable(drawable);
                buffer.commit();
            }
        }
        set_layer(layer, true, false);
        let deadline = Instant::now() + Duration::from_secs(1);
        while times.lock().unwrap().len() < frames && Instant::now() < deadline {
            pump(0.01);
        }
        let mut times = times.lock().unwrap().clone();
        times.sort_by(|a, b| a.0.total_cmp(&b.0));
        let shown: Vec<f64> = times.iter().filter(|t| t.1 > 0.0).map(|t| t.1).collect();
        let latency = times
            .iter()
            .filter(|t| t.1 > 0.0)
            .map(|t| Duration::from_secs_f64(t.1 - t.0))
            .collect();
        let mode = if pace.is_some() {
            "keystroke pace"
        } else {
            "back to back"
        };
        let dropped = frames - shown.len();
        stats(
            &format!("present {present:?}, commit to on screen ({mode}, {dropped} not shown)"),
            latency,
        );
        stats(
            &format!("present {present:?}, nextDrawable ({mode})"),
            acquire,
        );
        if pace.is_none() {
            let intervals = shown
                .windows(2)
                .map(|w| Duration::from_secs_f64(w[1] - w[0]))
                .collect();
            stats("display interval between shown frames", intervals);
        }
    }
}
