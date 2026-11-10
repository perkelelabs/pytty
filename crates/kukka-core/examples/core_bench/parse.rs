//! The terminal's parse rate without a PTY, in the pieces the PTY hands out: the 100 MB
//! benchmark file in 1 KiB reads (macOS PTYs give at most 1 KiB per read) and 64 KiB ones,
//! and `seq` output in 23-byte reads (its average on macOS: one line per write). The
//! difference to the larger pieces is the cost per read of `Vt::feed` (output sniffing,
//! line times) on top of the engine's. Rates are per CPU second of the parsing thread.

use std::time::Instant;

use kukka_core::GridSize;
use kukka_vt::Vt;

use crate::{alloc, sys};

pub fn run(size: GridSize) {
    // As it arrives from a PTY: the terminal driver turns each LF into CR LF.
    let file = std::fs::read(crate::throughput::data_file()).expect("data");
    let mut data = Vec::with_capacity(file.len() + file.len() / 50);
    for line in file.split_inclusive(|&b| b == b'\n') {
        match line.strip_suffix(b"\n") {
            Some(text) => {
                data.extend_from_slice(text);
                data.extend_from_slice(b"\r\n");
            }
            None => data.extend_from_slice(line),
        }
    }
    let mut seq = Vec::new();
    for n in 1..=2_000_000u32 {
        seq.extend_from_slice(n.to_string().as_bytes());
        seq.extend_from_slice(b"\r\n");
    }
    println!("parse rate, Vt::feed alone ({}x{}):", size.cols, size.rows);
    for (name, input, chunk) in [
        ("100 MB file, 64 KiB reads", &data, 64 << 10),
        ("100 MB file, 1 KiB reads", &data, 1 << 10),
        ("seq output, 23-byte reads", &seq, 23),
    ] {
        let mut vt = Vt::new(size.cols, size.rows).expect("vt");
        vt.resize(size).expect("resize");
        vt.set_scrollback_limit(Some(64 << 20)).expect("limit");
        let calls = alloc::calls();
        let (start, cpu) = (Instant::now(), sys::thread_cpu());
        for piece in input.chunks(chunk) {
            vt.feed(piece);
        }
        let wall = start.elapsed().as_secs_f64();
        // CPU time where the platform tells it: wall time counts the machine's other load.
        let took = Some(sys::thread_cpu() - cpu)
            .filter(|&t| t > 0.0)
            .unwrap_or(wall);
        let pieces = input.len().div_ceil(chunk);
        println!(
            "  {name:<28} {:>6.0} MB/s  {:>6.0} ns per read  {:.2} allocations per read",
            input.len() as f64 / took / 1e6,
            took / pieces as f64 * 1e9,
            (alloc::calls() - calls) as f64 / pieces as f64
        );
    }
}
