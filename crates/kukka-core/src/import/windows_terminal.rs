//! Import Windows Terminal settings: `settings.json` (JSON with comments and trailing
//! commas) from the packaged (Store, Preview, Canary) or unpackaged (Scoop, Chocolatey)
//! install. It is only read, never written.
//!
//! Every profile becomes a `[profiles.<name>]` table and the default one `default_profile`:
//! command line, starting directory, environment, font, colour scheme (built-in schemes
//! included) and colour overrides. Settings kukka keeps for all sessions (cursor, opacity,
//! acrylic, padding, bell...) come from the default profile. Key bindings whose action
//! kukka has become `[keybindings]`; the quake window (`quakeMode`, `globalSummon` of
//! `_quake`) becomes `[hotkey]`. Everything else is listed in [`ImportPlan::skipped`].

use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use toml_edit::{Array, InlineTable, Table};

use super::{Editor, read_error, slug};
pub use super::{ImportError, ImportPlan, Skipped};
use crate::action::KeyChord;
use crate::config::ColorLayer;
use crate::config::schema::ConfigValue;
use crate::config::schemes::windows_terminal_colors;

type Object = serde_json::Map<String, Json>;

/// The colour schemes Windows Terminal has built in (its `defaults.json`).
const BUILTIN_SCHEMES: &str = include_str!("windows_terminal/schemes.jsonc");

/// The scheme a profile without `colorScheme` uses.
const DEFAULT_SCHEME: &str = "Campbell";

/// How `profiles.defaults` shows in the skipped table.
const DEFAULTS: &str = "(all profiles)";

/// Where Windows Terminal keeps its settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    /// `settings.json`.
    pub settings: Option<PathBuf>,
}

impl Sources {
    /// The `settings.json` of the Windows Terminal used last (stable, Preview, Canary or
    /// unpackaged), if there is one.
    pub fn detect() -> Self {
        let settings = std::env::var_os("LOCALAPPDATA")
            .map(|dir| Self::candidates(Path::new(&dir)))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| {
                let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
                Some((modified, path))
            })
            .max()
            .map(|(_, path)| path);
        Self { settings }
    }

    /// The places `settings.json` can be, under `%LOCALAPPDATA%`.
    pub fn candidates(local_app_data: &Path) -> Vec<PathBuf> {
        let packaged = [
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
            "Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe",
            "Microsoft.WindowsTerminalCanary_8wekyb3d8bbwe",
        ]
        .into_iter()
        .map(|package| {
            local_app_data
                .join("Packages")
                .join(package)
                .join("LocalState")
                .join("settings.json")
        });
        packaged
            .chain([local_app_data
                .join("Microsoft")
                .join("Windows Terminal")
                .join("settings.json")])
            .collect()
    }

    /// Whether there is anything to import (for offering it on first launch).
    pub fn is_empty(&self) -> bool {
        self.settings.is_none()
    }
}

/// Plan importing `sources` into the config file at `config_path`. `%VARIABLES%` in
/// command lines and directories are expanded from this process's environment.
pub fn plan(sources: &Sources, config_path: &Path) -> Result<ImportPlan, ImportError> {
    plan_with_env(sources, config_path, &|name| std::env::var(name).ok())
}

fn plan_with_env(
    sources: &Sources,
    config_path: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<ImportPlan, ImportError> {
    let path = sources
        .settings
        .as_deref()
        .ok_or(ImportError::Nothing("Windows Terminal"))?;
    let root = read_jsonc(path)?;
    let (defaults, profiles) = profiles(&root);
    if profiles.is_empty() {
        return Err(ImportError::Nothing("Windows Terminal"));
    }
    let mut import = Import {
        editor: Editor::open(config_path)?,
        env,
        settings_dir: path.parent().map(Path::to_owned).unwrap_or_default(),
        schemes: schemes(&root),
    };
    import.run(&root, &defaults, &profiles);
    import.editor.finish()
}

// ---- reading -------------------------------------------------------------------------

fn read_jsonc(path: &Path) -> Result<Object, ImportError> {
    let text = std::fs::read_to_string(path).map_err(|e| read_error(path, e))?;
    parse_jsonc(text.trim_start_matches('\u{feff}')).map_err(|e| read_error(path, e))
}

fn parse_jsonc(text: &str) -> Result<Object, String> {
    match jsonc_parser::parse_to_serde_value::<Json>(text, &Default::default()) {
        Ok(Json::Object(object)) => Ok(object),
        Ok(_) => Err("not a JSON object".into()),
        Err(err) => Err(err.to_string()),
    }
}

/// A profile as written, and with `profiles.defaults` filled in.
struct Profile {
    own: Object,
    merged: Object,
}

/// `profiles.defaults` and the profiles (`profiles.list`, or `profiles` as a plain list).
fn profiles(root: &Object) -> (Object, Vec<Profile>) {
    let (defaults, list) = match root.get("profiles") {
        Some(Json::Array(list)) => (None, list.as_slice()),
        Some(Json::Object(profiles)) => (
            profiles.get("defaults").and_then(Json::as_object),
            profiles
                .get("list")
                .and_then(Json::as_array)
                .map_or(&[][..], Vec::as_slice),
        ),
        _ => (None, &[][..]),
    };
    let defaults = defaults.cloned().unwrap_or_default();
    let list = list
        .iter()
        .filter_map(Json::as_object)
        .filter(|p| p.get("name").and_then(Json::as_str).is_some())
        .map(|own| {
            let mut merged = defaults.clone();
            for (key, value) in own {
                // The font's settings inherit one by one.
                match (merged.get_mut(key), value) {
                    (Some(Json::Object(base)), Json::Object(over)) if key == "font" => {
                        base.extend(over.clone());
                    }
                    _ => {
                        merged.insert(key.clone(), value.clone());
                    }
                }
            }
            Profile {
                own: own.clone(),
                merged,
            }
        })
        .collect();
    (defaults, list)
}

/// The user's colour schemes, then the built-in ones (a user scheme of the same name wins).
fn schemes(root: &Object) -> Vec<Object> {
    let builtin = jsonc_parser::parse_to_serde_value::<Json>(BUILTIN_SCHEMES, &Default::default())
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    root.get("schemes")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .chain(&builtin)
        .filter_map(Json::as_object)
        .cloned()
        .collect()
}

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    object.get(key)?.as_str()
}

