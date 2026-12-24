//! The shortcuts of the actions for a settings window: each action with all its shortcuts, and
//! the edits that add a shortcut to an action, take one away or bring the defaults back. The
//! edits write `[keybindings]` of the config file (comments kept, the order of the entries
//! keeps its meaning, see docs/config.md) and apply it. A shortcut is text such as
//! `cmd+shift+t` (`pytty_parse_shortcut` checks one).

use std::ffi::{CString, c_char, c_void};

use pytty_core::{
    Action, ChordUse, KeyChord, KeySequence, SendBinding, SendBindingInfo, SendKind, SendScope,
    Shortcut, ShortcutInfo,
};

use crate::app::{PyTTYApp, app};
use crate::{c_string, fail, owned_string, read_str};

/// One action. Strings and arrays valid during the callback.
#[repr(C)]
pub struct PyTTYShortcutInfo {
    /// The action as the config file writes it, such as `split:right`.
    pub action: *const c_char,
    pub title: *const c_char,
    /// The shortcuts in effect, the one that menus show first.
    pub chords: *const *const c_char,
    pub chord_count: usize,
    /// The platform's default shortcuts.
    pub defaults: *const *const c_char,
    pub default_count: usize,
    /// The config changes the shortcuts of the action: offer `pytty_app_revert_shortcut`.
    pub overridden: bool,
    /// The key sequences of the action as the config file writes them (`prefix+a`,
    /// `ctrl+g a`), the one that the user added last first. `pytty_app_sequence_label`
    /// writes one for a list. A menu key equivalent cannot be a sequence.
    pub sequences: *const *const c_char,
    pub sequence_count: usize,
    /// The default key sequences of the action.
    pub default_sequences: *const *const c_char,
    pub default_sequence_count: usize,
}

/// What a chord does now (`pytty_app_chord_use`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYChordUse {
    /// Nothing, or the text is no chord.
    None,
    /// It is the shortcut of an action (`pytty_app_shortcut_owner` names it).
    Action,
    /// It is the prefix key: a shortcut on it turns the prefix off.
    Prefix,
    /// It starts a key sequence: a shortcut on it turns the sequence off.
    SequenceStart,
    /// It is a send-to-terminal binding.
    Send,
}

/// What a send-to-terminal keybinding sends (`PyTTYSendBindingInfo::kind`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYSendKind {
    Escape,
    Text,
    Hex,
}

impl From<SendKind> for PyTTYSendKind {
    fn from(kind: SendKind) -> Self {
        match kind {
            SendKind::Escape => Self::Escape,
            SendKind::Text => Self::Text,
            SendKind::Hex => Self::Hex,
        }
    }
}

impl From<PyTTYSendKind> for SendKind {
    fn from(kind: PyTTYSendKind) -> Self {
        match kind {
            PyTTYSendKind::Escape => Self::Escape,
            PyTTYSendKind::Text => Self::Text,
            PyTTYSendKind::Hex => Self::Hex,
        }
    }
}

/// One send-to-terminal binding (global or per-profile). Strings valid during the callback.
#[repr(C)]
pub struct PyTTYSendBindingInfo {
    /// The shortcut in config spelling (`ctrl+left`, `ctrl+g s`).
    pub shortcut: *const c_char,
    pub kind: PyTTYSendKind,
    /// The payload after `:`, empty when `unbound` for a profile unbind entry.
    pub value: *const c_char,
    /// Uppercase space-separated hex preview of the decoded bytes, e.g. `1B 62`.
    pub hex_preview: *const c_char,
    /// Active only on the primary screen while kitty keyboard flags are off.
    pub primary_only: bool,
    /// True for built-in defaults (`ctrl+left`, `ctrl+right`).
    pub is_default: bool,
    /// True when the config overrides or defines this entry.
    pub overridden: bool,
    /// True when explicitly unbound (`"unbind"`).
    pub unbound: bool,
}

pub type PyTTYSendBindingInfoCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, info: *const PyTTYSendBindingInfo)>;

pub type PyTTYShortcutInfoCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, info: *const PyTTYShortcutInfo)>;

/// Calls `callback` for each action that can have a shortcut, in the order of the menus.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_shortcuts(
    app: *mut PyTTYApp,
    callback: PyTTYShortcutInfoCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    // SAFETY: guaranteed by the caller.
    unsafe { send_shortcuts(app.ws.shortcuts(), callback, userdata) };
}

/// Calls `callback` for each action that the search of the Keyboard Shortcuts page finds for
/// `query`, best first (`Workspace::search_shortcuts`, see "Search of a settings window" in
/// docs/core-api.md): the same actions in the same order as the core gives Linux and
/// Windows. An empty query gives every action, as `pytty_app_shortcuts` does; a NULL or
/// invalid UTF-8 query reads as empty. Cheap: call it on every keystroke.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `query` is NULL or a NUL-terminated string;
/// `callback` valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_search_shortcuts(
    app: *mut PyTTYApp,
    query: *const c_char,
    callback: PyTTYShortcutInfoCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let query = unsafe { read_str(query) }.unwrap_or_default();
    // SAFETY: guaranteed by the caller.
    unsafe { send_shortcuts(app.ws.search_shortcuts(query), callback, userdata) };
}

