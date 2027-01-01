//! Profiles as a settings window edits them. A profile is a `[profiles.<name>]` table: named
//! settings over the general ones, for new sessions (`default_profile`, the hotkey window,
//! the menus, the command palette) and for the panes that its `when` rules match.
//!
//! - [`Config::profile_options`]: the fields of a profile as options, with keys
//!   `profiles.<name>.<field>`. [`Config::option`] and [`ConfigFile::set`] (thus
//!   `Workspace::set_config`) read and write them as any other option.
//! - [`Config::check_profile_name`]: the names that a new or renamed profile can have.
//! - [`ConfigFile::create_profile`], [`ConfigFile::duplicate_profile`],
//!   [`ConfigFile::rename_profile`], [`ConfigFile::delete_profile`] and
//!   [`ConfigFile::set_profile_rules`]: edits of the file that keep its comments and keep
//!   the references to a profile correct.
//! - [`ProfileUses`]: what uses a profile, and what a delete changes.
//! - [`Config::built_in_profile`]: the profile "Default", which is the general settings with a
//!   name and has no table. [`Config::profile_names`] has it before the tables.

use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value};

use super::diagnostic::dotted_key;
use super::file::{edit, remove_entry, toml_keybinding_value};
use super::schema::{SectionInfo, Setting, float, int};
use super::{
    ColorLayer, Config, ConfigError, ConfigFile, ConfigOption, ConfigValue, CursorStyleName,
    ImageFitName, OptionAsAltName, OptionKind, Profile, ProfileRule,
};
use crate::action::KeyChord;

/// What a profile is and how pytty uses one, for the top of a profiles page.
pub const PROFILES_DESCRIPTION: &str = "A profile is a set of settings, such as a command, a folder, color schemes or a badge, that replaces the general settings in the terminals that use it. Open a window or a tab with it from the menu (New Window with Profile, New Tab with Profile) or the command palette, select it as the default profile or for the hotkey window, or let its rules switch a terminal to it automatically.";

/// What uses a profile, from [`Config::profile_uses`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileUses {
    /// `default_profile` names it: new windows and tabs use it.
    pub default: bool,
    /// `hotkey.profile` names it: the hotkey window uses it.
    pub hotkey: bool,
    /// The `[[triggers]]` that run only in its panes.
    pub triggers: usize,
    /// Its `when` rules, which switch panes to it automatically.
    pub rules: usize,
}

/// The name of the built-in profile, and its name while the file has a table `Default` (in
/// any case), such as the one that the import makes from the first profile of iTerm2. The
/// second name is always that of the built-in profile, also when a table has it: a reference
/// to it stays correct when the user renames the table `Default`.
const BUILT_IN: &str = "Default";
const BUILT_IN_LONG: &str = "PyTTY Default";

/// Whether `name` is the built-in profile, in a file with the profiles `tables`.
fn is_built_in<'a>(tables: impl IntoIterator<Item = &'a str>, name: &str) -> bool {
    is_reserved(name)
        || name.eq_ignore_ascii_case(BUILT_IN)
            && !tables.into_iter().any(|t| t.eq_ignore_ascii_case(BUILT_IN))
}

/// Whether `name` is [`BUILT_IN_LONG`]: pytty does not use a table with this name.
pub(super) fn is_reserved(name: &str) -> bool {
    name.eq_ignore_ascii_case(BUILT_IN_LONG)
}

/// Whether `name` is one of the two names of the built-in profile, in any case. No new profile
/// gets such a name.
pub(crate) fn is_built_in_name(name: &str) -> bool {
    is_reserved(name) || name.eq_ignore_ascii_case(BUILT_IN)
}

/// Whether an option of the file `doc` can name the profile `name`: a table or the built-in
/// profile.
pub(super) fn has_profile(doc: &DocumentMut, name: &str) -> bool {
    let tables = names(doc);
    tables.contains(&name) || is_built_in(tables, name)
}

const STARTUP: SectionInfo = SectionInfo {
    key: "startup",
    title: "Startup",
};
const APPEARANCE: SectionInfo = SectionInfo {
    key: "appearance",
    title: "Appearance",
};
const BEHAVIOR: SectionInfo = SectionInfo {
    key: "behavior",
    title: "Behavior",
};
const COLORS: SectionInfo = SectionInfo {
    key: "colors",
    title: "Colors",
};

/// The end of the help of a field that the profile does not set, when the general option
/// applies then.
const UNSET_GENERAL: &str = "Not set: uses the general setting.";

/// A field of `[profiles.<name>]` that settings windows show as an option. `when` is not
/// one: [`ConfigFile::set_profile_rules`] writes it.
struct Field {
    /// The key in the profile's table: `cwd`, `colors.background`.
    key: String,
    title: &'static str,
    help: String,
    kind: OptionKind,
    /// The group of a settings window, given as the option's section.
    group: SectionInfo,
    /// The general option that applies when the profile does not set the field.
    general: Option<&'static str>,
    /// What applies when the profile does not set the field, at the end of the help.
    unset: &'static str,
}

