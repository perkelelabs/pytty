//! Relaunch to Update on Linux (docs/linux.md "Relaunch to Update"). The core saves the
//! session as for a quit, with the restart flag. After `ui::run()` returned, the process
//! starts the installed build:
//!
//! - Native: an `execv` of the start path with the first arguments. The PID, and with it the
//!   systemd unit of a D-Bus activated app, stays.
//! - Flatpak: the `Spawn` of the portal `org.freedesktop.portal.Flatpak` with the flag
//!   "latest version". The new instance is a new sandbox of the installed deployment and
//!   lives on after this process.
//!
//! `KUKKA_RESTARTED=1` tells the new instance that it follows a relaunch: an instance in
//! service mode then opens its windows without an `Activate`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use gtk::prelude::*;
use gtk::{gio, glib};

/// The variable of the instance that follows a relaunch.
const RESTARTED: &str = "KUKKA_RESTARTED";
/// Variables of a scripted run that the new Flatpak instance gets too: the portal starts it
/// with the environment of the app, not with that of this process.
const PASSED: &[&str] = &["KUKKA_DEBUG_SCRIPT", "KUKKA_SCREENSHOT", "KUKKA_LOG"];
/// The portal flag of `Spawn`: run the latest installed version of the app.
const SPAWN_LATEST_VERSION: u32 = 2;

/// How this process started.
struct Start {
    /// `current_exe()` at the start: later the link says "(deleted)" when a package
    /// replaced the file.
    exe: Option<PathBuf>,
    args: Vec<OsString>,
    restarted: bool,
}

static START: OnceLock<Start> = OnceLock::new();
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Keeps the start path and the arguments, and takes `KUKKA_RESTARTED` out of the
/// environment, so that the programs in the panes do not get it. Call it first in
/// `ui::run`, before any thread starts.
pub fn capture() {
    let restarted = std::env::var_os(RESTARTED).is_some();
    if restarted {
        // SAFETY: no other thread runs yet: GTK and the workspace start after this.
        unsafe { std::env::remove_var(RESTARTED) };
        reap_inherited_children();
    }
    let _ = START.set(Start {
        exe: std::env::current_exe().ok(),
        args: std::env::args_os().collect(),
        restarted,
    });
}

/// After the `execv` of a relaunch this process is still the parent of the children of the
/// old image: without the daemon the shells, which end after the shutdown hung them up, and
/// a daemon that the old image started. Nothing in the new image waits for them, so a
/// thread for each reaps it when it ends; else it stays a zombie process. Call it before
/// this image starts a child of its own.
fn reap_inherited_children() {
    let pid = std::process::id();
    let children = std::fs::read_to_string(format!("/proc/self/task/{pid}/children"));
    for child in children.iter().flat_map(|text| text.split_whitespace()) {
        let Ok(child) = child.parse::<libc::pid_t>() else {
            continue;
        };
        let reap = move || {
            // SAFETY: a wait for one child of this process; no status is read.
            unsafe { libc::waitpid(child, std::ptr::null_mut(), 0) };
        };
        let thread = std::thread::Builder::new()
            .name("kukka-inherited".into())
            .stack_size(64 * 1024)
            .spawn(reap);
        if let Err(err) = thread {
            log::warn!("relaunch: child {child} of the old build is not reaped: {err}");
        }
    }
}

/// This launch follows Relaunch to Update.
pub fn restarted() -> bool {
    START.get().is_some_and(|start| start.restarted)
}

/// The quit is Relaunch to Update: start the installed build after `ui::run()` returned.
pub fn request() {
    REQUESTED.store(true, Ordering::SeqCst);
}

/// After `ui::run()` returned: starts the installed build when the quit was Relaunch to
/// Update. Native, it does not return when the `execv` works. An error: the new build did
/// not start. The session file has the restart, so a start by hand restores all of it.
pub fn start_new_build() -> Result<(), String> {
    if !REQUESTED.load(Ordering::SeqCst) {
        return Ok(());
    }
    let Some(start) = START.get() else {
        return Err("no start path".to_owned());
    };
    if super::host::in_flatpak() {
        let pid = spawn_latest().map_err(|err| format!("the portal Spawn: {err}"))?;
        log::info!("relaunch: the portal started the installed build ({pid})");
        return Ok(());
    }
    let exe = start.exe.as_ref().ok_or("the path of kukka is not known")?;
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(exe);
    if let Some((first, rest)) = start.args.split_first() {
        command.arg0(first).args(rest);
    }
    let err = command.env(RESTARTED, "1").exec();
    Err(format!("{}: {err}", exe.display()))
}

/// The `Spawn` of the Flatpak portal; the PID of the new instance.
fn spawn_latest() -> Result<u32, glib::Error> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let mut envs: HashMap<String, String> = PASSED
        .iter()
        .filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?)))
        .collect();
    envs.insert(RESTARTED.to_owned(), "1".to_owned());
    // `ay` values are strings with a final NUL, which the text form `b'...'` gives.
    let text = format!(
        "(b'/', [b'kukka'], @a{{uh}} {{}}, {}, uint32 {SPAWN_LATEST_VERSION}, @a{{sv}} {{}})",
        envs.to_variant().print(true)
    );
    let parameters = glib::Variant::parse(None, &text)?;
    let reply = bus.call_sync(
        Some("org.freedesktop.portal.Flatpak"),
        "/org/freedesktop/portal/Flatpak",
        "org.freedesktop.portal.Flatpak",
        "Spawn",
        Some(&parameters),
        Some(glib::VariantTy::new("(u)").expect("a valid type")),
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    )?;
    Ok(reply.child_get::<u32>(0))
}
