//! Sessions as the app starts them, and waiting for what they report.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use pytty_core::{Appearance, Config, Event, GridSize, Session, SessionConfig};

/// Counts a session's wakeups, so a thread can wait for the next one.
#[derive(Default)]
pub struct Signal {
    count: Mutex<u64>,
    cv: Condvar,
}

impl Signal {
    pub fn count(&self) -> u64 {
        *self.count.lock()
    }

    fn fire(&self) {
        *self.count.lock() += 1;
        self.cv.notify_all();
    }

    /// Wait until the count passes `seen`; false at `deadline`.
    pub fn wait_past(&self, seen: u64, deadline: Instant) -> bool {
        let mut count = self.count.lock();
        while *count <= seen {
            if self.cv.wait_until(&mut count, deadline).timed_out() {
                return *count > seen;
            }
        }
        true
    }
}

/// The default config's session settings (64 MB scrollback, link rules, theme), running
/// `command`; empty runs the login shell with shell integration, as the app does.
pub fn session_config(command: &[&str], size: GridSize) -> SessionConfig {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    let config = CONFIG.get_or_init(Config::default);
    let mut session = config.session_config(None, Appearance::Dark, size);
    session.command = command.iter().map(|s| (*s).to_owned()).collect();
    if command.is_empty() {
        config.prepare_shell_integration(&mut session);
    }
    session
}

pub fn spawn(config: SessionConfig) -> (Session, Arc<Signal>) {
    let signal = Arc::new(Signal::default());
    let session = Session::spawn(config, {
        let signal = signal.clone();
        Arc::new(move || signal.fire())
    })
    .expect("spawn");
    (session, signal)
}

/// Wait for the child's exit, reported after its last output is parsed.
pub fn wait_exit(session: &Session, signal: &Signal, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let seen = signal.count();
        if session
            .poll_events()
            .iter()
            .any(|e| matches!(e, Event::ChildExited(_)))
        {
            return true;
        }
        if !signal.wait_past(seen, deadline) && Instant::now() >= deadline {
            return false;
        }
    }
}

/// Wait until the session has had no wakeup for `quiet` (its output settled), at most
/// `timeout`. Events are drained (as a frontend would).
pub fn settle(session: &Session, signal: &Signal, quiet: Duration, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let seen = signal.count();
        session.poll_events();
        let mut frame = pytty_core::Frame::default();
        let _ = session.fill_frame(&mut frame);
        let until = (Instant::now() + quiet).min(deadline);
        if !signal.wait_past(seen, until) || Instant::now() >= deadline {
            return;
        }
    }
}

pub fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// The value at quantile `q` (0 to 1) of sorted `values`.
pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    let index = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[index]
}

pub fn mib(bytes: f64) -> String {
    format!("{:.2} MiB", bytes / f64::from(1 << 20))
}
