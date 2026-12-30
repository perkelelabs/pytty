//! How the threads for the network and the clock wake the thread of the workspace.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

use pytty_core::{Notifier, Notify};

pub struct Wake {
    notifier: Notifier,
    /// The frontend was woken and did not come yet.
    pending: AtomicBool,
    clock: Arc<Clock>,
}

#[derive(Default)]
struct Clock {
    /// When to wake, and whether the thread ends.
    next: Mutex<(Option<Instant>, bool)>,
    changed: Condvar,
}

impl Wake {
    pub fn new(notifier: Notifier) -> Arc<Self> {
        let clock = Arc::<Clock>::default();
        let (thread, wakes) = (clock.clone(), notifier.clone());
        let spawned = std::thread::Builder::new().name("pytty-web-clock".into());
        if let Err(err) = spawned.spawn(move || thread.run(&wakes)) {
            log::warn!("web page: no clock: {err}");
        }
        Arc::new(Self {
            notifier,
            pending: AtomicBool::new(false),
            clock,
        })
    }

    /// There is something to do now.
    pub fn now(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            (self.notifier)(Notify::Workspace);
        }
    }

    /// The frontend came: before it looks at what there is to do.
    pub fn came(&self) {
        self.pending.store(false, Ordering::Release);
    }

    /// Wakes the frontend at `time`, or before it.
    pub fn at(&self, time: Instant) {
        let mut next = (self.clock.next.lock()).unwrap_or_else(PoisonError::into_inner);
        if next.0.is_none_or(|at| time < at) {
            next.0 = Some(time);
            self.clock.changed.notify_one();
        }
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        let mut next = (self.clock.next.lock()).unwrap_or_else(PoisonError::into_inner);
        next.1 = true;
        self.clock.changed.notify_one();
    }
}

impl Clock {
    fn run(&self, notifier: &Notifier) {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        while !next.1 {
            let Some(at) = next.0 else {
                next = (self.changed.wait(next)).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let wait = at.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                next.0 = None;
                drop(next);
                notifier(Notify::Workspace);
                next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            } else {
                let waited = self.changed.wait_timeout(next, wait);
                next = waited.unwrap_or_else(PoisonError::into_inner).0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn the_earliest_time_wins_and_each_wakes_once() {
        let (tell, told) = channel();
        let wake = Wake::new(Arc::new(move |_| tell.send(Instant::now()).unwrap()));
        let start = Instant::now();
        wake.at(start + Duration::from_secs(60));
        wake.at(start + Duration::from_millis(30));
        let woken = told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(woken >= start + Duration::from_millis(30));
        wake.now();
        wake.now();
        assert!(told.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(told.try_recv().is_err(), "one wake until the frontend came");
        wake.came();
        wake.now();
        assert!(told.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