fn name(profile: &Object) -> &str {
    text(profile, "name").unwrap_or_default().trim()
}

/// A font setting: `font.<key>`, or the pre-1.10 `font<Key>`.
fn font<'a>(profile: &'a Object, key: &str, legacy: &str) -> Option<&'a Json> {
    profile
        .get("font")
        .and_then(Json::as_object)
        .and_then(|f| f.get(key))
        .or_else(|| profile.get(legacy))
}

/// GUIDs compare without braces and case.
fn same_guid(a: &str, b: &str) -> bool {
    let bare = |s: &str| s.trim_matches(['{', '}']).to_ascii_lowercase();
    bare(a) == bare(b)
}

// ---- mapping ---------------------------------------------------------------------------

struct Import<'e> {
    editor: Editor,
    env: &'e dyn Fn(&str) -> Option<String>,
    /// For relative and `ms-appdata:` paths.
    settings_dir: PathBuf,
    schemes: Vec<Object>,
}

impl std::ops::Deref for Import<'_> {
    type Target = Editor;
    fn deref(&self) -> &Editor {
        &self.editor
    }
}

impl std::ops::DerefMut for Import<'_> {
    fn deref_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }
}

/// Profile settings kukka has once for all sessions: taken from the default profile.
const GLOBAL_FROM_DEFAULT: &[&str] = &[
    "cursorShape",
    "opacity",
    "useAcrylic",
    "padding",
    "closeOnExit",
    "bellStyle",
    "intenseTextStyle",
    "backgroundImage",
];

/// Profile settings kukka does not have, and why.
const UNSUPPORTED: &[(&str, &str)] = &[
    (
        "unfocusedAppearance",
        "kukka dims unfocused panes instead (`window.dim_inactive_panes`)",
    ),
    (
        "experimental.retroTerminalEffect",
        "shader effects are not supported",
    ),
    (
        "experimental.pixelShaderPath",
        "shader effects are not supported",
    ),
    ("tabColor", "tab colours are not supported"),
    ("elevate", "running as Administrator is not supported"),
    ("tabTitle", "titles come from the program"),
    ("bellSound", "custom bell sounds are not supported"),
    (
        "historySize",
        "kukka's scrollback is a memory budget (`terminal.scrollback_mb`)",
    ),
    (
        "adjustIndistinguishableColors",
        "use `terminal.minimum_contrast` (a WCAG ratio)",
    ),
];

