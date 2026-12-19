//! Parsing throughput of `Vt::feed` without a PTY: coloured shell-like lines fed in 64 KiB
//! chunks, as the session's reader does, and what the bookkeeping after each chunk (line
//! times) costs on its own.
//!
//! `cargo run --release -p pytty-vt --example feed_throughput [MB]`

use std::time::Instant;

use pytty_vt::{GridSize, Vt};

fn main() {
    let megabytes: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(100);
    let mut data = Vec::with_capacity(megabytes << 20);
    let mut n = 0u64;
    while data.len() < megabytes << 20 {
        n += 1;
        data.extend_from_slice(
            format!(
                "\x1b[38;5;{}m{n:>8}\x1b[0m \x1b[38;2;{};{};{}mdrwxr-xr-x\x1b[0m  user  staff  {:>6}  file-{n}.rs  build output line with some words\r\n",
                n % 256,
                n % 200,
                (n * 7) % 256,
                (n * 13) % 256,
                n * 37 % 100_000,
            )
            .as_bytes(),
        );
    }
    let mut vt = Vt::new(200, 60).unwrap();
    vt.resize(GridSize::new(200, 60)).unwrap();
    vt.set_scrollback_limit(Some(64 << 20)).unwrap();
    let chunks = data.chunks(64 << 10).count();
    let start = Instant::now();
    for chunk in data.chunks(64 << 10) {
        vt.feed(chunk);
    }
    let feeding = start.elapsed();
    // The per-chunk bookkeeping alone: feeding nothing does only that.
    let calls = 100_000;
    let start = Instant::now();
    for _ in 0..calls {
        vt.feed_until(b"");
    }
    let bookkeeping = start.elapsed() / calls;
    println!(
        "{megabytes} MB ({n} lines) in {chunks} chunks: {:.2} s, {:.0} MB/s",
        feeding.as_secs_f64(),
        megabytes as f64 / feeding.as_secs_f64()
    );
    println!(
        "bookkeeping per chunk: {:.2} us ({:.3} % of a chunk's {:.0} us)",
        bookkeeping.as_secs_f64() * 1e6,
        bookkeeping.as_secs_f64() / (feeding.as_secs_f64() / chunks as f64) * 100.0,
        feeding.as_secs_f64() / chunks as f64 * 1e6,
    );
}
