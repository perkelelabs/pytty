//! Automatic profile switching: `[[profiles.<name>.when]]` rules matched against what a
//! pane reports (host and user from shell integration, working directory, foreground
//! command). The best match applies its profile's colours, font and badge to the pane;
//! when no rule matches any more the pane goes back to its own profile.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use super::{Config, ConfigDiagnostic, expand_home};
use crate::layout::PaneId;

/// One rule of a profile's `when` list. Every field that is set must match (globs: `*`,
/// `?`, `[ab]`, `{a,b}`); a profile applies when any of its rules matches.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfileRule {
    /// Host name, case-insensitive, e.g. `"*.prod.example.com"`.
    pub host: Option<String>,
    /// User name, e.g. `"root"`.
    pub user: Option<String>,
    /// Working directory; `~` is your home, `*` stays within one directory, `**` crosses
    /// directories, and `dir/**` includes `dir` itself.
    pub cwd: Option<String>,
    /// Name of the foreground program, e.g. `"ssh"` or `"*vim"`.
    pub command: Option<String>,
}

/// What a pane reports about where it is, for matching rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneContext {
    pub host: Option<String>,
    pub user: Option<String>,
    pub cwd: Option<PathBuf>,
    /// Foreground process name.
    pub command: Option<String>,
}

impl PaneContext {
    /// Fill in this machine's host name where the shell reported none, and the local user
    /// while the host is this machine (OSC 7 names the local host too).
    pub fn with_local_defaults(mut self) -> Self {
        let local = kukka_pty::hostname();
        let host = self
            .host
            .get_or_insert_with(|| local.clone().unwrap_or_default());
        let is_local = host.eq_ignore_ascii_case("localhost")
            || local.as_deref().is_some_and(|l| {
                // `mac.local` and `mac` are the same machine.
                let short = |h: &str| h.split('.').next().unwrap_or(h).to_ascii_lowercase();
                short(l) == short(host)
            });
        if is_local && self.user.is_none() {
            self.user = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .ok();
        }
        self
    }
}

/// Field weights: a host match beats a user match beats a directory beats a command, and
/// rules with more fields beat rules with fewer.
const HOST: u32 = 8;
const USER: u32 = 4;
const CWD: u32 = 2;
const COMMAND: u32 = 1;

/// The rules of a config, compiled once.
#[derive(Debug, Default)]
pub(crate) struct CompiledRules {
    rules: Vec<CompiledRule>,
    pub(crate) problems: Vec<(Vec<String>, String)>,
}

#[derive(Debug)]
struct CompiledRule {
    profile: String,
    score: u32,
    host: Option<GlobMatcher>,
    user: Option<GlobMatcher>,
    cwd: Option<GlobSet>,
    command: Option<GlobMatcher>,
}

impl CompiledRules {
    pub(crate) fn compile(config: &Config) -> Arc<Self> {
        let mut out = Self::default();
        for (name, profile) in &config.profiles {
            for (index, rule) in profile.when.iter().enumerate() {
                let keys = |field: &str| {
                    vec![
                        "profiles".to_owned(),
                        name.clone(),
                        "when".to_owned(),
                        index.to_string(),
                        field.to_owned(),
                    ]
                };
                let mut glob = |field: &str,
                                pattern: &Option<String>,
                                case_insensitive: bool|
                 -> Option<GlobMatcher> {
                    match name_glob(pattern.as_deref()?, case_insensitive) {
                        Ok(glob) => Some(glob),
                        Err(err) => {
                            out.problems
                                .push((keys(field), format!("invalid pattern: {err}")));
                            None
                        }
                    }
                };
                let host = glob("host", &rule.host, true);
                let user = glob("user", &rule.user, false);
                let command = glob("command", &rule.command, false);
                let cwd = rule
                    .cwd
                    .as_deref()
                    .and_then(|pattern| match path_globs(pattern) {
                        Ok(set) => Some(set),
                        Err(err) => {
                            out.problems
                                .push((keys("cwd"), format!("invalid pattern: {err}")));
                            None
                        }
                    });
                let set = [
                    rule.host.is_some(),
                    rule.user.is_some(),
                    rule.cwd.is_some(),
                    rule.command.is_some(),
                ];
                if set == [false; 4] {
                    out.problems.push((keys("host"), MATCHES_NOTHING.into()));
                    continue;
                }
                let compiled = [
                    host.is_some(),
                    user.is_some(),
                    cwd.is_some(),
                    command.is_some(),
                ];
                if compiled != set {
                    continue; // An invalid pattern disables the rule (reported above).
                }
                let score = [HOST, USER, CWD, COMMAND]
                    .iter()
                    .zip(set)
                    .filter(|(_, on)| *on)
                    .map(|(w, _)| w)
                    .sum();
                out.rules.push(CompiledRule {
                    profile: name.clone(),
                    score,
                    host,
                    user,
                    cwd,
                    command,
                });
            }
        }
        Arc::new(out)
    }

