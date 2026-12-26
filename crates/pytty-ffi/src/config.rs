//! Config for settings UIs: the schema as data, editing one key, colour schemes, and the
//! values frontends read themselves (hotkey, notifications, window chrome).

use std::ffi::{CString, c_char, c_void};

use pytty_core::action::Key;
use pytty_core::config::{self, Choice};
use pytty_core::{Appearance, ConfigValue, KeyChord, KeyCode, OptionKind};

use crate::app::{PyTTYApp, app};
use crate::{c_string, owned_string, read_str};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYOptionKind {
    Bool,
    /// Whole number in `min..=max`.
    Integer,
    /// Number in `min..=max`.
    Float,
    Text,
    /// One of `choices`.
    Choice,
    Color,
    FontFamily,
    Shortcut,
    /// A colour scheme name; offer `pytty_app_color_schemes`.
    ColorScheme,
    TextList,
    ColorList,
    /// Edited in the file only.
    Table,
    /// The name of a `[profiles.<name>]` table. `choices`: "None" (value ""), the profiles
    /// of the config, then the name the value gives when no profile has it (`missing`).
    /// Added after `Table`, so the other values keep their numbers.
    Profile,
    /// Environment variables: the value is an inline table of strings, such as
    /// `{ EDITOR = "vim" }`. Added last, so the other values keep their numbers.
    Environment,
    /// A percentage text such as `"40%"` (10 to 100) or a whole number of `unit` in
    /// `min..=max`, such as `30`: the height and width of the hotkey window. Added last, so
    /// the other values keep their numbers.
    PercentOrCount,
}

/// One allowed value of a `CHOICE` option. Valid during the callback.
#[repr(C)]
pub struct PyTTYChoice {
    /// As written in the file.
    pub value: *const c_char,
    /// As shown in the UI.
    pub label: *const c_char,
}

/// One option as a settings UI shows it. Strings valid during the callback; values are
/// TOML literals (`14`, `true`, `"text"`, `["a"]`), empty when unset.
#[repr(C)]
pub struct PyTTYConfigOption {
    /// Dotted key, e.g. "font.size".
    pub key: *const c_char,
    /// "font"; "" for top-level options.
    pub section: *const c_char,
    pub section_title: *const c_char,
    pub title: *const c_char,
    pub help: *const c_char,
    pub kind: PyTTYOptionKind,
    pub min: f64,
    pub max: f64,
    pub choices: *const PyTTYChoice,
    pub choice_count: usize,
    pub default_value: *const c_char,
    pub value: *const c_char,
    // New fields go at the end: a frontend built with an older header reads only the fields
    // before them.
    /// `PROFILE`: what the user can do when no profile exists or `missing` is true; empty
    /// otherwise.
    pub note: *const c_char,
    /// `PROFILE`: the value names a profile that does not exist (show it as an error).
    pub missing: bool,
    /// `PERCENT_OR_COUNT`: what a whole number counts, "rows" or "columns"; empty otherwise.
    pub unit: *const c_char,
}

pub type PyTTYConfigOptionCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, option: *const PyTTYConfigOption)>;

fn kind(kind: OptionKind) -> (PyTTYOptionKind, f64, f64, &'static [Choice]) {
    match kind {
        OptionKind::Bool => (PyTTYOptionKind::Bool, 0.0, 0.0, &[]),
        OptionKind::Integer { min, max } => (PyTTYOptionKind::Integer, min as f64, max as f64, &[]),
        OptionKind::Float { min, max } => (PyTTYOptionKind::Float, min, max, &[]),
        OptionKind::Text => (PyTTYOptionKind::Text, 0.0, 0.0, &[]),
        OptionKind::Choice(choices) => (PyTTYOptionKind::Choice, 0.0, 0.0, choices),
        OptionKind::Color => (PyTTYOptionKind::Color, 0.0, 0.0, &[]),
        OptionKind::FontFamily => (PyTTYOptionKind::FontFamily, 0.0, 0.0, &[]),
        OptionKind::Shortcut => (PyTTYOptionKind::Shortcut, 0.0, 0.0, &[]),
        OptionKind::ColorScheme => (PyTTYOptionKind::ColorScheme, 0.0, 0.0, &[]),
        OptionKind::Profile => (PyTTYOptionKind::Profile, 0.0, 0.0, &[]),
        OptionKind::TextList => (PyTTYOptionKind::TextList, 0.0, 0.0, &[]),
        OptionKind::ColorList => (PyTTYOptionKind::ColorList, 0.0, 0.0, &[]),
        OptionKind::Table => (PyTTYOptionKind::Table, 0.0, 0.0, &[]),
        OptionKind::Environment => (PyTTYOptionKind::Environment, 0.0, 0.0, &[]),
        OptionKind::PercentOrCount { .. } => (
            PyTTYOptionKind::PercentOrCount,
            *config::schema::COUNTS.start() as f64,
            *config::schema::COUNTS.end() as f64,
            &[],
        ),
    }
}

