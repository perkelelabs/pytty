//! `[links]`: configured smart selection rules (tried before the built-in ones) and the
//! editor that opens files clicked in the terminal (semantic history).

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::schema::{ConfigValue, OptionKind, Setting, choice};
use super::{Config, ConfigDiagnostic};
use crate::links::{LinkAction, LinkRule, LinkRules};

choice! {
    /// What opening a rule's match does, when it has no `url`.
    pub enum LinkActionName {
        Select => "select", "Select only";
        Url => "url", "Open as URL";
        Email => "email", "Open as email address";
        File => "file", "Open as file";
    }
}

/// One `[[links.rules]]` entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkRuleConfig {
    pub name: String,
    /// A regular expression (Rust `regex` syntax) matched against the line.
    pub regex: String,
    /// Open this URL: `$0` is the whole match, `$1`... its groups.
    pub url: Option<String>,
    /// Without `url`: what opening the match does (default `select`).
    pub action: Option<LinkActionName>,
}

impl Setting for Vec<LinkRuleConfig> {
    const KIND: OptionKind = OptionKind::Table;
    fn to_value(&self) -> ConfigValue {
        ConfigValue::Table(
            self.iter()
                .map(|rule| (rule.name.clone(), rule.regex.to_value()))
                .collect(),
        )
    }
}

/// The compiled rules of a config, and what was wrong with them.
#[derive(Clone, Debug)]
pub(crate) struct CompiledLinks {
    pub(crate) rules: Arc<LinkRules>,
    pub(crate) problems: Vec<ConfigDiagnostic>,
}

/// What is wrong with `rule`: `(field, message)`. A rule with a problem of `regex` is
/// not used.
pub(crate) fn check_rule(rule: &LinkRuleConfig) -> Vec<(&'static str, String)> {
    let mut problems = Vec::new();
    if rule.url.is_some() && rule.action.is_some() {
        problems.push((
            "action",
            "set `url` or `action`, not both; using `url`".to_owned(),
        ));
    }
    if let Some(message) = super::triggers::regex_problem(&rule.regex) {
        problems.push(("regex", message));
    }
    problems
}

impl CompiledLinks {
    pub(crate) fn compile(config: &Config) -> Self {
        let mut extra = Vec::new();
        let mut problems = Vec::new();
        for (index, rule) in config.links.rules.iter().enumerate() {
            let found = check_rule(rule);
            let bad_regex = found.iter().any(|(field, _)| *field == "regex");
            problems.extend(found.into_iter().map(|(field, message)| {
                config.diagnostic(&["links", "rules", &index.to_string(), field], message)
            }));
            if bad_regex {
                continue;
            }
            let action = match (&rule.url, rule.action.unwrap_or_default()) {
                (Some(url), _) => LinkAction::Template(url.clone()),
                (None, LinkActionName::Select) => LinkAction::Select,
                (None, LinkActionName::Url) => LinkAction::Url,
                (None, LinkActionName::Email) => LinkAction::Email,
                (None, LinkActionName::File) => LinkAction::File,
            };
            if let Ok(compiled) = LinkRule::new(rule.name.clone(), &rule.regex, action) {
                extra.push(compiled);
            }
        }
        let mut handlers = std::collections::BTreeMap::new();
        for (scheme, argv) in &config.links.handlers {
            if valid_scheme(scheme) && argv.first().is_some_and(|p| !p.is_empty()) {
                handlers.insert(scheme.clone(), argv.clone());
            } else {
                problems.push(config.diagnostic(
                    &["links", "handlers", scheme],
                    "expected a lowercase URI scheme and a command starting with a program name",
                ));
            }
        }
        Self {
            rules: Arc::new(LinkRules::with_defaults(extra).with_handlers(handlers)),
            problems,
        }
    }
}

fn valid_scheme(scheme: &str) -> bool {
    scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && scheme
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+.-".contains(&c))
}

impl Config {
    /// The configured link rules followed by the built-in ones (compiled once).
    pub fn link_rules(&self) -> Arc<LinkRules> {
        self.source.links(self).rules.clone()
    }

    pub(crate) fn link_diagnostics(&self) -> Vec<ConfigDiagnostic> {
        self.source.links(self).problems.clone()
    }

    /// The command (program and arguments) that opens `path` at `line`/`column` per
    /// `links.editor`, or `None` to use the system's handler. `{path}`, `{line}` and
    /// `{column}` are substituted (line and column default to 1); without `{path}` the
    /// path is appended. Run it in a new tab when `links.editor_in_terminal` is set.
    pub fn editor_command(
        &self,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
    ) -> Option<Vec<String>> {
        let template = self.links.editor.trim();
        if template.is_empty() {
            return None;
        }
        let words = shlex::split(template)?;
        let path = path.to_string_lossy();
        let (line, column) = (
            line.unwrap_or(1).to_string(),
            column.unwrap_or(1).to_string(),
        );
        let mut has_path = false;
        let mut command: Vec<String> = words
            .iter()
            .map(|word| {
                has_path |= word.contains("{path}");
                word.replace("{path}", &path)
                    .replace("{line}", &line)
                    .replace("{column}", &column)
            })
            .collect();
        if !has_path {
            command.push(path.into_owned());
        }
        Some(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::LinkAction;

    #[test]
    fn configured_rules_come_first() {
        let config = Config::from_toml(
            r#"
            [[links.rules]]
            name = "jira"
            regex = '\b[A-Z]+-\d+\b'
            url = "https://jira.example/browse/$0"
            [[links.rules]]
            name = "ticket"
            regex = '#\d+'
            action = "select"
            "#,
        )
        .unwrap();
        assert!(config.link_diagnostics().is_empty());
        let rules = config.link_rules();
        assert_eq!(rules.rules()[0].name, "jira");
        assert_eq!(
            rules.rules()[0].action,
            LinkAction::Template("https://jira.example/browse/$0".into())
        );
        assert_eq!(rules.rules()[1].action, LinkAction::Select);
        assert!(rules.rules().len() > 2, "built-in rules follow");
        assert!(Arc::ptr_eq(&rules, &config.link_rules()), "compiled once");
    }

    #[test]
    fn reports_bad_rules() {
        let config = Config::from_toml("[[links.rules]]\nname = \"x\"\nregex = \"(\"\n").unwrap();
        let problems = config.link_diagnostics();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].key.as_deref(), Some("links.rules.0.regex"));
        assert_eq!(problems[0].line, Some(3));
        assert_eq!(
            config.link_rules().rules().len(),
            LinkRules::default().rules().len()
        );
    }

    #[test]
    fn builds_editor_commands() {
        let config =
            Config::from_toml("[links]\neditor = \"code --goto '{path}:{line}:{column}'\"\n")
                .unwrap();
        assert_eq!(
            config
                .editor_command(Path::new("/a b/c.rs"), Some(3), None)
                .unwrap(),
            ["code", "--goto", "/a b/c.rs:3:1"]
        );
        let vim = Config::from_toml("[links]\neditor = \"nvim +{line}\"\n").unwrap();
        assert_eq!(
            vim.editor_command(Path::new("/x"), Some(7), Some(2))
                .unwrap(),
            ["nvim", "+7", "/x"]
        );
        assert_eq!(
            Config::default().editor_command(Path::new("/x"), None, None),
            None
        );
    }
}
