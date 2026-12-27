//! The lists of tables that a settings window edits as entries: `[[triggers]]`,
//! `[[links.rules]]`, `[[links.open]]` and `[[hosts]]`. An entry is a row of text values, one for each field of
//! [`EntryKind::fields`] (`None`: not set), so a frontend needs no code for each kind: it
//! builds its form from the fields, and the core checks and writes.
//!
//! - [`EntryKind::fields`], [`EntryKind::title`], [`EntryKind::description`]: what to show.
//! - [`Config::entries`], [`Config::entry_summary`], [`Config::check_entry`], and
//!   [`check_regex`]: what the list has and what is wrong with a draft of an entry.
//! - [`ConfigFile::add_entry`], [`ConfigFile::set_entry`], [`ConfigFile::delete_entry`],
//!   [`ConfigFile::move_entry`]: edits of the file that keep its comments. An index counts
//!   the entries that [`Config::entries`] lists: the items that pytty skips (ADR 0004) are
//!   not in it and stay in the file.
//!
//! The order of the list is the order of the file; a trigger or rule that comes first wins
//! or runs first.

use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use super::command::{line_of_words, words_of_line};
use super::link_open::{
    LinkExit, LinkKind, LinkOpenConfig, LinkOpener, check_rule as check_open_rule,
};
use super::link_rules::{LinkRuleConfig, check_rule};
use super::profiles::{comment_lines, keep_comments, last_position};
use super::schema::{Choice, OptionKind, Setting};
use super::triggers::{TriggerActionName, TriggerConfig, compile_one, regex_problem};
use super::{Config, ConfigError, ConfigFile, HostConfig};
use crate::action::Platform;
use crate::link_programs::describe_command;

/// A list of the config that is edited as entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// `[[triggers]]`.
    Trigger,
    /// `[[links.rules]]`.
    LinkRule,
    /// `[[links.open]]`.
    LinkOpen,
    /// `[[hosts]]`. Only for a frontend that shows the machines
    /// ([`crate::Workspace::set_shows_machines`]): not in [`EntryKind::ALL`], and its page is
    /// [`super::MACHINES_PAGE`].
    Machine,
}

/// How a settings window edits a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryFieldKind {
    /// Free text.
    Text,
    /// A regular expression (Rust `regex` syntax): check it with [`check_regex`].
    Regex,
    /// A colour as `#rrggbb` or a name.
    Color,
    /// One of [`EntryField::choices`].
    Choice,
    /// A switch: the value is `"true"`, or `None` for off.
    Bool,
    /// The name of a profile of the config (or `None`: all panes).
    Profile,
    /// A command: a program that the window offers ([`crate::link_programs`]), a program that the
    /// user chooses, or a command that the user types.
    Program,
    /// A command line: words with quotes as in a shell. The file has a list of words.
    Command,
}

/// One field of an entry.
#[derive(Clone, Copy, Debug)]
pub struct EntryField {
    /// The key in the file, and in the `field` of a [`FieldProblem`].
    pub key: &'static str,
    pub title: &'static str,
    pub help: &'static str,
    pub kind: EntryFieldKind,
    /// For `Choice`: the values (as written in the file, and their labels).
    pub choices: &'static [Choice],
    /// For `Choice`: the value that applies when the field is `None`. A form that has the
    /// default selected stores `None`.
    pub default: &'static str,
    /// For `Profile`: what the unset field is called in a list ("All profiles").
    pub empty_label: &'static str,
    /// The field matters only when field `.0` has one of the values `.1`: a form hides it
    /// otherwise, and stores `None` for it.
    pub only_when: Option<(&'static str, &'static [&'static str])>,
}

/// What is wrong with a field of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldProblem {
    /// The `key` of the field.
    pub field: &'static str,
    pub message: String,
}

/// The values of an entry, one for each of [`EntryKind::fields`].
pub type EntryValues = Vec<Option<String>>;

const fn choices<T: Setting>() -> &'static [Choice] {
    match T::KIND {
        OptionKind::Choice(choices) => choices,
        _ => &[],
    }
}

const fn field(
    key: &'static str,
    title: &'static str,
    help: &'static str,
    kind: EntryFieldKind,
) -> EntryField {
    EntryField {
        key,
        title,
        help,
        kind,
        choices: &[],
        default: "",
        empty_label: "",
        only_when: None,
    }
}

const TRIGGER_FIELDS: &[EntryField] = &[
    field(
        "regex",
        "Regular expression",
        "Matched against each line of output, such as error: (.*). The groups are $1, $2 and so on, and $0 is the whole match.",
        EntryFieldKind::Regex,
    ),
    EntryField {
        choices: choices::<TriggerActionName>(),
        default: "highlight",
        ..field(
            "action",
            "Action",
            "What happens to a match.",
            EntryFieldKind::Choice,
        )
    },
    EntryField {
        only_when: Some(("action", &["highlight"])),
        ..field(
            "color",
            "Background colour",
            "The background of the match, such as #5c1f1f or red. Empty: the colour of search matches.",
            EntryFieldKind::Color,
        )
    },
    EntryField {
        only_when: Some(("action", &["highlight"])),
        ..field(
            "text_color",
            "Text colour",
            "The colour of the matched text, such as white. Empty: unchanged.",
            EntryFieldKind::Color,
        )
    },
    EntryField {
        only_when: Some(("action", &["notify", "send_text", "set_user_var"])),
        ..field(
            "text",
            "Text",
            "Notification: the text of the notification (empty: the match). Send text: what is typed into the terminal. Set variable: the value. $0 is the match and $1, $2 its groups. Write \\n for a new line (as Return), \\t for a Tab and \\\\ for a backslash, so hunter2\\n types hunter2 and presses Return.",
            EntryFieldKind::Text,
        )
    },
    EntryField {
        only_when: Some(("action", &["set_user_var"])),
        ..field(
            "var",
            "Variable name",
            "The name of the user variable that gets the text.",
            EntryFieldKind::Text,
        )
    },
    field(
        "instant",
        "Also while a line is printed",
        "Match the line before its end, such as a password prompt that waits for input.",
        EntryFieldKind::Bool,
    ),
    EntryField {
        empty_label: "All profiles",
        ..field(
            "profile",
            "Only in profile",
            "Run the trigger only in terminals that use this profile. All profiles: every terminal.",
            EntryFieldKind::Profile,
        )
    },
];

const LINK_RULE_FIELDS: &[EntryField] = &[
    field(
        "name",
        "Name",
        "A name for the rule, such as jira.",
        EntryFieldKind::Text,
    ),
    field(
        "regex",
        "Regular expression",
        "Text that matches is selected by a double click, such as \\b[A-Z]+-\\d+\\b. The groups are $1, $2 and so on.",
        EntryFieldKind::Regex,
    ),
    field(
        "url",
        "Open this address",
        "Open this address when the match is opened, such as https://jira.example.com/browse/$0 ($0 is the match, $1 its first group). Empty: use the action.",
        EntryFieldKind::Text,
    ),
    EntryField {
        choices: choices::<super::link_rules::LinkActionName>(),
        default: "select",
        ..field(
            "action",
            "Action",
            "What opening the match does when the rule has no address.",
            EntryFieldKind::Choice,
        )
    },
];

