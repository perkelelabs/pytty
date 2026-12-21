//! Pure, platform-independent parsing and environment diffing for [`ProcessCommand`].
//!
//! Each OS backend reads raw process arguments and environment variables (Linux `/proc`,
//! macOS `KERN_PROCARGS2`, Windows PEB) and passes them here so parsing and ephemeral
//! filtering behave identically and are unit-tested on every host.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// How a running process was started: its command line and environment changes relative
/// to the host baseline environment (with ephemeral desktop/terminal variables omitted).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessCommand {
    /// Command arguments (`argv[0]`, `argv[1]`, ...).
    pub argv: Vec<String>,
    /// Executable path when known (Linux `/proc/<pid>/exe`, macOS `KERN_PROCARGS2`
    /// exec path, Windows PEB `ImagePathName`).
    pub exe: Option<PathBuf>,
    /// Environment variables added or changed compared to the host baseline, sorted by
    /// variable name.
    pub env: Vec<(String, String)>,
    /// Host baseline environment variables explicitly unset in the process, sorted by
    /// variable name.
    pub env_remove: Vec<String>,
}

/// Current process's environment, skipping any non-UTF-8 keys or values instead of
/// panicking like [`std::env::vars`].
pub fn current_env_baseline() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

fn has_ascii_prefix_ignore_case(key: &str, prefix: &[u8]) -> bool {
    key.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Environment variables that are tied to a single terminal, shell depth, or boot
/// session and must never be carried across restarts or reboots.
pub fn is_ephemeral_env_key(key: &str) -> bool {
    if key.is_empty() || key.starts_with('=') {
        return true;
    }
    const EPHEMERAL_PREFIXES: &[&[u8]] = &[
        b"PYTTY_",
        b"TYTTYY_",
        b"DIRENV_",
        b"KITTY_",
        b"ALACRITTY_",
        b"KONSOLE_",
        b"GNOME_TERMINAL_",
    ];
    if EPHEMERAL_PREFIXES
        .iter()
        .any(|prefix| has_ascii_prefix_ignore_case(key, prefix))
    {
        return true;
    }
    const EPHEMERAL: &[&str] = &[
        // Shell & terminal runtime noise.
        "SHLVL",
        "PWD",
        "OLDPWD",
        "_",
        "COLUMNS",
        "LINES",
        "TERM",
        "COLORTERM",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "TERM_SESSION_ID",
        "WINDOWID",
        "ITERM_SESSION_ID",
        "WT_SESSION",
        "WT_PROFILE_ID",
        "VTE_VERSION",
        "PPID",
        "UID",
        "EUID",
        "RANDOM",
        "SECONDS",
        "LINENO",
        // Terminal multiplexer / SSH / GPG session bindings.
        "GPG_TTY",
        "SSH_TTY",
        "SSH_CONNECTION",
        "SSH_CLIENT",
        "TMUX",
        "TMUX_PANE",
        "STY",
        // Desktop / display / bus / agent sockets that are invalid after a reboot.
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "XAUTHORITY",
        "DBUS_SESSION_BUS_ADDRESS",
        "SSH_AUTH_SOCK",
        "SSH_AGENT_PID",
        "GPG_AGENT_INFO",
        "XDG_RUNTIME_DIR",
        "XDG_SESSION_ID",
        "XDG_SESSION_COOKIE",
        "XDG_VTNR",
        "XDG_SEAT",
        "XDG_ACTIVATION_TOKEN",
        "SESSION_MANAGER",
        "GNOME_DESKTOP_SESSION_ID",
        "DESKTOP_STARTUP_ID",
        "INVOCATION_ID",
        "JOURNAL_STREAM",
        "SYSTEMD_EXEC_PID",
        "MANAGERPID",
        "NOTIFY_SOCKET",
        "LISTEN_PID",
        "LISTEN_FDS",
        "LISTEN_FDNAMES",
        "FLATPAK_ID",
        "FLATPAK_SANDBOX_DIR",
        // macOS launchd / XPC session metadata.
        "XPC_SERVICE_NAME",
        "XPC_FLAGS",
        "LaunchInstanceID",
        "SECURITYSESSIONID",
        "Apple_PubSub_Socket_Render",
        "__CF_USER_TEXT_ENCODING",
        "__CFBundleIdentifier",
    ];
    EPHEMERAL
        .iter()
        .any(|known| key.eq_ignore_ascii_case(known))
}

/// Compute `(added_or_changed, removed)` for `process_env` relative to `baseline_env`,
/// omitting ephemeral session/boot variables. Output lists are sorted deterministically
/// so repeated checkpoints produce byte-identical state files.
pub fn diff_env(
    process_env: &[(String, String)],
    baseline_env: &[(String, String)],
    case_insensitive: bool,
) -> (Vec<(String, String)>, Vec<String>) {
    let normalize = |key: &str| {
        if case_insensitive {
            key.to_ascii_uppercase()
        } else {
            key.to_owned()
        }
    };

    let mut baseline: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    for (key, value) in baseline_env {
        if !is_ephemeral_env_key(key) {
            baseline.insert(normalize(key), (key.as_str(), value.as_str()));
        }
    }

    let mut current: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    for (key, value) in process_env {
        if !is_ephemeral_env_key(key) {
            current.insert(normalize(key), (key.as_str(), value.as_str()));
        }
    }

    let mut set: BTreeMap<String, String> = BTreeMap::new();
    for (norm, (key, value)) in &current {
        match baseline.get(norm) {
            Some((_, base_value)) if base_value == value => {}
            _ => {
                set.insert((*key).to_owned(), (*value).to_owned());
            }
        }
    }

    let mut remove: BTreeSet<String> = BTreeSet::new();
    for (norm, (key, _)) in &baseline {
        if !current.contains_key(norm) {
            remove.insert((*key).to_owned());
        }
    }

    (set.into_iter().collect(), remove.into_iter().collect())
}

/// Parse Linux `/proc/<pid>/cmdline` (NUL-separated arguments). Returns `None` if empty
/// or if any argument is not valid UTF-8.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_proc_cmdline(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.is_empty() {
        return None;
    }
    // The kernel terminates every argument with NUL; strip a single trailing NUL so an
    // empty trailing argument before the final NUL is still preserved, while the standard
    // `a\0b\0` produces `["a", "b"]`.
    let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if trimmed.is_empty() {
        return None;
    }
    let mut argv = Vec::new();
    for part in trimmed.split(|&b| b == 0) {
        argv.push(std::str::from_utf8(part).ok()?.to_owned());
    }
    (!argv.is_empty() && !argv[0].is_empty()).then_some(argv)
}

