//! The Settings window's model, built from the core's config schema (platform independent,
//! unit-tested): sections for the navigation list, text <-> value conversion for the edit
//! fields, the texts of the shortcut recorder, the Profiles page and the Problems page.

use pytty_core::Config;
use pytty_core::ShortcutInfo;
use pytty_core::config::schema::ListLabels;
use pytty_core::config::{
    COMMAND_OPTIONS, Choice, ConfigOption, ConfigProblem, ConfigValue, EntryField, EntryFieldKind,
    EntryKind, EntryValues, FieldProblem, LinkKind, MACHINES_PAGE, OpenPlace, OptionKind,
    PREFIX_OPTION_KEY, PROFILES_DESCRIPTION, PercentOrCount, ProblemFix, ProfileChoices,
    ProgramError, SETTINGS_PAGES, SchemeInfo, is_color_override_section, settings_page_for_entry,
    split_profile_key,
};
use pytty_core::editors::{self, EditorChoice, ProgramState};
use pytty_core::link_programs::{self, ProgramChoice};
use pytty_core::{ChordUse, KeyChord, KeySequence, Platform, SendBindingInfo, Shortcut};

/// The option of the editor, and the option that a choice of an editor also sets.
pub const EDITOR: &str = "links.editor";
pub const IN_TERMINAL: &str = "links.editor_in_terminal";

/// The section of the Profiles page; it has no options of the schema.
pub const PROFILES: &str = "profiles";
/// The keys of the two rows on top of the Profiles page: the profile that the page edits
/// (with "New profile"), and its name (with "Delete…"). They are not option keys.
pub const PROFILE_SELECT: &str = "#profile";
pub const PROFILE_NAME: &str = "#profile-name";
pub const PROFILE_RESET: &str = "#profile-reset";
pub const RESET_ALL_ROW: &str = "#reset-all";
pub const SHORTCUTS_RESET: &str = "#shortcuts-reset";
pub const SEND_ADD: &str = "#send-add";
pub const SEND_ROW: &str = "#send:";
pub const PROFILE_SEND_ADD: &str = "#profile-send-add";
pub const PROFILE_SEND_ROW: &str = "#profile-send:";

/// The section of the Problems page: first in the navigation list while the config has
/// problems (`Workspace::config_problems`).
pub const PROBLEMS: &str = "problems";
/// The keys of the rows of the Problems page: `#problem:` and the number of the problem.
pub const PROBLEM_ROW: &str = "#problem:";

/// The keys of the rows that list a colour which the config sets: `#color:` and the option key.
/// They are on the Theme page and the Profiles page; the button of the row removes the colour.
pub const COLOR_ROW: &str = "#color:";

/// Whether a row is a button (a card of the Problems page, a set colour, a button of a list
/// page, or a search result).
pub fn is_button_row(key: &str) -> bool {
    key.starts_with(PROBLEM_ROW)
        || key.starts_with(COLOR_ROW)
        || is_entry_button_row(key)
        || is_search_row(key)
        || matches!(
            key,
            PROFILE_RESET | RESET_ALL_ROW | SHORTCUTS_RESET | SEND_ADD | PROFILE_SEND_ADD
        )
        || key.starts_with(SEND_ROW)
        || key.starts_with(PROFILE_SEND_ROW)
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

/// Group options into the canonical pages of [`SETTINGS_PAGES`], then the page of the
/// machines, matching Linux and macOS.
pub fn sections(options: Vec<ConfigOption>) -> Vec<Section> {
    let filtered: Vec<ConfigOption> = options
        .into_iter()
        .filter(|o| {
            !is_color_override_section(o.section)
                && !is_list_or_table(o.kind)
                && o.key != PREFIX_OPTION_KEY
        })
        .collect();
    SETTINGS_PAGES
        .iter()
        .chain([&MACHINES_PAGE])
        .map(|page| {
            let mut page_options = Vec::new();
            for &section in page.sections {
                page_options.extend(filtered.iter().filter(|o| o.section == section).cloned());
            }
            Section {
                key: page.id,
                title: page.title,
                options: page_options,
            }
        })
        .collect()
}

/// The kinds that a settings window edits on a page of their own, or not at all: the colour
/// lists (colours come from colour schemes) and the tables (the link rules).
fn is_list_or_table(kind: OptionKind) -> bool {
    matches!(kind, OptionKind::ColorList | OptionKind::Table)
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
            .filter(|o| !is_color_override_section(o.section) && !is_list_or_table(o.kind))
            .cloned(),
    );
    rows.extend(color_rows(&options));
    rows.push(ConfigOption {
        key: PROFILE_RESET.to_owned(),
        section: PROFILES,
        section_title: "Profiles",
        title: "Reset profile",
        help: "Clears all field overrides, automatic switching rules, and per-profile keybindings. The profile name stays intact and inherits the general settings.".to_owned(),
        kind: OptionKind::Text,
        default: ConfigValue::Unset,
        value: ConfigValue::Text("Reset to General Settings\u{2026}".to_owned()),
    });
    rows
}

/// The "Reset All Settings to Defaults…" row on the Terminal page.
pub fn reset_all_row() -> ConfigOption {
    ConfigOption {
        key: RESET_ALL_ROW.to_owned(),
        section: "terminal",
        section_title: "Terminal",
        title: "Reset all settings",
        help: "Replaces config.toml with the default template. Custom colour scheme files in themes/ are kept.".to_owned(),
        kind: OptionKind::Text,
        default: ConfigValue::Unset,
        value: ConfigValue::Text("Reset All Settings to Defaults\u{2026}".to_owned()),
    }
}

/// The "Reset Keybindings to Defaults…" (and optional "Reset Send Bindings") row on the
/// Keyboard Shortcuts page.
pub fn shortcuts_reset_row(can_reset_send: bool) -> ConfigOption {
    ConfigOption {
        key: SHORTCUTS_RESET.to_owned(),
        section: SHORTCUTS,
        section_title: "Keyboard Shortcuts",
        title: "Reset keybindings",
        help: "Clears [keybindings] and resets the prefix key to its default.".to_owned(),
        kind: OptionKind::Text,
        default: if can_reset_send {
            ConfigValue::Text("Reset Send Bindings".to_owned())
        } else {
            ConfigValue::Unset
        },
        value: ConfigValue::Text("Reset Keybindings to Defaults\u{2026}".to_owned()),
    }
}

/// Action choices for a send-to-terminal row's popup menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendBindingChoice {
    Edit,
    TogglePrimary,
    Revert,
    Remove,
}

/// Popup menu items for a send-to-terminal binding row.
pub fn send_binding_choices(
    info: &SendBindingInfo,
    is_profile: bool,
) -> Vec<(SendBindingChoice, String)> {
    let mut choices = vec![(SendBindingChoice::Edit, "Edit\u{2026}".to_owned())];
    if !info.unbound {
        let label = if info.primary_only {
            "Also apply in full-screen programs (uncheck Only on primary screen)"
        } else {
            "Restrict to primary screen (check Only on primary screen)"
        };
        choices.push((SendBindingChoice::TogglePrimary, label.to_owned()));
    }
    if info.is_default && info.overridden {
        choices.push((SendBindingChoice::Revert, "Revert to default".to_owned()));
    }
    if !info.unbound || is_profile {
        choices.push((SendBindingChoice::Remove, "Remove".to_owned()));
    }
    choices
}

