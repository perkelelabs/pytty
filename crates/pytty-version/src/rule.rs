//! Shared with build.rs.

/// The version to show: `release` (the workspace version) for a clean tree at the tag
/// `v<release>`, else `git-<commit>`, with `-dirty` for changes after that commit, else `dev`.
///
/// `describe` is what git says about the source tree, empty when git says nothing:
/// `git describe --tags --always --long --dirty --abbrev=10 --match v<release>`.
pub fn version(release: &str, describe: &str) -> String {
    if describe.is_empty() {
        return "dev".to_owned();
    }
    let (described, dirty) = match describe.strip_suffix("-dirty") {
        Some(described) => (described, "-dirty"),
        None => (describe, ""),
    };
    if dirty.is_empty() && described.starts_with(&format!("v{release}-0-g")) {
        return release.to_owned();
    }
    let commit = described
        .rsplit_once("-g")
        .map_or(described, |(_tag, commit)| commit);
    format!("git-{commit}{dirty}")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn the_clean_tag_is_the_release() {
        assert_eq!(version("0.1.0", "v0.1.0-0-g4ec246b4f4"), "0.1.0");
    }

    #[test]
    fn changes_on_the_tag_are_not_the_release() {
        assert_eq!(
            version("0.1.0", "v0.1.0-0-g4ec246b4f4-dirty"),
            "git-4ec246b4f4-dirty"
        );
    }

    #[test]
    fn a_commit_after_the_tag_is_not_the_release() {
        assert_eq!(version("0.1.0", "v0.1.0-12-g4ec246b4f4"), "git-4ec246b4f4");
    }

    #[test]
    fn the_tag_of_another_version_is_not_the_release() {
        for tag in ["v0.2.0", "v0.1.0-rc1", "v0.1.00", "0.1.0"] {
            let describe = format!("{tag}-0-g4ec246b4f4");
            assert_eq!(version("0.1.0", &describe), "git-4ec246b4f4", "{tag}");
        }
    }

    #[test]
    fn without_a_tag_the_commit_is_the_version() {
        assert_eq!(version("0.1.0", "4ec246b4f4"), "git-4ec246b4f4");
        assert_eq!(version("0.1.0", "4ec246b4f4-dirty"), "git-4ec246b4f4-dirty");
    }

    #[test]
    fn without_git_the_version_is_dev() {
        assert_eq!(version("0.1.0", ""), "dev");
    }
}