/// What kind of content a settings page shows (`pytty_settings_pages`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYSettingsPageKind {
    Sections,
    Profiles,
    Shortcuts,
    Entries,
}

/// One page in the settings sidebar (`pytty_core::config::SETTINGS_PAGES`). Strings and arrays
/// are valid during the callback.
#[repr(C)]
pub struct PyTTYSettingsPage {
    pub id: *const c_char,
    pub title: *const c_char,
    pub kind: PyTTYSettingsPageKind,
    pub sections: *const *const c_char,
    pub section_count: usize,
    /// `PYTTY_ENTRY_*` codes (`PYTTY_ENTRY_TRIGGER`, `PYTTY_ENTRY_LINK_RULE`,
    /// `PYTTY_ENTRY_LINK_OPEN`, `PYTTY_ENTRY_MACHINE`).
    pub entries: *const u32,
    pub entry_count: usize,
}

pub type PyTTYSettingsPageCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, page: *const PyTTYSettingsPage)>;

/// Calls `callback` for every settings page in the canonical cross-platform order
/// (`pytty_core::config::SETTINGS_PAGES`), then the Machines page.
///
/// # Safety
/// `callback` is valid; `userdata` is what it expects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_settings_pages(
    callback: PyTTYSettingsPageCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    for page in config::SETTINGS_PAGES
        .iter()
        .chain([&config::MACHINES_PAGE])
    {
        let id = c_string(page.id);
        let title = c_string(page.title);
        let section_strings: Vec<CString> = page.sections.iter().map(|s| c_string(s)).collect();
        let sections: Vec<*const c_char> = section_strings.iter().map(|s| s.as_ptr()).collect();
        let entries: Vec<u32> = page
            .entries
            .iter()
            .map(|&kind| crate::entries::code_of(kind))
            .collect();
        let kind = match page.kind {
            config::SettingsPageKind::Sections => PyTTYSettingsPageKind::Sections,
            config::SettingsPageKind::Profiles => PyTTYSettingsPageKind::Profiles,
            config::SettingsPageKind::Shortcuts => PyTTYSettingsPageKind::Shortcuts,
            config::SettingsPageKind::Entries(_) => PyTTYSettingsPageKind::Entries,
        };
        let raw = PyTTYSettingsPage {
            id: id.as_ptr(),
            title: title.as_ptr(),
            kind,
            sections: sections.as_ptr(),
            section_count: sections.len(),
            entries: entries.as_ptr(),
            entry_count: entries.len(),
        };
        // SAFETY: guaranteed by the caller; all pointers live until the callback returns.
        unsafe { callback(userdata, &raw) };
    }
}

/// Calls `callback` for every config option in schema order, with its current value.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_config_options(
    app: *mut PyTTYApp,
    callback: PyTTYConfigOptionCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let config = app.ws.config();
    for option in config.options() {
        // SAFETY: guaranteed by the caller.
        unsafe { send_option(config, &option, callback, userdata) };
    }
}

