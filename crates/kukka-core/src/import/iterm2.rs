//! Import iTerm2 settings: profiles (font, colours, cursor, transparency, directory,
//! command, badge, triggers, smart selection rules, automatic profile switching), the
//! hotkey window and the global settings kukka has. iTerm2's preferences (a binary plist)
//! and dynamic profiles (JSON or plist) are only read, never written.
//!
//! Every iTerm2 profile becomes a `[profiles.<name>]` table and the default one becomes
//! `default_profile`; settings kukka keeps globally (cursor, window, bell...) come from the
//! default profile. Colours become scheme files in the themes directory. Everything that
//! could not be carried over is listed in [`ImportPlan::skipped`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use plist::{Dictionary, Value};
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table};

use crate::config::file::{edit, write_atomically};
use crate::config::schema::{ConfigValue, validate};
use crate::config::schemes::{ColorScheme, iterm2_colors};
use crate::config::{Config, ConfigError, ConfigFile, TEMPLATE};

/// Where iTerm2 keeps its settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    /// `~/Library/Preferences/com.googlecode.iterm2.plist`.
    pub plist: Option<PathBuf>,
    /// `~/Library/Application Support/iTerm2/DynamicProfiles`.
    pub dynamic_profiles: Option<PathBuf>,
}

impl Sources {
    /// iTerm2's files in their usual places, those that exist.
    pub fn detect() -> Self {
        let home = etcetera::home_dir().ok();
        Self {
            plist: home
                .as_ref()
                .map(|h| h.join("Library/Preferences/com.googlecode.iterm2.plist"))
                .filter(|p| p.is_file()),
            dynamic_profiles: home
                .map(|h| h.join("Library/Application Support/iTerm2/DynamicProfiles"))
                .filter(|p| p.is_dir()),
        }
    }

    /// Whether there is anything to import (for offering it on first launch).
    pub fn is_empty(&self) -> bool {
        self.plist.is_none() && self.dynamic_profiles.is_none()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("cannot read {path}: {message}")]
    Read { path: PathBuf, message: String },
    #[error("nothing to import: no iTerm2 profiles found")]
    Nothing,
    #[error(transparent)]
    Config(#[from] ConfigError),
}

/// A setting that was not carried over, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    /// The iTerm2 profile it belongs to; `None` for global settings.
    pub profile: Option<String>,
    pub setting: String,
    pub reason: String,
}

/// What an import would change. Nothing is written until [`ImportPlan::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPlan {
    pub config_path: PathBuf,
    /// The config file now (the commented template when it does not exist yet).
    pub old_text: String,
    pub new_text: String,
    /// Colour scheme files to write into the themes directory.
    pub scheme_files: Vec<(PathBuf, String)>,
    /// Imported profile names.
    pub profiles: Vec<String>,
    pub triggers: usize,
    pub link_rules: usize,
    pub skipped: Vec<Skipped>,
}

impl ImportPlan {
    /// A unified diff of the config file, then the scheme files that would be written.
    pub fn diff(&self) -> String {
        let path = self.config_path.display().to_string();
        let mut out = similar::TextDiff::from_lines(&self.old_text, &self.new_text)
            .unified_diff()
            .context_radius(2)
            .header(&path, &path)
            .to_string();
        for (file, text) in &self.scheme_files {
            out.push_str(&format!(
                "\n+++ {} (new colour scheme, {} lines)\n",
                file.display(),
                text.lines().count()
            ));
        }
        out
    }

