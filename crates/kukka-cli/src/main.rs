//! `kukka`: control the running kukka from scripts. See `docs/scripting.md`.

use std::process::ExitCode;

fn main() -> ExitCode {
    kukka_cli::run(std::env::args_os()).unwrap_or_else(kukka_cli::usage)
}
