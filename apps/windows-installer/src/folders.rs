//! The folders that setup makes next to the install folder `<dir>`, on the same volume:
//!
//! - `<dir>.pytty-setup-old-<N>`: a backup, the install folder of an earlier version. An old
//!   pytty can still run from it.
//! - `<dir>.pytty-setup-new-<N>`: a new version before the swap.
//!
//! `N` is one more than the highest number that is there. The highest number is thus always the
//! newest folder, and it does not depend on the clock. Setups before `--replace-running` used
//! the two names without a number, which count as 0.
//!
//! [`parse`] accepts only these names, because setup deletes what it accepts.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Old,
    New,
}

impl Kind {
    fn suffix(self) -> &'static str {
        match self {
            Kind::Old => ".pytty-setup-old",
            Kind::New => ".pytty-setup-new",
        }
    }
}

/// `install`: the name of the install folder.
pub fn name(install: &str, kind: Kind, number: u32) -> String {
    format!("{install}{}-{number}", kind.suffix())
}

/// The kind and number of the folder `found`, if setup made it for the folder `install`.
pub fn parse(install: &str, found: &str) -> Option<(Kind, u32)> {
    // Windows file names are case-insensitive.
    let (install, found) = (install.to_lowercase(), found.to_lowercase());
    let rest = found.strip_prefix(&install)?;
    [Kind::Old, Kind::New].into_iter().find_map(|kind| {
        let number = match rest.strip_prefix(kind.suffix())? {
            "" => 0,
            tail => tail
                .strip_prefix('-')?
                .parse()
                .ok()
                .filter(|number| *number > 0)?,
        };
        // Only what `name` writes: no "-007", no "-+7".
        (number == 0 || name(&install, kind, number) == found).then_some((kind, number))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_its_own_names() {
        for kind in [Kind::Old, Kind::New] {
            for number in [1, 2, 10, u32::MAX] {
                let name = name("pytty", kind, number);
                assert_eq!(parse("pytty", &name), Some((kind, number)), "{name}");
                assert_eq!(parse("PyTTY", &name.to_uppercase()), Some((kind, number)));
            }
        }
        assert_eq!(name("pytty", Kind::Old, 3), "pytty.pytty-setup-old-3");
        assert_eq!(name("My App", Kind::New, 1), "My App.pytty-setup-new-1");
    }

    #[test]
    fn reads_the_names_of_earlier_setups() {
        assert_eq!(
            parse("pytty", "pytty.pytty-setup-old"),
            Some((Kind::Old, 0))
        );
        assert_eq!(
            parse("pytty", "pytty.pytty-setup-new"),
            Some((Kind::New, 0))
        );
    }

    #[test]
    fn leaves_the_folders_of_others_alone() {
        for other in [
            "pytty",
            "pytty2",
            "pytty.old",
            "pytty-setup-old-1",
            "pytty.pytty-setup",
            "pytty.pytty-setup-older",
            "pytty.pytty-setup-old-",
            "pytty.pytty-setup-old-0",
            "pytty.pytty-setup-old-01",
            "pytty.pytty-setup-old-+1",
            "pytty.pytty-setup-old-1 - Copy",
            "pytty.pytty-setup-old-1.zip",
            "pytty.pytty-setup-old-mine",
            "pytty.pytty-setup-old-4294967296",
            "x.pytty.pytty-setup-old-1",
            "pytty2.pytty-setup-old-1",
        ] {
            assert_eq!(parse("pytty", other), None, "{other}");
        }
    }
}
