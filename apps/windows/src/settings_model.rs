//! The Settings window's model, built from the core's config schema (platform independent,
//! unit-tested): sections for the navigation list, text <-> value conversion for the edit
//! fields, the texts of the shortcut recorder, the Profiles page and the Problems page.

use kukka_core::Config;
use kukka_core::config::schema::ListLabels;
use kukka_core::config::{
    COMMAND_OPTIONS, ConfigOption, ConfigProblem, ConfigValue, OptionKind, PROFILES_DESCRIPTION,
    PercentOrCount, ProblemFix, ProfileChoices, ProgramError, SchemeInfo,
    is_color_override_section,
};
use kukka_core::editors::{self, EditorChoice};
use kukka_core::{KeyChord, Platform};

/// The option that the editor button chooses, and the option that it also sets.
pub const EDITOR: &str = "links.editor";
pub const IN_TERMINAL: &str = "links.editor_in_terminal";

/// The section of the Profiles page; it has no options of the schema.
pub const PROFILES: &str = "profiles";
/// The keys of the two rows on top of the Profiles page: the profile that the page edits
/// (with "New profile"), and its name (with "Delete…"). They are not option keys.
pub const PROFILE_SELECT: &str = "#profile";
pub const PROFILE_NAME: &str = "#profile-name";

/// The section of the Problems page: first in the navigation list while the config has
/// problems (`Workspace::config_problems`).
pub const PROBLEMS: &str = "problems";
/// The keys of the rows of the Problems page: `#problem:` and the number of the problem.
pub const PROBLEM_ROW: &str = "#problem:";

/// The keys of the rows that list a colour which the config sets: `#color:` and the option key.
/// They are on the Theme page and the Profiles page; the button of the row removes the colour.
pub const COLOR_ROW: &str = "#color:";

/// Whether a row is a single button (a card of the Problems page or a set colour).
pub fn is_button_row(key: &str) -> bool {
    key.starts_with(PROBLEM_ROW) || key.starts_with(COLOR_ROW)
}

/// One row for each colour of `options` that the config sets in a colour override section
/// (core: `is_color_override_section`). The value is the label of the button.
pub fn color_rows(options: &[ConfigOption]) -> Vec<ConfigOption> {
    options
        .iter()
        // Not `Unset`: an absent `palette` or `palette_overrides` is an empty list or table.
        .filter(|o| is_color_override_section(o.section) && o.value != o.default)
        .map(|o| ConfigOption {
            key: format!("{COLOR_ROW}{}", o.key),
            help: format!(
                "Set in config.toml ({}). It replaces the colour of the colour schemes.",
                o.key
            ),
            kind: OptionKind::Text,
            default: ConfigValue::Unset,
            value: ConfigValue::Text("Remove".to_owned()),
            ..o.clone()
        })
        .collect()
}

pub struct Section {
    pub key: &'static str,
    pub title: &'static str,
    pub options: Vec<ConfigOption>,
}

/// Group options by section, keeping the schema's order. Top-level options are "General".
/// The Profiles page comes after Terminal.
pub fn sections(options: Vec<ConfigOption>) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for option in options
        .into_iter()
        .filter(|o| !is_color_override_section(o.section))
    {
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
    let after = out
        .iter()
        .position(|s| s.key == "terminal")
        .map_or(out.len(), |i| i + 1);
    out.insert(
        after,
        Section {
            key: PROFILES,
            title: "Profiles",
            options: Vec::new(),
        },
    );
    out
}

/// `sections` with the Problems page first when the config has problems.
pub fn with_problems(mut sections: Vec<Section>, problems: bool) -> Vec<Section> {
    if problems {
        let page = Section {
            key: PROBLEMS,
            title: "Problems",
            options: Vec::new(),
        };
        sections.insert(0, page);
    }
    sections
}