const LINK_OPEN_FIELDS: &[EntryField] = &[
    field(
        "name",
        "Name",
        "A name for the rule, such as Work pages. It can be empty.",
        EntryFieldKind::Text,
    ),
    EntryField {
        choices: choices::<LinkKind>(),
        default: "web",
        ..field(
            "kind",
            "Kind of link",
            "Web address: a page that starts with https:// or http://. Image: a picture file, such as PNG or JPEG. File with a line number: a path such as src/main.rs:12. Other file: a file that is none of these.",
            EntryFieldKind::Choice,
        )
    },
    field(
        "pattern",
        "Only links that match",
        "Empty: all links of this kind. * stands for any text. Web address: https://github.com/acme-* matches the pages that start like this, and https://example.com all pages of that site. File or folder: *.md is the name, ~/notes/* the path, and ~/notes/** also matches in the folders below it.",
        EntryFieldKind::Text,
    ),
    EntryField {
        choices: choices::<LinkOpener>(),
        default: "program",
        ..field(
            "open",
            "Open with",
            "Program: starts a program. Program in a new window, tab or split pane: pytty runs it there, for a program of the terminal such as Glow. Editor: the editor of the Links settings. File manager: shows the folder, and selects the file. System default: the application that your system uses.",
            EntryFieldKind::Choice,
        )
    },
    EntryField {
        only_when: Some((
            "open",
            &["program", "window", "tab", "split_right", "split_down"],
        )),
        ..field(
            "program",
            "Program",
            "The program that opens the link, such as firefox, or a command such as glow -p {path}. {url} is the web address, {path} the file, {line} and {column} the place in it. Without {url} or {path}, the link goes at the end.",
            EntryFieldKind::Program,
        )
    },
    EntryField {
        choices: choices::<LinkExit>(),
        default: "close",
        only_when: Some(("open", &["window", "tab", "split_right", "split_down"])),
        ..field(
            "on_exit",
            "When the program ends",
            "Close: closes the pane as close_on_exit says (stays on a quick error). Keep open: keeps the output until Ctrl+D. Start login shell: opens your shell below the output.",
            EntryFieldKind::Choice,
        )
    },
];

const MACHINE_FIELDS: &[EntryField] = &[
    field(
        "name",
        "Name",
        "An SSH host, such as main or user@server.example.com. With a command below, any name.",
        EntryFieldKind::Text,
    ),
    field(
        "transport",
        "Command",
        "The command that connects to tyttyy on the machine, such as koppi connect main. Empty: ssh with the name.",
        EntryFieldKind::Command,
    ),
    field(
        "move_command",
        "Move command",
        "The command of this computer that moves the programs of a tab to the machine and back, such as koppi-sync move. Empty: only tabs with no program can move.",
        EntryFieldKind::Command,
    ),
];

impl EntryKind {
    /// The lists that each frontend edits.
    pub const ALL: [EntryKind; 3] = [EntryKind::Trigger, EntryKind::LinkRule, EntryKind::LinkOpen];

    /// The key of the list in the file, as the keys of [`ConfigError::Invalid`] begin
    /// (`triggers.2.regex`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Trigger => "triggers",
            Self::LinkRule => "links.rules",
            Self::LinkOpen => "links.open",
            Self::Machine => "hosts",
        }
    }

    fn path(self) -> &'static [&'static str] {
        match self {
            Self::Trigger => &["triggers"],
            Self::LinkRule => &["links", "rules"],
            Self::LinkOpen => &["links", "open"],
            Self::Machine => &["hosts"],
        }
    }

    /// The title of the list: "Triggers".
    pub fn title(self) -> &'static str {
        match self {
            Self::Trigger => "Triggers",
            Self::LinkRule => "Link Rules",
            Self::LinkOpen => "Open Links",
            Self::Machine => "Machines",
        }
    }

    /// What the list is, for the top of its page.
    pub fn description(self) -> &'static str {
        match self {
            Self::Trigger => {
                "A trigger watches the output of the terminal for a regular expression. When a line matches, it highlights the match, shows a notification, types text, sets a variable or marks the line. All triggers run, in the order of the list."
            }
            Self::LinkRule => {
                "A link rule teaches pytty a pattern, such as the number of a ticket: double-clicking text that matches selects it, and the rule can open an address. The first rule that matches wins, and your rules come before the built-in ones for web addresses, e-mail addresses and file paths."
            }
            Self::LinkOpen => {
                "A rule selects the program that opens a link. The first rule that matches the link wins. A link without a rule opens as usual: a web address in your browser, a folder in the file manager, an image in its default application, and another file in the editor or its default application."
            }
            Self::Machine => {
                "Other computers that run tyttyy. Each machine has its own spaces in the sidebar, and its terminals continue when pytty quits or the network goes away."
            }
        }
    }

    /// The label of the button that adds an entry: "Add Trigger".
    pub fn add_label(self) -> &'static str {
        match self {
            Self::Trigger => "Add Trigger",
            Self::LinkRule => "Add Link Rule",
            Self::LinkOpen => "Add Rule",
            Self::Machine => "Add Machine",
        }
    }

    /// What an entry is called in a sentence: "trigger".
    pub fn noun(self) -> &'static str {
        match self {
            Self::Trigger => "trigger",
            Self::LinkRule => "link rule",
            Self::LinkOpen => "rule",
            Self::Machine => "machine",
        }
    }

    /// What the list says when it has no entry.
    pub fn empty_text(self) -> &'static str {
        match self {
            Self::Trigger => "No triggers yet.",
            Self::LinkRule => "No link rules yet. The built-in rules still work.",
            Self::LinkOpen => "No rules yet. Each link opens as usual.",
            Self::Machine => "No other machines yet.",
        }
    }

    /// The fields of an entry, in the order to show them.
    pub fn fields(self) -> &'static [EntryField] {
        match self {
            Self::Trigger => TRIGGER_FIELDS,
            Self::LinkRule => LINK_RULE_FIELDS,
            Self::LinkOpen => LINK_OPEN_FIELDS,
            Self::Machine => MACHINE_FIELDS,
        }
    }

    /// An entry of values without a field: what a new entry starts with.
    pub fn empty_values(self) -> EntryValues {
        vec![None; self.fields().len()]
    }

    /// `values` with one value for each field: a shorter row gets `None` at the end, and a
    /// field that `only_when` hides gets `None`.
    fn normalized(self, values: &[Option<String>]) -> EntryValues {
        let fields = self.fields();
        let at = |key: &str| {
            fields
                .iter()
                .position(|f| f.key == key)
                .and_then(|i| values.get(i)?.as_deref())
        };
        fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let hidden = f.only_when.is_some_and(|(key, shown)| {
                    let current = at(key).or_else(|| {
                        fields
                            .iter()
                            .find(|f| f.key == key)
                            .map(|f| f.default)
                            .filter(|d| !d.is_empty())
                    });
                    !current.is_some_and(|v| shown.contains(&v))
                });
                values.get(i).cloned().flatten().filter(|_| !hidden)
            })
            .collect()
    }

    /// The entry as a TOML table, for reading it into its struct.
    fn table(self, values: &[Option<String>]) -> toml::Table {
        let mut table = toml::Table::new();
        for (field, value) in self.fields().iter().zip(self.normalized(values)) {
            let Some(value) = value else { continue };
            let value = match field.kind {
                EntryFieldKind::Bool => toml::Value::Boolean(value == "true"),
                EntryFieldKind::Command => {
                    let words = words_of_line(&value).unwrap_or_default();
                    toml::Value::Array(words.into_iter().map(toml::Value::String).collect())
                }
                _ => toml::Value::String(self.decode(field, value)),
            };
            table.insert(field.key.to_owned(), value);
        }
        table
    }

    /// The choice field with a value that is none of its choices.
    fn wrong_choice(self, values: &[Option<String>]) -> &'static str {
        let wrong = self.fields().iter().zip(values).find(|(field, value)| {
            let known = |value: &String| field.choices.iter().any(|c| c.value == value);
            field.kind == EntryFieldKind::Choice && !value.as_ref().is_none_or(known)
        });
        wrong.map_or("", |(field, _)| field.key)
    }

    /// Whether a form shows and takes `field` with backslash escapes: the text of a trigger
    /// can hold a line break, which a form field cannot type.
    fn escapes(self, field: &EntryField) -> bool {
        self == Self::Trigger && field.key == "text"
    }

    /// The value of `field` in the file as a form shows it: a line break is `\n`, a carriage
    /// return `\r`, a tab `\t` and a backslash `\\`.
    fn encode(self, field: &EntryField, text: &str) -> String {
        if !self.escapes(field) {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out
    }

    /// The value that a form gives back as the file has it: the escapes of `encode` turn
    /// into the characters; another backslash stays as typed.
    fn decode(self, field: &EntryField, text: String) -> String {
        if !self.escapes(field) || !text.contains('\\') {
            return text;
        }
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let escaped = match (c, chars.peek()) {
                ('\\', Some('n')) => '\n',
                ('\\', Some('r')) => '\r',
                ('\\', Some('t')) => '\t',
                ('\\', Some('\\')) => '\\',
                _ => {
                    out.push(c);
                    continue;
                }
            };
            chars.next();
            out.push(escaped);
        }
        out
    }

    /// `text` as a TOML value: a text with a line break, a carriage return or a tab is one
    /// line with escapes (`"hunter2\\n"`), not a multi-line string.
    fn value(self, field: &EntryField, text: String) -> Value {
        if !self.escapes(field) || !text.contains(['\n', '\r', '\t']) {
            return Value::from(text);
        }
        let mut out = String::from("\"");
        for c in text.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out.parse().unwrap_or_else(|_| Value::from(text))
    }

    /// The values of an entry of the file.
    fn values_of(self, table: &toml::Table) -> EntryValues {
        self.fields()
            .iter()
            .map(|field| match table.get(field.key)? {
                // A form that has the default selected gives `None` too.
                toml::Value::String(text)
                    if field.kind == EntryFieldKind::Choice && text == field.default =>
                {
                    None
                }
                toml::Value::String(text) => Some(self.encode(field, text)),
                toml::Value::Boolean(true) => Some("true".to_owned()),
                toml::Value::Array(words) if field.kind == EntryFieldKind::Command => {
                    let words = words.iter().filter_map(toml::Value::as_str);
                    Some(line_of_words(words)).filter(|line| !line.is_empty())
                }
                _ => None,
            })
            .collect()
    }

    /// The fields to write: a value (or `None` to remove the key). A trigger always has its
    /// `action`, and a rule of Open Links its `kind` and `open`.
    fn toml_fields(self, values: &[Option<String>]) -> Vec<(&'static str, Option<Value>)> {
        self.fields()
            .iter()
            .zip(self.normalized(values))
            .map(|(field, value)| {
                let value = match (field.kind, value) {
                    (EntryFieldKind::Choice, None)
                        if self != Self::LinkRule && field.only_when.is_none() =>
                    {
                        Some(Value::from(field.default))
                    }
                    (_, None) => None,
                    (EntryFieldKind::Bool, Some(value)) => {
                        (value == "true").then(|| Value::from(true))
                    }
                    (EntryFieldKind::Command, Some(value)) => words_of_line(&value)
                        .filter(|words| !words.is_empty())
                        .map(|words| Value::Array(words.into_iter().collect())),
                    (_, Some(value)) => Some(self.value(field, self.decode(field, value))),
                };
                (field.key, value)
            })
            .collect()
    }
}

