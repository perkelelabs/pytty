//! The config schema as data: every option with its dotted key, kind, default, current
//! value, title, help and section. Native settings UIs and `docs/config.md` are generated
//! from it, so frontends hardcode nothing.
//!
//! Sections are declared with [`section!`], which emits the serde struct, its `Default` and
//! its schema from one declaration, so the struct and the schema cannot drift apart.

use std::collections::BTreeMap;
use std::fmt;

/// What kind of value an option holds, and what a settings UI should show for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OptionKind {
    /// A switch.
    Bool,
    /// A whole number in `min..=max`.
    Integer { min: i64, max: i64 },
    /// A number in `min..=max`.
    Float { min: f64, max: f64 },
    /// Free text.
    Text,
    /// One of a fixed set of strings.
    Choice(&'static [Choice]),
    /// A colour: `#rrggbb`, `#rgb`, `rgb:rr/gg/bb` or an X11 name.
    Color,
    /// A font family name (a font picker).
    FontFamily,
    /// A keyboard shortcut such as `ctrl+shift+t` (a shortcut recorder).
    Shortcut,
    /// A colour scheme name: built-in or a file in the themes directory
    /// (see [`crate::config::color_schemes`]).
    ColorScheme,
    /// The name of a `[profiles.<name>]` table, or unset. A settings UI offers "None" and
    /// the profiles of the loaded config (see [`crate::Config::profile_choices`]).
    Profile,
    /// A list of strings.
    TextList,
    /// A list of colours (the 16 ANSI colours).
    ColorList,
    /// A table of named values; edited in the file only.
    Table,
    /// Environment variables: a table of names and values, such as `{ EDITOR = "vim" }`.
    /// Its value is a [`ConfigValue::Table`].
    Environment,
    /// A share of the screen or a number of `unit` ("rows", "columns"): a percentage text
    /// such as `"40%"` (a [`ConfigValue::Text`], [`PERCENTS`]) or a whole number such as
    /// `30` (a [`ConfigValue::Integer`], [`COUNTS`]). See [`PercentOrCount`].
    PercentOrCount { unit: &'static str },
}

/// The percentages that an [`OptionKind::PercentOrCount`] value can have.
pub const PERCENTS: std::ops::RangeInclusive<i64> = 10..=100;
/// The numbers that an [`OptionKind::PercentOrCount`] value can have.
pub const COUNTS: std::ops::RangeInclusive<i64> = 1..=1000;

/// A value of [`OptionKind::PercentOrCount`]: `"40%"` in the file is `Percent(40)`, `30` is
/// `Count(30)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PercentOrCount {
    /// A share in percent, in [`PERCENTS`].
    Percent(u8),
    /// A number of rows or columns, in [`COUNTS`].
    Count(u16),
}

impl PercentOrCount {
    /// Reads a percentage text: `"40%"`.
    pub fn from_text(text: &str) -> Result<Self, String> {
        let Some(number) = text.trim().strip_suffix('%') else {
            return Err(match text.trim().parse::<i64>() {
                Ok(n) => format!(
                    "\"{text}\" has no %: write \"{n}%\" for a share of the screen, or {n} without quotes for a number of rows or columns"
                ),
                Err(_) => format!(
                    "\"{text}\" is not a percentage or a number: write a percentage such as \"40%\", or a number of rows or columns such as 30"
                ),
            });
        };
        let percent: i64 = number.trim().parse().map_err(|_| {
            format!("\"{text}\" is not a percentage: write a whole number and %, such as \"40%\"")
        })?;
        if !PERCENTS.contains(&percent) {
            return Err(format!(
                "\"{text}\": a share of the screen is {}% to {}%",
                PERCENTS.start(),
                PERCENTS.end()
            ));
        }
        Ok(Self::Percent(percent as u8))
    }

    /// Reads a number of rows or columns.
    pub fn from_count(count: i64) -> Result<Self, String> {
        if !COUNTS.contains(&count) {
            return Err(format!(
                "{count}: a number of rows or columns is {} to {}; a share of the screen is a percentage such as \"40%\"",
                COUNTS.start(),
                COUNTS.end()
            ));
        }
        Ok(Self::Count(count as u16))
    }

