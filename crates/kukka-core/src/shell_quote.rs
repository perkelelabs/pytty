//! Quoting of the paths a frontend types on the user's behalf (files dropped on a pane), so
//! that every frontend writes the same text. One rule for POSIX shells, one for Windows
//! shells (cmd and PowerShell).

/// Quotes `s` as one word for a POSIX shell (sh, bash, zsh, fish): safe words stay as they
/// are, anything else goes in single quotes with each `'` written as `'\''`. Single quotes
/// keep newlines literal, unlike a backslash.
pub fn quote_posix(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%=".contains(c));
    if safe {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Quotes `s` as one word for cmd or PowerShell: double quotes when it has white space or a
/// character that either shell treats specially. A Windows path cannot contain `"`.
/// ponytail: `$` and a backtick still expand inside double quotes in PowerShell; a path with
/// them needs single quotes there, and cmd cannot tell the two shells apart.
pub fn quote_windows(s: &str) -> String {
    if s.chars()
        .any(|c| c.is_whitespace() || "&()[]{}^=;!'+,`~@#$%".contains(c))
    {
        format!("\"{s}\"")
    } else {
        s.to_owned()
    }
}

/// Each path quoted for a POSIX shell, joined with single spaces.
pub fn quote_paths_posix<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
    join(paths, quote_posix)
}

/// Each path quoted for cmd or PowerShell, joined with single spaces.
pub fn quote_paths_windows<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
    join(paths, quote_windows)
}

fn join<'a>(paths: impl IntoIterator<Item = &'a str>, quote: fn(&str) -> String) -> String {
    paths.into_iter().map(quote).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix() {
        assert_eq!(quote_posix("/tmp/a.txt"), "/tmp/a.txt");
        assert_eq!(quote_posix("/tmp/my file"), "'/tmp/my file'");
        assert_eq!(quote_posix("it's"), r"'it'\''s'");
        assert_eq!(quote_posix(""), "''");
        assert_eq!(quote_posix("a\nb"), "'a\nb'");
        assert_eq!(quote_posix("$HOME/`x`;&"), "'$HOME/`x`;&'");
        assert_eq!(quote_posix("é"), "'é'");
        assert_eq!(quote_paths_posix(["/a b", "/c"]), "'/a b' /c");
        assert_eq!(quote_paths_posix([]), "");
    }

    #[test]
    fn windows() {
        assert_eq!(quote_windows(r"C:\Users\me\a.txt"), r"C:\Users\me\a.txt");
        assert_eq!(
            quote_windows(r"C:\My Files\a.txt"),
            r#""C:\My Files\a.txt""#
        );
        assert_eq!(quote_windows(r"C:\a&b"), r#""C:\a&b""#);
        assert_eq!(quote_windows(r"C:\a(1)"), r#""C:\a(1)""#);
        assert_eq!(
            quote_paths_windows([r"C:\a b", r"D:\c"]),
            r#""C:\a b" D:\c"#
        );
    }
}