/// Rows and dynamic titles for the "Send to Terminal" section (global or per-profile).
pub fn send_binding_rows(
    infos: &[SendBindingInfo],
    is_profile: bool,
    prefix: Option<KeyChord>,
) -> (Vec<ConfigOption>, Vec<String>) {
    let section = if is_profile { PROFILES } else { SHORTCUTS };
    let section_title = if is_profile {
        "Profiles"
    } else {
        "Keyboard Shortcuts"
    };
    let add_key = if is_profile {
        PROFILE_SEND_ADD
    } else {
        SEND_ADD
    };
    let row_prefix = if is_profile {
        PROFILE_SEND_ROW
    } else {
        SEND_ROW
    };
    let has_reset = if is_profile {
        !infos.is_empty()
    } else {
        infos.iter().any(|info| info.overridden)
    };
    let mut rows = vec![ConfigOption {
        key: add_key.to_owned(),
        section,
        section_title,
        title: "Send to Terminal",
        help: if is_profile {
            "Override or unbind global send-to-terminal bindings for panes using this profile (single key combinations only).".to_owned()
        } else {
            "Send escape sequences, text, or raw hex bytes directly to the terminal.".to_owned()
        },
        kind: OptionKind::Text,
        default: if has_reset {
            ConfigValue::Text(if is_profile {
                "Reset".to_owned()
            } else {
                "Reset Send Bindings".to_owned()
            })
        } else {
            ConfigValue::Unset
        },
        value: ConfigValue::Text("Add\u{2026}".to_owned()),
    }];
    let mut titles = vec!["Send to Terminal".to_owned()];
    for info in infos {
        let shortcut_label = match info.shortcut {
            Shortcut::Chord(chord) => chord.label(Platform::Windows),
            Shortcut::Sequence(seq) => seq.label(Platform::Windows, prefix),
        };
        let help = if info.unbound {
            if is_profile {
                "Unbound in this profile (disables global/default send binding).".to_owned()
            } else {
                format!(
                    "Unbound. Built-in default was {} \"{}\".",
                    info.kind.title(),
                    info.value
                )
            }
        } else {
            let hex = info.hex_preview();
            if info.primary_only {
                format!("Bytes: {hex}  •  Only on primary screen")
            } else {
                format!("Bytes: {hex}")
            }
        };
        let button_label = if info.unbound {
            "Unbound".to_owned()
        } else {
            info.summary()
        };
        rows.push(ConfigOption {
            key: format!("{row_prefix}{}", info.shortcut),
            section,
            section_title,
            title: "",
            help,
            kind: OptionKind::Text,
            default: ConfigValue::Unset,
            value: ConfigValue::Text(button_label),
        });
        titles.push(shortcut_label);
    }
    (rows, titles)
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
    if option.key.starts_with(ENTRY_FIELD) {
        return String::new();
    }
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
        return Ok(pytty_core::config::schema::list_value(&items, default));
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
        OptionKind::Environment => parse_env(text)?,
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

/// The entries of the drop-down of a choice as (value, label). A field of a profile starts
/// with "Not set" and the general setting.
pub fn choice_entries(option: &ConfigOption) -> Vec<(ConfigValue, String)> {
    let OptionKind::Choice(choices) = option.kind else {
        return Vec::new();
    };
    let not_set = is_profile_field(option).then(|| {
        let general = option.default.as_str().unwrap_or_default();
        let label = choices
            .iter()
            .find(|c| c.value == general)
            .map_or(general, |c| c.label);
        (ConfigValue::Unset, format!("Not set ({label})"))
    });
    not_set
        .into_iter()
        .chain(choices.iter().map(|c| (c.value.into(), c.label.to_owned())))
        .collect()
}

/// The entry of [`choice_entries`] that a value selects: when unset, "Not set" for a field of
/// a profile, else the default.
pub fn choice_index(option: &ConfigOption) -> Option<usize> {
    let current = match &option.value {
        ConfigValue::Unset if !is_profile_field(option) => &option.default,
        value => value,
    };
    choice_entries(option)
        .iter()
        .position(|(value, _)| value == current)
}

/// The help under an option. A profile option adds what to do when the config has no
/// profiles or names a missing one (`ProfileChoices::note`).
pub fn help_text(option: &ConfigOption, profiles: Option<&ProfileChoices>) -> String {
    match profiles.and_then(ProfileChoices::note) {
        Some(note) => {
            let note = match entry_empty_label(option) {
                Some(label) => note.replace("None", label),
                None => note,
            };
            format!("{}\n{note}", option.help)
        }
        None => option.help.clone(),
    }
}

/// What the profile drop-down of a field of an entry calls "no profile" instead of "None".
pub fn entry_empty_label(option: &ConfigOption) -> Option<&str> {
    let label = option.default.as_str().filter(|l| !l.is_empty())?;
    (option.kind == OptionKind::Profile && option.key.starts_with(ENTRY_FIELD)).then_some(label)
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

// ---- Commands ----------------------------------------------------------------------------

/// A row with a command: an edit, and a button with a menu of the programs that it offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandRow {
    /// The editor (`links.editor`).
    Editor,
    /// The program of a rule of Open Links, for links of this kind.
    Link(LinkKind),
}

impl CommandRow {
    /// The row of `option`, if it is a command; `values` is the form of its entry.
    pub fn of(option: &ConfigOption, values: Option<&EntryValues>) -> Option<Self> {
        if option.key == EDITOR {
            return Some(Self::Editor);
        }
        let kind = entry_kind_of(option.section)?;
        let key = option.key.strip_prefix(ENTRY_FIELD)?;
        let field = kind.fields().iter().find(|field| field.key == key)?;
        (field.kind == EntryFieldKind::Program)
            .then(|| Self::Link(link_kind(kind, values.map_or(&[], Vec::as_slice))))
    }

    /// The menu: System Default for the editor, then the known programs that `state` finds.
    pub fn choices(
        self,
        platform: Platform,
        state: impl FnMut(&str) -> ProgramState,
    ) -> Vec<ProgramChoice> {
        match self {
            Self::Editor => {
                let system = ProgramChoice {
                    name: "System Default",
                    command: String::new(),
                    place: OpenPlace::Detached,
                };
                let installed = editors::installed_editors(platform, state);
                std::iter::once(system)
                    .chain(installed.into_iter().map(editor_choice))
                    .collect()
            }
            Self::Link(kind) => link_programs::installed_programs(platform, kind, state),
        }
    }

    /// The menu on this computer.
    pub fn installed(self) -> Vec<ProgramChoice> {
        let path = std::env::var_os("PATH");
        self.choices(Platform::current(), |program| {
            editors::program_state(program, path.as_deref())
        })
    }

    /// The known program that the user chose as a file, with the path in its command.
    pub fn known(self, platform: Platform, path: &str) -> Option<ProgramChoice> {
        match self {
            Self::Editor => editors::editor_for_program(platform, path).map(editor_choice),
            Self::Link(kind) => link_programs::program_for_path(platform, kind, path),
        }
    }

    /// The text of the button: the choice that `command` is.
    pub fn label(self, command: &str, choices: &[ProgramChoice]) -> &'static str {
        let command = command.trim();
        match choices.iter().find(|choice| choice.command == command) {
            Some(choice) => choice.name,
            None if command.is_empty() => "Choose",
            None => "Custom",
        }
    }

    /// The title of the Open dialog.
    pub fn dialog_title(self) -> &'static str {
        match self {
            Self::Editor => "Choose the Editor Program",
            Self::Link(_) => "Choose the Program",
        }
    }
}

fn editor_choice(editor: EditorChoice) -> ProgramChoice {
    ProgramChoice {
        name: editor.name,
        command: editor.command,
        place: if editor.in_terminal {
            OpenPlace::Tab
        } else {
            OpenPlace::Detached
        },
    }
}

/// Why `command` cannot run: its program is not in `PATH`, for example. `None` when it can run.
pub fn command_problem(command: &str) -> Option<String> {
    let path = std::env::var_os("PATH");
    editors::check_command(command, |program| {
        editors::program_state(program, path.as_deref())
    })
    .err()
}

// ---- Environment variables ---------------------------------------------------------------

/// What the edit of an `Environment` option shows: one `NAME=value` per line.
pub fn env_text(value: &ConfigValue) -> String {
    value
        .as_variables()
        .unwrap_or_default()
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// The variables of the edit's text: one `NAME=value` per line, blank lines skipped, sorted by
/// name as the config keeps them; no variable is `Unset`. The core checks the names.
pub fn parse_env(text: &str) -> Result<ConfigValue, String> {
    let mut pairs = Vec::new();
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let name_and_value = line
            .split_once('=')
            .map(|(name, value)| (name.trim(), value))
            .filter(|(name, _)| !name.is_empty());
        let Some((name, value)) = name_and_value else {
            return Err(format!("Line {}: write it as NAME=value", number + 1));
        };
        pairs.push((name.to_owned(), value.to_owned()));
    }
    pairs.sort();
    Ok(if pairs.is_empty() {
        ConfigValue::Unset
    } else {
        ConfigValue::variables(pairs)
    })
}

// ---- Triggers, Link Rules and Open Links -------------------------------------------------

/// The sections of the lists, links and shortcuts pages.
pub const TRIGGERS: &str = "triggers";
pub const LINK_RULES: &str = "link-rules";
pub const OPEN_LINKS: &str = "open-links";
pub const LINKS: &str = "links";
pub const MACHINES: &str = MACHINES_PAGE.id;
pub const SHORTCUTS: &str = "shortcuts";

/// Selector row on the Links page that switches between Open Links and Link Rules.
pub const LINK_ENTRY_KIND: &str = "#link-entry-kind";