/// The fields, in the order that settings windows show them.
fn fields() -> Vec<Field> {
    let field = |key: &str, title, help: &str, kind, group, general, unset| Field {
        key: key.to_owned(),
        title,
        help: help.to_owned(),
        kind,
        group,
        general,
        unset,
    };
    let mut fields = vec![
        field(
            "command",
            "Command",
            "Program and arguments; an empty list runs your login shell.",
            OptionKind::TextList,
            STARTUP,
            Some("terminal.command"),
            UNSET_GENERAL,
        ),
        field(
            "cwd",
            "Working directory",
            "Where new panes start; `~` is your home.",
            OptionKind::Text,
            STARTUP,
            Some("terminal.cwd"),
            UNSET_GENERAL,
        ),
        field(
            "env",
            "Environment",
            "Variables added to the general ones. Keep secrets out: use your shell profile or a keychain.",
            OptionKind::Environment,
            STARTUP,
            None,
            "",
        ),
        field(
            "dark_theme",
            "Dark scheme",
            "Colour scheme in dark mode.",
            OptionKind::ColorScheme,
            APPEARANCE,
            Some("theme.dark"),
            UNSET_GENERAL,
        ),
        field(
            "light_theme",
            "Light scheme",
            "Colour scheme in light mode.",
            OptionKind::ColorScheme,
            APPEARANCE,
            Some("theme.light"),
            UNSET_GENERAL,
        ),
        field(
            "font_family",
            "Font family",
            "The font of the text.",
            OptionKind::FontFamily,
            APPEARANCE,
            Some("font.family"),
            UNSET_GENERAL,
        ),
        field(
            "font_size",
            "Font size",
            "Size in points; zoom scales it.",
            float(4.0, 72.0),
            APPEARANCE,
            Some("font.size"),
            UNSET_GENERAL,
        ),
        field(
            "font_weight",
            "Font weight",
            "Weight of regular text, 100 (thin) to 900 (black); 400 is normal.",
            int(100, 900),
            APPEARANCE,
            Some("font.weight"),
            UNSET_GENERAL,
        ),
        field(
            "font_bold_weight",
            "Bold font weight",
            "Weight of bold text, 100 (thin) to 900 (black); 700 is normal.",
            int(100, 900),
            APPEARANCE,
            Some("font.bold_weight"),
            UNSET_GENERAL,
        ),
        field(
            "ligatures",
            "Ligatures",
            "Use the font's programming ligatures.",
            OptionKind::Bool,
            APPEARANCE,
            Some("font.ligatures"),
            UNSET_GENERAL,
        ),
        field(
            "font_features",
            "Font features",
            "Extra OpenType features, such as `ss01`, `cv05=2` or `-zero`, in place of the general ones.",
            OptionKind::TextList,
            APPEARANCE,
            Some("font.features"),
            UNSET_GENERAL,
        ),
        field(
            "font_variations",
            "Font variations",
            "Variable font axes for every style, such as `wdth=87.5`, in place of the general ones.",
            OptionKind::TextList,
            APPEARANCE,
            Some("font.variations"),
            UNSET_GENERAL,
        ),
        field(
            "line_height",
            "Line height",
            "Multiplier on the font's natural line height.",
            float(0.5, 3.0),
            APPEARANCE,
            Some("font.line_height"),
            UNSET_GENERAL,
        ),
        field(
            "cell_width",
            "Cell width",
            "Multiplier on the cell width.",
            float(0.5, 3.0),
            APPEARANCE,
            Some("font.cell_width"),
            UNSET_GENERAL,
        ),
        field(
            "badge",
            "Badge",
            "Text drawn large and translucent in the corner of the pane, such as PROD.",
            OptionKind::Text,
            APPEARANCE,
            None,
            "Not set: no badge.",
        ),
        field(
            "background_image",
            "Background image",
            "Image file under the text; `~` is your home.",
            OptionKind::Text,
            APPEARANCE,
            Some("background.image"),
            UNSET_GENERAL,
        ),
        field(
            "background_opacity",
            "Background image opacity",
            "How much the image covers the background colour.",
            float(0.0, 1.0),
            APPEARANCE,
            Some("background.opacity"),
            UNSET_GENERAL,
        ),
        field(
            "background_fit",
            "Background image fit",
            "How the image fills the pane.",
            ImageFitName::KIND,
            APPEARANCE,
            Some("background.fit"),
            UNSET_GENERAL,
        ),
        field(
            "cursor_style",
            "Cursor style",
            "Cursor shape in new panes.",
            CursorStyleName::KIND,
            APPEARANCE,
            Some("terminal.cursor_style"),
            UNSET_GENERAL,
        ),
        field(
            "cursor_blink",
            "Blinking cursor",
            "Blink the cursor in new panes.",
            OptionKind::Bool,
            APPEARANCE,
            Some("terminal.cursor_blink"),
            UNSET_GENERAL,
        ),
        field(
            "bold_is_bright",
            "Bold is bright",
            "Bold text in colours 0-7 uses the bright variants.",
            OptionKind::Bool,
            APPEARANCE,
            Some("terminal.bold_is_bright"),
            UNSET_GENERAL,
        ),
        field(
            "timestamps",
            "Timestamps",
            "Show when each line was printed, in a column at the right of the pane.",
            OptionKind::Bool,
            APPEARANCE,
            Some("terminal.timestamps"),
            UNSET_GENERAL,
        ),
        field(
            "option_as_alt",
            "Option as Alt",
            "macOS: which Option keys act as Alt/Meta in new panes instead of typing special characters.",
            OptionAsAltName::KIND,
            BEHAVIOR,
            Some("terminal.option_as_alt"),
            UNSET_GENERAL,
        ),
        field(
            "close_on_exit",
            "Close on exit",
            "Close a pane when its program ends.",
            OptionKind::Bool,
            BEHAVIOR,
            Some("terminal.close_on_exit"),
            UNSET_GENERAL,
        ),
    ];
    let mut colors = Vec::new();
    ColorLayer::default().collect_options(&ColorLayer::default(), COLORS, &mut colors);
    fields.extend(colors.into_iter().map(|option| Field {
        key: option.key,
        title: option.title,
        help: option.help,
        kind: option.kind,
        group: COLORS,
        general: None,
        unset: "Not set: the colour of the scheme.",
    }));
    fields
}

/// The kind of field `field` of a profile (`font_size`, `colors.background`), and whether a
/// general option applies when the profile does not set it.
pub(crate) fn field_kind(field: &str) -> Option<(OptionKind, bool)> {
    fields()
        .into_iter()
        .find(|f| f.key == field)
        .map(|f| (f.kind, f.general.is_some()))
}

