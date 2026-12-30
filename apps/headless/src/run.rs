use std::io::{ErrorKind, Read as _};
use std::os::fd::IntoRawFd as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};

use pytty_core::{Notify, Workspace, WorkspaceEvent};
use pytty_web::{Options, Web};

const HELP: &str = "pytty-headless: pytty without a window, for a server

  pytty-headless [--port <port>] [--page <folder>] [--anyone]

It reads the same config.toml as the apps: [web] turns on the web page, [cluster] the other
pyttys of the user. The options turn on the page too:

  --port <port>     The port of the page, in the place of [web] port.
  --page <folder>   The files of the page, in the place of those that are installed.
  --anyone          No login: each program and user of this computer gets in. For tests.

With another command it controls the pytty that runs: pytty-headless help";

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        headless: true,
        ..Options::default()
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--port" => options.port = Some(value()?.parse().map_err(|_| "not a port")?),
            "--page" => {
                let page = PathBuf::from(value()?);
                if !pytty_web::is_page(&page) {
                    return Err(format!("no page in {}", page.display()));
                }
                options.page = Some(page);
            }
            "--anyone" => options.anyone = true,
            _ => return Err(HELP.into()),
        }
        options.on = true;
    }
    Ok(options)
}

/// The write end of the pipe that a signal writes to.
static SIGNALS: AtomicI32 = AtomicI32::new(-1);

extern "C" fn signalled(_: libc::c_int) {
    let fd = SIGNALS.load(Ordering::Relaxed);
    // SAFETY: `write` is allowed in a signal handler, and the byte lives as long as the call.
    unsafe { libc::write(fd, b"x".as_ptr().cast(), 1) };
}

/// Sets `ended` and wakes the main loop when systemd or the user ends the program. A blocked
/// signal would stay blocked in the programs of the panes, so there is a handler and a pipe.
fn on_signals(ended: Arc<AtomicBool>, wake: SyncSender<()>) -> std::io::Result<()> {
    let (mut reader, writer) = std::io::pipe()?;
    SIGNALS.store(writer.into_raw_fd(), Ordering::Relaxed);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let handler = signalled as extern "C" fn(libc::c_int);
        // SAFETY: the handler only calls `write`.
        unsafe { libc::signal(signal, handler as libc::sighandler_t) };
    }
    std::thread::spawn(move || {
        let mut byte = [0];
        if reader.read_exact(&mut byte).is_ok() {
            ended.store(true, Ordering::Release);
            let _ = wake.try_send(());
        }
    });
    Ok(())
}

pub fn run(args: impl Iterator<Item = String>) -> ExitCode {
    let options = match options(args) {
        Ok(options) => options,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(2);
        }
    };
    let ended = Arc::new(AtomicBool::new(false));
    // One place: a wake that waits is enough for all that came since.
    let (wake, woken) = sync_channel(1);
    if let Err(err) = on_signals(ended.clone(), wake.clone()) {
        eprintln!("signals: {err}");
        return ExitCode::FAILURE;
    }
    let notifier = move |_: Notify| {
        let _ = wake.try_send(());
    };
    let (mut ws, problems) = Workspace::load(None, Arc::new(notifier));
    for problem in problems {
        eprintln!("config: {problem}");
    }
    // Two programs with one state directory would take the tabs from each other.
    let ipc = match pytty_ipc::Server::start(&mut ws) {
        Ok(ipc) => Some(ipc),
        Err(err) if err.kind() == ErrorKind::AddrInUse => {
            eprintln!("another pytty runs on this computer already");
            return ExitCode::FAILURE;
        }
        Err(err) => {
            log::warn!("scripting socket: {err}");
            None
        }
    };
    ws.set_shows_spaces(true);
    ws.set_windows_unseen();
    ws.set_shows_machines(true);
    if let Some(daemon) = Workspace::find_process_daemon() {
        ws.enable_process_daemon(daemon);
    }
    ws.enable_local_tyttyy();
    if let Err(err) = ws.restore_on_launch() {
        log::warn!("the last session did not come back: {err}");
    }
    open_window(&mut ws);
    if let Err(err) = ws.finish_startup() {
        log::warn!("startup command: {err}");
    }
    let mut web = Web::new(options);
    let mut address = None;
    'running: while !ended.load(Ordering::Acquire) {
        if let Some(ipc) = &ipc {
            ipc.process(&mut ws);
        }
        loop {
            let events = web.poll(&mut ws);
            if events.is_empty() {
                break;
            }
            for event in events {
                match event {
                    WorkspaceEvent::Quit => break 'running,
                    WorkspaceEvent::ConfigFailed(problem) => eprintln!("config: {problem}"),
                    WorkspaceEvent::WindowClosed(_) => open_window(&mut ws),
                    _ => {}
                }
            }
        }
        if web.address() != address {
            address = web.address();
            let text = address.as_deref().unwrap_or("off");
            println!("web page: {text}");
        }
        if woken.recv().is_err() {
            break;
        }
    }
    web.stop(&mut ws);
    match ws.save_on_quit() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("the session is not saved: {err}");
            ExitCode::FAILURE
        }
    }
}

/// The tabs are in a window, also when nobody sees it: there is always one.
fn open_window(ws: &mut Workspace) {
    if ws.windows().is_empty()
        && let Err(err) = ws.open_window(None)
    {
        log::warn!("no terminal: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_turn_on_the_page() {
        let parse = |args: &str| options(args.split_whitespace().map(str::to_owned));
        assert!(!parse("").unwrap().on, "the config decides");
        let tests = parse("--anyone --port 8790").unwrap();
        assert!(tests.on && tests.anyone && tests.port == Some(8790));
        for bad in ["--port", "--port x", "--page /none", "--owner me"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