const LINK_ENTRY_CHOICES: &[Choice] = &[
    Choice {
        value: "open",
        label: "Open Links",
    },
    Choice {
        value: "rules",
        label: "Link Rules",
    },
];

/// Row on the Links page that selects whether the inline editor shows Open Links or Link Rules.
pub fn link_entry_kind_row(kind: EntryKind) -> ConfigOption {
    let value = match kind {
        EntryKind::LinkRule => "rules",
        _ => "open",
    };
    ConfigOption {
        key: LINK_ENTRY_KIND.to_owned(),
        section: LINKS,
        section_title: "Links",
        title: "Rules list",
        help: "Choose whether to edit Open Links (which program opens a link) or Link Rules (custom patterns).".to_owned(),
        kind: OptionKind::Choice(LINK_ENTRY_CHOICES),
        default: ConfigValue::from("open"),
        value: ConfigValue::from(value),
    }
}

/// Maps the selected value of [`LINK_ENTRY_KIND`] back to its [`EntryKind`].
pub fn link_entry_kind_from_value(value: &str) -> EntryKind {
    match value {
        "rules" => EntryKind::LinkRule,
        _ => EntryKind::LinkOpen,
    }
}

/// The keys of the rows of a list page (not option keys): the entry that the page edits (with
/// "New ..."), the buttons that move and remove it, the button that adds a draft, and
/// `#field:` and the key of a field.
pub const ENTRY_SELECT: &str = "#entry";
pub const ENTRY_ORDER: &str = "#entry-order";
pub const ENTRY_REMOVE: &str = "#entry-remove";
pub const ENTRY_ADD: &str = "#entry-add";
pub const ENTRY_FIELD: &str = "#field:";

/// The key of a shortcut row of the Keyboard Shortcuts page: `#shortcut:` and the action id.
pub const SHORTCUT_ROW: &str = "#shortcut:";

/// The section of the page that edits the list `kind`.
fn entry_section(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Trigger => TRIGGERS,
        EntryKind::LinkRule => LINK_RULES,
        EntryKind::LinkOpen => OPEN_LINKS,
        EntryKind::Machine => MACHINES,
    }
}

/// The list that the page of section `key` edits.
pub fn entry_kind_of(key: &str) -> Option<EntryKind> {
    match key {
        TRIGGERS => Some(EntryKind::Trigger),
        LINK_RULES => Some(EntryKind::LinkRule),
        OPEN_LINKS => Some(EntryKind::LinkOpen),
        MACHINES => Some(EntryKind::Machine),
        _ => None,
    }
}

/// The buttons of the rows of a list page are single or double buttons, as in a card of
/// the Problems page.
pub fn is_entry_button_row(key: &str) -> bool {
    matches!(key, ENTRY_ORDER | ENTRY_REMOVE | ENTRY_ADD)
}

/// Whether `field` shows with `values`: the field that `only_when` names has one of its
/// values, or its default.
pub fn is_shown(kind: EntryKind, field: &EntryField, values: &[Option<String>]) -> bool {
    let Some((key, wanted)) = field.only_when else {
        return true;
    };
    field_value(kind, key, values).is_none_or(|current| wanted.contains(&current))
}

/// What the field `key` has in `values`, or its default; `None` when `kind` has no such field.
fn field_value<'a>(kind: EntryKind, key: &str, values: &'a [Option<String>]) -> Option<&'a str> {
    let fields = kind.fields();
    let at = fields.iter().position(|f| f.key == key)?;
    let value = values.get(at).and_then(|v| v.as_deref());
    Some(value.unwrap_or(fields[at].default))
}

/// The links that a rule with `values` is for.
fn link_kind(kind: EntryKind, values: &[Option<String>]) -> LinkKind {
    field_value(kind, "kind", values)
        .and_then(LinkKind::from_value)
        .unwrap_or_default()
}

/// What is wrong with the form: what the core finds, and a program that is not there.
pub fn entry_problems(
    config: &Config,
    kind: EntryKind,
    values: &[Option<String>],
) -> Vec<FieldProblem> {
    let mut problems = config.check_entry(kind, values);
    for (field, value) in kind.fields().iter().zip(values) {
        let to_check = field.kind == EntryFieldKind::Program
            && is_shown(kind, field, values)
            && problems.iter().all(|problem| problem.field != field.key);
        if let Some(message) = value
            .as_deref()
            .filter(|_| to_check)
            .and_then(command_problem)
        {
            problems.push(FieldProblem {
                field: field.key,
                message,
            });
        }
    }
    problems
}

/// Sets the program of a rule of Open Links, and what opens its links (`None`: as before).
pub fn set_program(values: &mut EntryValues, command: &str, open: Option<&str>) {
    for (field, value) in EntryKind::LinkOpen.fields().iter().zip(values) {
        let new = match field.key {
            "program" => Some(command),
            "open" => open,
            _ => None,
        };
        if let Some(new) = new {
            *value = entry_value(field, &ConfigValue::from(new));
        }
    }
}

/// `values` without the fields that `is_shown` hides.
pub fn hide_unused(kind: EntryKind, values: &mut EntryValues) {
    let snapshot = values.clone();
    for (i, field) in kind.fields().iter().enumerate() {
        if !is_shown(kind, field, &snapshot) {
            values[i] = None;
        }
    }
}

/// The names of the entries for the drop-down, then "New <noun>" while a draft is edited.
pub fn entry_labels(config: &Config, kind: EntryKind, draft: bool) -> Vec<String> {
    let mut labels: Vec<String> = config
        .entries(kind)
        .iter()
        .map(|values| config.entry_summary(kind, values).0)
        .collect();
    if draft {
        labels.push(format!("New {}", kind.noun()));
    }
    labels
}

/// What a field of an entry stores for the value of its control: nothing for an empty text, a
/// switch that is off and a choice that is the default. A regular expression and the text
/// of a trigger keep their spaces.
pub fn entry_value(field: &EntryField, value: &ConfigValue) -> Option<String> {
    let keep_spaces = field.kind == EntryFieldKind::Regex || field.key == "text";
    let text = match value {
        ConfigValue::Text(text) if keep_spaces => text.clone(),
        ConfigValue::Text(text) => text.trim().to_owned(),
        ConfigValue::Bool(true) => "true".to_owned(),
        _ => String::new(),
    };
    Some(text)
        .filter(|text| !text.is_empty())
        .filter(|text| field.kind != EntryFieldKind::Choice || text != field.default)
}

/// The control of a field of an entry, with `value`.
fn field_option(section: &'static str, field: &EntryField, value: Option<&str>) -> ConfigOption {
    let text = |value: Option<&str>| value.map_or(ConfigValue::Unset, ConfigValue::from);
    let (kind, default, value) = match field.kind {
        EntryFieldKind::Text
        | EntryFieldKind::Regex
        | EntryFieldKind::Program
        | EntryFieldKind::Command => (OptionKind::Text, ConfigValue::Unset, text(value)),
        EntryFieldKind::Color => (OptionKind::Color, ConfigValue::Unset, text(value)),
        // The default is what "no profile" is called here ("All profiles").
        EntryFieldKind::Profile => (
            OptionKind::Profile,
            ConfigValue::from(field.empty_label),
            text(value),
        ),
        EntryFieldKind::Bool => (
            OptionKind::Bool,
            ConfigValue::Bool(false),
            ConfigValue::Bool(value == Some("true")),
        ),
        EntryFieldKind::Choice => (
            OptionKind::Choice(field.choices),
            ConfigValue::from(field.default),
            ConfigValue::from(value.unwrap_or(field.default)),
        ),
    };
    ConfigOption {
        key: format!("{ENTRY_FIELD}{}", field.key),
        section,
        section_title: "",
        title: field.title,
        help: field.help.to_owned(),
        kind,
        default,
        value,
    }
}

