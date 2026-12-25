//! The lists of tables that a settings window edits as entries: the triggers, the link rules,
//! the rules of Open Links and the machines (`pytty_core::config::EntryKind`). An entry is an array of
//! strings, one for each field of `pytty_entry_fields` (NULL: not set), so one set of functions
//! serves all lists.
//! A form shows the fields, `pytty_app_check_entry` says what is wrong, and the edit
//! functions write the config file (comments kept) and apply it. The index of an entry is its
//! place in `pytty_app_entries`.

use std::ffi::{CString, c_char, c_void};

use pytty_core::config::{EntryFieldKind, EntryKind};

use crate::app::{PyTTYApp, app};
use crate::config::PyTTYChoice;
use crate::{c_string, owned_string, read_str};

/// `kind` of the entry functions: `[[triggers]]`.
pub const PYTTY_ENTRY_TRIGGER: u32 = 0;
/// `kind` of the entry functions: `[[links.rules]]`.
pub const PYTTY_ENTRY_LINK_RULE: u32 = 1;
/// `kind` of the entry functions: `[[links.open]]`.
pub const PYTTY_ENTRY_LINK_OPEN: u32 = 2;
/// `kind` of the entry functions: `[[hosts]]`.
pub const PYTTY_ENTRY_MACHINE: u32 = 3;

/// What the user types into a field.
#[repr(C)]
pub enum PyTTYEntryFieldKind {
    Text,
    /// A regular expression: check it while typing with `pytty_check_regex`.
    Regex,
    /// A colour such as `#5c1f1f` or `red`.
    Color,
    /// One of `choices`; `default_value` applies when the field is NULL. A form that has the
    /// default selected passes NULL.
    Choice,
    /// A switch: "true", or NULL for off.
    Bool,
    /// The name of a profile (`pytty_app_profiles`), or NULL for all.
    Profile,
    /// A command that starts a program. Added last, so the other values keep their numbers.
    Program,
}

/// One field of an entry. Strings and arrays valid during the callback.
#[repr(C)]
pub struct PyTTYEntryField {
    /// The key in the file; the `field` of a problem.
    pub key: *const c_char,
    pub title: *const c_char,
    pub help: *const c_char,
    pub kind: PyTTYEntryFieldKind,
    pub choices: *const PyTTYChoice,
    pub choice_count: usize,
    pub default_value: *const c_char,
    /// NULL, or the key of another field: show this field only while that field has one of
    /// `only_when_values` (its `default_value` when it is NULL), and pass NULL for it
    /// otherwise.
    pub only_when_field: *const c_char,
    pub only_when_values: *const *const c_char,
    pub only_when_count: usize,
    /// What a field without a value says in its picker (a profile field: "All profiles");
    /// empty for the other fields. Added last.
    pub empty_label: *const c_char,
}

/// One entry. Strings valid during the callback.
#[repr(C)]
pub struct PyTTYEntry {
    /// One value for each field of `pytty_entry_fields`; NULL for a field that is not set.
    pub values: *const *const c_char,
    pub value_count: usize,
    /// What a list shows for the entry.
    pub title: *const c_char,
    pub subtitle: *const c_char,
    /// NULL when the entry is fine; else the first problem and the key of its field.
    pub problem: *const c_char,
    pub problem_field: *const c_char,
}

pub type PyTTYEntryFieldCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, field: *const PyTTYEntryField)>;
pub type PyTTYEntryCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, entry: *const PyTTYEntry)>;
/// A problem of a field of a draft: the key of the field and the message.
pub type PyTTYFieldProblemCallback = Option<
    unsafe extern "C" fn(userdata: *mut c_void, field: *const c_char, message: *const c_char),
>;
pub type PyTTYTextPairCallback = Option<
    unsafe extern "C" fn(userdata: *mut c_void, first: *const c_char, second: *const c_char),
>;

pub(crate) fn code_of(kind: EntryKind) -> u32 {
    match kind {
        EntryKind::Trigger => PYTTY_ENTRY_TRIGGER,
        EntryKind::LinkRule => PYTTY_ENTRY_LINK_RULE,
        EntryKind::LinkOpen => PYTTY_ENTRY_LINK_OPEN,
        EntryKind::Machine => PYTTY_ENTRY_MACHINE,
    }
}

fn kind_of(kind: u32) -> Option<EntryKind> {
    match kind {
        PYTTY_ENTRY_TRIGGER => Some(EntryKind::Trigger),
        PYTTY_ENTRY_LINK_RULE => Some(EntryKind::LinkRule),
        PYTTY_ENTRY_LINK_OPEN => Some(EntryKind::LinkOpen),
        PYTTY_ENTRY_MACHINE => Some(EntryKind::Machine),
        _ => None,
    }
}

