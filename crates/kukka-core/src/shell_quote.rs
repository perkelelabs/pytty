//! Quoting of the text a frontend types on the user's behalf (files dropped on a pane, the
//! clipboard of Paste Escaped), so that every frontend writes the same text. The rule
//! depends on the shell that reads the text: POSIX shells, cmd or PowerShell. Text that no
//! rule can make safe, or that holds a control character, must be confirmed by the user
//! before it is typed.

/// The shell that reads a dropped path or an escaped paste.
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
    /// The best guess of the shell that reads the pane's input, from the name of its
    /// foreground program and the names of every program started under its shell: wsl or
    /// ssh anywhere in the tree means POSIX (what they run reads the text), else the
    /// foreground program decides (`cmd.exe`, `pwsh`, a POSIX shell), else `Unknown`.
    /// It only picks the quoting; whether to confirm does not depend on it.
    pub fn detect<'a>(foreground: Option<&str>, all: impl IntoIterator<Item = &'a str>) -> Self {
        let stem = |name: &str| {
            let name = name.to_ascii_lowercase();
            name.strip_suffix(".exe").unwrap_or(&name).to_owned()
        };
        if all
            .into_iter()
            .any(|n| matches!(stem(n).as_str(), "wsl" | "ssh"))
        {
            return Self::Posix;
        }
        match foreground.map(stem).as_deref() {
            Some("cmd") => Self::Cmd,
            Some("powershell" | "pwsh") => Self::PowerShell,
            Some("bash" | "sh" | "zsh" | "fish" | "dash") => Self::Posix,
            _ => Self::Unknown,
        }
    }
}

/// Text to type for dropped paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedPaths {
    /// Each path quoted, joined with single spaces (no trailing space).
    pub text: String,
    /// Show [`WARNING`] and a [`preview`] of `text` and ask before typing it: a path has a
    /// control character, or (on Windows, whatever the detected shell) a character that
    /// cmd, PowerShell or a POSIX shell may expand even inside the quotes, a `"`, which
    /// ends the quotes of cmd, or `|`, `<` or `>`, which cmd reads in the single quotes of
    /// the other shells.
    pub confirm: bool,
}

/// What a dialog says when [`DroppedPaths::confirm`] is set or a [`QuotedPaste`] needs
/// confirmation.
pub const WARNING: &str = "This text contains characters that a shell may run as a command.";

/// What [`crate::Workspace::paste_escaped`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuotedPaste {
    /// The quoted text went to the pane (or there was nothing to paste).
    Pasted,
    /// Nothing was typed. Show [`WARNING`] and a [`preview`] of this quoted text, and when
    /// the user says yes, give it to [`crate::Workspace::paste_unchecked`].
    NeedsConfirmation(String),
}