    /// As the file and the settings windows write it.
    pub fn to_value(self) -> ConfigValue {
        match self {
            Self::Percent(percent) => ConfigValue::Text(format!("{percent}%")),
            Self::Count(count) => ConfigValue::Integer(i64::from(count)),
        }
    }

    /// The value of an option of this kind: a percentage text or a whole number.
    pub fn from_value(value: &ConfigValue) -> Result<Self, String> {
        match value {
            ConfigValue::Text(text) => Self::from_text(text),
            ConfigValue::Integer(count) => Self::from_count(*count),
            // Integral and in i64 range, so the cast is exact.
            ConfigValue::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => {
                Self::from_count(*f as i64)
            }
            ConfigValue::Float(f) => Err(format!("{f} is not a whole number of rows or columns")),
            other => Err(format!(
                "expected a percentage such as \"40%\" or a number of rows or columns such as 30, got `{other}`"
            )),
        }
    }
}

impl Setting for PercentOrCount {
    /// Each option of this type names its unit in `section!`.
    const KIND: OptionKind = OptionKind::PercentOrCount { unit: "" };
    fn to_value(&self) -> ConfigValue {
        PercentOrCount::to_value(*self)
    }
}

impl serde::Serialize for PercentOrCount {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Percent(percent) => serializer.serialize_str(&format!("{percent}%")),
            Self::Count(count) => serializer.serialize_u16(*count),
        }
    }
}

impl<'de> serde::Deserialize<'de> for PercentOrCount {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = PercentOrCount;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a percentage such as \"40%\" or a number of rows or columns such as 30",
                )
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                PercentOrCount::from_text(text).map_err(E::custom)
            }

            fn visit_i64<E: serde::de::Error>(self, count: i64) -> Result<Self::Value, E> {
                PercentOrCount::from_count(count).map_err(E::custom)
            }

            fn visit_u64<E: serde::de::Error>(self, count: u64) -> Result<Self::Value, E> {
                PercentOrCount::from_count(i64::try_from(count).unwrap_or(i64::MAX))
                    .map_err(E::custom)
            }

            fn visit_f64<E: serde::de::Error>(self, f: f64) -> Result<Self::Value, E> {
                PercentOrCount::from_value(&ConfigValue::Float(f)).map_err(E::custom)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// One allowed value of an [`OptionKind::Choice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// As written in the file.
    pub value: &'static str,
    /// As shown in a settings UI.
    pub label: &'static str,
}

/// An option's value. `Unset` means absent from the file (optional options are unset by
/// default); passing it to `set_config` removes the key, restoring the default.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ConfigValue {
    #[default]
    Unset,
    Bool(bool),
    Integer(i64),
    Float(f64),
    Text(String),
    List(Vec<String>),
    Table(Vec<(String, ConfigValue)>),
}