/// What is wrong with regular expression `text`, in words for a person (the text of the
/// problem of a trigger or a link rule): `None` when it is a good one. An empty regex is
/// a problem.
pub fn check_regex(text: &str) -> Option<String> {
    regex_problem(text)
}

impl Config {
    /// The entries of the list, in file order, without the items that pytty skips.
    pub fn entries(&self, kind: EntryKind) -> Vec<EntryValues> {
        fn rows<T: serde::Serialize>(kind: EntryKind, items: &[T]) -> Vec<EntryValues> {
            items
                .iter()
                .map(|item| match toml::Table::try_from(item) {
                    Ok(table) => kind.values_of(&table),
                    Err(_) => kind.empty_values(),
                })
                .collect()
        }
        match kind {
            EntryKind::Trigger => rows(kind, &self.triggers),
            EntryKind::LinkRule => rows(kind, &self.links.rules),
            EntryKind::LinkOpen => rows(kind, &self.links.open),
            EntryKind::Machine => rows(kind, &self.hosts),
        }
    }

    /// What a list shows for an entry: a title and a subtitle ("Highlight" or the address).
    /// A draft gets a title that says that it is new.
    pub fn entry_summary(&self, kind: EntryKind, values: &[Option<String>]) -> (String, String) {
        let values = kind.normalized(values);
        let text = |key: &str| {
            let i = kind.fields().iter().position(|f| f.key == key)?;
            values[i].as_deref().filter(|v| !v.is_empty())
        };
        let label = |key: &str| {
            let f = kind.fields().iter().find(|f| f.key == key)?;
            let value = text(key).unwrap_or(f.default);
            Some(f.choices.iter().find(|c| c.value == value)?.label)
        };
        match kind {
            EntryKind::Trigger => {
                let mut subtitle = label("action").unwrap_or_default().to_owned();
                if let Some(profile) = text("profile") {
                    subtitle.push_str(&format!(", only in {profile}"));
                }
                (text("regex").unwrap_or("New trigger").to_owned(), subtitle)
            }
            EntryKind::LinkRule => {
                let title = text("name").or(text("regex")).unwrap_or("New link rule");
                let subtitle = match text("url") {
                    Some(url) => format!("Opens {url}"),
                    None => label("action").unwrap_or_default().to_owned(),
                };
                (title.to_owned(), subtitle)
            }
            EntryKind::LinkOpen => {
                let what = label("kind").unwrap_or_default();
                let pattern = text("pattern");
                let title = match text("name").or(pattern) {
                    Some(title) => title,
                    None if values.iter().all(Option::is_none) => "New rule",
                    None => what,
                };
                let mut subtitle = what.to_owned();
                if let Some(pattern) = pattern.filter(|pattern| *pattern != title) {
                    subtitle.push_str(&format!(" {pattern}"));
                }
                // "Program", "Program in a new window", "Editor".
                let how = label("open").unwrap_or_default();
                let program = text("program").zip(how.strip_prefix("Program"));
                subtitle.push_str(&match program {
                    Some((command, place)) => {
                        let link_kind = text("kind").and_then(LinkKind::from_value);
                        let program = describe_command(
                            Platform::current(),
                            link_kind.unwrap_or_default(),
                            command,
                        );
                        format!(": {program}{place}")
                    }
                    None => format!(": {how}"),
                });
                (title.to_owned(), subtitle)
            }
            EntryKind::Machine => {
                let name = text("name");
                let subtitle = match (text("transport"), name) {
                    (Some(command), _) => command.to_owned(),
                    (None, Some(name)) => format!("ssh {name}"),
                    (None, None) => String::new(),
                };
                (name.unwrap_or("New machine").to_owned(), subtitle)
            }
        }
    }