/// One action row in the shortcuts overlay (`pytty_app_shortcuts_overlay`).
/// Strings and arrays valid during the callback.
#[repr(C)]
pub struct PyTTYShortcutOverlayItem {
    /// Column index (`0..column_count`) chosen by `layout_overlay_columns`.
    pub column: usize,
    /// Total number of columns laid out for the requested overlay width.
    pub column_count: usize,
    /// Group heading (e.g. `"File"`, `"Edit › Find"`).
    pub group: *const c_char,
    /// The action as the config file writes it, such as `split:right`.
    pub action: *const c_char,
    /// Display title of the action.
    pub title: *const c_char,
    /// Active direct shortcuts formatted for the platform.
    pub chords: *const *const c_char,
    pub chord_count: usize,
    /// Active key sequences formatted for the platform.
    pub sequences: *const *const c_char,
    pub sequence_count: usize,
}

pub type PyTTYShortcutOverlayCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, item: *const PyTTYShortcutOverlayItem)>;

/// Calls `callback` for each bound action in the shortcuts overlay (`PYTTY_UI_SHORTCUTS_OVERLAY`),
/// optionally filtered by `query` (NULL or empty keeps all bindings) and `prefix_only` (true
/// keeps only bindings behind the prefix key), grouped by the menu bar and partitioned into
/// balanced columns for `width_px` logical pixels.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `query` is NULL or a NUL-terminated UTF-8 string;
/// `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_shortcuts_overlay(
    app: *mut PyTTYApp,
    width_px: u32,
    query: *const c_char,
    prefix_only: bool,
    callback: PyTTYShortcutOverlayCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let query = unsafe { read_str(query) }.unwrap_or_default();
    let all = app.ws.shortcuts_overlay();
    let prefix = prefix_only.then(|| app.ws.prefix_label().unwrap_or_default());
    let groups = pytty_core::filter_shortcuts_overlay(&all, query, prefix.as_deref());
    let cols = pytty_core::overlay_column_count(width_px);
    let columns = pytty_core::layout_overlay_columns(&groups, cols);
    let column_count = cols;
    for (col_idx, group_indices) in columns.into_iter().enumerate() {
        for group_idx in group_indices {
            let group = &groups[group_idx];
            let c_group = c_string(&group.title);
            for item in &group.items {
                let c_action = c_string(&item.id);
                let c_title = c_string(&item.title);
                let chords: Vec<CString> = item.chords.iter().map(|s| c_string(s)).collect();
                let sequences: Vec<CString> = item.sequences.iter().map(|s| c_string(s)).collect();
                let chord_ptrs: Vec<*const c_char> = chords.iter().map(|s| s.as_ptr()).collect();
                let sequence_ptrs: Vec<*const c_char> =
                    sequences.iter().map(|s| s.as_ptr()).collect();
                let c = PyTTYShortcutOverlayItem {
                    column: col_idx,
                    column_count,
                    group: c_group.as_ptr(),
                    action: c_action.as_ptr(),
                    title: c_title.as_ptr(),
                    chords: chord_ptrs.as_ptr(),
                    chord_count: chord_ptrs.len(),
                    sequences: sequence_ptrs.as_ptr(),
                    sequence_count: sequence_ptrs.len(),
                };
                // SAFETY: guaranteed by the caller; all strings and pointer slices stay alive.
                unsafe { callback(userdata, &c) };
            }
        }
    }
}

/// The prefix key in effect formatted for the platform (e.g. `"⌃F"`), or NULL while the
/// prefix is off. Owned (`pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_prefix_label(app: *mut PyTTYApp) -> *mut c_char {
    let app = unsafe { self::app(app) };
    match app.ws.prefix_label() {
        Some(label) => owned_string(&label),
        None => std::ptr::null_mut(),
    }
}