/// Calls `callback` with `option` as a `PyTTYConfigOption` (the entries of a `PROFILE`
/// option from `config`).
///
/// # Safety
/// `callback` is valid; `userdata` is what it expects.
pub(crate) unsafe fn send_option(
    config: &pytty_core::Config,
    option: &pytty_core::ConfigOption,
    callback: unsafe extern "C" fn(*mut c_void, *const PyTTYConfigOption),
    userdata: *mut c_void,
) {
    let (kind, min, max, choices) = kind(option.kind);
    let mut choice_strings: Vec<(CString, CString)> = choices
        .iter()
        .map(|c| (c_string(c.value), c_string(c.label)))
        .collect();
    let (mut note, mut missing) = (String::new(), false);
    if option.kind == OptionKind::Profile {
        let profiles = config.profile_choices(&option.value);
        let values = std::iter::once("")
            .chain(profiles.profiles.iter().map(String::as_str))
            .chain(profiles.missing.as_deref());
        choice_strings = values
            .zip(profiles.labels())
            .map(|(value, label)| (c_string(value), c_string(&label)))
            .collect();
        note = profiles.note().unwrap_or_default();
        missing = profiles.missing.is_some();
    }
    let c_choices: Vec<PyTTYChoice> = choice_strings
        .iter()
        .map(|(v, l)| PyTTYChoice {
            value: v.as_ptr(),
            label: l.as_ptr(),
        })
        .collect();
    let unit = match option.kind {
        OptionKind::PercentOrCount { unit } => unit,
        _ => "",
    };
    let strings = [
        c_string(&option.key),
        c_string(option.section),
        c_string(option.section_title),
        c_string(option.title),
        c_string(&option.help),
        c_string(&option.default.to_string()),
        c_string(&option.value.to_string()),
        c_string(&note),
        c_string(unit),
    ];
    let c = PyTTYConfigOption {
        key: strings[0].as_ptr(),
        section: strings[1].as_ptr(),
        section_title: strings[2].as_ptr(),
        title: strings[3].as_ptr(),
        help: strings[4].as_ptr(),
        kind,
        min,
        max,
        choices: c_choices.as_ptr(),
        choice_count: c_choices.len(),
        default_value: strings[5].as_ptr(),
        value: strings[6].as_ptr(),
        note: strings[7].as_ptr(),
        missing,
        unit: strings[8].as_ptr(),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// One result of `pytty_app_search_options`. Strings and `matched` valid during the callback.
#[repr(C)]
pub struct PyTTYOptionMatch {
    /// The dotted key of the option, as `PyTTYConfigOption::key`: show its row. The rows of
    /// `links.rules` and `links.open` are the pages of these lists.
    pub key: *const c_char,
    pub section: *const c_char,
    pub section_title: *const c_char,
    pub title: *const c_char,
    /// Character (Unicode scalar) indices of `title` that matched, ascending; none when only
    /// the section title, the key or the help text has the words of the query.
    pub matched: *const u32,
    pub matched_count: usize,
}

pub type PyTTYOptionMatchCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, item: *const PyTTYOptionMatch)>;

/// Calls `callback` for each option that the search of the settings window finds for
/// `query`, best first (`Config::search_options`, see "Search of a settings window" in
/// docs/core-api.md): the same options in the same order as the core gives Linux and
/// Windows. An empty query gives every option that the search can find, in schema order; a
/// NULL or invalid UTF-8 query reads as empty. Cheap: call it on every keystroke.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `query` is NULL or a NUL-terminated string;
/// `callback` valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_search_options(
    app: *mut PyTTYApp,
    query: *const c_char,
    callback: PyTTYOptionMatchCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let query = unsafe { read_str(query) }.unwrap_or_default();
    for found in app.ws.config().search_options(query) {
        let strings = [
            c_string(&found.key),
            c_string(found.section),
            c_string(found.section_title),
            c_string(found.title),
        ];
        let c = PyTTYOptionMatch {
            key: strings[0].as_ptr(),
            section: strings[1].as_ptr(),
            section_title: strings[2].as_ptr(),
            title: strings[3].as_ptr(),
            matched: found.matched.as_ptr(),
            matched_count: found.matched.len(),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// The current value of `key` as a TOML literal (owned, `pytty_string_free`); the default
/// when unset; NULL for an unknown key.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `key` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_config_get(
    app: *mut PyTTYApp,
    key: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let Some(option) = unsafe { read_str(key) }.and_then(|k| app.ws.config().option(k)) else {
        return std::ptr::null_mut();
    };
    let value = if option.value == ConfigValue::Unset {
        option.default
    } else {
        option.value
    };
    owned_string(&value.to_string())
}

/// The texts of the list option `key`, one in each line (owned, `pytty_string_free`); the
/// default when unset; NULL for an unknown key and for an option that is no list.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `key` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_config_list(
    app: *mut PyTTYApp,
    key: *const c_char,
) -> *mut c_char {
    let app = unsafe { self::app(app) };
    let option = unsafe { read_str(key) }.and_then(|k| app.ws.config().option(k));
    match option.map(|option| (option.value, option.default)) {
        Some((ConfigValue::List(list), _) | (ConfigValue::Unset, ConfigValue::List(list))) => {
            owned_string(&list.join("\n"))
        }
        _ => std::ptr::null_mut(),
    }
}

/// Sets the list option `key` to the lines of `text`, without empty ones, or to its default
/// when `text` is NULL. On failure returns false, as [`pytty_app_set_config`] does.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `key` is a valid string; `text` is NULL or a valid
/// string; `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_config_list(
    app: *mut PyTTYApp,
    key: *const c_char,
    text: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let list = unsafe { read_str(text) }.map(|text| {
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        ConfigValue::List(lines.map(str::to_owned).collect())
    });
    let value = c_string(&list.map_or(String::new(), |list| list.to_string()));
    unsafe { pytty_app_set_config(app, key, value.as_ptr(), error) }
}

