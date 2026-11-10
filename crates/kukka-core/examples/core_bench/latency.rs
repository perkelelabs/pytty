//! Input latency: a key press through `Session::key` until the program's echo is parsed
//! and the frontend woken (the moment the echo can be rendered), with the session idle in
//! between, against the PTY floor: the same byte written to the PTY and its echo read back
//! on one thread, no terminal. The child is `cat`, so the terminal driver echoes; keys
//! alternate between `a` and Backspace (echoed as `\b \b`), so the line stays short.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kukka_core::{Frame, GridSize, KeyCode, KeyEvent, Mods, Session};
use parking_lot::{Condvar, Mutex};

use crate::util::quantile;

/// Wakeups, with the time of the last one.
#[derive(Default)]
struct Stamps {
    last: Mutex<(u64, Option<Instant>)>,
    cv: Condvar,
}

impl Stamps {
    fn fire(&self) {
        let mut last = self.last.lock();
        *last = (last.0 + 1, Some(Instant::now()));
        self.cv.notify_all();
    }

    fn wait_past(&self, seen: u64, deadline: Instant) -> Option<(u64, Instant)> {
        let mut last = self.last.lock();
        while last.0 <= seen {
            if self.cv.wait_until(&mut last, deadline).timed_out() {
                return None;
            }
        }
        Some((last.0, last.1?))
    }

    fn count(&self) -> u64 {
        self.last.lock().0
    }
}

pub fn run(samples: usize, size: GridSize) {
    let gap = Duration::from_millis(2);
    let floor = floor(samples, size, gap);
    let (keys, echoes) = session(samples, size, gap);
    println!(
        "input latency ({samples} keys, {} ms apart):",
        gap.as_millis()
    );
    let show = |name: &str, v: &[f64]| {
        println!(
            "  {name:<36} p50 {:>7.1} us  p90 {:>7.1} us  p99 {:>7.1} us",
            quantile(v, 0.5),
            quantile(v, 0.9),
            quantile(v, 0.99)
        );
    };
    show("PTY floor: write to echo read", &floor);
    show("Session::key (caller blocked)", &keys);
    show("key to echo parsed, frontend woken", &echoes);
}

fn floor(samples: usize, size: GridSize, gap: Duration) -> Vec<f64> {
    let mut pty = kukka_pty::spawn(
        &kukka_pty::Command::new("cat"),
        kukka_pty::PtySize::new(size.cols, size.rows),
    )
    .expect("spawn");
    let mut buf = [0u8; 64];
    let mut times = Vec::with_capacity(samples);
    for i in 0..samples {
        let (key, echo): (&[u8], usize) = if i % 2 == 0 { (b"a", 1) } else { (b"\x7f", 3) };
        let start = Instant::now();
        pty.writer.write_all(key).expect("write");
        let mut got = 0;
        while got < echo {
            got += pty.reader.read(&mut buf).expect("read");
        }
        times.push(start.elapsed().as_secs_f64() * 1e6);
        std::thread::sleep(gap);
    }
    let _ = pty.child.hangup();
    times.sort_by(f64::total_cmp);
    times
}

fn session(samples: usize, size: GridSize, gap: Duration) -> (Vec<f64>, Vec<f64>) {
    let stamps = Arc::new(Stamps::default());
    let session = Session::spawn(crate::util::session_config(&["cat"], size), {
        let stamps = stamps.clone();
        Arc::new(move || stamps.fire())
    })
    .expect("spawn");
    let mut frame = Frame::default();
    std::thread::sleep(Duration::from_millis(50));
    session.poll_events();
    let _ = session.fill_frame(&mut frame);
    let (mut keys, mut echoes) = (Vec::new(), Vec::new());
    let a = KeyEvent {
        text: Some("a".into()),
        ..KeyEvent::press(KeyCode::KeyA, Mods::empty())
    };
    let backspace = KeyEvent::press(KeyCode::Backspace, Mods::empty());
    for i in 0..samples {
        let key = if i % 2 == 0 { &a } else { &backspace };
        let before = session.content_generation();
        let start = Instant::now();
        session.key(key).expect("key");
        keys.push(start.elapsed().as_secs_f64() * 1e6);
        // Wakeups from the key itself have fired by now; the frontend renders for them.
        let mut seen = stamps.count();
        let _ = session.fill_frame(&mut frame);
        if session.content_generation() != before {
            // The echo was parsed before that frame took the wakeup: at the latest now.
            echoes.push(start.elapsed().as_secs_f64() * 1e6);
        } else {
            let deadline = start + Duration::from_secs(1);
            while let Some((count, at)) = stamps.wait_past(seen, deadline) {
                seen = count;
                if session.content_generation() != before {
                    echoes.push(at.duration_since(start).as_secs_f64() * 1e6);
                    break;
                }
                let _ = session.fill_frame(&mut frame);
            }
        }
        session.poll_events();
        let _ = session.fill_frame(&mut frame);
        std::thread::sleep(gap);
    }
    session.hangup();
    keys.sort_by(f64::total_cmp);
    echoes.sort_by(f64::total_cmp);
    (keys, echoes)
}
