//! What the daemon tests share.

use std::time::{Duration, Instant};

pub const PTYD: &str = env!("CARGO_BIN_EXE_kukka-ptyd");
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// Whether process `pid` runs. A zombie does not: when the daemon exits before it reaped a
/// program it hung up, the program's zombie goes to the container's pid 1, which may never
/// reap it (`cargo` in `docker run` without `--init`).
pub fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    let exists = unsafe { libc::kill(pid as i32, 0) == 0 };
    exists && !zombie(pid)
}

#[cfg(target_os = "linux")]
fn zombie(pid: u32) -> bool {
    // The state follows the command name, which is in parentheses and may hold spaces.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    stat.rsplit_once(')')
        .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
}

/// launchd reaps orphans at once.
#[cfg(not(target_os = "linux"))]
fn zombie(_pid: u32) -> bool {
    false
}

pub fn wait_until(what: &str, done: impl Fn() -> bool) {
    assert!(eventually(done), "{what}");
}

/// Whether `done` holds within [`TIMEOUT`].
pub fn eventually(done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + TIMEOUT;
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}