    /// What is wrong with an entry that has `values`, as the core would use it: nothing
    /// when the list is empty. A [`ConfigFile`] edit refuses an entry with a problem.
    pub fn check_entry(&self, kind: EntryKind, values: &[Option<String>]) -> Vec<FieldProblem> {
        let table = kind.table(values);
        let problems = match kind {
            EntryKind::Trigger => table.try_into::<TriggerConfig>().map(|trigger| {
                let mut problems = Vec::new();
                compile_one(
                    &trigger,
                    &|name| self.profiles.contains_key(name),
                    &mut problems,
                );
                problems
            }),
            EntryKind::LinkRule => table
                .try_into::<LinkRuleConfig>()
                .map(|rule| check_rule(&rule)),
            EntryKind::LinkOpen => table
                .try_into::<LinkOpenConfig>()
                .map(|rule| check_open_rule(&rule)),
            EntryKind::Machine => table.try_into::<HostConfig>().map(|host| {
                let command = |key| {
                    let at = kind.fields().iter().position(|f| f.key == key);
                    let command = at.and_then(|i| values.get(i)?.as_deref());
                    (key, command.unwrap_or_default())
                };
                check_machine(&host, [command("transport"), command("move_command")])
            }),
        };
        match problems {
            Ok(problems) => problems
                .into_iter()
                .map(|(field, message)| FieldProblem { field, message })
                .collect(),
            // Only a choice can have a value that the struct does not read.
            Err(_) => vec![FieldProblem {
                field: kind.wrong_choice(values),
                message: "This is not a choice of pytty".to_owned(),
            }],
        }
    }

    /// The index in the file of entry `index` of [`Config::entries`].
    fn file_entry(&self, kind: EntryKind, index: usize) -> usize {
        let index = index.to_string();
        let mut path = kind.path().to_vec();
        path.push(&index);
        self.file_keys(&path)
            .last()
            .and_then(|k| k.parse().ok())
            .unwrap_or_default()
    }
}

impl ConfigFile {
    /// Add an entry at the end of the list. The values must have no problem
    /// ([`Config::check_entry`]): the error is a [`ConfigError::Invalid`] with the key
    /// `triggers.<index>.<field>`. Creates the list when the file has none.
    pub fn add_entry(
        &self,
        kind: EntryKind,
        values: &[Option<String>],
    ) -> Result<Config, ConfigError> {
        let config = self.load()?;
        check(&config, kind, config.entries(kind).len(), values)?;
        let fields = kind.toml_fields(values);
        self.edit_document(|doc| edit_list(doc, kind, Op::Add(&fields)))
    }

    /// Replace the fields of entry `index` of [`Config::entries`], keeping the comments
    /// around the values that stay.
    pub fn set_entry(
        &self,
        kind: EntryKind,
        index: usize,
        values: &[Option<String>],
    ) -> Result<Config, ConfigError> {
        let config = self.load()?;
        let at = existing(&config, kind, index)?;
        check(&config, kind, index, values)?;
        let fields = kind.toml_fields(values);
        self.edit_document(|doc| edit_list(doc, kind, Op::Set(at, &fields)))
    }

    /// Remove entry `index`. The comments above it stay in the file.
    pub fn delete_entry(&self, kind: EntryKind, index: usize) -> Result<Config, ConfigError> {
        let config = self.load()?;
        let at = existing(&config, kind, index)?;
        self.edit_document(|doc| edit_list(doc, kind, Op::Remove(at)))
    }

    /// Move entry `from` so that it has the index `to` (the entries between move by one);
    /// its comments go with it.
    pub fn move_entry(
        &self,
        kind: EntryKind,
        from: usize,
        to: usize,
    ) -> Result<Config, ConfigError> {
        let config = self.load()?;
        let (from, to) = (existing(&config, kind, from)?, existing(&config, kind, to)?);
        self.edit_document(|doc| {
            let steps: Vec<usize> = if from < to {
                (from..to).collect()
            } else {
                (to..from).rev().collect()
            };
            for step in steps {
                edit_list(doc, kind, Op::Swap(step))?;
            }
            Ok(())
        })
    }
}

/// What is wrong with a machine whose form has the command lines `commands`, with their keys.
fn check_machine(
    host: &HostConfig,
    commands: [(&'static str, &str); 2],
) -> Vec<(&'static str, String)> {
    let mut problems = Vec::new();
    match host.name.trim() {
        "" => problems.push(("name", "The machine needs a name".to_owned())),
        "local" => problems.push(("name", "This name is for this computer".to_owned())),
        // `ssh` reads a name such as `-oProxyCommand=...` as an option.
        name if name.starts_with('-') => {
            problems.push(("name", "A name does not start with -".to_owned()));
        }
        _ => {}
    }
    for (key, command) in commands {
        if !command.trim().is_empty() && words_of_line(command).is_none() {
            problems.push((key, "A quote in this command does not end".to_owned()));
        }
    }
    problems
}

fn invalid(key: String, message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        key,
        message: message.into(),
    }
}

/// The file index of entry `index`, or the error for an index that is out of the list.
fn existing(config: &Config, kind: EntryKind, index: usize) -> Result<usize, ConfigError> {
    if index >= config.entries(kind).len() {
        return Err(invalid(
            kind.key().to_owned(),
            format!("there is no {} {}", kind.noun(), index + 1),
        ));
    }
    Ok(config.file_entry(kind, index))
}

fn check(
    config: &Config,
    kind: EntryKind,
    index: usize,
    values: &[Option<String>],
) -> Result<(), ConfigError> {
    match config.check_entry(kind, values).into_iter().next() {
        Some(FieldProblem { field, message }) => {
            Err(invalid(format!("{}.{index}.{field}", kind.key()), message))
        }
        None => Ok(()),
    }
}

/// An edit of the list in the file. The indexes are those of the file.
enum Op<'a> {
    Add(&'a [(&'static str, Option<Value>)]),
    Set(usize, &'a [(&'static str, Option<Value>)]),
    Remove(usize),
    /// Exchange entry `n` and entry `n + 1`.
    Swap(usize),
}