    /// The profile of the best matching rule; ties go to the first profile by name.
    fn best(&self, ctx: &PaneContext) -> Option<&str> {
        let mut best: Option<&CompiledRule> = None;
        for rule in self.rules.iter().filter(|r| r.matches(ctx)) {
            if best.is_none_or(|b| rule.score > b.score) {
                best = Some(rule);
            }
        }
        best.map(|r| r.profile.as_str())
    }
}

impl CompiledRule {
    fn matches(&self, ctx: &PaneContext) -> bool {
        fn field(glob: &Option<GlobMatcher>, value: &Option<String>) -> bool {
            match (glob, value) {
                (None, _) => true,
                (Some(glob), Some(value)) => glob.is_match(value),
                (Some(_), None) => false,
            }
        }
        field(&self.host, &ctx.host)
            && field(&self.user, &ctx.user)
            && field(&self.command, &ctx.command)
            && match (&self.cwd, &ctx.cwd) {
                (None, _) => true,
                (Some(set), Some(cwd)) => set.is_match(cwd),
                (Some(_), None) => false,
            }
    }
}

const MATCHES_NOTHING: &str = "rule matches nothing: set host, user, cwd or command";

impl ProfileRule {
    /// Why the rule cannot apply, as `(field, message)`: it sets no field (`field` is
    /// empty), or a pattern is not valid.
    pub fn check(&self) -> Result<(), (&'static str, String)> {
        let invalid = |field, err: globset::Error| (field, format!("invalid pattern: {err}"));
        let names = [
            ("host", &self.host, true),
            ("user", &self.user, false),
            ("command", &self.command, false),
        ];
        for (field, pattern, case_insensitive) in names {
            if let Some(pattern) = pattern {
                name_glob(pattern, case_insensitive).map_err(|err| invalid(field, err))?;
            }
        }
        if let Some(pattern) = &self.cwd {
            path_globs(pattern).map_err(|err| invalid("cwd", err))?;
        }
        if *self == Self::default() {
            return Err(("", MATCHES_NOTHING.into()));
        }
        Ok(())
    }
}

/// The glob of a name (of a host, a user, a program, a file).
pub(super) fn name_glob(
    pattern: &str,
    case_insensitive: bool,
) -> Result<GlobMatcher, globset::Error> {
    let glob = GlobBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .build()?;
    Ok(glob.compile_matcher())
}

/// `dir/**` also matches `dir` itself.
pub(super) fn path_globs(pattern: &str) -> Result<GlobSet, globset::Error> {
    let expanded = expand_home(pattern).to_string_lossy().into_owned();
    let mut patterns = vec![expanded.clone()];
    if let Some(base) = expanded
        .strip_suffix("/**")
        .or_else(|| expanded.strip_suffix("\\**"))
    {
        patterns.push(base.to_owned());
    }
    let mut builder = GlobSetBuilder::new();
    for p in patterns {
        builder.add(GlobBuilder::new(&p).literal_separator(true).build()?);
    }
    builder.build()
}

impl Config {
    /// The profile whose `when` rules best match `ctx`, if any.
    pub fn auto_profile(&self, ctx: &PaneContext) -> Option<&str> {
        self.source.rules(self).best(ctx)
    }

    /// Whether any profile has an automatic switching (`when`) rule.
    pub fn has_auto_profile_rules(&self) -> bool {
        !self.source.rules(self).rules.is_empty()
    }

    /// Whether any automatic switching rule matches on the foreground command.
    pub fn auto_profile_uses_command(&self) -> bool {
        self.source
            .rules(self)
            .rules
            .iter()
            .any(|rule| rule.command.is_some())
    }

    /// Invalid or empty `when` rules.
    pub(crate) fn rule_diagnostics(&self) -> Vec<ConfigDiagnostic> {
        self.source
            .rules(self)
            .problems
            .iter()
            .map(|(keys, message)| {
                let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                self.diagnostic(&keys, message.clone())
            })
            .collect()
    }
}

/// The automatic profile of every pane, kept by the workspace.
#[derive(Debug, Default)]
pub struct AutoProfiles {
    panes: HashMap<PaneId, String>,
}