/// Parse Linux `/proc/<pid>/environ` (NUL-separated `KEY=VALUE` pairs). Non-UTF-8 or
/// malformed entries are skipped.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_proc_environ(bytes: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for entry in bytes.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(eq) = entry.iter().position(|&b| b == b'=') else {
            continue;
        };
        if eq == 0 {
            continue;
        }
        if let (Ok(key), Ok(value)) = (
            std::str::from_utf8(&entry[..eq]),
            std::str::from_utf8(&entry[eq + 1..]),
        ) {
            out.push((key.to_owned(), value.to_owned()));
        }
    }
    out
}

/// Parsed output of macOS `sysctl(CTL_KERN, KERN_PROCARGS2, pid)`.
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedProcArgs {
    pub exe: Option<PathBuf>,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub env_terminated: bool,
}

/// Parse a macOS `sysctl(CTL_KERN, KERN_PROCARGS2, pid)` buffer into its executable path,
/// argument vector, environment pairs, and whether the environment block reached its
/// terminating empty string.
///
/// Layout: `argc: i32` (native endian), NUL-terminated `exec_path`, one or more NUL
/// padding bytes, `argc` NUL-terminated `argv` strings, then NUL-terminated `KEY=VALUE`
/// environment strings until an empty string or end of buffer.
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
pub fn parse_procargs2(bytes: &[u8]) -> Option<ParsedProcArgs> {
    if bytes.len() < 4 {
        return None;
    }
    let argc = i32::from_ne_bytes(bytes[..4].try_into().ok()?);
    let argc = usize::try_from(argc)
        .ok()
        .filter(|&n| n > 0 && n <= 65_536)?;
    let mut pos = 4;

    // 1. exec_path (NUL-terminated)
    let end = bytes[pos..].iter().position(|&b| b == 0)?;
    let exe_bytes = &bytes[pos..pos + end];
    let exe = std::str::from_utf8(exe_bytes)
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    pos += end + 1;

    // 2. Skip NUL alignment padding between exec_path and argv[0]. So an empty argv[0] is
    // taken as padding.
    while pos < bytes.len() && bytes[pos] == 0 {
        pos += 1;
    }

    // 3. Read exactly `argc` NUL-terminated argv strings (preserving empty args).
    let mut argv = Vec::with_capacity(argc);
    for _ in 0..argc {
        if pos >= bytes.len() {
            return None;
        }
        let end = bytes[pos..].iter().position(|&b| b == 0)?;
        let arg = std::str::from_utf8(&bytes[pos..pos + end]).ok()?;
        argv.push(arg.to_owned());
        pos += end + 1;
    }
    if argv.first().is_none_or(String::is_empty) {
        return None;
    }

    // 4. Read environment `KEY=VALUE` strings until an empty entry or end of buffer.
    let mut env = Vec::new();
    let mut terminated = false;
    while pos < bytes.len() {
        let Some(end) = bytes[pos..].iter().position(|&b| b == 0) else {
            break;
        };
        if end == 0 {
            terminated = true;
            break;
        }
        let entry = &bytes[pos..pos + end];
        if let Some(eq) = entry.iter().position(|&b| b == b'=')
            && eq > 0
            && let (Ok(key), Ok(value)) = (
                std::str::from_utf8(&entry[..eq]),
                std::str::from_utf8(&entry[eq + 1..]),
            )
        {
            env.push((key.to_owned(), value.to_owned()));
        }
        pos += end + 1;
    }

    Some(ParsedProcArgs {
        exe,
        argv,
        env,
        env_terminated: terminated,
    })
}

