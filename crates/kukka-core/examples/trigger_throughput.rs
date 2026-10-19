//! Output throughput with and without triggers: `cat` of a 100 MB file of shell-like lines
//! with 256-colour and truecolour SGR, timed until the session has parsed all of it (its
//! exit is reported after the last output). Triggers must not slow this down: the reader
//! never waits for them.
//!
//! `cargo run --release -p kukka-core --example trigger_throughput [MB] [runs]`

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kukka_core::{Appearance, Config, Event, GridSize, Session};

/// Twenty triggers of the kinds people configure: errors, warnings, URLs, addresses,
/// ticket numbers, prompts. Few of them match the generated output.
const TRIGGERS: &str = r##"
[[triggers]]
regex = '\berror\b'
action = "highlight"
color = "#5c1f1f"
[[triggers]]
regex = '\bwarning\b'
action = "highlight"
color = "#5c4a1f"
[[triggers]]
regex = 'FATAL: (.*)'
action = "notify"
[[triggers]]
regex = 'https?://\S+'
action = "highlight"
color = "#1f3f5c"
[[triggers]]
regex = '\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}\b'
action = "highlight"
color = "#3f1f5c"
[[triggers]]
regex = '\b[A-Z]+-\d+\b'
action = "highlight"
color = "#1f5c3f"
[[triggers]]
regex = 'Password:'
action = "notify"
instant = true
[[triggers]]
regex = 'BUILD (SUCCESS|FAILURE)'
action = "notify"
[[triggers]]
regex = 'panicked at'
action = "mark"
[[triggers]]
regex = 'Traceback \(most recent call last\)'
action = "mark"
[[triggers]]
regex = 'segmentation fault'
action = "notify"
[[triggers]]
regex = 'deprecated'
action = "highlight"
color = "#444444"
[[triggers]]
regex = 'status=(\w+)'
action = "set_user_var"
var = "status"
text = "$1"
[[triggers]]
regex = '^\$ '
action = "mark"
[[triggers]]
regex = 'Permission denied'
action = "highlight"
color = "#5c1f1f"
[[triggers]]
regex = 'No such file or directory'
action = "highlight"
color = "#5c1f1f"
[[triggers]]
regex = 'Connection refused'
action = "notify"
[[triggers]]
regex = 'out of memory'
action = "notify"
[[triggers]]
regex = '\bTODO\b'
action = "highlight"
color = "#3f3f1f"
[[triggers]]
regex = 'test result: FAILED'
action = "notify"
"##;

fn main() {
    let mut args = std::env::args().skip(1);
    let megabytes: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(100);
    let runs: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(3);
    let data = data_file(megabytes);
    let none = Config::default();
    let twenty = Config::from_toml(TRIGGERS).expect("trigger config");
    assert_eq!(twenty.triggers().len(), 20);
    let (mut without, mut with) = (Vec::new(), Vec::new());
    // Interleaved, so background load hits both alike.
    for _ in 0..runs {
        without.push(time_cat(&none, &data).0);
        let (time, session) = time_cat(&twenty, &data);
        with.push(time);
        let stats = session.trigger_stats();
        eprintln!(
            "  with triggers: {:.2} s, {} lines matched, {} rows skipped",
            time.as_secs_f64(),
            stats.lines.load(std::sync::atomic::Ordering::Relaxed),
            stats
                .skipped_rows
                .load(std::sync::atomic::Ordering::Relaxed)
        );
    }
    let median = |v: &mut Vec<Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let (a, b) = (median(&mut without), median(&mut with));
    println!("cat {megabytes} MB, median of {runs}:");
    println!("  no triggers:  {:.2} s", a.as_secs_f64());
    println!(
        "  20 triggers:  {:.2} s ({:+.1} %)",
        b.as_secs_f64(),
        (b.as_secs_f64() / a.as_secs_f64() - 1.0) * 100.0
    );
}

/// Time `cat data` in a session until its exit is reported (after all output is parsed).
fn time_cat(config: &Config, data: &std::path::Path) -> (Duration, Session) {
    let mut session_config = config.session_config(None, Appearance::Dark, GridSize::new(200, 60));
    session_config.command = vec!["/bin/cat".into(), data.to_string_lossy().into_owned()];
    let (wake, woken) = mpsc::channel();
    let start = Instant::now();
    let session = Session::spawn(
        session_config,
        Arc::new(move || {
            let _ = wake.send(());
        }),
    )
    .expect("spawn");
    loop {
        let _ = woken.recv_timeout(Duration::from_millis(50));
        if session
            .poll_events()
            .iter()
            .any(|e| matches!(e, Event::ChildExited(_)))
        {
            return (start.elapsed(), session);
        }
    }
}

/// A deterministic file of shell-like lines with colours, generated once.
fn data_file(megabytes: usize) -> PathBuf {
    let path = std::env::temp_dir().join(format!("kukka-throughput-{megabytes}mb.txt"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() as usize >= megabytes << 20) {
        return path;
    }
    let mut out = std::io::BufWriter::new(std::fs::File::create(&path).expect("data file"));
    let mut written = 0usize;
    let mut n = 0u64;
    while written < megabytes << 20 {
        n += 1;
        let line = format!(
            "\x1b[38;5;{}m{:>8}\x1b[0m \x1b[38;2;{};{};{}mdrwxr-xr-x\x1b[0m  user  staff  {:>6}  Oct 19 12:{:02}  file-{n}.rs  build output line with some words\r\n",
            n % 256,
            n,
            n % 200,
            (n * 7) % 200,
            (n * 13) % 200,
            n * 37 % 100_000,
            n % 60
        );
        out.write_all(line.as_bytes()).expect("write");
        written += line.len();
    }
    out.flush().expect("flush");
    path
}
