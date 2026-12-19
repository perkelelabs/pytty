//! Importing iTerm2's profiles and settings into the config file (docs/core-api.md,
//! "Importing from iTerm2"): plan first (reads only), show it, then apply.

use std::ffi::{CString, c_char, c_void};

use pytty_core::import::iterm2;

use crate::app::{PyTTYApp, app};
use crate::{c_string, fail};

/// iTerm2's settings: those in the user's Library, or with `PYTTY_ITERM2_DIR` set (tests)
/// `com.googlecode.iterm2.plist` and `DynamicProfiles/` in that directory instead.
fn sources() -> iterm2::Sources {
    let Some(dir) = std::env::var_os("PYTTY_ITERM2_DIR").map(std::path::PathBuf::from) else {
        return iterm2::Sources::detect();
    };
    iterm2::Sources {
        plist: Some(dir.join("com.googlecode.iterm2.plist")).filter(|p| p.is_file()),
        dynamic_profiles: Some(dir.join("DynamicProfiles")).filter(|p| p.is_dir()),
    }
}

/// Whether iTerm2's settings exist on this Mac (offer the import).
#[unsafe(no_mangle)]
pub extern "C" fn pytty_iterm2_available() -> bool {
    !sources().is_empty()
}

/// A setting the import leaves out. Strings valid during the callback.
#[repr(C)]
pub struct PyTTYImportSkipped {
    /// The iTerm2 profile, NULL for global settings.
    pub profile: *const c_char,
    pub setting: *const c_char,
    pub reason: *const c_char,
}

/// What importing would change. Strings and arrays valid during the callback.
#[repr(C)]
pub struct PyTTYImportPlan {
    /// Imported profile names, one per line.
    pub profiles: *const c_char,
    pub profile_count: usize,
    pub triggers: usize,
    pub link_rules: usize,
    /// Unified diff of the config file plus the colour scheme files to be written.
    pub diff: *const c_char,
    pub skipped: *const PyTTYImportSkipped,
    pub skipped_count: usize,
}

pub type PyTTYImportPlanCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, plan: *const PyTTYImportPlan)>;

/// Plans importing iTerm2's settings into the config file without writing anything, calls
/// `callback` with the plan and keeps it for `pytty_app_import_iterm2_apply`. False with
/// `error` set (owned) when there is nothing to import or it cannot be read.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid; `error` is NULL or
/// valid for writing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_import_iterm2_plan(
    app: *mut PyTTYApp,
    callback: PyTTYImportPlanCallback,
    userdata: *mut c_void,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(config_path) = app.ws.config_path() else {
        // SAFETY: guaranteed by the caller.
        return unsafe { fail(error, "pytty has no config file to import into") };
    };
    let plan = match iterm2::plan(&sources(), config_path) {
        Ok(plan) => plan,
        // SAFETY: guaranteed by the caller.
        Err(err) => return unsafe { fail(error, &err.to_string()) },
    };
    if let Some(callback) = callback {
        let strings: Vec<[Option<CString>; 3]> = plan
            .skipped
            .iter()
            .map(|s| {
                [
                    s.profile.as_deref().map(c_string),
                    Some(c_string(&s.setting)),
                    Some(c_string(&s.reason)),
                ]
            })
            .collect();
        let ptr = |s: &Option<CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        let skipped: Vec<PyTTYImportSkipped> = strings
            .iter()
            .map(|[profile, setting, reason]| PyTTYImportSkipped {
                profile: ptr(profile),
                setting: ptr(setting),
                reason: ptr(reason),
            })
            .collect();
        let profiles = c_string(&plan.profiles.join("\n"));
        let diff = c_string(&plan.diff());
        let c = PyTTYImportPlan {
            profiles: profiles.as_ptr(),
            profile_count: plan.profiles.len(),
            triggers: plan.triggers,
            link_rules: plan.link_rules,
            diff: diff.as_ptr(),
            skipped: skipped.as_ptr(),
            skipped_count: skipped.len(),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
    app.import_plan = Some(plan);
    true
}

/// Writes the planned import (colour schemes and the config file); the config watcher
/// reloads it and `CONFIG_RELOADED` follows. False with `error` set (owned) without a plan
/// or when writing fails.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `error` is NULL or valid for writing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_import_iterm2_apply(
    app: *mut PyTTYApp,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(plan) = app.import_plan.take() else {
        // SAFETY: guaranteed by the caller.
        return unsafe { fail(error, "no import planned") };
    };
    match plan.apply() {
        Ok(_) => true,
        // SAFETY: guaranteed by the caller.
        Err(err) => unsafe { fail(error, &err.to_string()) },
    }
}
