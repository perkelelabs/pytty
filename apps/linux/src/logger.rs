//! `KUKKA_LOG=error|warn|info|debug|trace`: kukka's own `log` records go to stderr, one line
//! each. Unset, empty or `off`: no logger, and the `log` macros cost nothing.

use std::fmt;
use std::io::Write;
use std::time::{Duration, Instant};

use log::{Level, LevelFilter, Log, Metadata, Record};

/// Installs the logger `KUKKA_LOG` asks for. An unknown level is reported and logs nothing.
pub fn init() {
    let value = std::env::var("KUKKA_LOG").unwrap_or_default();
    let level = match parse_level(&value) {
        Ok(level) => level,
        Err(_) => {
            eprintln!("kukka: KUKKA_LOG={value:?} is not error, warn, info, debug or trace");
            return;
        }
    };
    if level == LevelFilter::Off {
        return;
    }
    let logger = Box::leak(Box::new(StderrLogger {
        level,
        start: Instant::now(),
    }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }
}

/// The level `KUKKA_LOG` names, in any case; empty is `Off`.
fn parse_level(value: &str) -> Result<LevelFilter, log::ParseLevelError> {
    if value.is_empty() {
        return Ok(LevelFilter::Off);
    }
    value.parse()
}

/// Records of kukka's crates (`kukka_render::...`, `kukka_linux::...`): wgpu and naga write
/// too many at debug.
fn shows(target: &str) -> bool {
    target.starts_with("kukka")
}

/// `kukka <seconds since start> <LEVEL> <target>: <message>`
fn line(elapsed: Duration, level: Level, target: &str, message: &fmt::Arguments) -> String {
    format!(
        "kukka {:.3} {level:<5} {target}: {message}\n",
        elapsed.as_secs_f64()
    )
}

struct StderrLogger {
    level: LevelFilter,
    start: Instant,
}

impl Log for StderrLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level && shows(metadata.target())
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let text = line(
                self.start.elapsed(),
                record.level(),
                record.target(),
                record.args(),
            );
            // One write per line, so lines of different threads do not mix.
            let _ = std::io::stderr().lock().write_all(text.as_bytes());
        }
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_five_levels_in_any_case() {
        assert_eq!(parse_level("error"), Ok(LevelFilter::Error));
        assert_eq!(parse_level("warn"), Ok(LevelFilter::Warn));
        assert_eq!(parse_level("Info"), Ok(LevelFilter::Info));
        assert_eq!(parse_level("DEBUG"), Ok(LevelFilter::Debug));
        assert_eq!(parse_level("trace"), Ok(LevelFilter::Trace));
    }

    #[test]
    fn empty_and_off_turn_the_log_off() {
        assert_eq!(parse_level(""), Ok(LevelFilter::Off));
        assert_eq!(parse_level("off"), Ok(LevelFilter::Off));
    }

    #[test]
    fn rejects_an_unknown_level() {
        assert!(parse_level("verbose").is_err());
        assert!(parse_level("1").is_err());
    }

    #[test]
    fn shows_only_the_records_of_kukka_crates() {
        assert!(shows("kukka_render::backend::wgpu::dmabuf::pool"));
        assert!(shows("kukka_linux::ui::terminal"));
        assert!(shows("kukka"));
        assert!(!shows("wgpu_core::device"));
        assert!(!shows("naga::front"));
        assert!(!shows(""));
    }

    #[test]
    fn formats_a_line_with_milliseconds_and_a_newline() {
        let text = line(
            Duration::from_millis(12_345),
            Level::Debug,
            "kukka_linux::ui::terminal",
            &format_args!("trim timer fires"),
        );
        assert_eq!(
            text,
            "kukka 12.345 DEBUG kukka_linux::ui::terminal: trim timer fires\n"
        );
    }

    #[test]
    fn pads_the_level_so_the_targets_line_up() {
        let at = |level| line(Duration::ZERO, level, "kukka", &format_args!("x"));
        assert_eq!(at(Level::Info), "kukka 0.000 INFO  kukka: x\n");
        assert_eq!(at(Level::Error), "kukka 0.000 ERROR kukka: x\n");
    }
}