/// Calls `callback` with each of `infos`.
///
/// # Safety
/// `callback` is valid and accepts `userdata`.
unsafe fn send_shortcuts(
    infos: Vec<ShortcutInfo>,
    callback: unsafe extern "C" fn(userdata: *mut c_void, info: *const PyTTYShortcutInfo),
    userdata: *mut c_void,
) {
    for info in infos {
        let strings = |chords: &[KeyChord]| -> Vec<CString> {
            chords.iter().map(|c| c_string(&c.to_string())).collect()
        };
        let (chords, defaults) = (strings(&info.chords), strings(&info.defaults));
        let sequence_strings = |sequences: &[KeySequence]| -> Vec<CString> {
            sequences.iter().map(|s| c_string(&s.to_string())).collect()
        };
        let sequences = sequence_strings(&info.sequences);
        let default_sequences = sequence_strings(&info.default_sequences);
        let pointers =
            |s: &[CString]| -> Vec<*const c_char> { s.iter().map(|s| s.as_ptr()).collect() };
        let (chord_ptrs, default_ptrs) = (pointers(&chords), pointers(&defaults));
        let (sequence_ptrs, default_sequence_ptrs) =
            (pointers(&sequences), pointers(&default_sequences));
        let (id, title) = (c_string(&info.id), c_string(&info.title));
        let c = PyTTYShortcutInfo {
            action: id.as_ptr(),
            title: title.as_ptr(),
            chords: chord_ptrs.as_ptr(),
            chord_count: chord_ptrs.len(),
            defaults: default_ptrs.as_ptr(),
            default_count: default_ptrs.len(),
            overridden: info.is_overridden(),
            sequences: sequence_ptrs.as_ptr(),
            sequence_count: sequence_ptrs.len(),
            default_sequences: default_sequence_ptrs.as_ptr(),
            default_sequence_count: default_sequence_ptrs.len(),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// The action that has `chord` now, as `PyTTYShortcutInfo::action` writes it (owned,
/// `pytty_string_free`); NULL when no action has it, or `chord` is no shortcut. A shortcut
/// editor shows it as a conflict: adding `chord` to another action takes it from this one.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `chord` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_shortcut_owner(
    app: *mut PyTTYApp,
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

/// What `chord` does now: a shortcut editor shows a conflict before it gives `chord` to an
/// action. `PYTTY_CHORD_USE_NONE` for text that is no chord.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `chord` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_chord_use(
    app: *mut PyTTYApp,
    chord: *const c_char,
) -> PyTTYChordUse {
    let app = unsafe { self::app(app) };
    let Some(chord) = unsafe { read_str(chord) }.and_then(|c| c.parse::<KeyChord>().ok()) else {
        return PyTTYChordUse::None;
    };
    match app.ws.chord_use(&chord) {
        None => PyTTYChordUse::None,
        Some(ChordUse::Action(_)) => PyTTYChordUse::Action,
        Some(ChordUse::Prefix) => PyTTYChordUse::Prefix,
        Some(ChordUse::SequenceStart) => PyTTYChordUse::SequenceStart,
        Some(ChordUse::Send(_)) => PyTTYChordUse::Send,
    }
}

/// Whether the programs in the terminal need `chord` (a letter, Space, Tab, an arrow:
/// `KeyChord::blocks_typing`), so that it cannot be the first key of a key sequence. False
/// for text that is no chord.
///
/// # Safety
/// `chord` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_shortcut_blocks_typing(chord: *const c_char) -> bool {
    unsafe { read_str(chord) }
        .and_then(|c| c.parse::<KeyChord>().ok())
        .is_some_and(|c| c.blocks_typing())
}

/// The action that has key sequence `sequence` now (`ctrl+f a` and `prefix+a` are the same
/// while the prefix is `ctrl+f`), as `PyTTYShortcutInfo::action` writes it (owned,
/// `pytty_string_free`); NULL when none has it, or the text is no sequence.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `sequence` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sequence_owner(
    app: *mut PyTTYApp,
    sequence: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let Some(sequence) = unsafe { read_str(sequence) }.and_then(|s| s.parse::<KeySequence>().ok())
    else {
        return std::ptr::null_mut();
    };
    match app.ws.sequence_owner(&sequence) {
        Some(action) => owned_string(&action.id()),
        None => std::ptr::null_mut(),
    }
}

/// Key sequence `sequence` as a list shows it, the prefix symbol as the prefix key in
/// effect (`⌃F, A`; `Prefix, A` while the prefix is off). Owned (`pytty_string_free`); NULL
/// for text that is no sequence.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `sequence` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_sequence_label(
    app: *mut PyTTYApp,
    sequence: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let Some(sequence) = unsafe { read_str(sequence) }.and_then(|s| s.parse::<KeySequence>().ok())
    else {
        return std::ptr::null_mut();
    };
    let prefix = app.ws.keybindings().prefix();
    owned_string(&sequence.label(pytty_core::Platform::MacOs, prefix))
}

/// Parses the action and the key sequence of an edit; on failure stores why in `error`.
///
/// # Safety
/// `action` and `sequence` are NULL or valid strings; `error` is NULL or writable.
unsafe fn parse_sequence(
    action: *const c_char,
    sequence: *const c_char,
    error: *mut *mut c_char,
) -> Option<(Action, KeySequence)> {
    let Some(action) = unsafe { read_str(action) }.and_then(|a| a.parse::<Action>().ok()) else {
        unsafe { fail(error, "unknown action") };
        return None;
    };
    match unsafe { read_str(sequence) }.map(str::parse::<KeySequence>) {
        Some(Ok(sequence)) => Some((action, sequence)),
        Some(Err(err)) => {
            unsafe { fail(error, &err.to_string()) };
            None
        }
        None => {
            unsafe { fail(error, "no key sequence") };
            None
        }
    }
}

