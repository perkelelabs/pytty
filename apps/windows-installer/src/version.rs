//! What installing this version means next to what is installed (semver precedence).

use std::cmp::Ordering;

use semver::Version;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing installed.
    Fresh,
    /// An older version, or one whose version cannot be read.
    Upgrade,
    /// The same version again (repairs a damaged install).
    Same,
    /// A newer version is installed: replacing it needs consent (`--allow-downgrade`).
    Downgrade,
}

/// `installed`: the registered `DisplayVersion`, if any.
pub fn change(installed: Option<&str>, ours: &str) -> Change {
    let Some(installed) = installed.map(str::trim).filter(|v| !v.is_empty()) else {
        return Change::Fresh;
    };
    match (Version::parse(installed), Version::parse(ours)) {
        (Ok(old), Ok(new)) => match old.cmp_precedence(&new) {
            Ordering::Less => Change::Upgrade,
            Ordering::Equal => Change::Same,
            Ordering::Greater => Change::Downgrade,
        },
        _ => Change::Upgrade,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_by_semver_precedence() {
        assert_eq!(change(None, "0.1.0"), Change::Fresh);
        assert_eq!(change(Some(" "), "0.1.0"), Change::Fresh);
        assert_eq!(change(Some("0.1.0"), "0.2.0"), Change::Upgrade);
        assert_eq!(change(Some("0.9.0"), "0.10.0"), Change::Upgrade);
        assert_eq!(change(Some("0.2.0"), "0.2.0"), Change::Same);
        assert_eq!(change(Some("0.2.0+abc"), "0.2.0"), Change::Same);
        assert_eq!(change(Some("1.0.0"), "0.9.9"), Change::Downgrade);
        assert_eq!(
            change(Some("0.2.0-beta.2"), "0.2.0-beta.10"),
            Change::Upgrade
        );
        assert_eq!(change(Some("0.2.0-beta.1"), "0.2.0"), Change::Upgrade);
        assert_eq!(change(Some("0.2.0"), "0.2.0-rc.1"), Change::Downgrade);
    }

    #[test]
    fn unreadable_versions_are_replaced() {
        assert_eq!(change(Some("1.0"), "0.1.0"), Change::Upgrade);
        assert_eq!(change(Some("garbage"), "0.1.0"), Change::Upgrade);
    }
}
