//! OSC 7577, the Program Resume Protocol (revision 0.6,
//! <https://www.superlogical.com/rex/docs/build/program-resume>): a program tells how to
//! start it again after the terminal restarts. The checks of a report are here; keeping
//! records, the token and the owner check are the session's job.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};

/// The longest sequence (`OSC 7577 ;` to `ST`) that is accepted; a longer one is rejected.
/// The specification asks for 2048 bytes at least.
pub const MAX_SEQUENCE: usize = 8192;
/// The most `argv` elements that are accepted (at least 64).
pub const MAX_ARGS: usize = 256;
/// How far `time` may be from the clock, in seconds.
pub const TIME_WINDOW: i64 = 60;
/// The keys this parser knows, for `need`.
const KEYS: &[&str] = &["pid", "time", "mac", "argv", "cwd", "clear", "need"];

/// A report that passed every check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeReport {
    /// The owner: the process that the command brings back.
    pub pid: u32,
    /// When the program made it, in Unix seconds.
    pub time: i64,
    /// The command: a bare name or an absolute path, then the arguments. `None` is
    /// `clear`: the owner's record goes.
    pub argv: Option<Vec<String>>,
    /// The absolute working directory that the program asked for.
    pub cwd: Option<String>,
}

/// What a report does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing at all: a wrong or missing `mac`, a `time` out of the window or earlier
    /// than the last accepted report of its pid.
    Ignored,
    /// Verified, but not acceptable: every record of `pid` goes. `None`: no usable pid,
    /// so nothing goes.
    Rejected {
        pid: Option<u32>,
    },
    Accepted(ResumeReport),
}

/// Check the body of an OSC 7577 sequence (the bytes after `7577;`) as the specification
/// orders it: the `mac` with `token`, then `time` against `now` (Unix seconds) and against
/// `last_time` (the time of the last accepted report of a pid), then the strict syntax.
pub fn check_report(
    body: &[u8],
    token: &str,
    now: i64,
    last_time: impl Fn(u32) -> Option<i64>,
) -> Verdict {
    let Some((signed, mac)) = split_mac(body) else {
        return Verdict::Ignored;
    };
    let mut hash = Sha256::new();
    hash.update(signed);
    hash.update(b":");
    hash.update(token.as_bytes());
    let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if hex.as_bytes() != mac {
        return Verdict::Ignored;
    }
    let pairs = || signed.split(|&b| b == b':');
    let field = |key: &[u8]| pairs().find_map(|pair| pair.strip_prefix(key)?.strip_prefix(b"="));
    let Some(time) = field(b"time").and_then(number) else {
        return Verdict::Ignored;
    };
    if now.checked_sub(time).is_none_or(|d| d.abs() > TIME_WINDOW) {
        return Verdict::Ignored;
    }
    let pid = field(b"pid")
        .and_then(number)
        .and_then(|pid| u32::try_from(pid).ok());
    if pid.and_then(&last_time).is_some_and(|last| time < last) {
        return Verdict::Ignored;
    }
    match (parse(pairs(), body.len()), pid) {
        (Some((argv, cwd)), Some(pid)) => Verdict::Accepted(ResumeReport {
            pid,
            time,
            argv,
            cwd,
        }),
        _ => Verdict::Rejected { pid },
    }
}

/// The signed part and the `mac` hex, when the body ends with `:mac=` and 64 lowercase hex
/// digits.
fn split_mac(body: &[u8]) -> Option<(&[u8], &[u8])> {
    let colon = memchr::memrchr(b':', body)?;
    let mac = body[colon + 1..].strip_prefix(b"mac=")?;
    let hex = mac.len() == 64 && mac.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    hex.then_some((&body[..colon], mac))
}

/// `[1-9][0-9]*` that fits.
fn number(text: &[u8]) -> Option<i64> {
    let digits = text.first().is_some_and(|b| *b != b'0') && text.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(text)
        .ok()
        .filter(|_| digits)?
        .parse()
        .ok()
}