/// A fixed text of a list: its title ("Triggers"), `description` for the top of its page,
/// the label of the button that adds an entry, what an entry is called in a sentence
/// ("trigger"), and what the list says when it is empty. `which`: 0 title, 1 description, 2
/// add label, 3 noun, 4 empty text. Owned (`pytty_string_free`); NULL for an unknown `kind` or
/// `which`.
#[unsafe(no_mangle)]
pub extern "C" fn pytty_entry_text(kind: u32, which: u32) -> *mut c_char {
    let Some(kind) = kind_of(kind) else {
        return std::ptr::null_mut();
    };
    match which {
        0 => owned_string(kind.title()),
        1 => owned_string(kind.description()),
        2 => owned_string(kind.add_label()),
        3 => owned_string(kind.noun()),
        4 => owned_string(kind.empty_text()),
        _ => std::ptr::null_mut(),
    }
}

/// Calls `callback` for each field of an entry of `kind`, in the order to show them.
///
/// # Safety
/// `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_entry_fields(
    kind: u32,
    callback: PyTTYEntryFieldCallback,
    userdata: *mut c_void,
) {
    let (Some(kind), Some(callback)) = (kind_of(kind), callback) else {
        return;
    };
    for field in kind.fields() {
        let choice_strings: Vec<(CString, CString)> = field
            .choices
            .iter()
            .map(|c| (c_string(c.value), c_string(c.label)))
            .collect();
        let choices: Vec<PyTTYChoice> = choice_strings
            .iter()
            .map(|(value, label)| PyTTYChoice {
                value: value.as_ptr(),
                label: label.as_ptr(),
            })
            .collect();
        let strings = [
            c_string(field.key),
            c_string(field.title),
            c_string(field.help),
            c_string(field.default),
            c_string(field.empty_label),
        ];
        let (only_field, only_values) = match field.only_when {
            Some((key, values)) => (
                Some(c_string(key)),
                values.iter().map(|v| c_string(v)).collect(),
            ),
            None => (None, Vec::new()),
        };
        let only_pointers: Vec<*const c_char> = only_values.iter().map(|v| v.as_ptr()).collect();
        let c = PyTTYEntryField {
            key: strings[0].as_ptr(),
            title: strings[1].as_ptr(),
            help: strings[2].as_ptr(),
            kind: match field.kind {
                EntryFieldKind::Text | EntryFieldKind::Command => PyTTYEntryFieldKind::Text,
                EntryFieldKind::Regex => PyTTYEntryFieldKind::Regex,
                EntryFieldKind::Color => PyTTYEntryFieldKind::Color,
                EntryFieldKind::Choice => PyTTYEntryFieldKind::Choice,
                EntryFieldKind::Bool => PyTTYEntryFieldKind::Bool,
                EntryFieldKind::Profile => PyTTYEntryFieldKind::Profile,
                EntryFieldKind::Program => PyTTYEntryFieldKind::Program,
            },
            choices: choices.as_ptr(),
            choice_count: choices.len(),
            default_value: strings[3].as_ptr(),
            only_when_field: only_field.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            only_when_values: only_pointers.as_ptr(),
            only_when_count: only_pointers.len(),
            empty_label: strings[4].as_ptr(),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// Reads `count` values (`NULL` entries are not set).
///
/// # Safety
/// `values` points to `count` pointers that are NULL or valid strings (or is NULL).
unsafe fn read_values(values: *const *const c_char, count: usize) -> Vec<Option<String>> {
    if values.is_null() {
        return vec![None; count];
    }
    // SAFETY: guaranteed by the caller.
    let values = unsafe { std::slice::from_raw_parts(values, count) };
    values
        .iter()
        .map(|v| unsafe { read_str(*v) }.map(str::to_owned))
        .collect()
}

/// Calls `callback` for each entry of the list in the config, in file order.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_entries(
    app: *mut PyTTYApp,
    kind: u32,
    callback: PyTTYEntryCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let (Some(kind), Some(callback)) = (kind_of(kind), callback) else {
        return;
    };
    let config = app.ws.config();
    for values in config.entries(kind) {
        let (title, subtitle) = config.entry_summary(kind, &values);
        let problem = config.check_entry(kind, &values).into_iter().next();
        let value_strings: Vec<Option<CString>> =
            values.iter().map(|v| v.as_deref().map(c_string)).collect();
        let pointers: Vec<*const c_char> = value_strings
            .iter()
            .map(|v| v.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()))
            .collect();
        let strings = [
            c_string(&title),
            c_string(&subtitle),
            c_string(problem.as_ref().map_or("", |p| p.message.as_str())),
            c_string(problem.as_ref().map_or("", |p| p.field)),
        ];
        let c = PyTTYEntry {
            values: pointers.as_ptr(),
            value_count: pointers.len(),
            title: strings[0].as_ptr(),
            subtitle: strings[1].as_ptr(),
            problem: if problem.is_some() {
                strings[2].as_ptr()
            } else {
                std::ptr::null()
            },
            problem_field: if problem.is_some() {
                strings[3].as_ptr()
            } else {
                std::ptr::null()
            },
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// Calls `callback` once with the title and the subtitle that a list shows for a draft of an
/// entry that has `count` `values`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `values` points to `count` NULL or valid
/// strings; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_entry_summary(
    app: *mut PyTTYApp,
    kind: u32,
    values: *const *const c_char,
    count: usize,
    callback: PyTTYTextPairCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let (Some(kind), Some(callback)) = (kind_of(kind), callback) else {
        return;
    };
    let values = unsafe { read_values(values, count) };
    let (title, subtitle) = app.ws.config().entry_summary(kind, &values);
    let (title, subtitle) = (c_string(&title), c_string(&subtitle));
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, title.as_ptr(), subtitle.as_ptr()) };
}

/// Calls `callback` for each problem of a draft of an entry (key of the field, message): what
/// the write would refuse. Returns true when there is none.
///
/// # Safety
/// As `pytty_app_entry_summary`; `callback` can be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_check_entry(
    app: *mut PyTTYApp,
    kind: u32,
    values: *const *const c_char,
    count: usize,
    callback: PyTTYFieldProblemCallback,
    userdata: *mut c_void,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(kind) = kind_of(kind) else {
        return false;
    };
    let values = unsafe { read_values(values, count) };
    let problems = app.ws.config().check_entry(kind, &values);
    for problem in &problems {
        if let Some(callback) = callback {
            let (field, message) = (c_string(problem.field), c_string(&problem.message));
            // SAFETY: guaranteed by the caller.
            unsafe { callback(userdata, field.as_ptr(), message.as_ptr()) };
        }
    }
    problems.is_empty()
}

