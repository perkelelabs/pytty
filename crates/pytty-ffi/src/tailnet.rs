//! An app that is a device of the tailnet itself (the iPhone app) and has a virtual machine
//! for its terminals: the core gets its connections and its machine from the app.

use std::ffi::{c_char, c_int};
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::os::fd::{FromRawFd as _, OwnedFd};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use pytty_core::OwnMachine;
use pytty_core::cluster::{ClusterSetup, Gate};
use pytty_pty::tyttyy::PortForward;

use crate::app::{PyTTYApp, app};
use crate::read_str;

/// Connects to `address` ("host:port", valid during the call) and returns a socket that the
/// core closes, or the negative number of the error (-1 when it is not known). Blocks for
/// `timeout_ms` at most. Runs on any thread.
pub type PyTTYDialer =
    Option<unsafe extern "C" fn(address: *const c_char, timeout_ms: c_int) -> c_int>;

static DIALER: OnceLock<unsafe extern "C" fn(*const c_char, c_int) -> c_int> = OnceLock::new();

/// Makes all connections to other machines (the transport "tcp" of `[[hosts]]`, the other
/// pyttys) with `dialer`. Call it one time, before `pytty_app_new`.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_set_dialer(dialer: PyTTYDialer) {
    if let Some(dialer) = dialer
        && DIALER.set(dialer).is_ok()
    {
        pytty_pty::dial::set_dialer(dial);
    }
}

fn dial(address: &str, timeout: Duration) -> io::Result<OwnedFd> {
    let dialer = DIALER.get().ok_or(io::ErrorKind::NotConnected)?;
    let address = crate::c_string(address);
    let timeout = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
    // SAFETY: a function of the app that takes these, and gives a descriptor that it leaves.
    let fd = unsafe { dialer(address.as_ptr(), timeout) };
    match fd {
        0.. => {}
        -1 => return Err(io::ErrorKind::NotConnected.into()),
        _ => return Err(io::Error::from_raw_os_error(-fd)),
    }
    // SAFETY: the dialer gave it to us.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The app cannot start programs: its terminals are those of the `[[hosts]]` entry `host`,
/// which the lists show as `name` in place of this computer (`Workspace::set_own_machine`).
/// Call it before `pytty_app_set_shows_machines`, and again when the name changes.
/// `pytty_app_machines` then gives this machine also when no window is open (window 0).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); the strings are valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_own_machine(
    app: *mut PyTTYApp,
    host: *const c_char,
    name: *const c_char,
) {
    let (host, name) = unsafe { (read_str(host), read_str(name)) };
    let own = host.zip(name).map(|(host, name)| OwnMachine {
        host: host.to_owned(),
        name: name.to_owned(),
    });
    unsafe { self::app(app) }.ws.set_own_machine(own);
}

/// The app is in the network (again): connects to the machines that do not answer now, not at
/// the next attempt.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_reconnect_machines(app: *mut PyTTYApp) {
    unsafe { self::app(app) }.ws.reconnect_machines();
}

/// Opens `port` of the machine of `pane` on the loopback here, for the link of a server that a
/// program started there, until `pytty_app_close_ports`. Returns the port here, which is the
/// same when it is free; 0 when the pane is on this computer, and -1 when it cannot be opened.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_open_port(app: *mut PyTTYApp, pane: u64, port: u16) -> i32 {
    let app = unsafe { self::app(app) };
    let conn = match app.ws.machine_connection(crate::app::pane(pane)) {
        None => return 0,
        Some(Err(err)) => {
            log::warn!("a port of a machine: {err}");
            return -1;
        }
        Some(Ok(conn)) => conn,
    };
    let host = conn.host().to_owned();
    if let Some((_, _, forward)) = app.forwards.iter().find(|f| f.0 == host && f.1 == port) {
        return forward.port().into();
    }
    match PortForward::start(conn, port) {
        Ok(forward) => {
            let here = forward.port();
            app.forwards.push((host, port, forward));
            here.into()
        }
        Err(err) => {
            log::warn!("port {port} of {host}: {err}");
            -1
        }
    }
}

/// Ends what `pytty_app_open_port` opened.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_close_ports(app: *mut PyTTYApp) {
    unsafe { self::app(app) }.forwards.clear();
}

