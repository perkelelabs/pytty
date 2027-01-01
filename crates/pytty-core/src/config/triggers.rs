//! `[[triggers]]`: regexes matched against output, each with an action (highlight, notify,
//! send text, set a user variable, mark the line). The config compiles and checks them;
//! the session evaluates them off the hot path.

use std::sync::Arc;

use pytty_frame::Rgb;
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::schema::choice;
use super::{Config, ConfigDiagnostic};
use crate::theme::Theme;

choice! {
    /// What a trigger does when its regex matches.
    pub enum TriggerActionName {
        Highlight => "highlight", "Highlight";
        Notify => "notify", "Notify";
        SendText => "send_text", "Send text";
        SetUserVar => "set_user_var", "Set user variable";
        Mark => "mark", "Mark the line";
    }
}

/// One `[[triggers]]` entry as written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TriggerConfig {
    /// Rust `regex` syntax, matched against each logical line (soft wraps joined).
    pub regex: String,
    pub action: TriggerActionName,
    /// `highlight`: background colour of the match (default: the search match colour).
    pub color: Option<String>,
    /// `highlight`: text colour of the match (default: unchanged).
    pub text_color: Option<String>,
    /// `notify`: body; `send_text`: what is written; `set_user_var`: the value. `$0` is the
    /// match, `$1`... its groups.
    pub text: Option<String>,
    /// `set_user_var`: the variable's name.
    pub var: Option<String>,
    /// Also match the line while it is still being printed (before its newline).
    pub instant: bool,
    /// Only in panes using this profile (including automatic switching).
    pub profile: Option<String>,
}

