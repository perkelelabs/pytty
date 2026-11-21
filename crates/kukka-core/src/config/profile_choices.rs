//! What a settings UI offers for an option that names a profile ([`OptionKind::Profile`]):
//! a chooser, never free text, because a name that is not a profile only causes a warning.
//!
//! [`OptionKind::Profile`]: super::OptionKind::Profile

use super::{Config, ConfigValue};

/// The entries of a profile chooser, from [`Config::profile_choices`]: "None" (the option
/// is unset), each profile of the config, and last the name that the option gives when the
/// config has no profile of that name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileChoices {
    /// The names of the `[profiles.<name>]` tables, sorted.
    pub profiles: Vec<String>,
    /// The name that the option gives when no profile has it (a hand-edited file).
    pub missing: Option<String>,
    /// The entry of the option's value, an index into [`ProfileChoices::labels`].
    pub selected: usize,
}

/// The settings of the example profile that [`ProfileChoices::note`] shows.
const EXAMPLE_SETTINGS: &str = "cwd = \"~/work\"\nbadge = \"WORK\"";

impl Config {
    /// The chooser for an [`OptionKind::Profile`] option whose value is `value`.
    ///
    /// [`OptionKind::Profile`]: super::OptionKind::Profile
    pub fn profile_choices(&self, value: &ConfigValue) -> ProfileChoices {
        let profiles: Vec<String> = self.profiles.keys().cloned().collect();
        let (selected, missing) = match value.as_str() {
            None => (0, None),
            Some(name) => match profiles.iter().position(|p| p == name) {
                Some(index) => (index + 1, None),
                None => (profiles.len() + 1, Some(name.to_owned())),
            },
        };
        ProfileChoices {
            profiles,
            missing,
            selected,
        }
    }
}

impl ProfileChoices {
    /// The label of each entry: "None", the profile names, then the missing name.
    pub fn labels(&self) -> Vec<String> {
        std::iter::once("None".to_owned())
            .chain(self.profiles.iter().cloned())
            .chain(self.missing.iter().map(|name| format!("{name} (Missing)")))
            .collect()
    }

    /// What selecting `entry` writes: `Unset` for "None", the name of a profile. `None`
    /// for the missing entry: it writes nothing.
    pub fn value(&self, entry: usize) -> Option<ConfigValue> {
        match entry {
            0 => Some(ConfigValue::Unset),
            _ => self.profiles.get(entry - 1).cloned().map(ConfigValue::Text),
        }
    }

    /// What the user can do when the config has no profiles or the option names a missing
    /// one; `None` when there is nothing to tell. The first line tells the problem, the
    /// next lines what to do.
    pub fn note(&self) -> Option<String> {
        let example = |name: &str| format!("[profiles.{}]\n{EXAMPLE_SETTINGS}", table_key(name));
        Some(match (&self.missing, self.profiles.is_empty()) {
            (None, false) => return None,
            (None, true) => format!(
                "There are no profiles yet.\nTo add one, add a table such as this to the config file:\n{}",
                example("work")
            ),
            (Some(name), false) => format!(
                "There is no profile “{name}”.\nSelect None or another profile, or add a [profiles.{}] table to the config file.",
                table_key(name)
            ),
            (Some(name), true) => format!(
                "There is no profile “{name}”.\nSelect None, or add a [profiles.{}] table to the config file, such as:\n{}",
                table_key(name),
                example(name)
            ),
        })
    }
}

/// `name` as the key of a `[profiles.<name>]` header: quoted when it is not a bare key.
pub(super) fn table_key(name: &str) -> String {
    toml_edit::Key::new(name).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices_of(toml: &str, key: &str) -> ProfileChoices {
        let config = Config::from_toml(toml).unwrap();
        config.profile_choices(&config.option(key).unwrap().value)
    }

    #[test]
    fn no_profiles_offers_none_and_tells_how_to_add_one() {
        let choices = choices_of("", "default_profile");
        assert_eq!(choices.labels(), ["None"]);
        assert_eq!(choices.selected, 0);
        assert_eq!(choices.missing, None);
        assert_eq!(choices.value(0), Some(ConfigValue::Unset));
        assert_eq!(choices.value(1), None);
        let note = choices.note().unwrap();
        assert!(note.starts_with("There are no profiles yet.\n"), "{note}");
        assert!(note.contains("\n[profiles.work]\n"), "{note}");
        // The example is a valid profile.
        let example = &note[note.find("[profiles.").unwrap()..];
        assert!(
            Config::from_toml(example)
                .unwrap()
                .profiles
                .contains_key("work")
        );
    }

    #[test]
    fn lists_the_profiles_and_selects_the_value() {
        let toml = "default_profile = \"work\"\n[profiles.work]\n[profiles.home]\n";
        let choices = choices_of(toml, "default_profile");
        assert_eq!(choices.labels(), ["None", "home", "work"]);
        assert_eq!(choices.selected, 2);
        assert_eq!(choices.missing, None);
        assert_eq!(choices.note(), None);
        assert_eq!(choices.value(0), Some(ConfigValue::Unset));
        assert_eq!(choices.value(1), Some(ConfigValue::from("home")));
        assert_eq!(choices.value(2), Some(ConfigValue::from("work")));
        assert_eq!(choices.value(3), None);
        // Unset selects "None".
        assert_eq!(choices_of(toml, "hotkey.profile").selected, 0);
    }

    #[test]
    fn a_missing_profile_is_the_last_entry_and_writes_nothing() {
        let toml = "default_profile = \"Petrus\"\n[profiles.work]\n";
        let choices = choices_of(toml, "default_profile");
        assert_eq!(choices.labels(), ["None", "work", "Petrus (Missing)"]);
        assert_eq!(choices.selected, 2);
        assert_eq!(choices.missing.as_deref(), Some("Petrus"));
        assert_eq!(choices.value(2), None);
        let note = choices.note().unwrap();
        assert!(
            note.starts_with("There is no profile “Petrus”.\n"),
            "{note}"
        );
        assert!(note.contains("Select None or another profile"), "{note}");
        assert!(note.contains("[profiles.Petrus]"), "{note}");
    }

    #[test]
    fn a_missing_profile_without_profiles_shows_an_example() {
        let choices = choices_of("[hotkey]\nprofile = \"My Work\"\n", "hotkey.profile");
        assert_eq!(choices.labels(), ["None", "My Work (Missing)"]);
        assert_eq!(choices.selected, 1);
        let note = choices.note().unwrap();
        // A name that is not a bare TOML key is quoted.
        assert!(note.contains("[profiles.\"My Work\"]"), "{note}");
        assert!(note.contains("Select None, or add"), "{note}");
        let example = &note[note.find("\n[profiles.").unwrap()..];
        assert!(
            Config::from_toml(example)
                .unwrap()
                .profiles
                .contains_key("My Work")
        );
    }
}
