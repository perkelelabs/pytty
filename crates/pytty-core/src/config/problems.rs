//! What the frontends show for each config problem, and what the user can do about it without
//! an edit of the file: the lines of the config problem banner and of the problem list of the
//! settings window, and the fix of an entry that pytty skips (ADR 0004), which removes the
//! entry from the file. The rule of which problem gets which fix, and with which words, is
//! here, so that every frontend shows the same; `Workspace::config_problems` gives the list
//! and `Workspace::fix_config_problem` applies a fix.

use toml::Value;

use super::ConfigDiagnostic;
use super::diagnostic::dotted_key;

/// One config problem: a line of the banner and of the problem list of the settings window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigProblem {
    /// The problem and its place in the file.
    pub diagnostic: ConfigDiagnostic,
    /// What the settings window can do about the problem: only for an entry that pytty
    /// skips ([`crate::Config::load_problems`]).
    pub fix: Option<ProblemFix>,
    /// The key of the option that the problem is about (`font.size`, `terminal.env`,
    /// `profiles.work.font_size`), when there is one: the problem list leads to its row.
    pub option: Option<String>,
}

impl ConfigProblem {
    /// The line of the banner, `path:line:column: message`. It is also the identity of the
    /// problem for the C ABI.
    pub fn text(&self) -> String {
        self.diagnostic.to_string()
    }

    /// The problem in the problem list: the words of the banner, with a capital letter.
    pub fn title(&self) -> String {
        capitalized(&self.diagnostic.message)
    }

    /// The line below the title in the problem list: where the problem is and, for a problem
    /// with a fix, what the fix removes (`Line 5: size = 40`).
    pub fn subtitle(&self) -> Option<String> {
        let line = self.diagnostic.line.map(|line| format!("Line {line}"));
        let target = self.fix.as_ref().map(|fix| fix.target.clone());
        match (line, target) {
            (Some(line), Some(target)) => Some(format!("{line}: {target}")),
            (line, target) => line.or(target),
        }
    }
}

/// What a button in the banner or in the problem list removes from the config file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemFix {
    /// The label of the button: "Remove", or for the value of an option the words of the
    /// reset button of its row ("Reset to the Default", "Reset to the General Setting").
    pub label: &'static str,
    /// What the button removes, for its tooltip: ``Remove `size = 40` from [hotkey]``.
    pub description: String,
    /// What goes, short, for the problem list: `` `size = 40` ``, `[fonts] (2 settings)`.
    pub target: String,
    /// Settings that have no fault go too (a section, an item of a list): ask first with
    /// these words. `None` when only the faulty entry goes.
    pub confirm: Option<FixConfirmation>,
    pub(crate) change: FixChange,
}

/// What a fix writes to the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FixChange {
    /// Remove an entry that pytty skips.
    Remove(Removal),
    /// Set `[keys] prefix` to `""`: a shortcut of `[keybindings]` has the prefix chord
    /// ([`crate::Config::prefix_conflict`]).
    TurnPrefixOff,
}

/// The question before a fix that removes settings that have no fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixConfirmation {
    /// `Remove trigger 1?`
    pub heading: String,
    /// What goes, and how to keep it.
    pub body: String,
    /// The label of the button that removes; the other button cancels.
    pub accept: &'static str,
}

/// The config problem banner of a terminal window: the first problem, the button of its fix
/// and a second button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemBanner {
    /// The first problem and "(and N more)" for the others.
    pub text: String,
    /// The fix of the first problem.
    pub fix: Option<ProblemFix>,
    pub more: BannerMore,
}

/// The second button of the banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerMore {
    /// Open the config file: there is only the problem of the banner.
    OpenConfiguration,
    /// Show the problem list of the settings window: there are more problems.
    ShowProblems,
}

impl BannerMore {
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenConfiguration => "Open Configuration",
            Self::ShowProblems => "Show Problems",
        }
    }
}

impl ProblemBanner {
    /// The banner for `problems` (in the order of [`crate::Workspace::config_problems`]);
    /// `None` without a problem.
    pub fn of(problems: &[ConfigProblem]) -> Option<Self> {
        let (first, rest) = problems.split_first()?;
        let (text, more) = match rest.len() {
            0 => (first.text(), BannerMore::OpenConfiguration),
            n => (
                format!("{} (and {n} more)", first.text()),
                BannerMore::ShowProblems,
            ),
        };
        Some(Self {
            text,
            fix: first.fix.clone(),
            more,
        })
    }
}