/// The rows of a list page for `kind`: the drop-down of the entries (the page edits the
/// selected one) with "New ...", for a saved entry the buttons that move and remove it, the
/// fields that matter for `values`, and for a draft (`index` is `None`) the button that adds
/// it. Without an entry only the drop-down.
pub fn entry_page(
    config: &Config,
    kind: EntryKind,
    current: Option<(Option<usize>, &EntryValues)>,
) -> Vec<ConfigOption> {
    let section = entry_section(kind);
    let row = |key: &str, title: &'static str, help: String, value: &str, default: ConfigValue| {
        ConfigOption {
            key: key.to_owned(),
            section,
            section_title: "",
            title,
            help,
            kind: OptionKind::Text,
            default,
            value: ConfigValue::from(value),
        }
    };
    let count = config.entries(kind).len();
    let mut help = kind.description().to_owned();
    if current.is_none() {
        help = format!("{help}\n{}", kind.empty_text());
    }
    let selected = match current {
        Some((Some(index), _)) => index,
        Some((None, _)) => count,
        None => 0,
    };
    let mut rows = vec![ConfigOption {
        value: ConfigValue::Integer(selected as i64),
        ..row(
            ENTRY_SELECT,
            kind.title(),
            help,
            "",
            ConfigValue::from(format!("New {}", kind.noun()).as_str()),
        )
    }];
    let Some((index, values)) = current else {
        return rows;
    };
    if index.is_some() {
        // Two buttons: the value and the default are their labels.
        rows.push(row(
            ENTRY_ORDER,
            "Order",
            format!("A {} that is higher in the list comes first.", kind.noun()),
            MOVE_UP,
            ConfigValue::from(MOVE_DOWN),
        ));
        rows.push(row(
            ENTRY_REMOVE,
            "Remove",
            format!(
                "Removes this {} from the list and from the config file.",
                kind.noun()
            ),
            "Remove\u{2026}",
            ConfigValue::Unset,
        ));
    }
    for (field, value) in kind.fields().iter().zip(values) {
        if is_shown(kind, field, values) {
            rows.push(field_option(section, field, value.as_deref()));
        }
    }
    if index.is_none() {
        rows.push(row(
            ENTRY_ADD,
            kind.add_label(),
            format!("Adds the {} at the end of the list.", kind.noun()),
            kind.add_label(),
            ConfigValue::Unset,
        ));
    }
    rows
}

/// The labels of the two buttons of the order row.
pub const MOVE_UP: &str = "Move up";
pub const MOVE_DOWN: &str = "Move down";

/// The question before an entry goes: (heading, text).
pub fn remove_entry_text(kind: EntryKind, title: &str) -> (String, String) {
    (
        format!("Remove the {}?", kind.noun()),
        format!(
            "The {} {title} is removed from the config file. Its comment lines go with it.",
            kind.noun()
        ),
    )
}

// ---- Keyboard Shortcuts ------------------------------------------------------------------

/// A shortcut row for each action: its shortcuts as text (the button's label; empty is
/// "Off"), the default in the help. The titles are `shortcut_titles` (an option's title is
/// a `&'static str`).
pub fn shortcut_rows(infos: &[ShortcutInfo]) -> Vec<ConfigOption> {
    infos
        .iter()
        .map(|info| ConfigOption {
            key: format!("{SHORTCUT_ROW}{}", info.id),
            section: SHORTCUTS,
            section_title: "Keyboard Shortcuts",
            title: "",
            help: shortcut_help(info),
            kind: OptionKind::Shortcut,
            default: ConfigValue::Unset,
            value: ConfigValue::Text(shortcut_labels(&info.chords)),
        })
        .collect()
}

pub fn shortcut_titles(infos: &[ShortcutInfo]) -> Vec<String> {
    infos.iter().map(|info| info.title.clone()).collect()
}

fn shortcut_labels(chords: &[KeyChord]) -> String {
    let labels: Vec<String> = chords
        .iter()
        .map(|chord| chord.label(Platform::Windows))
        .collect();
    labels.join(", ")
}

/// The key sequences as the config file writes them: `prefix+t, ctrl+g t`.
fn sequence_texts(sequences: &[KeySequence]) -> String {
    let texts: Vec<String> = sequences.iter().map(ToString::to_string).collect();
    texts.join(", ")
}

fn shortcut_help(info: &ShortcutInfo) -> String {
    let mut help = if info.defaults.is_empty() {
        "No default shortcut.".to_owned()
    } else {
        format!("Default: {}.", shortcut_labels(&info.defaults))
    };
    if !info.sequences.is_empty() {
        help.push_str(&format!(
            " Key sequences: {}.",
            sequence_texts(&info.sequences)
        ));
    }
    if info.is_overridden() {
        help.push_str(" Changed in the config file.");
    }
    help
}

/// What a choice of the menu of a shortcut row does.
#[derive(Clone, Debug, PartialEq)]
pub enum ShortcutChoice {
    /// Record a key press that replaces this shortcut.
    Change(KeyChord),
    Remove(KeyChord),
    /// Record a key press for one more shortcut.
    Add,
    /// Take a key sequence away (the config file or the Linux settings add them).
    RemoveSequence(KeySequence),
    /// Give the action its default shortcuts again.
    Revert,
}

/// The menu of a shortcut row: change and remove each shortcut, add another, revert.
pub fn shortcut_choices(info: &ShortcutInfo) -> Vec<(ShortcutChoice, String)> {
    let mut choices = Vec::new();
    for chord in &info.chords {
        let label = chord.label(Platform::Windows);
        choices.push((
            ShortcutChoice::Change(*chord),
            format!("Change {label}\u{2026}"),
        ));
        choices.push((ShortcutChoice::Remove(*chord), format!("Remove {label}")));
    }
    let add = if info.chords.is_empty() {
        "Set a shortcut\u{2026}"
    } else {
        "Add another shortcut\u{2026}"
    };
    choices.push((ShortcutChoice::Add, add.to_owned()));
    for sequence in &info.sequences {
        choices.push((
            ShortcutChoice::RemoveSequence(*sequence),
            format!("Remove the key sequence {sequence}"),
        ));
    }
    if info.is_overridden() {
        choices.push((ShortcutChoice::Revert, "Revert to the default".to_owned()));
    }
    choices
}

/// The shortcut of a recorded key press, or why a shortcut of pytty cannot be it: a key that
/// types text needs Ctrl, Alt or Win.
pub fn recorded_chord(chord: KeyChord) -> Result<KeyChord, String> {
    recorded_shortcut(chord).map(|_| chord)
}

/// The status line after the prefix key takes the shortcut of action `other`.
pub fn prefix_taken_text(chord: &KeyChord, other: &str) -> String {
    format!(
        "{} was the shortcut of {other}. It is the prefix key now.",
        chord.label(Platform::Windows)
    )
}

/// What the recorder of option row `key` tells while it waits for a key press.
pub fn recording_hint(key: &str) -> &'static str {
    if key == PREFIX_KEY {
        "Press the new prefix key. Escape cancels, Backspace turns the prefix and its key sequences off."
    } else {
        "Press the new key combination. Escape cancels, Backspace turns the hotkey off."
    }
}

/// The option of the prefix key of key sequences.
pub const PREFIX_KEY: &str = "keys.prefix";

/// What a new shortcut on `chord` turns off, when `chord` is the prefix key or the first
/// key of a key sequence (ADR 0029).
pub fn chord_use_text(chord: &KeyChord, used: ChordUse) -> Option<String> {
    let label = chord.label(Platform::Windows);
    match used {
        ChordUse::Action(_) | ChordUse::Send(_) => None,
        ChordUse::Prefix => Some(format!(
            "{label} is the prefix key: the shortcut applies, and the prefix and its key sequences are off. The Problems page can turn the prefix off."
        )),
        ChordUse::SequenceStart => Some(format!(
            "{label} starts a key sequence: the shortcut applies, and the key sequences that start with {label} are off."
        )),
    }
}

/// The text of the status line when the hotkey takes `chord` from a use in pytty first.
pub fn hidden_use_text(chord: &KeyChord, used: ChordUse) -> String {
    let label = chord.label(Platform::Windows);
    let what = match used {
        ChordUse::Action(action) => format!("the shortcut of {}", action.title()),
        ChordUse::Send(send) => format!("bound to {}", send.summary()),
        ChordUse::Prefix => "the prefix key".to_owned(),
        ChordUse::SequenceStart => "the first key of a key sequence".to_owned(),
    };
    format!("{label} is also {what} in pytty. The hotkey takes it first.")
}

/// The status line after a shortcut moved from another action to `own`.
pub fn shortcut_moved_text(chord: &KeyChord, other: &str, own: &str) -> String {
    format!(
        "{} was the shortcut of {other}. It is the shortcut of {own} now.",
        chord.label(Platform::Windows)
    )
}

// ---- Search ------------------------------------------------------------------------------

/// The keys of the rows of the search results: `#found:` and the key of an option, or
/// `#page:` and the key of a section.
pub const FOUND_ROW: &str = "#found:";
pub const PAGE_ROW: &str = "#page:";

/// The label of the button of a page row.
pub const SHOW_PAGE: &str = "Show page";

pub fn is_search_row(key: &str) -> bool {
    key.starts_with(FOUND_ROW) || key.starts_with(PAGE_ROW)
}

