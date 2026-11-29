//! The shortcuts of the actions for a settings window: each action with all its shortcuts, and
//! the edits that add a shortcut to an action, take one away or bring the defaults back. The
//! edits write `[keybindings]` of the config file (comments kept, the order of the entries
//! keeps its meaning, see docs/config.md) and apply it. A shortcut is text such as
//! `cmd+shift+t` (`kukka_parse_shortcut` checks one).

use std::ffi::{CString, c_char, c_void};

use kukka_core::{Action, KeyChord};

use crate::app::{KukkaApp, app};
use crate::{c_string, fail, owned_string, read_str};

/// One action. Strings and arrays valid during the callback.
#[repr(C)]
pub struct KukkaShortcutInfo {
    /// The action as the config file writes it, such as `split:right`.
    pub action: *const c_char,
    pub title: *const c_char,
    /// The shortcuts in effect, the one that menus show first.
    pub chords: *const *const c_char,
    pub chord_count: usize,
    /// The platform's default shortcuts.
    pub defaults: *const *const c_char,
    pub default_count: usize,
    /// The config changes the shortcuts of the action: offer `kukka_app_revert_shortcut`.
    pub overridden: bool,
}

pub type KukkaShortcutInfoCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, info: *const KukkaShortcutInfo)>;

/// Calls `callback` for each action that can have a shortcut, in the order of the menus.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_shortcuts(
    app: *mut KukkaApp,
    callback: KukkaShortcutInfoCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    for info in app.ws.shortcuts() {
        let strings = |chords: &[KeyChord]| -> Vec<CString> {
            chords.iter().map(|c| c_string(&c.to_string())).collect()
        };
        let (chords, defaults) = (strings(&info.chords), strings(&info.defaults));
        let pointers =
            |s: &[CString]| -> Vec<*const c_char> { s.iter().map(|s| s.as_ptr()).collect() };
        let (chord_ptrs, default_ptrs) = (pointers(&chords), pointers(&defaults));
        let (id, title) = (c_string(&info.id), c_string(&info.title));
        let c = KukkaShortcutInfo {
            action: id.as_ptr(),
            title: title.as_ptr(),
            chords: chord_ptrs.as_ptr(),
            chord_count: chord_ptrs.len(),
            defaults: default_ptrs.as_ptr(),
            default_count: default_ptrs.len(),
            overridden: info.is_overridden(),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// The action that has `chord` now, as `KukkaShortcutInfo::action` writes it (owned,
/// `kukka_string_free`); NULL when no action has it, or `chord` is no shortcut. A shortcut
/// editor shows it as a conflict: adding `chord` to another action takes it from this one.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `chord` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_shortcut_owner(
    app: *mut KukkaApp,
    chord: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let Some(chord) = unsafe { read_str(chord) }.and_then(|c| c.parse::<KeyChord>().ok()) else {
        return std::ptr::null_mut();
    };
    match app.ws.shortcut_owner(&chord) {
        Some(action) => owned_string(&action.id()),
        None => std::ptr::null_mut(),
    }
}

/// Parses the arguments of an edit; on failure stores why in `error`.
///
/// # Safety
/// `action` and `chord` are NULL or valid strings; `error` is NULL or writable.
unsafe fn parse(
    action: *const c_char,
    chord: Option<*const c_char>,
    error: *mut *mut c_char,
) -> Option<(Action, Option<KeyChord>)> {
    let Some(parsed) = unsafe { read_str(action) }.and_then(|a| a.parse::<Action>().ok()) else {
        unsafe { fail(error, "unknown action") };
        return None;
    };
    let Some(chord) = chord else {
        return Some((parsed, None));
    };
    match unsafe { read_str(chord) }.map(str::parse::<KeyChord>) {
        Some(Ok(chord)) => Some((parsed, Some(chord))),
        Some(Err(err)) => {
            unsafe { fail(error, &err.to_string()) };
            None
        }
        None => {
            unsafe { fail(error, "no shortcut") };
            None
        }
    }
}

/// Runs an edit of the workspace; on failure stores the message in `error`.
unsafe fn run(
    error: *mut *mut c_char,
    edit: impl FnOnce() -> Result<(), kukka_core::ConfigError>,
) -> bool {
    match edit() {
        Ok(()) => true,
        // SAFETY: guaranteed by the caller.
        Err(err) => unsafe { fail(error, &err.to_string()) },
    }
}

/// Gives `action` one more shortcut and applies the config. Another action that has `chord`
/// loses only that chord. The new shortcut is the one that menus show. On failure returns
/// false and, if `error` is not NULL, stores an owned message there (`kukka_string_free`).
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `action` and `chord` are valid strings; `error`
/// is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_add_shortcut(
    app: *mut KukkaApp,
    action: *const c_char,
    chord: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    match unsafe { parse(action, Some(chord), error) } {
        Some((action, Some(chord))) => unsafe { run(error, || app.ws.add_shortcut(action, chord)) },
        _ => false,
    }
}