/// The app checks the devices itself, before `pytty_app_cluster_accept`, and `[cluster]` does
/// not listen.
struct AppGate;

impl Gate for AppGate {
    fn admit(&self, _: &TcpStream, _: &str) -> io::Result<SocketAddr> {
        Err(io::ErrorKind::PermissionDenied.into())
    }

    fn trusts(&self, _: SocketAddr, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }

    fn login(&self) -> io::Result<String> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn address(&self) -> Option<String> {
        None
    }
}

/// The members of `[cluster]` (docs/cluster.md) connect through the app: with the dialer of
/// `pytty_set_dialer`, which must reach only devices of the user, and with
/// `pytty_app_cluster_accept`. Call it one time, before `pytty_app_restore_on_launch`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_cluster_through_app(app: *mut PyTTYApp) {
    unsafe { self::app(app) }
        .ws
        .set_cluster_setup(ClusterSetup {
            listen: None,
            gate: Arc::new(AppGate),
            dial: Some(Arc::new(|address: &str, timeout| {
                pytty_pty::dial::dial(address, timeout).map(TcpStream::from)
            })),
            dir: None,
        });
}

/// What the app knows about the tailnet now: the name and the address of this device, and the
/// addresses of the other devices of the user, one a line. NULL: not known.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); the strings are valid or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_cluster_found(
    app: *mut PyTTYApp,
    name: *const c_char,
    address: *const c_char,
    peers: *const c_char,
) {
    let text = |text| unsafe { read_str(text) }.map(str::to_owned);
    let (name, address) = (text(name), text(address));
    let peers = text(peers).unwrap_or_default();
    let peers = peers.lines().map(str::to_owned).collect();
    unsafe { self::app(app) }
        .ws
        .set_cluster_found(name, address, peers);
}

/// Another member connected. The app has checked that the device belongs to the user. Takes
/// the socket `fd`; `address` is the IP of the device.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `fd` is a connected stream socket that nothing
/// else uses; `address` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_cluster_accept(
    app: *mut PyTTYApp,
    fd: c_int,
    address: *const c_char,
) {
    // SAFETY: the caller gives it to us.
    let stream = TcpStream::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let Some(address) = (unsafe { read_str(address) }) else {
        return;
    };
    unsafe { self::app(app) }
        .ws
        .cluster_accept(stream, address.to_owned());
}

/// Whether the list of devices (docs/cluster.md) has this device, for a switch. `name` and `id`
/// as in `pytty_device_allowed`.
///
/// # Safety
/// The strings are valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_device_is_listed(name: *const c_char, id: *const c_char) -> bool {
    let (Some(name), Some(id)) = (unsafe { (read_str(name), read_str(id)) }) else {
        return false;
    };
    pytty_pty::devices::is_listed(name, id)
}

/// Puts a device into the list, or takes it out. `false`: the list could not be written, and the
/// log has the reason.
///
/// # Safety
/// The strings are valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_device_set_listed(
    name: *const c_char,
    id: *const c_char,
    listed: bool,
) -> bool {
    let (Some(name), Some(id)) = (unsafe { (read_str(name), read_str(id)) }) else {
        return false;
    };
    crate::log_err(
        "list of devices",
        pytty_pty::devices::set_listed(name, id, listed),
    )
    .is_some()
}

/// Whether the device of an incoming connection is in the list of devices (docs/cluster.md): 1
/// or 0, and the log has the reason. The app has checked the user before. `name` is the full
/// name in the tailnet and `id` the stable id, both from Tailscale. `again` is not 0 for a
/// connection that is open, which the app must check at least every 20 s. Any thread; it can
/// wait for a second.
///
/// # Safety
/// The strings are valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_device_allowed(
    name: *const c_char,
    id: *const c_char,
    again: c_int,
) -> c_int {
    let (Some(name), Some(id)) = (unsafe { (read_str(name), read_str(id)) }) else {
        return 0;
    };
    let checked = match again {
        0 => pytty_pty::devices::check(name, id),
        _ => pytty_pty::devices::check_again(name, id),
    };
    if let Err(err) = &checked {
        log::warn!("tailnet: {err}");
    }
    checked.is_ok().into()
}