/// What the button of a card of the Problems page does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemAction {
    /// Apply the fix of the problem; ask first when it has a question.
    Fix(Box<ProblemFix>),
    /// Show the row of the option at this key.
    ShowSetting(String),
    /// Open the config file: the settings cannot correct this problem.
    OpenConfig,
}

/// One card of the Problems page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemCard {
    /// Where the problem is and what its fix removes: "Line 5: `size = 40`".
    pub title: String,
    /// The problem in the words of the banner.
    pub help: String,
    /// The label of the button.
    pub label: String,
    pub action: ProblemAction,
    /// The key of the option of a problem that also has a fix: a second button "Show
    /// setting" goes to its row.
    pub show: Option<String>,
}

/// The cards of the Problems page for `problems` (`Workspace::config_problems`), in order.
pub fn problem_cards(problems: &[ConfigProblem]) -> Vec<ProblemCard> {
    problems
        .iter()
        .map(|problem| {
            let (label, action) = match (&problem.fix, &problem.option) {
                (Some(fix), _) => (
                    fix.label.to_owned(),
                    ProblemAction::Fix(Box::new(fix.clone())),
                ),
                (None, Some(key)) => (
                    SHOW_SETTING.to_owned(),
                    ProblemAction::ShowSetting(key.clone()),
                ),
                (None, None) => ("Open config file".to_owned(), ProblemAction::OpenConfig),
            };
            ProblemCard {
                title: problem
                    .subtitle()
                    .unwrap_or_else(|| "Configuration file".to_owned()),
                help: problem.title(),
                label,
                action,
                show: problem.option.clone().filter(|_| problem.fix.is_some()),
            }
        })
        .collect()
}

/// The label of the second button of a card that has one.
pub const SHOW_SETTING: &str = "Show setting";

/// Card `index` of the Problems page as a row of the page: `value` is the label of its
/// button, `default` the label of its second button ([`SHOW_SETTING`]) or `Unset`. The title
/// of a card is not static, so `Settings` gives the row its title.
pub fn problem_row(index: usize, card: &ProblemCard) -> ConfigOption {
    ConfigOption {
        key: format!("{PROBLEM_ROW}{index}"),
        section: PROBLEMS,
        section_title: "Problems",
        title: "",
        help: card.help.clone(),
        kind: OptionKind::Text,
        default: match card.show {
            Some(_) => ConfigValue::Text(SHOW_SETTING.to_owned()),
            None => ConfigValue::Unset,
        },
        value: ConfigValue::Text(card.label.clone()),
    }
}

/// The rows of the Profiles page for `profile` (the profile that the page edits): the
/// profile drop-down, its name, then its fields (`Config::profile_options`). Without a
/// profile only the drop-down, whose help says that there are none.
pub fn profile_page(config: &Config, profile: Option<&str>) -> Vec<ConfigOption> {
    let row = |key: &str, title: &'static str, help: &str, value: Option<&str>| ConfigOption {
        key: key.to_owned(),
        section: PROFILES,
        section_title: "Profiles",
        title,
        help: help.to_owned(),
        kind: OptionKind::Text,
        default: ConfigValue::Unset,
        value: value.map_or(ConfigValue::Unset, ConfigValue::from),
    };
    let Some(name) = profile.filter(|name| config.profiles.contains_key(*name)) else {
        let help =
            format!("{PROFILES_DESCRIPTION}\nThere are no profiles yet: New profile makes one.");
        return vec![row(PROFILE_SELECT, "Profile", &help, None)];
    };
    let mut rows = vec![
        row(PROFILE_SELECT, "Profile", PROFILES_DESCRIPTION, Some(name)),
        row(
            PROFILE_NAME,
            "Name",
            "Type a new name to rename the profile. The default profile, the hotkey window and the triggers that use it get the new name too.",
            Some(name),
        ),
    ];
    let options = config.profile_options(name);
    rows.extend(
        options
            .iter()
            .filter(|o| !is_color_override_section(o.section))
            .cloned(),
    );
    rows.extend(color_rows(&options));
    rows
}