/// Gives `action` one more key sequence (`prefix+a`, `ctrl+g a`) and applies the config, as
/// `pytty_app_add_shortcut`. A first key that is the prefix chord is written as `prefix`.
///
/// # Safety
/// As `pytty_app_add_shortcut`, with `sequence` for `chord`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_add_sequence(
    app: *mut PyTTYApp,
    action: *const c_char,
    sequence: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    match unsafe { parse_sequence(action, sequence, error) } {
        Some((action, sequence)) => unsafe { run(error, || app.ws.add_sequence(action, sequence)) },
        None => false,
    }
}

/// Takes key sequence `sequence` away from `action`, as `pytty_app_remove_shortcut`.
///
/// # Safety
/// As `pytty_app_add_sequence`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_remove_sequence(
    app: *mut PyTTYApp,
    action: *const c_char,
    sequence: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    match unsafe { parse_sequence(action, sequence, error) } {
        Some((action, sequence)) => unsafe {
            run(error, || app.ws.remove_sequence(action, sequence))
        },
        None => false,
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
    edit: impl FnOnce() -> Result<(), pytty_core::ConfigError>,
) -> bool {
    match edit() {
        Ok(()) => true,
        // SAFETY: guaranteed by the caller.
        Err(err) => unsafe { fail(error, &err.to_string()) },
    }
}

/// Gives `action` one more shortcut and applies the config. Another action that has `chord`
/// loses only that chord. The new shortcut is the one that menus show. On failure returns
/// false and, if `error` is not NULL, stores an owned message there (`pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `action` and `chord` are valid strings; `error`
/// is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_add_shortcut(
    app: *mut PyTTYApp,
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
/// `pytty_app_add_shortcut`. True, with no change, when the action has no such shortcut.
///
/// # Safety
/// As `pytty_app_add_shortcut`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_remove_shortcut(
    app: *mut PyTTYApp,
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

/// Gives `action` its default shortcuts again, like `pytty_app_add_shortcut`.
///
/// # Safety
/// As `pytty_app_add_shortcut`, without `chord`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_revert_shortcut(
    app: *mut PyTTYApp,
    action: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    match unsafe { parse(action, None, error) } {
        Some((action, _)) => unsafe { run(error, || app.ws.revert_shortcut(action)) },
        None => false,
    }
}

/// Calls `callback` with each `SendBindingInfo`.
///
/// # Safety
/// `callback` is valid and accepts `userdata`.
unsafe fn emit_send_bindings(
    infos: Vec<SendBindingInfo>,
    callback: unsafe extern "C" fn(userdata: *mut c_void, info: *const PyTTYSendBindingInfo),
    userdata: *mut c_void,
) {
    for info in infos {
        let shortcut = c_string(&info.shortcut.to_string());
        let value = c_string(&info.value);
        let hex = c_string(&info.hex_preview());
        let c = PyTTYSendBindingInfo {
            shortcut: shortcut.as_ptr(),
            kind: info.kind.into(),
            value: value.as_ptr(),
            hex_preview: hex.as_ptr(),
            primary_only: info.primary_only,
            is_default: info.is_default,
            overridden: info.overridden,
            unbound: info.unbound,
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// Calls `callback` for each global send-to-terminal binding and each unbound built-in default.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_send_bindings(
    app: *mut PyTTYApp,
    callback: PyTTYSendBindingInfoCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    // SAFETY: guaranteed by the caller.
    unsafe { emit_send_bindings(app.ws.send_bindings(), callback, userdata) };
}

/// Validates `kind` and `value` and returns the uppercase hex byte preview (`1B 62`) as an
/// owned string (`pytty_string_free`). Returns NULL and stores the validation message in
/// `error` when invalid.
///
/// # Safety
/// `value` is a valid string; `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_send_binding_preview(
    kind: PyTTYSendKind,
    value: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    let Some(value) = (unsafe { read_str(value) }) else {
        unsafe { fail(error, "value must be UTF-8") };
        return std::ptr::null_mut();
    };
    match SendBinding::new(kind.into(), value, SendScope::Always) {
        Ok(binding) => owned_string(&binding.hex_preview()),
        Err(err) => {
            unsafe { fail(error, &err.to_string()) };
            std::ptr::null_mut()
        }
    }
}

/// Human-readable summary of the send binding on `chord` (e.g. `Send Escape Sequence "b"`),
/// owned (`pytty_string_free`); NULL if `chord` is not bound to a send binding.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `chord` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_chord_send_summary(
    app: *mut PyTTYApp,
    chord: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let Some(chord) = unsafe { read_str(chord) }.and_then(|c| c.parse::<KeyChord>().ok()) else {
        return std::ptr::null_mut();
    };
    match app.ws.chord_use(&chord) {
        Some(ChordUse::Send(send)) => owned_string(&send.summary()),
        _ => std::ptr::null_mut(),
    }
}