/// Whether `section` (`PyTTYConfigOption::section`) holds colour overrides (`colors`,
/// `dark_colors`, `light_colors`, also in a profile). A settings window shows no page of
/// these; it lists only the options the file sets, each with a remove button.
///
/// # Safety
/// `section` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_config_is_color_override_section(section: *const c_char) -> bool {
    unsafe { read_str(section) }.is_some_and(config::is_color_override_section)
}

/// Whether the config file sets option `key` (a dotted key, as `PyTTYConfigOption::key`),
/// also to its default or to a value that pytty skips (a config problem). The value of
/// such an option is empty, so a settings row shows a reset button when this is true;
/// `pytty_app_set_config(app, key, "")` removes the entry.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `key` is a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_config_is_set(app: *mut PyTTYApp, key: *const c_char) -> bool {
    let app = unsafe { self::app(app) };
    unsafe { read_str(key) }.is_some_and(|key| app.ws.config().is_set(key))
}

/// Sets one option in the config file (comments kept) and applies it; `value` is a TOML
/// literal, empty to reset to the default. On failure returns false and, if `error` is not
/// NULL, stores an owned message there (`pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `key` and `value` are valid strings; `error`
/// is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_set_config(
    app: *mut PyTTYApp,
    key: *const c_char,
    value: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    // SAFETY: guaranteed by the caller.
    let fail = |message: String| unsafe { crate::fail(error, &message) };
    let (Some(key), Some(value)) = (unsafe { read_str(key) }, unsafe { read_str(value) }) else {
        return fail("key and value must be UTF-8".into());
    };
    let value = match ConfigValue::parse(value) {
        Ok(value) => value,
        Err(err) => return fail(err),
    };
    match app.ws.set_config(key, value) {
        Ok(()) => true,
        Err(err) => fail(err.to_string()),
    }
}

/// Replaces `config.toml` atomically with the default template and reloads. Custom colour
/// scheme files in `themes/` are kept.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_reset_all_settings(
    app: *mut PyTTYApp,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    match app.ws.reset_all_settings() {
        Ok(()) => true,
        Err(err) => unsafe { crate::fail(error, &err.to_string()) },
    }
}

/// The config file path (owned), or NULL without one.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_config_path(app: *mut PyTTYApp) -> *mut c_char {
    unsafe { self::app(app) }
        .ws
        .config_path()
        .map_or(std::ptr::null_mut(), |p| owned_string(&p.to_string_lossy()))
}

