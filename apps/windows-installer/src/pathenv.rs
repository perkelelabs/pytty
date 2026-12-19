//! Editing the user's PATH value (`HKCU\Environment\Path`) as text. Only entries naming
//! pytty's `bin` folder are touched; everything else keeps its text, order and empty slots.
//! The registry side (`win/reg.rs`) keeps the value's type (REG_EXPAND_SZ or REG_SZ) and
//! broadcasts the change.

/// Expands `%VARIABLES%` (ExpandEnvironmentStringsW on Windows) so `%LOCALAPPDATA%\...`
/// entries compare equal to the folder they name.
pub type Expand<'a> = &'a dyn Fn(&str) -> String;

/// `path` with `entry` at the end unless an equivalent entry is there already, and without
/// entries equivalent to `stale` (the bin folder of an install that moved). `None`: unchanged.
pub fn with_entry(path: &str, entry: &str, stale: &[&str], expand: Expand) -> Option<String> {
    let stale: Vec<&str> = stale
        .iter()
        .copied()
        .filter(|old| !same(old, entry, expand))
        .collect();
    let pruned = without(path, &stale, expand);
    let current = pruned.as_deref().unwrap_or(path);
    if current.split(';').any(|item| same(item, entry, expand)) {
        return pruned;
    }
    let mut out = current.to_string();
    if !out.is_empty() && !out.ends_with(';') {
        out.push(';');
    }
    out.push_str(entry);
    Some(out)
}

/// `path` without the entries equivalent to any of `entries`. `None`: unchanged.
pub fn without(path: &str, entries: &[&str], expand: Expand) -> Option<String> {
    let all: Vec<&str> = path.split(';').collect();
    let kept: Vec<&str> = all
        .iter()
        .copied()
        .filter(|item| !entries.iter().any(|entry| same(item, entry, expand)))
        .collect();
    (kept.len() != all.len()).then(|| kept.join(";"))
}

/// The same folder: ignoring case, quotes, slashes' direction, trailing separators, and
/// environment variables.
fn same(a: &str, b: &str, expand: Expand) -> bool {
    let (na, nb) = (normalize(a), normalize(b));
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    na == nb || normalize(&expand(a)) == normalize(&expand(b))
}

fn normalize(entry: &str) -> String {
    entry
        .trim()
        .trim_matches('"')
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIN: &str = r"C:\Users\u\AppData\Local\Programs\pytty\bin";

    fn expand(text: &str) -> String {
        text.replace("%LOCALAPPDATA%", r"C:\Users\u\AppData\Local")
            .replace("%USERPROFILE%", r"C:\Users\u")
    }

    fn add(path: &str) -> Option<String> {
        with_entry(path, BIN, &[], &expand)
    }

    fn remove(path: &str) -> Option<String> {
        without(path, &[BIN], &expand)
    }

    #[test]
    fn appends_at_the_end() {
        assert_eq!(add("").as_deref(), Some(BIN));
        assert_eq!(
            add(r"C:\a;%USERPROFILE%\b").unwrap(),
            format!(r"C:\a;%USERPROFILE%\b;{BIN}")
        );
        assert_eq!(add(r"C:\a;").unwrap(), format!(r"C:\a;{BIN}"));
    }

    #[test]
    fn keeps_an_equivalent_entry_where_it_is() {
        for present in [
            format!(r"{BIN};C:\a"),
            format!(r"C:\a;{}\;C:\b", BIN.to_uppercase()),
            format!(r#"C:\a;"{BIN}""#),
            r"C:\a;%LOCALAPPDATA%\Programs\pytty\bin".to_string(),
            BIN.replace('\\', "/"),
        ] {
            assert_eq!(add(&present), None, "{present}");
        }
    }

    #[test]
    fn removes_only_pytty() {
        assert_eq!(remove(&format!(r"C:\a;{BIN};C:\b")).unwrap(), r"C:\a;C:\b");
        assert_eq!(remove(BIN).unwrap(), "");
        assert_eq!(
            remove(&format!(r"C:\a;;{BIN}\;%USERPROFILE%\x;")).unwrap(),
            r"C:\a;;%USERPROFILE%\x;"
        );
        assert_eq!(
            remove(r"C:\a;%LOCALAPPDATA%\Programs\pytty\bin").unwrap(),
            r"C:\a"
        );
        assert_eq!(remove(r"C:\a;C:\pytty\bin"), None);
        assert_eq!(remove(""), None);
        // Every copy goes (a second install over a hand-added entry).
        assert_eq!(remove(&format!("{BIN};C:\\a;{BIN}")).unwrap(), r"C:\a");
    }

    #[test]
    fn add_then_remove_restores_the_text() {
        for original in [
            "",
            r"C:\a",
            r"C:\a;;%USERPROFILE%\b",
            r"%USERPROFILE%\x;C:\y",
        ] {
            let added = add(original).unwrap();
            assert_eq!(remove(&added).unwrap(), original, "{original:?}");
        }
    }

    #[test]
    fn moving_the_install_replaces_its_entry() {
        let old = r"C:\old\pytty\bin";
        let path = format!(r"C:\a;{old};C:\b");
        assert_eq!(
            with_entry(&path, BIN, &[old], &expand).unwrap(),
            format!(r"C:\a;C:\b;{BIN}")
        );
        // Upgrading in place: the stale folder is the new one, so nothing changes.
        assert_eq!(
            with_entry(&format!(r"C:\a;{BIN}"), BIN, &[BIN], &expand),
            None
        );
    }
}
