//! The core's own costs, headless (no frontend, no GPU), as docs/performance.md (Core)
//! reports them:
//!
//! - `memory`: footprint, malloc and Rust heap per idle session, threads per session
//! - `spawn`: how long `Session::spawn` blocks, and until the first output is parsed
//! - `throughput`: `cat` of the 100 MB benchmark file and `seq 1 5000000` against the PTY
//!   floor, headless and with a render thread
//! - `latency`: a key press until its echo is parsed, against the PTY round trip
//! - `parse`: the terminal's parse rate alone, in the pieces PTYs hand out
//! - `reflow`: resizing with 100,000 lines of history
//! - `idle`: context switches of idle sessions
//!
//! `cargo run --release -p kukka-core --example core_bench -- [phase...] [--runs N]
//! [--sessions N] [--login] [--only cat|seq]`; no phase runs them all.

mod alloc;
mod idle;
mod latency;
mod memory;
mod parse;
mod reflow;
mod spawn;
mod sys;
mod throughput;
mod util;

use kukka_core::GridSize;

#[global_allocator]
static ALLOC: alloc::Counting = alloc::Counting;

/// A typical window's grid.
const SIZE: GridSize = GridSize {
    cols: 120,
    rows: 40,
    cell_width: 8,
    cell_height: 17,
    padding_x: 4,
    padding_y: 4,
};

fn main() {
    let mut phases = Vec::new();
    let mut runs = None;
    let mut sessions = 20;
    let mut login = false;
    let mut only = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || args.next().and_then(|n| n.parse().ok()).expect("a number");
        match arg.as_str() {
            "--runs" => runs = Some(number()),
            "--sessions" => sessions = number(),
            "--login" => login = true,
            "--only" => only = args.next(),
            phase => phases.push(phase.to_owned()),
        }
    }
    if phases.is_empty() {
        phases = [
            "memory",
            "spawn",
            "latency",
            "parse",
            "reflow",
            "throughput",
            "idle",
        ]
        .map(str::to_owned)
        .to_vec();
    }
    // An interactive shell with a fixed prompt, or the login shell as the app runs it.
    let shell: &[&str] = if login {
        &[]
    } else {
        &["/bin/sh", "-c", "PS1='user@host ~ % ' exec /bin/sh -i"]
    };
    for phase in &phases {
        match phase.as_str() {
            "memory" => memory::run(sessions, shell, SIZE),
            "spawn" => spawn::run(runs.unwrap_or(50), SIZE),
            "throughput" => throughput::run(runs.unwrap_or(5), SIZE, only.as_deref()),
            "latency" => latency::run(runs.unwrap_or(2000), SIZE),
            "parse" => parse::run(SIZE),
            "reflow" => reflow::run(100_000, SIZE),
            "idle" => idle::run(sessions, 20, shell, SIZE),
            other => panic!("unknown phase `{other}`"),
        }
    }
}