/// Split a Windows command line into arguments following `CommandLineToArgvW` / MSVCRT
/// rules (`argv[0]` does not treat backslashes specially; subsequent arguments follow
/// the `2n` / `2n+1` backslash-before-quote rules).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_windows_command_line(line: &str) -> Vec<String> {
    let mut chars = line.chars().peekable();
    while matches!(chars.peek(), Some(' ' | '\t')) {
        chars.next();
    }
    if chars.peek().is_none() {
        return Vec::new();
    }

    let mut args = Vec::new();

    // argv[0]: quotes toggle quoting, backslashes are literal.
    let mut argv0 = String::new();
    let mut in_quotes = false;
    while let Some(&c) = chars.peek() {
        if !in_quotes && matches!(c, ' ' | '\t') {
            break;
        }
        chars.next();
        if c == '"' {
            in_quotes = !in_quotes;
        } else {
            argv0.push(c);
        }
    }
    args.push(argv0);

    // argv[1..]: standard Win32 C runtime quoting rules.
    loop {
        while matches!(chars.peek(), Some(' ' | '\t')) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut arg = String::new();
        let mut in_quotes = false;
        while let Some(&c) = chars.peek() {
            if !in_quotes && matches!(c, ' ' | '\t') {
                break;
            }
            if c == '\\' {
                let mut backslashes = 0usize;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    backslashes += 1;
                }
                if chars.peek() == Some(&'"') {
                    for _ in 0..(backslashes / 2) {
                        arg.push('\\');
                    }
                    if backslashes % 2 == 1 {
                        chars.next();
                        arg.push('"');
                    } else {
                        chars.next();
                        if in_quotes && chars.peek() == Some(&'"') {
                            chars.next();
                            arg.push('"');
                        } else {
                            in_quotes = !in_quotes;
                        }
                    }
                } else {
                    for _ in 0..backslashes {
                        arg.push('\\');
                    }
                }
            } else if c == '"' {
                chars.next();
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                    arg.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            } else {
                chars.next();
                arg.push(c);
            }
        }
        args.push(arg);
    }

    args
}

