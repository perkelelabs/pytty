//! Everything that touches Win32. [`main`] parses the command line and installs or
//! uninstalls, quietly (`--quiet`: exit code and log only) or in a task dialog (`ui`).

mod fsops;
mod install;
mod log;
mod process;
mod reg;
mod shell;
mod ui;
mod uninstall;

use std::fmt;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::Result;
use clap::error::ErrorKind;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

use crate::cli::{Cli, Exit};
use crate::payload::Payload;
use crate::version::Change;
use install::{Installed, Plan, VERSION};
use log::log;

/// An error that ends setup with its own exit code (any other error is [`Exit::Failed`]).
#[derive(Debug)]
pub struct Coded {
    exit: Exit,
    message: String,
}

/// An error that ends setup with `exit`.
pub fn coded(exit: Exit, message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Coded {
        exit,
        message: message.into(),
    })
}

impl fmt::Display for Coded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Coded {}

pub fn exit_code(err: &anyhow::Error) -> Exit {
    err.chain()
        .find_map(|cause| cause.downcast_ref::<Coded>())
        .map_or(Exit::Failed, |coded| coded.exit)
}

/// How far a running install or uninstall is.
pub trait Report: Sync {
    fn step(&self, text: &str);
    /// 0 to 1.
    fn fraction(&self, done: f64);
}

/// `--quiet`: the steps go to the log.
struct Quiet;

impl Report for Quiet {
    fn step(&self, text: &str) {
        log!("{text}");
    }

    fn fraction(&self, _: f64) {}
}

pub fn main(blob: &'static [u8]) -> ExitCode {
    let mut cli = match Cli::parse_args(std::env::args_os()) {
        Ok(cli) => cli,
        Err(err) => return usage(&err),
    };
    // Relative paths mean the caller's folder, which setup then leaves: a working directory
    // inside the install folder would keep it from being renamed.
    for path in [&mut cli.dir, &mut cli.log].into_iter().flatten() {
        if let Ok(absolute) = std::path::absolute(&*path) {
            *path = absolute;
        }
    }
    let _ = std::env::set_current_dir(std::env::temp_dir());
    log::init(cli.log.as_deref());
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log!("internal error: {info}");
        default_hook(info);
    }));
    let exit = match run(&cli, blob) {
        Ok(exit) => exit,
        Err(err) => {
            log!("{err:#}");
            if !cli.quiet {
                ui::error(&format!("{err:#}"));
            }
            exit_code(&err)
        }
    };
    log!("exit code {}", exit as u8);
    ExitCode::from(exit as u8)
}

fn run(cli: &Cli, blob: &'static [u8]) -> Result<Exit> {
    if !single_instance() {
        return Err(coded(Exit::Busy, "Another kukka setup is running."));
    }
    let payload = Payload::parse(blob)?;
    if cli.uninstall || payload.is_empty() {
        uninstall(cli)
    } else {
        install(cli, payload)
    }
}

fn install(cli: &Cli, payload: Payload<'static>) -> Result<Exit> {
    let plan = Plan::new(cli.dir.as_deref(), cli.context_menu())?;
    log!("kukka-setup {VERSION}: {}", plan.describe());
    if !cli.quiet {
        return Ok(ui::install(payload, plan));
    }
    if plan.change == Change::Downgrade && !cli.allow_downgrade {
        let installed = plan.installed.as_ref().and_then(|i| i.version.as_deref());
        return Err(coded(
            Exit::Newer,
            format!(
                "kukka {} is installed, newer than this setup's {VERSION}: pass --allow-downgrade to replace it",
                installed.unwrap_or("?")
            ),
        ));
    }
    wait_until_closed(&plan.dirs(), cli)?;
    let _com = shell::Com::init()?;
    install::install(&payload, &plan, &Quiet)?;
    if cli.launch {
        shell::launch(&plan.app())?;
    }
    Ok(Exit::Ok)
}

fn uninstall(cli: &Cli) -> Result<Exit> {
    let Some(installed) = Installed::find() else {
        log!("kukka is not installed");
        if !cli.quiet {
            ui::not_installed();
        }
        return Ok(Exit::Ok);
    };
    log!(
        "kukka-setup {VERSION}: uninstalling kukka {} from {}",
        installed.version.as_deref().unwrap_or("?"),
        installed.dir.display()
    );
    if !cli.quiet {
        return Ok(ui::uninstall(installed));
    }
    wait_until_closed(&[installed.dir.as_path()], cli)?;
    uninstall::uninstall(&installed, &Quiet)?;
    Ok(Exit::Ok)
}

/// `--quiet` while kukka runs: close it when asked to, give it `--wait`, else fail with 4.
fn wait_until_closed(dirs: &[&Path], cli: &Cli) -> Result<()> {
    let running = process::running_in(dirs);
    if running.is_empty() {
        return Ok(());
    }
    log!("kukka is running: {}", process::describe(&running));
    if cli.close_running {
        log!("asked {} kukka windows to close", process::close(&running));
    }
    // Look again after each wait: a closing kukka can still start a ConPTY host.
    let deadline = Instant::now() + cli.wait();
    loop {
        let left = process::running_in(dirs);
        let time = deadline.saturating_duration_since(Instant::now());
        if left.is_empty() {
            return Ok(());
        }
        if time.is_zero() {
            return Err(install::in_use(&left));
        }
        process::wait(&left, time);
    }
}

/// One setup at a time (a second one would race the first's swap).
fn single_instance() -> bool {
    // SAFETY: the handle is deliberately kept open for the life of the process.
    match unsafe { CreateMutexW(None, false, w!(r"Local\kukka-setup")) } {
        // SAFETY: read right after the call that set it.
        Ok(_) => (unsafe { GetLastError() }) != ERROR_ALREADY_EXISTS,
        Err(_) => true,
    }
}

/// `--help`, `--version` and command-line errors: printed when someone can read them (a
/// redirect, or the console of the shell that started us), else shown in a dialog.
fn usage(err: &clap::Error) -> ExitCode {
    let exit = match err.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => Exit::Ok,
        _ => Exit::Usage,
    };
    // SAFETY: plain queries; attaching only affects this process.
    let redirected = unsafe { GetStdHandle(STD_ERROR_HANDLE) }.is_ok_and(|h| !h.is_invalid());
    if redirected || unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok() {
        let _ = err.print();
    } else {
        ui::message(&err.render().to_string());
    }
    ExitCode::from(exit as u8)
}