/// Whether `option` is a field of a profile: its value can be "not set" (the general
/// setting applies).
pub fn is_profile_field(option: &ConfigOption) -> bool {
    option.key.starts_with("profiles.")
}

/// `base`, or `base 2`, `base 3`...: the first name that no profile of `config` has.
pub fn free_profile_name(config: &Config, base: &str) -> String {
    (1..100)
        .map(|n| match n {
            1 => base.to_owned(),
            n => format!("{base} {n}"),
        })
        .find(|name| config.check_profile_name(name, None).is_ok())
        .unwrap_or_else(|| base.to_owned())
}

/// The entries of a colour scheme drop-down as (name, label). A field of a profile starts
/// with "Not set", which writes `Unset` (its name is empty).
pub fn scheme_entries(option: &ConfigOption, schemes: &[SchemeInfo]) -> Vec<(String, String)> {
    let not_set = is_profile_field(option).then(|| {
        let general = option.default.as_str().unwrap_or_default();
        let title = schemes
            .iter()
            .find(|s| s.name == general)
            .map_or(general, |s| s.title.as_str());
        (String::new(), format!("Not set ({title})"))
    });
    not_set
        .into_iter()
        .chain(schemes.iter().map(|s| (s.name.clone(), s.title.clone())))
        .collect()
}

/// The name of the scheme that a scheme drop-down selects: empty ("Not set") for a field
/// of a profile that is not set, else the value or the default.
pub fn scheme_selection(option: &ConfigOption) -> String {
    match &option.value {
        ConfigValue::Unset if is_profile_field(option) => String::new(),
        ConfigValue::Unset => option.default.as_str().unwrap_or_default().to_owned(),
        value => value.as_str().unwrap_or_default().to_owned(),
    }
}

/// The state of a checkbox: 0 off, 1 on, 2 (the third state) for a field of a profile
/// that is not set.
pub fn switch_state(option: &ConfigOption) -> usize {
    if is_profile_field(option) && option.value == ConfigValue::Unset {
        2
    } else {
        usize::from(bool_value(option))
    }
}

