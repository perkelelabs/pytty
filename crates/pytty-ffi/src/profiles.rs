//! Profiles for a settings window: the list, the fields of one profile as config options,
//! name checks, and create, duplicate, rename, delete and the `when` rules. The fields are
//! written with `pytty_app_set_config` and the keys of `pytty_app_profile_options`.

use std::ffi::{CString, c_char, c_void};

use pytty_core::config::{PROFILES_DESCRIPTION, ProfileRule};

use crate::app::{PyTTYApp, app};
use crate::config::{PyTTYConfigOptionCallback, send_option};
use crate::{c_string, log_err, owned_string, read_str};

/// One profile of the config. Strings valid during the callback.
#[repr(C)]
pub struct PyTTYProfile {
    pub name: *const c_char,
    /// What uses the profile ("Default profile, hotkey window"); empty when only the menus
    /// and the command palette can use it.
    pub summary: *const c_char,
}

pub type PyTTYProfileCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, profile: *const PyTTYProfile)>;

/// One rule of a profile's `when` list: NULL for a field that the rule does not set.
#[repr(C)]
pub struct PyTTYProfileRule {
    pub host: *const c_char,
    pub user: *const c_char,
    pub cwd: *const c_char,
    pub command: *const c_char,
}

pub type PyTTYProfileRuleCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, rule: *const PyTTYProfileRule)>;

/// What a profile is and where pytty uses one, for the top of a profiles page (owned,
/// `pytty_string_free`).
#[unsafe(no_mangle)]
pub extern "C" fn pytty_profiles_description() -> *mut c_char {
    owned_string(PROFILES_DESCRIPTION)
}

/// Calls `callback` for each profile of the config, sorted by name.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_profiles(
    app: *mut PyTTYApp,
    callback: PyTTYProfileCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let config = app.ws.config();
    for name in config.profiles.keys() {
        let strings = [
            c_string(name),
            c_string(&config.profile_uses(name).summary()),
        ];
        let profile = PyTTYProfile {
            name: strings[0].as_ptr(),
            summary: strings[1].as_ptr(),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &profile) };
    }
}

/// Calls `callback` for each field of profile `name` as a config option (key
/// `profiles.<name>.<field>`, `section` the group to show it in, `default_value` what applies
/// when the profile does not set the field). Nothing for a profile that does not exist.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `name` is a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_profile_options(
    app: *mut PyTTYApp,
    name: *const c_char,
    callback: PyTTYConfigOptionCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let (Some(callback), Some(name)) = (callback, unsafe { read_str(name) }) else {
        return;
    };
    let config = app.ws.config();
    for option in config.profile_options(name) {
        // SAFETY: guaranteed by the caller.
        unsafe { send_option(config, &option, callback, userdata) };
    }
}

/// Why a new profile, or profile `renaming` (NULL: none) after a rename, cannot be called
/// `name` (owned, `pytty_string_free`); NULL when it can.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `name` is a valid string, `renaming` NULL or a
/// valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_check_profile_name(
    app: *mut PyTTYApp,
    name: *const c_char,
    renaming: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let name = unsafe { read_str(name) }.unwrap_or_default();
    let renaming = unsafe { read_str(renaming) };
    match app.ws.config().check_profile_name(name, renaming) {
        Ok(()) => std::ptr::null_mut(),
        Err(message) => owned_string(&message),
    }
}

/// Runs a profile edit of the workspace; on failure stores the message in `error`.
unsafe fn edit(
    error: *mut *mut c_char,
    edit: impl FnOnce() -> Result<(), pytty_core::ConfigError>,
) -> bool {
    match edit() {
        Ok(()) => true,
        // SAFETY: guaranteed by the caller.
        Err(err) => unsafe { crate::fail(error, &err.to_string()) },
    }
}

/// Adds an empty profile and applies the config. On failure returns false and, if `error` is
/// not NULL, stores an owned message there (`pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `name` is a valid string; `error` is NULL or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_create_profile(
    app: *mut PyTTYApp,
    name: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let name = unsafe { read_str(name) }.unwrap_or_default();
    unsafe { edit(error, || app.ws.create_profile(name)) }
}

