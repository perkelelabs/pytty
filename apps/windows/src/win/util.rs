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

/// Debug output to the debugger (DebugView, VS, `WINEDEBUG=+debugstr`) and stderr.
pub fn log_line(msg: &str) {
    let line = wide(&format!("kukka: {msg}\n"));
    // SAFETY: `line` is NUL-terminated and outlives the call.
    unsafe { OutputDebugStringW(pcwstr(&line)) };
    if cfg!(debug_assertions) {
        eprintln!("kukka: {msg}");
    }
}

macro_rules! log {
    ($($arg:tt)*) => { $crate::win::util::log_line(&format!($($arg)*)) };
}
pub(crate) use log;