/// A checked trigger, ready to evaluate. Text templates are left unexpanded.
#[derive(Clone, Debug)]
pub struct Trigger {
    pub regex: Regex,
    pub action: TriggerAction,
    pub instant: bool,
    pub profile: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerAction {
    Highlight { color: Rgb, text_color: Option<Rgb> },
    Notify { body: String },
    SendText(String),
    SetUserVar { name: String, value: String },
    Mark,
}

/// The compiled triggers of a config, and what was wrong with them.
#[derive(Clone, Debug, Default)]
pub(crate) struct CompiledTriggers {
    pub(crate) triggers: Arc<[Trigger]>,
    /// `(index, field, message)`.
    pub(crate) problems: Vec<(usize, &'static str, String)>,
}

impl CompiledTriggers {
    pub(crate) fn compile(config: &Config) -> Self {
        let mut triggers = Vec::new();
        let mut problems = Vec::new();
        let has_profile = |name: &str| config.has_profile(name);
        for (index, t) in config.triggers.iter().enumerate() {
            let mut found = Vec::new();
            triggers.extend(compile_one(t, &has_profile, &mut found));
            problems.extend(
                found
                    .into_iter()
                    .map(|(field, message)| (index, field, message)),
            );
        }
        Self {
            triggers: triggers.into(),
            problems,
        }
    }
}

/// What is wrong with regex `text`, in the words of a settings window; `None` when it is a
/// good regex. Shared with the link rules.
pub(crate) fn regex_problem(text: &str) -> Option<String> {
    if text.is_empty() {
        return Some("The regex is empty".to_owned());
    }
    Regex::new(text).err().map(|err| {
        // The text of a syntax error shows the pattern; its last line is the reason.
        let text = err.to_string();
        let reason = text
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("error: "))
            .unwrap_or(&text);
        format!("Invalid regex: {reason}")
    })
}

/// Checks and compiles trigger `t`; the problems are `(field, message)`. `None` when the
/// trigger cannot run.
pub(crate) fn compile_one(
    t: &TriggerConfig,
    has_profile: &dyn Fn(&str) -> bool,
    problems: &mut Vec<(&'static str, String)>,
) -> Option<Trigger> {
    let mut problem = |field, message: String| problems.push((field, message));
    if let Some(message) = regex_problem(&t.regex) {
        problem("regex", message);
        return None;
    }
    let regex = Regex::new(&t.regex).ok()?;
    // Fields the action does not use are probably mistakes.
    let uses = |field: &str| match t.action {
        TriggerActionName::Highlight => field == "color" || field == "text_color",
        TriggerActionName::Notify | TriggerActionName::SendText => field == "text",
        TriggerActionName::SetUserVar => field == "text" || field == "var",
        TriggerActionName::Mark => false,
    };
    for (field, set) in [
        ("color", t.color.is_some()),
        ("text_color", t.text_color.is_some()),
        ("text", t.text.is_some()),
        ("var", t.var.is_some()),
    ] {
        if set && !uses(field) {
            problem(
                field,
                format!("`{field}` is not used by action `{}`", t.action.as_str()),
            );
        }
    }
    let text = || t.text.clone().unwrap_or_else(|| "$0".to_owned());
    let action = match t.action {
        TriggerActionName::Highlight => {
            let color = match t.color.as_deref() {
                None => Some(Theme::default().search_match),
                Some(value) => pytty_vt::parse_color(value),
            };
            let Some(color) = color else {
                problem(
                    "color",
                    format!(
                        "invalid colour `{}`",
                        t.color.as_deref().unwrap_or_default()
                    ),
                );
                return None;
            };
            let text_color = match t.text_color.as_deref() {
                None => None,
                Some(value) => match pytty_vt::parse_color(value) {
                    Some(c) => Some(c),
                    None => {
                        problem("text_color", format!("invalid colour `{value}`"));
                        return None;
                    }
                },
            };
            TriggerAction::Highlight { color, text_color }
        }
        TriggerActionName::Notify => TriggerAction::Notify { body: text() },
        TriggerActionName::SendText => match &t.text {
            Some(text) => TriggerAction::SendText(text.clone()),
            None => {
                problem("action", "`send_text` needs `text`".into());
                return None;
            }
        },
        TriggerActionName::SetUserVar => match &t.var {
            Some(name) if !name.is_empty() => TriggerAction::SetUserVar {
                name: name.clone(),
                value: text(),
            },
            _ => {
                problem("action", "`set_user_var` needs `var`".into());
                return None;
            }
        },
        TriggerActionName::Mark => TriggerAction::Mark,
    };
    if let Some(profile) = t.profile.as_deref().filter(|p| !has_profile(p)) {
        problem("profile", format!("no profile named `{profile}`"));
    }
    Some(Trigger {
        regex,
        action,
        instant: t.instant,
        profile: t.profile.clone(),
    })
}

impl Config {
    /// Every valid trigger, compiled once per config.
    pub fn triggers(&self) -> Arc<[Trigger]> {
        self.source.triggers(self).triggers.clone()
    }

    /// The triggers for a pane using `profile` (`None`: `default_profile`, else the built-in
    /// profile): those without a profile scope and those scoped to it.
    pub fn triggers_for(&self, profile: Option<&str>) -> Vec<Trigger> {
        let profile = profile
            .or(self.default_profile.as_deref())
            .unwrap_or(self.built_in_profile());
        self.triggers()
            .iter()
            .filter(|t| {
                let scope = t.profile.as_deref();
                scope.is_none_or(|scope| self.is_same_profile(scope, profile))
            })
            .cloned()
            .collect()
    }

    pub(crate) fn trigger_diagnostics(&self) -> Vec<ConfigDiagnostic> {
        self.source
            .triggers(self)
            .problems
            .iter()
            .map(|(index, field, message)| {
                self.diagnostic(&["triggers", &index.to_string(), field], message.clone())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRIGGERS: &str = r##"
[profiles.prod]

[[triggers]]
regex = 'error: (.*)'
action = "highlight"
color = "#ff5555"
text_color = "white"

[[triggers]]
regex = 'build finished'
action = "notify"
instant = true

[[triggers]]
regex = 'Password:'
action = "send_text"
text = "hunter2\n"
profile = "prod"

[[triggers]]
regex = 'status=(\w+)'
action = "set_user_var"
var = "status"
text = "$1"

[[triggers]]
regex = '^\$ '
action = "mark"
"##;

    #[test]
    fn compiles_triggers() {
        let config = Config::from_toml(TRIGGERS).unwrap();
        assert!(
            config.trigger_diagnostics().is_empty(),
            "{:?}",
            config.trigger_diagnostics()
        );
        let triggers = config.triggers();
        assert_eq!(triggers.len(), 5);
        assert_eq!(
            triggers[0].action,
            TriggerAction::Highlight {
                color: Rgb::new(0xff, 0x55, 0x55),
                text_color: Some(Rgb::new(0xff, 0xff, 0xff)),
            }
        );
        assert_eq!(
            triggers[1].action,
            TriggerAction::Notify { body: "$0".into() }
        );
        assert!(triggers[1].instant);
        assert_eq!(
            triggers[3].action,
            TriggerAction::SetUserVar {
                name: "status".into(),
                value: "$1".into()
            }
        );
        assert_eq!(
            config.triggers_for(None).len(),
            4,
            "the prod-only trigger is left out"
        );
        assert_eq!(config.triggers_for(Some("prod")).len(), 5);
        assert!(Arc::ptr_eq(&triggers, &config.triggers()), "compiled once");
    }

    #[test]
    fn reports_bad_triggers_with_locations() {
        let config = Config::from_toml(
            "[[triggers]]\nregex = '('\naction = \"mark\"\n\n[[triggers]]\nregex = 'x'\naction = \"send_text\"\n\n[[triggers]]\nregex = 'y'\naction = \"mark\"\ncolor = \"red\"\nprofile = \"nope\"\n",
        )
        .unwrap();
        let problems = config.trigger_diagnostics();
        let at = |key: &str| {
            problems
                .iter()
                .find(|d| d.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key}: {problems:?}"))
        };
        assert_eq!(at("triggers.0.regex").line, Some(2));
        assert_eq!(at("triggers.1.action").line, Some(7));
        assert_eq!(at("triggers.2.color").line, Some(12));
        assert_eq!(at("triggers.2.profile").line, Some(13));
        assert_eq!(config.triggers().len(), 1, "only the mark survives");
        assert!(config.diagnostics(crate::action::Platform::MacOs).len() >= 4);
    }
}