/// The command and the directory of a report whose `mac` and `time` are right; `None`
/// rejects it.
fn parse<'a>(
    pairs: impl Iterator<Item = &'a [u8]>,
    length: usize,
) -> Option<(Option<Vec<String>>, Option<String>)> {
    if length + "\x1b]7577;\x1b\\".len() > MAX_SEQUENCE {
        return None;
    }
    let mut seen: Vec<&[u8]> = Vec::new();
    let (mut argv, mut cwd, mut clear, mut need) = (None, None, false, None);
    for pair in pairs {
        let eq = pair.iter().position(|&b| b == b'=')?;
        let (key, value) = (&pair[..eq], &pair[eq + 1..]);
        let valid_key = !key.is_empty() && key.iter().all(u8::is_ascii_lowercase);
        let valid_value = value
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b));
        // `mac` is the last key, after the signed part.
        if !valid_key || !valid_value || seen.contains(&key) || key == b"mac" {
            return None;
        }
        seen.push(key);
        match key {
            b"pid" => u32::try_from(number(value)?).ok().map(drop)?,
            b"time" => number(value).map(drop)?,
            b"argv" => argv = Some(value),
            b"cwd" => cwd = Some(value),
            b"clear" if value == b"1" => clear = true,
            b"clear" => return None,
            b"need" => need = Some(value),
            // How the protocol grows: unknown keys are ignored, unless `need` names them.
            _ => {}
        }
    }
    if !seen.contains(&&b"pid"[..]) {
        return None;
    }
    if let Some(need) = need {
        let known = |name: &[u8]| KEYS.iter().any(|key| key.as_bytes() == name);
        if !need.split(|&b| b == b',').all(known) {
            return None;
        }
    }
    let argv = match (argv, clear) {
        (Some(argv), false) => {
            let argv: Vec<String> = argv
                .split(|&b| b == b',')
                .map(decode)
                .collect::<Option<_>>()?;
            if !argv.first().is_some_and(|first| is_command(first)) || argv.len() > MAX_ARGS {
                return None;
            }
            Some(argv)
        }
        (None, true) => None,
        _ => return None,
    };
    let cwd = match cwd {
        Some(cwd) if argv.is_some() => Some(decode(cwd).filter(|path| is_absolute(path))?),
        _ => None,
    };
    Some((argv, cwd))
}

/// Standard base64 of UTF-8 text without control characters. Padding is optional, but
/// when there is padding, it is the right amount.
fn decode(value: &[u8]) -> Option<String> {
    let bytes = if value.contains(&b'=') {
        STANDARD.decode(value)
    } else {
        STANDARD_NO_PAD.decode(value)
    };
    let text = String::from_utf8(bytes.ok()?).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}

/// A bare command name (no `/`, `\` or drive letter, no leading `-`) or an absolute path
/// of this system.
fn is_command(text: &str) -> bool {
    let drive = text.as_bytes().get(1) == Some(&b':') && text.as_bytes()[0].is_ascii_alphabetic();
    let bare = !text.is_empty() && !text.starts_with('-') && !text.contains(['/', '\\']) && !drive;
    bare || is_absolute(text)
}