    /// The skipped settings as a short table.
    pub fn skipped_table(&self) -> String {
        if self.skipped.is_empty() {
            return "Everything was imported.\n".into();
        }
        let rows: Vec<[String; 3]> = self
            .skipped
            .iter()
            .map(|s| {
                [
                    s.profile.clone().unwrap_or_else(|| "(global)".into()),
                    s.setting.clone(),
                    s.reason.clone(),
                ]
            })
            .collect();
        let header = [
            "Profile".to_owned(),
            "Setting".to_owned(),
            "Not imported because".to_owned(),
        ];
        let widths: Vec<usize> = (0..3)
            .map(|i| {
                rows.iter()
                    .chain([&header])
                    .map(|r| r[i].chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let line = |r: &[String; 3]| {
            format!(
                "{:w0$}  {:w1$}  {}\n",
                r[0],
                r[1],
                r[2],
                w0 = widths[0],
                w1 = widths[1]
            )
        };
        let mut out = line(&header);
        for row in &rows {
            out.push_str(&line(row));
        }
        out
    }

    /// Write the scheme files and the config file (atomically; the running app reloads it).
    pub fn apply(&self) -> Result<Config, ImportError> {
        for (path, text) in &self.scheme_files {
            write_atomically(path, text)?;
        }
        Ok(ConfigFile::new(self.config_path.clone()).write_text(&self.new_text)?)
    }
}

/// Plan importing `sources` into the config file at `config_path`.
pub fn plan(sources: &Sources, config_path: &Path) -> Result<ImportPlan, ImportError> {
    let loaded = load(sources)?;
    if loaded.profiles.is_empty() {
        return Err(ImportError::Nothing);
    }
    let old_text = match std::fs::read_to_string(config_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => TEMPLATE.to_owned(),
        Err(err) => {
            return Err(ImportError::Read {
                path: config_path.to_owned(),
                message: err.to_string(),
            });
        }
    };
    let doc: DocumentMut = old_text.parse().map_err(|err: toml_edit::TomlError| {
        ConfigError::Parse(
            crate::config::ConfigDiagnostic::new(err.to_string()).in_file(Some(config_path)),
        )
    })?;
    let mut import = Import {
        doc,
        themes_dir: Config::themes_dir(config_path),
        scheme_files: Vec::new(),
        profiles: Vec::new(),
        triggers: 0,
        link_rules: 0,
        skipped: Vec::new(),
    };
    import.run(&loaded);
    place_new_tables(&mut import.doc);
    let new_text = import.doc.to_string();
    // The result must load; a mapping bug must never leave a broken config behind.
    Config::parse(&new_text, Some(config_path))?;
    Ok(ImportPlan {
        config_path: config_path.to_owned(),
        old_text,
        new_text,
        scheme_files: import.scheme_files,
        profiles: import.profiles,
        triggers: import.triggers,
        link_rules: import.link_rules,
        skipped: import.skipped,
    })
}

// ---- reading -------------------------------------------------------------------------

struct Profile {
    name: String,
    guid: String,
    dict: Dictionary,
}

struct Loaded {
    profiles: Vec<Profile>,
    default_guid: Option<String>,
    globals: Dictionary,
}

fn read_error(path: &Path, message: impl ToString) -> ImportError {
    ImportError::Read {
        path: path.to_owned(),
        message: message.to_string(),
    }
}

fn load(sources: &Sources) -> Result<Loaded, ImportError> {
    let mut loaded = Loaded {
        profiles: Vec::new(),
        default_guid: None,
        globals: Dictionary::new(),
    };
    if let Some(path) = &sources.plist {
        let value = Value::from_file(path).map_err(|e| read_error(path, e))?;
        let root = value
            .into_dictionary()
            .ok_or_else(|| read_error(path, "not a dictionary"))?;
        loaded.default_guid = string(&root, "Default Bookmark Guid").map(str::to_owned);
        if let Some(Value::Array(bookmarks)) = root.get("New Bookmarks") {
            for dict in bookmarks.iter().filter_map(Value::as_dictionary) {
                push_profile(&mut loaded.profiles, dict.clone());
            }
        }
        loaded.globals = root;
    }
    if let Some(dir) = &sources.dynamic_profiles {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| read_error(dir, e))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && !p
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .collect();
        files.sort();
        for file in files {
            let value = read_dynamic(&file)?;
            let Some(Value::Array(list)) = value.as_dictionary().and_then(|d| d.get("Profiles"))
            else {
                continue;
            };
            for dict in list.iter().filter_map(Value::as_dictionary) {
                // A dynamic profile starts from its parent (by name), else the default.
                let parent = string(dict, "Dynamic Profile Parent Name")
                    .and_then(|name| loaded.profiles.iter().find(|p| p.name == name))
                    .or_else(|| {
                        let default = loaded.default_guid.as_deref()?;
                        loaded.profiles.iter().find(|p| p.guid == default)
                    });
                let mut merged = parent.map(|p| p.dict.clone()).unwrap_or_default();
                for (key, value) in dict {
                    merged.insert(key.clone(), value.clone());
                }
                push_profile(&mut loaded.profiles, merged);
            }
        }
    }
    Ok(loaded)
}

fn push_profile(profiles: &mut Vec<Profile>, dict: Dictionary) {
    let name = string(&dict, "Name").unwrap_or("Default").trim().to_owned();
    let guid = string(&dict, "Guid").unwrap_or_default().to_owned();
    // A later definition of the same profile wins (dynamic profiles override).
    profiles.retain(|p| p.name != name && (guid.is_empty() || p.guid != guid));
    profiles.push(Profile { name, guid, dict });
}

/// A dynamic profiles file: JSON (the common form) or a property list.
fn read_dynamic(path: &Path) -> Result<Value, ImportError> {
    let bytes = std::fs::read(path).map_err(|e| read_error(path, e))?;
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
        let json: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| read_error(path, e))?;
        Ok(json_to_plist(json))
    } else {
        Value::from_reader(std::io::Cursor::new(bytes)).map_err(|e| read_error(path, e))
    }
}

fn json_to_plist(value: serde_json::Value) -> Value {
    use serde_json::Value as J;
    match value {
        J::Null => Value::String(String::new()),
        J::Bool(b) => Value::Boolean(b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i.into()),
            None => Value::Real(n.as_f64().unwrap_or_default()),
        },
        J::String(s) => Value::String(s),
        J::Array(items) => Value::Array(items.into_iter().map(json_to_plist).collect()),
        J::Object(map) => {
            let mut dict = Dictionary::new();
            for (key, value) in map {
                dict.insert(key, json_to_plist(value));
            }
            Value::Dictionary(dict)
        }
    }
}