/// The values that `profile` sets, by field key.
fn values(profile: &Profile) -> Vec<(String, ConfigValue)> {
    let Profile {
        command,
        cwd,
        env,
        dark_theme,
        light_theme,
        colors,
        font_family,
        font_size,
        font_weight,
        font_bold_weight,
        font_features,
        font_variations,
        ligatures,
        line_height,
        cell_width,
        badge,
        background_image,
        background_opacity,
        background_fit,
        cursor_style,
        cursor_blink,
        bold_is_bright,
        timestamps,
        option_as_alt,
        close_on_exit,
        when: _,
        keybindings: _,
    } = profile;
    let mut values: Vec<(String, ConfigValue)> = [
        ("command", command.to_value()),
        ("cwd", cwd.to_value()),
        ("env", env.to_value()),
        ("dark_theme", dark_theme.to_value()),
        ("light_theme", light_theme.to_value()),
        ("font_family", font_family.to_value()),
        ("font_size", font_size.to_value()),
        ("font_weight", font_weight.to_value()),
        ("font_bold_weight", font_bold_weight.to_value()),
        ("font_features", font_features.to_value()),
        ("font_variations", font_variations.to_value()),
        ("ligatures", ligatures.to_value()),
        ("line_height", line_height.to_value()),
        ("cell_width", cell_width.to_value()),
        ("badge", badge.to_value()),
        ("background_image", background_image.to_value()),
        ("background_opacity", background_opacity.to_value()),
        ("background_fit", background_fit.to_value()),
        ("cursor_style", cursor_style.to_value()),
        ("cursor_blink", cursor_blink.to_value()),
        ("bold_is_bright", bold_is_bright.to_value()),
        ("timestamps", timestamps.to_value()),
        ("option_as_alt", option_as_alt.to_value()),
        ("close_on_exit", close_on_exit.to_value()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect();
    if let Some(colors) = colors {
        let mut options = Vec::new();
        colors.collect_options(&ColorLayer::default(), COLORS, &mut options);
        values.extend(options.into_iter().map(|o| (o.key, o.value)));
    }
    values
}

/// The option key of `field` of profile `name`: `profiles.<name>.<field>`, with the name
/// quoted when it is not a bare TOML key.
fn option_key(name: &str, field: &str) -> String {
    let keys: Vec<&str> = ["profiles", name]
        .into_iter()
        .chain(field.split('.'))
        .collect();
    dotted_key(&keys)
}

/// The profile name and the field of option key `profiles.<name>.<field>`, as
/// [`Config::profile_options`] writes it (TOML key syntax, a name in quotes when it needs
/// them), for example `("My Work", "command")`.
pub fn split_profile_key(key: &str) -> Option<(String, String)> {
    if !key.starts_with("profiles.") {
        return None;
    }
    let keys = toml_edit::Key::parse(key).ok()?;
    let [first, name, field @ ..] = keys.as_slice() else {
        return None;
    };
    if first.get() != "profiles" || field.is_empty() {
        return None;
    }
    let field: Vec<&str> = field.iter().map(toml_edit::Key::get).collect();
    Some((name.get().to_owned(), field.join(".")))
}

impl Config {
    /// The fields of profile `name` as options (all but `when`, see
    /// [`ConfigFile::set_profile_rules`]); empty when there is no such profile.
    ///
    /// - `key`: `profiles.<name>.<field>`; [`Config::option`] finds it, and
    ///   [`ConfigFile::set`] writes it. `ConfigValue::Unset` removes the field.
    /// - `section` and `section_title`: the group to show it in (`startup`, `appearance`,
    ///   `behavior`, `colors`).
    /// - `value`: what the profile sets, `Unset` when it sets nothing (also for an empty
    ///   table or colour list).
    /// - `default`: what applies when the profile does not set the field: the value in
    ///   effect of the general option (`theme.dark` for `dark_theme`), or `Unset`.
    /// - `help`: ends with what applies when the profile does not set the field.
    pub fn profile_options(&self, name: &str) -> Vec<ConfigOption> {
        let Some(profile) = self.profiles.get(name) else {
            return Vec::new();
        };
        let general = self.options();
        let values = values(profile);
        fields()
            .into_iter()
            .map(|field| {
                let value = values
                    .iter()
                    .find(|(key, _)| *key == field.key)
                    .map(|(_, value)| value.clone())
                    .filter(|value| !is_empty(value))
                    .unwrap_or_default();
                let default = field
                    .general
                    .and_then(|key| general.iter().find(|o| o.key == key))
                    .map(|o| match &o.value {
                        ConfigValue::Unset => o.default.clone(),
                        value => value.clone(),
                    })
                    .unwrap_or_default();
                let help = if value == ConfigValue::Unset && !field.unset.is_empty() {
                    format!("{} {}", field.help, field.unset)
                } else {
                    field.help
                };
                ConfigOption {
                    key: option_key(name, &field.key),
                    section: field.group.key,
                    section_title: field.group.title,
                    title: field.title,
                    help,
                    kind: field.kind,
                    default,
                    value,
                }
            })
            .collect()
    }

    /// Field `field` of profile `name` as an option.
    pub(super) fn profile_option(&self, name: &str, field: &str) -> Option<ConfigOption> {
        let key = option_key(name, field);
        self.profile_options(name)
            .into_iter()
            .find(|o| o.key == key)
    }

    /// The profile that is the general settings: each setting of the file outside
    /// `[profiles]`. It has no table. Its name is `Default`, or `PyTTY Default` while the file
    /// has a table `Default` (in any case).
    pub fn built_in_profile(&self) -> &'static str {
        if self.is_built_in_profile(BUILT_IN) {
            BUILT_IN
        } else {
            BUILT_IN_LONG
        }
    }

    /// Whether `name` is the built-in profile ([`Config::built_in_profile`]), in any case.
    /// `PyTTY Default` always is, `Default` only while no table has the name.
    pub fn is_built_in_profile(&self, name: &str) -> bool {
        is_built_in(self.profiles.keys().map(String::as_str), name)
    }

    /// Whether an option, a window or a tab can use the profile `name`: a table or the
    /// built-in profile.
    pub fn has_profile(&self, name: &str) -> bool {
        self.profiles.contains_key(name) || self.is_built_in_profile(name)
    }

    /// The name of each profile for a list: the built-in one, then the tables in their order.
    pub fn profile_names(&self) -> Vec<&str> {
        let tables = self.profiles.keys().map(String::as_str);
        std::iter::once(self.built_in_profile())
            .chain(tables.filter(|name| !is_reserved(name)))
            .collect()
    }

    /// Whether `a` and `b` are names of one profile: the built-in profile has two.
    pub(super) fn is_same_profile(&self, a: &str, b: &str) -> bool {
        a == b || self.is_built_in_profile(a) && self.is_built_in_profile(b)
    }

    /// Whether a new profile, or profile `renaming` after a rename, can be called `name`:
    /// not empty, no space at the start or end, no control character, no other profile
    /// with the same name in any case, and not a name of the built-in profile (`Default` and
    /// `PyTTY Default`). Any other character is allowed: the file quotes a
    /// name that is not a bare TOML key (`[profiles."My Work"]`).
    pub fn check_profile_name(&self, name: &str, renaming: Option<&str>) -> Result<(), String> {
        check_name(self.profiles.keys().map(String::as_str), name, renaming)
    }

    /// What uses profile `name`.
    pub fn profile_uses(&self, name: &str) -> ProfileUses {
        ProfileUses {
            default: self.default_profile.as_deref() == Some(name),
            hotkey: self.hotkey.profile.as_deref() == Some(name),
            triggers: self
                .triggers
                .iter()
                .filter(|t| t.profile.as_deref() == Some(name))
                .count(),
            rules: self.profiles.get(name).map_or(0, |p| p.when.len()),
        }
    }
}

/// An empty list or table sets nothing.
fn is_empty(value: &ConfigValue) -> bool {
    match value {
        ConfigValue::Table(pairs) => pairs.is_empty(),
        ConfigValue::List(items) => items.is_empty(),
        _ => false,
    }
}

fn check_name<'a>(
    existing: impl IntoIterator<Item = &'a str>,
    name: &str,
    renaming: Option<&str>,
) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("The name is empty".into());
    }
    if name.trim() != name {
        return Err("The name starts or ends with a space".into());
    }
    if name.chars().any(char::is_control) {
        return Err("The name contains a control character".into());
    }
    let lower = name.to_lowercase();
    let taken = existing
        .into_iter()
        .any(|other| Some(other) != renaming && other.to_lowercase() == lower);
    if taken {
        return Err("A profile with this name exists".into());
    }
    // A table `Default` of an import keeps its name, also in another case.
    let keeps = renaming.is_some_and(|old| old.to_lowercase() == lower);
    if !keeps && is_built_in_name(name) {
        return Err("This name is the built-in profile".into());
    }
    Ok(())
}

impl ProfileUses {
    /// What uses the profile, for a row of a list of profiles, such as "Default profile,
    /// hotkey window"; empty when only the menus and the command palette can use it.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.default {
            parts.push("default profile".into());
        }
        if self.hotkey {
            parts.push("hotkey window".into());
        }
        if self.rules > 0 {
            parts.push("switches automatically".into());
        }
        match self.triggers {
            0 => {}
            1 => parts.push("1 trigger".into()),
            n => parts.push(format!("{n} triggers")),
        }
        let text = parts.join(", ");
        let mut chars = text.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => text,
        }
    }

    /// The body of the question before a delete: what the delete changes.
    pub fn delete_text(&self) -> String {
        let mut text = String::from(
            "The profile and its settings are removed from the configuration file. This cannot be undone.",
        );
        if self.default {
            text.push_str(
                " It is the default profile: new windows and tabs then use the general settings.",
            );
        }
        if self.hotkey {
            text.push_str(" The hotkey window then uses the default profile.");
        }
        match self.triggers {
            0 => {}
            1 => text.push_str(" The trigger that runs only in this profile is removed too."),
            n => text.push_str(&format!(
                " The {n} triggers that run only in this profile are removed too."
            )),
        }
        text
    }
}

fn no_profile(name: &str) -> ConfigError {
    ConfigError::Invalid {
        key: dotted_key(&["profiles", name]),
        message: format!("no profile named `{name}`"),
    }
}

fn bad_name(message: String) -> ConfigError {
    ConfigError::Invalid {
        key: "profiles".into(),
        message,
    }
}

impl ConfigFile {
    /// [`ConfigFile::set`] for a key of [`Config::profile_options`]: the profile must exist.
    pub(super) fn set_profile_field(
        &self,
        key: &str,
        profile: &str,
        field: &str,
        value: ConfigValue,
    ) -> Result<Config, ConfigError> {
        let invalid = |message: String| ConfigError::Invalid {
            key: key.to_owned(),
            message,
        };
        let kind = fields()
            .into_iter()
            .find(|f| f.key == field)
            .ok_or_else(|| invalid("no such option".into()))?
            .kind;
        let value = self.checked(kind, value).map_err(invalid)?;
        let keys: Vec<&str> = ["profiles", profile]
            .into_iter()
            .chain(field.split('.'))
            .collect();
        self.edit_document(|doc| {
            if profile_item(doc, profile).is_none() {
                return Err(no_profile(profile));
            }
            edit(doc, &keys, value.to_toml()).map_err(invalid)
        })
    }

    /// Add an empty `[profiles.<name>]` table after the last profile (see
    /// [`Config::check_profile_name`] for the names). A missing file is created from the
    /// template first.
    pub fn create_profile(&self, name: &str) -> Result<Config, ConfigError> {
        self.edit_document(|doc| {
            check_name(names(doc), name, None).map_err(bad_name)?;
            insert_profile(doc, name, Table::new());
            Ok(())
        })
    }

    /// Add a copy of profile `source` with the name `name`, after the last profile. Triggers
    /// that run only in `source` are not copied.
    pub fn duplicate_profile(&self, source: &str, name: &str) -> Result<Config, ConfigError> {
        self.edit_document(|doc| {
            let table = match profile_item(doc, source).cloned() {
                Some(Item::Table(table)) => table,
                Some(Item::Value(Value::InlineTable(table))) => table.into_table(),
                _ => return Err(no_profile(source)),
            };
            check_name(names(doc), name, None).map_err(bad_name)?;
            let mut table = table;
            clear_positions(&mut table);
            table.decor_mut().clear();
            insert_profile(doc, name, table);
            Ok(())
        })
    }