/// Binds global `shortcut` (chord or key sequence) to a send-to-terminal binding and applies
/// the config.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `shortcut` and `value` are valid strings;
/// `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_send_binding(
    app: *mut PyTTYApp,
    shortcut: *const c_char,
    kind: PyTTYSendKind,
    value: *const c_char,
    primary_only: bool,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let shortcut = match unsafe { read_str(shortcut) }.map(str::parse::<Shortcut>) {
        Some(Ok(Shortcut::Sequence(seq))) if seq.ends_with_escape() => {
            return unsafe {
                fail(
                    error,
                    "Escape cancels a key sequence, so it cannot be the second key",
                )
            };
        }
        Some(Ok(s)) => s,
        Some(Err(err)) => return unsafe { fail(error, &err.to_string()) },
        None => return unsafe { fail(error, "no shortcut") },
    };
    let Some(value) = (unsafe { read_str(value) }) else {
        return unsafe { fail(error, "value must be UTF-8") };
    };
    let scope = if primary_only {
        SendScope::PrimaryScreen
    } else {
        SendScope::Always
    };
    let binding = match SendBinding::new(kind.into(), value, scope) {
        Ok(b) => b,
        Err(err) => return unsafe { fail(error, &err.to_string()) },
    };
    unsafe { run(error, || app.ws.set_send_binding(shortcut, binding)) }
}

/// Removes a global send binding on `shortcut` (writes `"unbind"` for built-in defaults).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `shortcut` is a valid string; `error` is NULL
/// or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_remove_send_binding(
    app: *mut PyTTYApp,
    shortcut: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let shortcut = match unsafe { read_str(shortcut) }.map(str::parse::<Shortcut>) {
        Some(Ok(Shortcut::Sequence(seq))) if seq.ends_with_escape() => {
            return unsafe {
                fail(
                    error,
                    "Escape cancels a key sequence, so it cannot be the second key",
                )
            };
        }
        Some(Ok(s)) => s,
        Some(Err(err)) => return unsafe { fail(error, &err.to_string()) },
        None => return unsafe { fail(error, "no shortcut") },
    };
    unsafe { run(error, || app.ws.remove_send_binding(shortcut)) }
}

/// Reverts `shortcut` in `[keybindings]` to its default (or removes it if custom).
///
/// # Safety
/// As `pytty_app_remove_send_binding`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_revert_send_binding(
    app: *mut PyTTYApp,
    shortcut: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let shortcut = match unsafe { read_str(shortcut) }.map(str::parse::<Shortcut>) {
        Some(Ok(Shortcut::Sequence(seq))) if seq.ends_with_escape() => {
            return unsafe {
                fail(
                    error,
                    "Escape cancels a key sequence, so it cannot be the second key",
                )
            };
        }
        Some(Ok(s)) => s,
        Some(Err(err)) => return unsafe { fail(error, &err.to_string()) },
        None => return unsafe { fail(error, "no shortcut") },
    };
    unsafe { run(error, || app.ws.revert_send_binding(shortcut)) }
}

/// Reverts all global send bindings and default send-binding unbinds without touching custom
/// app shortcuts.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_reset_send_bindings(
    app: *mut PyTTYApp,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    unsafe { run(error, || app.ws.reset_send_bindings()) }
}

/// Calls `callback` for each send binding or `unbind` override in `[profiles.<profile>.keybindings]`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `profile` is a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_profile_send_bindings(
    app: *mut PyTTYApp,
    profile: *const c_char,
    callback: PyTTYSendBindingInfoCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let (Some(callback), Some(profile)) = (callback, unsafe { read_str(profile) }) else {
        return;
    };
    // SAFETY: guaranteed by the caller.
    unsafe {
        emit_send_bindings(
            app.ws.profile_send_bindings_info(profile),
            callback,
            userdata,
        )
    };
}

/// Sets a send binding (or `"unbind"` when `unbind` is true) on `chord` in
/// `[profiles.<profile>.keybindings]`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `profile`, `chord`, and (when `!unbind`) `value`
/// are valid strings; `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_profile_send_binding(
    app: *mut PyTTYApp,
    profile: *const c_char,
    chord: *const c_char,
    kind: PyTTYSendKind,
    value: *const c_char,
    primary_only: bool,
    unbind: bool,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(profile) = (unsafe { read_str(profile) }) else {
        return unsafe { fail(error, "profile name must be UTF-8") };
    };
    let chord = match unsafe { read_str(chord) }.map(str::parse::<KeyChord>) {
        Some(Ok(c)) => c,
        Some(Err(err)) => return unsafe { fail(error, &err.to_string()) },
        None => return unsafe { fail(error, "no shortcut") },
    };
    let binding = if unbind {
        None
    } else {
        let Some(value) = (unsafe { read_str(value) }) else {
            return unsafe { fail(error, "value must be UTF-8") };
        };
        let scope = if primary_only {
            SendScope::PrimaryScreen
        } else {
            SendScope::Always
        };
        match SendBinding::new(kind.into(), value, scope) {
            Ok(b) => Some(b),
            Err(err) => return unsafe { fail(error, &err.to_string()) },
        }
    };
    unsafe {
        run(error, || {
            app.ws.set_profile_send_binding(profile, chord, binding)
        })
    }
}

