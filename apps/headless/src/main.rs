//! pytty without a window, for a computer without a screen (ADR 0041). It has the workspace of the
//! native apps, and shows it on the web page and to the other pyttys of the user.

#[cfg(unix)]
mod run;

/// The log goes to stderr, which systemd keeps: warnings, or all with `PYTTY_LOG=debug`.
struct Logger;

impl log::Log for Logger {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        if record.level() <= log::max_level() && record.target().starts_with("pytty") {
            eprintln!("{}: {}", record.level(), record.args());
        }
    }
    fn flush(&self) {}
}

fn start_log() {
    let level = std::env::var("PYTTY_LOG").ok();
    let level = level.and_then(|level| level.parse().ok());
    if log::set_logger(&Logger).is_ok() {
        log::set_max_level(level.unwrap_or(log::LevelFilter::Warn));
    }
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    start_log();
    // `pytty-headless list` is the scripting CLI, as in the apps (docs/scripting.md).
    if let Some(code) = pytty_cli::run(std::env::args_os()) {
        return code;
    }
    run::run(std::env::args().skip(1))
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    start_log();
    eprintln!("pytty-headless is for Linux and macOS");
    std::process::ExitCode::FAILURE
}