    /// Give profile `old` the name `new`. Its table stays in its place with its comments, and
    /// `default_profile`, `hotkey.profile` and the `profile` of `[[triggers]]` that name `old`
    /// name `new`. A change of case only is allowed.
    pub fn rename_profile(&self, old: &str, new: &str) -> Result<Config, ConfigError> {
        self.edit_document(|doc| {
            if profile_item(doc, old).is_none() {
                return Err(no_profile(old));
            }
            check_name(names(doc), new, Some(old)).map_err(bad_name)?;
            if old != new
                && let Some(profiles) = doc.get_mut("profiles").and_then(Item::as_table_like_mut)
                && let Some(table) = profiles.remove(old)
            {
                profiles.insert(new, table);
                update_references(doc, old, Some(new));
            }
            Ok(())
        })
    }

    /// Remove profile `name` with its settings. `default_profile` and `hotkey.profile` that
    /// name it are removed (the general settings and the default profile apply), and so are
    /// the `[[triggers]]` that run only in it. Comments above its table stay in the file.
    pub fn delete_profile(&self, name: &str) -> Result<Config, ConfigError> {
        self.edit_document(|doc| {
            let removed = doc
                .get_mut("profiles")
                .and_then(Item::as_table_like_mut)
                .and_then(|profiles| profiles.remove(name))
                .ok_or_else(|| no_profile(name))?;
            if let Item::Table(table) = &removed
                && let (Some(position), Some(comments)) =
                    (table.position(), comment_lines(table.decor()))
            {
                keep_comments(doc, position, &comments);
            }
            update_references(doc, name, None);
            Ok(())
        })
    }

    /// Replace the `when` rules of profile `name` (no rules: remove `when`). Each rule must
    /// set a field and have valid patterns ([`ProfileRule::check`]); the error key is
    /// `profiles.<name>.when.<index>.<field>`.
    pub fn set_profile_rules(
        &self,
        name: &str,
        rules: &[ProfileRule],
    ) -> Result<Config, ConfigError> {
        let key = option_key(name, "when");
        for (index, rule) in rules.iter().enumerate() {
            rule.check()
                .map_err(|(field, message)| ConfigError::Invalid {
                    key: match field {
                        "" => format!("{key}.{index}"),
                        field => format!("{key}.{index}.{field}"),
                    },
                    message,
                })?;
        }
        let value =
            (!rules.is_empty()).then(|| Value::Array(rules.iter().map(rule_value).collect()));
        self.edit_document(|doc| {
            if profile_item(doc, name).is_none() {
                return Err(no_profile(name));
            }
            edit(doc, &["profiles", name, "when"], value).map_err(|message| ConfigError::Invalid {
                key: key.clone(),
                message,
            })
        })
    }

    /// Clear all field overrides, `when` rules, and `keybindings` of profile `name`, keeping
    /// the profile table intact so it inherits every general setting.
    pub fn reset_profile(&self, name: &str) -> Result<Config, ConfigError> {
        self.edit_document(|doc| {
            let Some(profiles) = doc.get_mut("profiles").and_then(Item::as_table_like_mut) else {
                return Err(no_profile(name));
            };
            let Some(item) = profiles.get_mut(name) else {
                return Err(no_profile(name));
            };
            match item {
                Item::Table(table) => {
                    let mut empty = Table::new();
                    empty.set_position(table.position());
                    *empty.decor_mut() = table.decor().clone();
                    *table = empty;
                }
                Item::Value(Value::InlineTable(inline)) => {
                    inline.clear();
                }
                _ => return Err(no_profile(name)),
            }
            Ok(())
        })
    }

    /// Set (`Some(value)`) or remove (`None`) a keybinding for `chord` in
    /// `[profiles.<profile>.keybindings]`, matching any existing spelling of `chord`.
    pub fn set_profile_keybinding(
        &self,
        profile: &str,
        chord: KeyChord,
        value: Option<&str>,
    ) -> Result<Config, ConfigError> {
        let key = option_key(profile, "keybindings");
        self.edit_document(|doc| {
            if profile_item(doc, profile).is_none() {
                return Err(no_profile(profile));
            }
            let existing: Vec<String> = doc
                .get("profiles")
                .and_then(Item::as_table_like)
                .and_then(|p| p.get(profile))
                .and_then(Item::as_table_like)
                .and_then(|p| p.get("keybindings"))
                .and_then(Item::as_table_like)
                .map(|kb| {
                    kb.iter()
                        .filter(|(k, _)| k.parse::<KeyChord>().ok() == Some(chord))
                        .map(|(k, _)| k.to_owned())
                        .collect()
                })
                .unwrap_or_default();
            for old_key in existing {
                edit(doc, &["profiles", profile, "keybindings", &old_key], None).map_err(
                    |message| ConfigError::Invalid {
                        key: key.clone(),
                        message,
                    },
                )?;
            }
            if let Some(val) = value {
                let chord_key = chord.to_string();
                edit(
                    doc,
                    &["profiles", profile, "keybindings", &chord_key],
                    Some(toml_keybinding_value(val)),
                )
                .map_err(|message| ConfigError::Invalid {
                    key: key.clone(),
                    message,
                })?;
            } else {
                let empty = doc
                    .get("profiles")
                    .and_then(Item::as_table_like)
                    .and_then(|p| p.get(profile))
                    .and_then(Item::as_table_like)
                    .and_then(|p| p.get("keybindings"))
                    .and_then(Item::as_table_like)
                    .is_some_and(TableLike::is_empty);
                if empty {
                    let _ = remove_entry(
                        doc,
                        &[
                            "profiles".to_owned(),
                            profile.to_owned(),
                            "keybindings".to_owned(),
                        ],
                    );
                }
            }
            Ok(())
        })
    }

    /// Clear `[profiles.<profile>.keybindings]` for `profile`.
    pub fn reset_profile_keybindings(&self, profile: &str) -> Result<Config, ConfigError> {
        let key = option_key(profile, "keybindings");
        self.edit_document(|doc| {
            if profile_item(doc, profile).is_none() {
                return Err(no_profile(profile));
            }
            let has_kb = doc
                .get("profiles")
                .and_then(Item::as_table_like)
                .and_then(|p| p.get(profile))
                .and_then(Item::as_table_like)
                .and_then(|p| p.get("keybindings"))
                .is_some();
            if has_kb {
                remove_entry(
                    doc,
                    &[
                        "profiles".to_owned(),
                        profile.to_owned(),
                        "keybindings".to_owned(),
                    ],
                )
                .map_err(|message| ConfigError::Invalid {
                    key: key.clone(),
                    message,
                })?;
            }
            Ok(())
        })
    }
}

/// `{ host = "...", cwd = "..." }` with the fields that `rule` sets.
fn rule_value(rule: &ProfileRule) -> Value {
    let ProfileRule {
        host,
        user,
        cwd,
        command,
    } = rule;
    let table: InlineTable = [
        ("host", host),
        ("user", user),
        ("cwd", cwd),
        ("command", command),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some((key, Value::from(value.as_deref()?))))
    .collect();
    Value::InlineTable(table)
}

fn profile_item<'a>(doc: &'a DocumentMut, name: &str) -> Option<&'a Item> {
    doc.get("profiles")?.as_table_like()?.get(name)
}

/// The profile names of the file.
fn names(doc: &DocumentMut) -> Vec<&str> {
    doc.get("profiles")
        .and_then(Item::as_table_like)
        .map(|profiles| profiles.iter().map(|(name, _)| name).collect())
        .unwrap_or_default()
}

