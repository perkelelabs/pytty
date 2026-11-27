//! Quoting of the paths a frontend types on the user's behalf (files dropped on a pane), so
//! that every frontend writes the same text. The rule depends on the shell that reads the
//! text: POSIX shells, cmd or PowerShell. A path that no rule can make safe, or that holds a
//! control character, must be confirmed by the user before it is typed.

/// The shell that reads a dropped path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    /// sh, bash, zsh, fish: also what runs behind wsl.exe and ssh.
    Posix,
    Cmd,
    PowerShell,
    /// A program on Windows that is none of the above.
    Unknown,
}

impl Shell {
    /// The shell for the name of a pane's foreground program (`cmd.exe`, `pwsh`), or
    /// `fallback` for any other program.
    pub fn from_program(name: &str, fallback: Self) -> Self {
        let name = name.to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "cmd" => Self::Cmd,
            "powershell" | "pwsh" => Self::PowerShell,
            "wsl" | "ssh" | "bash" | "sh" | "zsh" | "fish" | "dash" => Self::Posix,
            _ => fallback,
        }
    }
}

/// Text to type for dropped paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedPaths {
    /// Each path quoted, joined with single spaces (no trailing space).
    pub text: String,
    /// Show `text` to the user and ask before typing it: a path has a control character, or
    /// a character that the shell would expand even inside the quotes.
    pub confirm: bool,
}

/// Each path quoted for `shell`, joined with spaces.
pub fn quote_dropped<'a>(shell: Shell, paths: impl IntoIterator<Item = &'a str>) -> DroppedPaths {
    let mut text = Vec::new();
    let mut confirm = false;
    for path in paths {
        confirm |= path.chars().any(char::is_control) || expands_when_quoted(shell, path);
        text.push(match shell {
            Shell::Posix => quote_posix(path),
            Shell::PowerShell => quote_powershell(path),
            Shell::Cmd | Shell::Unknown => quote_double(path),
        });
    }
    DroppedPaths {
        text: text.join(" "),
        confirm,
    }
}

/// Whether quoting for `shell` leaves something that the shell still expands or reads as a
/// quote: cmd expands `%`; an unknown shell may be PowerShell (`$(...)`, backtick, curly
/// double quotes) or something behind wsl or ssh.
fn expands_when_quoted(shell: Shell, path: &str) -> bool {
    match shell {
        Shell::Cmd => path.contains('%'),
        Shell::Unknown => path
            .chars()
            .any(|c| matches!(c, '$' | '`' | '%' | '\u{201c}'..='\u{201f}')),
        Shell::Posix | Shell::PowerShell => false,
    }
}

/// Quotes `s` as one word for a POSIX shell (sh, bash, zsh, fish): safe words stay as they
/// are, anything else goes in single quotes. Inside the quotes there is no backslash and no
/// `'`, because fish reads `\'` and `\\` as escapes there: `'` is written `'\''` and `\` is
/// written `'\\'`, outside the quotes. `=` is not safe: zsh expands a word that starts with
/// it.
pub fn quote_posix(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c));
    if safe {
        s.to_owned()
    } else {
        let mut out = String::from("'");
        for c in s.chars() {
            match c {
                '\'' => out.push_str(r"'\''"),
                '\\' => out.push_str(r"'\\'"),
                c => out.push(c),
            }
        }
        out.push('\'');
        out
    }
}