/// Takes `chord` away from `action` and keeps its other shortcuts, like
/// `kukka_app_add_shortcut`. True, with no change, when the action has no such shortcut.
///
/// # Safety
/// As `kukka_app_add_shortcut`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_remove_shortcut(
    app: *mut KukkaApp,
    action: *const c_char,
    chord: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    match unsafe { parse(action, Some(chord), error) } {
        Some((action, Some(chord))) => unsafe {
            run(error, || app.ws.remove_shortcut(action, chord))
        },
        _ => false,
    }
}

/// Gives `action` its default shortcuts again, like `kukka_app_add_shortcut`.
///
/// # Safety
/// As `kukka_app_add_shortcut`, without `chord`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_revert_shortcut(
    app: *mut KukkaApp,
    action: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    match unsafe { parse(action, None, error) } {
        Some((action, _)) => unsafe { run(error, || app.ws.revert_shortcut(action)) },
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    fn text(s: *const c_char) -> String {
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }

    unsafe extern "C" fn find_new_tab(userdata: *mut c_void, info: *const KukkaShortcutInfo) {
        let info = unsafe { &*info };
        if text(info.action) == "new_tab" {
            let chords = unsafe { std::slice::from_raw_parts(info.chords, info.chord_count) };
            let out = unsafe { &mut *userdata.cast::<Vec<String>>() };
            out.extend(chords.iter().map(|c| text(*c)));
        }
    }

    #[test]
    fn adds_and_removes_shortcuts() {
        let dir = std::env::temp_dir().join(format!("kukka-ffi-shortcuts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::kukka_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let chords = |app| {
            let mut out: Vec<String> = Vec::new();
            unsafe { kukka_app_shortcuts(app, Some(find_new_tab), (&raw mut out).cast()) };
            out
        };
        let before = chords(app);
        let mut error: *mut c_char = std::ptr::null_mut();
        assert!(unsafe {
            kukka_app_add_shortcut(app, c"new_tab".as_ptr(), c"ctrl+alt+9".as_ptr(), &mut error)
        });
        let added = chords(app);
        assert_eq!(added[0], "ctrl+alt+9");
        assert_eq!(added.len(), before.len() + 1);
        let owner = unsafe { kukka_app_shortcut_owner(app, c"Ctrl+Alt+9".as_ptr()) };
        assert_eq!(text(owner), "new_tab");
        unsafe { crate::kukka_string_free(owner) };
        assert!(!unsafe {
            kukka_app_add_shortcut(app, c"nope".as_ptr(), c"ctrl+alt+8".as_ptr(), &mut error)
        });
        assert_eq!(text(error), "unknown action");
        unsafe { crate::kukka_string_free(error) };
        assert!(unsafe {
            kukka_app_remove_shortcut(
                app,
                c"new_tab".as_ptr(),
                c"ctrl+alt+9".as_ptr(),
                std::ptr::null_mut(),
            )
        });
        assert_eq!(chords(app), before);
        unsafe { crate::kukka_app_free(app) };
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!written.contains("ctrl+alt+9"), "{written}");
    }
}
