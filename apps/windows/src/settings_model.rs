//! The Settings window's model, built from the core's config schema (platform independent,
//! unit-tested): sections for the navigation list, and text <-> value conversion for the
//! edit fields.

use kukka_core::config::{COMMAND_OPTIONS, ConfigOption, ConfigValue, OptionKind, ProfileChoices};

pub struct Section {
    pub key: &'static str,
    pub title: &'static str,
    pub options: Vec<ConfigOption>,
}

/// Group options by section, keeping the schema's order. Top-level options are "General".
pub fn sections(options: Vec<ConfigOption>) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for option in options {
        match out.iter_mut().find(|s| s.key == option.section) {
            Some(section) => section.options.push(option),
            None => out.push(Section {
                key: option.section,
                title: if option.section.is_empty() {
                    "General"
                } else {
                    option.section_title
                },
                options: vec![option],
            }),
        }
    }
    out
}

/// What an edit field shows for a value; empty for `Unset` (the cue banner shows the default).
pub fn value_text(value: &ConfigValue) -> String {
    match value {
        ConfigValue::Unset | ConfigValue::Table(_) => String::new(),
        ConfigValue::Text(s) => s.clone(),
        ConfigValue::List(items) => items.join(", "),
        ConfigValue::Float(f) => format_float(*f),
        other => other.to_string(),
    }
}

/// The cue banner of an empty field: the default, or "Default" when that is unset too.
pub fn default_hint(option: &ConfigOption) -> String {
    match value_text(&option.default) {
        text if text.is_empty() => "Default".to_owned(),
        text => format!("Default: {text}"),
    }
}

/// Parse an edit field for `kind`. Empty restores the default (`Unset`). Range and format
/// checks beyond the type are the core's (`set_config` validates against the schema).
pub fn parse_text(kind: OptionKind, text: &str) -> Result<ConfigValue, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(ConfigValue::Unset);
    }
    Ok(match kind {
        OptionKind::Integer { .. } => ConfigValue::Integer(
            text.parse()
                .map_err(|_| format!("`{text}` is not a whole number"))?,
        ),
        OptionKind::Float { .. } => ConfigValue::Float(
            text.parse()
                .map_err(|_| format!("`{text}` is not a number"))?,
        ),
        OptionKind::TextList | OptionKind::ColorList => ConfigValue::List(
            text.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        ),
        OptionKind::Bool => ConfigValue::Bool(matches!(text, "true" | "on" | "yes" | "1")),
        _ => ConfigValue::Text(text.to_owned()),
    })
}

/// The program to check before `value` of `option` is written: the first item of a command
/// (`COMMAND_OPTIONS`) when it is not the program in effect. Arguments are not checked.
pub fn program_to_check(option: &ConfigOption, value: &ConfigValue) -> Option<String> {
    if !COMMAND_OPTIONS.contains(&option.key.as_str()) {
        return None;
    }
    let ConfigValue::List(items) = value else {
        return None;
    };
    let program = items.first()?;
    let current = match &option.value {
        ConfigValue::List(items) => items.first(),
        _ => None,
    };
    (current != Some(program)).then(|| program.clone())
}

/// The choice a value (or, when unset, the default) selects.
pub fn choice_index(option: &ConfigOption) -> Option<usize> {
    let OptionKind::Choice(choices) = option.kind else {
        return None;
    };
    let current = match &option.value {
        ConfigValue::Unset => &option.default,
        value => value,
    };
    choices
        .iter()
        .position(|c| Some(c.value) == current.as_str())
}

/// The help under an option. A profile option adds what to do when the config has no
/// profiles or names a missing one (`ProfileChoices::note`).
pub fn help_text(option: &ConfigOption, profiles: Option<&ProfileChoices>) -> String {
    match profiles.and_then(ProfileChoices::note) {
        Some(note) => format!("{}\n{note}", option.help),
        None => option.help.clone(),
    }
}