/// The index in `sections` of the page with the row of the option at `key`: a field of a
/// profile is on the Profiles page, the prefix key on Keyboard Shortcuts, and a list on its page.
pub fn page_of(sections: &[Section], key: &str) -> Option<usize> {
    if key == PREFIX_OPTION_KEY {
        return sections.iter().position(|s| s.key == SHORTCUTS);
    }
    // `EntryKind::ALL` leaves out the machines, which not every frontend shows.
    let list = EntryKind::ALL
        .into_iter()
        .chain([EntryKind::Machine])
        .find(|kind| kind.key() == key);
    let page = match (split_profile_key(key), list) {
        (Some(_), _) => PROFILES,
        (None, Some(kind)) => settings_page_for_entry(kind).id,
        (None, None) => {
            return sections
                .iter()
                .position(|s| s.options.iter().any(|o| o.key == key));
        }
    };
    sections.iter().position(|s| s.key == page)
}

/// Whether a page title has each word of `query` (case ignored); the `!not` words do not
/// count.
pub fn page_matches(title: &str, query: &str) -> bool {
    let title = title.to_lowercase();
    let mut words = query
        .split_whitespace()
        .filter(|word| !word.starts_with('!'))
        .peekable();
    words.peek().is_some() && words.all(|word| title.contains(&word.to_lowercase()))
}

/// The rows of the search of the settings window: a row for each option that
/// `Config::search_options` finds, in its order, with its page as help, then a row for each page
/// whose title has the words of `query`, in the order of the navigation list. An option
/// without a row on a page is no result. The Link Rules and Open Links pages get no page
/// row: the core finds them as the options `links.rules` and `links.open`. The Problems page
/// gets none either: it is there only while the config has problems. The rules are those of
/// Linux and macOS.
pub fn search_rows(config: &Config, sections: &[Section], query: &str) -> Vec<ConfigOption> {
    let row = |key: String, title: &'static str, help: &str, label: &str| ConfigOption {
        key,
        section: "",
        section_title: "",
        title,
        help: help.to_owned(),
        kind: OptionKind::Text,
        default: ConfigValue::Unset,
        value: ConfigValue::from(label),
    };
    let found = config.search_options(query);
    let options = found.iter().filter_map(|found| {
        let page = &sections[page_of(sections, &found.key)?];
        let key = format!("{FOUND_ROW}{}", found.key);
        Some(row(key, found.title, page.title, SHOW_SETTING))
    });
    let pages = sections
        .iter()
        .filter(|s| s.key != PROBLEMS)
        .filter(|s| page_matches(s.title, query))
        .map(|s| row(format!("{PAGE_ROW}{}", s.key), s.title, "Page", SHOW_PAGE));
    options.chain(pages).collect()
}