/// Adds a copy of profile `source` called `name`, like `pytty_app_create_profile`.
///
/// # Safety
/// As `pytty_app_create_profile`; `source` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_duplicate_profile(
    app: *mut PyTTYApp,
    source: *const c_char,
    name: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let source = unsafe { read_str(source) }.unwrap_or_default();
    let name = unsafe { read_str(name) }.unwrap_or_default();
    unsafe { edit(error, || app.ws.duplicate_profile(source, name)) }
}

/// Renames profile `old` to `new`, also where the config names it, like
/// `pytty_app_create_profile`.
///
/// # Safety
/// As `pytty_app_create_profile`; `old` and `new` are valid strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_rename_profile(
    app: *mut PyTTYApp,
    old: *const c_char,
    new: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let old = unsafe { read_str(old) }.unwrap_or_default();
    let new = unsafe { read_str(new) }.unwrap_or_default();
    unsafe { edit(error, || app.ws.rename_profile(old, new)) }
}

/// Deletes profile `name` and the references to it, like `pytty_app_create_profile`. Ask
/// first with `pytty_app_profile_delete_text`.
///
/// # Safety
/// As `pytty_app_create_profile`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_delete_profile(
    app: *mut PyTTYApp,
    name: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let name = unsafe { read_str(name) }.unwrap_or_default();
    unsafe { edit(error, || app.ws.delete_profile(name)) }
}

/// Clears all field overrides, `when` rules, and `keybindings` of profile `name`, keeping
/// the profile name intact so it inherits general settings.
///
/// # Safety
/// As `pytty_app_create_profile`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_reset_profile(
    app: *mut PyTTYApp,
    name: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let name = unsafe { read_str(name) }.unwrap_or_default();
    unsafe { edit(error, || app.ws.reset_profile(name)) }
}

/// What a delete of profile `name` changes, for the question before it (owned,
/// `pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `name` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_profile_delete_text(
    app: *mut PyTTYApp,
    name: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let name = unsafe { read_str(name) }.unwrap_or_default();
    owned_string(&app.ws.config().profile_uses(name).delete_text())
}

/// Opens a new tab after `pane` (`action` "new_tab") or a new window ("new_window") whose
/// session uses profile `name`: the items of "New Tab with Profile" and "New Window with
/// Profile". `pane` 0 opens a window. False for a profile that the config does not have, an
/// unknown action, or a failure (logged).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `action` and `name` are valid strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_open_with_profile(
    app: *mut PyTTYApp,
    action: *const c_char,
    pane: u64,
    name: *const c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let (Some(action), Some(name)) = (unsafe { read_str(action) }, unsafe { read_str(name) })
    else {
        return false;
    };
    let Ok(action) = action.parse::<pytty_core::Action>() else {
        return false;
    };
    let pane = (pane != 0).then(|| crate::app::pane(pane));
    log_err(
        "open with profile",
        app.ws.open_with_profile(action, pane, name),
    )
    .unwrap_or(false)
}