/// Single quotes for PowerShell: nothing expands inside. A `'` is doubled, and so are the
/// curly quotes U+2018 to U+201B, which PowerShell reads as single quotes too.
fn quote_powershell(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "\\/:._-".contains(c));
    if safe {
        return s.to_owned();
    }
    let mut out = String::from("'");
    for c in s.chars() {
        out.push(c);
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// Double quotes for cmd, and for an unknown Windows shell, when `s` has white space or a
/// character that a shell treats specially. A Windows path cannot contain `"`.
fn quote_double(s: &str) -> String {
    if s.chars()
        .any(|c| c.is_whitespace() || "&()[]{}^=;!'+,`~@#$%".contains(c))
    {
        format!("\"{s}\"")
    } else {
        s.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dropped(shell: Shell, path: &str) -> (String, bool) {
        let d = quote_dropped(shell, [path]);
        (d.text, d.confirm)
    }

    #[test]
    fn posix() {
        assert_eq!(quote_posix("/tmp/a.txt"), "/tmp/a.txt");
        assert_eq!(quote_posix("/tmp/my file"), "'/tmp/my file'");
        assert_eq!(quote_posix("it's"), r"'it'\''s'");
        assert_eq!(quote_posix(""), "''");
        assert_eq!(quote_posix("a\nb"), "'a\nb'");
        assert_eq!(quote_posix("$HOME/`x`;&"), "'$HOME/`x`;&'");
        assert_eq!(quote_posix("é"), "'é'");
        // No backslash or quote is left inside single quotes (fish escapes).
        assert_eq!(quote_posix(r"a\"), r"'a'\\''");
        assert_eq!(quote_posix(r"\'"), r"''\\''\'''");
        assert_eq!(quote_posix(r"\\'"), r"''\\''\\''\'''");
        assert_eq!(
            quote_posix(r"/t/\';echo PWNED;#"),
            r"'/t/'\\''\'';echo PWNED;#'"
        );
        // zsh expands =ls to the path of ls.
        assert_eq!(quote_posix("=ls"), "'=ls'");
        assert_eq!(
            quote_dropped(Shell::Posix, ["/a b", "/c"]).text,
            "'/a b' /c"
        );
        assert_eq!(quote_dropped(Shell::Posix, []).text, "");
    }

    #[test]
    fn cmd_and_unknown() {
        assert_eq!(
            dropped(Shell::Cmd, r"C:\a.txt"),
            (r"C:\a.txt".into(), false)
        );
        assert_eq!(
            dropped(Shell::Cmd, r"C:\My Files\a.txt"),
            (r#""C:\My Files\a.txt""#.into(), false)
        );
        assert_eq!(dropped(Shell::Cmd, r"C:\a&b").0, r#""C:\a&b""#);
        assert!(dropped(Shell::Cmd, r"C:\%PATH%").1);
        assert!(!dropped(Shell::Cmd, r"C:\$(calc).txt").1);
        // Unknown: could be PowerShell, so what it expands in double quotes is confirmed.
        for path in [
            r"C:\dl\$(calc).txt",
            r"C:\a`b",
            "a\u{201d};calc;\u{201c}.txt",
        ] {
            assert!(dropped(Shell::Unknown, path).1, "{path}");
        }
        assert!(!dropped(Shell::Unknown, r"C:\My Files\a.txt").1);
    }

    #[test]
    fn powershell() {
        assert_eq!(
            dropped(Shell::PowerShell, r"C:\a.txt"),
            (r"C:\a.txt".into(), false)
        );
        assert_eq!(
            dropped(Shell::PowerShell, r"C:\dl\$(calc).txt"),
            (r"'C:\dl\$(calc).txt'".into(), false)
        );
        assert_eq!(dropped(Shell::PowerShell, "it's").0, "'it''s'");
        assert_eq!(
            dropped(Shell::PowerShell, "a\u{2019};calc;\u{2018}.txt").0,
            "'a\u{2019}\u{2019};calc;\u{2018}\u{2018}.txt'"
        );
    }

    #[test]
    fn control_characters_need_confirmation() {
        for shell in [Shell::Posix, Shell::Cmd, Shell::PowerShell, Shell::Unknown] {
            assert!(dropped(shell, "a\x01\x0bb\rc").1, "{shell:?}");
            assert!(dropped(shell, "a\nb").1, "{shell:?}");
        }
        assert!(!dropped(Shell::Posix, "/a b").1);
    }

    #[test]
    fn shell_of_a_program() {
        use Shell::*;
        assert_eq!(Shell::from_program("CMD.EXE", Unknown), Cmd);
        assert_eq!(Shell::from_program("pwsh.exe", Unknown), PowerShell);
        assert_eq!(Shell::from_program("powershell", Unknown), PowerShell);
        assert_eq!(Shell::from_program("wsl.exe", Unknown), Posix);
        assert_eq!(Shell::from_program("ssh.exe", Unknown), Posix);
        assert_eq!(Shell::from_program("vim.exe", Unknown), Unknown);
    }
}