/// What is wrong with regular expression `text` ("Invalid regex: unclosed group", "The regex
/// is empty"), owned (`pytty_string_free`); NULL when it is fine.
///
/// # Safety
/// `text` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_check_regex(text: *const c_char) -> *mut c_char {
    let text = unsafe { read_str(text) }.unwrap_or_default();
    match pytty_core::config::check_regex(text) {
        Some(message) => owned_string(&message),
        None => std::ptr::null_mut(),
    }
}

/// Adds an entry at the end of the list and applies the config. On failure returns false and,
/// if `error` is not NULL, stores an owned message there (`pytty_string_free`): the key of
/// the field and why, such as "triggers.0.regex: Invalid regex: unclosed group".
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `values` points to `count` NULL or valid
/// strings; `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_add_entry(
    app: *mut PyTTYApp,
    kind: u32,
    values: *const *const c_char,
    count: usize,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(kind) = kind_of(kind) else {
        return unsafe { crate::fail(error, "unknown list") };
    };
    let values = unsafe { read_values(values, count) };
    unsafe { run(error, || app.ws.add_entry(kind, &values)) }
}

/// Replaces entry `index`, like `pytty_app_add_entry`.
///
/// # Safety
/// As `pytty_app_add_entry`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_entry(
    app: *mut PyTTYApp,
    kind: u32,
    index: usize,
    values: *const *const c_char,
    count: usize,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(kind) = kind_of(kind) else {
        return unsafe { crate::fail(error, "unknown list") };
    };
    let values = unsafe { read_values(values, count) };
    unsafe { run(error, || app.ws.set_entry(kind, index, &values)) }
}

/// Removes entry `index`, like `pytty_app_add_entry`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_delete_entry(
    app: *mut PyTTYApp,
    kind: u32,
    index: usize,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(kind) = kind_of(kind) else {
        return unsafe { crate::fail(error, "unknown list") };
    };
    unsafe { run(error, || app.ws.delete_entry(kind, index)) }
}

/// Moves entry `from` to the index `to`; the entries between move by one. Like
/// `pytty_app_add_entry`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_move_entry(
    app: *mut PyTTYApp,
    kind: u32,
    from: usize,
    to: usize,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let Some(kind) = kind_of(kind) else {
        return unsafe { crate::fail(error, "unknown list") };
    };
    unsafe { run(error, || app.ws.move_entry(kind, from, to)) }
}

