//! What programs say about themselves: OSC 7501, the Program Status Protocol (revision 0.4,
//! <https://www.superlogical.com/rex/docs/build/program-status>), and iTerm2's OSC 21337
//! session status. Reports are validated here; keeping records is the session's job.

use base64::Engine;
use base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT;

/// A program's state (OSC 7501 `state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProgramState {
    /// At rest, waiting for the user's next instruction.
    Idle,
    /// Running, maybe with `progress`.
    Working,
    /// Finished; the result is ready and the user has not seen it yet.
    Done,
    /// Cannot continue until the user does something (`kind` says what).
    Blocked,
    /// Failed and stopped.
    Error,
    /// Not a state: removes the record and the ones beneath it (all records without `id`).
    Clear,
}

/// What a blocked program waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockedKind {
    /// Approval to do something.
    Permission,
    /// An answer the user types.
    Question,
    /// A login, token or credential.
    Auth,
}

/// One OSC 7501 report. It replaces its record completely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramStatusReport {
    /// The record (`deploy/eu-west`); `None` is the root record.
    pub id: Option<String>,
    pub state: ProgramState,
    /// With [`ProgramState::Blocked`] only.
    pub kind: Option<BlockedKind>,
    /// 0 to 100, with working or blocked only; `None` is indeterminate.
    pub progress: Option<u8>,
    /// Stable program name for grouping and icons (`cargo`, `claude-code`).
    pub app: Option<String>,
    /// Short label for the record.
    pub title: Option<String>,
    /// One line: what it is doing, waiting for or finished.
    pub msg: Option<String>,
}

/// iTerm2's OSC 21337 session status. `None` leaves a field as it is, an empty string
/// clears it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionStatusReport {
    /// Subtitle text, such as `Working` or `Waiting`.
    pub status: Option<String>,
    /// Colour of the tab's dot (`#rrggbb` or `rgb:rr/gg/bb`).
    pub indicator: Option<String>,
    /// Colour of the subtitle.
    pub status_color: Option<String>,
    /// Extra text shown with the status.
    pub detail: Option<String>,
}

/// What an OSC 7501 sequence asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProgramStatusSequence {
    /// `?`: feature detection, answered with [`PROGRAM_STATUS_REPLY`].
    Query,
    Report(ProgramStatusReport),
}

/// The feature detection reply: every state and kind of the protocol is supported.
pub(crate) const PROGRAM_STATUS_REPLY: &[u8] = b"\x1b]7501;?\x1b\\";

/// The whole sequence, `OSC 7501 ;` to `ST`, is at most this long.
const MAX_SEQUENCE: usize = 4096;

/// The body of an OSC 7501 sequence (after `7501;`). `None` for a report the protocol
/// says to discard: no or unknown state, a bad id, an oversized or undecodable text.
pub(crate) fn parse_program_status(body: &str) -> Option<ProgramStatusSequence> {
    if body.trim() == "?" {
        return Some(ProgramStatusSequence::Query);
    }
    if body.len() + "\x1b]7501;\x1b\\".len() > MAX_SEQUENCE {
        return None;
    }
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for pair in body.split(':') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let valid_key =
            !key.is_empty() && key.len() <= 16 && key.bytes().all(|b| b.is_ascii_lowercase());
        let valid_value = value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b));
        if valid_key && valid_value {
            pairs.retain(|&(k, _)| k != key);
            pairs.push((key, value));
        }
    }
    let get = |key: &str| pairs.iter().find(|&&(k, _)| k == key).map(|&(_, v)| v);
    let state = match get("state")? {
        "idle" => ProgramState::Idle,
        "working" => ProgramState::Working,
        "done" => ProgramState::Done,
        "blocked" => ProgramState::Blocked,
        "error" => ProgramState::Error,
        "clear" => ProgramState::Clear,
        _ => return None,
    };
    let id = match get("id") {
        Some(id) => Some(valid_id(id)?.to_owned()),
        None => None,
    };
    let kind = match (state, get("kind")) {
        (ProgramState::Blocked, Some("permission")) => Some(BlockedKind::Permission),
        (ProgramState::Blocked, Some("question")) => Some(BlockedKind::Question),
        (ProgramState::Blocked, Some("auth")) => Some(BlockedKind::Auth),
        _ => None,
    };
    let progress = matches!(state, ProgramState::Working | ProgramState::Blocked)
        .then(|| get("progress")?.parse::<u8>().ok().filter(|&p| p <= 100))
        .flatten();
    let app = get("app").filter(|app| valid_app(app)).map(str::to_owned);
    Some(ProgramStatusSequence::Report(ProgramStatusReport {
        id,
        state,
        kind,
        progress,
        app,
        title: decode_text(get("title"), 256, MAX_TITLE)?,
        msg: decode_text(get("msg"), 2732, MAX_MSG)?,
    }))
}

