//! The core's log, handed to the frontend: it owns the platform's log (the unified log on
//! macOS), so what the core and the renderer report is found with the frontend's own entries.

use std::ffi::{CString, c_char};
use std::sync::OnceLock;

/// Receives one log entry. `level`: 1 error, 2 warning, 3 info, 4 debug. `target` (the
/// module that logged) and `message` are NUL-terminated UTF-8, valid only during the call.
/// Called on any thread.
pub type KukkaLogSink = extern "C" fn(level: u8, target: *const c_char, message: *const c_char);

struct Forward(KukkaLogSink);

static LOGGER: OnceLock<Forward> = OnceLock::new();

impl log::Log for Forward {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            log::Level::Error => 1,
            log::Level::Warn => 2,
            log::Level::Info => 3,
            log::Level::Debug | log::Level::Trace => 4,
        };
        (self.0)(
            level,
            c_string(record.target()).as_ptr(),
            c_string(&record.args().to_string()).as_ptr(),
        );
    }

    fn flush(&self) {}
}

/// `text` without its NUL bytes, which a C string cannot carry.
fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

/// Sends everything the core, the renderer and this library log to `sink` from now on:
/// errors, warnings and info, and debug entries too with `debug`. Call once, before
/// `kukka_app_new`; later calls change nothing. Without it the entries go nowhere.
#[unsafe(no_mangle)]
pub extern "C" fn kukka_log_install(sink: KukkaLogSink, debug: bool) {
    let logger = LOGGER.get_or_init(|| Forward(sink));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(if debug {
            log::LevelFilter::Debug
        } else {
            log::LevelFilter::Info
        });
    }
}