/// What a checkbox in `state` writes: the third state is "not set".
pub fn switch_value(state: usize) -> ConfigValue {
    match state {
        2 => ConfigValue::Unset,
        state => ConfigValue::Bool(state == 1),
    }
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

/// The cue banner of an empty field: the default, or "Default" when that is unset too. An
/// empty field of a profile is not set: the general setting applies. A list without default
/// items shows what its items are, separated by commas ("Path to command, Argument 1,
/// Argument 2").
pub fn default_hint(option: &ConfigOption) -> String {
    let default = value_text(&option.default);
    match (is_profile_field(option), default.is_empty()) {
        (true, true) => "Not set".to_owned(),
        (true, false) => format!("Not set: {default}"),
        (false, false) => format!("Default: {default}"),
        (false, true) if option.kind == OptionKind::TextList => {
            let labels = ListLabels::of(&option.key);
            let items: Vec<String> = (0..3).map(|index| labels.title(index)).collect();
            items.join(", ")
        }
        (false, true) => "Default".to_owned(),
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
pub fn parse_text(
    kind: OptionKind,
    text: &str,
    default: &ConfigValue,
) -> Result<ConfigValue, String> {
    let text = text.trim();
    if kind == OptionKind::TextList {
        // The core decides what an empty list writes (`[]` when the default has items).
        let items: Vec<String> = text.split(',').map(str::to_owned).collect();
        return Ok(kukka_core::config::schema::list_value(&items, default));
    }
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
        OptionKind::ColorList => ConfigValue::List(
            text.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        ),
        OptionKind::Bool => ConfigValue::Bool(matches!(text, "true" | "on" | "yes" | "1")),
        // `30` is a number of rows or columns, `30%` a share of the screen.
        OptionKind::PercentOrCount { .. } => text
            .parse()
            .map_or_else(|_| ConfigValue::Text(text.to_owned()), ConfigValue::Integer),
        _ => ConfigValue::Text(text.to_owned()),
    })
}

/// The unit drop-down of a percentage-or-count option: "%", then its unit ("rows").
pub fn extent_units(option: &ConfigOption) -> [&'static str; 2] {
    match option.kind {
        OptionKind::PercentOrCount { unit } => ["%", unit],
        _ => ["%", ""],
    }
}

/// What the number field and the unit drop-down (0 "%", 1 the unit) of a percentage-or-count
/// option show. The field is empty when the option is not set: its cue banner shows the
/// default, and the drop-down the unit of the default.
pub fn extent_shown(option: &ConfigOption) -> (String, usize) {
    let shown = match &option.value {
        ConfigValue::Unset => &option.default,
        value => value,
    };
    let (number, unit) = match PercentOrCount::from_value(shown) {
        Ok(PercentOrCount::Percent(percent)) => (percent.to_string(), 0),
        Ok(PercentOrCount::Count(count)) => (count.to_string(), 1),
        Err(_) => (String::new(), 0),
    };
    match option.value {
        ConfigValue::Unset => (String::new(), unit),
        _ => (number, unit),
    }
}

/// The text that `parse_text` reads for the number field of a percentage-or-count option
/// and its unit (0 "%", 1 rows or columns): `30%` or `30`; empty restores the default.
pub fn extent_text(number: &str, unit: usize) -> String {
    match (number.trim(), unit) {
        ("", _) => String::new(),
        (number, 0) => format!("{number}%"),
        (number, _) => number.to_owned(),
    }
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

    const NONE: ConfigValue = ConfigValue::Unset;

    fn option(key: &str) -> ConfigOption {
        kukka_core::Config::schema()
            .into_iter()
            .find(|o| o.key == key)
            .expect("schema option")
    }

    #[test]
    fn the_problems_page_is_first_while_there_are_problems() {
        let without = with_problems(sections(kukka_core::Config::schema()), false);
        assert_eq!(without[0].title, "General");
        assert!(without.iter().all(|s| s.key != PROBLEMS));
        let with = with_problems(sections(kukka_core::Config::schema()), true);
        assert_eq!((with[0].key, with[0].title), (PROBLEMS, "Problems"));
        assert!(with[0].options.is_empty());
        assert_eq!(with.len(), without.len() + 1);
    }

    /// Each card has the words of the banner, where the problem is, and one button: the fix,
    /// else the setting, else the config file.
    #[test]
    fn a_problem_card_has_the_fix_or_the_way_to_the_setting() {
        let config = kukka_core::Config::parse(
            "default_profile = \"Petrus\"\n[hotkey]\nsize = 40\n[font]\nsize = \"big\"\n",
            Some(std::path::Path::new("c.toml")),
        )
        .unwrap();
        let mut problems: Vec<ConfigProblem> = config
            .diagnostics(Platform::Windows)
            .iter()
            .map(|p| config.problem(p))
            .collect();
        problems.push(ConfigProblem {
            diagnostic: kukka_core::ConfigDiagnostic::new("unclosed table"),
            fix: None,
            option: None,
        });
        let cards = problem_cards(&problems);
        let summary: Vec<(&str, &str, Option<&str>)> = cards
            .iter()
            .map(|c| (c.title.as_str(), c.label.as_str(), c.show.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                ("Line 3: `size = 40`", "Remove", None),
                (
                    "Line 5: `size = \"big\"`",
                    "Reset to the Default",
                    Some("font.size")
                ),
                ("Line 1", "Show setting", None),
                ("Configuration file", "Open config file", None),
            ]
        );
        assert!(
            cards[0]
                .help
                .starts_with("Unknown setting `size` in [hotkey]")
        );
        assert!(matches!(cards[0].action, ProblemAction::Fix(_)));
        assert_eq!(
            cards[2].action,
            ProblemAction::ShowSetting("default_profile".into())
        );
        assert_eq!(cards[3].action, ProblemAction::OpenConfig);
        let row = problem_row(1, &cards[1]);
        assert_eq!(row.key, "#problem:1");
        assert_eq!(value_text(&row.value), "Reset to the Default");
        assert_eq!(value_text(&row.default), SHOW_SETTING, "the second button");
        assert_eq!(problem_row(0, &cards[0]).default, ConfigValue::Unset);
    }

    #[test]
    fn sections_keep_order_and_name_general() {
        let s = sections(kukka_core::Config::schema());
        assert_eq!(s[0].title, "General");
        let terminal = s.iter().position(|s| s.key == "terminal").unwrap();
        assert_eq!(s[terminal + 1].title, "Profiles");
        assert!(s[terminal + 1].options.is_empty());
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
    fn color_overrides_are_no_page_but_rows_when_set() {
        let keys = |s: &[Section]| s.iter().map(|s| s.key).collect::<Vec<_>>();
        let hidden = ["colors", "dark_colors", "light_colors"];
        let all = sections(kukka_core::Config::schema());
        assert!(keys(&all).iter().all(|k| !hidden.contains(k)));
        assert!(color_rows(&kukka_core::Config::schema()).is_empty());
        let config = kukka_core::Config::parse(
            "[colors]\nbackground = \"#101820\"\n[profiles.work.colors]\nforeground = \"#fff\"\n",
            None,
        )
        .unwrap();
        let rows = color_rows(&config.options());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, "#color:colors.background");
        assert!(is_button_row(&rows[0].key));
        let page = profile_page(&config, Some("work"));
        assert!(
            page.iter()
                .all(|o| o.section != "colors" || is_button_row(&o.key))
        );
        assert!(
            page.iter()
                .any(|o| o.key == "#color:profiles.work.colors.foreground")
        );
    }

    #[test]
    fn text_round_trip() {
        assert_eq!(
            parse_text(OptionKind::Integer { min: 0, max: 9 }, " 7 ", &NONE),
            Ok(ConfigValue::Integer(7))
        );
        assert!(parse_text(OptionKind::Integer { min: 0, max: 9 }, "x", &NONE).is_err());
        assert_eq!(
            parse_text(OptionKind::Float { min: 0.0, max: 1.0 }, "", &NONE),
            Ok(ConfigValue::Unset)
        );
        assert_eq!(
            parse_text(OptionKind::TextList, "a, b,,c", &NONE),
            Ok(ConfigValue::List(vec!["a".into(), "b".into(), "c".into()]))
        );
        // An empty list field: the key goes, unless the default has items (`[]`).
        assert_eq!(
            parse_text(OptionKind::TextList, " ", &NONE),
            Ok(ConfigValue::Unset)
        );
        assert_eq!(
            parse_text(
                OptionKind::TextList,
                "",
                &ConfigValue::List(vec!["marks".into()])
            ),
            Ok(ConfigValue::List(Vec::new()))
        );
        assert_eq!(
            value_text(&ConfigValue::List(vec!["a".into(), "b".into()])),
            "a, b"
        );
        assert_eq!(value_text(&ConfigValue::Float(1.0)), "1.0");
        assert_eq!(value_text(&ConfigValue::Unset), "");
    }

    #[test]
    fn a_percentage_or_count_shows_its_number_and_unit() {
        let option = |value: ConfigValue| ConfigOption {
            key: "hotkey.height".into(),
            section: "hotkey",
            section_title: "Hotkey Window",
            title: "Height",
            help: String::new(),
            kind: OptionKind::PercentOrCount { unit: "rows" },
            default: "40%".into(),
            value,
        };
        assert_eq!(
            extent_shown(&option(ConfigValue::Unset)),
            (String::new(), 0)
        );
        assert_eq!(extent_shown(&option(30.into())), ("30".into(), 1));
        assert_eq!(extent_shown(&option("60%".into())), ("60".into(), 0));
        assert_eq!(default_hint(&option(ConfigValue::Unset)), "Default: 40%");
        assert_eq!(extent_units(&option(ConfigValue::Unset)), ["%", "rows"]);
        let kind = OptionKind::PercentOrCount { unit: "rows" };
        let parse = |number, unit| parse_text(kind, &extent_text(number, unit), &NONE);
        assert_eq!(parse("30", 1), Ok(ConfigValue::Integer(30)));
        assert_eq!(parse(" 55 ", 0), Ok("55%".into()));
        assert_eq!(parse("", 1), Ok(ConfigValue::Unset));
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
        assert_eq!(shortcut_label(&hotkey), "Off", "off by default");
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
    fn the_profiles_page_edits_one_profile() {
        let config = Config::from_toml(
            "[theme]\ndark = \"nord\"\n[profiles.work]\ntimestamps = false\n[profiles.home]\n",
        )
        .unwrap();
        let none = profile_page(&Config::default(), None);
        assert_eq!(none.len(), 1);
        assert!(
            none[0].help.contains("There are no profiles yet"),
            "{}",
            none[0].help
        );
        let gone = profile_page(&config, Some("gone"));
        assert_eq!(gone.len(), 1, "a profile that is gone shows no fields");

        let rows = profile_page(&config, Some("work"));

        assert_eq!(rows[0].key, PROFILE_SELECT);
        assert_eq!(rows[0].value, ConfigValue::from("work"));
        assert_eq!(rows[1].key, PROFILE_NAME);
        assert_eq!(rows[2].key, "profiles.work.command");
        let field = |key: &str| rows.iter().find(|o| o.key == key).unwrap();
        let timestamps = field("profiles.work.timestamps");
        assert_eq!(switch_state(timestamps), 0);
        let size = field("profiles.work.font_size");
        assert!(is_profile_field(size));
        assert!(!is_profile_field(&rows[0]));
        assert_eq!(
            default_hint(size),
            format!("Not set: {}", value_text(&size.default))
        );
        assert_eq!(default_hint(field("profiles.work.badge")), "Not set");
        let schemes = kukka_core::config::color_schemes(None);
        let dark = field("profiles.work.dark_theme");
        let entries = scheme_entries(dark, &schemes);
        assert_eq!(entries[0], (String::new(), "Not set (Nord)".to_owned()));
        assert_eq!(entries.len(), schemes.len() + 1);
        assert_eq!(scheme_selection(dark), "");
        assert_eq!(
            scheme_entries(&option("theme.dark"), &schemes).len(),
            schemes.len()
        );
        assert_eq!(scheme_selection(&option("theme.dark")), "kukka-dark");
    }

    #[test]
    fn a_profile_switch_has_a_third_state_for_not_set() {
        let config = Config::from_toml("[profiles.work]\n").unwrap();
        let mut timestamps = config.option("profiles.work.timestamps").unwrap();
        assert_eq!(switch_state(&timestamps), 2);
        timestamps.value = ConfigValue::Bool(true);
        assert_eq!(switch_state(&timestamps), 1);
        assert_eq!(switch_state(&option("font.ligatures")), 1);
        assert_eq!(switch_value(2), ConfigValue::Unset);
        assert_eq!(switch_value(1), ConfigValue::Bool(true));
        assert_eq!(switch_value(0), ConfigValue::Bool(false));
    }

    #[test]
    fn a_new_profile_gets_a_free_name() {
        let config = Config::from_toml("[profiles.\"New Profile\"]\n").unwrap();
        assert_eq!(free_profile_name(&config, "New Profile"), "New Profile 2");
        assert_eq!(
            free_profile_name(&Config::default(), "New Profile"),
            "New Profile"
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