/// The longest decoded `title` and `msg`, in bytes.
const MAX_TITLE: usize = 192;
const MAX_MSG: usize = 2048;

impl ProgramStatusReport {
    /// A root record from plain fields, as `pytty report` gives them, with the checks of an
    /// OSC 7501 report. `kind` stays only with [`ProgramState::Blocked`]. An error names the
    /// field that is not valid, where the sequence parser drops the report or the field.
    pub fn new(
        state: ProgramState,
        kind: Option<BlockedKind>,
        app: Option<&str>,
        msg: Option<&str>,
    ) -> Result<Self, &'static str> {
        if app.is_some_and(|app| !valid_app(app)) {
            return Err("app must have 1 to 32 letters, digits or the characters _.+-");
        }
        let msg = match msg {
            Some(msg) if msg.len() > MAX_MSG => return Err("msg is longer than 2048 bytes"),
            Some(msg) => Some(clean_text(msg).ok_or("msg has a control character")?),
            None => None,
        };
        Ok(Self {
            id: None,
            state,
            kind: kind.filter(|_| state == ProgramState::Blocked),
            progress: None,
            app: app.map(str::to_owned),
            title: None,
            msg,
        })
    }
}

fn valid_app(app: &str) -> bool {
    (1..=32).contains(&app.len()) && app.bytes().all(id_byte)
}

/// `segment ("/" segment)*`, at most 8 segments of 1 to 32 bytes, 128 bytes in all.
fn valid_id(id: &str) -> Option<&str> {
    let segments = id.split('/');
    let valid = id.len() <= 128
        && segments.clone().count() <= 8
        && segments
            .into_iter()
            .all(|segment| (1..=32).contains(&segment.len()) && segment.bytes().all(id_byte));
    valid.then_some(id)
}

fn id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.+-".contains(&b)
}

