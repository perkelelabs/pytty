//! Resizing a terminal with a long history: 100,000 coloured lines of scrollback, then the
//! width changed (the primary screen reflows), changed back, the height changed, and the
//! same size set again (which should cost nothing).

use std::time::Instant;

use pytty_core::GridSize;
use pytty_vt::Vt;

pub fn run(lines: usize, size: GridSize) {
    let mut vt = Vt::new(size.cols, size.rows).expect("vt");
    vt.resize(size).expect("resize");
    // Large enough that nothing is dropped: the reflow walks every line.
    vt.set_scrollback_limit(Some(1 << 30)).expect("limit");
    let mut data = Vec::new();
    for n in 0..lines {
        data.extend_from_slice(
            format!(
                "\x1b[38;5;{}m{n:>8}\x1b[0m build output line with some words, \x1b[1;38;2;{};{};{}mcoloured\x1b[0m and long enough to wrap when narrow\r\n",
                n % 256,
                n % 200,
                (n * 7) % 256,
                (n * 13) % 256,
            )
            .as_bytes(),
        );
    }
    let start = Instant::now();
    vt.feed(&data);
    let fed = start.elapsed();
    let rows = vt.scrollbar().total;
    let mut time = |cols: u16, rows: u16| {
        let start = Instant::now();
        vt.resize(GridSize { cols, rows, ..size }).expect("resize");
        start.elapsed().as_secs_f64() * 1e3
    };
    let narrower = time(size.cols * 2 / 3, size.rows);
    let back = time(size.cols, size.rows);
    let taller = time(size.cols, size.rows + 10);
    let shorter = time(size.cols, size.rows);
    let same = time(size.cols, size.rows);
    println!(
        "resize with {lines} lines of history ({rows} rows, fed in {:.2} s):",
        fed.as_secs_f64()
    );
    println!(
        "  {} -> {} cols {narrower:.1} ms, back {back:.1} ms; +10 rows {taller:.2} ms, back {shorter:.2} ms; same size {same:.3} ms",
        size.cols,
        size.cols * 2 / 3
    );
}