impl AutoProfiles {
    /// Re-evaluate the rules for a pane; returns whether its profile changed.
    pub fn update(&mut self, config: &Config, pane: PaneId, ctx: &PaneContext) -> bool {
        let matched = config.auto_profile(ctx).map(str::to_owned);
        let current = self.panes.get(&pane);
        if current == matched.as_ref() {
            return false;
        }
        match matched {
            Some(profile) => self.panes.insert(pane, profile),
            None => self.panes.remove(&pane),
        };
        true
    }

    /// The profile a rule applied to the pane.
    pub fn profile(&self, pane: PaneId) -> Option<&str> {
        self.panes.get(&pane).map(String::as_str)
    }

    pub fn forget(&mut self, pane: PaneId) {
        self.panes.remove(&pane);
    }

    /// Drop applied profiles that no longer exist (after a config reload).
    pub fn retain_existing(&mut self, config: &Config) {
        self.panes
            .retain(|_, profile| config.profiles.contains_key(profile));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(host: &str, user: &str, cwd: &str, command: &str) -> PaneContext {
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        PaneContext {
            host: opt(host),
            user: opt(user),
            cwd: opt(cwd).map(PathBuf::from),
            command: opt(command),
        }
    }

    #[test]
    fn picks_the_best_matching_profile() {
        let config = Config::from_toml(
            r#"
            [profiles.prod]
            badge = "PROD"
            when = [{ host = "*.prod.example.com" }, { host = "db?", user = "root" }]
            [profiles.work]
            when = [{ cwd = "/work/**" }]
            [profiles.editing]
            when = [{ cwd = "/work/**", command = "*vim" }]
            [profiles.plain]
            "#,
        )
        .unwrap();
        assert!(config.rule_diagnostics().is_empty());
        let pick = |c: PaneContext| config.auto_profile(&c).map(str::to_owned);
        assert_eq!(
            pick(ctx("web1.PROD.example.com", "", "", "")).as_deref(),
            Some("prod")
        );
        assert_eq!(
            pick(ctx("db1", "me", "", "")),
            None,
            "every field must match"
        );
        assert_eq!(
            pick(ctx("db1", "root", "/work", "")).as_deref(),
            Some("prod"),
            "host beats cwd"
        );
        assert_eq!(
            pick(ctx("", "", "/work", "")).as_deref(),
            Some("work"),
            "dir/** includes dir"
        );
        assert_eq!(
            pick(ctx("", "", "/work/a/b", "nvim")).as_deref(),
            Some("editing")
        );
        assert_eq!(pick(ctx("", "", "/home", "nvim")), None);
    }

    #[test]
    fn single_star_stays_in_one_directory() {
        let config = Config::from_toml("[profiles.p]\nwhen = [{ cwd = \"/src/*\" }]\n").unwrap();
        assert!(
            config
                .auto_profile(&ctx("", "", "/src/kukka", ""))
                .is_some()
        );
        assert!(
            config
                .auto_profile(&ctx("", "", "/src/kukka/crates", ""))
                .is_none()
        );
    }

    #[test]
    fn reports_bad_rules() {
        let config = Config::from_toml("[profiles.p]\nwhen = [{}, { host = \"[\" }]\n").unwrap();
        let problems = config.rule_diagnostics();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(problems[0].line, Some(2));
        assert!(config.diagnostics(crate::action::Platform::MacOs).len() >= 2);
    }

    #[test]
    fn tracks_and_reverts_panes() {
        let config = Config::from_toml("[profiles.p]\nwhen = [{ command = \"ssh\" }]\n").unwrap();
        let mut auto = AutoProfiles::default();
        let pane = PaneId::new();
        assert!(!auto.update(&config, pane, &ctx("", "", "", "zsh")));
        assert!(auto.update(&config, pane, &ctx("", "", "", "ssh")));
        assert_eq!(auto.profile(pane), Some("p"));
        assert!(
            !auto.update(&config, pane, &ctx("", "", "", "ssh")),
            "no change"
        );
        assert!(
            auto.update(&config, pane, &ctx("", "", "", "zsh")),
            "reverts"
        );
        assert_eq!(auto.profile(pane), None);
    }

    #[test]
    fn local_defaults_only_without_a_remote_host() {
        let local = PaneContext::default().with_local_defaults();
        assert!(local.host.is_some());
        let osc7 = PaneContext {
            host: local.host.clone(),
            ..PaneContext::default()
        };
        assert_eq!(
            osc7.with_local_defaults().user,
            local.user,
            "OSC 7 names this host"
        );
        let remote = ctx("server", "", "", "").with_local_defaults();
        assert_eq!(remote.host.as_deref(), Some("server"));
        assert_eq!(remote.user, None, "the local user is not the remote one");
    }
}