/// A switch's state: the value, else the default.
pub fn bool_value(option: &ConfigOption) -> bool {
    match (&option.value, &option.default) {
        (ConfigValue::Bool(b), _) | (ConfigValue::Unset, ConfigValue::Bool(b)) => *b,
        _ => false,
    }
}

fn format_float(f: f64) -> String {
    let text = format!("{f}");
    if text.contains('.') || text.contains('e') {
        text
    } else {
        format!("{text}.0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(key: &str) -> ConfigOption {
        kukka_core::Config::schema()
            .into_iter()
            .find(|o| o.key == key)
            .expect("schema option")
    }

    #[test]
    fn sections_keep_order_and_name_general() {
        let s = sections(kukka_core::Config::schema());
        assert_eq!(s[0].title, "General");
        assert!(
            s.iter()
                .any(|s| s.key == "font" && s.options.iter().any(|o| o.key == "font.size"))
        );
        let keys: Vec<&str> = s.iter().map(|s| s.key).collect();
        let mut dedup = keys.clone();
        dedup.dedup();
        assert_eq!(keys, dedup);
    }

    #[test]
    fn text_round_trip() {
        assert_eq!(
            parse_text(OptionKind::Integer { min: 0, max: 9 }, " 7 "),
            Ok(ConfigValue::Integer(7))
        );
        assert!(parse_text(OptionKind::Integer { min: 0, max: 9 }, "x").is_err());
        assert_eq!(
            parse_text(OptionKind::Float { min: 0.0, max: 1.0 }, ""),
            Ok(ConfigValue::Unset)
        );
        assert_eq!(
            parse_text(OptionKind::TextList, "a, b,,c"),
            Ok(ConfigValue::List(vec!["a".into(), "b".into(), "c".into()]))
        );
        assert_eq!(
            value_text(&ConfigValue::List(vec!["a".into(), "b".into()])),
            "a, b"
        );
        assert_eq!(value_text(&ConfigValue::Float(1.0)), "1.0");
        assert_eq!(value_text(&ConfigValue::Unset), "");
    }

    #[test]
    fn profile_help_tells_what_to_do() {
        let config = kukka_core::Config::from_toml("default_profile = \"Petrus\"\n").unwrap();
        let option = config.option("default_profile").unwrap();
        let profiles = config.profile_choices(&option.value);
        let help = help_text(&option, Some(&profiles));
        assert!(help.starts_with(&format!("{}\n", option.help)), "{help}");
        assert!(help.contains("There is no profile “Petrus”."), "{help}");
        let hotkey = config.option("hotkey.profile").unwrap();
        let none = config.profile_choices(&hotkey.value);
        assert!(help_text(&hotkey, Some(&none)).contains("There are no profiles yet."));
        assert_eq!(help_text(&hotkey, None), hotkey.help);
    }

    #[test]
    fn checks_a_new_program_of_the_command_only() {
        let command = option("terminal.command");
        let list = |items: &[&str]| ConfigValue::List(items.iter().map(|s| (*s).into()).collect());

        assert_eq!(
            program_to_check(&command, &list(&["pwsh.exe", "-NoLogo"])),
            Some("pwsh.exe".to_owned())
        );
        assert_eq!(program_to_check(&command, &ConfigValue::Unset), None);
        let in_effect = ConfigOption {
            value: list(&["pwsh.exe"]),
            ..command
        };
        assert_eq!(
            program_to_check(&in_effect, &list(&["pwsh.exe", "-NoLogo"])),
            None,
            "a new argument for the same program"
        );
        assert_eq!(
            program_to_check(&option("font.fallback"), &list(&["Noto Sans"])),
            None
        );
    }

    #[test]
    fn choices_and_switches_fall_back_to_defaults() {
        let appearance = option("theme.appearance");
        assert_eq!(choice_index(&appearance), Some(0));
        let ligatures = option("font.ligatures");
        assert!(bool_value(&ligatures));
        assert!(default_hint(&option("font.family")).starts_with("Default"));
    }
}