/// A colour scheme a picker lists, with its swatch colours in dark and light mode.
/// Strings valid during the callback.
#[repr(C)]
pub struct PyTTYColorScheme {
    /// What `theme.dark` / `theme.light` name it by.
    pub name: *const c_char,
    pub title: *const c_char,
    pub dark: bool,
    pub builtin: bool,
    /// Swatch background in dark mode (0xRRGGBB).
    pub dark_background: u32,
    /// The 8 normal ANSI colours in dark mode (0xRRGGBB).
    pub dark_palette: [u32; 8],
    /// Swatch background in light mode (0xRRGGBB).
    pub light_background: u32,
    /// The 8 normal ANSI colours in light mode (0xRRGGBB).
    pub light_palette: [u32; 8],
}

pub type PyTTYColorSchemeCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, scheme: *const PyTTYColorScheme)>;

/// Built-in schemes and the files in the themes directory next to the config.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_color_schemes(
    app: *mut PyTTYApp,
    callback: PyTTYColorSchemeCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let themes = app.ws.config_path().map(pytty_core::Config::themes_dir);
    for (scheme, colors) in config::load_color_schemes(themes.as_deref()) {
        let (name, title) = (c_string(&scheme.name), c_string(&scheme.title));
        let dark = colors.theme(Appearance::Dark);
        let light = colors.theme(Appearance::Light);
        let c = PyTTYColorScheme {
            name: name.as_ptr(),
            title: title.as_ptr(),
            dark: scheme.appearance == Appearance::Dark,
            builtin: scheme.builtin,
            dark_background: crate::surface::rgb(dark.background),
            dark_palette: std::array::from_fn(|i| crate::surface::rgb(dark.palette[i])),
            light_background: crate::surface::rgb(light.background),
            light_palette: std::array::from_fn(|i| crate::surface::rgb(light.palette[i])),
        };
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// Resolved colours (0xRRGGBB) for a settings theme preview, with contrast, bold-as-bright,
/// selection and cursor rules already applied by the core.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PyTTYThemePreview {
    pub background: u32,
    pub foreground: u32,
    /// Raw 16 ANSI colours for swatches.
    pub ansi: [u32; 16],
    /// Normal ANSI text 0..8 against `background`.
    pub ansi_text: [u32; 8],
    /// Bold ANSI text 0..8 against `background`.
    pub bold_ansi_text: [u32; 8],
    pub selection_fg: u32,
    pub selection_bg: u32,
    pub cursor_fg: u32,
    pub cursor_bg: u32,
}

/// Resolved preview colours for dark (`dark = true`) or light (`dark = false`) mode.
/// `profile` is NULL or empty for the general `[theme]` settings, else a profile name.
/// `scheme` is NULL or empty to use the configured scheme, else a scheme name to preview in
/// its place (e.g. while hovering an item in a scheme picker) with the active colour layers
/// and contrast rules applied.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `profile` and `scheme` are NULL or valid strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_theme_preview(
    app: *mut PyTTYApp,
    dark: bool,
    profile: *const c_char,
    scheme: *const c_char,
) -> PyTTYThemePreview {
    let app = unsafe { self::app(app) };
    let appearance = if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let profile = unsafe { read_str(profile) }.filter(|s| !s.is_empty());
    let scheme = unsafe { read_str(scheme) }.filter(|s| !s.is_empty());
    let themes = app.ws.config_path().map(pytty_core::Config::themes_dir);
    let preview = app
        .ws
        .config()
        .preview_theme(appearance, profile, scheme, themes.as_deref())
        .preview();
    PyTTYThemePreview {
        background: crate::surface::rgb(preview.background),
        foreground: crate::surface::rgb(preview.foreground),
        ansi: std::array::from_fn(|i| crate::surface::rgb(preview.ansi[i])),
        ansi_text: std::array::from_fn(|i| crate::surface::rgb(preview.ansi_text[i])),
        bold_ansi_text: std::array::from_fn(|i| crate::surface::rgb(preview.bold_ansi_text[i])),
        selection_fg: crate::surface::rgb(preview.selection_fg),
        selection_bg: crate::surface::rgb(preview.selection_bg),
        cursor_fg: crate::surface::rgb(preview.cursor_fg),
        cursor_bg: crate::surface::rgb(preview.cursor_bg),
    }
}