/// Calls `callback` for each `when` rule of profile `name`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `name` is a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_profile_rules(
    app: *mut PyTTYApp,
    name: *const c_char,
    callback: PyTTYProfileRuleCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let (Some(callback), Some(name)) = (callback, unsafe { read_str(name) }) else {
        return;
    };
    let Some(profile) = app.ws.config().profiles.get(name) else {
        return;
    };
    for rule in &profile.when {
        let field = |value: &Option<String>| value.as_deref().map(c_string);
        let strings = [
            field(&rule.host),
            field(&rule.user),
            field(&rule.cwd),
            field(&rule.command),
        ];
        let pointer = |s: &Option<CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        let c = PyTTYProfileRule {
            host: pointer(&strings[0]),
            user: pointer(&strings[1]),
            cwd: pointer(&strings[2]),
            command: pointer(&strings[3]),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// Replaces the `when` rules of profile `name` with `count` rules at `rules` (0: none), like
/// `pytty_app_create_profile`. A rule must set a field, and its patterns must be valid.
///
/// # Safety
/// As `pytty_app_create_profile`; `rules` points to `count` rules whose fields are NULL or
/// valid strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_profile_rules(
    app: *mut PyTTYApp,
    name: *const c_char,
    rules: *const PyTTYProfileRule,
    count: usize,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let name = unsafe { read_str(name) }.unwrap_or_default();
    let rules: &[PyTTYProfileRule] = if rules.is_null() || count == 0 {
        &[]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { std::slice::from_raw_parts(rules, count) }
    };
    let field = |s: *const c_char| unsafe { read_str(s) }.map(str::to_owned);
    let rules: Vec<ProfileRule> = rules
        .iter()
        .map(|r| ProfileRule {
            host: field(r.host),
            user: field(r.user),
            cwd: field(r.cwd),
            command: field(r.command),
        })
        .collect();
    unsafe { edit(error, || app.ws.set_profile_rules(name, &rules)) }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    fn text(s: *const c_char) -> String {
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }

    unsafe extern "C" fn collect_profiles(userdata: *mut c_void, profile: *const PyTTYProfile) {
        let out = unsafe { &mut *userdata.cast::<Vec<(String, String)>>() };
        let p = unsafe { &*profile };
        out.push((text(p.name), text(p.summary)));
    }

    unsafe extern "C" fn collect_keys(
        userdata: *mut c_void,
        option: *const crate::config::PyTTYConfigOption,
    ) {
        let out = unsafe { &mut *userdata.cast::<Vec<String>>() };
        out.push(text(unsafe { &*option }.key));
    }

    unsafe extern "C" fn collect_rules(userdata: *mut c_void, rule: *const PyTTYProfileRule) {
        let out = unsafe { &mut *userdata.cast::<Vec<(Option<String>, Option<String>)>>() };
        let r = unsafe { &*rule };
        let field = |s: *const c_char| (!s.is_null()).then(|| text(s));
        out.push((field(r.host), field(r.cwd)));
    }

    #[test]
    fn makes_edits_and_lists_profiles() {
        let dir =
            std::env::temp_dir().join(format!("pytty-ffi-profile-api-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "default_profile = \"work\"\n[profiles.work]\n").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let mut error: *mut c_char = std::ptr::null_mut();

        let taken =
            unsafe { pytty_app_check_profile_name(app, c"Work".as_ptr(), std::ptr::null()) };
        assert_eq!(text(taken), "A profile with this name exists");
        unsafe { crate::pytty_string_free(taken) };
        assert!(unsafe { pytty_app_create_profile(app, c"My Home".as_ptr(), &mut error) });
        assert!(!unsafe { pytty_app_create_profile(app, c"".as_ptr(), &mut error) });
        assert_eq!(text(error), "profiles: The name is empty");
        unsafe { crate::pytty_string_free(error) };
        assert!(unsafe {
            pytty_app_rename_profile(
                app,
                c"work".as_ptr(),
                c"Office".as_ptr(),
                std::ptr::null_mut(),
            )
        });
        let rules = [PyTTYProfileRule {
            host: c"*.prod".as_ptr(),
            user: std::ptr::null(),
            cwd: std::ptr::null(),
            command: std::ptr::null(),
        }];
        assert!(unsafe {
            pytty_app_set_profile_rules(
                app,
                c"Office".as_ptr(),
                rules.as_ptr(),
                1,
                std::ptr::null_mut(),
            )
        });

        let mut profiles: Vec<(String, String)> = Vec::new();
        unsafe { pytty_app_profiles(app, Some(collect_profiles), (&raw mut profiles).cast()) };
        let mut keys: Vec<String> = Vec::new();
        unsafe {
            pytty_app_profile_options(
                app,
                c"My Home".as_ptr(),
                Some(collect_keys),
                (&raw mut keys).cast(),
            )
        };
        let mut found: Vec<(Option<String>, Option<String>)> = Vec::new();
        unsafe {
            pytty_app_profile_rules(
                app,
                c"Office".as_ptr(),
                Some(collect_rules),
                (&raw mut found).cast(),
            )
        };
        let delete = unsafe { pytty_app_profile_delete_text(app, c"Office".as_ptr()) };
        let delete_text = text(delete);
        unsafe { crate::pytty_string_free(delete) };
        assert!(unsafe { pytty_app_delete_profile(app, c"Office".as_ptr(), std::ptr::null_mut()) });
        unsafe { crate::pytty_app_free(app) };
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            profiles,
            [
                ("My Home".to_owned(), String::new()),
                (
                    "Office".to_owned(),
                    "Default profile, switches automatically".to_owned()
                )
            ]
        );
        assert_eq!(keys[0], "profiles.\"My Home\".command");
        assert_eq!(found, [(Some("*.prod".to_owned()), None)]);
        assert!(
            delete_text.contains("It is the default profile"),
            "{delete_text}"
        );
        assert_eq!(written.trim_start(), "[profiles.\"My Home\"]\n");
    }
}