/// Removes `chord` from `[profiles.<profile>.keybindings]`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `profile` and `chord` are valid strings; `error`
/// is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_remove_profile_send_binding(
    app: *mut PyTTYApp,
    profile: *const c_char,
    chord: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(profile) = (unsafe { read_str(profile) }) else {
        return unsafe { fail(error, "profile name must be UTF-8") };
    };
    let chord = match unsafe { read_str(chord) }.map(str::parse::<KeyChord>) {
        Some(Ok(c)) => c,
        Some(Err(err)) => return unsafe { fail(error, &err.to_string()) },
        None => return unsafe { fail(error, "no shortcut") },
    };
    unsafe { run(error, || app.ws.remove_profile_send_binding(profile, chord)) }
}

/// Clears `[profiles.<profile>.keybindings]`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `profile` is a valid string; `error` is NULL or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_reset_profile_send_bindings(
    app: *mut PyTTYApp,
    profile: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(profile) = (unsafe { read_str(profile) }) else {
        return unsafe { fail(error, "profile name must be UTF-8") };
    };
    unsafe { run(error, || app.ws.reset_profile_send_bindings(profile)) }
}

/// True when `[keybindings]` has entries or `[keys] prefix` differs from its default.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_has_custom_shortcuts(app: *mut PyTTYApp) -> bool {
    unsafe { self::app(app) }.ws.has_custom_shortcuts()
}

/// True when any profile defines entries in `[profiles.<name>.keybindings]`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_has_profile_keybindings(app: *mut PyTTYApp) -> bool {
    unsafe { self::app(app) }.ws.has_profile_keybindings()
}

/// Number of profiles that define entries in `[profiles.<name>.keybindings]`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_profiles_with_keybindings_count(app: *mut PyTTYApp) -> usize {
    unsafe { self::app(app) }
        .ws
        .profiles_with_keybindings_count()
}