/// Whether window chrome should be dark: `theme.appearance` (system, dark, light) applied
/// to the system appearance the frontend reports.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_chrome_is_dark(app: *mut PyTTYApp, system_dark: bool) -> bool {
    let system = if system_dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    unsafe { self::app(app) }.ws.config().appearance(system) == Appearance::Dark
}

/// A shortcut as a macOS virtual key code plus `PYTTY_MODS_*` bits, for global hotkeys.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PyTTYShortcut {
    /// False when the text is empty or not a valid shortcut.
    pub valid: bool,
    pub keycode: u16,
    pub mods: u16,
}

/// Parses a shortcut (`ctrl+grave`, `cmd+shift+t`, `f12`) into the key's position on a US
/// layout, which is what system-wide hotkey APIs register.
///
/// # Safety
/// `text` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_parse_shortcut(text: *const c_char) -> PyTTYShortcut {
    let Some(chord) = unsafe { read_str(text) }.and_then(|t| t.parse::<KeyChord>().ok()) else {
        return PyTTYShortcut::default();
    };
    let code = match chord.key {
        Key::Code(code) => Some(code),
        Key::Char(c) => us_key(c),
    };
    let Some(keycode) = code.and_then(macos_keycode) else {
        return PyTTYShortcut::default();
    };
    PyTTYShortcut {
        valid: true,
        keycode,
        mods: chord.mods.bits(),
    }
}

/// The physical key typing `c` on a US layout.
fn us_key(c: char) -> Option<KeyCode> {
    let name = match c.to_ascii_lowercase() {
        'a'..='z' => format!("Key{}", c.to_ascii_uppercase()),
        '0'..='9' => format!("Digit{c}"),
        '`' => "Backquote".into(),
        '-' => "Minus".into(),
        '=' => "Equal".into(),
        '[' => "BracketLeft".into(),
        ']' => "BracketRight".into(),
        '\\' => "Backslash".into(),
        ';' => "Semicolon".into(),
        '\'' => "Quote".into(),
        ',' => "Comma".into(),
        '.' => "Period".into(),
        '/' => "Slash".into(),
        ' ' => "Space".into(),
        _ => return None,
    };
    KeyCode::from_w3c(&name)
}

