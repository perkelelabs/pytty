//! "Relaunch to Update": the notice of a newer installed build. The core watches the
//! installed files, decides if the build is newer and writes the texts
//! (`pytty_core::update`), so every frontend shows the same.

use std::ffi::{c_char, c_void};

use pytty_core::WindowId;
use pytty_core::update::UpdateNotice;

use crate::app::{PyTTYApp, app};
use crate::c_string;

/// The banner row of a newer installed build. Strings valid during the callback; an empty
/// string means "none".
#[repr(C)]
pub struct PyTTYUpdateNotice {
    /// The text of the row, such as "New version v0.4.0 is installed. Relaunch to update.
    /// Programs in the panes keep running."
    pub text: *const c_char,
    /// The version of the installed build; empty for a build without a version.
    pub version: *const c_char,
    /// The label of the button that runs `relaunch_to_update`: "Relaunch to Update".
    pub relaunch_label: *const c_char,
    /// The label of the button that calls `pytty_app_dismiss_update_notice`: "Dismiss".
    pub dismiss_label: *const c_char,
    /// The label of the check box next to Dismiss: "Do not show again for this version".
    pub decline_label: *const c_char,
}

pub type PyTTYUpdateNoticeCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, notice: *const PyTTYUpdateNotice)>;

/// Starts to look for a newer installed build of pytty, one time each minute, on a thread of
/// the core. Call it one time after `pytty_app_new`. A newer build gives
/// `PYTTY_EVENT_KIND_UPDATE_INSTALLED`. In the macOS bundle the core reads
/// `Contents/Resources/build-info`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_watch_installed_build(app: *mut PyTTYApp) {
    let app = unsafe { self::app(app) };
    app.ws.watch_installed_build(pytty_version::VERSION);
}

/// Looks for a newer installed build now, without the wait for the files to stay the same.
/// Call it when the app becomes active. The result comes as
/// `PYTTY_EVENT_KIND_UPDATE_INSTALLED`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_check_installed_build(app: *mut PyTTYApp) {
    let app = unsafe { self::app(app) };
    app.ws.check_installed_build();
}

/// Calls `callback` once with the banner row of a newer installed build, for every
/// terminal window (the hotkey window too); not at all when there is no row: hide it then.
/// Call it after `PYTTY_EVENT_KIND_UPDATE_INSTALLED` and after
/// `pytty_app_dismiss_update_notice`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_update_notice(
    app: *mut PyTTYApp,
    callback: PyTTYUpdateNoticeCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let Some(notice) = app.ws.update_notice() else {
        return;
    };
    let text = c_string(&notice.text);
    let version = c_string(notice.version.as_deref().unwrap_or_default());
    let relaunch = c_string(UpdateNotice::RELAUNCH);
    let dismiss = c_string(UpdateNotice::DISMISS);
    let decline = c_string(UpdateNotice::DECLINE);
    let c = PyTTYUpdateNotice {
        text: text.as_ptr(),
        version: version.as_ptr(),
        relaunch_label: relaunch.as_ptr(),
        dismiss_label: dismiss.as_ptr(),
        decline_label: decline.as_ptr(),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// "Dismiss" of the row: it goes from every window for this run. With `never_again` (the
/// check box is on) the build is saved as declined, and its row never comes again; the row
/// of the next build does. Hide the row of each window after the call.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_dismiss_update_notice(app: *mut PyTTYApp, never_again: bool) {
    let app = unsafe { self::app(app) };
    app.ws.dismiss_update_notice(never_again);
}

/// A newer build is installed, also after a dismiss of its row: the menu item Relaunch to
/// Update (`relaunch_to_update`) is available.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_update_waits(app: *mut PyTTYApp) -> bool {
    let app = unsafe { self::app(app) };
    app.ws.update_waits()
}

/// The quit that comes is Relaunch to Update (`relaunch_to_update`). Read it after the
/// normal shutdown (`pytty_app_save_on_quit`): when true, start the installed build. On
/// macOS: a helper that waits until this process is gone and opens the bundle.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_restarting(app: *mut PyTTYApp) -> bool {
    let app = unsafe { self::app(app) };
    app.ws.restarting()
}

/// This launch follows Relaunch to Update: the restore put back the windows with their last
/// frames, also with `[restore] enabled` off.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_restarted(app: *mut PyTTYApp) -> bool {
    let app = unsafe { self::app(app) };
    app.ws.restarted()
}

/// Call it when the hotkey window shows (`true`) and hides. A restart saves it, so that the
/// hotkey window shows again after the restart (`pytty_app_hotkey_was_shown`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_hotkey_window_shown(app: *mut PyTTYApp, shown: bool) {
    let app = unsafe { self::app(app) };
    app.ws.set_hotkey_window_shown(shown);
}

/// The hotkey window of the restart while it waits for the hotkey; 0: none. Events can name
/// it before the frontend has it (`ACTIVATE_WINDOW` after a click on a notification of one
/// of its programs): show it as the hotkey does, with `pytty_app_open_hotkey_window`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_waiting_hotkey_window(app: *mut PyTTYApp) -> u64 {
    let app = unsafe { self::app(app) };
    app.ws.waiting_hotkey_window().map_or(0, WindowId::get)
}

/// After the restore of a restart: the hotkey window of the restart waits with its programs,
/// and was on the screen. Show it as the hotkey does: `pytty_app_open_hotkey_window` gives
/// that window, with its `WINDOW_OPENED`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_hotkey_was_shown(app: *mut PyTTYApp) -> bool {
    let app = unsafe { self::app(app) };
    app.ws.hotkey_was_shown()
}