impl Import<'_> {
    fn run(&mut self, root: &Object, defaults: &Object, profiles: &[Profile]) {
        let visible: Vec<&Profile> = profiles
            .iter()
            .filter(|p| p.merged.get("hidden").and_then(Json::as_bool) != Some(true))
            .collect();
        let wanted = text(root, "defaultProfile");
        let default = wanted
            .and_then(|wanted| {
                visible.iter().copied().find(|p| {
                    text(&p.own, "guid").is_some_and(|g| same_guid(g, wanted))
                        || name(&p.own) == wanted
                })
            })
            .or(visible.first().copied());
        self.defaults(defaults);
        for profile in profiles {
            let name = name(&profile.own);
            if !visible.iter().any(|p| std::ptr::eq(*p, profile)) {
                self.skip(
                    Some(name),
                    "hidden",
                    "the profile is hidden in Windows Terminal",
                );
                continue;
            }
            if self.has_profile(name) {
                self.skip(
                    Some(name),
                    "profile",
                    "a kukka profile with this name exists; left as it is",
                );
                continue;
            }
            let table = self.session(Some(name), &profile.own);
            self.add_profile(name, table);
            match default {
                Some(d) if std::ptr::eq(d, profile) => self.global_from_default(&profile.merged),
                Some(d) => self.note_differences(&profile.merged, &d.merged),
                None => {}
            }
        }
        if let Some(default) = default.map(|d| name(&d.own).to_owned())
            && self.profiles.contains(&default)
        {
            self.set(None, "default_profile", default.as_str());
        }
        self.globals(root);
        let merged: Vec<&Object> = profiles.iter().map(|p| &p.merged).collect();
        self.keybindings(root, &merged);
    }

    /// `profiles.defaults`: what every session gets, as kukka's top-level settings.
    fn defaults(&mut self, defaults: &Object) {
        let table = self.session(None, defaults);
        for (key, item) in table.iter() {
            let Some(value) = item.as_value() else {
                continue;
            };
            let global = match key {
                "font_family" => "font.family",
                "font_size" => "font.size",
                "dark_theme" => "theme.dark",
                "light_theme" => "theme.light",
                "command" => "terminal.command",
                "cwd" => "terminal.cwd",
                "colors" | "env" => {
                    let Some(entries) = value.as_inline_table() else {
                        continue;
                    };
                    for (name, value) in entries.iter() {
                        if key == "colors" {
                            let value = ConfigValue::from_toml(value).unwrap_or_default();
                            self.set(None, &format!("colors.{name}"), value);
                        } else {
                            self.set_raw(&["terminal", "env", name], value.clone());
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            self.set(
                None,
                global,
                ConfigValue::from_toml(value).unwrap_or_default(),
            );
        }
    }

    /// What a profile (`name`) or `profiles.defaults` (`None`) sets for its sessions, as a
    /// `[profiles.<name>]` table; writes the colour schemes it uses.
    fn session(&mut self, name: Option<&str>, profile: &Object) -> Table {
        let label = name.unwrap_or(DEFAULTS);
        let mut table = Table::new();
        if let Some(face) = font(profile, "face", "fontFace").and_then(Json::as_str) {
            // Fallback faces after a comma are what `font.fallback` is for.
            let mut faces = face.split(',').map(str::trim).filter(|f| !f.is_empty());
            if let Some(first) = faces.next() {
                table["font_family"] = toml_edit::value(first);
            }
            if faces.next().is_some() {
                self.skip(
                    Some(label),
                    "font.face",
                    "fallback faces go in `font.fallback`",
                );
            }
        }
        if let Some(size) = font(profile, "size", "fontSize").and_then(Json::as_f64) {
            table["font_size"] = toml_edit::value(size);
        }

        // Only a scheme chosen in settings.json: kukka's own stays the default.
        let (dark, light) = match profile.get("colorScheme") {
            Some(Json::Object(pair)) => (
                text(pair, "dark").unwrap_or(DEFAULT_SCHEME),
                text(pair, "light").unwrap_or(DEFAULT_SCHEME),
            ),
            Some(Json::String(scheme)) => (scheme.as_str(), scheme.as_str()),
            _ => ("", ""),
        };
        for (key, scheme) in [("dark_theme", dark), ("light_theme", light)] {
            if !scheme.is_empty()
                && let Some(file) = self.scheme(label, scheme)
            {
                table[key] = toml_edit::value(file);
            }
        }
        let overrides = colors_table(&windows_terminal_colors(profile));
        if !overrides.is_empty() {
            table["colors"] = toml_edit::value(overrides);
        }

        if let Some(command) = self.command(name, profile) {
            table["command"] = toml_edit::value(command);
        }
        if let Some(dir) = text(profile, "startingDirectory").filter(|d| !d.is_empty()) {
            let dir = match dir.strip_prefix("%USERPROFILE%") {
                Some(rest) => format!("~{rest}"),
                None => self.expand(label, "startingDirectory", dir),
            };
            table["cwd"] = toml_edit::value(dir);
        }
        if let Some(Json::Object(vars)) = profile.get("environment") {
            let mut env = InlineTable::new();
            for (key, value) in vars {
                if let Some(value) = value.as_str() {
                    env.insert(key, self.expand(label, "environment", value).into());
                }
            }
            if !env.is_empty() {
                table["env"] = toml_edit::value(env);
            }
        }
        for (key, reason) in UNSUPPORTED {
            if profile.get(*key).is_some_and(|v| !v.is_null()) {
                self.skip(Some(label), key, *reason);
            }
        }
        table
    }

    /// Write the scheme named `scheme` as `themes/wt-<name>.toml`; its file name.
    fn scheme(&mut self, profile: &str, scheme: &str) -> Option<String> {
        let Some(colors) = self
            .schemes
            .iter()
            .find(|s| text(s, "name") == Some(scheme))
            .map(windows_terminal_colors)
        else {
            self.skip(
                Some(profile),
                &format!("colorScheme \"{scheme}\""),
                "the scheme is not in settings.json",
            );
            return None;
        };
        let file = format!("wt-{}", slug(scheme));
        let comment = format!("Imported from the Windows Terminal colour scheme \"{scheme}\".");
        self.write_layer(&file, &comment, &colors);
        Some(file)
    }

    /// The profile's program and arguments.
    fn command(&mut self, name: Option<&str>, profile: &Object) -> Option<Array> {
        let label = name.unwrap_or(DEFAULTS);
        let words: Vec<String> = match text(profile, "commandline").filter(|c| !c.trim().is_empty())
        {
            Some(line) => winsplit::split(line)
                .iter()
                .map(|word| self.expand(label, "commandline", word))
                .collect(),
            // Profiles Windows Terminal generates have no command line in the file.
            None => match text(profile, "source") {
                Some("Windows.Terminal.Wsl" | "Microsoft.WSL") => {
                    vec!["wsl.exe".into(), "-d".into(), label.into()]
                }
                Some("Windows.Terminal.PowershellCore") => vec!["pwsh.exe".into()],
                Some(source) => {
                    self.skip(
                        Some(label),
                        "source",
                        format!("profiles generated by \"{source}\" have no command line to import; set `command`"),
                    );
                    return None;
                }
                None => return None,
            },
        };
        (!words.is_empty()).then(|| words.iter().map(String::as_str).collect())
    }

    /// `%VARIABLE%`s expanded; those not set here are left as they are (and reported).
    fn expand(&mut self, profile: &str, setting: &str, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find('%') {
            let after = &rest[start + 1..];
            let Some(len) = after.find('%') else { break };
            let var = &after[..len];
            out.push_str(&rest[..start]);
            match (self.env)(var).filter(|_| !var.is_empty()) {
                Some(value) => out.push_str(&value),
                None => {
                    out.push_str(&rest[start..start + len + 2]);
                    if !var.is_empty() {
                        self.skip(
                            Some(profile),
                            setting,
                            format!("%{var}% is not set here; left as it is"),
                        );
                    }
                }
            }
            rest = &after[len + 1..];
        }
        out.push_str(rest);
        out
    }

    /// Settings kukka keeps for all sessions, from the default profile.
    fn global_from_default(&mut self, profile: &Object) {
        let name = Some(name(profile));
        match text(profile, "cursorShape") {
            Some("bar") => self.set(name, "terminal.cursor_style", "bar"),
            Some("filledBox") => self.set(name, "terminal.cursor_style", "block"),
            Some("vintage" | "underscore" | "doubleUnderscore") => {
                self.set(name, "terminal.cursor_style", "underline")
            }
            Some("emptyBox") => {
                self.set(name, "terminal.cursor_style", "block");
                self.skip(
                    name,
                    "cursorShape",
                    "an empty box shows as a block (it is hollow while unfocused)",
                );
            }
            _ => {}
        }
        let acrylic = profile.get("useAcrylic").and_then(Json::as_bool);
        // `acrylicOpacity` (0 to 1) before version 1.12, `opacity` (0 to 100) since.
        let opacity = match profile.get("opacity").and_then(Json::as_f64) {
            Some(percent) => Some(percent / 100.0),
            None => profile
                .get("acrylicOpacity")
                .and_then(Json::as_f64)
                .filter(|_| acrylic == Some(true)),
        };
        if let Some(opacity) = opacity {
            self.set(name, "window.opacity", (opacity * 100.0).round() / 100.0);
        }
        if let Some(acrylic) = acrylic {
            self.set(name, "window.blur", acrylic);
        }
        if let Some(padding) = profile.get("padding") {
            let sides: Vec<f64> = match padding {
                Json::Number(n) => n.as_f64().into_iter().collect(),
                Json::String(s) => s.split(',').filter_map(|p| p.trim().parse().ok()).collect(),
                _ => Vec::new(),
            };
            if let Some(max) = sides.iter().copied().reduce(f64::max) {
                // Points in kukka, pixels at 96 DPI in Windows Terminal: the same on Windows.
                self.set(name, "window.padding", max.round() as i64);
                if sides.iter().any(|s| *s != max) {
                    self.skip(
                        name,
                        "padding",
                        "kukka pads all sides alike; the largest was used",
                    );
                }
            }
        }
        match profile.get("closeOnExit") {
            Some(Json::Bool(close)) => self.set(name, "terminal.close_on_exit", *close),
            Some(Json::String(mode)) => match mode.as_str() {
                "never" => self.set(name, "terminal.close_on_exit", false),
                "always" | "graceful" | "automatic" => {
                    self.set(name, "terminal.close_on_exit", true)
                }
                _ => {}
            },
            _ => {}
        }
        if let Some(bell) = profile.get("bellStyle") {
            let styles: Vec<&str> = match bell {
                Json::String(s) => vec![s.as_str()],
                Json::Array(list) => list.iter().filter_map(Json::as_str).collect(),
                _ => Vec::new(),
            };
            let sound = styles.iter().any(|s| matches!(*s, "audible" | "all"));
            let visual = styles
                .iter()
                .any(|s| matches!(*s, "visual" | "window" | "taskbar" | "all"));
            let mode = match (sound, visual) {
                (true, true) => "both",
                (true, false) => "sound",
                (false, true) => "visual",
                (false, false) => "none",
            };
            self.set(name, "notifications.bell", mode);
        }
        match text(profile, "intenseTextStyle") {
            Some("bright" | "all") => self.set(name, "terminal.bold_is_bright", true),
            Some("bold" | "none") => self.set(name, "terminal.bold_is_bright", false),
            _ => {}
        }
        self.font_details(profile);
        self.background(profile);
    }

    /// Weight, OpenType features and axes: global in kukka.
    fn font_details(&mut self, profile: &Object) {
        let name = Some(name(profile));
        let weight = match font(profile, "weight", "fontWeight") {
            Some(Json::Number(n)) => n.as_i64(),
            Some(Json::String(w)) => match w.as_str() {
                "thin" => Some(100),
                "extra-light" => Some(200),
                "light" | "semi-light" => Some(300),
                "normal" => Some(400),
                "medium" => Some(500),
                "semi-bold" => Some(600),
                "bold" => Some(700),
                "extra-bold" => Some(800),
                "black" | "extra-black" => Some(900),
                _ => None,
            },
            _ => None,
        };
        if let Some(weight) = weight {
            self.set(name, "font.weight", weight.clamp(100, 900));
        }
        // `{"ss01": 1, "liga": 0}` as `["ss01", "-liga"]`; `{"wght": 450}` as `["wght=450"]`.
        let pairs = |key: &str| -> Vec<(String, f64)> {
            profile
                .get("font")
                .and_then(Json::as_object)
                .and_then(|f| f.get(key))
                .and_then(Json::as_object)
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
                        .collect()
                })
                .unwrap_or_default()
        };
        let features: Vec<String> = pairs("features")
            .into_iter()
            .map(|(tag, value)| match value {
                0.0 => format!("-{tag}"),
                1.0 => tag,
                n => format!("{tag}={n}"),
            })
            .collect();
        if !features.is_empty() {
            self.set(name, "font.features", features);
        }
        let axes: Vec<String> = pairs("axes")
            .into_iter()
            .map(|(tag, value)| format!("{tag}={value}"))
            .collect();
        if !axes.is_empty() {
            self.set(name, "font.variations", axes);
        }
    }

    fn background(&mut self, profile: &Object) {
        let profile_name = name(profile);
        let name = Some(profile_name);
        let Some(image) = text(profile, "backgroundImage").filter(|i| !i.is_empty()) else {
            return;
        };
        if image == "desktopWallpaper" {
            self.skip(
                name,
                "backgroundImage",
                "the desktop wallpaper as background is not supported",
            );
            return;
        }
        let local = |rest: &str| self.settings_dir.join(rest.replace('/', "\\"));
        let path = if let Some(rest) = image.strip_prefix("ms-appdata:///Local/") {
            local(rest)
        } else if let Some(rest) = image.strip_prefix("ms-appdata:///Roaming/") {
            self.settings_dir
                .with_file_name("RoamingState")
                .join(rest.replace('/', "\\"))
        } else if image.contains(":/") || image.contains(":\\") || image.starts_with('\\') {
            PathBuf::from(image)
        } else {
            // Since 1.24, relative to settings.json.
            local(image)
        };
        let path = self.expand(profile_name, "backgroundImage", &path.to_string_lossy());
        self.set(name, "background.image", path);
        if let Some(opacity) = profile.get("backgroundImageOpacity").and_then(Json::as_f64) {
            self.set(name, "background.opacity", opacity);
        }
        match text(profile, "backgroundImageStretchMode") {
            Some("fill") => self.set(name, "background.fit", "stretch"),
            Some("uniform") => self.set(name, "background.fit", "contain"),
            Some("uniformToFill") => self.set(name, "background.fit", "cover"),
            Some("none") => self.skip(
                name,
                "backgroundImageStretchMode",
                "images are always scaled to the pane",
            ),
            _ => {}
        }
        if text(profile, "backgroundImageAlignment").is_some_and(|a| a != "center") {
            self.skip(
                name,
                "backgroundImageAlignment",
                "images are centred in the pane",
            );
        }
    }

    /// Global settings another profile sets differently than the default one.
    fn note_differences(&mut self, profile: &Object, default: &Object) {
        for key in GLOBAL_FROM_DEFAULT {
            if profile.get(*key).is_some() && profile.get(*key) != default.get(*key) {
                self.skip(
                    Some(name(profile)),
                    key,
                    "kukka has this once for all profiles; the default profile's was used",
                );
            }
        }
    }

    fn globals(&mut self, root: &Object) {
        let int = |key: &str| root.get(key).and_then(Json::as_i64);
        let flag = |key: &str| root.get(key).and_then(Json::as_bool);
        if let Some(columns) = int("initialCols") {
            self.set(None, "window.columns", columns);
        }
        if let Some(rows) = int("initialRows") {
            self.set(None, "window.rows", rows);
        }
        if let Some(copy) = flag("copyOnSelect") {
            self.set(None, "clipboard.copy_on_select", copy);
        }
        match (
            flag("confirmCloseAllTabs"),
            text(root, "warning.confirmOnClose"),
        ) {
            (_, Some("never")) | (Some(false), None) => {
                self.set(None, "window.confirm_close", false)
            }
            (_, Some(_)) | (Some(true), None) => self.set(None, "window.confirm_close", true),
            (None, None) => {}
        }
        match text(root, "theme") {
            Some("dark" | "legacyDark") => self.set(None, "theme.appearance", "dark"),
            Some("light" | "legacyLight") => self.set(None, "theme.appearance", "light"),
            Some("system" | "legacySystem") => self.set(None, "theme.appearance", "system"),
            Some(other) => self.skip(
                None,
                &format!("theme \"{other}\""),
                "window themes are not supported",
            ),
            None => {}
        }
        for (key, reason) in [
            (
                "launchMode",
                "windows open at `window.columns` x `window.rows`",
            ),
            ("alwaysOnTop", "always-on-top windows are not supported"),
            ("wordDelimiters", "kukka's word selection rules are fixed"),
            ("startupActions", "startup actions are not supported"),
        ] {
            let set = match root.get(key) {
                Some(Json::Bool(b)) => *b,
                Some(Json::String(s)) => !s.is_empty() && s != "default",
                _ => false,
            };
            if set {
                self.skip(None, key, reason);
            }
        }
    }

    /// `actions` and `keybindings`: key bindings to kukka actions and the quake window.
    fn keybindings(&mut self, root: &Object, profiles: &[&Object]) {
        let entries: Vec<&Object> = ["actions", "keybindings"]
            .iter()
            .filter_map(|key| root.get(*key)?.as_array())
            .flatten()
            .filter_map(Json::as_object)
            .collect();
        // Since 1.21 actions have ids and key bindings refer to them.
        let command_of = |id: &str| {
            entries
                .iter()
                .find(|e| text(e, "id") == Some(id) && e.contains_key("command"))
                .and_then(|e| e.get("command"))
        };
        let mut quake: Option<(String, Object)> = None;
        for entry in &entries {
            let keys: Vec<&str> = match entry.get("keys") {
                Some(Json::String(k)) => vec![k.as_str()],
                Some(Json::Array(list)) => list.iter().filter_map(Json::as_str).collect(),
                _ => continue,
            };
            let builtin;
            let command = match (entry.get("command"), text(entry, "id")) {
                (Some(command), _) => command,
                (None, Some(id)) => match command_of(id) {
                    Some(command) => command,
                    None => match builtin_command(id) {
                        Some(command) => {
                            builtin = command;
                            &builtin
                        }
                        None => {
                            self.skip_binding(&keys, &format!("\"{id}\" has no kukka action"));
                            continue;
                        }
                    },
                },
                (None, None) => continue,
            };
            for key in keys {
                let Some(chord) = chord(key) else {
                    self.skip_binding(&[key], "kukka has no name for this key");
                    continue;
                };
                match mapped(command, profiles) {
                    Mapped::Action(action) => self.bind(&chord, &action),
                    Mapped::Unbind => self.bind(&chord, "unbind"),
                    Mapped::Quake(args) => quake = Some((chord, args)),
                    Mapped::Skip(reason) => self.skip_binding(&[key], &reason),
                }
            }
        }
        if let Some((chord, args)) = quake {
            self.quake(&chord, &args);
        }
    }

    fn skip_binding(&mut self, keys: &[&str], reason: &str) {
        self.skip(None, &format!("keys \"{}\"", keys.join("\", \"")), reason);
    }

    /// The quake window as kukka's hotkey window: full width at the top.
    fn quake(&mut self, chord: &str, args: &Object) {
        self.set(None, "hotkey.shortcut", chord);
        self.set(None, "hotkey.position", "top");
        self.set(None, "hotkey.height", "50%");
        let duration = args.get("dropdownDuration").and_then(Json::as_i64);
        if let Some(ms) = duration {
            self.set(None, "hotkey.animation_ms", ms.clamp(0, 1000));
        }
        match text(args, "monitor") {
            Some("toMouse") => self.set(None, "hotkey.screen", "pointer"),
            Some("toCurrent") => self.set(None, "hotkey.screen", "focused"),
            Some("any") => self.skip(
                None,
                "globalSummon monitor",
                "the hotkey window opens on `hotkey.screen`",
            ),
            _ => {}
        }
        match text(args, "desktop") {
            Some("toCurrent") => self.set(None, "hotkey.all_workspaces", true),
            Some("any" | "onCurrent") => self.set(None, "hotkey.all_workspaces", false),
            _ => {}
        }
    }
}

/// A profile's colour overrides as an inline table for `colors`.
fn colors_table(layer: &ColorLayer) -> InlineTable {
    let mut table = InlineTable::new();
    for (key, value) in [
        ("foreground", &layer.foreground),
        ("background", &layer.background),
        ("cursor", &layer.cursor),
        ("selection_background", &layer.selection_background),
    ] {
        if let Some(value) = value {
            table.insert(key, value.as_str().into());
        }
    }
    table
}

/// What a Windows Terminal command becomes.
#[derive(Debug, PartialEq, Eq)]
enum Mapped {
    Action(String),
    Unbind,
    /// `quakeMode`, or `globalSummon` with its arguments.
    Quake(Object),
    Skip(String),
}

/// A command (`"paste"` or `{"action": "splitPane", "split": "right"}`) as a kukka action.
fn mapped(command: &Json, profiles: &[&Object]) -> Mapped {
    let (action, args) = match command {
        Json::Null => return Mapped::Unbind,
        Json::String(action) => (action.as_str(), Object::new()),
        Json::Object(args) => (text(args, "action").unwrap_or_default(), args.clone()),
        _ => return Mapped::Skip("the command could not be read".into()),
    };
    let arg = |key: &str| text(&args, key);
    let index = args.get("index").and_then(Json::as_u64);
    let direction = |key: &str| match arg(key) {
        Some(d @ ("left" | "right" | "up" | "down")) => Some(d),
        _ => None,
    };
    let id = match action {
        "unbound" => return Mapped::Unbind,
        "quakeMode" => {
            let mut args = Object::new();
            args.insert("dropdownDuration".into(), 200.into());
            args.insert("monitor".into(), "toMouse".into());
            args.insert("desktop".into(), "toCurrent".into());
            return Mapped::Quake(args);
        }
        "globalSummon" if arg("name") == Some("_quake") => return Mapped::Quake(args),
        "globalSummon" => {
            return Mapped::Skip(
                "summoning a normal window is not supported; kukka's hotkey window is the dropdown"
                    .into(),
            );
        }
        "newTab" if args.contains_key("profile") || index.is_some() => {
            let which = arg("profile").map(str::to_owned).or_else(|| {
                let i = usize::try_from(index?).ok()?;
                profiles.get(i).map(|p| name(p).to_owned())
            });
            return Mapped::Skip(format!(
                "new tabs with a chosen profile ({}) are not supported",
                which.as_deref().unwrap_or("?")
            ));
        }
        "newTab" => "new_tab".to_owned(),
        "newWindow" => "new_window".to_owned(),
        "closePane" => "close_pane".to_owned(),
        "closeTab" => "close_tab".to_owned(),
        "closeWindow" => "close_window".to_owned(),
        "quit" => "quit".to_owned(),
        "nextTab" => "next_tab".to_owned(),
        "prevTab" => "previous_tab".to_owned(),
        "switchToTab" => match index {
            Some(i @ 0..=7) => format!("select_tab:{}", i + 1),
            Some(4_294_967_295) => "select_tab:0".to_owned(),
            _ => return Mapped::Skip("kukka selects tabs 1 to 8 and the last".into()),
        },
        "moveTab" => match arg("direction") {
            Some("forward") => "move_tab:1".to_owned(),
            Some("backward") => "move_tab:-1".to_owned(),
            _ => return Mapped::Skip("moving tabs to other windows is not supported".into()),
        },
        "splitPane" => match arg("split") {
            Some("right" | "vertical") => "split:right".to_owned(),
            Some("down" | "horizontal") => "split:down".to_owned(),
            Some(d @ ("left" | "up")) => format!("split:{d}"),
            _ => return Mapped::Skip("automatic split direction is not supported".into()),
        },
        "moveFocus" => match arg("direction") {
            Some("nextInOrder") => "focus_next_pane".to_owned(),
            // The pane that was used most recently.
            Some("previous") => "focus_last_pane".to_owned(),
            Some("previousInOrder") => "focus_previous_pane".to_owned(),
            _ => match direction("direction") {
                Some(d) => format!("focus_pane:{d}"),
                None => return Mapped::Skip("kukka has no such focus direction".into()),
            },
        },
        "resizePane" => match direction("direction") {
            Some(d) => format!("resize_pane:{d}"),
            None => return Mapped::Skip("kukka has no such resize direction".into()),
        },
        "togglePaneZoom" => "toggle_zoom".to_owned(),
        "toggleBroadcastInput" => "broadcast_tab".to_owned(),
        "copy" => "copy".to_owned(),
        "paste" => "paste".to_owned(),
        "selectAll" => "select_all".to_owned(),
        "markMode" => "copy_mode".to_owned(),
        "find" => "find".to_owned(),
        "findMatch" => match arg("direction") {
            Some("prev") => "find_previous".to_owned(),
            _ => "find_next".to_owned(),
        },
        "scrollUp" => "scroll_line_up".to_owned(),
        "scrollDown" => "scroll_line_down".to_owned(),
        "scrollUpPage" => "scroll_page_up".to_owned(),
        "scrollDownPage" => "scroll_page_down".to_owned(),
        "scrollToTop" => "scroll_to_top".to_owned(),
        "scrollToBottom" => "scroll_to_bottom".to_owned(),
        "scrollToMark" => match arg("direction") {
            Some("previous") => "scroll_to_prompt:-1".to_owned(),
            Some("next") => "scroll_to_prompt:1".to_owned(),
            _ => return Mapped::Skip("kukka scrolls to the previous or next prompt".into()),
        },
        "clearBuffer" => match arg("clear") {
            Some("screen") => {
                return Mapped::Skip("clearing only the screen is not supported".into());
            }
            _ => "clear_scrollback".to_owned(),
        },
        "adjustFontSize" => match args.get("delta").and_then(Json::as_f64) {
            Some(d) if d < 0.0 => "decrease_font_size".to_owned(),
            _ => "increase_font_size".to_owned(),
        },
        "resetFontSize" => "reset_font_size".to_owned(),
        "toggleFullscreen" => "toggle_fullscreen".to_owned(),
        "commandPalette" => "command_palette".to_owned(),
        "openSettings" => match arg("target") {
            Some("settingsFile" | "allFiles") => "open_config".to_owned(),
            _ => "preferences".to_owned(),
        },
        "sendInput" => match arg("input").and_then(encode_send_input) {
            Some(binding) => binding,
            None => return Mapped::Skip("sendInput has empty input".into()),
        },
        "" => return Mapped::Skip("the command has no action".into()),
        other => return Mapped::Skip(format!("kukka has no \"{other}\" action")),
    };
    debug_assert!(
        id.parse::<crate::action::Binding>().is_ok(),
        "{id} is not a kukka binding"
    );
    Mapped::Action(id)
}

/// Convert a Windows Terminal `sendInput` string into `send_escape:...` (when it starts with
/// ESC followed by printable ASCII) or `send_text:...`.
fn encode_send_input(input: &str) -> Option<String> {
    if input.is_empty() {
        return None;
    }
    if let Some(rest) = input.strip_prefix('\x1b')
        && !rest.is_empty()
        && rest.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return Some(format!("send_escape:{rest}"));
    }
    let mut out = String::with_capacity(input.len() + 10);
    out.push_str("send_text:");
    for c in input.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x1b' => out.push_str("\\e"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 0x20 || c == '\x7f' => {
                out.push_str(&format!("\\x{:02x}", c as u8));
            }
            c => out.push(c),
        }
    }
    Some(out)
}