/// Set (or remove) the `fields` in `table`; a replaced value keeps its comments.
fn set_fields(table: &mut dyn TableLike, fields: &[(&'static str, Option<Value>)]) {
    for (key, value) in fields {
        match value {
            None => {
                table.remove(key);
            }
            Some(value) => {
                let mut value = value.clone();
                if let Some(Item::Value(old)) = table.get_mut(key) {
                    *value.decor_mut() = old.decor().clone();
                    *old = value;
                } else {
                    table.insert(key, Item::Value(value));
                }
            }
        }
    }
}

fn not_a_list(kind: EntryKind) -> ConfigError {
    invalid(
        kind.key().to_owned(),
        "the file writes this list in a form that pytty cannot change",
    )
}

fn no_entry(kind: EntryKind, index: usize) -> ConfigError {
    invalid(
        kind.key().to_owned(),
        format!("there is no {} {}", kind.noun(), index + 1),
    )
}

/// Apply `op` to the list of `kind` in `doc`: `[[triggers]]` or `triggers = [{ ... }]`.
fn edit_list(doc: &mut DocumentMut, kind: EntryKind, op: Op) -> Result<(), ConfigError> {
    let (leaf, parents) = kind.path().split_last().expect("a path has a key");
    let mut parent: &mut dyn TableLike = doc.as_table_mut();
    for name in parents {
        match parent.get_mut(name) {
            Some(item) => {
                parent = item.as_table_like_mut().ok_or_else(|| not_a_list(kind))?;
            }
            None => {
                return match op {
                    Op::Add(fields) => add_list(doc, kind, fields),
                    Op::Set(i, _) | Op::Remove(i) | Op::Swap(i) => Err(no_entry(kind, i)),
                };
            }
        }
    }
    let moved = match parent.get_mut(leaf) {
        Some(Item::ArrayOfTables(array)) => edit_tables(array, kind, op)?,
        Some(Item::Value(Value::Array(array))) => {
            edit_inline(array, kind, op)?;
            None
        }
        Some(_) => return Err(not_a_list(kind)),
        None => {
            return match op {
                Op::Add(fields) => add_list(doc, kind, fields),
                Op::Set(i, _) | Op::Remove(i) | Op::Swap(i) => Err(no_entry(kind, i)),
            };
        }
    };
    if let Some((position, comments)) = moved {
        keep_comments(doc, position, &comments);
    }
    Ok(())
}

/// Edit the items of `[[...]]`. Returns the position and the comments of a removed item.
fn edit_tables(
    array: &mut ArrayOfTables,
    kind: EntryKind,
    op: Op,
) -> Result<Option<(isize, String)>, ConfigError> {
    match op {
        Op::Add(fields) => {
            let mut table = Table::new();
            set_fields(&mut table, fields);
            // The table goes after the last one of the list. The same position keeps the
            // tables that follow it in the file after it: toml_edit prints in the order of
            // the positions, and the stable sort keeps the order of the list.
            table.set_position(array.iter().filter_map(Table::position).max());
            table.decor_mut().set_prefix("\n");
            array.push(table);
        }
        Op::Set(i, fields) => {
            let table = array.get_mut(i).ok_or_else(|| no_entry(kind, i))?;
            set_fields(table, fields);
        }
        Op::Remove(i) => {
            let table = array.get(i).ok_or_else(|| no_entry(kind, i))?;
            let kept = table.position().zip(comment_lines(table.decor()));
            array.remove(i);
            return Ok(kept);
        }
        Op::Swap(i) => {
            let get = |array: &ArrayOfTables, i: usize| {
                array.get(i).cloned().ok_or_else(|| no_entry(kind, i))
            };
            let (mut a, mut b) = (get(array, i)?, get(array, i + 1)?);
            // A table prints at its position: the entries change places.
            let positions = (a.position(), b.position());
            a.set_position(positions.1);
            b.set_position(positions.0);
            if let Some(slot) = array.get_mut(i) {
                *slot = b;
            }
            if let Some(slot) = array.get_mut(i + 1) {
                *slot = a;
            }
        }
    }
    Ok(None)
}

/// Edit the items of `[{ ... }, ...]`.
fn edit_inline(array: &mut Array, kind: EntryKind, op: Op) -> Result<(), ConfigError> {
    match op {
        Op::Add(fields) => {
            let mut table = InlineTable::new();
            set_fields(&mut table, fields);
            array.push(table);
        }
        Op::Set(i, fields) => {
            let table = array
                .get_mut(i)
                .and_then(Value::as_inline_table_mut)
                .ok_or_else(|| no_entry(kind, i))?;
            set_fields(table, fields);
        }
        Op::Remove(i) => {
            if i >= array.len() {
                return Err(no_entry(kind, i));
            }
            array.remove(i);
        }
        Op::Swap(i) => {
            if i + 1 >= array.len() {
                return Err(no_entry(kind, i + 1));
            }
            let next = array.remove(i + 1);
            array.insert(i, next);
        }
    }
    Ok(())
}

/// Create the list with one entry, after the last table of the file; when that is the end
/// of the file, below the comments that end it (they belong to the table above).
fn add_list(
    doc: &mut DocumentMut,
    kind: EntryKind,
    fields: &[(&'static str, Option<Value>)],
) -> Result<(), ConfigError> {
    let mut table = Table::new();
    set_fields(&mut table, fields);
    let position = last_position(doc.as_table()).map_or(0, |last| last + 1);
    table.set_position(Some(position));
    let trailing = doc.trailing().as_str().unwrap_or_default().to_owned();
    if trailing.contains('#') {
        table.decor_mut().set_prefix(format!("{trailing}\n"));
        doc.set_trailing("");
    } else if !doc.to_string().trim().is_empty() {
        table.decor_mut().set_prefix("\n");
    }
    let mut array = ArrayOfTables::new();
    array.push(table);
    let (leaf, parents) = kind.path().split_last().expect("a path has a key");
    let mut parent: &mut dyn TableLike = doc.as_table_mut();
    for name in parents {
        if parent.get(name).is_none() {
            let mut implicit = Table::new();
            implicit.set_implicit(true);
            parent.insert(name, Item::Table(implicit));
        }
        parent = parent
            .get_mut(name)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| not_a_list(kind))?;
    }
    parent.insert(leaf, Item::ArrayOfTables(array));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn temp_file(name: &str, text: &str) -> (PathBuf, ConfigFile) {
        let dir = std::env::temp_dir().join(format!("pytty-entries-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        (dir, ConfigFile::new(path))
    }

    fn text_of(file: &ConfigFile) -> String {
        std::fs::read_to_string(file.path()).unwrap()
    }

    /// An entry from `(key, value)` pairs.
    fn entry(kind: EntryKind, pairs: &[(&str, &str)]) -> EntryValues {
        let mut values = kind.empty_values();
        for (key, value) in pairs {
            let i = kind.fields().iter().position(|f| f.key == *key).unwrap();
            values[i] = Some((*value).to_owned());
        }
        values
    }

    fn before(text: &str, first: &str, second: &str) -> bool {
        matches!((text.find(first), text.find(second)), (Some(a), Some(b)) if a < b)
    }

    const TRIGGERS: &str = r##"# My config
[font]
size = 14

# first
[[triggers]]
regex = 'error'
action = "mark" # keep this

# second
[[triggers]]
regex = 'warn'
action = "notify"
text = "$0"

[keybindings]
# a comment that ends the file
"##;

    #[test]
    fn a_machine_has_its_command_as_a_line_of_words() {
        let kind = EntryKind::Machine;
        let text = "# mine\n[[hosts]]\nname = \"main\"\ntransport = [\"koppi\", \"connect\", \"my box\"] # vpn\nudp = false\n";
        let (dir, file) = temp_file("machine", text);
        let config = file.load().unwrap();
        let main = entry(
            kind,
            &[("name", "main"), ("transport", "koppi connect 'my box'")],
        );
        assert_eq!(config.entries(kind), std::slice::from_ref(&main));
        assert_eq!(
            config.entry_summary(kind, &main),
            ("main".to_owned(), "koppi connect 'my box'".to_owned())
        );
        // The same values change nothing, and a new command keeps the other keys.
        file.set_entry(kind, 0, &main).unwrap();
        assert_eq!(text_of(&file), text);
        let other = entry(kind, &[("name", "main"), ("transport", "ssh -p 22 main")]);
        let config = file.set_entry(kind, 0, &other).unwrap();
        assert_eq!(
            config.hosts[0].transport_command(),
            ["ssh", "-p", "22", "main"]
        );
        assert!(!config.hosts[0].udp);
        assert!(text_of(&file).starts_with("# mine\n"));

        let config = file
            .add_entry(kind, &entry(kind, &[("name", "u@far")]))
            .unwrap();
        assert_eq!(config.hosts[1].transport, None);
        assert_eq!(config.hosts[1].transport_command()[..2], ["ssh", "u@far"]);
        assert_eq!(
            config.entry_summary(kind, &config.entries(kind)[1]).1,
            "ssh u@far"
        );

        let problem = |pairs: &[(&str, &str)]| {
            let problems = config.check_entry(kind, &entry(kind, pairs));
            problems.first().map(|p| p.field)
        };
        assert_eq!(problem(&[]), Some("name"));
        assert_eq!(problem(&[("name", "local")]), Some("name"));
        assert_eq!(problem(&[("name", "-oProxyCommand=x")]), Some("name"));
        let open_quote = [("name", "a"), ("transport", "ssh 'a")];
        assert_eq!(problem(&open_quote), Some("transport"));
        let open_quote = [("name", "a"), ("move_command", "x 'a")];
        assert_eq!(problem(&open_quote), Some("move_command"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_the_fields_and_entries() {
        let (dir, file) = temp_file("list", TRIGGERS);
        let config = file.load().unwrap();
        let keys: Vec<&str> = EntryKind::Trigger.fields().iter().map(|f| f.key).collect();
        assert_eq!(
            keys,
            [
                "regex",
                "action",
                "color",
                "text_color",
                "text",
                "var",
                "instant",
                "profile"
            ]
        );
        let action = &EntryKind::Trigger.fields()[1];
        assert_eq!(action.choices.len(), 5);
        assert_eq!(action.choices[0].value, "highlight");
        let entries = config.entries(EntryKind::Trigger);
        assert_eq!(
            entries[1],
            entry(
                EntryKind::Trigger,
                &[("regex", "warn"), ("action", "notify"), ("text", "$0")]
            )
        );
        assert_eq!(
            config.entry_summary(EntryKind::Trigger, &entries[0]),
            ("error".into(), "Mark the line".into())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn checks_a_draft() {
        let config = Config::default();
        let check = |pairs: &[(&str, &str)]| {
            config
                .check_entry(EntryKind::Trigger, &entry(EntryKind::Trigger, pairs))
                .into_iter()
                .map(|p| (p.field, p.message))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            check(&[("regex", "")]),
            [("regex", "The regex is empty".to_owned())]
        );
        assert_eq!(
            check(&[("regex", "(")]),
            [("regex", "Invalid regex: unclosed group".to_owned())]
        );
        assert!(
            check(&[("regex", "x")]).is_empty(),
            "highlight is the default"
        );
        assert_eq!(
            check(&[("regex", "x"), ("action", "send_text")])[0].0,
            "action"
        );
        assert_eq!(check(&[("regex", "x"), ("color", "nope")])[0].0, "color");
        assert_eq!(
            check(&[("regex", "x"), ("profile", "none")])[0].0,
            "profile"
        );
        assert!(
            check(&[("regex", "x"), ("action", "mark"), ("color", "red")]).is_empty(),
            "a field that the action does not use is hidden, so it is not a problem"
        );
        assert_eq!(check_regex("a+"), None);
        let both = config.check_entry(
            EntryKind::LinkRule,
            &entry(
                EntryKind::LinkRule,
                &[("regex", "x"), ("url", "https://x"), ("action", "file")],
            ),
        );
        assert_eq!(both[0].field, "action");
    }

    #[test]
    fn edits_keep_comments_and_the_rest_of_the_file() {
        let (dir, file) = temp_file("edit", TRIGGERS);
        let kind = EntryKind::Trigger;
        // Add: after the last trigger, before `[keybindings]`.
        let new = entry(
            kind,
            &[
                ("regex", "fatal"),
                ("action", "highlight"),
                ("color", "red"),
            ],
        );
        let config = file.add_entry(kind, &new).unwrap();
        assert_eq!(config.triggers.len(), 3);
        assert_eq!(config.triggers[2].regex, "fatal");
        let text = text_of(&file);
        assert!(
            before(&text, "regex = 'warn'", "regex = \"fatal\""),
            "{text}"
        );
        assert!(
            before(&text, "regex = \"fatal\"", "[keybindings]"),
            "{text}"
        );
        // Change: the comment after a value stays.
        let changed = entry(kind, &[("regex", "error:"), ("action", "mark")]);
        let config = file.set_entry(kind, 0, &changed).unwrap();
        assert_eq!(config.triggers[0].regex, "error:");
        let text = text_of(&file);
        assert!(text.contains("action = \"mark\" # keep this"), "{text}");
        assert!(
            text.contains("# first\n[[triggers]]\nregex = \"error:\""),
            "{text}"
        );
        // Reorder: the comment goes with its trigger.
        let config = file.move_entry(kind, 0, 2).unwrap();
        let order: Vec<&str> = config.triggers.iter().map(|t| t.regex.as_str()).collect();
        assert_eq!(order, ["warn", "fatal", "error:"]);
        let text = text_of(&file);
        assert!(before(&text, "# second", "regex = 'warn'"), "{text}");
        assert!(before(&text, "# first", "regex = \"error:\""), "{text}");
        assert!(
            before(&text, "regex = \"error:\"", "[keybindings]"),
            "{text}"
        );
        let config = file.move_entry(kind, 2, 0).unwrap();
        assert_eq!(config.triggers[0].regex, "error:");
        // Delete: its comment stays.
        let config = file.delete_entry(kind, 0).unwrap();
        assert_eq!(config.triggers.len(), 2);
        let text = text_of(&file);
        assert!(text.contains("# first"), "{text}");
        assert!(text.contains("# My config") && text.contains("size = 14"));
        assert!(text.contains("# a comment that ends the file"));
        assert!(file.delete_entry(kind, 2).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refuses_an_entry_with_a_problem() {
        let (dir, file) = temp_file("refuse", "");
        let kind = EntryKind::Trigger;
        let err = file
            .add_entry(kind, &entry(kind, &[("regex", "(")]))
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "triggers.0.regex: Invalid regex: unclosed group"
        );
        assert_eq!(text_of(&file), "", "nothing is written");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn creates_the_lists_and_edits_inline_ones() {
        let kind = EntryKind::LinkRule;
        let (dir, file) = temp_file("create", "[font]\nsize = 14\n");
        let jira = entry(
            kind,
            &[
                ("name", "jira"),
                ("regex", r"\b[A-Z]+-\d+\b"),
                ("url", "https://j/$0"),
            ],
        );
        let config = file.add_entry(kind, &jira).unwrap();
        assert_eq!(config.links.rules[0].name, "jira");
        let text = text_of(&file);
        assert!(text.contains("[[links.rules]]\nname = \"jira\""), "{text}");
        assert!(text.starts_with("[font]\nsize = 14\n"));
        let second = entry(kind, &[("name", "b"), ("regex", "b"), ("action", "url")]);
        file.add_entry(kind, &second).unwrap();
        let config = file.move_entry(kind, 1, 0).unwrap();
        assert_eq!(config.links.rules[0].name, "b");
        let _ = std::fs::remove_dir_all(dir);

        let (dir, file) = temp_file(
            "inline",
            "triggers = [{ regex = 'a', action = \"mark\" }, { regex = 'b', action = \"mark\" }]\n",
        );
        let t = EntryKind::Trigger;
        file.add_entry(t, &entry(t, &[("regex", "c"), ("action", "mark")]))
            .unwrap();
        let changed = entry(
            t,
            &[("regex", "a2"), ("action", "mark"), ("instant", "true")],
        );
        file.set_entry(t, 0, &changed).unwrap();
        file.move_entry(t, 2, 1).unwrap();
        let config = file.delete_entry(t, 0).unwrap();
        let order: Vec<&str> = config.triggers.iter().map(|t| t.regex.as_str()).collect();
        assert_eq!(order, ["c", "b"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn indexes_skip_the_items_that_pytty_ignores() {
        // The middle trigger has an unknown key: pytty skips it, and the editor lists two.
        let (dir, file) = temp_file(
            "skipped",
            "[[triggers]]\nregex = 'a'\naction = \"mark\"\n\n[[triggers]]\nregex = 'x'\nbogus = 1\n\n[[triggers]]\nregex = 'c'\naction = \"mark\"\n",
        );
        let kind = EntryKind::Trigger;
        assert_eq!(file.load().unwrap().entries(kind).len(), 2);
        let changed = entry(kind, &[("regex", "c2"), ("action", "mark")]);
        file.set_entry(kind, 1, &changed).unwrap();
        let text = text_of(&file);
        assert!(
            text.contains("bogus = 1") && text.contains("regex = \"c2\""),
            "{text}"
        );
        assert!(text.contains("regex = 'a'"), "{text}");
        let config = file.move_entry(kind, 1, 0).unwrap();
        assert_eq!(config.triggers[0].regex, "c2");
        assert!(text_of(&file).contains("bogus = 1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn moves_an_entry_that_was_just_added() {
        let (dir, file) = temp_file(
            "after-add",
            "# errors\n[[triggers]]\nregex = 'a'\naction = \"mark\"\n\n[[triggers]]\nregex = 'b'\naction = \"mark\"\ninstant = true\n\n[[links.rules]]\nname = \"j\"\nregex = \"x\"\n",
        );
        let kind = EntryKind::Trigger;
        let c = entry(kind, &[("regex", "c"), ("action", "mark")]);
        file.add_entry(kind, &c).unwrap();
        for (from, to) in [(2, 1), (1, 0)] {
            let config = file.move_entry(kind, from, to).unwrap();
            let order: Vec<&str> = config.triggers.iter().map(|t| t.regex.as_str()).collect();
            assert_eq!(order.len(), 3, "{order:?}\n{}", text_of(&file));
        }
        let config = file.load().unwrap();
        let order: Vec<&str> = config.triggers.iter().map(|t| t.regex.as_str()).collect();
        assert_eq!(order, ["c", "a", "b"], "{}", text_of(&file));
        assert_eq!(config.links.rules.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_text_of_a_trigger_has_backslash_escapes() {
        let (dir, file) = temp_file("escapes", "");
        let kind = EntryKind::Trigger;
        for (shown, in_file) in [
            (r"hunter2\n", r#"text = "hunter2\n""#),
            (r"C:\\dir \t$1", r#"text = "C:\\dir \t$1""#),
            (r"a\\x", "text = 'a\\x'"),
            ("$1", r#"text = "$1""#),
        ] {
            let values = entry(
                kind,
                &[("regex", "x"), ("action", "send_text"), ("text", shown)],
            );
            let config = file.add_entry(kind, &values).unwrap();
            let text = text_of(&file);
            assert!(text.contains(in_file), "{shown}: {text}");
            let last = config.entries(kind).pop().unwrap();
            assert_eq!(last[4].as_deref(), Some(shown), "{text}");
            file.delete_entry(kind, config.triggers.len() - 1).unwrap();
        }
        let values = entry(
            kind,
            &[
                ("regex", "x"),
                ("action", "send_text"),
                ("text", r"hunter2\n"),
            ],
        );
        let config = file.add_entry(kind, &values).unwrap();
        assert_eq!(
            config.triggers[0].text.as_deref(),
            Some("hunter2\n"),
            "the trigger gets a real newline"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_choice_that_is_the_default_has_no_value() {
        // As a form gives it back, so that an unchanged entry equals the saved one.
        let (dir, file) = temp_file(
            "default-choice",
            "[[triggers]]\nregex = 'a'\naction = \"highlight\"\n",
        );
        let kind = EntryKind::Trigger;
        let entries = file.load().unwrap().entries(kind);
        assert_eq!(entries, [entry(kind, &[("regex", "a")])]);
        file.set_entry(kind, 0, &entries[0]).unwrap();
        assert!(text_of(&file).contains("action = \"highlight\""));
        let _ = std::fs::remove_dir_all(dir);
    }

    const OPEN_RULES: &str = r##"# My config
[links]
editor = "code {path}" # my editor

# company pages
[[links.open]]
name = "AMD GitHub"
kind = "web"
pattern = "https://github.com/AMD-*" # with the page of the organization
open = "program"
program = "microsoft-edge {url}"

# notes
[[links.open]]
kind = "file"
pattern = "*.md"
open = "window"
program = "glow -p {path}"

[keybindings]
# a comment that ends the file
"##;

    #[test]
    fn lists_the_rules_of_open_links() {
        let (dir, file) = temp_file("open-list", OPEN_RULES);
        let kind = EntryKind::LinkOpen;
        assert_eq!((kind.key(), kind.title()), ("links.open", "Open Links"));
        let keys: Vec<&str> = kind.fields().iter().map(|f| f.key).collect();
        assert_eq!(
            keys,
            ["name", "kind", "pattern", "open", "program", "on_exit"]
        );
        for field in kind.fields() {
            assert!(!field.title.is_empty() && !field.help.is_empty());
            let choices: Vec<&str> = field.choices.iter().map(|c| c.value).collect();
            let expected: &[&str] = match field.key {
                "kind" => &["web", "folder", "image", "file_line", "executable", "file"],
                "open" => &[
                    "program",
                    "window",
                    "tab",
                    "split_right",
                    "split_down",
                    "editor",
                    "file_manager",
                    "system",
                ],
                "on_exit" => &["close", "stay", "shell"],
                _ => &[],
            };
            assert_eq!(choices, expected);
        }
        let program = &kind.fields()[4];
        assert_eq!(program.kind, EntryFieldKind::Program);
        assert_eq!(
            program.only_when,
            Some((
                "open",
                &["program", "window", "tab", "split_right", "split_down"][..]
            ))
        );
        let on_exit = &kind.fields()[5];
        assert_eq!(on_exit.kind, EntryFieldKind::Choice);
        assert_eq!(
            on_exit.only_when,
            Some(("open", &["window", "tab", "split_right", "split_down"][..]))
        );

        let config = file.load().unwrap();
        let entries = config.entries(kind);
        assert_eq!(
            entries,
            [
                entry(
                    kind,
                    &[
                        ("name", "AMD GitHub"),
                        ("pattern", "https://github.com/AMD-*"),
                        ("program", "microsoft-edge {url}"),
                    ]
                ),
                entry(
                    kind,
                    &[
                        ("kind", "file"),
                        ("pattern", "*.md"),
                        ("open", "window"),
                        ("program", "glow -p {path}"),
                    ]
                ),
            ]
        );
        let summary = |values: &EntryValues| config.entry_summary(kind, values);
        let (title, subtitle) = summary(&entries[0]);
        assert_eq!(title, "AMD GitHub");
        // The command of the file is the one of Linux.
        let edge = if cfg!(any(windows, target_os = "macos")) {
            "microsoft-edge"
        } else {
            "Microsoft Edge"
        };
        assert_eq!(
            subtitle,
            format!("Web address https://github.com/AMD-*: {edge}")
        );
        assert_eq!(
            summary(&entries[1]),
            (
                "*.md".into(),
                "Other file: Glow (Markdown) in a new window".into()
            )
        );
        assert_eq!(
            summary(&entry(kind, &[("kind", "image"), ("open", "system")])),
            ("Image".into(), "Image: System default".into())
        );
        let subtitle = |open: &str, program: &str| {
            let pairs = [("kind", "file"), ("open", open), ("program", program)];
            let pairs = if program.is_empty() {
                &pairs[..2]
            } else {
                &pairs[..]
            };
            summary(&entry(kind, pairs)).1
        };
        for (open, program, expected) in [
            ("program", "viewer {path}", "Other file: viewer"),
            (
                "window",
                "viewer -x {path}",
                "Other file: viewer -x in a new window",
            ),
            (
                "tab",
                "glow -p {path}",
                "Other file: Glow (Markdown) in a new tab",
            ),
            (
                "split_right",
                "glow -p {path}",
                "Other file: Glow (Markdown) in a pane to the right",
            ),
            (
                "split_down",
                "bash {path}",
                "Other file: bash in a pane below",
            ),
            ("tab", "", "Other file: Program in a new tab"),
            ("editor", "", "Other file: Editor"),
            ("file_manager", "", "Other file: File manager"),
            ("system", "", "Other file: System default"),
        ] {
            assert_eq!(subtitle(open, program), expected);
        }
        assert_eq!(
            summary(&kind.empty_values()),
            ("New rule".into(), "Web address: Program".into())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn checks_a_draft_of_a_rule_of_open_links() {
        let config = Config::default();
        let kind = EntryKind::LinkOpen;
        let check = |pairs: &[(&str, &str)]| {
            config
                .check_entry(kind, &entry(kind, pairs))
                .into_iter()
                .map(|p| (p.field, p.message))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            check(&[]),
            [(
                "program",
                "Select the program that opens these links".to_owned()
            )]
        );
        assert_eq!(check(&[("program", "firefox")]), []);
        assert_eq!(check(&[("open", "system")]), []);
        assert_eq!(
            check(&[("open", "system"), ("program", "firefox")]),
            [],
            "a hidden program is not a problem"
        );
        assert_eq!(
            check(&[("pattern", "["), ("program", "'x")])
                .iter()
                .map(|(field, _)| *field)
                .collect::<Vec<_>>(),
            ["pattern", "program"]
        );
        assert_eq!(check(&[("open", "editor")])[0].0, "open");
        assert_eq!(
            check(&[("kind", "page"), ("program", "x")]),
            [("kind", "This is not a choice of pytty".to_owned())]
        );
        assert_eq!(
            check(&[("open", "browser")]),
            [("open", "This is not a choice of pytty".to_owned())]
        );
    }

    #[test]
    fn edits_of_open_links_keep_comments_and_the_rest_of_the_file() {
        let (dir, file) = temp_file("open-edit", OPEN_RULES);
        let kind = EntryKind::LinkOpen;
        let names = |config: &Config| -> Vec<String> {
            config
                .links
                .open
                .iter()
                .map(|rule| rule.program.clone().unwrap_or_default())
                .collect()
        };
        // Add: after the last rule, before `[keybindings]`, with the choices that are defaults.
        let new = entry(kind, &[("program", "firefox")]);
        let config = file.add_entry(kind, &new).unwrap();
        assert_eq!(
            names(&config),
            ["microsoft-edge {url}", "glow -p {path}", "firefox"]
        );
        let text = text_of(&file);
        assert!(
            text.contains(
                "\n[[links.open]]\nkind = \"web\"\nopen = \"program\"\nprogram = \"firefox\"\n"
            ),
            "{text}"
        );
        assert!(
            before(&text, "program = \"firefox\"", "[keybindings]"),
            "{text}"
        );
        // Change: the comment after a value stays, and a field that goes is removed.
        let changed = entry(
            kind,
            &[
                ("pattern", "https://github.com/AMD-AGI/*"),
                ("open", "system"),
            ],
        );
        let config = file.set_entry(kind, 0, &changed).unwrap();
        assert_eq!(names(&config)[0], "");
        let text = text_of(&file);
        assert!(
            text.contains(
                "# company pages\n[[links.open]]\nkind = \"web\"\npattern = \"https://github.com/AMD-AGI/*\" # with the page of the organization\nopen = \"system\"\n\n"
            ),
            "{text}"
        );
        // Move: the comment goes with its rule.
        let config = file.move_entry(kind, 1, 0).unwrap();
        assert_eq!(names(&config), ["glow -p {path}", "", "firefox"]);
        let text = text_of(&file);
        assert!(before(&text, "# notes", "*.md"), "{text}");
        assert!(before(&text, "*.md", "# company pages"), "{text}");
        assert!(before(&text, "# company pages", "AMD-AGI"), "{text}");
        // Delete: its comment stays.
        let config = file.delete_entry(kind, 0).unwrap();
        assert_eq!(names(&config), ["", "firefox"]);
        let text = text_of(&file);
        assert!(text.contains("# notes") && !text.contains("glow"), "{text}");
        assert!(text.contains("# My config"), "{text}");
        assert!(text.contains("editor = \"code {path}\" # my editor"));
        assert!(text.contains("# a comment that ends the file"));
        // A bad draft is refused, with the key of its field.
        let err = file
            .add_entry(kind, &entry(kind, &[("pattern", "["), ("program", "x")]))
            .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("links.open.2.pattern: Invalid pattern"),
            "{err}"
        );
        assert_eq!(text_of(&file), text, "nothing is written");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn creates_the_list_of_open_links() {
        let kind = EntryKind::LinkOpen;
        let image = entry(kind, &[("kind", "image"), ("program", "eog {path}")]);
        for text in [
            "",
            "[links]\neditor = \"vim\" # mine\n",
            "[font]\nsize = 14\n",
        ] {
            let (dir, file) = temp_file("open-create", text);
            let config = file.add_entry(kind, &image).unwrap();
            assert_eq!(config.links.open.len(), 1, "{text}");
            assert_eq!(config.diagnostics(crate::Platform::current()), []);
            let written = text_of(&file);
            assert!(written.starts_with(text), "{written}");
            assert!(
                written.contains("[[links.open]]\nkind = \"image\"\n"),
                "{written}"
            );
            let _ = std::fs::remove_dir_all(dir);
        }

        let (dir, file) = temp_file("open-create-split", "");
        let split = entry(
            kind,
            &[
                ("kind", "file"),
                ("pattern", "/tmp/*.sh"),
                ("open", "split_down"),
                ("program", "bash {path}"),
                ("on_exit", "shell"),
            ],
        );
        let config = file.add_entry(kind, &split).unwrap();
        assert_eq!(
            config.entries(kind),
            [entry(
                kind,
                &[
                    ("kind", "file"),
                    ("pattern", "/tmp/*.sh"),
                    ("open", "split_down"),
                    ("program", "bash {path}"),
                    ("on_exit", "shell"),
                ]
            )]
        );
        let written = text_of(&file);
        assert!(
            written.contains(
                "open = \"split_down\"\nprogram = \"bash {path}\"\non_exit = \"shell\"\n"
            ),
            "{written}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_profile_field_names_no_profile() {
        let fields = EntryKind::Trigger.fields();
        let profile = fields.iter().find(|f| f.kind == EntryFieldKind::Profile);
        assert_eq!(profile.map(|f| f.empty_label), Some("All profiles"));
    }
}