/// Absolute on this system: `/...` on Unix; `C:\...`, `C:/...` or `\\server\share` on
/// Windows.
fn is_absolute(text: &str) -> bool {
    std::path::Path::new(text).is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "dummy-token-replace-me";
    const NOW: i64 = 1_795_543_200;

    fn check(body: &str) -> Verdict {
        check_report(body.as_bytes(), TOKEN, NOW, |_| None)
    }

    /// `body` with its `mac`.
    fn signed(body: &str) -> String {
        let hash = Sha256::digest(format!("{body}:{TOKEN}").as_bytes());
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        format!("{body}:mac={hex}")
    }

    fn b64(text: &str) -> String {
        STANDARD.encode(text)
    }

    fn accepted(body: &str) -> ResumeReport {
        match check(&signed(body)) {
            Verdict::Accepted(report) => report,
            other => panic!("{body}: {other:?}"),
        }
    }

    fn rejected(body: &str) -> Option<u32> {
        match check(&signed(body)) {
            Verdict::Rejected { pid } => pid,
            other => panic!("{body}: {other:?}"),
        }
    }

    #[test]
    fn accepts_the_examples_of_the_specification() {
        let nvim = check(
            "pid=74877:time=1795543200:argv=bnZpbQ==,LVM=,L2hvbWUvdXNlci8ubG9jYWwvc3RhdGUvbnZpbS9zZXNzaW9ucy84ZjJjMWQudmlt:mac=9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b",
        );
        let Verdict::Accepted(report) = nvim else {
            panic!("{nvim:?}");
        };
        assert_eq!((report.pid, report.time), (74877, NOW));
        assert_eq!(
            report.argv.unwrap(),
            [
                "nvim",
                "-S",
                "/home/user/.local/state/nvim/sessions/8f2c1d.vim"
            ]
        );
        let clear = check(
            "pid=74877:time=1795543200:clear=1:mac=c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93",
        );
        assert!(matches!(
            clear,
            Verdict::Accepted(ResumeReport { argv: None, .. })
        ));
        let lazygit = check(
            "pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==:mac=35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1",
        );
        let Verdict::Accepted(report) = lazygit else {
            panic!("{lazygit:?}");
        };
        // A Unix path: absolute here only.
        if cfg!(unix) {
            assert_eq!(report.cwd.as_deref(), Some("/home/user/src/project"));
        }
        let wrapper = check(
            "pid=90412:time=1795543200:argv=cmVzdW1lLXdyYXA=,c3No,ZGV2Ym94:mac=e76149d0ba54a83570ffab0583867dacdfa23928ba9d18604f0badea88b62b65",
        );
        assert!(
            matches!(wrapper, Verdict::Accepted(r) if r.argv.as_deref() == Some(&["resume-wrap".to_owned(), "ssh".into(), "devbox".into()][..]))
        );
    }

    #[test]
    fn ignores_what_the_mac_and_the_time_do_not_prove() {
        let zeros = "0".repeat(64);
        let t = NOW;
        for body in [
            format!("pid=74877:time={t}:argv=bnZpbQ==:mac={zeros}"),
            format!("pid=74877:time={t}:argv=bnZpbQ=="),
            "?".to_owned(),
            // `mac` not last.
            {
                let good = signed(&format!("pid=74877:time={t}:argv=bnZpbQ=="));
                let (body, mac) = good.rsplit_once(':').unwrap();
                format!("{mac}:{body}")
            },
            // Upper case hex.
            signed(&format!("pid=74877:time={t}:argv=bnZpbQ==")).to_uppercase(),
            signed("pid=74877:time=1000000000:argv=bnZpbQ=="),
            signed("pid=74877:argv=bnZpbQ=="),
            signed(&format!("pid=74877:time={}:argv=bnZpbQ==", t + 61)),
            signed("pid=74877:time=0123:argv=bnZpbQ=="),
            signed("pid=74877:time=99999999999999999999999:argv=bnZpbQ=="),
        ] {
            assert_eq!(check(&body), Verdict::Ignored, "{body}");
        }
        // Another token.
        let body = signed(&format!("pid=74877:time={t}:argv=bnZpbQ=="));
        assert_eq!(
            check_report(body.as_bytes(), "another-token-of-22-chars", NOW, |_| None),
            Verdict::Ignored
        );
        // At the edge of the window, both ways.
        accepted(&format!("pid=1:time={}:argv=bnZpbQ==", t - 60));
        accepted(&format!("pid=1:time={}:argv=bnZpbQ==", t + 60));
    }

    #[test]
    fn an_earlier_time_of_the_same_pid_is_ignored_and_an_equal_one_is_not() {
        let body = signed(&format!("pid=7:time={}:argv=bnZpbQ==", NOW - 5));
        let last = |pid| (pid == 7).then_some(NOW - 4);
        assert_eq!(
            check_report(body.as_bytes(), TOKEN, NOW, last),
            Verdict::Ignored
        );
        let last = |pid| (pid == 7).then_some(NOW - 5);
        assert!(matches!(
            check_report(body.as_bytes(), TOKEN, NOW, last),
            Verdict::Accepted(_)
        ));
        let last = |pid| (pid == 8).then_some(NOW);
        assert!(matches!(
            check_report(body.as_bytes(), TOKEN, NOW, last),
            Verdict::Accepted(_)
        ));
    }

    #[test]
    fn rejects_the_invalid_reports_of_the_specification() {
        let t = NOW;
        for body in [
            format!("pid=74877:time={t}:argv=Li9ydW4uc2g="),
            format!("pid=74877:time={t}:argv=bnZpbQ==:clear=1"),
            format!("pid=74877:time={t}:argv=bnZpbQ==:cwd=cHJvamVjdA=="),
            format!("pid=74877:time={t}:argv=bnZpbQ==:need=later"),
        ] {
            assert_eq!(rejected(&body), Some(74877), "{body}");
        }
    }

    #[test]
    fn parses_strictly() {
        let t = NOW;
        let n = |argv: &str| format!("pid=5:time={t}:argv={argv}");
        for body in [
            format!("pid=5:time={t}"),
            format!("pid=5:time={t}:argv="),
            format!("pid=5:time={t}:clear=2"),
            format!("pid=5:time={t}:clear=1:clear=1"),
            format!("pid=5:pid=5:time={t}:clear=1"),
            format!("pid=5:time={t}:argv=bnZpbQ==:junk"),
            format!("pid=5:time={t}:argv=bnZpbQ==:Key=1"),
            format!("pid=5:time={t}:argv=bnZpbQ==:x=a;b"),
            format!("pid=5:time={t}:argv=bnZpbQ==:mac=00"),
            format!("pid=5:time={t}:argv=bnZpbQ==:need="),
            // Wrong padding, not base64, not UTF-8, control characters.
            n("bnZpbQ="),
            n("bnZp!Q=="),
            n(&STANDARD.encode([0xff, 0xfe])),
            n(&b64("vi\nm")),
            n(&format!("{},{}", b64("vim"), b64("a\u{85}b"))),
            // Not a command: empty, a dash, relative paths, a drive without a root.
            n(&format!(",{}", b64("x"))),
            n(&b64("-rf")),
            n(&b64("bin/vim")),
            n(&b64("bin\\vim")),
            n(&b64("C:vim")),
            n(&b64(if cfg!(windows) {
                "/usr/bin/vim"
            } else {
                "C:\\vim.exe"
            })),
            n(&vec![b64("x"); MAX_ARGS + 1].join(",")),
        ] {
            assert_eq!(rejected(&body), Some(5), "{body}");
        }
        // No usable pid: rejected with no owner.
        assert_eq!(rejected(&format!("time={t}:argv=bnZpbQ==")), None);
        assert_eq!(rejected(&format!("pid=0:time={t}:argv=bnZpbQ==")), None);
        assert_eq!(
            rejected(&format!("pid=4294967296:time={t}:argv=bnZpbQ==")),
            None
        );
    }

    #[test]
    fn takes_what_the_rules_allow() {
        let t = NOW;
        // No padding, empty arguments after the first, unknown keys, keys in any order,
        // `need` of known keys, characters that only display wrongly.
        let tricky = b64("a\u{202e}b $(reboot); x");
        let report = accepted(&format!(
            "later=x.y:argv=bnZpbQ,,{tricky}:need=argv,cwd:time={t}:pid=9"
        ));
        assert_eq!(
            report.argv.unwrap(),
            ["nvim", "", "a\u{202e}b $(reboot); x"]
        );
        let path = if cfg!(windows) {
            "C:\\Tools\\vim.exe"
        } else {
            "/usr/bin/vim"
        };
        let report = accepted(&format!("pid=9:time={t}:argv={}", b64(path)));
        assert_eq!(report.argv.unwrap(), [path]);
        let args = vec![b64("x"); MAX_ARGS].join(",");
        assert_eq!(
            accepted(&format!("pid=9:time={t}:argv={args}"))
                .argv
                .unwrap()
                .len(),
            MAX_ARGS
        );
        // A `cwd` with `clear` is not used.
        let report = accepted(&format!("pid=9:time={t}:clear=1:cwd={}", b64("relative")));
        assert_eq!((report.argv, report.cwd), (None, None));
    }

    #[test]
    fn a_long_report_is_rejected_and_one_of_2048_bytes_is_not() {
        let t = NOW;
        let fill = |total: usize| {
            let head = format!("pid=9:time={t}:argv=bnZpbQ==:pad=");
            // OSC 7577 ; body ST, with the mac.
            let pad = total - "\x1b]7577;\x1b\\".len() - head.len() - ":mac=".len() - 64;
            format!("{head}{}", "x".repeat(pad))
        };
        accepted(&fill(2048));
        accepted(&fill(MAX_SEQUENCE));
        assert_eq!(rejected(&fill(MAX_SEQUENCE + 1)), Some(9));
    }
}
