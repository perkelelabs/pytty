use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::core::PCWSTR;

/// NUL-terminated UTF-16 for Win32 `PCWSTR` parameters.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn pcwstr(buf: &[u16]) -> PCWSTR {
    debug_assert_eq!(buf.last(), Some(&0));
    PCWSTR(buf.as_ptr())
}

pub fn loword(v: usize) -> u16 {
    (v & 0xFFFF) as u16
}

pub fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

/// GET_X_LPARAM / GET_Y_LPARAM: signed, because coordinates on secondary monitors go negative.
pub fn lparam_point(lp: LPARAM) -> (i32, i32) {
    let v = lp.0 as usize;
    (loword(v) as i16 as i32, hiword(v) as i16 as i32)
}

pub fn wparam_hiword_signed(wp: WPARAM) -> i16 {
    hiword(wp.0) as i16
}

/// Log lines kept while a debug script runs, for its `expectlog` step.
static CAPTURED: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

/// Keep log lines for `logged` (debug scripts) from now on; again is harmless.
pub fn capture_logs() {
    CAPTURED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(Vec::new);
}

pub fn capturing_logs() -> bool {
    CAPTURED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some()
}

/// A debug script with `PYTTY_DEBUG_NO_ACTIVATE` set: its windows show behind the window of the
/// user and do not take the focus.
pub fn no_activate() -> bool {
    capturing_logs() && std::env::var_os("PYTTY_DEBUG_NO_ACTIVATE").is_some()
}

/// Whether a captured log line matches.
pub fn logged(matches: impl Fn(&str) -> bool) -> bool {
    CAPTURED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|l| matches(l)))
}

/// Debug output to the debugger (DebugView, VS, `WINEDEBUG=+debugstr`) and stderr.
/// Release builds print to stderr only while a debug script runs (their self-test log). Then
/// `PYTTY_DEBUG_LOG=<file>` also gets each line: after Relaunch to Update the new process has
/// no stderr of the test, and the two processes write to one file.
pub fn log_line(msg: &str) {
    let capturing = match CAPTURED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_mut()
    {
        Some(lines) => {
            lines.push(msg.to_owned());
            true
        }
        None => false,
    };
    let line = wide(&format!("pytty: {msg}\n"));
    // SAFETY: `line` is NUL-terminated and outlives the call.
    unsafe { OutputDebugStringW(pcwstr(&line)) };
    if cfg!(debug_assertions) || capturing {
        eprintln!("pytty: {msg}");
    }
    if capturing && let Some(path) = std::env::var_os("PYTTY_DEBUG_LOG") {
        use std::io::Write;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        let line = format!("pytty {}: {msg}\n", std::process::id());
        let _ = file.and_then(|mut file| file.write_all(line.as_bytes()));
    }
}

macro_rules! log {
    ($($arg:tt)*) => { $crate::win::util::log_line(&format!($($arg)*)) };
}
pub(crate) use log;