/// An entry of the file that a fix removes, as the check found it. A fix acts only when the
/// file has the same faulty entry at the same place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Removal {
    /// Table names, then the key; an item of a list is its index in the file.
    pub keys: Vec<String>,
    /// The value of the entry as TOML text.
    pub entry: String,
    pub kind: RemovalKind,
    /// The settings that go with it, as `key = value`.
    pub settings: Vec<String>,
    /// For an item of a list: the setting with the fault, when one has it.
    pub fault: Option<String>,
    /// The value is a table or a list of tables: a section.
    pub table: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RemovalKind {
    /// A key or a section that pytty does not know.
    Unknown,
    /// A wrong value of an entry that is not an option: a shortcut, a variable of `env`, a
    /// colour of `palette_overrides`, a section that is not a table.
    Entry,
    /// The wrong value of an option; `profile`: of a field of a profile.
    Option { profile: bool },
    /// An item of a list of tables: its name ("trigger 2") and what the list holds
    /// ("trigger").
    Item { name: String, noun: &'static str },
}

impl Removal {
    pub fn new(keys: Vec<String>, value: &Value, kind: RemovalKind, fault: Option<String>) -> Self {
        let mut settings = Vec::new();
        let table = is_section(value);
        if table || matches!(kind, RemovalKind::Item { .. }) {
            settings_of(&[], value, &mut settings);
        } else {
            let key = keys.last().map(String::as_str).unwrap_or_default();
            settings_of(&[key], value, &mut settings);
        }
        Self {
            keys,
            entry: value.to_string(),
            kind,
            settings,
            fault,
            table,
        }
    }
}

impl ProblemFix {
    /// Whether the fix resets an option, as the reset button of its row does (its default or
    /// the general setting applies); else it removes an entry that pytty does not use. A
    /// frontend that shows an icon in place of the label chooses it by this.
    pub fn resets(&self) -> bool {
        matches!(
            &self.change,
            FixChange::Remove(Removal {
                kind: RemovalKind::Option { .. },
                ..
            })
        )
    }

    /// The fix of a prefix chord that a shortcut has: the prefix goes off, so the shortcut
    /// and the prefix stop to conflict.
    pub(crate) fn turn_prefix_off() -> Self {
        Self {
            label: "Turn the Prefix Off",
            description: "Set `prefix = \"\"` in [keys]: the shortcut keeps the key, and the key sequences of the prefix stay off".to_owned(),
            target: "`prefix = \"\"`".to_owned(),
            confirm: None,
            change: FixChange::TurnPrefixOff,
        }
    }

    pub(crate) fn new(removal: Removal) -> Self {
        let label = match removal.kind {
            RemovalKind::Option { profile: false } => "Reset to the Default",
            RemovalKind::Option { profile: true } => "Reset to the General Setting",
            _ => "Remove",
        };
        let count = removal.settings.len();
        let (target, description) = match &removal.kind {
            RemovalKind::Item { name, .. } => {
                let target = format!("{name} ({})", settings(count));
                (target.clone(), format!("Remove {target}"))
            }
            _ if removal.table => {
                let header = header(&removal.keys);
                if count == 0 {
                    let target = format!("the empty section {header}");
                    (target.clone(), format!("Remove {target}"))
                } else {
                    let target = format!("{header} ({})", settings(count));
                    (
                        target,
                        format!("Remove the section {header} ({})", settings(count)),
                    )
                }
            }
            _ => {
                let line = format!("`{}`", removal.settings.join(", "));
                let description = match removal.keys.split_last() {
                    Some((_, parent)) if !parent.is_empty() => {
                        format!("Remove {line} from {}", header(parent))
                    }
                    _ => format!("Remove {line}"),
                };
                (line, description)
            }
        };
        Self {
            label,
            description,
            target,
            confirm: confirmation(&removal),
            change: FixChange::Remove(removal),
        }
    }
}

/// The question before a removal that takes settings without a fault (a section, an item of
/// a list with more than its faulty setting), else `None`.
fn confirmation(removal: &Removal) -> Option<FixConfirmation> {
    let count = removal.settings.len();
    let faulty = usize::from(removal.fault.is_some());
    let (heading, what, keep) = match &removal.kind {
        RemovalKind::Item { name, noun } if count > faulty => {
            let correct = match &removal.fault {
                Some(fault) => format!("`{fault}`"),
                None => "it".to_owned(),
            };
            (
                format!("Remove {name}?"),
                capitalized(name),
                format!("To keep the {noun}, open the configuration file and correct {correct}."),
            )
        }
        RemovalKind::Item { .. } => return None,
        _ if removal.table && count > 0 => {
            let header = header(&removal.keys);
            let correct = match removal.kind {
                RemovalKind::Unknown => "the name of the section",
                _ => "them",
            };
            (
                format!("Remove {header}?"),
                header,
                format!("To keep the settings, open the configuration file and correct {correct}."),
            )
        }
        _ => return None,
    };
    let body = format!(
        "{what} and its {} go from the configuration file: {}. {keep} This cannot be undone.",
        settings(count),
        listed(&removal.settings),
    );
    Some(FixConfirmation {
        heading,
        body,
        accept: "Remove",
    })
}

/// `count` settings, in words.
fn settings(count: usize) -> String {
    match count {
        1 => "1 setting".to_owned(),
        n => format!("{n} settings"),
    }
}

/// The first settings of `all` and how many more there are.
fn listed(all: &[String]) -> String {
    const SHOWN: usize = 5;
    match all.len().checked_sub(SHOWN) {
        Some(more) if more > 0 => format!("{} and {more} more", all[..SHOWN].join(", ")),
        _ => all.join(", "),
    }
}

/// A table as its header in the file: `[hotkey]`, `[profiles."My Work"]`.
fn header(keys: &[String]) -> String {
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    format!("[{}]", dotted_key(&keys))
}

fn is_section(value: &Value) -> bool {
    match value {
        Value::Table(_) => true,
        Value::Array(items) => !items.is_empty() && items.iter().all(Value::is_table),
        _ => false,
    }
}

/// The settings in `value` at `path` as `key = value`, the keys relative to the entry.
fn settings_of(path: &[&str], value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Table(table) => {
            for (key, value) in table {
                let mut path = path.to_vec();
                path.push(key);
                settings_of(&path, value, out);
            }
        }
        Value::Array(items) if is_section(value) => {
            for item in items {
                settings_of(path, item, out);
            }
        }
        other => out.push(format!("{} = {}", dotted_key(path), shown(other))),
    }
}

/// `value` as the file writes it, cut short when it is long.
pub(super) fn shown(value: &Value) -> String {
    const MAX: usize = 40;
    let text = match value {
        Value::Table(table) => format!("{{ {} }}", table.to_string().trim().replace('\n', ", ")),
        other => other.to_string(),
    };
    match text.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests;