/// What a screen reader calls the button of a search result: its label and the title of its
/// card ("Show setting: Scrollback (MiB)"). Each card has the same button label.
pub fn result_name(row: &ConfigOption) -> String {
    format!("{}: {}", value_text(&row.value), row.title)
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
        pytty_core::Config::schema()
            .into_iter()
            .find(|o| o.key == key)
            .expect("schema option")
    }

    #[test]
    fn the_problems_page_is_first_while_there_are_problems() {
        let without = with_problems(sections(pytty_core::Config::schema()), false);
        assert_eq!(without[0].title, "General");
        assert!(without.iter().all(|s| s.key != PROBLEMS));
        let with = with_problems(sections(pytty_core::Config::schema()), true);
        assert_eq!((with[0].key, with[0].title), (PROBLEMS, "Problems"));
        assert!(with[0].options.is_empty());
        assert_eq!(with.len(), without.len() + 1);
    }

    /// Each card has the words of the banner, where the problem is, and one button: the fix,
    /// else the setting, else the config file.
    #[test]
    fn a_problem_card_has_the_fix_or_the_way_to_the_setting() {
        let config = pytty_core::Config::parse(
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
            diagnostic: pytty_core::ConfigDiagnostic::new("unclosed table"),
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
    fn sections_follow_core_settings_pages() {
        let s = sections(pytty_core::Config::schema());
        let keys: Vec<&str> = s.iter().map(|s| s.key).collect();
        let mut expected: Vec<&str> = SETTINGS_PAGES.iter().map(|p| p.id).collect();
        expected.push(MACHINES);
        assert_eq!(keys, expected);
        assert_eq!(s[0].title, "General");
        assert!(
            s.iter()
                .any(|s| s.key == "appearance" && s.options.iter().any(|o| o.key == "font.size"))
        );
        assert!(
            s.iter()
                .flat_map(|s| &s.options)
                .all(|o| o.key != PREFIX_OPTION_KEY),
            "keys.prefix lives on Keyboard Shortcuts, not its own Keys section"
        );
    }

    #[test]
    fn color_overrides_are_no_page_but_rows_when_set() {
        let keys = |s: &[Section]| s.iter().map(|s| s.key).collect::<Vec<_>>();
        let hidden = ["colors", "dark_colors", "light_colors"];
        let all = sections(pytty_core::Config::schema());
        assert!(keys(&all).iter().all(|k| !hidden.contains(k)));
        assert!(color_rows(&pytty_core::Config::schema()).is_empty());
        let config = pytty_core::Config::parse(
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
            default: "80%".into(),
            value,
        };
        assert_eq!(
            extent_shown(&option(ConfigValue::Unset)),
            (String::new(), 0)
        );
        assert_eq!(extent_shown(&option(30.into())), ("30".into(), 1));
        assert_eq!(extent_shown(&option("60%".into())), ("60".into(), 0));
        assert_eq!(default_hint(&option(ConfigValue::Unset)), "Default: 80%");
        assert_eq!(extent_units(&option(ConfigValue::Unset)), ["%", "rows"]);
        let kind = OptionKind::PercentOrCount { unit: "rows" };
        let parse = |number, unit| parse_text(kind, &extent_text(number, unit), &NONE);
        assert_eq!(parse("30", 1), Ok(ConfigValue::Integer(30)));
        assert_eq!(parse(" 55 ", 0), Ok("55%".into()));
        assert_eq!(parse("", 1), Ok(ConfigValue::Unset));
    }

    #[test]
    fn profile_help_tells_what_to_do() {
        let config = pytty_core::Config::from_toml("default_profile = \"Petrus\"\n").unwrap();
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
    fn the_program_button_names_the_choice() {
        let code = ProgramChoice {
            name: "Visual Studio Code",
            command: "code --goto {path}:{line}:{column}".into(),
            place: OpenPlace::Detached,
        };
        let choices = [code.clone()];
        for row in [CommandRow::Editor, CommandRow::Link(LinkKind::Web)] {
            assert_eq!(row.label(&code.command, &choices), "Visual Studio Code");
            assert_eq!(row.label("code {path}", &choices), "Custom");
        }
        let nothing = |row: CommandRow| {
            let choices = row.choices(Platform::Windows, |_| ProgramState::Missing);
            row.label(" ", &choices)
        };
        assert_eq!(nothing(CommandRow::Editor), "System Default");
        assert_eq!(nothing(CommandRow::Link(LinkKind::Web)), "Choose");
    }

    #[test]
    fn a_command_whose_program_is_not_there_has_a_problem() {
        assert_eq!(command_problem(""), None);
        assert!(
            command_problem("pytty-no-such-editor {path}")
                .is_some_and(|problem| problem.contains("pytty-no-such-editor"))
        );
        assert_eq!(command_problem(&own_program()), None);
    }

    /// A command that this computer has: the program that runs the test.
    fn own_program() -> String {
        let path = std::env::current_exe().unwrap();
        editors::program_command(&path.to_string_lossy())
    }

    /// The form of a rule of Open Links.
    fn open_rule(pairs: &[(&str, &str)]) -> EntryValues {
        let kind = EntryKind::LinkOpen;
        let mut values = kind.empty_values();
        for (key, value) in pairs {
            let at = kind.fields().iter().position(|f| f.key == *key).unwrap();
            values[at] = Some((*value).to_owned());
        }
        values
    }

    #[test]
    fn the_editor_and_the_program_of_a_rule_have_a_button_with_programs() {
        assert_eq!(
            CommandRow::of(&option(EDITOR), None),
            Some(CommandRow::Editor)
        );
        assert_eq!(CommandRow::of(&option("font.family"), None), None);
        let config = Config::default();
        let of = |kind: EntryKind, values: &EntryValues| -> Vec<(String, CommandRow)> {
            entry_page(&config, kind, Some((None, values)))
                .iter()
                .filter_map(|row| Some((row.key.clone(), CommandRow::of(row, Some(values))?)))
                .collect()
        };
        let program = |kind: LinkKind| ("#field:program".to_owned(), CommandRow::Link(kind));
        let open = EntryKind::LinkOpen;
        assert_eq!(of(open, &open_rule(&[])), [program(LinkKind::Web)]);
        assert_eq!(
            of(open, &open_rule(&[("kind", "image"), ("open", "window")])),
            [program(LinkKind::Image)]
        );
        assert_eq!(
            of(open, &open_rule(&[("open", "system")])),
            [],
            "the program is hidden"
        );
        for kind in [EntryKind::Trigger, EntryKind::LinkRule] {
            assert_eq!(of(kind, &kind.empty_values()), []);
        }
    }

    #[test]
    fn a_kind_of_link_offers_its_known_programs() {
        let known = |row: CommandRow| -> Vec<&str> {
            row.choices(Platform::Windows, |_| ProgramState::Found)
                .iter()
                .map(|choice| choice.name)
                .collect()
        };
        let web = known(CommandRow::Link(LinkKind::Web));
        assert!(web.contains(&"Microsoft Edge"), "{web:?}");
        let images = known(CommandRow::Link(LinkKind::Image));
        assert!(images.contains(&"IrfanView"), "{images:?}");
        assert!(!images.contains(&"Microsoft Edge"), "{images:?}");
        assert_eq!(known(CommandRow::Link(LinkKind::Folder)), [""; 0]);
        let editors = known(CommandRow::Editor);
        assert_eq!(editors[0], "System Default");
        assert!(editors.contains(&"Notepad++"), "{editors:?}");
        let vim = CommandRow::Editor
            .choices(Platform::Windows, |_| ProgramState::Found)
            .into_iter()
            .find(|choice| choice.name == "Vim");
        assert_eq!(vim.map(|choice| choice.place), Some(OpenPlace::Tab));
        assert_eq!(
            CommandRow::Link(LinkKind::Web)
                .choices(Platform::Windows, |_| ProgramState::Missing)
                .len(),
            0,
            "only installed programs"
        );
    }

    #[test]
    fn a_chosen_program_gets_the_arguments_of_a_known_one() {
        let known = |row: CommandRow, path: &str| {
            let choice = row.known(Platform::Windows, path)?;
            Some((choice.command, choice.place))
        };
        let edge = r"D:\Apps\Edge\msedge.exe";
        assert_eq!(
            known(CommandRow::Link(LinkKind::Web), edge),
            Some((format!(r"'{edge}' {{url}}"), OpenPlace::Detached))
        );
        let glow = r"C:\My Tools\glow.exe";
        assert_eq!(
            known(CommandRow::Link(LinkKind::File), glow),
            Some((format!("'{glow}' -p {{path}}"), OpenPlace::Window))
        );
        assert_eq!(
            known(CommandRow::Link(LinkKind::Image), glow),
            None,
            "not a program for images"
        );
        let vim = r"C:\vim\vim.exe";
        assert_eq!(
            known(CommandRow::Editor, vim),
            Some((
                format!("'{vim}' '+call cursor({{line}},{{column}})' {{path}}"),
                OpenPlace::Tab
            ))
        );
    }

    #[test]
    fn a_choice_sets_the_program_and_where_it_runs() {
        let mut values = open_rule(&[("kind", "file"), ("pattern", "*.md")]);
        set_program(&mut values, "glow -p {path}", Some("window"));
        assert_eq!(
            values,
            open_rule(&[
                ("kind", "file"),
                ("pattern", "*.md"),
                ("open", "window"),
                ("program", "glow -p {path}"),
            ])
        );
        set_program(&mut values, "'C:\\a b\\view.exe'", None);
        assert_eq!(
            values,
            open_rule(&[
                ("kind", "file"),
                ("pattern", "*.md"),
                ("open", "window"),
                ("program", "'C:\\a b\\view.exe'"),
            ]),
            "a program that is not known keeps the place"
        );
        set_program(&mut values, "notepad {path}", Some("program"));
        assert_eq!(
            values,
            open_rule(&[
                ("kind", "file"),
                ("pattern", "*.md"),
                ("program", "notepad {path}"),
            ]),
            "the default place is not stored"
        );
    }

    #[test]
    fn a_rule_is_complete_when_its_program_is_there() {
        let config = Config::default();
        let kind = EntryKind::LinkOpen;
        let problems = |pairs: &[(&str, &str)]| -> Vec<(&str, String)> {
            entry_problems(&config, kind, &open_rule(pairs))
                .into_iter()
                .map(|p| (p.field, p.message))
                .collect()
        };
        assert_eq!(problems(&[("program", &own_program())]), []);
        assert_eq!(problems(&[("open", "system")]), []);
        let missing = problems(&[("program", "pytty-no-such-viewer {url}")]);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "program");
        assert!(missing[0].1.contains("pytty-no-such-viewer"), "{missing:?}");
        assert_eq!(
            problems(&[("program", "pytty-no-such-viewer {path}")]).len(),
            1,
            "one problem for each field: that of the core"
        );
        assert_eq!(
            problems(&[("open", "system"), ("program", "pytty-no-such-viewer")]),
            [],
            "a hidden program does not count"
        );
        assert_eq!(
            entry_problems(
                &config,
                EntryKind::Trigger,
                &EntryKind::Trigger.empty_values()
            ),
            config.check_entry(EntryKind::Trigger, &EntryKind::Trigger.empty_values())
        );
    }

    #[test]
    fn the_open_links_page_has_the_fields_of_a_rule() {
        let config = Config::parse(
            "[[links.open]]\nkind = \"image\"\nprogram = \"mspaint {path}\"\n",
            Some(std::path::Path::new("c.toml")),
        )
        .unwrap();
        let kind = EntryKind::LinkOpen;
        let entries = config.entries(kind);
        let rows = entry_page(&config, kind, Some((Some(0), &entries[0])));
        let keys: Vec<&str> = rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                ENTRY_SELECT,
                ENTRY_ORDER,
                ENTRY_REMOVE,
                "#field:name",
                "#field:kind",
                "#field:pattern",
                "#field:open",
                "#field:program",
            ]
        );
        let split = open_rule(&[
            ("kind", "file"),
            ("open", "split_down"),
            ("program", "bash {path}"),
            ("on_exit", "shell"),
        ]);
        let split_rows = entry_page(&config, kind, Some((None, &split)));
        let split_keys: Vec<&str> = split_rows.iter().map(|r| r.key.as_str()).collect();
        assert!(split_keys.contains(&"#field:on_exit"), "{split_keys:?}");
        assert!(rows.iter().all(|r| r.section == OPEN_LINKS));
        assert_eq!(rows[0].default, ConfigValue::from("New rule"));
        assert_eq!(rows[4].value, ConfigValue::from("image"));
        assert_eq!(rows[7].value, ConfigValue::from("mspaint {path}"));
        assert_eq!(
            entry_labels(&config, kind, true),
            [
                config.entry_summary(kind, &entries[0]).0.as_str(),
                "New rule"
            ]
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
        let schemes = pytty_core::config::color_schemes(None);
        let dark = field("profiles.work.dark_theme");
        let entries = scheme_entries(dark, &schemes);
        assert_eq!(entries[0], (String::new(), "Not set (Nord)".to_owned()));
        assert_eq!(entries.len(), schemes.len() + 1);
        assert_eq!(scheme_selection(dark), "");
        assert_eq!(
            scheme_entries(&option("theme.dark"), &schemes).len(),
            schemes.len()
        );
        assert_eq!(scheme_selection(&option("theme.dark")), "pytty-dark");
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
    fn a_profile_choice_has_an_entry_for_not_set() {
        let config = Config::from_toml(
            "[terminal]\ncursor_style = \"bar\"\n[profiles.work]\noption_as_alt = \"left\"\n",
        )
        .unwrap();
        let style = config.option("profiles.work.cursor_style").unwrap();
        let entries = choice_entries(&style);
        assert_eq!(entries[0], (ConfigValue::Unset, "Not set (Bar)".to_owned()));
        assert_eq!(entries[1], ("block".into(), "Block".to_owned()));
        assert_eq!(choice_index(&style), Some(0));
        let alt = config.option("profiles.work.option_as_alt").unwrap();
        let selected = choice_index(&alt).unwrap();
        assert_eq!(choice_entries(&alt)[selected].0, "left".into());

        // The general option has no such entry.
        let general = config.option("terminal.cursor_style").unwrap();
        assert_eq!(choice_entries(&general).len(), entries.len() - 1);
        assert_eq!(choice_index(&general), Some(1));
        let weight = config.option("profiles.work.font_weight").unwrap();
        assert_eq!(default_hint(&weight), "Not set: 400");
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

    #[test]
    fn environment_is_one_variable_a_line() {
        let value = parse_env("PATH_X=/a=b\r\n\r\n EDITOR = vim\n").unwrap();
        assert_eq!(
            value,
            ConfigValue::Table(vec![
                ("EDITOR".into(), " vim".into()),
                ("PATH_X".into(), "/a=b".into())
            ])
        );
        assert_eq!(env_text(&value), "EDITOR= vim\r\nPATH_X=/a=b");
        assert_eq!(parse_env("  \n").unwrap(), ConfigValue::Unset);
        assert_eq!(
            parse_env("A=1\nB").unwrap_err(),
            "Line 2: write it as NAME=value"
        );
        assert!(parse_env("=x").is_err());
        assert_eq!(
            parse_text(OptionKind::Environment, "A=1", &ConfigValue::Unset).unwrap(),
            ConfigValue::Table(vec![("A".into(), "1".into())])
        );
    }

    #[test]
    fn the_lists_and_the_shortcuts_have_pages_and_no_file_button() {
        let s = sections(pytty_core::Config::schema());
        let keys: Vec<&str> = s.iter().map(|s| s.key).collect();
        assert!(keys.contains(&PROFILES));
        assert!(keys.contains(&SHORTCUTS));
        assert!(keys.contains(&LINKS));
        assert!(keys.contains(&TRIGGERS));
        assert!(!keys.contains(&LINK_RULES));
        assert!(!keys.contains(&OPEN_LINKS));
        assert!(
            s.iter()
                .flat_map(|s| &s.options)
                .all(|o| !is_list_or_table(o.kind)),
            "tables and colour lists have no row"
        );
        assert_eq!(entry_kind_of(LINK_RULES), Some(EntryKind::LinkRule));
        assert_eq!(entry_kind_of(OPEN_LINKS), Some(EntryKind::LinkOpen));
        assert_eq!(entry_kind_of(MACHINES), Some(EntryKind::Machine));
        assert_eq!(entry_kind_of("font"), None);
    }

    #[test]
    fn the_machines_page_edits_the_hosts() {
        let kind = EntryKind::Machine;
        let empty = Config::from_toml("").unwrap();
        assert_eq!(entry_page(&empty, kind, None).len(), 1, "only the list");
        let config = Config::from_toml("[[hosts]]\nname = \"build\"\n").unwrap();
        assert_eq!(entry_labels(&config, kind, false), ["build"]);
        let entries = config.entries(kind);
        let rows = entry_page(&config, kind, Some((Some(0), &entries[0])));
        assert!(rows.iter().all(|r| r.section == MACHINES));
        let name = rows.iter().find(|r| r.key == format!("{ENTRY_FIELD}name"));
        assert_eq!(name.unwrap().value, ConfigValue::from("build"));
        let draft = entry_page(&config, kind, Some((None, &kind.empty_values())));
        assert!(draft.iter().any(|r| r.key == ENTRY_ADD));
    }

    fn config_with_trigger() -> Config {
        Config::parse(
            "[[triggers]]\nregex = \"error\"\naction = \"highlight\"\n\n[[triggers]]\nregex = \"done\"\naction = \"notify\"\n",
            Some(std::path::Path::new("c.toml")),
        )
        .unwrap()
    }

    #[test]
    fn a_list_page_has_the_fields_that_matter() {
        let config = config_with_trigger();
        let kind = EntryKind::Trigger;
        let entries = config.entries(kind);
        let keys =
            |rows: &[ConfigOption]| -> Vec<String> { rows.iter().map(|r| r.key.clone()).collect() };
        let rows = entry_page(&config, kind, Some((Some(0), &entries[0])));
        let keys0 = keys(&rows);
        assert_eq!(keys0[..3], [ENTRY_SELECT, ENTRY_ORDER, ENTRY_REMOVE]);
        assert!(keys0.contains(&"#field:regex".to_owned()));
        assert!(keys0.contains(&"#field:color".to_owned()), "highlight");
        assert!(!keys0.contains(&"#field:text".to_owned()));
        assert!(!keys0.contains(&ENTRY_ADD.to_owned()), "a saved entry");
        assert_eq!(rows[0].value, ConfigValue::Integer(0));
        assert_eq!(rows[0].default, ConfigValue::from("New trigger"));
        assert_eq!(rows[1].value, ConfigValue::from(MOVE_UP));
        let rows = entry_page(&config, kind, Some((Some(1), &entries[1])));
        assert!(!keys(&rows).contains(&"#field:color".to_owned()), "notify");
        // A draft: no order or remove, the add button last.
        let draft = kind.empty_values();
        let rows = entry_page(&config, kind, Some((None, &draft)));
        let keys2 = keys(&rows);
        assert_eq!(keys2[0], ENTRY_SELECT);
        assert_eq!(keys2[1], "#field:regex");
        assert_eq!(keys2.last().map(String::as_str), Some(ENTRY_ADD));
        assert_eq!(rows[0].value, ConfigValue::Integer(2), "after the entries");
        assert_eq!(
            entry_labels(&config, kind, true).last().map(String::as_str),
            Some("New trigger")
        );
        // No entry at all.
        let empty = Config::default();
        let rows = entry_page(&empty, kind, None);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].help.ends_with(kind.empty_text()));
    }

    #[test]
    fn a_field_stores_nothing_for_its_default() {
        let fields = EntryKind::Trigger.fields();
        let field = |key: &str| fields.iter().find(|f| f.key == key).unwrap();
        let text = |s: &str| ConfigValue::from(s);
        assert_eq!(
            entry_value(field("regex"), &text(" a ")),
            Some(" a ".into())
        );
        assert_eq!(
            entry_value(field("color"), &text(" red ")),
            Some("red".into())
        );
        assert_eq!(entry_value(field("color"), &text("  ")), None);
        assert_eq!(entry_value(field("action"), &text("highlight")), None);
        assert_eq!(
            entry_value(field("action"), &text("notify")),
            Some("notify".into())
        );
        let switch = fields
            .iter()
            .find(|f| f.kind == EntryFieldKind::Bool)
            .unwrap();
        assert_eq!(
            entry_value(switch, &ConfigValue::Bool(true)),
            Some("true".into())
        );
        assert_eq!(entry_value(switch, &ConfigValue::Bool(false)), None);
        let mut values = EntryKind::Trigger.empty_values();
        let color = fields.iter().position(|f| f.key == "color").unwrap();
        values[color] = Some("red".into());
        values[1] = Some("notify".into());
        hide_unused(EntryKind::Trigger, &mut values);
        assert_eq!(values[color], None, "the colour matters for highlight only");
    }

    #[test]
    fn a_shortcut_row_changes_adds_and_removes_each_shortcut() {
        let config = Config::default();
        let infos = config.shortcuts(Platform::Windows);
        // New Window has no default key sequence.
        let info = infos.iter().find(|i| i.id == "new_window").unwrap();
        let rows = shortcut_rows(std::slice::from_ref(info));
        assert_eq!(rows[0].key, "#shortcut:new_window");
        assert_eq!(shortcut_label(&rows[0]), "Ctrl+Shift+N");
        assert_eq!(shortcut_titles(&infos[..0]).len(), 0);
        let choices: Vec<ShortcutChoice> =
            shortcut_choices(info).into_iter().map(|c| c.0).collect();
        assert_eq!(
            choices,
            [
                ShortcutChoice::Change(info.chords[0]),
                ShortcutChoice::Remove(info.chords[0]),
                ShortcutChoice::Add
            ],
            "nothing to revert"
        );
        let mut changed = info.clone();
        changed.chords.push("ctrl+alt+n".parse().unwrap());
        let labels: Vec<String> = shortcut_choices(&changed)
            .into_iter()
            .map(|c| c.1)
            .collect();
        assert_eq!(labels.last().unwrap(), "Revert to the default");
        assert!(
            labels.contains(&"Remove Ctrl+Alt+N".to_owned()),
            "{labels:?}"
        );
        assert!(shortcut_rows(&[changed])[0].help.contains("Changed"));
        let mut none = info.clone();
        none.chords.clear();
        assert_eq!(shortcut_label(&shortcut_rows(&[none.clone()])[0]), "Off");
        assert_eq!(shortcut_choices(&none)[0].1, "Set a shortcut\u{2026}");
    }

    #[test]
    fn a_shortcut_row_names_and_removes_its_key_sequences() {
        let config = Config::default();
        let infos = config.shortcuts(Platform::Windows);
        // The default key sequence of New Tab.
        let info = infos.iter().find(|i| i.id == "new_tab").unwrap();
        let sequence: KeySequence = "prefix+c".parse().unwrap();
        assert_eq!(info.sequences, [sequence]);
        let row = &shortcut_rows(std::slice::from_ref(info))[0];
        assert!(
            row.help.contains("Key sequences: prefix+c."),
            "{}",
            row.help
        );
        assert!(!row.help.contains("Changed"), "{}", row.help);
        let choices = shortcut_choices(info);
        assert!(choices.contains(&(
            ShortcutChoice::RemoveSequence(sequence),
            "Remove the key sequence prefix+c".to_owned()
        )));
    }

    #[test]
    fn the_texts_of_the_prefix_key() {
        let chord: KeyChord = "ctrl+b".parse().unwrap();
        assert!(recording_hint(PREFIX_KEY).contains("turns the prefix"));
        assert!(recording_hint("hotkey.shortcut").contains("turns the hotkey off"));
        assert_eq!(
            chord_use_text(&chord, ChordUse::Action(pytty_core::Action::Copy)),
            None
        );
        assert!(
            chord_use_text(&chord, ChordUse::Prefix)
                .unwrap()
                .starts_with("Ctrl+B is the prefix key")
        );
        assert_eq!(
            prefix_taken_text(&chord, "New Tab"),
            "Ctrl+B was the shortcut of New Tab. It is the prefix key now."
        );
        assert_eq!(
            hidden_use_text(&chord, ChordUse::Prefix),
            "Ctrl+B is also the prefix key in pytty. The hotkey takes it first."
        );
    }

    /// The option rows of a search: the keys of the options.
    fn found_keys(rows: &[ConfigOption]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| row.key.strip_prefix(FOUND_ROW))
            .collect()
    }

    /// The settings windows of the three platforms show the options of `search_options` in
    /// its order: this is the check of Windows. Each option that the search can find has a
    /// row here (the empty query lists them all).
    #[test]
    fn the_search_shows_the_options_of_the_core_in_its_order() {
        let config = Config::default();
        let sections = with_problems(sections(config.options()), true);
        assert_eq!(
            found_keys(&search_rows(&config, &sections, "scroll")),
            [
                "terminal.scrollback_mb",
                "restore.contents",
                "restore.processes",
                "restore.skip"
            ]
        );
        for query in [
            "",
            "restore",
            "font size",
            "theme",
            "link",
            "color",
            "quake",
        ] {
            let found = config.search_options(query);
            let core: Vec<&str> = found.iter().map(|found| found.key.as_str()).collect();
            let rows = search_rows(&config, &sections, query);
            assert_eq!(found_keys(&rows), core, "{query}");
        }
        let rows = search_rows(&config, &sections, "scroll");
        assert_eq!(
            (rows[0].title, rows[0].help.as_str()),
            ("Scrollback (MiB)", "Terminal")
        );
        assert!(is_button_row(&rows[0].key));
        assert_eq!(value_text(&rows[0].value), SHOW_SETTING);
        assert_eq!(result_name(&rows[0]), "Show setting: Scrollback (MiB)");
    }

    /// After the options, the pages whose title has each word, in the order of the list.
    #[test]
    fn the_search_shows_the_pages_whose_title_matches() {
        let config = Config::default();
        let sections = with_problems(sections(config.options()), true);
        let pages = |query: &str| -> Vec<String> {
            let rows = search_rows(&config, &sections, query);
            let at = rows.iter().position(|row| row.key.starts_with(PAGE_ROW));
            assert!(
                rows[at.unwrap_or(rows.len())..]
                    .iter()
                    .all(|row| row.key.starts_with(PAGE_ROW)),
                "{query}: the pages come last"
            );
            rows.iter()
                .filter_map(|row| row.key.strip_prefix(PAGE_ROW))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(pages("keyboard"), [SHORTCUTS]);
        assert_eq!(pages("Short KEY"), [SHORTCUTS]);
        assert_eq!(
            pages("link"),
            ["links"],
            "the core finds the lists as options"
        );
        assert_eq!(pages("profiles"), [PROFILES]);
        assert_eq!(pages("triggers"), [TRIGGERS]);
        assert!(
            pages("problem").is_empty(),
            "a page that is there only sometimes"
        );
        assert_eq!(
            pages("keyboard !shortcuts"),
            [SHORTCUTS],
            "only positive words"
        );
        assert!(pages("!keyboard").is_empty());
        assert!(pages("keyboard window").is_empty());
    }

    #[test]
    fn a_result_shows_the_page_of_its_option() {
        let config = Config::from_toml("[profiles.work]\n").unwrap();
        let sections = sections(config.options());
        let page = |key: &str| page_of(&sections, key).map(|i| sections[i].key);
        assert_eq!(page("font.size"), Some("appearance"));
        assert_eq!(page("default_profile"), Some("general"));
        assert_eq!(page("restore.enabled"), Some("general"));
        assert_eq!(page("sidebar.agents_scope"), Some("sidebar"));
        assert_eq!(page("badge.opacity"), Some("notifications"));
        assert_eq!(page(PREFIX_OPTION_KEY), Some(SHORTCUTS));
        assert_eq!(page("links.rules"), Some(LINKS));
        assert_eq!(page("links.open"), Some(LINKS));
        assert_eq!(page("triggers"), Some(TRIGGERS));
        assert_eq!(page("hosts"), Some(MACHINES));
        assert_eq!(page("profiles.work.font_size"), Some(PROFILES));
        assert_eq!(page("colors.background"), None, "no page");
    }

    /// The Keyboard Shortcuts page shows the actions of `Config::search_shortcuts` in its
    /// order, the same as on Linux and macOS: the check of Windows.
    #[test]
    fn the_shortcut_search_keeps_the_order_of_the_core() {
        let config = Config::default();
        let ids = |query: &str| -> Vec<String> {
            shortcut_rows(&config.search_shortcuts(Platform::Windows, query))
                .into_iter()
                .map(|row| row.key.replace(SHORTCUT_ROW, ""))
                .collect()
        };
        assert_eq!(
            ids("font size"),
            [
                "increase_font_size",
                "decrease_font_size",
                "reset_font_size"
            ]
        );
        for query in ["split", "tab", "zoom", "copy", ""] {
            let core: Vec<String> = config
                .search_shortcuts(Platform::Linux, query)
                .into_iter()
                .map(|info| info.id)
                .collect();
            assert_eq!(ids(query), core, "{query}");
        }
        let all: Vec<String> = config
            .shortcuts(Platform::Windows)
            .into_iter()
            .map(|info| info.id)
            .collect();
        assert_eq!(ids(" "), all, "an empty field shows every action");
    }

    #[test]
    fn send_binding_rows_and_choices_cover_defaults_custom_and_profile_unbinds() {
        let config = Config::from_toml(
            r#"
[keybindings]
"ctrl+left" = "unbind"
"alt+backspace" = "send_hex:1b 7f"

[profiles.ssh.keybindings]
"ctrl+right" = "unbind"
"#,
        )
        .unwrap();
        let global = config.send_bindings(Platform::Windows);
        let (rows, titles) = send_binding_rows(&global, false, None);
        assert_eq!(rows[0].key, SEND_ADD);
        assert_eq!(
            rows[0].default,
            ConfigValue::Text("Reset Send Bindings".to_owned())
        );
        assert_eq!(titles[1], "Ctrl+Left");
        assert_eq!(rows[1].value, ConfigValue::Text("Unbound".to_owned()));
        let left_choices: Vec<SendBindingChoice> = send_binding_choices(&global[0], false)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        assert_eq!(
            left_choices,
            [SendBindingChoice::Edit, SendBindingChoice::Revert]
        );
        let right_choices: Vec<SendBindingChoice> = send_binding_choices(&global[1], false)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        assert_eq!(
            right_choices,
            [
                SendBindingChoice::Edit,
                SendBindingChoice::TogglePrimary,
                SendBindingChoice::Remove
            ]
        );

        let prof = config.profile_send_bindings_info("ssh");
        let (p_rows, p_titles) = send_binding_rows(&prof, true, None);
        assert_eq!(p_rows[0].key, PROFILE_SEND_ADD);
        assert_eq!(p_titles[1], "Ctrl+Right");
        let prof_choices: Vec<SendBindingChoice> = send_binding_choices(&prof[0], true)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        assert_eq!(
            prof_choices,
            [SendBindingChoice::Edit, SendBindingChoice::Remove]
        );
    }
}