/// Each path quoted for `shell`, joined with spaces. `windows`: the host is Windows, where
/// the detection of the shell can be wrong (a lingering child process), so a path with any
/// character that some shell expands in quotes is always confirmed. A path can be any text
/// (Paste Escaped quotes the clipboard as one path).
pub fn quote_dropped<'a>(
    shell: Shell,
    windows: bool,
    paths: impl IntoIterator<Item = &'a str>,
) -> DroppedPaths {
    let risky = |c: char| {
        matches!(
            c,
            '$' | '`' | '%' | '!' | '&' | '^' | '\'' | '"' | '|' | '<' | '>' | '\u{2018}'
                ..='\u{201f}'
        )
    };
    let mut text = Vec::new();
    let mut confirm = false;
    for path in paths {
        confirm |= path.chars().any(char::is_control) || (windows && path.chars().any(risky));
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

/// `text` for a confirmation dialog: control characters visible (`^A`, `\r`, `\n`) and a
/// long text cut in the middle, so that the end of a long name stays visible.
pub fn preview(text: &str) -> String {
    const KEEP: usize = 150;
    let show = |chars: &[char]| -> String {
        chars
            .iter()
            .map(|&c| match c {
                '\n' => "\\n".to_owned(),
                '\r' => "\\r".to_owned(),
                '\t' => "\\t".to_owned(),
                '\x7f' => "^?".to_owned(),
                c if c.is_ascii_control() => format!("^{}", char::from(c as u8 + 64)),
                c if c.is_control() => format!("\\u{{{:x}}}", c as u32),
                c => c.to_string(),
            })
            .collect()
    };
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 2 * KEEP {
        show(&chars)
    } else {
        format!(
            "{} \u{2026} {}",
            show(&chars[..KEEP]),
            show(&chars[chars.len() - KEEP..])
        )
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
/// character that a shell treats specially. A Windows path cannot contain `"`, `<`, `>` or
/// `|`; other text can, and [`quote_dropped`] confirms a `"`, which ends the quotes.
fn quote_double(s: &str) -> String {
    if s.chars()
        .any(|c| c.is_whitespace() || "&()[]{}^=;!'+,`~@#$%<>|\"".contains(c))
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
        let d = quote_dropped(shell, true, [path]);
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
            quote_dropped(Shell::Posix, false, ["/a b", "/c"]).text,
            "'/a b' /c"
        );
        assert_eq!(quote_dropped(Shell::Posix, false, []).text, "");
        assert!(!quote_dropped(Shell::Posix, false, ["/it's $x"]).confirm);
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
    }

    #[test]
    fn windows_confirms_whatever_the_detected_shell() {
        for shell in [Shell::Posix, Shell::Cmd, Shell::PowerShell, Shell::Unknown] {
            for path in [
                r"C:\dl\$(calc).txt",
                r"C:\a`b",
                r"C:\%PATH%",
                r"C:\a!b",
                r"C:\a&calc&.txt",
                r"C:\a^b",
                r"C:\it's",
                "a\u{201d};calc;\u{201c}.txt",
            ] {
                assert!(dropped(shell, path).1, "{shell:?} {path}");
            }
            assert!(!dropped(shell, r"C:\My Files\a.txt").1, "{shell:?}");
        }
    }

    #[test]
    fn powershell() {
        assert_eq!(
            dropped(Shell::PowerShell, r"C:\a.txt"),
            (r"C:\a.txt".into(), false)
        );
        assert_eq!(
            dropped(Shell::PowerShell, r"C:\dl\$(calc).txt").0,
            r"'C:\dl\$(calc).txt'"
        );
        assert_eq!(dropped(Shell::PowerShell, "it's").0, "'it''s'");
        assert_eq!(
            dropped(Shell::PowerShell, "a\u{2019};calc;\u{2018}.txt").0,
            "'a\u{2019}\u{2019};calc;\u{2018}\u{2018}.txt'"
        );
    }

    /// Paste Escaped quotes any text as one argument: what each shell reads back is the
    /// text, and nothing can end the quotes without a question.
    #[test]
    fn an_escaped_paste_is_one_argument_for_each_shell() {
        let text = r#"it's $HOME "x" a|b>c"#;
        let quoted = |shell, windows| quote_dropped(shell, windows, [text]);
        assert_eq!(
            quoted(Shell::Posix, false),
            DroppedPaths {
                text: r#"'it'\''s $HOME "x" a|b>c'"#.into(),
                confirm: false,
            }
        );
        assert_eq!(
            quoted(Shell::PowerShell, true).text,
            r#"'it''s $HOME "x" a|b>c'"#
        );
        // cmd has no escape for `"` in quotes: the `"` asks first.
        assert_eq!(quoted(Shell::Cmd, true).text, format!("\"{text}\""));
        for shell in [Shell::Posix, Shell::Cmd, Shell::PowerShell, Shell::Unknown] {
            assert!(quoted(shell, true).confirm, "{shell:?}");
            assert!(dropped(shell, r#"x" | calc"#).1, "{shell:?}");
        }
        // cmd and an unknown program read a pipe or a redirection outside quotes.
        for shell in [Shell::Cmd, Shell::Unknown] {
            assert_eq!(dropped(shell, "a|b").0, r#""a|b""#);
            assert_eq!(dropped(shell, "a<b>c").0, r#""a<b>c""#);
        }
        // A cmd pane taken for another shell (a lingering wsl.exe) types `'a|calc|b'`, and
        // cmd runs calc: on Windows a pipe or a redirection always asks first.
        for shell in [Shell::Posix, Shell::Cmd, Shell::PowerShell, Shell::Unknown] {
            assert!(dropped(shell, "a|calc|b").1, "{shell:?}");
            assert!(dropped(shell, "a>b").1, "{shell:?}");
            assert!(
                !quote_dropped(shell, false, ["a|calc|b"]).confirm,
                "{shell:?}"
            );
        }
    }

    #[test]
    fn control_characters_need_confirmation() {
        for shell in [Shell::Posix, Shell::Cmd, Shell::PowerShell, Shell::Unknown] {
            for windows in [false, true] {
                assert!(quote_dropped(shell, windows, ["a\x01\x0bb\rc"]).confirm);
                assert!(quote_dropped(shell, windows, ["a\nb"]).confirm);
            }
        }
        assert!(!quote_dropped(Shell::Posix, false, ["/a b"]).confirm);
    }

    #[test]
    fn shell_detection() {
        use Shell::*;
        assert_eq!(Shell::detect(Some("CMD.EXE"), ["cmd.exe"]), Cmd);
        assert_eq!(Shell::detect(Some("pwsh.exe"), ["pwsh.exe"]), PowerShell);
        assert_eq!(Shell::detect(Some("vim.exe"), ["vim.exe"]), Unknown);
        assert_eq!(Shell::detect(None, []), Unknown);
        // wsl or ssh anywhere in the tree wins, whatever runs last (wslhost, a lingering cmd).
        assert_eq!(
            Shell::detect(Some("wslhost.exe"), ["wsl.exe", "wslhost.exe"]),
            Posix
        );
        assert_eq!(
            Shell::detect(Some("cmd.exe"), ["ssh.exe", "cmd.exe"]),
            Posix
        );
    }

    #[test]
    fn preview_shows_controls_and_cuts_the_middle() {
        assert_eq!(preview("a\x01\x0bb\r\nc\x7f"), r"a^A^Kb\r\nc^?");
        assert_eq!(preview("short"), "short");
        let long = format!("{}MIDDLE{}", "a".repeat(200), "z".repeat(200));
        let p = preview(&long);
        assert!(p.starts_with("aaa") && p.ends_with("zzz") && !p.contains("MIDDLE"));
        assert!(p.contains('\u{2026}'));
    }
}
