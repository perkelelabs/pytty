//! Hand-designed C ABI for the Swift macOS frontend, over `pytty-core`'s `Workspace` and
//! `pytty-render`'s `Renderer`. `include/pytty.h` is generated from it by cbindgen.
//!
//! Rules:
//! - Only `extern "C"` functions, opaque handles (`PyTTYApp`, `PyTTYSurface`), plain
//!   `#[repr(C)]` data and C callbacks with a `userdata` pointer cross the boundary.
//! - Ids are the core's `u64`s; 0 means "none".
//! - Strings going in are NUL-terminated UTF-8 (or pointer + length where text may
//!   contain anything). Strings coming out are either valid only during a callback, or
//!   owned and released with `pytty_string_free`.
//! - `PyTTYApp` and everything taking it are main-thread only. The notify callback is the
//!   only thing called from other threads.
//! - A panic in an `extern "C"` function aborts instead of unwinding into Swift.
//!
//! macOS and iOS only: on other platforms the crate is empty, so `cargo check --workspace` works
//! everywhere (the Windows and Linux apps use pytty-core directly).
#![cfg(target_vendor = "apple")]

mod app;
mod config;
mod editors;
mod entries;
mod event;
mod features;
mod import;
mod input;
mod latency;
mod link_programs;
mod lists;
mod logging;
mod problems;
mod profiles;
mod read;
mod search;
mod shortcuts;
mod snapshot;
mod spaces;
mod surface;
mod tailnet;
mod update;
mod usb;

use std::ffi::{CStr, CString, c_char};
use std::sync::LazyLock;

pub use app::*;
pub use config::*;
pub use editors::*;
pub use entries::*;
pub use event::*;
pub use features::*;
pub use import::*;
pub use input::*;
pub use latency::*;
pub use link_programs::*;
pub use logging::*;
pub use problems::*;
pub use search::*;
pub use shortcuts::*;
pub use snapshot::*;
pub use spaces::*;
pub use surface::*;
pub use update::*;

/// Bumped on every breaking change to `pytty.h`; Swift checks it at startup.
pub const PYTTY_ABI_VERSION: u32 = 18;

/// The ABI version this library was built with, see `PYTTY_ABI_VERSION`.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_abi_version() -> u32 {
    PYTTY_ABI_VERSION
}

/// The version to show to people (`1.2.3`, `git-4ec246b4f4`) as a static NUL-terminated UTF-8
/// string. Never free it.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_version() -> *const c_char {
    static VERSION: LazyLock<CString> = LazyLock::new(|| c_string(pytty_version::VERSION));
    VERSION.as_ptr()
}

/// Frees a string returned as owned by this library. NULL is ignored.
///
/// # Safety
/// `s` must come from this library and not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_string_free(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: created by `CString::into_raw` in `owned_string`.
        drop(unsafe { CString::from_raw(s) });
    }
}

/// A C string for `s`; interior NULs (never valid terminal text) are dropped.
pub(crate) fn c_string(s: &str) -> CString {
    CString::new(s).unwrap_or_else(|_| CString::new(s.replace('\0', "")).unwrap_or_default())
}

pub(crate) fn owned_string(s: &str) -> *mut c_char {
    c_string(s).into_raw()
}

/// Reads a NUL-terminated UTF-8 argument; NULL and invalid UTF-8 read as `None`.
///
/// # Safety
/// `s` is NULL or a valid NUL-terminated string.
pub(crate) unsafe fn read_str<'a>(s: *const c_char) -> Option<&'a str> {
    if s.is_null() {
        return None;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { CStr::from_ptr(s) }.to_str().ok()
}

/// Reads `len` bytes of UTF-8 (lossy).
///
/// # Safety
/// `s` points to `len` readable bytes (or `len` is 0).
pub(crate) unsafe fn read_bytes(s: *const c_char, len: usize) -> String {
    if s.is_null() || len == 0 {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { std::slice::from_raw_parts(s.cast::<u8>(), len) };
    String::from_utf8_lossy(bytes).into_owned()
}

/// Hands `message` to the caller's `error` out-parameter (owned, `pytty_string_free`) and
/// returns false, for functions that report why they failed.
///
/// # Safety
/// `error` is NULL or valid for writing.
pub(crate) unsafe fn fail(error: *mut *mut c_char, message: &str) -> bool {
    if !error.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { *error = owned_string(message) };
    }
    false
}

/// Logs a failed core call; the C API reports failure as false / 0 / NULL.
pub(crate) fn log_err<T, E: std::fmt::Display>(what: &str, result: Result<T, E>) -> Option<T> {
    result.map_err(|err| log::error!("{what}: {err}")).ok()
}