impl ConfigValue {
    /// Parse a TOML value literal: `true`, `14`, `1.2`, `"text"`, `["a", "b"]`. An empty
    /// string is `Unset`. Handy for string-only bridges such as the C ABI.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Ok(Self::Unset);
        }
        let value: toml_edit::Value = text.parse().map_err(|err| format!("{err}"))?;
        Self::from_toml(&value).ok_or_else(|| format!("unsupported value `{text}`"))
    }

    pub(crate) fn from_toml(value: &toml_edit::Value) -> Option<Self> {
        use toml_edit::Value as V;
        Some(match value {
            V::Boolean(b) => Self::Bool(*b.value()),
            V::Integer(i) => Self::Integer(*i.value()),
            V::Float(f) => Self::Float(*f.value()),
            V::String(s) => Self::Text(s.value().clone()),
            V::Array(items) => Self::List(
                items
                    .iter()
                    .map(|v| v.as_str().map(str::to_owned))
                    .collect::<Option<_>>()?,
            ),
            V::InlineTable(table) => Self::Table(
                table
                    .iter()
                    .map(|(k, v)| Some((k.to_owned(), Self::from_toml(v)?)))
                    .collect::<Option<_>>()?,
            ),
            V::Datetime(_) => return None,
        })
    }

    /// The value as a TOML value for the file (a table as an inline table); `None` for
    /// `Unset` and an empty table.
    pub(crate) fn to_toml(&self) -> Option<toml_edit::Value> {
        Some(match self {
            Self::Unset => return None,
            Self::Table(pairs) if pairs.is_empty() => return None,
            Self::Table(pairs) => toml_edit::Value::InlineTable(
                pairs
                    .iter()
                    .filter_map(|(key, value)| Some((key.as_str(), value.to_toml()?)))
                    .collect(),
            ),
            Self::Bool(b) => (*b).into(),
            Self::Integer(i) => (*i).into(),
            Self::Float(f) => (*f).into(),
            Self::Text(s) => s.as_str().into(),
            Self::List(items) => {
                toml_edit::Value::Array(items.iter().map(String::as_str).collect())
            }
        })
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }

    /// A table of strings, such as environment variables ([`OptionKind::Environment`]).
    pub fn variables(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        Self::Table(
            pairs
                .into_iter()
                .map(|(name, value)| (name, Self::Text(value)))
                .collect(),
        )
    }

    /// The pairs of a table whose values are all strings; `None` for another value.
    pub fn as_variables(&self) -> Option<Vec<(String, String)>> {
        let Self::Table(pairs) = self else {
            return None;
        };
        pairs
            .iter()
            .map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
            .collect()
    }
}

impl fmt::Display for ConfigValue {
    /// As TOML (`Unset` is empty).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(value) = self.to_toml() {
            write!(f, "{}", value.to_string().trim())?;
        }
        Ok(())
    }
}

impl From<bool> for ConfigValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<i64> for ConfigValue {
    fn from(v: i64) -> Self {
        Self::Integer(v)
    }
}
impl From<f64> for ConfigValue {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}
impl From<&str> for ConfigValue {
    fn from(v: &str) -> Self {
        Self::Text(v.to_owned())
    }
}
impl From<String> for ConfigValue {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}
impl From<Vec<String>> for ConfigValue {
    fn from(v: Vec<String>) -> Self {
        Self::List(v)
    }
}

/// One option as a settings UI shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfigOption {
    /// Dotted key, e.g. `font.size`; top-level options have no dot.
    pub key: String,
    /// The `[section]` it lives in (`""` for top-level options); also its category.
    pub section: &'static str,
    /// The section's title, e.g. `Font`.
    pub section_title: &'static str,
    pub title: &'static str,
    /// One line of help.
    pub help: String,
    pub kind: OptionKind,
    pub default: ConfigValue,
    pub value: ConfigValue,
}

/// Whether `section` holds colour overrides: `colors`, `dark_colors`, `light_colors`, and
/// the `colors` of a profile. A user changes colours through colour schemes, so a settings
/// window shows no page of these options; it lists only the ones the config sets (the
/// options with `value != default`), each with a way to remove it (`ConfigFile::unset`).
pub fn is_color_override_section(section: &str) -> bool {
    matches!(section, "colors" | "dark_colors" | "light_colors")
}

/// A `[section]` of the file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SectionInfo {
    pub key: &'static str,
    pub title: &'static str,
}

impl ConfigOption {
    pub(crate) fn new(
        section: SectionInfo,
        field: &str,
        title: &'static str,
        docs: &[&str],
        kind: OptionKind,
        default: ConfigValue,
        value: ConfigValue,
    ) -> Self {
        let key = if section.key.is_empty() {
            field.to_owned()
        } else {
            format!("{}.{field}", section.key)
        };
        let help = docs
            .iter()
            .map(|line| line.trim())
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            key,
            section: section.key,
            section_title: section.title,
            title,
            help,
            kind,
            default,
            value,
        }
    }
}