/// Runs an edit of the workspace; on failure stores the message in `error`.
unsafe fn run(
    error: *mut *mut c_char,
    edit: impl FnOnce() -> Result<(), pytty_core::ConfigError>,
) -> bool {
    match edit() {
        Ok(()) => true,
        // SAFETY: guaranteed by the caller.
        Err(err) => unsafe { crate::fail(error, &err.to_string()) },
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    fn text(s: *const c_char) -> String {
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }

    unsafe extern "C" fn collect_fields(userdata: *mut c_void, field: *const PyTTYEntryField) {
        let out = unsafe { &mut *userdata.cast::<Vec<String>>() };
        out.push(text(unsafe { &*field }.key));
    }

    unsafe extern "C" fn collect_kinds(userdata: *mut c_void, field: *const PyTTYEntryField) {
        let out = unsafe { &mut *userdata.cast::<Vec<String>>() };
        let field = unsafe { &*field };
        let program = matches!(field.kind, PyTTYEntryFieldKind::Program);
        out.push(format!("{}: {program}", text(field.key)));
    }

    unsafe extern "C" fn collect_entries(userdata: *mut c_void, entry: *const PyTTYEntry) {
        let out = unsafe { &mut *userdata.cast::<Vec<(String, String, Option<String>)>>() };
        let e = unsafe { &*entry };
        let problem = (!e.problem.is_null()).then(|| text(e.problem));
        out.push((text(e.title), text(e.subtitle), problem));
    }

    #[test]
    fn the_rules_of_open_links_are_a_list() {
        let title = pytty_entry_text(PYTTY_ENTRY_LINK_OPEN, 0);
        assert_eq!(text(title), "Open Links");
        unsafe { crate::pytty_string_free(title) };
        let mut fields: Vec<String> = Vec::new();
        unsafe {
            pytty_entry_fields(
                PYTTY_ENTRY_LINK_OPEN,
                Some(collect_kinds),
                (&raw mut fields).cast(),
            )
        };
        assert_eq!(
            fields,
            [
                "name: false",
                "kind: false",
                "pattern: false",
                "open: false",
                "program: true",
                "on_exit: false"
            ]
        );
    }

    #[test]
    fn edits_the_lists() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-entries-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let mut fields: Vec<String> = Vec::new();
        unsafe {
            pytty_entry_fields(
                PYTTY_ENTRY_TRIGGER,
                Some(collect_fields),
                (&raw mut fields).cast(),
            )
        };
        assert_eq!(fields[..2], ["regex", "action"]);

        let (regex, action) = (c"error: (.*)", c"notify");
        let values: [*const c_char; 8] = [
            regex.as_ptr(),
            action.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        ];
        let mut error: *mut c_char = std::ptr::null_mut();
        assert!(unsafe {
            pytty_app_check_entry(
                app,
                PYTTY_ENTRY_TRIGGER,
                values.as_ptr(),
                8,
                None,
                std::ptr::null_mut(),
            )
        });
        assert!(unsafe {
            pytty_app_add_entry(app, PYTTY_ENTRY_TRIGGER, values.as_ptr(), 8, &mut error)
        });
        let bad = [c"(".as_ptr()];
        assert!(!unsafe {
            pytty_app_add_entry(app, PYTTY_ENTRY_TRIGGER, bad.as_ptr(), 1, &mut error)
        });
        assert_eq!(
            text(error),
            "triggers.1.regex: Invalid regex: unclosed group"
        );
        unsafe { crate::pytty_string_free(error) };
        let problem = unsafe { pytty_check_regex(c"(".as_ptr()) };
        assert_eq!(text(problem), "Invalid regex: unclosed group");
        unsafe { crate::pytty_string_free(problem) };

        let mut found: Vec<(String, String, Option<String>)> = Vec::new();
        unsafe {
            pytty_app_entries(
                app,
                PYTTY_ENTRY_TRIGGER,
                Some(collect_entries),
                (&raw mut found).cast(),
            )
        };
        assert!(unsafe {
            pytty_app_delete_entry(app, PYTTY_ENTRY_TRIGGER, 0, std::ptr::null_mut())
        });
        assert!(!unsafe {
            pytty_app_move_entry(app, PYTTY_ENTRY_TRIGGER, 0, 1, std::ptr::null_mut())
        });
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            found,
            [("error: (.*)".to_owned(), "Notify".to_owned(), None)]
        );
    }
}
