//! POSIX shell quoting for text the frontend types on the user's behalf (dropped files).

/// Quotes `s` for a POSIX shell, leaving obviously safe words untouched.
pub fn quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%=".contains(c));
    if safe {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Quotes each path and joins them with spaces, with a trailing space so typing can continue.
pub fn quote_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for path in paths {
        out.push_str(&quote(path));
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote("/tmp/a.txt"), "/tmp/a.txt");
        assert_eq!(quote("/tmp/my file"), "'/tmp/my file'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote_paths(["/a b", "/c"]), "'/a b' /c ");
    }
}