/// What a settings UI calls the items of a list option ([`OptionKind::TextList`]): the
/// title of each item row and the label of the button that adds one. A command
/// (`terminal.command`, `profiles.<name>.command`) has the program first, then the
/// arguments: "Path to command", "Argument 1", "Argument 2".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListLabels {
    /// The noun of an item, numbered in its title from 1.
    item: &'static str,
    /// A first item of its own: its title and the label of the button that adds it.
    first: Option<(&'static str, &'static str)>,
}

impl ListLabels {
    pub const COMMAND: Self = Self {
        item: "Argument",
        first: Some(("Path to command", "Add Path to Command")),
    };

    /// The labels of the list option `key`.
    pub fn of(key: &str) -> Self {
        let is_profile_command = key.starts_with("profiles.") && key.ends_with(".command");
        let item = match key {
            "terminal.command" => return Self::COMMAND,
            _ if is_profile_command => return Self::COMMAND,
            _ if key.starts_with("profiles.") && key.ends_with(".font_features") => "Feature",
            _ if key.starts_with("profiles.") && key.ends_with(".font_variations") => "Variation",
            "font.fallback" => "Family",
            "font.features" | "shell_integration.features" => "Feature",
            "font.files" => "File",
            "font.variations" => "Variation",
            "sidebar.agent_programs" => "Program",
            _ => "Item",
        };
        Self { item, first: None }
    }

    /// The title of the item at `index` (from 0): "Path to command", "Argument 1".
    pub fn title(&self, index: usize) -> String {
        match (self.first, index) {
            (Some((title, _)), 0) => title.to_owned(),
            (Some(_), n) => format!("{} {n}", self.item),
            (None, n) => format!("{} {}", self.item, n + 1),
        }
    }

    /// The label of the button that adds an item to `count` items: "Add Argument".
    pub fn add(&self, count: usize) -> String {
        match self.first {
            Some((_, add)) if count == 0 => add.to_owned(),
            _ => format!("Add {}", self.item),
        }
    }
}

/// A type that can be an option's value.
pub trait Setting {
    const KIND: OptionKind;
    fn to_value(&self) -> ConfigValue;
}

impl Setting for bool {
    const KIND: OptionKind = OptionKind::Bool;
    fn to_value(&self) -> ConfigValue {
        ConfigValue::Bool(*self)
    }
}

macro_rules! integer_setting {
    ($($ty:ty),*) => {$(
        impl Setting for $ty {
            const KIND: OptionKind = OptionKind::Integer { min: <$ty>::MIN as i64, max: <$ty>::MAX as i64 };
            fn to_value(&self) -> ConfigValue {
                ConfigValue::Integer(i64::from(*self))
            }
        }
    )*};
}
integer_setting!(u8, u16, u32);

impl Setting for f32 {
    const KIND: OptionKind = OptionKind::Float {
        min: f32::MIN as f64,
        max: f32::MAX as f64,
    };
    fn to_value(&self) -> ConfigValue {
        // Through the shortest decimal form, so 1.1f32 reads 1.1, not 1.100000023841858.
        ConfigValue::Float(self.to_string().parse().unwrap_or(f64::from(*self)))
    }
}

impl Setting for String {
    const KIND: OptionKind = OptionKind::Text;
    fn to_value(&self) -> ConfigValue {
        ConfigValue::Text(self.clone())
    }
}

impl Setting for Vec<String> {
    const KIND: OptionKind = OptionKind::TextList;
    fn to_value(&self) -> ConfigValue {
        ConfigValue::List(self.clone())
    }
}

impl<K: ToString, V: Setting> Setting for BTreeMap<K, V> {
    const KIND: OptionKind = OptionKind::Table;
    fn to_value(&self) -> ConfigValue {
        ConfigValue::Table(
            self.iter()
                .map(|(k, v)| (k.to_string(), v.to_value()))
                .collect(),
        )
    }
}

impl<T: Setting> Setting for Option<T> {
    const KIND: OptionKind = T::KIND;
    fn to_value(&self) -> ConfigValue {
        self.as_ref().map_or(ConfigValue::Unset, Setting::to_value)
    }
}

pub(crate) const fn int(min: i64, max: i64) -> OptionKind {
    OptionKind::Integer { min, max }
}

