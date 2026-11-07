//! What setup does, line by line: to `--log FILE` (appended, timestamped), to stderr when a
//! parent redirected it (winget, CI), and kept for the dialog's details.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use windows::Win32::System::SystemInformation::GetLocalTime;

static FILE: Mutex<Option<File>> = Mutex::new(None);
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Opens the log file; a file that cannot be opened is reported and otherwise ignored.
pub fn init(path: Option<&Path>) {
    let Some(path) = path else { return };
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(file) => *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(file),
        Err(err) => line(&format!("cannot open the log {}: {err}", path.display())),
    }
}

pub fn line(text: &str) {
    // Never panics: stderr may be a closed pipe, and a GUI process may have none at all.
    let _ = writeln!(std::io::stderr(), "{text}");
    if let Some(file) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        // SAFETY: no preconditions.
        let t = unsafe { GetLocalTime() };
        let _ = writeln!(
            file,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {text}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
        );
    }
    LINES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(text.to_string());
}

/// Everything logged so far, for a dialog's "details".
pub fn text() -> String {
    LINES.lock().unwrap_or_else(|e| e.into_inner()).join("\n")
}

macro_rules! log {
    ($($arg:tt)*) => {
        $crate::win::log::line(&format!($($arg)*))
    };
}
pub(crate) use log;
