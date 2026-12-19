//! `pytty`: control the running pytty from scripts. See `docs/scripting.md`.

use std::process::ExitCode;

fn main() -> ExitCode {
    pytty_cli::run(std::env::args_os()).unwrap_or_else(pytty_cli::usage)
}