/// Add `table` as `[profiles.<name>]` after the last profile. When it is the last table of
/// the file, it goes below the comments that end the file: they belong to the table above
/// (the template ends with the comments of `[keybindings]`).
fn insert_profile(doc: &mut DocumentMut, name: &str, mut table: Table) {
    let last = last_position(doc.as_table());
    let last_profile = doc
        .get("profiles")
        .and_then(Item::as_table)
        .and_then(last_position);
    // Toml_edit prints the tables in the order of their positions.
    let (position, comes_last) = match (last_profile, last) {
        (Some(profile), Some(last)) => (profile, profile >= last),
        (None, last) => (last.map_or(0, |last| last + 1), true),
        (Some(profile), None) => (profile, true),
    };
    table.set_position(Some(position));
    let trailing = doc.trailing().as_str().unwrap_or_default().to_owned();
    if comes_last && trailing.contains('#') {
        table.decor_mut().set_prefix(format!("{trailing}\n"));
        doc.set_trailing("");
    } else {
        table.decor_mut().set_prefix("\n");
    }
    let profiles = doc.entry("profiles").or_insert_with(|| {
        let mut profiles = Table::new();
        profiles.set_implicit(true);
        Item::Table(profiles)
    });
    if let Some(profiles) = profiles.as_table_like_mut() {
        profiles.insert(name, Item::Table(table));
    }
}

/// The tables in `table` (its subtables, and theirs), as toml_edit visits them.
fn subtables(table: &Table) -> Vec<&Table> {
    let mut out = Vec::new();
    for (_, item) in table.iter() {
        let children: Vec<&Table> = match item {
            Item::Table(child) => vec![child],
            Item::ArrayOfTables(array) => array.iter().collect(),
            _ => Vec::new(),
        };
        for child in children {
            out.push(child);
            out.extend(subtables(child));
        }
    }
    out
}

/// The position of the last table in `table` that the file shows (with a header).
pub(super) fn last_position(table: &Table) -> Option<isize> {
    subtables(table)
        .into_iter()
        .filter(|t| !t.is_implicit())
        .filter_map(Table::position)
        .max()
}

/// Copied tables go where the copy is, not where the original is.
fn clear_positions(table: &mut Table) {
    table.set_position(None);
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(child) => clear_positions(child),
            Item::ArrayOfTables(array) => array.iter_mut().for_each(clear_positions),
            _ => {}
        }
    }
}

/// The comment lines of `decor`, ending with one line break; `None` without a comment.
pub(super) fn comment_lines(decor: &toml_edit::Decor) -> Option<String> {
    let prefix = decor.prefix()?.as_str()?;
    prefix
        .contains('#')
        .then(|| format!("{}\n", prefix.trim_end()))
}

/// Put `comments` above the first table after `position`, or at the end of the file.
pub(super) fn keep_comments(doc: &mut DocumentMut, position: isize, comments: &str) {
    let next = next_position(doc.as_table(), position);
    if let Some(table) = next.and_then(|next| table_at(doc.as_table_mut(), next)) {
        let prefix = table
            .decor()
            .prefix()
            .and_then(|p| p.as_str())
            .unwrap_or_default();
        let prefix = format!("{comments}{prefix}");
        table.decor_mut().set_prefix(prefix);
        return;
    }
    let trailing = format!("{comments}{}", doc.trailing().as_str().unwrap_or_default());
    doc.set_trailing(trailing);
}

/// The position of the first table that the file shows after `position`.
fn next_position(table: &Table, position: isize) -> Option<isize> {
    subtables(table)
        .into_iter()
        .filter(|t| !t.is_implicit())
        .filter_map(Table::position)
        .filter(|p| *p > position)
        .min()
}

/// The table at `position`.
fn table_at(table: &mut Table, position: isize) -> Option<&mut Table> {
    for (_, item) in table.iter_mut() {
        let children: Vec<&mut Table> = match item {
            Item::Table(child) => vec![child],
            Item::ArrayOfTables(array) => array.iter_mut().collect(),
            _ => Vec::new(),
        };
        for child in children {
            if !child.is_implicit() && child.position() == Some(position) {
                return Some(child);
            }
            if let Some(found) = table_at(child, position) {
                return Some(found);
            }
        }
    }
    None
}

/// Where the file names profile `old`: name `new` there, or with `None` remove the entry
/// (`default_profile`, `hotkey.profile`, the triggers that run only in `old`).
fn update_references(doc: &mut DocumentMut, old: &str, new: Option<&str>) {
    let root = doc.as_table_mut();
    if root.get("default_profile").and_then(Item::as_str) == Some(old) {
        match new {
            Some(new) => set_name(root, "default_profile", new),
            None => remove_top_level(doc, "default_profile"),
        }
    }
    let root = doc.as_table_mut();
    if let Some(hotkey) = root.get_mut("hotkey").and_then(Item::as_table_like_mut)
        && hotkey.get("profile").and_then(Item::as_str) == Some(old)
    {
        match new {
            Some(new) => set_name(hotkey, "profile", new),
            None => {
                hotkey.remove("profile");
            }
        }
    }
    let names_old = |profile: Option<&str>| profile == Some(old);
    match root.get_mut("triggers") {
        Some(Item::ArrayOfTables(triggers)) => match new {
            Some(new) => triggers
                .iter_mut()
                .filter(|t| names_old(t.get("profile").and_then(Item::as_str)))
                .for_each(|t| set_name(t, "profile", new)),
            None => triggers.retain(|t| !names_old(t.get("profile").and_then(Item::as_str))),
        },
        Some(Item::Value(Value::Array(triggers))) => match new {
            Some(new) => triggers
                .iter_mut()
                .filter(|v| names_old(inline_profile(v)))
                .filter_map(Value::as_inline_table_mut)
                .for_each(|t| set_name(t, "profile", new)),
            None => triggers.retain(|v| !names_old(inline_profile(v))),
        },
        _ => {}
    }
}

/// The `profile` of a trigger written as an inline table.
fn inline_profile(trigger: &Value) -> Option<&str> {
    trigger.as_inline_table()?.get("profile")?.as_str()
}

/// Set string `key` of `table` to `name`, keeping the comments around the value.
fn set_name(table: &mut dyn TableLike, key: &str, name: &str) {
    if let Some(value) = table.get_mut(key).and_then(Item::as_value_mut) {
        let decor = value.decor().clone();
        *value = Value::from(name);
        *value.decor_mut() = decor;
    }
}

