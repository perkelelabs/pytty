//! Lightweight background watchdog that detects GTK main-thread stalls.
//!
//! Every active [`PING_INTERVAL_ACTIVE`] (or [`PING_INTERVAL_IDLE`] when no UI pump or
//! render activity occurred since the previous ping) it posts a no-op callback to the
//! default GLib main context. If the UI thread fails to execute it within
//! [`STALL_THRESHOLD`], the watchdog records a [`pytty_core::Op::UiWatchdog`] stall with
//! whatever lock-free phase the UI thread is currently inside, so even total hangs are
//! captured in `diagnostics.log`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gtk::glib;

/// Interval between health checks while UI pump/render activity is occurring.
const PING_INTERVAL_ACTIVE: Duration = Duration::from_secs(2);
/// Backed-off interval while the UI has been idle since the previous ping.
const PING_INTERVAL_IDLE: Duration = Duration::from_secs(10);
/// Main-loop responsiveness budget before reporting a stall.
const STALL_THRESHOLD: Duration = Duration::from_millis(500);
/// While continuously stalled, log progress at most this often.
const ONGOING_REPORT_INTERVAL: Duration = Duration::from_secs(2);

struct State {
    stop: AtomicBool,
    lock: Mutex<u64>,
    cv: Condvar,
}

static WATCHDOG: OnceLock<Arc<State>> = OnceLock::new();
static ACTIVITY: AtomicU64 = AtomicU64::new(0);

/// Record a UI pump or frame render so the watchdog uses the active ping interval.
pub fn record_activity() {
    ACTIVITY.fetch_add(1, Ordering::Relaxed);
}

/// Start the UI-thread watchdog once for the process.
pub fn start() {
    let mut started = false;
    let state = WATCHDOG.get_or_init(|| {
        started = true;
        Arc::new(State {
            stop: AtomicBool::new(false),
            lock: Mutex::new(0),
            cv: Condvar::new(),
        })
    });
    if !started {
        return;
    }
    let state = Arc::clone(state);
    let _ = std::thread::Builder::new()
        .name("pytty-watchdog".into())
        .spawn(move || run(state));
}

/// Signal the watchdog thread to exit on application shutdown.
pub fn stop() {
    if let Some(state) = WATCHDOG.get() {
        state.stop.store(true, Ordering::Release);
        let _guard = state.lock.lock();
        state.cv.notify_all();
    }
}

fn run(state: Arc<State>) {
    let context = glib::MainContext::default();
    let mut seq: u64 = 0;
    let mut last_activity = ACTIVITY.load(Ordering::Relaxed);
    let mut ping_interval = PING_INTERVAL_ACTIVE;
    loop {
        {
            let guard = state.lock.lock().unwrap_or_else(|e| e.into_inner());
            if state.stop.load(Ordering::Acquire) {
                return;
            }
            let _ = state.cv.wait_timeout(guard, ping_interval);
            if state.stop.load(Ordering::Acquire) {
                return;
            }
        }

        let now_activity = ACTIVITY.load(Ordering::Relaxed);
        ping_interval = if now_activity != last_activity {
            PING_INTERVAL_ACTIVE
        } else {
            PING_INTERVAL_IDLE
        };
        last_activity = now_activity;

        seq = seq.wrapping_add(1);
        let target = seq;
        let reply_state = Arc::clone(&state);
        let sent = Instant::now();
        context.invoke(move || {
            let mut ack = reply_state.lock.lock().unwrap_or_else(|e| e.into_inner());
            *ack = target;
            reply_state.cv.notify_all();
        });

        let mut reported_ongoing = false;
        let mut last_report = sent;
        loop {
            let mut guard = state.lock.lock().unwrap_or_else(|e| e.into_inner());
            if *guard == target {
                if reported_ongoing {
                    pytty_core::diagnostics::record_watchdog_stall(sent.elapsed());
                }
                break;
            }
            if state.stop.load(Ordering::Acquire) {
                return;
            }
            let wait = if reported_ongoing {
                ONGOING_REPORT_INTERVAL
            } else {
                STALL_THRESHOLD.saturating_sub(sent.elapsed())
            };
            let (g, _) = state
                .cv
                .wait_timeout(guard, wait.max(Duration::from_millis(10)))
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
            let done = *guard == target;
            drop(guard);

            let elapsed = sent.elapsed();
            if done {
                if elapsed >= STALL_THRESHOLD {
                    pytty_core::diagnostics::record_watchdog_stall(elapsed);
                }
                break;
            }
            if state.stop.load(Ordering::Acquire) {
                return;
            }
            if (!reported_ongoing && elapsed >= STALL_THRESHOLD)
                || (reported_ongoing && last_report.elapsed() >= ONGOING_REPORT_INTERVAL)
            {
                reported_ongoing = true;
                last_report = Instant::now();
                pytty_core::diagnostics::record_watchdog_stall(elapsed);
            }
        }
    }
}