/// The command of a built-in action id (`Terminal.CopyToClipboard`) that kukka has.
fn builtin_command(id: &str) -> Option<Json> {
    let simple = |action: &str| Some(Json::String(action.into()));
    let with = |pairs: &[(&str, Json)]| {
        let mut args = Object::new();
        for (k, v) in pairs {
            args.insert((*k).into(), v.clone());
        }
        Some(Json::Object(args))
    };
    let id = id.strip_prefix("Terminal.")?;
    if let Some(n) = id
        .strip_prefix("SwitchToTab")
        .and_then(|n| n.parse::<u64>().ok())
    {
        return with(&[("action", "switchToTab".into()), ("index", n.into())]);
    }
    let direction = |prefix: &str, action: &str| {
        let d = id.strip_prefix(prefix)?.to_lowercase();
        with(&[("action", action.into()), ("direction", d.into())])
    };
    match id {
        "CloseWindow" => simple("closeWindow"),
        "ToggleFullscreen" => simple("toggleFullscreen"),
        "OpenSettingsUI" => with(&[
            ("action", "openSettings".into()),
            ("target", "settingsUI".into()),
        ]),
        "OpenSettingsFile" => with(&[
            ("action", "openSettings".into()),
            ("target", "settingsFile".into()),
        ]),
        "FindText" => simple("find"),
        "FindNextMatch" => with(&[("action", "findMatch".into()), ("direction", "next".into())]),
        "FindPrevMatch" => with(&[("action", "findMatch".into()), ("direction", "prev".into())]),
        "ToggleCommandPalette" => simple("commandPalette"),
        "QuakeMode" => simple("quakeMode"),
        "Quit" => simple("quit"),
        "OpenNewTab" => simple("newTab"),
        "OpenNewWindow" => simple("newWindow"),
        "NextTab" => simple("nextTab"),
        "PrevTab" => simple("prevTab"),
        "SwitchToLastTab" => with(&[
            ("action", "switchToTab".into()),
            ("index", 4_294_967_295u64.into()),
        ]),
        "MoveTabForward" => with(&[
            ("action", "moveTab".into()),
            ("direction", "forward".into()),
        ]),
        "MoveTabBackward" => with(&[
            ("action", "moveTab".into()),
            ("direction", "backward".into()),
        ]),
        "ClosePane" => simple("closePane"),
        "SplitPaneUp" | "SplitPaneDown" | "SplitPaneLeft" | "SplitPaneRight" => {
            let d = id.trim_start_matches("SplitPane").to_lowercase();
            with(&[("action", "splitPane".into()), ("split", d.into())])
        }
        "DuplicatePaneDown" => with(&[("action", "splitPane".into()), ("split", "down".into())]),
        "DuplicatePaneRight" => with(&[("action", "splitPane".into()), ("split", "right".into())]),
        "MoveFocusPrevious" => direction("MoveFocus", "moveFocus"),
        "MoveFocusNextInOrder" => with(&[
            ("action", "moveFocus".into()),
            ("direction", "nextInOrder".into()),
        ]),
        "MoveFocusPreviousInOrder" => with(&[
            ("action", "moveFocus".into()),
            ("direction", "previousInOrder".into()),
        ]),
        "TogglePaneZoom" => simple("togglePaneZoom"),
        "ToggleBroadcastInput" => simple("toggleBroadcastInput"),
        "CopyToClipboard" => simple("copy"),
        "PasteFromClipboard" => simple("paste"),
        "SelectAll" => simple("selectAll"),
        "ToggleMarkMode" => simple("markMode"),
        "ScrollDown" => simple("scrollDown"),
        "ScrollDownPage" => simple("scrollDownPage"),
        "ScrollUp" => simple("scrollUp"),
        "ScrollUpPage" => simple("scrollUpPage"),
        "ScrollToTop" => simple("scrollToTop"),
        "ScrollToBottom" => simple("scrollToBottom"),
        "ClearBuffer" => simple("clearBuffer"),
        "IncreaseFontSize" => with(&[("action", "adjustFontSize".into()), ("delta", 1.into())]),
        "DecreaseFontSize" => with(&[("action", "adjustFontSize".into()), ("delta", (-1).into())]),
        "ResetFontSize" => simple("resetFontSize"),
        _ => direction("ResizePane", "resizePane").or_else(|| direction("MoveFocus", "moveFocus")),
    }
}

