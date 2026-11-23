//! The Settings window's model, built from the core's config schema (platform independent,
//! unit-tested): sections for the navigation list, text <-> value conversion for the edit
//! fields, and the texts of the shortcut recorder.

use kukka_core::config::schema::ListLabels;
use kukka_core::config::{
    COMMAND_OPTIONS, ConfigOption, ConfigValue, OptionKind, ProfileChoices, ProgramError,
};
use kukka_core::editors::{self, EditorChoice};
use kukka_core::{KeyChord, Platform};

/// The option that the editor button chooses, and the option that it also sets.
pub const EDITOR: &str = "links.editor";
pub const IN_TERMINAL: &str = "links.editor_in_terminal";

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

/// The cue banner of an empty field: the default, or "Default" when that is unset too. A
/// list without default items shows what its items are, separated by commas ("Path to
/// command, Argument 1, Argument 2").
pub fn default_hint(option: &ConfigOption) -> String {
    match value_text(&option.default) {
        text if !text.is_empty() => format!("Default: {text}"),
        _ if option.kind == OptionKind::TextList => {
            let labels = ListLabels::of(&option.key);
            let items: Vec<String> = (0..3).map(|index| labels.title(index)).collect();
            items.join(", ")
        }
        _ => "Default".to_owned(),
    }
}

/// The status line for a program that cannot start. A program typed with its arguments
/// (`zsh -l`), whose first word is a program, gets how to write it.
pub fn program_problem(
    key: &str,
    program: &str,
    error: &ProgramError,
    split: Option<&[String]>,
) -> String {
    let problem = format!("{key}: the program `{program}` {error}");
    match split {
        Some(words) => format!(
            "{problem}. Separate the program and each argument with a comma: {}",
            words.join(", ")
        ),
        None => problem,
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

/// What the shortcut recorder button shows: the shortcut in effect as Windows writes it
/// (`Ctrl+``), or "Off" when it is empty.
pub fn shortcut_label(option: &ConfigOption) -> String {
    let value = match &option.value {
        ConfigValue::Unset => &option.default,
        value => value,
    };
    match value.as_str().unwrap_or_default() {
        "" => "Off".to_owned(),
        shortcut => hotkey_label(shortcut),
    }
}

/// A shortcut in config syntax as Windows writes it; the text itself when it does not parse.
pub fn hotkey_label(shortcut: &str) -> String {
    shortcut
        .parse::<KeyChord>()
        .map_or_else(|_| shortcut.to_owned(), |c| c.label(Platform::Windows))
}

/// The value that a recorded shortcut writes, or why the recorder refuses it: a global
/// shortcut without Ctrl, Alt or Win takes a key that programs in the terminal need.
pub fn recorded_shortcut(chord: KeyChord) -> Result<ConfigValue, String> {
    if chord.blocks_typing() {
        return Err(format!(
            "Programs in the terminal need {}. Add Ctrl, Alt or Win.",
            chord.label(Platform::Windows)
        ));
    }
    Ok(ConfigValue::Text(chord.to_string()))
}

/// The known editors that this process finds in `PATH`, for the editor button's menu.
pub fn installed_editors() -> Vec<EditorChoice> {
    let path = std::env::var_os("PATH");
    editors::installed_editors(Platform::current(), |program| {
        editors::program_state(program, path.as_deref())
    })
}

/// Why `command` cannot be the `links.editor` value: its program is not in `PATH`, for
/// example. `None` when it can run.
pub fn editor_problem(command: &str) -> Option<String> {
    let path = std::env::var_os("PATH");
    editors::check_command(command, |program| {
        editors::program_state(program, path.as_deref())
    })
    .err()
}

/// The text of the editor button: the choice that `command` is.
pub fn editor_label<'a>(command: &str, choices: &'a [EditorChoice]) -> &'a str {
    let command = command.trim();
    if command.is_empty() {
        return "System Default";
    }
    choices
        .iter()
        .find(|choice| choice.command == command)
        .map_or("Custom", |choice| choice.name)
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
    fn an_empty_list_field_shows_what_its_items_are() {
        assert_eq!(
            default_hint(&option("terminal.command")),
            "Path to command, Argument 1, Argument 2"
        );
        assert_eq!(
            default_hint(&option("font.fallback")),
            "Family 1, Family 2, Family 3"
        );
        assert!(default_hint(&option("shell_integration.features")).starts_with("Default: "));
    }

    #[test]
    fn a_program_with_its_arguments_in_one_item_gets_how_to_write_it() {
        let split = ["pwsh".to_owned(), "-NoLogo".to_owned()];

        assert_eq!(
            program_problem(
                "terminal.command",
                "pwsh -NoLogo",
                &ProgramError::NotFound,
                Some(&split)
            ),
            "terminal.command: the program `pwsh -NoLogo` does not exist. Separate the \
             program and each argument with a comma: pwsh, -NoLogo"
        );
        assert_eq!(
            program_problem("terminal.command", "x", &ProgramError::NotFound, None),
            "terminal.command: the program `x` does not exist"
        );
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
    fn shortcut_recorder_texts() {
        let mut hotkey = option("hotkey.shortcut");
        assert_eq!(shortcut_label(&hotkey), "Ctrl+`");
        hotkey.value = ConfigValue::Text("alt+super+f12".into());
        assert_eq!(shortcut_label(&hotkey), "Alt+Super+F12");
        hotkey.value = ConfigValue::Text(String::new());
        assert_eq!(shortcut_label(&hotkey), "Off");
        let chord = |text: &str| text.parse::<KeyChord>().unwrap();
        assert_eq!(
            recorded_shortcut(chord("ctrl+shift+space")),
            Ok(ConfigValue::Text("ctrl+shift+space".into()))
        );
        assert_eq!(
            recorded_shortcut(chord("shift+a")),
            Err("Programs in the terminal need Shift+A. Add Ctrl, Alt or Win.".into())
        );
        assert_eq!(hotkey_label("ctrl+grave"), "Ctrl+`");
        assert_eq!(hotkey_label("nonsense"), "nonsense");
    }

    #[test]
    fn the_editor_button_names_the_choice() {
        let code = EditorChoice {
            name: "Visual Studio Code",
            command: "code --goto {path}:{line}:{column}".into(),
            in_terminal: false,
        };
        let choices = [code.clone()];
        assert_eq!(editor_label(" ", &choices), "System Default");
        assert_eq!(editor_label(&code.command, &choices), "Visual Studio Code");
        assert_eq!(editor_label("code {path}", &choices), "Custom");
        assert_eq!(editor_problem(""), None);
        assert!(
            editor_problem("kukka-no-such-editor {path}")
                .is_some_and(|problem| problem.contains("kukka-no-such-editor"))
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
