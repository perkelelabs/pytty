//! Texts of the "Import from Windows Terminal" dialog (`win/import.rs`), worded like the macOS
//! iTerm2 import.

use pytty_core::import::{ImportPlan, Skipped};

/// Settings listed under "Show details"; the full list is in the changes file.
const DETAILS_LIMIT: usize = 12;

/// What the import adds, for the dialog's content.
pub fn summary(plan: &ImportPlan) -> String {
    let n = plan.profiles.len();
    let mut parts = vec![format!(
        "{} ({})",
        count(n, "profile"),
        join(&plan.profiles)
    )];
    if plan.keybindings > 0 {
        parts.push(count(plan.keybindings, "key binding"));
    }
    if plan.triggers > 0 {
        parts.push(count(plan.triggers, "trigger"));
    }
    if plan.link_rules > 0 {
        parts.push(count(plan.link_rules, "link rule"));
    }
    format!(
        "Adds {} to pytty's config file, with {} colours as colour schemes. Existing pytty \
         profiles stay as they are; Windows Terminal's settings are only read.",
        join(&parts),
        if n == 1 { "its" } else { "their" }
    )
}

/// The settings left out, one per line, for the dialog's expandable details.
pub fn details(skipped: &[Skipped]) -> String {
    if skipped.is_empty() {
        return "Everything is imported.".into();
    }
    let mut lines = vec![format!("Not imported ({}):", skipped.len())];
    lines.extend(skipped.iter().take(DETAILS_LIMIT).map(|s| {
        let profile = s.profile.as_deref().unwrap_or("All profiles");
        format!("{profile}: {} ({})", s.setting, s.reason)
    }));
    if skipped.len() > DETAILS_LIMIT {
        lines.push(format!(
            "and {} more (see the exact changes)",
            skipped.len() - DETAILS_LIMIT
        ));
    }
    lines.join("\n")
}

/// The changes file the dialog's link opens: the config diff, then every skipped setting.
pub fn changes(plan: &ImportPlan) -> String {
    format!(
        "Import from Windows Terminal: changes to {}\n\n{}\nNot imported:\n\n{}",
        plan.config_path.display(),
        plan.diff(),
        plan.skipped_table()
    )
}

fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// "a", "a and b", "a, b and c".
fn join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(profiles: &[&str], keybindings: usize, skipped: usize) -> ImportPlan {
        ImportPlan {
            config_path: "config.toml".into(),
            old_text: String::new(),
            new_text: "default_profile = \"x\"\n".into(),
            scheme_files: Vec::new(),
            profiles: profiles.iter().map(|p| (*p).to_owned()).collect(),
            triggers: 0,
            link_rules: 0,
            keybindings,
            skipped: (0..skipped)
                .map(|i| Skipped {
                    profile: (i % 2 == 0).then(|| "PowerShell".to_owned()),
                    setting: format!("setting{i}"),
                    reason: "not supported".into(),
                })
                .collect(),
        }
    }

    #[test]
    fn summary_counts_and_lists() {
        assert_eq!(
            summary(&plan(&["PowerShell", "Command Prompt", "Ubuntu"], 8, 0)),
            "Adds 3 profiles (PowerShell, Command Prompt and Ubuntu) and 8 key bindings to pytty's \
             config file, with their colours as colour schemes. Existing pytty profiles stay as \
             they are; Windows Terminal's settings are only read."
        );
        assert!(summary(&plan(&["PowerShell"], 1, 0)).starts_with(
            "Adds 1 profile (PowerShell) and 1 key binding to pytty's config file, with its colours"
        ));
        assert!(
            summary(&plan(&["PowerShell"], 0, 0)).starts_with("Adds 1 profile (PowerShell) to")
        );
    }

    #[test]
    fn details_are_capped() {
        assert_eq!(details(&[]), "Everything is imported.");
        let text = details(&plan(&["PowerShell"], 0, 15).skipped);
        assert!(text.starts_with(
            "Not imported (15):\nPowerShell: setting0 (not supported)\nAll profiles: setting1"
        ));
        assert!(text.ends_with("and 3 more (see the exact changes)"));
        assert_eq!(text.lines().count(), 1 + DETAILS_LIMIT + 1);
    }

    #[test]
    fn changes_hold_diff_and_table() {
        let text = changes(&plan(&["PowerShell"], 0, 1));
        assert!(text.contains("+default_profile = \"x\""), "{text}");
        assert!(text.contains("Not imported because"), "{text}");
    }
}
