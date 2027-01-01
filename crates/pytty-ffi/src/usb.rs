//! The USB devices of the machines (docs/usb.md).

use std::ffi::{c_char, c_void};

use pytty_core::usb;

use crate::app::{PyTTYApp, SendPtr, app};
use crate::{c_string, read_str};

/// Gets the devices as JSON text (docs/usb.md), valid during the call. Runs on any thread.
pub type PyTTYUsbCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, devices: *const c_char)>;

/// Asks the connected machines for their USB devices, and calls `callback` one time. With a
/// `device` it first brings that to the machine `to`, or home when `to` is NULL.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); the strings are valid or NULL; `callback` can be
/// called with `userdata` from any thread at any time.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_usb_devices(
    app: *mut PyTTYApp,
    device: *const c_char,
    to: *const c_char,
    callback: PyTTYUsbCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else {
        return;
    };
    let text = |text| unsafe { read_str(text) }.map(str::to_owned);
    let (device, to) = (text(device), text(to));
    let machines: usb::Machines = (unsafe { self::app(app) }.ws.machine_connections())
        .filter(|(_, connection)| connection.is_connected())
        .map(|(name, connection)| (name.to_owned(), connection.clone()))
        .collect();
    let userdata = SendPtr(userdata);
    std::thread::spawn(move || {
        let devices = match device {
            Some(device) => usb::bring(&machines, &device, to.as_deref()),
            None => usb::look(&machines),
        };
        let text = c_string(&serde_json::to_string(&devices).unwrap_or_default());
        // SAFETY: guaranteed by the caller of `pytty_app_usb_devices`.
        unsafe { callback(userdata.get(), text.as_ptr()) };
    });
}