/// A base64 text value. The outer `None` discards the report: too long, not base64 or
/// UTF-8, or with a control character (see [`clean_text`]).
#[expect(
    clippy::option_option,
    reason = "absent is fine, invalid discards the report"
)]
fn decode_text(
    value: Option<&str>,
    max_encoded: usize,
    max_decoded: usize,
) -> Option<Option<String>> {
    let Some(value) = value else {
        return Some(None);
    };
    if value.len() > max_encoded {
        return None;
    }
    let bytes = STANDARD_PAD_INDIFFERENT.decode(value).ok()?;
    if bytes.len() > max_decoded {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    Some(Some(clean_text(&text)?))
}

/// `None` for a text with a control character. Characters that reorder or hide text are
/// dropped.
fn clean_text(text: &str) -> Option<String> {
    if text.chars().any(char::is_control) {
        return None;
    }
    let invisible = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    Some(text.chars().filter(|&c| !invisible(c)).collect())
}

/// The body of an OSC 21337 sequence (after `21337;`): `key=value` pairs separated by
/// `;`, unknown keys ignored.
pub(crate) fn parse_session_status(body: &str) -> SessionStatusReport {
    let mut report = SessionStatusReport::default();
    for pair in body.split(';') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = Some(value.trim().to_owned());
        match key.trim() {
            "status" => report.status = value,
            "indicator" => report.indicator = value,
            "status-color" => report.status_color = value,
            "detail" => report.detail = value,
            _ => {}
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(body: &str) -> Option<ProgramStatusReport> {
        match parse_program_status(body)? {
            ProgramStatusSequence::Report(report) => Some(report),
            ProgramStatusSequence::Query => None,
        }
    }

    #[test]
    fn parses_the_specification_examples() {
        let blocked = report(
            "state=blocked:kind=permission:app=terraform:msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/",
        )
        .unwrap();
        assert_eq!(blocked.state, ProgramState::Blocked);
        assert_eq!(blocked.kind, Some(BlockedKind::Permission));
        assert_eq!(blocked.app.as_deref(), Some("terraform"));
        assert_eq!(
            blocked.msg.as_deref(),
            Some("Apply 3 to add, 1 to change, 0 to destroy?")
        );
        let child = report(
            "state=working:id=us-east:title=VVMgRWFzdA==:progress=40:msg=UHVzaGluZyBpbWFnZQ==",
        )
        .unwrap();
        assert_eq!(
            (child.id.as_deref(), child.progress, child.title.as_deref()),
            (Some("us-east"), Some(40), Some("US East"))
        );
        assert_eq!(
            parse_program_status(" ? "),
            Some(ProgramStatusSequence::Query)
        );
    }

    #[test]
    fn follows_the_validation_rules() {
        // Padding is optional, whitespace around pairs is removed, the last key wins and
        // malformed pairs are skipped.
        let r = report(" state = idle : msg=aGk : junk : state=done ").unwrap();
        assert_eq!(
            (r.state, r.msg.as_deref()),
            (ProgramState::Done, Some("hi"))
        );
        // Keys that do not apply to the state are dropped.
        let r = report("state=done:kind=auth:progress=50").unwrap();
        assert_eq!((r.kind, r.progress), (None, None));
        assert_eq!(report("state=working:progress=101").unwrap().progress, None);
        // Reports that are discarded whole.
        assert_eq!(report("msg=aGk"), None, "no state");
        assert_eq!(report("state=sleeping"), None, "unknown state");
        assert_eq!(report("state=idle:id=a//b"), None, "bad id");
        assert_eq!(
            report("state=idle:msg=!!!").unwrap().msg,
            None,
            "a bad pair is skipped"
        );
        assert!(
            report("state=idle:msg=AA==").is_none(),
            "a control character"
        );
        let long = "x".repeat(4096);
        assert_eq!(report(&format!("state=idle:app={long}")), None, "too long");
        // Characters that reorder text are taken out.
        let hidden = STANDARD_PAD_INDIFFERENT.encode("a\u{202e}b");
        assert_eq!(
            report(&format!("state=idle:msg={hidden}"))
                .unwrap()
                .msg
                .as_deref(),
            Some("ab")
        );
    }

    #[test]
    fn a_report_from_fields_has_the_checks_of_the_sequence() {
        let blocked = ProgramStatusReport::new(
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("codex"),
            Some("approve Bash: ls"),
        )
        .unwrap();
        assert_eq!(
            blocked,
            ProgramStatusReport {
                id: None,
                state: ProgramState::Blocked,
                kind: Some(BlockedKind::Permission),
                progress: None,
                app: Some("codex".into()),
                title: None,
                msg: Some("approve Bash: ls".into()),
            }
        );
        let done = ProgramStatusReport::new(
            ProgramState::Done,
            Some(BlockedKind::Auth),
            None,
            Some("a\u{202e}b"),
        )
        .unwrap();
        assert_eq!(
            (done.kind, done.msg.as_deref()),
            (None, Some("ab")),
            "kind only with blocked; characters that reorder text are taken out"
        );

        let report = |app: &str, msg: &str| {
            ProgramStatusReport::new(ProgramState::Idle, None, Some(app), Some(msg))
        };
        assert!(report(&"a".repeat(32), "ok").is_ok());
        assert!(report(&"a".repeat(33), "ok").is_err(), "a long app");
        assert!(report("", "ok").is_err(), "an empty app");
        assert!(report("my app", "ok").is_err(), "a space in app");
        assert!(report("codex", "a\nb").is_err(), "a control character");
        assert!(report("codex", &"x".repeat(2048)).is_ok());
        assert!(report("codex", &"x".repeat(2049)).is_err(), "a long msg");
    }

    #[test]
    fn parses_iterm2_session_status() {
        let report = parse_session_status("status=Working;indicator=#ffa500;bogus=1;detail=");
        assert_eq!(report.status.as_deref(), Some("Working"));
        assert_eq!(report.indicator.as_deref(), Some("#ffa500"));
        assert_eq!(report.status_color, None);
        assert_eq!(report.detail.as_deref(), Some(""));
    }
}
