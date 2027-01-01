//! Importing settings from other terminals into pytty's config file. The source files are
//! only read; the config is edited with `toml_edit`, keeping the user's comments.
//!
//! Each importer reads its terminal's files and maps them onto an [`Editor`]: the config
//! document plus the colour scheme files to write and what was skipped. The result is an
//! [`ImportPlan`] that is shown (diff, skipped table) before anything is written.
//!
//! The settings of a terminal go only to `[profiles.<name>]`. The general settings are the
//! built-in profile "Default", and an import does not change it. [`Editor`] has the rule for
//! every importer: [`Editor::set`] writes `default_profile` and `[hotkey]`, and lists any
//! other general setting as not imported, with the page where the user can set it.

pub mod iterm2;
pub mod windows_terminal;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use crate::config::file::{edit, toml_keybinding_value, write_atomically};
use crate::config::profiles::{field_kind, is_built_in_name};
use crate::config::schema::{ConfigValue, OptionKind, validate};
use crate::config::schemes::find_scheme;
use crate::config::{
    ColorLayer, Config, ConfigDiagnostic, ConfigError, ConfigFile, ConfigOption, TEMPLATE,
    settings_page_for_option,
};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("cannot read {path}: {message}")]
    Read { path: PathBuf, message: String },
    /// No profiles found; the terminal's name.
    #[error("nothing to import: no {0} profiles found")]
    Nothing(&'static str),
    #[error(transparent)]
    Config(#[from] ConfigError),
}

pub(crate) fn read_error(path: &Path, message: impl ToString) -> ImportError {
    ImportError::Read {
        path: path.to_owned(),
        message: message.to_string(),
    }
}

/// A setting that was not carried over, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    /// The profile it belongs to; `None` for global settings.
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
    pub keybindings: usize,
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

/// The config document being imported into, and what the import did so far.
pub(crate) struct Editor {
    pub(crate) doc: DocumentMut,
    config_path: PathBuf,
    old_text: String,
    /// The general settings of the file, which the import does not change.
    general: Vec<ConfigOption>,
    themes_dir: PathBuf,
    scheme_files: Vec<(PathBuf, String)>,
    pub(crate) profiles: Vec<String>,
    pub(crate) triggers: usize,
    pub(crate) link_rules: usize,
    pub(crate) keybindings: usize,
    pub(crate) skipped: Vec<Skipped>,
}

impl Editor {
    /// The config file at `config_path` (the template when it does not exist yet).
    pub(crate) fn open(config_path: &Path) -> Result<Self, ImportError> {
        let old_text = match std::fs::read_to_string(config_path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => TEMPLATE.to_owned(),
            Err(err) => return Err(read_error(config_path, err)),
        };
        let doc: DocumentMut = old_text.parse().map_err(|err: toml_edit::TomlError| {
            ConfigError::Parse(
                crate::config::ConfigDiagnostic::new(err.to_string()).in_file(Some(config_path)),
            )
        })?;
        let general = Config::parse(&old_text, Some(config_path))?.options();
        Ok(Self {
            doc,
            general,
            config_path: config_path.to_owned(),
            old_text,
            themes_dir: Config::themes_dir(config_path),
            scheme_files: Vec::new(),
            profiles: Vec::new(),
            triggers: 0,
            link_rules: 0,
            keybindings: 0,
            skipped: Vec::new(),
        })
    }

    /// The plan; fails if the result would not load or has an entry that pytty skips and
    /// the file before did not have (a mapping bug must never leave a broken config behind).
    pub(crate) fn finish(mut self) -> Result<ImportPlan, ImportError> {
        place_new_tables(&mut self.doc);
        let new_text = self.doc.to_string();
        let config = Config::parse(&new_text, Some(&self.config_path))?;
        let old_config = Config::parse(&self.old_text, Some(&self.config_path)).ok();
        let before: Vec<String> = old_config
            .as_ref()
            .map(|old| {
                old.load_problems()
                    .iter()
                    .map(|p| p.message.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(added) = config
            .load_problems()
            .iter()
            .find(|problem| !before.contains(&problem.message))
        {
            return Err(ConfigError::Parse(added.clone()).into());
        }
        // Every planned scheme file must parse as a valid TOML colour layer, and every
        // scheme newly referenced by the resulting config must resolve (planned file,
        // existing file in themes/, or built-in).
        let mut planned_schemes = BTreeSet::new();
        for (path, text) in &self.scheme_files {
            toml::from_str::<ColorLayer>(text).map_err(|err| {
                ConfigError::Parse(
                    ConfigDiagnostic::new(format!("invalid colour scheme: {err}"))
                        .in_file(Some(path)),
                )
            })?;
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                planned_schemes.insert(stem.to_owned());
            }
        }
        let existing_schemes: BTreeSet<String> = old_config
            .as_ref()
            .map(|old| old.scheme_names().map(str::to_owned).collect())
            .unwrap_or_default();
        for name in config.scheme_names() {
            if existing_schemes.contains(name) || planned_schemes.contains(name) {
                continue;
            }
            if let Err(message) = find_scheme(name, Some(&self.themes_dir)) {
                return Err(ConfigError::Parse(
                    ConfigDiagnostic::new(message).in_file(Some(&self.config_path)),
                )
                .into());
            }
        }
        Ok(ImportPlan {
            config_path: self.config_path,
            old_text: self.old_text,
            new_text,
            scheme_files: self.scheme_files,
            profiles: self.profiles,
            triggers: self.triggers,
            link_rules: self.link_rules,
            keybindings: self.keybindings,
            skipped: self.skipped,
        })
    }

    pub(crate) fn skip(&mut self, profile: Option<&str>, setting: &str, reason: impl Into<String>) {
        let skipped = Skipped {
            profile: profile.map(str::to_owned),
            setting: setting.to_owned(),
            reason: reason.into(),
        };
        if !self.skipped.contains(&skipped) {
            self.skipped.push(skipped);
        }
    }

    /// Set an option of the whole app (validated) in the document: `default_profile` or one of
    /// `[hotkey]`. Any other option is a general setting: see [`Editor::leave`].
    pub(crate) fn set(&mut self, key: &str, value: impl Into<ConfigValue>) {
        if key != "default_profile" && !key.starts_with("hotkey.") {
            self.leave(None, key, key, value);
            return;
        }
        let Some(option) = self.general.iter().find(|o| o.key == key) else {
            self.skip(None, key, "pytty has no such setting");
            return;
        };
        match validate(option.kind, value.into()) {
            Ok(value) => {
                let keys: Vec<&str> = key.split('.').collect();
                if let Err(message) = edit(&mut self.doc, &keys, value.to_toml()) {
                    self.skip(None, key, message);
                }
            }
            Err(message) => self.skip(None, key, message),
        }
    }

    /// List `setting` of the other terminal as not imported: pytty has it only as the general
    /// option `key`, which an import does not change. The reason names the page and the
    /// `value` to set there. Nothing to tell when the option has this value already.
    pub(crate) fn leave(
        &mut self,
        profile: Option<&str>,
        setting: &str,
        key: &str,
        value: impl Into<ConfigValue>,
    ) {
        let Some(option) = self.general.iter().find(|o| o.key == key) else {
            self.skip(profile, setting, "pytty has no such setting");
            return;
        };
        let reason = match validate(option.kind, value.into()) {
            Ok(value) => {
                let now = match &option.value {
                    ConfigValue::Unset => &option.default,
                    value => value,
                };
                if *now == value {
                    return;
                }
                let page = settings_page_for_option(key, option.section)
                    .map_or(option.section_title, |page| page.title);
                format!(
                    "the same for all profiles in pytty; set \"{}\" to {} in Settings > {page}",
                    option.title,
                    shown(option.kind, &value)
                )
            }
            Err(message) => message,
        };
        self.skip(profile, setting, reason);
    }

    /// Make the imported profile `name` the one for new windows, unless the file names one:
    /// that is a choice of the user.
    pub(crate) fn set_default_profile(&mut self, name: &str) {
        match self.doc.get("default_profile") {
            None => self.set("default_profile", name),
            Some(item) if item.as_str() == Some(name) => {}
            Some(_) => self.skip(
                Some(name),
                "default profile",
                "your configuration selects the profile for new windows; left as it is",
            ),
        }
    }

    /// Set `[keybindings] "<chord>" = "<action>"`.
    pub(crate) fn bind(&mut self, chord: &str, action: &str) {
        if edit(
            &mut self.doc,
            &["keybindings", chord],
            Some(toml_keybinding_value(action)),
        )
        .is_ok()
        {
            self.keybindings += 1;
        }
    }

    /// Whether the config already has a profile with this name (it is left alone).
    pub(crate) fn has_profile(&self, name: &str) -> bool {
        self.doc
            .get("profiles")
            .and_then(Item::as_table_like)
            .is_some_and(|t| t.contains_key(name))
    }

    /// Add `[profiles.<name>]`, without the fields whose value pytty does not take (a font size
    /// that is out of its range): they go to the skipped list.
    pub(crate) fn add_profile(&mut self, name: &str, mut table: Table) {
        let bad: Vec<(String, String)> = table
            .iter()
            .filter_map(|(field, item)| {
                let (kind, _) = field_kind(field)?;
                let value = ConfigValue::from_toml(item.as_value()?)?;
                let message = validate(kind, value).err()?;
                Some((field.to_owned(), message))
            })
            .collect();
        for (field, message) in bad {
            table.remove(&field);
            self.skip(Some(name), &field, message);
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

    /// Write one set of colours as `themes/<name>.toml`.
    pub(crate) fn write_layer(&mut self, name: &str, comment: &str, colors: &ColorLayer) {
        let text = format!("# {comment}\n\n{}", colors.to_toml());
        let path = self.themes_dir.join(format!("{name}.toml"));
        self.scheme_files.retain(|(p, _)| *p != path);
        self.scheme_files.push((path, text));
    }

    pub(crate) fn push_unique(&mut self, key: &str, table: Table) -> bool {
        self.push_unique_in(&[key], table)
    }

    /// Append to an array of tables unless an equal entry is there (same regex and action).
    pub(crate) fn push_unique_in(&mut self, keys: &[&str], mut table: Table) -> bool {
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

/// A value as a settings window shows it: "on", `0.9`, `"Dark"`.
fn shown(kind: OptionKind, value: &ConfigValue) -> String {
    match (kind, value) {
        (_, ConfigValue::Bool(on)) => if *on { "on" } else { "off" }.to_owned(),
        (OptionKind::Choice(choices), ConfigValue::Text(text)) => {
            let label = choices.iter().find(|c| c.value == text).map(|c| c.label);
            format!("\"{}\"", label.unwrap_or(text))
        }
        _ => value.to_string(),
    }
}

/// The name of the imported profile `name`, when it is a name of the built-in profile: the
/// name of its terminal goes before it ("iTerm2 Default"). `taken` are the names of all
/// profiles of the import.
pub(crate) fn name_beside_built_in(terminal: &str, name: &str, taken: &[String]) -> Option<String> {
    is_built_in_name(name).then(|| {
        let base = format!("{terminal} {name}");
        let free = |name: &String| !taken.contains(name);
        std::iter::once(base.clone())
            .chain((2..).map(|n| format!("{base} {n}")))
            .find(free)
            .unwrap_or(base)
    })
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

/// A file-name-safe lowercase form of a profile or scheme name.
pub(crate) fn slug(name: &str) -> String {
    let slug: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let mut out = String::with_capacity(slug.len());
    for c in slug.trim_matches('-').chars() {
        // One dash for a run of separators ("One Half Dark+" is "one-half-dark").
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    if out.is_empty() {
        "profile".into()
    } else {
        out
    }
}

/// The one-line reason of a regex error (they span several lines with a caret).
pub(crate) fn regex_problem(err: &regex::Error) -> String {
    let text = err.to_string();
    let last = text
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(&text);
    last.trim().trim_start_matches("error: ").to_owned()
}

/// For the tests of each importer.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A file with general settings of the user, which no import changes.
    pub(crate) const GENERAL: &str = "[font]\nfamily = \"Iosevka\"\nsize = 15.0\nligatures = true\n\n\
        [theme]\ndark = \"nord\"\nlight = \"nord-light\"\nappearance = \"system\"\n\n\
        [colors]\nbackground = \"#101820\"\n\n\
        [background]\nimage = \"~/mine.png\"\nopacity = 0.2\n\n\
        [window]\ncolumns = 90\npadding = 3\nopacity = 0.8\nconfirm_close = true\n\n\
        [terminal]\ncommand = [\"fish\"]\ncwd = \"~/mine\"\ncursor_style = \"underline\"\nenv = { MINE = \"1\" }\n\n\
        [notifications]\nbell = \"both\"\n\n[clipboard]\ncopy_on_select = false\n";

    /// The built-in profile is the same after the import `plan`: each option but those that
    /// are for the whole app.
    pub(crate) fn assert_general_settings_stay(plan: &ImportPlan) {
        let options = |text: &str| -> Vec<(String, ConfigValue)> {
            Config::from_toml(text)
                .unwrap()
                .options()
                .into_iter()
                .filter(|o| {
                    o.key != "default_profile"
                        && !["hotkey", "keybindings", "links"].contains(&o.section)
                })
                .map(|o| (o.key, o.value))
                .collect()
        };
        assert!(!plan.profiles.is_empty());
        assert_eq!(options(&plan.old_text), options(&plan.new_text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(name: &str, text: Option<&str>) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pytty-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.toml");
        if let Some(text) = text {
            std::fs::write(&config, text).unwrap();
        }
        (dir, config)
    }

    #[test]
    fn finish_rejects_missing_scheme_set_by_import() {
        let (dir, config) = temp_config("missing-scheme", None);
        let mut editor = Editor::open(&config).unwrap();
        let mut table = Table::new();
        table["dark_theme"] = toml_edit::value("no-such-scheme");
        editor.add_profile("Default", table);

        let err = editor.finish().unwrap_err();
        assert!(
            err.to_string()
                .contains("unknown colour scheme `no-such-scheme`"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finish_accepts_planned_scheme_file() {
        let (dir, config) = temp_config("planned-scheme", None);
        let mut editor = Editor::open(&config).unwrap();
        let colors = ColorLayer {
            background: Some("#000000".into()),
            foreground: Some("#bbbbbb".into()),
            ..ColorLayer::default()
        };
        editor.write_layer("wt-custom", "test", &colors);
        let mut table = Table::new();
        table["dark_theme"] = toml_edit::value("wt-custom");
        table["light_theme"] = toml_edit::value("wt-custom");
        editor.add_profile("Default", table);

        let plan = editor.finish().unwrap();
        assert_eq!(plan.scheme_files.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finish_allows_preexisting_missing_scheme_in_config() {
        let (dir, config) = temp_config("preexisting-missing", Some("[theme]\ndark = \"gone\"\n"));
        let mut editor = Editor::open(&config).unwrap();
        editor.set("hotkey.animation_ms", 120_i64);

        editor.finish().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rule for every importer, also one that does not exist yet.
    #[test]
    fn only_options_of_the_whole_app_are_written() {
        let text = "[window]\npadding = 8\n";
        let (dir, config) = temp_config("rule", Some(text));
        let mut editor = Editor::open(&config).unwrap();
        for option in Config::schema() {
            if option.key == "default_profile" || option.key.starts_with("hotkey.") {
                continue;
            }
            editor.set(
                &option.key,
                crate::config::file::tests::other_value(&option),
            );
        }
        editor.leave(Some("a"), "padding", "window.padding", 8_i64);
        editor.leave(Some("a"), "opacity", "window.opacity", 0.9);
        editor.leave(Some("a"), "theme", "theme.appearance", "light");
        editor.leave(Some("a"), "blur", "window.blur", true);
        editor.leave(Some("a"), "rows", "window.rows", 100_000_i64);

        let plan = editor.finish().unwrap();

        assert_eq!(plan.new_text, text, "nothing written");
        let reasons: Vec<(&str, &str)> = plan
            .skipped
            .iter()
            .filter(|s| s.profile.is_some())
            .map(|s| (s.setting.as_str(), s.reason.as_str()))
            .collect();
        let set = "the same for all profiles in pytty; set";
        assert_eq!(
            reasons,
            [
                (
                    "opacity",
                    format!("{set} \"Opacity\" to 0.9 in Settings > Window").as_str()
                ),
                (
                    "theme",
                    format!("{set} \"Appearance\" to \"Light\" in Settings > Appearance").as_str()
                ),
                (
                    "blur",
                    format!("{set} \"Blur background\" to on in Settings > Window").as_str()
                ),
                ("rows", "100000 is outside 4..=500"),
            ],
            "the padding has the value already"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_field_of_a_profile_does_not_stop_the_import() {
        let (dir, config) = temp_config("bad-field", None);
        let mut editor = Editor::open(&config).unwrap();
        let mut table = Table::new();
        table["font_size"] = toml_edit::value(200.0);
        table["line_height"] = toml_edit::value(1.5);
        editor.add_profile("big", table);

        let plan = editor.finish().unwrap();

        let config = Config::from_toml(&plan.new_text).unwrap();
        assert_eq!(config.profiles["big"].font_size, None);
        assert_eq!(config.profiles["big"].line_height, Some(1.5));
        assert_eq!(plan.skipped.len(), 1, "{:?}", plan.skipped);
        assert_eq!(plan.skipped[0].setting, "font_size");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_profile_for_new_windows_is_a_choice_of_the_user() {
        for (text, expected, told) in [
            (None, "theirs", false),
            (Some("default_profile = \"Default\"\n"), "Default", true),
            (Some("default_profile = \"theirs\"\n"), "theirs", false),
        ] {
            let (dir, config) = temp_config("default-profile", text);
            let mut editor = Editor::open(&config).unwrap();
            editor.add_profile("theirs", Table::new());
            editor.set_default_profile("theirs");
            let plan = editor.finish().unwrap();
            let config = Config::from_toml(&plan.new_text).unwrap();
            assert_eq!(config.default_profile.as_deref(), Some(expected));
            assert_eq!(!plan.skipped.is_empty(), told, "{:?}", plan.skipped);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_name_of_the_built_in_profile_gets_the_name_of_the_terminal() {
        let name = |name: &str, taken: &[&str]| {
            let taken: Vec<String> = taken.iter().map(|t| (*t).to_owned()).collect();
            name_beside_built_in("iTerm2", name, &taken)
        };
        assert_eq!(name("Work", &["Work"]), None);
        assert_eq!(name("Default", &["Default"]).unwrap(), "iTerm2 Default");
        assert_eq!(name("PyTTY Default", &[]).unwrap(), "iTerm2 PyTTY Default");
        assert_eq!(
            name("Default", &["Default", "iTerm2 Default"]).unwrap(),
            "iTerm2 Default 2"
        );
    }
}
