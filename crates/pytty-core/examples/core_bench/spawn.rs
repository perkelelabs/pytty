//! Session start: how long `Session::spawn` blocks its caller (the UI thread), and how long
//! until the first output of a program that prints at once is parsed (the child's exec
//! included). Also the parts: building the session config as the workspace does, the
//! terminal and its render state, the PTY and child alone, and a thread.

use std::time::{Duration, Instant};

use pytty_core::{GridSize, Theme};
use pytty_vt::{RenderView, Vt};

use crate::util::{self, quantile};

pub fn run(runs: usize, size: GridSize) {
    let program: &[&str] = &["/bin/echo", "ready"];
    let mut times: [Vec<f64>; 7] = Default::default();
    // One unmeasured start: process-wide setup (scripts, helper, statics).
    let (session, signal) = util::spawn(util::session_config(program, size));
    util::wait_exit(&session, &signal, Duration::from_secs(5));
    drop(session);
    let ms = |start: Instant| start.elapsed().as_secs_f64() * 1e3;
    for _ in 0..runs {
        let start = Instant::now();
        let mut config = util::session_config(&[], size);
        times[0].push(ms(start));
        config.command = program.iter().map(|s| (*s).to_owned()).collect();
        let start = Instant::now();
        let (session, signal) = util::spawn(config);
        times[1].push(ms(start));
        let deadline = start + Duration::from_secs(5);
        loop {
            let seen = signal.count();
            if session.text(false).is_ok_and(|text| text.contains("ready")) {
                times[2].push(ms(start));
                break;
            }
            let mut frame = pytty_core::Frame::default();
            let _ = session.fill_frame(&mut frame);
            if !signal.wait_past(seen, deadline) {
                break;
            }
        }
        util::wait_exit(&session, &signal, Duration::from_secs(5));

        let start = Instant::now();
        let vt = terminal(size);
        times[3].push(ms(start));
        let start = Instant::now();
        let view = RenderView::new().expect("view");
        times[4].push(ms(start));
        drop((vt, view));
        let start = Instant::now();
        let pty = pytty_pty::spawn(
            &pytty_pty::Command::new(program[0]).args(&program[1..]),
            pytty_pty::PtySize::new(size.cols, size.rows),
        )
        .expect("pty");
        times[5].push(ms(start));
        let _ = pty.child.wait();
        let start = Instant::now();
        let thread = std::thread::Builder::new()
            .name("bench".into())
            .spawn(|| {})
            .expect("thread");
        times[6].push(ms(start));
        let _ = thread.join();
    }
    for values in &mut times {
        values.sort_by(f64::total_cmp);
    }
    let show = |name: &str, v: &[f64]| {
        println!(
            "  {name:<36} p50 {:.3} ms  p90 {:.3} ms  max {:.3} ms",
            quantile(v, 0.5),
            quantile(v, 0.9),
            v[v.len() - 1]
        );
    };
    println!("session start ({runs} runs):");
    show("session config + shell integration", &times[0]);
    show("Session::spawn (caller blocked)", &times[1]);
    show("spawn to first output parsed", &times[2]);
    println!("  parts:");
    show("  terminal, configured", &times[3]);
    show("  render state", &times[4]);
    show("  PTY and child (pytty_pty::spawn)", &times[5]);
    show("  one thread", &times[6]);
}

/// A terminal set up as a session's is.
fn terminal(size: GridSize) -> Vt {
    let theme = Theme::default();
    let mut vt = Vt::new(size.cols, size.rows).expect("vt");
    vt.resize(size).expect("resize");
    vt.set_colors(&theme.term_colors()).expect("colors");
    vt.set_color_scheme(theme.color_scheme());
    vt.set_scrollback_limit(Some(64 << 20)).expect("limit");
    vt.set_image_memory(pytty_vt::DEFAULT_IMAGE_MEMORY)
        .expect("images");
    vt
}
