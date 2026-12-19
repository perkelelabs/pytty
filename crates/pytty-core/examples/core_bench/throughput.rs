//! Output throughput against the PTY floor, the commands of `apps/macos/scripts/bench.sh`:
//! `cat` of the 100 MB benchmark file (`scripts/bench-data.py`) and `seq 1 5000000`.
//!
//! - floor: the same program on a pytty PTY whose output is read and dropped (no terminal);
//!   also `script(1)` writing to /dev/null, the floor bench.sh measures.
//! - session: a headless `Session`, until it reports the exit (after the last output).
//! - session + render: the same while a thread renders a frame whenever there is something
//!   new, at most 120 times a second, as the frontends' render threads do.
//!
//! Runs are interleaved so background load hits all alike; medians are shown with the
//! process's CPU time per run (the terminal's work; the child's is not counted).

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pytty_core::{Frame, GridSize};

use crate::util::{self, median};

const SEQ: &[&str] = &["seq", "1", "5000000"];

#[derive(Clone, Copy)]
struct Sample {
    wall: f64,
    cpu: f64,
}

pub fn run(runs: usize, size: GridSize, only: Option<&str>) {
    let data = data_file();
    let data = data.to_string_lossy().into_owned();
    let cat: Vec<&str> = vec!["cat", &data];
    let commands: Vec<(&str, Vec<&str>)> =
        vec![("cat 100 MB", cat), ("seq 1 5000000", SEQ.to_vec())]
            .into_iter()
            .filter(|(name, _)| only.is_none_or(|only| name.starts_with(only)))
            .collect();
    for (name, command) in &commands {
        let reads = floor(command, size).1;
        println!(
            "{name}: PTY reads of {:.0} bytes on average, {} at most",
            reads.0, reads.1
        );
    }
    let mut results: Vec<[Vec<Sample>; 4]> = commands.iter().map(|_| Default::default()).collect();
    for _ in 0..runs {
        for ((_, command), result) in commands.iter().zip(&mut results) {
            result[0].push(script_floor(command));
            result[1].push(floor(command, size).0);
            result[2].push(session(command, size, false));
            result[3].push(session(command, size, true));
        }
    }
    println!("throughput, median of {runs} (wall s, process CPU s):");
    println!(
        "  {:<14} {:>16} {:>16} {:>16} {:>16}",
        "", "script(1) floor", "pytty PTY floor", "session", "session + render"
    );
    for ((name, _), result) in commands.iter().zip(&mut results) {
        let cell = |samples: &[Sample]| {
            let mut wall: Vec<f64> = samples.iter().map(|s| s.wall).collect();
            let mut cpu: Vec<f64> = samples.iter().map(|s| s.cpu).collect();
            format!("{:.2} ({:.2})", median(&mut wall), median(&mut cpu))
        };
        println!(
            "  {name:<14} {:>16} {:>16} {:>16} {:>16}",
            cell(&result[0]),
            cell(&result[1]),
            cell(&result[2]),
            cell(&result[3])
        );
    }
}

/// `program` on a PTY whose output is dropped; also the mean and largest read.
fn floor(command: &[&str], size: GridSize) -> (Sample, (f64, usize)) {
    let started = (Instant::now(), cpu_time());
    let pty = pytty_pty::spawn(
        &pytty_pty::Command::new(command[0]).args(&command[1..]),
        pytty_pty::PtySize::new(size.cols, size.rows),
    )
    .expect("spawn");
    let mut reader = pty.reader;
    let mut buf = vec![0u8; 64 * 1024];
    let (mut reads, mut total, mut largest) = (0usize, 0usize, 0usize);
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                reads += 1;
                total += n;
                largest = largest.max(n);
            }
        }
    }
    let _ = pty.child.wait();
    (
        Sample {
            wall: started.0.elapsed().as_secs_f64(),
            cpu: cpu_time() - started.1,
        },
        (total as f64 / reads.max(1) as f64, largest),
    )
}

/// `script(1)` running `command` with its output thrown away, as bench.sh measures the
/// floor.
fn script_floor(command: &[&str]) -> Sample {
    let mut script = std::process::Command::new("script");
    if cfg!(target_os = "macos") {
        script.args(["-q", "/dev/null"]).args(command);
    } else {
        script.args(["-qc", &command.join(" "), "/dev/null"]);
    }
    script.stdin(std::process::Stdio::null());
    script.stdout(std::process::Stdio::null());
    let start = Instant::now();
    let status = script.status().expect("script");
    assert!(status.success(), "script failed");
    Sample {
        wall: start.elapsed().as_secs_f64(),
        cpu: 0.0,
    }
}

fn session(command: &[&str], size: GridSize, render: bool) -> Sample {
    let started = (Instant::now(), cpu_time());
    let (session, signal) = util::spawn(util::session_config(command, size));
    let session = Arc::new(session);
    let done = Arc::new(AtomicBool::new(false));
    let renderer = render.then(|| {
        let (session, done) = (session.clone(), done.clone());
        std::thread::spawn(move || {
            let mut frame = Frame::default();
            let tick = Duration::from_micros(8_333);
            let mut next = Instant::now();
            while !done.load(Ordering::Acquire) {
                if session.needs_render() {
                    let _ = session.fill_frame(&mut frame);
                }
                next += tick;
                let now = Instant::now();
                match next.checked_duration_since(now) {
                    Some(wait) => std::thread::sleep(wait),
                    None => next = now,
                }
            }
        })
    });
    assert!(
        util::wait_exit(&session, &signal, Duration::from_secs(120)),
        "no exit"
    );
    let sample = Sample {
        wall: started.0.elapsed().as_secs_f64(),
        cpu: cpu_time() - started.1,
    };
    done.store(true, Ordering::Release);
    if let Some(renderer) = renderer {
        let _ = renderer.join();
    }
    sample
}

/// User and system CPU time of this process so far, in seconds.
#[cfg(unix)]
fn cpu_time() -> f64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: the struct is writable.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    // SAFETY: filled by getrusage.
    let usage = unsafe { usage.assume_init() };
    let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    secs(usage.ru_utime) + secs(usage.ru_stime)
}

#[cfg(not(unix))]
fn cpu_time() -> f64 {
    0.0
}

/// The 100 MB file bench.sh writes, generated once by `scripts/bench-data.py`.
pub fn data_file() -> PathBuf {
    let path = std::env::temp_dir().join("pytty-bench-ansi-100mb.txt");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= 100 << 20) {
        return path;
    }
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bench-data.py");
    let status = std::process::Command::new("python3")
        .arg("-I")
        .arg(&script)
        .arg(&path)
        .status()
        .expect("python3 for scripts/bench-data.py");
    assert!(status.success(), "bench-data.py failed");
    path
}