/// Parse a Windows double-NUL-terminated UTF-16 environment block into `(pairs, terminated)`.
/// `terminated` is `false` when the slice ended before the terminating double NUL (meaning
/// the remote read was truncated and missing keys must not be treated as unset).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_windows_env_block(units: &[u16]) -> (Vec<(String, String)>, bool) {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut terminated = false;
    while pos < units.len() {
        let Some(len) = units[pos..].iter().position(|&u| u == 0) else {
            break;
        };
        if len == 0 {
            terminated = true;
            break;
        }
        let entry = String::from_utf16_lossy(&units[pos..pos + len]);
        if let Some((key, value)) = entry.split_once('=')
            && !key.is_empty()
            && !key.starts_with('=')
        {
            out.push((key.to_owned(), value.to_owned()));
        }
        pos += len + 1;
    }
    (out, terminated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn diff_env_keeps_user_changes_and_drops_ephemeral_vars() {
        let base = pairs(&[
            ("HOME", "/home/me"),
            ("PATH", "/usr/bin:/bin"),
            ("LANG", "en_US.UTF-8"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("SSH_AUTH_SOCK", "/run/user/1000/ssh"),
            ("REMOVE_ME", "old"),
        ]);
        let proc_env = pairs(&[
            ("HOME", "/home/me"),
            ("PATH", "/home/me/.local/bin:/usr/bin:/bin"),
            ("LANG", "en_US.UTF-8"),
            ("CLAUDE_CONFIG_DIR", "/home/me/.claude-work"),
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("PYTTY_PANE", "42"),
            ("PYTTY_SOCKET", "/tmp/pytty.sock"),
            ("PYTTY_SHELL_INTEGRATION", "zsh"),
            ("SHLVL", "2"),
            ("PWD", "/home/me/proj"),
            ("_", "/usr/bin/claude"),
        ]);

        let (set, remove) = diff_env(&proc_env, &base, false);
        assert_eq!(
            set,
            pairs(&[
                ("CLAUDE_CONFIG_DIR", "/home/me/.claude-work"),
                ("PATH", "/home/me/.local/bin:/usr/bin:/bin"),
            ])
        );
        assert_eq!(remove, vec!["REMOVE_ME".to_owned()]);
    }

    #[test]
    fn diff_env_handles_windows_case_insensitivity() {
        let base = pairs(&[("Path", r"C:\Windows\System32"), ("UnsetMe", "1")]);
        let proc_env = pairs(&[
            ("PATH", r"C:\Windows\System32"),
            ("CLAUDE_CONFIG_DIR", r"C:\Users\u\.claude-a"),
            ("=C:", r"C:\Users\u"),
        ]);
        let (set, remove) = diff_env(&proc_env, &base, true);
        assert_eq!(
            set,
            pairs(&[("CLAUDE_CONFIG_DIR", r"C:\Users\u\.claude-a")])
        );
        assert_eq!(remove, vec!["UnsetMe".to_owned()]);
    }

    #[test]
    fn parses_linux_proc_cmdline_and_environ() {
        assert_eq!(
            parse_proc_cmdline(b"claude\0--resume\0abc-123\0"),
            Some(vec![
                "claude".to_owned(),
                "--resume".to_owned(),
                "abc-123".to_owned()
            ])
        );
        assert_eq!(
            parse_proc_cmdline(b"cmd\0\0arg\0"),
            Some(vec!["cmd".to_owned(), String::new(), "arg".to_owned()])
        );
        assert_eq!(parse_proc_cmdline(b""), None);
        assert_eq!(parse_proc_cmdline(b"\0"), None);
        assert_eq!(parse_proc_cmdline(b"cmd\0\xff\0"), None);

        assert_eq!(
            parse_proc_environ(b"A=1\0B=two=2\0BAD\0=empty\0\xff=nope\0C=\0"),
            pairs(&[("A", "1"), ("B", "two=2"), ("C", "")])
        );
    }

    #[test]
    fn parses_macos_kern_procargs2() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&3i32.to_ne_bytes());
        buf.extend_from_slice(b"/usr/local/bin/claude\0\0\0\0");
        buf.extend_from_slice(b"claude\0\0--resume\0");
        buf.extend_from_slice(b"CLAUDE_CONFIG_DIR=/Users/u/.claude-b\0PATH=/opt/homebrew/bin\0\0");
        buf.extend_from_slice(b"executable_path=/usr/local/bin/claude\0");

        let parsed = parse_procargs2(&buf).unwrap();
        assert_eq!(parsed.exe, Some(PathBuf::from("/usr/local/bin/claude")));
        assert_eq!(parsed.argv, vec!["claude", "", "--resume"]);
        assert!(parsed.env_terminated);
        assert_eq!(
            parsed.env,
            pairs(&[
                ("CLAUDE_CONFIG_DIR", "/Users/u/.claude-b"),
                ("PATH", "/opt/homebrew/bin"),
            ])
        );
    }

    #[test]
    fn ephemeral_filter_handles_non_ascii_and_session_vars() {
        assert!(!is_ephemeral_env_key("aÄÄÄ"));
        assert!(!is_ephemeral_env_key("ÄÄÄÄÄÄ"));
        assert!(!is_ephemeral_env_key("CLAUDE_CONFIG_DIR"));
        assert!(is_ephemeral_env_key("PYTTY_PANE"));
        assert!(is_ephemeral_env_key("pytty_custom"));
        assert!(is_ephemeral_env_key("TYTTYY_SESSION"));
        assert!(is_ephemeral_env_key("TYTTYY_STATE_DIR"));
        assert!(is_ephemeral_env_key("GPG_TTY"));
        assert!(is_ephemeral_env_key("SSH_TTY"));
        assert!(is_ephemeral_env_key("SSH_CONNECTION"));
        assert!(is_ephemeral_env_key("SSH_CLIENT"));
        assert!(is_ephemeral_env_key("TMUX"));
        assert!(is_ephemeral_env_key("TMUX_PANE"));
        assert!(is_ephemeral_env_key("STY"));
        assert!(is_ephemeral_env_key("DIRENV_DIFF"));
        assert!(is_ephemeral_env_key("DIRENV_DIR"));
        assert!(is_ephemeral_env_key("KITTY_WINDOW_ID"));
        assert!(is_ephemeral_env_key("ALACRITTY_SOCKET"));
        assert!(is_ephemeral_env_key("XDG_ACTIVATION_TOKEN"));
        assert!(is_ephemeral_env_key("VTE_VERSION"));
    }

    #[test]
    fn parses_windows_command_line_and_env_block() {
        assert_eq!(
            parse_windows_command_line(
                r#""C:\Program Files\Claude\claude.exe" --flag "a \"quoted\" b" "" trailing\"#
            ),
            vec![
                r"C:\Program Files\Claude\claude.exe",
                "--flag",
                r#"a "quoted" b"#,
                "",
                r"trailing\",
            ]
        );
        assert_eq!(
            parse_windows_command_line(r#"app.exe "a""b" "a\\" "a\\\"b" \""#),
            vec!["app.exe", r#"a"b"#, r"a\", r#"a\"b"#, "\""]
        );
        assert_eq!(parse_windows_command_line("   \t  "), Vec::<String>::new());

        let block: Vec<u16> = "=C:=C:\\\0FOO=bar=baz\0EMPTY=\0\0IGNORED=1\0"
            .encode_utf16()
            .collect();
        assert_eq!(
            parse_windows_env_block(&block),
            (pairs(&[("FOO", "bar=baz"), ("EMPTY", "")]), true)
        );

        let truncated: Vec<u16> = "FOO=bar\0CUT=off".encode_utf16().collect();
        assert_eq!(
            parse_windows_env_block(&truncated),
            (pairs(&[("FOO", "bar")]), false)
        );
    }
}