fn string<'a>(dict: &'a Dictionary, key: &str) -> Option<&'a str> {
    dict.get(key)?.as_string()
}

fn number(dict: &Dictionary, key: &str) -> Option<f64> {
    match dict.get(key)? {
        Value::Real(r) => Some(*r),
        // Plist integers are small settings here; the conversion is exact.
        Value::Integer(i) => i.as_signed().map(|i| i as f64),
        Value::Boolean(b) => Some(f64::from(u8::from(*b))),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn integer(dict: &Dictionary, key: &str) -> Option<i64> {
    match dict.get(key)? {
        Value::Integer(i) => i.as_signed(),
        // Whole-number reals only; the cast is exact for settings-sized values.
        Value::Real(r) if r.fract() == 0.0 && r.abs() < 1e12 => Some(*r as i64),
        Value::Boolean(b) => Some(i64::from(*b)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn boolean(dict: &Dictionary, key: &str) -> Option<bool> {
    match dict.get(key)? {
        Value::Boolean(b) => Some(*b),
        Value::Integer(i) => i.as_signed().map(|i| i != 0),
        Value::String(s) => match s.as_str() {
            "Yes" | "YES" | "true" | "1" => Some(true),
            "No" | "NO" | "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

// ---- mapping ---------------------------------------------------------------------------

struct Import {
    doc: DocumentMut,
    themes_dir: PathBuf,
    scheme_files: Vec<(PathBuf, String)>,
    profiles: Vec<String>,
    triggers: usize,
    link_rules: usize,
    skipped: Vec<Skipped>,
}

impl Import {
    fn skip(&mut self, profile: Option<&str>, setting: &str, reason: impl Into<String>) {
        let skipped = Skipped {
            profile: profile.map(str::to_owned),
            setting: setting.to_owned(),
            reason: reason.into(),
        };
        if !self.skipped.contains(&skipped) {
            self.skipped.push(skipped);
        }
    }

    /// Set a schema option (validated) in the document.
    fn set(&mut self, profile: Option<&str>, key: &str, value: impl Into<ConfigValue>) {
        let Some(option) = Config::schema().into_iter().find(|o| o.key == key) else {
            self.skip(profile, key, "kukka has no such setting");
            return;
        };
        match validate(option.kind, value.into()) {
            Ok(value) => {
                let keys: Vec<&str> = key.split('.').collect();
                if let Err(message) = edit(&mut self.doc, &keys, value.to_toml()) {
                    self.skip(profile, key, message);
                }
            }
            Err(message) => self.skip(profile, key, message),
        }
    }

    fn run(&mut self, loaded: &Loaded) {
        let default = loaded
            .default_guid
            .as_deref()
            .and_then(|guid| loaded.profiles.iter().find(|p| p.guid == guid))
            .or(loaded.profiles.first());
        let existing: BTreeSet<String> = self
            .doc
            .get("profiles")
            .and_then(Item::as_table_like)
            .map(|t| t.iter().map(|(k, _)| k.to_owned()).collect())
            .unwrap_or_default();
        for profile in &loaded.profiles {
            if existing.contains(&profile.name) {
                self.skip(
                    Some(&profile.name),
                    "profile",
                    "a kukka profile with this name exists; left as it is",
                );
                continue;
            }
            let is_default = default.is_some_and(|d| std::ptr::eq(d, profile));
            self.profile(profile, is_default);
            if is_default {
                self.global_from_default(profile);
            }
        }
        if let Some(default) = default
            && !existing.contains(&default.name)
        {
            self.set(None, "default_profile", default.name.as_str());
        }
        if let Some(profile) = loaded.profiles.iter().find(|p| has_hotkey(&p.dict)) {
            self.hotkey(profile);
        }
        self.globals(&loaded.globals);
    }

    /// A `[profiles.<name>]` table, its colour scheme, triggers and switching rules.
    fn profile(&mut self, profile: &Profile, is_default: bool) {
        let name = profile.name.as_str();
        let d = &profile.dict;
        let mut table = Table::new();

        if let Some((family, size, guessed)) = string(d, "Normal Font").and_then(parse_font) {
            table["font_family"] = toml_edit::value(family.as_str());
            table["font_size"] = toml_edit::value(size);
            if guessed {
                self.skip(
                    Some(name),
                    "Normal Font",
                    format!("PostScript name converted to family \"{family}\": check it"),
                );
            }
        }
        if boolean(d, "Use Non-ASCII Font") == Some(true) {
            self.skip(Some(name), "Non Ascii Font", "use `font.fallback` instead");
        }

        // Colours: a scheme file per profile, dual when it uses separate light/dark colours.
        let separate = boolean(d, "Use Separate Colors for Light and Dark Mode") == Some(true);
        if let Some(scheme) = iterm2_colors(d, separate) {
            let (dark, light) = self.write_scheme(name, &scheme);
            table["dark_theme"] = toml_edit::value(dark.as_str());
            table["light_theme"] = toml_edit::value(light.as_str());
        }

        // Command and working directory.
        match string(d, "Custom Command") {
            Some("Yes" | "Custom Shell") => {
                if let Some(words) = string(d, "Command")
                    .and_then(shlex::split)
                    .filter(|w| !w.is_empty())
                {
                    table["command"] =
                        toml_edit::value(words.iter().map(String::as_str).collect::<Array>());
                }
            }
            Some("No") | None => {}
            Some(other) => self.skip(
                Some(name),
                "Command",
                format!("\"{other}\" commands are not supported"),
            ),
        }
        match string(d, "Custom Directory") {
            Some("Yes") => {
                if let Some(dir) = string(d, "Working Directory").filter(|s| !s.is_empty()) {
                    table["cwd"] = toml_edit::value(dir);
                }
            }
            Some("Recycle") => {
                self.skip(
                    Some(name),
                    "Working Directory",
                    "kukka always reuses the current pane's directory for new tabs and splits",
                );
            }
            Some("Advanced") => self.skip(
                Some(name),
                "Working Directory",
                "per-window/tab/split directories are not supported",
            ),
            _ => {}
        }

        if let Some(badge) = string(d, "Badge Text").filter(|s| !s.is_empty()) {
            if badge.contains("\\(") {
                self.skip(
                    Some(name),
                    "Badge Text",
                    "interpolated values \\(...) are shown literally",
                );
            }
            table["badge"] = toml_edit::value(badge);
        }

        let rules = self.switching_rules(name, d);
        if !rules.is_empty() {
            table["when"] = toml_edit::value(rules);
        }

        let scope = (!is_default).then_some(name);
        self.triggers_of(name, d, scope);
        if is_default {
            self.smart_selection(name, d);
        } else if d.get("Smart Selection Rules").is_some_and(has_custom_rules) {
            self.skip(
                Some(name),
                "Smart Selection Rules",
                "rules are global in kukka; only the default profile's are imported",
            );
        }

        let profiles = self.doc.entry("profiles").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        if let Some(profiles) = profiles.as_table_like_mut() {
            profiles.insert(name, Item::Table(table));
            self.profiles.push(name.to_owned());
        }
    }

    /// Settings kukka keeps for all sessions, from the default profile.
    fn global_from_default(&mut self, profile: &Profile) {
        let name = Some(profile.name.as_str());
        let d = &profile.dict;
        if let Some(t) = integer(d, "Cursor Type") {
            match t {
                0 => self.set(name, "terminal.cursor_style", "underline"),
                1 => self.set(name, "terminal.cursor_style", "bar"),
                2 => self.set(name, "terminal.cursor_style", "block"),
                _ => {}
            }
        }
        if let Some(blink) = boolean(d, "Blinking Cursor") {
            self.set(name, "terminal.cursor_blink", blink);
        }
        let left = integer(d, "Option Key Sends").is_some_and(|v| v != 0);
        let right = integer(d, "Right Option Key Sends").is_some_and(|v| v != 0);
        let option = match (left, right) {
            (true, true) => "both",
            (true, false) => "left",
            (false, true) => "right",
            (false, false) => "none",
        };
        self.set(name, "terminal.option_as_alt", option);
        match d.get("Close Sessions On End") {
            Some(Value::Boolean(close)) => self.set(name, "terminal.close_on_exit", *close),
            Some(_) => match integer(d, "Close Sessions On End") {
                Some(0 | 1) => self.set(name, "terminal.close_on_exit", true),
                Some(2) => self.skip(
                    name,
                    "Close Sessions On End",
                    "restarting the session is not supported",
                ),
                _ => {}
            },
            None => {}
        }
        if let Some(transparency) = number(d, "Transparency").filter(|t| *t > 0.0) {
            self.set(
                name,
                "window.opacity",
                ((1.0 - transparency) * 100.0).round() / 100.0,
            );
        }
        if let Some(blur) = boolean(d, "Blur") {
            self.set(name, "window.blur", blur);
        }
        if let Some(columns) = integer(d, "Columns") {
            self.set(name, "window.columns", columns);
        }
        if let Some(rows) = integer(d, "Rows") {
            self.set(name, "window.rows", rows);
        }
        if let Some(ligatures) = boolean(d, "ASCII Ligatures") {
            self.set(name, "font.ligatures", ligatures);
        }
        if let Some(spacing) = number(d, "Horizontal Spacing").filter(|s| (*s - 1.0).abs() > 1e-6) {
            self.set(name, "font.cell_width", spacing);
        }
        if let Some(spacing) = number(d, "Vertical Spacing").filter(|s| (*s - 1.0).abs() > 1e-6) {
            self.set(name, "font.line_height", spacing);
        }
        let silence = boolean(d, "Silence Bell").unwrap_or(false);
        let visual = boolean(d, "Visual Bell").unwrap_or(false);
        let bell = match (silence, visual) {
            (true, true) => "visual",
            (true, false) => "none",
            (false, true) => "both",
            (false, false) => "sound",
        };
        self.set(name, "notifications.bell", bell);
        if boolean(d, "Unlimited Scrollback") == Some(true)
            || integer(d, "Scrollback Lines").is_some()
        {
            self.skip(
                name,
                "Scrollback Lines",
                "kukka's scrollback is a memory budget (`terminal.scrollback_mb`)",
            );
        }
        if number(d, "Minimum Contrast").is_some_and(|c| c > 0.0) {
            self.skip(
                name,
                "Minimum Contrast",
                "iTerm2's scale differs; set `terminal.minimum_contrast` (a WCAG ratio)",
            );
        }
        if d.get("Background Image Location")
            .and_then(Value::as_string)
            .is_some_and(|s| !s.is_empty())
        {
            self.skip(
                name,
                "Background Image",
                "background images are not supported yet",
            );
        }
    }

    fn hotkey(&mut self, profile: &Profile) {
        let name = Some(profile.name.as_str());
        let d = &profile.dict;
        let key = string(d, "HotKey Characters Ignoring Modifiers")
            .or_else(|| string(d, "HotKey Characters"))
            .unwrap_or_default();
        let flags = integer(d, "HotKey Modifier Flags").unwrap_or(0);
        match hotkey_chord(key, flags) {
            Some(chord) => self.set(name, "hotkey.shortcut", chord),
            None => self.skip(
                name,
                "HotKey",
                "the shortcut's key could not be converted; set `hotkey.shortcut`",
            ),
        }
        self.set(name, "hotkey.profile", profile.name.as_str());
        let window_type = integer(d, "Window Type").unwrap_or(0);
        let (position, percent_key) = match window_type {
            2 | 9 => ("top", "Height Percentage"),
            5 | 8 => ("bottom", "Height Percentage"),
            6 | 10 => ("left", "Width Percentage"),
            7 | 11 => ("right", "Width Percentage"),
            1 | 4 | 15 | 16 => ("fullscreen", ""),
            _ => ("center", "Height Percentage"),
        };
        self.set(name, "hotkey.position", position);
        if let Some(percent) = integer(d, percent_key).filter(|p| (10..=100).contains(p)) {
            self.set(name, "hotkey.size", percent);
        }
        if let Some(autohide) = boolean(d, "HotKey Window AutoHides") {
            self.set(name, "hotkey.hide_on_focus_loss", autohide);
        }
        if let Some(space) = integer(d, "Space") {
            self.set(name, "hotkey.all_workspaces", space == -1);
        }
    }

    fn globals(&mut self, globals: &Dictionary) {
        if let Some(copy) = boolean(globals, "CopySelection") {
            self.set(None, "clipboard.copy_on_select", copy);
        }
        if let Some(prompt) = boolean(globals, "PromptOnQuit") {
            // iTerm2 asks when quitting; kukka asks when closing windows with programs running.
            self.set(None, "window.confirm_close", prompt);
        }
        if boolean(globals, "Hotkey") == Some(true) {
            self.skip(
                None,
                "Hotkey",
                "the app-wide show/hide hotkey is not supported; use the hotkey window",
            );
        }
    }

    /// Write `scheme` as `themes/iterm2-<name>.toml` (and `-light`); returns the dark and
    /// light scheme names.
    fn write_scheme(&mut self, profile: &str, scheme: &ColorScheme) -> (String, String) {
        let base = format!("iterm2-{}", slug(profile));
        let mut write = |name: &str, colors: &crate::config::ColorLayer| {
            let text = format!(
                "# Imported from the iTerm2 profile \"{profile}\".\n\n{}",
                colors.to_toml()
            );
            let path = self.themes_dir.join(format!("{name}.toml"));
            self.scheme_files.retain(|(p, _)| *p != path);
            self.scheme_files.push((path, text));
        };
        write(&base, &scheme.colors);
        match &scheme.light {
            Some(light) => {
                let light_name = format!("{base}-light");
                write(&light_name, light);
                (base, light_name)
            }
            None => (base.clone(), base),
        }
    }

    /// iTerm2's "Bound Hosts" (automatic profile switching) as `when` rules.
    fn switching_rules(&mut self, profile: &str, d: &Dictionary) -> Array {
        let mut rules = Array::new();
        let Some(Value::Array(hosts)) = d.get("Bound Hosts") else {
            return rules;
        };
        for rule in hosts.iter().filter_map(Value::as_string) {
            match parse_rule(rule) {
                Some(parsed) => {
                    let mut table = InlineTable::new();
                    for (key, value) in [
                        ("host", parsed.host),
                        ("user", parsed.user),
                        ("cwd", parsed.path),
                        ("command", parsed.job),
                    ] {
                        if let Some(value) = value {
                            table.insert(key, value.into());
                        }
                    }
                    rules.push(table);
                }
                None => self.skip(
                    Some(profile),
                    &format!("Bound Hosts \"{rule}\""),
                    "expression rules are not supported",
                ),
            }
        }
        rules
    }

    fn triggers_of(&mut self, profile: &str, d: &Dictionary, scope: Option<&str>) {
        let Some(Value::Array(list)) = d.get("Triggers") else {
            return;
        };
        for trigger in list.iter().filter_map(Value::as_dictionary) {
            if boolean(trigger, "disabled") == Some(true) {
                continue;
            }
            let regex = string(trigger, "regex").unwrap_or_default();
            let class = string(trigger, "action").unwrap_or_default();
            let label = format!("Trigger {class} \"{regex}\"");
            if regex.is_empty() {
                continue;
            }
            const KNOWN: &[&str] = &[
                "HighlightTrigger",
                "iTermUserNotificationTrigger",
                "AlertTrigger",
                "GrowlTrigger",
                "SendTextTrigger",
                "MarkTrigger",
            ];
            if !KNOWN.contains(&class) {
                let what = class
                    .trim_start_matches("iTerm")
                    .trim_end_matches("Trigger");
                self.skip(
                    Some(profile),
                    &label,
                    format!("kukka has no \"{what}\" trigger action"),
                );
                continue;
            }
            if let Err(err) = regex::Regex::new(regex) {
                self.skip(
                    Some(profile),
                    &label,
                    format!("the regex does not work in kukka ({})", regex_problem(&err)),
                );
                continue;
            }
            let param = backrefs(string(trigger, "parameter").unwrap_or_default());
            let mut table = Table::new();
            table["regex"] = toml_edit::value(regex);
            match class {
                "HighlightTrigger" => {
                    let (fg, bg) =
                        highlight_colors(string(trigger, "parameter").unwrap_or_default());
                    if fg.is_none() && bg.is_none() {
                        self.skip(
                            Some(profile),
                            &label,
                            "the highlight colours could not be read",
                        );
                        continue;
                    }
                    table["action"] = toml_edit::value("highlight");
                    if let Some(bg) = bg {
                        table["color"] = toml_edit::value(bg);
                    }
                    if let Some(fg) = fg {
                        table["text_color"] = toml_edit::value(fg);
                    }
                }
                "iTermUserNotificationTrigger" | "AlertTrigger" | "GrowlTrigger" => {
                    table["action"] = toml_edit::value("notify");
                    if !param.is_empty() {
                        table["text"] = toml_edit::value(param.as_str());
                    }
                }
                "SendTextTrigger" => {
                    table["action"] = toml_edit::value("send_text");
                    table["text"] = toml_edit::value(param.as_str());
                }
                "MarkTrigger" => table["action"] = toml_edit::value("mark"),
                other => {
                    let what = other
                        .trim_start_matches("iTerm")
                        .trim_end_matches("Trigger");
                    self.skip(
                        Some(profile),
                        &label,
                        format!("kukka has no \"{what}\" trigger action"),
                    );
                    continue;
                }
            }
            if boolean(trigger, "partial") == Some(true) {
                table["instant"] = toml_edit::value(true);
            }
            if let Some(scope) = scope {
                table["profile"] = toml_edit::value(scope);
            }
            if self.push_unique("triggers", table) {
                self.triggers += 1;
            }
        }
    }

    /// The default profile's smart selection rules that open something, as link rules.
    /// iTerm2's built-in rules (no actions) are covered by kukka's own.
    fn smart_selection(&mut self, profile: &str, d: &Dictionary) {
        let Some(Value::Array(rules)) = d.get("Smart Selection Rules") else {
            return;
        };
        for (index, rule) in rules.iter().filter_map(Value::as_dictionary).enumerate() {
            let Some(Value::Array(actions)) = rule.get("actions") else {
                continue;
            };
            let Some(action) = actions.iter().filter_map(Value::as_dictionary).next() else {
                continue;
            };
            let regex = string(rule, "regex").unwrap_or_default();
            let name = string(rule, "notes")
                .filter(|n| !n.is_empty())
                .map_or_else(|| format!("iterm2-{index}"), str::to_owned);
            let label = format!("Smart Selection \"{name}\"");
            if let Err(err) = regex::Regex::new(regex) {
                self.skip(
                    Some(profile),
                    &label,
                    format!("the regex does not work in kukka ({})", regex_problem(&err)),
                );
                continue;
            }
            let mut table = Table::new();
            table["name"] = toml_edit::value(name.as_str());
            table["regex"] = toml_edit::value(regex);
            let parameter = backrefs(string(action, "parameter").unwrap_or_default());
            match integer(action, "action") {
                Some(1) => table["url"] = toml_edit::value(parameter.as_str()),
                Some(0) => table["action"] = toml_edit::value("file"),
                Some(6) => table["action"] = toml_edit::value("select"),
                _ => {
                    self.skip(
                        Some(profile),
                        &label,
                        "only rules that open a URL or file are supported",
                    );
                    continue;
                }
            }
            let links = self.doc.entry("links").or_insert_with(toml_edit::table);
            if links.as_table_like().is_none() {
                continue;
            }
            if self.push_unique_in(&["links", "rules"], table) {
                self.link_rules += 1;
            }
        }
    }

    fn push_unique(&mut self, key: &str, table: Table) -> bool {
        self.push_unique_in(&[key], table)
    }

    /// Append to an array of tables unless an equal entry is there (same regex and action).
    fn push_unique_in(&mut self, keys: &[&str], mut table: Table) -> bool {
        let (leaf, parents) = keys.split_last().expect("a key");
        // Right after the parent table (`[links]`); new top-level tables go at the end.
        let position = parents
            .first()
            .and_then(|first| self.doc.get(first))
            .and_then(Item::as_table)
            .and_then(Table::position);
        table.set_position(position);
        let mut parent: &mut dyn toml_edit::TableLike = self.doc.as_table_mut();
        for key in parents {
            let Some(next) = parent.get_mut(key).and_then(Item::as_table_like_mut) else {
                return false;
            };
            parent = next;
        }
        let entry = parent
            .entry(leaf)
            .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
        let Some(array) = entry.as_array_of_tables_mut() else {
            return false;
        };
        let same = |t: &Table| {
            ["regex", "action", "url", "profile"]
                .iter()
                .all(|k| t.get(k).and_then(Item::as_str) == table.get(k).and_then(Item::as_str))
        };
        if array.iter().any(same) {
            return false;
        }
        array.push(table);
        true
    }
}

/// Give new tables positions after the existing ones, in the order they were added
/// (toml_edit would otherwise print them first), and move comments that ended the file
/// (they belong to its last table) above the first of them.
fn place_new_tables(doc: &mut DocumentMut) {
    fn last_position(table: &Table) -> isize {
        let mut last = table.position().unwrap_or(0);
        for (_, item) in table.iter() {
            match item {
                Item::Table(t) => last = last.max(last_position(t)),
                Item::ArrayOfTables(a) => {
                    for t in a.iter() {
                        last = last.max(last_position(t));
                    }
                }
                _ => {}
            }
        }
        last
    }
    fn assign(table: &mut Table, next: &mut isize, trailing: &mut Option<String>) {
        let place = |t: &mut Table, next: &mut isize, trailing: &mut Option<String>| {
            if t.position().is_none() {
                t.set_position(Some(*next));
                *next += 1;
                if !t.is_implicit()
                    && let Some(comments) = trailing.take()
                {
                    let prefix = t
                        .decor()
                        .prefix()
                        .and_then(|p| p.as_str())
                        .unwrap_or("\n")
                        .to_owned();
                    t.decor_mut().set_prefix(format!("{comments}{prefix}"));
                }
            }
        };
        for (_, item) in table.iter_mut() {
            match item {
                Item::Table(t) => {
                    place(t, next, trailing);
                    assign(t, next, trailing);
                }
                Item::ArrayOfTables(a) => {
                    for t in a.iter_mut() {
                        place(t, next, trailing);
                        assign(t, next, trailing);
                    }
                }
                _ => {}
            }
        }
    }
    let mut next = last_position(doc.as_table()) + 1;
    let comments = doc.trailing().as_str().unwrap_or_default().to_owned();
    let mut trailing = (!comments.trim().is_empty()).then_some(comments);
    assign(doc.as_table_mut(), &mut next, &mut trailing);
    if trailing.is_none() {
        doc.set_trailing("");
    }
}

fn has_hotkey(d: &Dictionary) -> bool {
    boolean(d, "Has Hotkey") == Some(true)
}

fn has_custom_rules(value: &Value) -> bool {
    value.as_array().is_some_and(|rules| {
        rules.iter().filter_map(Value::as_dictionary).any(|r| {
            r.get("actions")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
        })
    })
}

/// `"JetBrainsMono-Regular 13"` as a family, size and whether the family name is a guess
/// (the font is not installed here).
fn parse_font(spec: &str) -> Option<(String, f64, bool)> {
    let (name, size) = spec.trim().rsplit_once(' ')?;
    let size: f64 = size.parse().ok()?;
    // The installed font knows its family; for fonts not installed here, guess. Only
    // names that had to be split into words are guesses ("Menlo" is certain).
    Some(match kukka_text::family_for_postscript_name(name) {
        Some(family) => (family, size, false),
        None => {
            let family = family_from_postscript(name);
            let guessed = family.contains(' ');
            (family, size, guessed)
        }
    })
}

/// Guess a family from a PostScript name: drop the style suffix and split CamelCase
/// (`SourceCodePro-Regular` is `Source Code Pro`, `SFMono-Bold` is `SF Mono`).
pub(crate) fn family_from_postscript(postscript: &str) -> String {
    const STYLES: &[&str] = &[
        "Regular",
        "Bold",
        "Italic",
        "BoldItalic",
        "Medium",
        "Light",
        "Thin",
        "Book",
        "Retina",
        "SemiBold",
        "Semibold",
        "ExtraLight",
        "ExtraBold",
        "Black",
        "Heavy",
        "Oblique",
        "Text",
        "Roman",
        "Normal",
    ];
    // Brand names that are CamelCase themselves.
    const WORDS: &[&str] = &[
        "JetBrains",
        "DejaVu",
        "PragmataPro",
        "MesloLGS",
        "MesloLGM",
        "MesloLGL",
    ];
    let mut parts: Vec<&str> = postscript.split('-').collect();
    if parts.len() > 1 && parts.last().is_some_and(|last| STYLES.contains(last)) {
        parts.pop();
    }
    let mut words = Vec::new();
    for part in parts {
        let mut rest = part;
        let mut current = String::new();
        while !rest.is_empty() {
            if let Some(word) = WORDS.iter().find(|w| rest.starts_with(**w)) {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
                words.push((*word).to_owned());
                rest = &rest[word.len()..];
                continue;
            }
            let mut chars = rest.chars();
            let c = chars.next().unwrap_or_default();
            let next = chars.next();
            let prev = current.chars().last();
            // A new word starts at an uppercase letter after a lowercase one, or at the last
            // uppercase letter of an acronym ("SFMono": "SF" + "Mono").
            let starts_word = c.is_uppercase()
                && prev.is_some_and(|p| {
                    p.is_lowercase() || (p.is_uppercase() && next.is_some_and(char::is_lowercase))
                });
            if starts_word && !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            current.push(c);
            rest = &rest[c.len_utf8()..];
        }
        if !current.is_empty() {
            words.push(current);
        }
    }
    words.join(" ")
}

/// iTerm2 hotkey modifiers (NSEvent flags) and key as a kukka shortcut.
fn hotkey_chord(key: &str, flags: i64) -> Option<String> {
    let key = match key {
        " " => "space".to_owned(),
        "`" => "grave".to_owned(),
        k if k.chars().count() == 1 => k.to_lowercase(),
        _ => return None,
    };
    let mut chord = String::new();
    for (bit, name) in [
        (1 << 18, "ctrl"),
        (1 << 19, "alt"),
        (1 << 17, "shift"),
        (1 << 20, "cmd"),
    ] {
        if flags & bit != 0 {
            chord.push_str(name);
            chord.push('+');
        }
    }
    chord.push_str(&key);
    chord.parse::<crate::action::KeyChord>().ok().map(|_| chord)
}

struct Rule {
    host: Option<String>,
    user: Option<String>,
    path: Option<String>,
    job: Option<String>,
}

/// An iTerm2 automatic profile switching rule: `user@host:/path&job`, each part optional;
/// a leading `!` (sticky) is ignored. `None` for `{expression}` rules.
fn parse_rule(rule: &str) -> Option<Rule> {
    let rule = rule.trim().trim_start_matches('!');
    if rule.starts_with('{') {
        return None;
    }
    let (rest, job) = match rule.split_once('&') {
        Some((rest, job)) => (rest, Some(job.to_owned())),
        None => (rule, None),
    };
    let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    if rest.starts_with('/') {
        return Some(Rule {
            host: None,
            user: None,
            path: some(rest),
            job,
        });
    }
    let (user, host_path) = match rest.split_once('@') {
        Some((user, rest)) => (some(user), rest),
        None => (None, rest),
    };
    let (host, path) = match host_path.split_once(':') {
        Some((host, path)) => (some(host).filter(|h| h != "*"), some(path)),
        None => (some(host_path).filter(|h| h != "*"), None),
    };
    Some(Rule {
        host,
        user,
        path,
        job,
    })
}

/// The one-line reason of a regex error (they span several lines with a caret).
fn regex_problem(err: &regex::Error) -> String {
    let text = err.to_string();
    let last = text
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(&text);
    last.trim().trim_start_matches("error: ").to_owned()
}

/// iTerm2 writes regex groups as `\1`; kukka as `$1`.
fn backrefs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(char::is_ascii_digit) {
            out.push('$');
        } else {
            out.push(c);
        }
    }
    out
}

/// A highlight trigger's `{text,background}` parameter as `#rrggbb` colours.
fn highlight_colors(param: &str) -> (Option<String>, Option<String>) {
    let inner = param.trim().trim_start_matches('{').trim_end_matches('}');
    let mut colors = inner.split(',').map(|c| {
        let c = c.trim();
        (c.len() >= 7 && c.starts_with('#') && c[1..7].chars().all(|h| h.is_ascii_hexdigit()))
            .then(|| c[..7].to_lowercase())
    });
    let fg = colors.next().flatten();
    let bg = colors.next().flatten();
    (fg, bg)
}

fn slug(name: &str) -> String {
    let slug: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() {
        "profile".into()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests;