/// Clears `[keybindings]` and resets `[keys] prefix` to its default. When `include_profiles`
/// is true, also clears `[profiles.<name>.keybindings]` on every profile.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_reset_keybindings(
    app: *mut PyTTYApp,
    include_profiles: bool,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    unsafe { run(error, || app.ws.reset_keybindings(include_profiles)) }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    fn text(s: *const c_char) -> String {
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }

    unsafe extern "C" fn find_new_tab(userdata: *mut c_void, info: *const PyTTYShortcutInfo) {
        let info = unsafe { &*info };
        if text(info.action) == "new_tab" {
            let chords = unsafe { std::slice::from_raw_parts(info.chords, info.chord_count) };
            let out = unsafe { &mut *userdata.cast::<Vec<String>>() };
            out.extend(chords.iter().map(|c| text(*c)));
        }
    }

    #[test]
    fn adds_and_removes_shortcuts() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-shortcuts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let chords = |app| {
            let mut out: Vec<String> = Vec::new();
            unsafe { pytty_app_shortcuts(app, Some(find_new_tab), (&raw mut out).cast()) };
            out
        };
        let before = chords(app);
        let mut error: *mut c_char = std::ptr::null_mut();
        assert!(unsafe {
            pytty_app_add_shortcut(app, c"new_tab".as_ptr(), c"ctrl+alt+9".as_ptr(), &mut error)
        });
        let added = chords(app);
        assert_eq!(added[0], "ctrl+alt+9");
        assert_eq!(added.len(), before.len() + 1);
        let owner = unsafe { pytty_app_shortcut_owner(app, c"Ctrl+Alt+9".as_ptr()) };
        assert_eq!(text(owner), "new_tab");
        unsafe { crate::pytty_string_free(owner) };
        assert!(!unsafe {
            pytty_app_add_shortcut(app, c"nope".as_ptr(), c"ctrl+alt+8".as_ptr(), &mut error)
        });
        assert_eq!(text(error), "unknown action");
        unsafe { crate::pytty_string_free(error) };
        assert!(unsafe {
            pytty_app_remove_shortcut(
                app,
                c"new_tab".as_ptr(),
                c"ctrl+alt+9".as_ptr(),
                std::ptr::null_mut(),
            )
        });
        assert_eq!(chords(app), before);
        unsafe { crate::pytty_app_free(app) };
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!written.contains("ctrl+alt+9"), "{written}");
    }

    unsafe extern "C" fn find_copy_sequences(
        userdata: *mut c_void,
        info: *const PyTTYShortcutInfo,
    ) {
        let info = unsafe { &*info };
        if text(info.action) == "copy" {
            let sequences =
                unsafe { std::slice::from_raw_parts(info.sequences, info.sequence_count) };
            let defaults = unsafe {
                std::slice::from_raw_parts(info.default_sequences, info.default_sequence_count)
            };
            assert!(defaults.is_empty());
            let out = unsafe { &mut *userdata.cast::<Vec<String>>() };
            out.extend(sequences.iter().map(|s| text(*s)));
        }
    }

    #[test]
    fn adds_and_removes_key_sequences() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-sequences-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[keys]\nprefix = \"ctrl+b\"\n").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let sequences = |app| {
            let mut out: Vec<String> = Vec::new();
            unsafe { pytty_app_shortcuts(app, Some(find_copy_sequences), (&raw mut out).cast()) };
            out
        };
        let mut error: *mut c_char = std::ptr::null_mut();
        // The prefix chord is written as the `prefix` symbol. `y` is not in the default
        // prefix table, so the removal leaves no `unbind` entry.
        assert!(unsafe {
            pytty_app_add_sequence(app, c"copy".as_ptr(), c"ctrl+b y".as_ptr(), &mut error)
        });
        assert_eq!(sequences(app), ["prefix+y"]);
        let owner = unsafe { pytty_app_sequence_owner(app, c"ctrl+b y".as_ptr()) };
        assert_eq!(text(owner), "copy");
        unsafe { crate::pytty_string_free(owner) };
        let label = unsafe { pytty_app_sequence_label(app, c"prefix+y".as_ptr()) };
        assert_eq!(text(label), "\u{2303}B, Y");
        unsafe { crate::pytty_string_free(label) };
        assert!(unsafe { pytty_app_sequence_label(app, c"nope".as_ptr()) }.is_null());
        let chord_use =
            |chord: &std::ffi::CStr| unsafe { pytty_app_chord_use(app, chord.as_ptr()) };
        assert_eq!(chord_use(c"ctrl+b"), PyTTYChordUse::Prefix);
        assert_eq!(chord_use(c"cmd+c"), PyTTYChordUse::Action);
        assert_eq!(chord_use(c"ctrl+alt+9"), PyTTYChordUse::None);
        assert_eq!(chord_use(c"hyper+x"), PyTTYChordUse::None);
        let blocks =
            |chord: &std::ffi::CStr| unsafe { pytty_shortcut_blocks_typing(chord.as_ptr()) };
        assert!(blocks(c"shift+a") && blocks(c"tab"));
        assert!(!blocks(c"ctrl+b") && !blocks(c"f5") && !blocks(c"shift+page_up"));
        assert!(!blocks(c"hyper+x"));
        assert!(!unsafe {
            pytty_app_add_sequence(app, c"copy".as_ptr(), c"ctrl+b".as_ptr(), &mut error)
        });
        unsafe { crate::pytty_string_free(error) };
        assert!(unsafe {
            pytty_app_remove_sequence(
                app,
                c"copy".as_ptr(),
                c"prefix+y".as_ptr(),
                std::ptr::null_mut(),
            )
        });
        assert!(sequences(app).is_empty());
        unsafe { crate::pytty_app_free(app) };
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!written.contains("prefix+y"), "{written}");
    }

    unsafe extern "C" fn collect_ids(userdata: *mut c_void, info: *const PyTTYShortcutInfo) {
        let out = unsafe { &mut *userdata.cast::<Vec<String>>() };
        out.push(text(unsafe { &*info }.action));
    }

    #[test]
    fn searches_the_shortcuts_as_the_core() {
        let dir =
            std::env::temp_dir().join(format!("pytty-ffi-search-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let search = |query: &std::ffi::CStr| {
            let mut ids: Vec<String> = Vec::new();
            let userdata = (&raw mut ids).cast();
            unsafe { pytty_app_search_shortcuts(app, query.as_ptr(), Some(collect_ids), userdata) };
            ids
        };
        let (font, all) = (search(c"font size"), search(c""));
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            font,
            [
                "increase_font_size",
                "decrease_font_size",
                "reset_font_size"
            ]
        );
        // No space action: this app does not show spaces.
        let every = Action::all().into_iter();
        let every: Vec<String> = every
            .filter(|action| !action.needs_spaces())
            .map(Action::id)
            .collect();
        assert_eq!(all, every);
    }

    #[test]
    fn shortcuts_overlay_returns_grouped_columns_and_prefix_label() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-overlay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };

        let prefix_ptr = unsafe { pytty_app_prefix_label(app) };
        assert!(!prefix_ptr.is_null());
        let prefix = text(prefix_ptr);
        unsafe { crate::pytty_string_free(prefix_ptr) };
        assert!(!prefix.is_empty());

        struct Row {
            column: usize,
            column_count: usize,
            group: String,
            action: String,
            sequences: Vec<String>,
        }
        unsafe extern "C" fn collect_overlay(
            userdata: *mut c_void,
            item: *const PyTTYShortcutOverlayItem,
        ) {
            let out = unsafe { &mut *userdata.cast::<Vec<Row>>() };
            let i = unsafe { &*item };
            let seqs = if i.sequence_count == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(i.sequences, i.sequence_count) }
                    .iter()
                    .map(|p| text(*p))
                    .collect()
            };
            out.push(Row {
                column: i.column,
                column_count: i.column_count,
                group: text(i.group),
                action: text(i.action),
                sequences: seqs,
            });
        }

        let mut rows: Vec<Row> = Vec::new();
        let userdata = (&raw mut rows).cast();
        unsafe {
            pytty_app_shortcuts_overlay(
                app,
                1400,
                std::ptr::null(),
                false,
                Some(collect_overlay),
                userdata,
            )
        };
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);

        assert!(!rows.is_empty());
        assert_eq!(rows[0].column_count, 4);
        assert!(
            rows.iter()
                .any(|r| r.group == "File" && r.action == "new_tab")
        );
        assert!(rows.iter().any(|r| {
            r.group == "Help"
                && r.action == "show_shortcuts_overlay"
                && r.sequences.iter().any(|s| s.ends_with(", ?"))
        }));
        assert!(rows.iter().all(|r| r.column < r.column_count));
    }

    type Send = (String, PyTTYSendKind, String, bool, bool);

    unsafe extern "C" fn collect_send(userdata: *mut c_void, info: *const PyTTYSendBindingInfo) {
        let info = unsafe { &*info };
        let out = unsafe { &mut *userdata.cast::<Vec<Send>>() };
        out.push((
            text(info.shortcut),
            info.kind,
            text(info.value),
            info.primary_only,
            info.unbound,
        ));
    }

    #[test]
    fn send_bindings_and_resets_round_trip_through_c_abi() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-send-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[profiles.work]\nbadge = \"WORK\"\n").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let mut err: *mut c_char = std::ptr::null_mut();

        // Preview validation.
        let preview = unsafe {
            pytty_send_binding_preview(PyTTYSendKind::Escape, c"b".as_ptr(), &raw mut err)
        };
        assert_eq!(text(preview), "1B 62");
        unsafe { crate::pytty_string_free(preview) };

        // Default ctrl+left is reported as Send chord use.
        assert_eq!(
            unsafe { pytty_app_chord_use(app, c"ctrl+left".as_ptr()) },
            PyTTYChordUse::Send
        );
        let summary = unsafe { pytty_app_chord_send_summary(app, c"ctrl+left".as_ptr()) };
        assert_eq!(text(summary), "Send Escape Sequence \"b\"");
        unsafe { crate::pytty_string_free(summary) };

        // Add global and per-profile send bindings.
        assert!(unsafe {
            pytty_app_set_send_binding(
                app,
                c"alt+backspace".as_ptr(),
                PyTTYSendKind::Hex,
                c"1b 7f".as_ptr(),
                false,
                &raw mut err,
            )
        });
        assert!(unsafe {
            pytty_app_set_profile_send_binding(
                app,
                c"work".as_ptr(),
                c"ctrl+left".as_ptr(),
                PyTTYSendKind::Escape,
                c"".as_ptr(),
                false,
                true,
                &raw mut err,
            )
        });
        assert!(unsafe { pytty_app_has_custom_shortcuts(app) });
        assert!(unsafe { pytty_app_has_profile_keybindings(app) });
        assert_eq!(unsafe { pytty_app_profiles_with_keybindings_count(app) }, 1);

        let mut global: Vec<Send> = Vec::new();
        unsafe { pytty_app_send_bindings(app, Some(collect_send), (&raw mut global).cast()) };
        assert_eq!(global.len(), 3);

        let mut prof: Vec<Send> = Vec::new();
        unsafe {
            pytty_app_profile_send_bindings(
                app,
                c"work".as_ptr(),
                Some(collect_send),
                (&raw mut prof).cast(),
            )
        };
        assert_eq!(prof.len(), 1);
        assert!(prof[0].4, "unbound flag");

        // Reset keybindings including profiles, then reset profile, then reset all settings.
        assert!(unsafe { pytty_app_reset_keybindings(app, true, &raw mut err) });
        assert!(!unsafe { pytty_app_has_custom_shortcuts(app) });
        assert!(!unsafe { pytty_app_has_profile_keybindings(app) });
        assert!(unsafe {
            crate::profiles::pytty_app_reset_profile(app, c"work".as_ptr(), &raw mut err)
        });
        assert!(unsafe { crate::config::pytty_app_reset_all_settings(app, &raw mut err) });

        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}