fn macos_keycode(code: KeyCode) -> Option<u16> {
    (0..=0x7f_u16).find(|&native| KeyCode::from_macos(native) == code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_map_to_macos_keycodes() {
        let s = unsafe { pytty_parse_shortcut(c"ctrl+grave".as_ptr()) };
        assert!(s.valid);
        assert_eq!(s.keycode, 0x32);
        assert_eq!(s.mods, crate::PYTTY_MODS_CTRL);
        let s = unsafe { pytty_parse_shortcut(c"cmd+shift+t".as_ptr()) };
        assert_eq!(
            (s.keycode, s.mods),
            (0x11, crate::PYTTY_MODS_SUPER | crate::PYTTY_MODS_SHIFT)
        );
        assert_eq!(
            unsafe { pytty_parse_shortcut(c"f12".as_ptr()) }.keycode,
            0x6f
        );
        assert!(!unsafe { pytty_parse_shortcut(c"".as_ptr()) }.valid);
    }

    /// Key, choices (value, label), note and missing of each `PROFILE` option.
    type ProfileOption = (String, Vec<(String, String)>, String, bool);

    unsafe extern "C" fn collect_profiles(userdata: *mut c_void, option: *const PyTTYConfigOption) {
        let out = unsafe { &mut *userdata.cast::<Vec<ProfileOption>>() };
        let o = unsafe { &*option };
        if o.kind != PyTTYOptionKind::Profile {
            return;
        }
        let text = |s: *const c_char| {
            unsafe { std::ffi::CStr::from_ptr(s) }
                .to_string_lossy()
                .into_owned()
        };
        let choices = (0..o.choice_count)
            .map(|i| unsafe { &*o.choices.add(i) })
            .map(|c| (text(c.value), text(c.label)))
            .collect();
        out.push((text(o.key), choices, text(o.note), o.missing));
    }

    #[test]
    fn profile_options_list_the_profiles() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-profiles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "default_profile = \"Petrus\"\n[profiles.work]\n").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let mut options: Vec<ProfileOption> = Vec::new();
        unsafe { pytty_app_config_options(app, Some(collect_profiles), (&raw mut options).cast()) };
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);

        let pair = |value: &str, label: &str| (value.to_owned(), label.to_owned());
        let (key, choices, note, missing) = &options[0];
        assert_eq!(key, "default_profile");
        assert_eq!(
            choices,
            &[
                pair("", "None"),
                pair("work", "work"),
                pair("Petrus", "Petrus (Missing)")
            ]
        );
        assert!(note.contains("“Petrus”"), "{note}");
        assert!(*missing);
        let (key, choices, note, missing) = &options[1];
        assert_eq!(key, "hotkey.profile");
        assert_eq!(choices, &[pair("", "None"), pair("work", "work")]);
        assert_eq!((note.as_str(), *missing), ("", false));
    }

    /// Key and matched characters of each result.
    type Found = Vec<(String, Vec<u32>)>;

    unsafe extern "C" fn collect_matches(userdata: *mut c_void, item: *const PyTTYOptionMatch) {
        let out = unsafe { &mut *userdata.cast::<Found>() };
        let item = unsafe { &*item };
        let key = unsafe { std::ffi::CStr::from_ptr(item.key) }.to_string_lossy();
        let matched = unsafe { std::slice::from_raw_parts(item.matched, item.matched_count) };
        out.push((key.into_owned(), matched.to_vec()));
    }

    #[test]
    fn searches_the_options_as_the_core() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-search-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let mut found: Found = Vec::new();
        let userdata = (&raw mut found).cast();
        unsafe {
            pytty_app_search_options(app, c"scroll".as_ptr(), Some(collect_matches), userdata)
        };
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);

        let core: Found = pytty_core::Config::default()
            .search_options("scroll")
            .into_iter()
            .map(|m| (m.key, m.matched))
            .collect();
        assert_eq!(found, core);
        assert_eq!(
            found[0],
            ("terminal.scrollback_mb".into(), vec![0, 1, 2, 3, 4, 5])
        );
    }

    unsafe extern "C" fn collect_schemes(userdata: *mut c_void, scheme: *const PyTTYColorScheme) {
        let out = unsafe { &mut *userdata.cast::<Vec<(String, u32, [u32; 8])>>() };
        let s = unsafe { &*scheme };
        let name = unsafe { std::ffi::CStr::from_ptr(s.name) }.to_string_lossy();
        out.push((name.into_owned(), s.dark_background, s.dark_palette));
    }

    #[test]
    fn color_schemes_carry_swatches_and_theme_preview_resolves_overrides() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[theme]\ndark = \"pytty-dark\"\n[colors]\nforeground = \"#abcdef\"\n",
        )
        .unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };

        let mut schemes: Vec<(String, u32, [u32; 8])> = Vec::new();
        unsafe {
            pytty_app_color_schemes(app, Some(collect_schemes), (&raw mut schemes).cast());
        }
        let dracula_swatch = schemes.iter().find(|(n, ..)| n == "dracula").unwrap();
        let dracula_theme = config::builtin_scheme("dracula")
            .unwrap()
            .theme(Appearance::Dark);
        assert_eq!(
            dracula_swatch.1,
            crate::surface::rgb(dracula_theme.background)
        );
        assert_eq!(
            dracula_swatch.2[1],
            crate::surface::rgb(dracula_theme.palette[1])
        );

        let current =
            unsafe { pytty_app_theme_preview(app, true, std::ptr::null(), std::ptr::null()) };
        let hovered =
            unsafe { pytty_app_theme_preview(app, true, std::ptr::null(), c"dracula".as_ptr()) };
        assert_ne!(current.background, hovered.background);
        assert_eq!(
            hovered.background,
            crate::surface::rgb(dracula_theme.background)
        );
        assert_eq!(hovered.foreground, 0xabcdef);

        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}