pub(crate) const fn float(min: f64, max: f64) -> OptionKind {
    OptionKind::Float { min, max }
}

/// A config section: the serde struct, its `Default` and its schema in one declaration.
///
/// ```ignore
/// section! {
///     /// Doc for the struct.
///     pub struct FontConfig {
///         /// Help line (also the field's rustdoc).
///         size: f32 = 13.0, "Size", float(4.0, 72.0);
///     }
/// }
/// ```
///
/// The kind after the title is optional; it defaults to the field type's [`Setting::KIND`].
macro_rules! section {
    (
        $(#[doc = $sdoc:literal])*
        pub struct $name:ident {
            $(
                $(#[doc = $doc:literal])+
                $field:ident : $ty:ty = $default:expr, $title:literal $(, $kind:expr)?;
            )*
        }
    ) => {
        $(#[doc = $sdoc])*
        #[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name {
            $( $(#[doc = $doc])+ pub $field: $ty, )*
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $( $field: $default, )* }
            }
        }

        impl $name {
            #[allow(dead_code)]
            pub(crate) fn collect_options(
                &self,
                defaults: &Self,
                section: $crate::config::schema::SectionInfo,
                out: &mut Vec<$crate::config::schema::ConfigOption>,
            ) {
                use $crate::config::schema::{ConfigOption, Setting};
                $(
                    out.push(ConfigOption::new(
                        section,
                        stringify!($field),
                        $title,
                        &[$($doc),+],
                        section!(@kind $ty $(, $kind)?),
                        Setting::to_value(&defaults.$field),
                        Setting::to_value(&self.$field),
                    ));
                )*
            }
        }
    };
    (@kind $ty:ty) => { <$ty as $crate::config::schema::Setting>::KIND };
    (@kind $ty:ty, $kind:expr) => { $kind };
}
pub(crate) use section;

/// An enum option: serde names, settings UI labels and the schema's choices together.
/// The first variant is the `Default`.
macro_rules! choice {
    (
        $(#[doc = $doc:literal])*
        pub enum $name:ident {
            $first:ident => $first_value:literal, $first_label:literal;
            $( $variant:ident => $value:literal, $label:literal; )*
        }
    ) => {
        $(#[doc = $doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
        pub enum $name {
            #[default]
            #[serde(rename = $first_value)]
            $first,
            $( #[serde(rename = $value)] $variant, )*
        }

        impl $name {
            /// As written in the file.
            pub fn as_str(self) -> &'static str {
                match self {
                    Self::$first => $first_value,
                    $( Self::$variant => $value, )*
                }
            }
        }

        impl $crate::config::schema::Setting for $name {
            const KIND: $crate::config::schema::OptionKind = $crate::config::schema::OptionKind::Choice(&[
                $crate::config::schema::Choice { value: $first_value, label: $first_label },
                $( $crate::config::schema::Choice { value: $value, label: $label }, )*
            ]);
            fn to_value(&self) -> $crate::config::schema::ConfigValue {
                $crate::config::schema::ConfigValue::Text(self.as_str().to_owned())
            }
        }
    };
}
pub(crate) use choice;

/// Check `value` against `kind`, normalising numbers (an integral float for an integer
/// option, an integer for a float option). `Unset` is always allowed.
pub(crate) fn validate(kind: OptionKind, value: ConfigValue) -> Result<ConfigValue, String> {
    use ConfigValue as V;
    let expected = |what: &str| Err(format!("expected {what}, got `{value}`"));
    match (kind, &value) {
        (_, V::Unset) => Ok(value),
        (OptionKind::Bool, V::Bool(_)) => Ok(value),
        (OptionKind::Integer { min, max }, V::Integer(_) | V::Float(_)) => {
            let n = match value {
                V::Integer(n) => n,
                // Integral and in i64 range, so the cast is exact.
                V::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => f as i64,
                _ => return expected("a whole number"),
            };
            if (min..=max).contains(&n) {
                Ok(V::Integer(n))
            } else {
                Err(format!("{n} is outside {min}..={max}"))
            }
        }
        (OptionKind::Float { min, max }, V::Integer(_) | V::Float(_)) => {
            let f = match value {
                // Settings values are small; precision loss is impossible in practice.
                V::Integer(n) => n as f64,
                V::Float(f) => f,
                _ => unreachable!(),
            };
            if f.is_finite() && (min..=max).contains(&f) {
                Ok(V::Float(f))
            } else {
                Err(format!("{f} is outside {min}..={max}"))
            }
        }
        (
            OptionKind::Text
            | OptionKind::FontFamily
            | OptionKind::ColorScheme
            | OptionKind::Profile,
            V::Text(_),
        ) => Ok(value),
        (OptionKind::Choice(choices), V::Text(s)) => {
            if choices.iter().any(|c| c.value == s) {
                Ok(value)
            } else {
                let names: Vec<_> = choices.iter().map(|c| c.value).collect();
                Err(format!("`{s}` is not one of: {}", names.join(", ")))
            }
        }
        (OptionKind::Color, V::Text(s)) => check_color(s).map(|()| value),
        (OptionKind::Shortcut, V::Text(s)) => {
            if s.is_empty() || s.parse::<crate::action::KeyChord>().is_ok() {
                Ok(value)
            } else {
                Err(format!("invalid shortcut `{s}`"))
            }
        }
        (OptionKind::TextList, V::List(_)) => Ok(value),
        (OptionKind::ColorList, V::List(items)) => {
            if items.len() > 16 {
                return Err("at most 16 colours".into());
            }
            items
                .iter()
                .try_for_each(|c| check_color(c))
                .map(|()| value)
        }
        (OptionKind::Environment, V::Table(_)) => match value.as_variables() {
            Some(pairs) => check_environment(&pairs).map(|()| value),
            None => expected("a table of variables with text values"),
        },
        (OptionKind::PercentOrCount { .. }, value) => {
            PercentOrCount::from_value(value).map(PercentOrCount::to_value)
        }
        (OptionKind::Table, _) => Err("tables are edited in the config file".into()),
        (OptionKind::Environment, _) => expected("a table of variables"),
        (OptionKind::Bool, _) => expected("true or false"),
        (OptionKind::Integer { .. } | OptionKind::Float { .. }, _) => expected("a number"),
        (OptionKind::TextList | OptionKind::ColorList, _) => expected("a list of strings"),
        _ => expected("a string"),
    }
}

/// Variable names are not empty, have no `=` and no control character, and are unique.
fn check_environment(pairs: &[(String, String)]) -> Result<(), String> {
    for (index, (name, _)) in pairs.iter().enumerate() {
        if name.is_empty() {
            return Err("a variable has no name".into());
        }
        if name.contains('=') || name.chars().any(char::is_control) {
            return Err(format!(
                "`{name}`: a variable name cannot contain `=` or a control character"
            ));
        }
        if pairs[..index].iter().any(|(other, _)| other == name) {
            return Err(format!("`{name}` is set two times"));
        }
    }
    Ok(())
}

/// The value a settings UI writes for the items of a list option: each item trimmed, empty
/// items left out. No items removes the key from the file (`Unset`), unless the `default` of
/// the option has items: then `[]`, because without the key the default items apply again.
/// Every settings UI calls this, so they cannot differ.
pub fn list_value(items: &[String], default: &ConfigValue) -> ConfigValue {
    let items: Vec<String> = items
        .iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect();
    let default_has_items = matches!(default, ConfigValue::List(d) if !d.is_empty());
    if items.is_empty() && !default_has_items {
        ConfigValue::Unset
    } else {
        ConfigValue::List(items)
    }
}

fn check_color(s: &str) -> Result<(), String> {
    match pytty_vt::parse_color(s) {
        Some(_) => Ok(()),
        None => Err(format!("invalid colour `{s}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_list_keeps_its_items_in_order_trimmed_without_empty_ones() {
        let none = ConfigValue::List(Vec::new());
        assert_eq!(
            list_value(&items(&["  /bin/zsh ", "", "   ", "-l"]), &none),
            ConfigValue::List(items(&["/bin/zsh", "-l"]))
        );
        // A comma or a space does not divide an item.
        assert_eq!(
            list_value(&items(&["a, b", "My Font"]), &none),
            ConfigValue::List(items(&["a, b", "My Font"]))
        );
    }

    #[test]
    fn an_empty_list_is_unset_when_the_default_has_no_items() {
        for default in [ConfigValue::List(Vec::new()), ConfigValue::Unset] {
            assert_eq!(list_value(&[], &default), ConfigValue::Unset);
            assert_eq!(list_value(&items(&["", " "]), &default), ConfigValue::Unset);
        }
    }

    #[test]
    fn an_empty_list_is_written_when_the_default_has_items() {
        let default = ConfigValue::List(items(&["marks", "cwd"]));
        assert_eq!(list_value(&[], &default), ConfigValue::List(Vec::new()));
        assert_eq!(
            list_value(&items(&[" "]), &default),
            ConfigValue::List(Vec::new())
        );
    }

    #[test]
    fn only_the_three_colour_sections_override() {
        for section in ["colors", "dark_colors", "light_colors"] {
            assert!(is_color_override_section(section));
        }
        for section in ["", "theme", "font", "profiles"] {
            assert!(!is_color_override_section(section));
        }
    }

    #[test]
    fn a_command_lists_the_path_then_the_arguments() {
        for key in ["terminal.command", "profiles.work.command"] {
            let labels = ListLabels::of(key);
            assert_eq!(labels.title(0), "Path to command");
            assert_eq!(labels.title(1), "Argument 1");
            assert_eq!(labels.title(2), "Argument 2");
            assert_eq!(labels.add(0), "Add Path to Command");
            assert_eq!(labels.add(1), "Add Argument");
        }
    }

    #[test]
    fn other_lists_number_their_own_nouns() {
        let fallback = ListLabels::of("font.fallback");
        assert_eq!(fallback.title(0), "Family 1");
        assert_eq!(fallback.title(1), "Family 2");
        assert_eq!(fallback.add(0), "Add Family");
        assert_eq!(
            ListLabels::of("shell_integration.features").title(0),
            "Feature 1"
        );
        let programs = ListLabels::of("sidebar.agent_programs");
        assert_eq!(programs.title(0), "Program 1");
        assert_eq!(programs.add(5), "Add Program");
        assert_eq!(ListLabels::of("profiles.work.cwd").title(0), "Item 1");
    }

    #[test]
    fn parses_literals() {
        assert_eq!(ConfigValue::parse("14").unwrap(), ConfigValue::Integer(14));
        assert_eq!(ConfigValue::parse("true").unwrap(), ConfigValue::Bool(true));
        assert_eq!(
            ConfigValue::parse("\"a b\"").unwrap(),
            ConfigValue::from("a b")
        );
        assert_eq!(
            ConfigValue::parse("[\"a\", \"b\"]").unwrap(),
            ConfigValue::List(vec!["a".into(), "b".into()])
        );
        assert_eq!(ConfigValue::parse("").unwrap(), ConfigValue::Unset);
        assert!(ConfigValue::parse("nope nope").is_err());
        assert_eq!(ConfigValue::Float(1.5).to_string(), "1.5");
    }

    #[test]
    fn validates_values() {
        assert_eq!(
            validate(int(0, 10), 3.0.into()),
            Ok(ConfigValue::Integer(3))
        );
        assert!(validate(int(0, 10), 11.into()).is_err());
        assert!(validate(int(0, 10), 2.5.into()).is_err());
        assert_eq!(
            validate(float(0.0, 1.0), 1.into()),
            Ok(ConfigValue::Float(1.0))
        );
        assert!(validate(OptionKind::Bool, "yes".into()).is_err());
        assert!(validate(OptionKind::Color, "#123456".into()).is_ok());
        assert!(validate(OptionKind::Color, "#12".into()).is_err());
        assert!(validate(OptionKind::Shortcut, "ctrl+shift+t".into()).is_ok());
        assert!(validate(OptionKind::Shortcut, "hyper+t".into()).is_err());
        assert!(validate(OptionKind::Table, "x".into()).is_err());
        assert!(validate(OptionKind::Table, ConfigValue::Unset).is_ok());
    }

    #[test]
    fn validates_environment_variables() {
        let env = |pairs: &[(&str, &str)]| {
            ConfigValue::variables(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
            )
        };
        let ok = env(&[("EDITOR", "vim"), ("A B", "x = y")]);
        assert_eq!(validate(OptionKind::Environment, ok.clone()), Ok(ok));
        assert!(validate(OptionKind::Environment, env(&[("", "x")])).is_err());
        assert!(validate(OptionKind::Environment, env(&[("A=B", "x")])).is_err());
        assert!(validate(OptionKind::Environment, env(&[("A\nB", "x")])).is_err());
        assert!(validate(OptionKind::Environment, env(&[("A", "1"), ("A", "2")])).is_err());
        assert!(validate(OptionKind::Environment, "A=1".into()).is_err());
    }

    #[test]
    fn validates_percentages_and_counts() {
        let kind = OptionKind::PercentOrCount { unit: "rows" };
        let ok = |value: ConfigValue| validate(kind, value);
        assert_eq!(ok("40%".into()), Ok("40%".into()));
        assert_eq!(ok(" 100 % ".into()), Ok("100%".into()));
        assert_eq!(ok(30.into()), Ok(ConfigValue::Integer(30)));
        assert_eq!(ok(30.0.into()), Ok(ConfigValue::Integer(30)));
        assert_eq!(ok(ConfigValue::Unset), Ok(ConfigValue::Unset));
        for (bad, says) in [
            (ConfigValue::from("40"), "\"40\" has no %: write \"40%\""),
            ("abc%".into(), "\"abc%\" is not a percentage"),
            ("abc".into(), "\"abc\" is not a percentage or a number"),
            ("150%".into(), "a share of the screen is 10% to 100%"),
            ("5%".into(), "a share of the screen is 10% to 100%"),
            ("0%".into(), "a share of the screen is 10% to 100%"),
            (0.into(), "0: a number of rows or columns is 1 to 1000"),
            ((-3).into(), "-3: a number of rows or columns is 1 to 1000"),
            (
                1001.into(),
                "1001: a number of rows or columns is 1 to 1000",
            ),
            (2.5.into(), "2.5 is not a whole number"),
            (true.into(), "expected a percentage such as \"40%\""),
        ] {
            let err = ok(bad.clone()).unwrap_err();
            assert!(err.contains(says), "{bad}: {err}");
        }
    }

    #[test]
    fn reads_percentages_and_counts_from_the_file() {
        #[derive(Debug, serde::Deserialize)]
        struct File {
            width: PercentOrCount,
        }
        let read = |text: &str| toml::from_str::<File>(text).map(|f| f.width);
        assert_eq!(
            read("width = \"40%\"").unwrap(),
            PercentOrCount::Percent(40)
        );
        assert_eq!(read("width = 160").unwrap(), PercentOrCount::Count(160));
        let err = |text: &str| read(text).unwrap_err().message().to_owned();
        assert!(err("width = \"40\"").contains("\"40\" has no %"));
        assert!(err("width = \"abc%\"").contains("is not a percentage"));
        assert!(err("width = 0").contains("a number of rows or columns is 1 to 1000"));
        assert!(err("width = -1").contains("a number of rows or columns is 1 to 1000"));
        assert!(err("width = \"101%\"").contains("10% to 100%"));
        assert!(err("width = true").contains("a percentage such as \"40%\""));
        assert_eq!(
            PercentOrCount::Percent(40).to_value(),
            ConfigValue::from("40%")
        );
    }

    #[test]
    fn writes_and_reads_tables_as_inline_tables() {
        let value = ConfigValue::Table(vec![("EDITOR".into(), "vim".into())]);
        assert_eq!(value.to_toml().unwrap().to_string(), "{ EDITOR = \"vim\" }");
        assert_eq!(ConfigValue::parse("{ EDITOR = \"vim\" }").unwrap(), value);
        assert!(ConfigValue::Table(Vec::new()).to_toml().is_none());
    }
}
