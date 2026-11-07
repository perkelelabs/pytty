//! Memory per idle session: sessions started as the app starts them, each showing a shell
//! prompt and rendered once (the core's render state filled), then the process's growth
//! divided by their number. The frame a frontend keeps per pane is counted separately.

use std::time::Duration;

use kukka_core::{Frame, GridSize};
use kukka_vt::{RenderView, Vt};

use crate::util::{self, mib};
use crate::{alloc, sys};

pub fn run(sessions: usize, command: &[&str], size: GridSize) {
    let quiet = Duration::from_millis(300);
    let timeout = Duration::from_secs(10);
    // The first session starts what the process keeps for all of them (compression
    // thread, shell integration scripts, engine statics): not counted.
    let (warm, warm_signal) = util::spawn(util::session_config(command, size));
    util::settle(&warm, &warm_signal, quiet, timeout);

    let before = (sys::usage(), alloc::live());
    let mut all = Vec::new();
    for _ in 0..sessions {
        all.push(util::spawn(util::session_config(command, size)));
    }
    for (session, signal) in &all {
        util::settle(session, signal, quiet, timeout);
    }
    let after = (sys::usage(), alloc::live());
    let mut frames: Vec<Frame> = Vec::new();
    for (session, _) in &all {
        let mut frame = Frame::default();
        session.fill_frame(&mut frame).expect("frame");
        frames.push(frame);
    }
    let framed = (sys::usage(), alloc::live());

    let n = sessions as f64;
    let per = |a: Option<u64>, b: Option<u64>| match (a, b) {
        (Some(a), Some(b)) => mib((b as f64 - a as f64) / n),
        _ => "n/a".to_owned(),
    };
    println!(
        "memory per idle session ({sessions} sessions, {}x{}, `{}`):",
        size.cols,
        size.rows,
        if command.is_empty() {
            "login shell".to_owned()
        } else {
            command.join(" ")
        }
    );
    println!(
        "  footprint {}  malloc {}  Rust heap {}  threads {:.1}",
        per(before.0.footprint, after.0.footprint),
        per(before.0.malloc, after.0.malloc),
        mib((after.1 - before.1) as f64 / n),
        match (before.0.threads, after.0.threads) {
            (Some(a), Some(b)) => (b as f64 - a as f64) / n,
            _ => f64::NAN,
        }
    );
    println!(
        "  + a frontend's frame per pane: footprint {}  Rust heap {}",
        per(after.0.footprint, framed.0.footprint),
        mib((framed.1 - after.1) as f64 / n),
    );
    // While the sessions live: memory they free when their threads end is not reused.
    parts(size);
    drop((frames, all, warm));
}

/// The engine state alone, without a PTY or threads: a terminal set up like a session's,
/// with a prompt written, and its render state.
fn parts(size: GridSize) {
    let n = 50;
    let before = (sys::usage(), alloc::live());
    let mut vts = Vec::new();
    for _ in 0..n {
        let mut vt = Vt::new(size.cols, size.rows).expect("vt");
        vt.set_scrollback_limit(Some(64 << 20)).expect("limit");
        vt.feed(b"\x1b]133;A\x07user@host ~ % \x1b]133;B\x07");
        vts.push(vt);
    }
    let vt_usage = (sys::usage(), alloc::live());
    let mut views = Vec::new();
    for vt in &mut vts {
        let mut view = RenderView::new().expect("view");
        let pending = vt.begin_render(&mut view).expect("render");
        let mut render = pending.finish().expect("finish");
        render.for_each_row(false, |_| {}).expect("rows");
        drop(render);
        views.push(view);
    }
    let view_usage = (sys::usage(), alloc::live());
    let per = |a: Option<u64>, b: Option<u64>| match (a, b) {
        (Some(a), Some(b)) => mib((b as f64 - a as f64) / f64::from(n)),
        _ => "n/a".to_owned(),
    };
    println!("engine state per terminal, without a PTY or threads:");
    println!(
        "  terminal with a prompt: footprint {}  malloc {}  Rust heap {}",
        per(before.0.footprint, vt_usage.0.footprint),
        per(before.0.malloc, vt_usage.0.malloc),
        mib((vt_usage.1 - before.1) as f64 / f64::from(n)),
    );
    println!(
        "  its render state, filled: footprint {}  malloc {}  Rust heap {}",
        per(vt_usage.0.footprint, view_usage.0.footprint),
        per(vt_usage.0.malloc, view_usage.0.malloc),
        mib((view_usage.1 - vt_usage.1) as f64 / f64::from(n)),
    );
}