/// Remove top-level `key`. The comments above it (the first key holds the comments that
/// open the file) go above the next top-level key, or above the first table.
fn remove_top_level(doc: &mut DocumentMut, key: &str) {
    let root = doc.as_table_mut();
    let keys: Vec<String> = root
        .iter()
        .filter(|(_, item)| item.is_value())
        .map(|(name, _)| name.to_owned())
        .collect();
    let comments = root
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|p| p.as_str())
        .filter(|p| p.contains('#'))
        .map(str::to_owned);
    root.remove(key);
    let Some(comments) = comments else { return };
    let next = keys
        .iter()
        .skip_while(|name| name.as_str() != key)
        .nth(1)
        .and_then(|next| root.key_mut(next));
    if let Some(mut next) = next {
        let prefix = next
            .leaf_decor()
            .prefix()
            .and_then(|p| p.as_str())
            .unwrap_or_default();
        let prefix = format!("{comments}{prefix}");
        next.leaf_decor_mut().set_prefix(prefix);
        return;
    }
    keep_comments(doc, isize::MIN, &comments);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::config::file::tests::other_value;

    fn temp_file(name: &str, text: Option<&str>) -> (PathBuf, ConfigFile) {
        let dir =
            std::env::temp_dir().join(format!("pytty-profiles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        if let Some(text) = text {
            std::fs::write(&path, text).unwrap();
        }
        (dir, ConfigFile::new(path))
    }

    fn text_of(file: &ConfigFile) -> String {
        std::fs::read_to_string(file.path()).unwrap()
    }

    fn rule(host: Option<&str>, cwd: Option<&str>, command: Option<&str>) -> ProfileRule {
        ProfileRule {
            host: host.map(str::to_owned),
            user: None,
            cwd: cwd.map(str::to_owned),
            command: command.map(str::to_owned),
        }
    }

    #[test]
    fn create_adds_an_empty_table_at_the_end() {
        let (dir, file) = temp_file("create", Some("# mine\n[font]\nsize = 12.0 # small\n"));

        let config = file.create_profile("work").unwrap();
        file.create_profile("My Work").unwrap();

        assert!(config.profiles.contains_key("work"));
        assert_eq!(
            text_of(&file),
            "# mine\n[font]\nsize = 12.0 # small\n\n[profiles.work]\n\n[profiles.\"My Work\"]\n",
            "a name that is not a bare key is quoted"
        );
        assert!(file.load().unwrap().profiles.contains_key("My Work"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_puts_a_new_table_below_the_comments_that_end_the_file() {
        let (dir, file) = temp_file("create-template", None);

        file.create_profile("work").unwrap();

        let text = text_of(&file);
        assert!(
            text.starts_with("# pytty configuration"),
            "from the template"
        );
        let keybindings = text.find("[keybindings]").unwrap();
        let actions = text.find(" broadcast_source ").unwrap();
        // The template has a commented example `# [profiles.work]` above.
        let profile = text.rfind("[profiles.work]").unwrap();
        assert!(keybindings < actions && actions < profile, "{text}");
        assert!(text.ends_with("unbind\n\n[profiles.work]\n"), "{text}");
        assert!(file.load().unwrap().profiles.contains_key("work"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_goes_after_the_last_profile() {
        let (dir, file) = temp_file(
            "create-after",
            Some("[profiles.home]\ncwd = \"~\"\n\n[[triggers]]\nregex = 'x'\naction = \"mark\"\n"),
        );

        file.create_profile("work").unwrap();

        assert_eq!(
            text_of(&file),
            "[profiles.home]\ncwd = \"~\"\n\n[profiles.work]\n\n[[triggers]]\nregex = 'x'\naction = \"mark\"\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_are_checked() {
        let config = Config::from_toml("[profiles.work]\n[profiles.home]\n").unwrap();
        let check = |name, renaming| config.check_profile_name(name, renaming);

        assert_eq!(check("", None), Err("The name is empty".into()));
        assert_eq!(check("   ", None), Err("The name is empty".into()));
        assert_eq!(
            check(" office", None),
            Err("The name starts or ends with a space".into())
        );
        assert_eq!(
            check("a\nb", None),
            Err("The name contains a control character".into())
        );
        assert_eq!(
            check("work", None),
            Err("A profile with this name exists".into())
        );
        assert_eq!(
            check("WORK", None),
            Err("A profile with this name exists".into()),
            "names that differ only in case are too alike"
        );
        assert_eq!(
            check("home", Some("work")),
            Err("A profile with this name exists".into())
        );
        // TOML quotes the keys that need it.
        for name in ["My Work", "prod.eu", "ä \"quoted\" [x]", "Work", "work"] {
            assert_eq!(check(name, Some("work")), Ok(()), "{name}");
        }
        assert_eq!(check("office", None), Ok(()));
    }

    #[test]
    fn the_built_in_profile_has_a_name_that_no_table_has() {
        let config = Config::from_toml("[profiles.work]\n[profiles.home]\n").unwrap();
        assert_eq!(config.built_in_profile(), "Default");
        assert_eq!(config.profile_names(), ["Default", "home", "work"]);
        for name in ["Default", "default", "PyTTY Default", "pytty default"] {
            assert!(config.is_built_in_profile(name), "{name}");
            assert!(config.has_profile(name), "{name}");
            assert!(config.profile(Some(name)).is_none(), "{name}");
        }
        assert!(config.has_profile("work"));
        assert!(!config.is_built_in_profile("work"));
        assert!(!config.has_profile("Work") && !config.has_profile("gone"));

        // The import makes this table from the first profile of iTerm2.
        for table in ["Default", "default"] {
            let text = format!("[profiles.{table}]\nbadge = \"X\"\n[profiles.work]\n");
            let config = Config::from_toml(&text).unwrap();
            assert_eq!(config.built_in_profile(), "PyTTY Default");
            assert_eq!(config.profile_names(), ["PyTTY Default", table, "work"]);
            assert!(!config.is_built_in_profile("Default"));
            assert!(config.has_profile(table));
            assert!(config.profile(Some(table)).is_some());
            assert!(config.profile(Some("PyTTY Default")).is_none());
        }
    }

    /// The name is in the file already: pytty says that it does not use the table.
    #[test]
    fn a_table_with_the_long_name_is_not_the_built_in_profile() {
        let text = "[profiles.\"PyTTY Default\"]\nfont_size = 30\n\n\
                    [profiles.\"PyTTY Default\".keybindings]\n\"ctrl+left\" = \"unbind\"\n";
        let config = Config::from_toml(text).unwrap();
        assert_eq!(config.profile_names(), ["Default"]);
        assert!(config.profile(Some("PyTTY Default")).is_none());
        let font = config.profile_font_config(Some("PyTTY Default"), 12.0);
        assert_eq!(font.size, 12.0);
        assert!(config.profile_send_bindings().0.is_empty());
        let problems = config.diagnostics(crate::Platform::Linux);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].to_string().contains("rename"), "{problems:?}");
    }

    #[test]
    fn no_profile_gets_a_name_of_the_built_in_one() {
        let refused = Err("This name is the built-in profile".to_owned());
        let config = Config::from_toml("[profiles.work]\n").unwrap();
        for name in ["Default", "DEFAULT", "PyTTY Default", "pytty default"] {
            assert_eq!(config.check_profile_name(name, None), refused, "{name}");
            let renamed = config.check_profile_name(name, Some("work"));
            assert_eq!(renamed, refused, "{name}");
        }

        // A table of an older import can be edited, renamed and deleted.
        let text = "default_profile = \"Default\"\n\n[profiles.Default]\n";
        let (dir, file) = temp_file("built-in", Some(text));
        let config = file.load().unwrap();
        assert_eq!(
            config.check_profile_name("Default", Some("Default")),
            Ok(())
        );
        assert_eq!(
            config.check_profile_name("default", Some("Default")),
            Ok(())
        );
        let long = config.check_profile_name("PyTTY Default", Some("Default"));
        assert_eq!(long, refused);
        let config = file.set("profiles.Default.font_size", 15.0).unwrap();
        assert_eq!(config.profiles["Default"].font_size, Some(15.0));
        assert!(file.create_profile("PyTTY Default").is_err());
        let config = file.rename_profile("Default", "Mine").unwrap();
        assert_eq!(config.default_profile.as_deref(), Some("Mine"));
        assert_eq!(config.built_in_profile(), "Default");
        assert!(file.create_profile("Default").is_err());
        assert!(file.delete_profile("Mine").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_refuses_bad_names_and_missing_profiles() {
        let text = "[profiles.work]\n";
        let (dir, file) = temp_file("refuse", Some(text));
        let message = |result: Result<Config, ConfigError>| match result {
            Err(ConfigError::Invalid { message, .. }) => message,
            other => panic!("{other:?}"),
        };

        assert_eq!(
            message(file.create_profile("Work")),
            "A profile with this name exists"
        );
        assert_eq!(message(file.create_profile("")), "The name is empty");
        assert_eq!(
            message(file.duplicate_profile("work", "work")),
            "A profile with this name exists"
        );
        assert_eq!(
            message(file.duplicate_profile("nope", "x")),
            "no profile named `nope`"
        );
        assert_eq!(
            message(file.rename_profile("nope", "x")),
            "no profile named `nope`"
        );
        assert_eq!(
            message(file.delete_profile("nope")),
            "no profile named `nope`"
        );
        assert_eq!(
            message(file.set_profile_rules("nope", &[])),
            "no profile named `nope`"
        );
        assert_eq!(
            message(file.set("profiles.nope.cwd", "~")),
            "no profile named `nope`"
        );
        assert_eq!(
            message(file.set("profiles.work.nope", "~")),
            "no such option"
        );
        assert_eq!(
            message(file.set("profiles.work.dark_theme", "no-such-scheme")),
            "unknown colour scheme `no-such-scheme`"
        );
        assert_eq!(text_of(&file), text, "nothing written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn options_show_the_profile_value_and_the_general_value() {
        let config = Config::from_toml(
            "[terminal]\ncwd = \"~/src\"\n[font]\nsize = 14\n\n[profiles.\"My Work\"]\nfont_size = 16\nenv = { A = \"1\" }\n",
        )
        .unwrap();

        let options = config.profile_options("My Work");

        let option = |field: &str| {
            options
                .iter()
                .find(|o| o.key == format!("profiles.\"My Work\".{field}"))
                .unwrap_or_else(|| panic!("{field}"))
        };
        let size = option("font_size");
        assert_eq!(size.value, ConfigValue::Float(16.0));
        assert_eq!(size.default, ConfigValue::Float(14.0), "the general size");
        assert_eq!(
            (size.section, size.section_title),
            ("appearance", "Appearance")
        );
        assert!(!size.help.contains("Not set"), "{}", size.help);
        let cwd = option("cwd");
        assert_eq!(cwd.value, ConfigValue::Unset);
        assert_eq!(cwd.default, ConfigValue::from("~/src"));
        assert_eq!(cwd.kind, OptionKind::Text);
        assert!(
            cwd.help.ends_with("Not set: uses the general setting."),
            "{}",
            cwd.help
        );
        assert_eq!(
            option("env").value,
            ConfigValue::Table(vec![("A".into(), "1".into())])
        );
        assert_eq!(option("env").kind, OptionKind::Environment);
        assert_eq!(option("badge").default, ConfigValue::Unset);
        assert_eq!(option("command").default, ConfigValue::List(Vec::new()));
        assert_eq!(
            option("dark_theme").default,
            ConfigValue::from("pytty-dark")
        );
        assert_eq!(option("colors.background").kind, OptionKind::Color);
        let fields: Vec<&str> = options
            .iter()
            .map(|o| o.key.rsplit("\".").next().unwrap())
            .take(24)
            .collect();
        assert_eq!(
            fields,
            [
                "command",
                "cwd",
                "env",
                "dark_theme",
                "light_theme",
                "font_family",
                "font_size",
                "font_weight",
                "font_bold_weight",
                "ligatures",
                "font_features",
                "font_variations",
                "line_height",
                "cell_width",
                "badge",
                "background_image",
                "background_opacity",
                "background_fit",
                "cursor_style",
                "cursor_blink",
                "bold_is_bright",
                "timestamps",
                "option_as_alt",
                "close_on_exit"
            ]
        );
        // `Config::option` finds them by key.
        let found = config.option("profiles.\"My Work\".font_size").unwrap();
        assert_eq!(found.value, ConfigValue::Float(16.0));
        assert_eq!(config.option("profiles.\"My Work\".nope"), None);
        assert_eq!(config.option("profiles.nope.cwd"), None);
        assert!(config.profile_options("nope").is_empty());
    }

    #[test]
    fn a_field_has_the_kind_of_its_general_option() {
        let schema = Config::schema();
        for field in fields() {
            let Some(key) = field.general else { continue };
            let general = schema.iter().find(|o| o.key == key);
            let general = general.unwrap_or_else(|| panic!("{}: no option {key}", field.key));
            assert_eq!(field.kind, general.kind, "{}", field.key);
        }
    }

    #[test]
    fn every_profile_option_round_trips() {
        let (dir, file) = temp_file("round-trip", Some("# mine\n[profiles.\"My Work\"]\n"));
        for option in file.load().unwrap().profile_options("My Work") {
            // Edited in the file only, as the same options of `[colors]`.
            if option.kind == OptionKind::Table {
                continue;
            }
            let value = other_value(&option);

            let config = file
                .set(&option.key, value.clone())
                .unwrap_or_else(|e| panic!("{}: {e}", option.key));

            assert_eq!(
                config.option(&option.key).unwrap().value,
                value,
                "{}",
                option.key
            );
            let reloaded = file.load().unwrap();
            assert_eq!(
                reloaded.option(&option.key).unwrap().value,
                value,
                "{}",
                option.key
            );
            let config = file.set(&option.key, ConfigValue::Unset).unwrap();
            assert_eq!(
                config.option(&option.key).unwrap().value,
                ConfigValue::Unset,
                "{}",
                option.key
            );
        }
        let text = text_of(&file);
        assert!(
            text.starts_with("# mine\n[profiles.\"My Work\"]\n"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_writes_into_the_profile_table() {
        let (dir, file) = temp_file(
            "set",
            Some("[profiles.work] # mine\nbadge = \"W\"\n\n[font]\nsize = 12.0\n"),
        );

        file.set("profiles.work.cwd", "~/work").unwrap();
        file.set("profiles.work.colors.background", "#101820")
            .unwrap();
        file.set("profiles.work.badge", ConfigValue::Unset).unwrap();

        assert_eq!(
            text_of(&file),
            "[profiles.work] # mine\ncwd = \"~/work\"\n\n[profiles.work.colors]\nbackground = \"#101820\"\n\n[font]\nsize = 12.0\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    const REFERENCES: &str = "# mine\ndefault_profile = \"work\" # new windows\n\n[hotkey]\nprofile = \"work\"\n\n# The work profile.\n[profiles.work]\ncwd = \"~/work\"\n\n[profiles.work.colors]\nbackground = \"#101820\"\n\n[profiles.home]\n\n[[triggers]]\nregex = 'a'\naction = \"mark\"\nprofile = \"work\"\n\n[[triggers]]\nregex = 'b'\naction = \"mark\"\nprofile = \"home\"\n\n[[triggers]]\nregex = 'c'\naction = \"mark\"\n";

    #[test]
    fn rename_changes_every_reference() {
        let (dir, file) = temp_file("rename", Some(REFERENCES));

        let config = file.rename_profile("work", "My Work").unwrap();

        assert_eq!(
            text_of(&file),
            REFERENCES
                .replace("\"work\"", "\"My Work\"")
                .replace("[profiles.work]", "[profiles.\"My Work\"]")
                .replace("[profiles.work.colors]", "[profiles.\"My Work\".colors]")
        );
        assert_eq!(config.default_profile.as_deref(), Some("My Work"));
        assert_eq!(config.hotkey.profile.as_deref(), Some("My Work"));
        assert_eq!(config.triggers[0].profile.as_deref(), Some("My Work"));
        assert_eq!(config.triggers[1].profile.as_deref(), Some("home"));
        assert!(config.diagnostics(crate::Platform::Linux).is_empty());
        // A rename that changes only the case.
        file.rename_profile("My Work", "my work").unwrap();
        assert!(file.load().unwrap().profiles.contains_key("my work"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_removes_the_references() {
        let (dir, file) = temp_file("delete", Some(REFERENCES));
        let uses = file.load().unwrap().profile_uses("work");
        assert_eq!(
            uses,
            ProfileUses {
                default: true,
                hotkey: true,
                triggers: 1,
                rules: 0
            }
        );

        let config = file.delete_profile("work").unwrap();

        assert_eq!(
            text_of(&file),
            "# mine\n\n[hotkey]\n\n# The work profile.\n\n[profiles.home]\n\n[[triggers]]\nregex = 'b'\naction = \"mark\"\nprofile = \"home\"\n\n[[triggers]]\nregex = 'c'\naction = \"mark\"\n",
            "the comments above a removed table stay"
        );
        assert_eq!(config.default_profile, None);
        assert_eq!(config.hotkey.profile, None);
        assert_eq!(config.triggers.len(), 2);
        assert!(config.diagnostics(crate::Platform::Linux).is_empty());
        file.delete_profile("home").unwrap();
        assert!(!text_of(&file).contains("profiles"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_then_delete_gives_the_file_back() {
        let (dir, file) = temp_file("create-delete", None);
        file.create_if_missing().unwrap();
        let template = text_of(&file);

        file.create_profile("work").unwrap();
        file.delete_profile("work").unwrap();

        assert_eq!(text_of(&file), template);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_copies_the_settings() {
        let (dir, file) = temp_file("duplicate", Some(REFERENCES));

        let config = file.duplicate_profile("work", "work copy").unwrap();

        assert_eq!(config.profiles["work copy"], config.profiles["work"]);
        assert_eq!(config.default_profile.as_deref(), Some("work"), "unchanged");
        let text = text_of(&file);
        let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}: {text}"));
        assert!(at("[profiles.home]") < at("[profiles.\"work copy\"]"));
        assert!(at("[profiles.\"work copy\"]") < at("[profiles.\"work copy\".colors]"));
        assert!(at("[profiles.\"work copy\".colors]") < at("[[triggers]]"));
        assert_eq!(text.matches("# The work profile.").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rules_are_written_as_a_list() {
        let (dir, file) = temp_file(
            "rules",
            Some(
                "[profiles.work]\n\n[[profiles.work.when]]\nhost = \"old\"\n\n[font]\nsize = 12.0\n",
            ),
        );
        let rules = [
            rule(Some("*.prod.example.com"), None, None),
            rule(None, Some("~/work/**"), Some("*vim")),
        ];

        let config = file.set_profile_rules("work", &rules).unwrap();

        assert_eq!(config.profiles["work"].when, rules);
        assert_eq!(
            text_of(&file),
            "[profiles.work]\nwhen = [{ host = \"*.prod.example.com\" }, { cwd = \"~/work/**\", command = \"*vim\" }]\n\n[font]\nsize = 12.0\n"
        );
        assert_eq!(config.profile_uses("work").rules, 2);
        file.set_profile_rules("work", &[]).unwrap();
        assert_eq!(text_of(&file), "[profiles.work]\n\n[font]\nsize = 12.0\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rules_must_match_something_and_be_valid_patterns() {
        let (dir, file) = temp_file("bad-rules", Some("[profiles.work]\n"));
        let invalid = |rules: &[ProfileRule]| match file.set_profile_rules("work", rules) {
            Err(ConfigError::Invalid { key, message }) => (key, message),
            other => panic!("{other:?}"),
        };

        let (key, message) = invalid(&[rule(Some("a"), None, None), ProfileRule::default()]);
        assert_eq!(key, "profiles.work.when.1");
        assert_eq!(
            message,
            "rule matches nothing: set host, user, cwd or command"
        );
        let (key, message) = invalid(&[rule(None, None, Some("["))]);
        assert_eq!(key, "profiles.work.when.0.command");
        assert!(message.starts_with("invalid pattern"), "{message}");
        let (key, _) = invalid(&[rule(None, Some("{a"), None)]);
        assert_eq!(key, "profiles.work.when.0.cwd");
        assert_eq!(text_of(&file), "[profiles.work]\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A frontend finds the problem of a field by the key of its option, also for a name
    /// that TOML quotes.
    #[test]
    fn problems_of_a_profile_have_the_keys_of_its_options() {
        let config = Config::from_toml(
            "[profiles.\"My Work\"]\ncommand = [\"/no/such\"]\nenv = { GITHUB_TOKEN = \"x\" }\nwhen = [{ host = \"[\" }]\n",
        )
        .unwrap();
        let option_key = |field: &str| config.option(&option_key("My Work", field)).unwrap().key;
        let command = config.command_diagnostic(&config.command_keys(Some("My Work")), "ended");
        assert_eq!(command.key, Some(option_key("command")));
        assert_eq!(command.key.as_deref(), Some("profiles.\"My Work\".command"));
        let problems = config.diagnostics(crate::Platform::Linux);
        let keys: Vec<&str> = problems.iter().filter_map(|d| d.key.as_deref()).collect();
        assert!(
            keys.contains(&"profiles.\"My Work\".env.GITHUB_TOKEN"),
            "{keys:?}"
        );
        assert!(
            keys.contains(&"profiles.\"My Work\".when.0.host"),
            "{keys:?}"
        );
        // A bare name stays bare.
        let config = Config::from_toml("[profiles.work]\ncommand = [\"/no/such\"]\n").unwrap();
        let command = config.command_diagnostic(&config.command_keys(Some("work")), "ended");
        assert_eq!(command.key.as_deref(), Some("profiles.work.command"));
    }

    #[test]
    fn uses_summary_and_delete_text() {
        let none = ProfileUses::default();
        assert_eq!(none.summary(), "");
        assert_eq!(
            none.delete_text(),
            "The profile and its settings are removed from the configuration file. This cannot be undone."
        );
        let all = ProfileUses {
            default: true,
            hotkey: true,
            triggers: 2,
            rules: 1,
        };
        assert_eq!(
            all.summary(),
            "Default profile, hotkey window, switches automatically, 2 triggers"
        );
        assert_eq!(
            all.delete_text(),
            "The profile and its settings are removed from the configuration file. This cannot be undone. It is the default profile: new windows and tabs then use the general settings. The hotkey window then uses the default profile. The 2 triggers that run only in this profile are removed too."
        );
        let one = ProfileUses {
            triggers: 1,
            ..ProfileUses::default()
        };
        assert_eq!(one.summary(), "1 trigger");
        assert!(
            one.delete_text()
                .ends_with(" The trigger that runs only in this profile is removed too."),
            "{}",
            one.delete_text()
        );
        assert!(!PROFILES_DESCRIPTION.is_empty());
    }

    #[test]
    fn profile_keybindings_and_resets_preserve_toml_formatting() {
        let initial = r#"
[keys]
prefix = "ctrl+b"

[keybindings]
"f5" = "copy"

[profiles.work]
badge = "WORK"
when = [{ host = "work.example" }]

[profiles.work.keybindings]
"ctrl+left" = "unbind"
"#;
        let (dir, file) = temp_file("send-resets", Some(initial));
        // Create a custom theme in themes/ to verify reset_to_defaults keeps it.
        std::fs::create_dir_all(file.themes_dir()).unwrap();
        let theme_file = file.themes_dir().join("custom.toml");
        std::fs::write(&theme_file, "foreground = \"#ffffff\"\n").unwrap();

        // Single-quoted literal string when value contains backslash.
        let config = file
            .set_profile_keybinding(
                "work",
                "alt+g".parse().unwrap(),
                Some(r"send_text:git status\r"),
            )
            .unwrap();
        let raw = text_of(&file);
        assert!(
            raw.contains(r"'send_text:git status\r'"),
            "expected single-quoted TOML literal string: {raw}"
        );
        assert_eq!(config.profile_send_bindings_info("work").len(), 2);

        // Duplicate and rename preserve [profiles.<name>.keybindings].
        let config = file.duplicate_profile("work", "copy").unwrap();
        assert_eq!(config.profile_send_bindings_info("copy").len(), 2);
        let config = file.rename_profile("copy", "renamed").unwrap();
        assert_eq!(config.profile_send_bindings_info("renamed").len(), 2);

        // reset_keybindings(false) clears [keybindings] and [keys] prefix, keeping profiles.
        let config = file.reset_keybindings(false).unwrap();
        assert!(config.keybindings.is_empty());
        assert_eq!(config.keys.prefix, crate::config::DEFAULT_PREFIX);
        assert!(config.has_profile_keybindings());
        assert_eq!(config.profiles_with_keybindings_count(), 2);

        // reset_keybindings(true) also clears all profile keybindings.
        let config = file.reset_keybindings(true).unwrap();
        assert!(!config.has_profile_keybindings());
        assert!(config.profiles.contains_key("work"));
        assert_eq!(config.profiles["work"].badge.as_deref(), Some("WORK"));

        // reset_profile clears fields, when rules, and keybindings while keeping the profile.
        file.set_profile_keybinding("work", "ctrl+left".parse().unwrap(), Some("unbind"))
            .unwrap();
        let config = file.reset_profile("work").unwrap();
        let work = &config.profiles["work"];
        assert_eq!(work.badge, None);
        assert!(work.when.is_empty());
        assert!(work.keybindings.is_empty());

        // reset_to_defaults replaces config.toml with TEMPLATE and keeps themes/.
        let config = file.reset_to_defaults().unwrap();
        assert_eq!(text_of(&file), crate::config::TEMPLATE);
        assert!(config.profiles.is_empty());
        assert!(theme_file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