/// A Windows Terminal key chord (`ctrl+shift+pgup`, `win+sc(41)`, `alt+shift+plus`) in
/// kukka's spelling, if kukka has the key.
fn chord(keys: &str) -> Option<String> {
    let lower = keys.trim().to_lowercase();
    let (mods, key) = match lower.strip_suffix("++") {
        Some(mods) => (mods, "+"),
        None => lower.rsplit_once('+').unwrap_or(("", lower.as_str())),
    };
    let key = match key {
        "pgup" | "pageup" => "page_up",
        "pgdn" | "pagedown" => "page_down",
        "esc" => "escape",
        "back" => "backspace",
        "del" => "delete",
        "ins" => "insert",
        // Scan code 41 is the key left of 1 (` on US layouts).
        "sc(41)" => "grave",
        "`" => "grave",
        "=" => "equal",
        "," => "comma",
        "." => "period",
        "/" => "slash",
        "\\" => "backslash",
        "[" => "bracket_left",
        "]" => "bracket_right",
        k if k.starts_with("numpad")
            || k.starts_with("sc(")
            || matches!(k, "app" | "menu" | "browser_back" | "browser_forward") =>
        {
            return None;
        }
        k => k,
    };
    let text = if mods.is_empty() {
        key.to_owned()
    } else {
        format!("{mods}+{key}")
    };
    text.parse::<KeyChord>().ok().map(|c| c.to_string())
}

#[cfg(test)]
mod tests;
