//! Watches the output stream for OSC sequences that libghostty-vt handles silently or not
//! at all (OSC 133 shell integration, OSC 1337 iTerm2 extensions) and reports them as
//! events. It mirrors the string-state transitions of Ghostty's parser so it never sees an
//! OSC that the terminal does not: ESC, CAN and SUB end strings, DCS/SOS/PM/APC payloads are
//! skipped, and 8-bit C1 bytes are plain data (the stream is UTF-8).

use crate::event::{ClipboardTarget, SemanticMark, VtEvent};
use crate::status::{
    PROGRAM_STATUS_REPLY, ProgramStatusSequence, parse_program_status, parse_session_status,
};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Captured payloads are bounded; longer ones (e.g. inline images) are dropped.
const MAX_PAYLOAD: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Osc,
    /// DCS, SOS, PM or APC payload.
    Skip,
}

#[derive(Debug)]
pub(crate) struct OscSniffer {
    state: State,
    payload: Vec<u8>,
    /// Still collecting: the OSC number is one we report and the payload fits.
    capturing: bool,
    /// An answer for the program (feature detection), to send after the sequence.
    reply: Option<&'static [u8]>,
}

impl Default for OscSniffer {
    fn default() -> Self {
        Self {
            state: State::Ground,
            payload: Vec::new(),
            capturing: false,
            reply: None,
        }
    }
}

impl OscSniffer {
    /// Scan `bytes` up to and including the next reported OSC. Returns how many bytes were
    /// consumed and the event, if one completed. Call repeatedly on the remainder; the state
    /// carries over between calls, so sequences may be split anywhere.
    pub(crate) fn next(&mut self, bytes: &[u8]) -> (usize, Option<VtEvent>) {
        let mut i = 0;
        while i < bytes.len() {
            if self.state == State::Ground {
                match memchr::memchr(ESC, &bytes[i..]) {
                    Some(offset) => {
                        i += offset + 1;
                        self.state = State::Escape;
                        continue;
                    }
                    None => return (bytes.len(), None),
                }
            }
            let byte = bytes[i];
            i += 1;
            match (self.state, byte) {
                (_, CAN | SUB) => self.state = State::Ground,
                (State::Osc, BEL) => {
                    self.state = State::Ground;
                    if let Some(event) = self.finish() {
                        return (i, Some(event));
                    }
                }
                // ESC ends an OSC (ESC \ is the usual terminator) and starts a new escape.
                (State::Osc, ESC) => {
                    self.state = State::Escape;
                    if let Some(event) = self.finish() {
                        return (i, Some(event));
                    }
                }
                (State::Osc, 0x00..=0x1f) => {}
                (State::Osc, _) => self.collect(byte),
                (_, ESC) => self.state = State::Escape,
                (State::Escape, b']') => self.start_osc(),
                (State::Escape, b'c') => {
                    self.state = State::Ground;
                    return (i, Some(VtEvent::FullReset));
                }
                (State::Escape, b'P' | b'X' | b'^' | b'_') => self.state = State::Skip,
                (State::Escape, _) => self.state = State::Ground,
                (State::Skip, _) => {}
                (State::Ground, _) => unreachable!("ground is scanned above"),
            }
        }
        (bytes.len(), None)
    }

    /// An answer the last sequence asked for.
    pub(crate) fn take_reply(&mut self) -> Option<&'static [u8]> {
        self.reply.take()
    }

    fn start_osc(&mut self) {
        self.state = State::Osc;
        self.payload.clear();
        self.capturing = true;
    }

    fn collect(&mut self, byte: u8) {
        if !self.capturing {
            return;
        }
        if self.payload.len() >= MAX_PAYLOAD {
            self.capturing = false;
            return;
        }
        // Decide at the first `;` from the OSC number whether this one is worth keeping.
        if byte == b';'
            && !self.payload.contains(&b';')
            && !matches!(
                &self.payload[..],
                b"52" | b"133" | b"1337" | b"7501" | b"21337"
            )
        {
            self.capturing = false;
            return;
        }
        self.payload.push(byte);
    }

    fn finish(&mut self) -> Option<VtEvent> {
        let capturing = std::mem::take(&mut self.capturing);
        if !capturing {
            return None;
        }
        let payload = String::from_utf8_lossy(&self.payload);
        if let Some(rest) = payload.strip_prefix("133;") {
            parse_osc133(rest).map(VtEvent::Semantic)
        } else if let Some(rest) = payload.strip_prefix("52;") {
            // Writes go through the engine; only reads (`?`) are reported here.
            let (selection, data) = rest.split_once(';')?;
            (data == "?").then(|| VtEvent::ClipboardRead {
                target: match selection.chars().next() {
                    Some('p' | 's') => ClipboardTarget::Primary,
                    _ => ClipboardTarget::Standard,
                },
            })
        } else if let Some(rest) = payload.strip_prefix("7501;") {
            match parse_program_status(rest)? {
                ProgramStatusSequence::Query => {
                    self.reply = Some(PROGRAM_STATUS_REPLY);
                    None
                }
                ProgramStatusSequence::Report(report) => Some(VtEvent::ProgramStatus(report)),
            }
        } else if let Some(rest) = payload.strip_prefix("21337;") {
            Some(VtEvent::SessionStatus(parse_session_status(rest)))
        } else if let Some(rest) = payload.strip_prefix("1337;") {
            let (key, value) = match rest.split_once('=') {
                Some((key, value)) => (key, Some(value.to_owned())),
                None => (rest, None),
            };
            if key == "SetBadgeFormat" {
                use base64::Engine;
                let encoded = value.unwrap_or_default();
                let decoded = base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT
                    .decode(encoded.trim())
                    .ok()?;
                return Some(VtEvent::BadgeFormat(
                    String::from_utf8_lossy(&decoded).into_owned(),
                ));
            }
            (!key.is_empty()).then(|| VtEvent::ITerm2 {
                key: key.to_owned(),
                value,
            })
        } else {
            None
        }
    }
}

/// `A[;k=v...]`, `B`, `C[;...]`, `D[;exit][;k=v...]`.
fn parse_osc133(rest: &str) -> Option<SemanticMark> {
    let mut fields = rest.split(';');
    let kind = fields.next()?;
    let mut exit_code = None;
    let mut aid = None;
    for field in fields {
        match field.split_once('=') {
            Some(("aid", value)) => aid = Some(value.to_owned()),
            Some(_) => {}
            None => exit_code = exit_code.or_else(|| field.parse().ok()),
        }
    }
    Some(match kind {
        "A" | "N" | "P" => SemanticMark::PromptStart { aid },
        "B" => SemanticMark::CommandStart,
        "C" => SemanticMark::CommandExecuted,
        "D" => SemanticMark::CommandFinished { exit_code, aid },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(chunks: &[&[u8]]) -> Vec<VtEvent> {
        let mut sniffer = OscSniffer::default();
        let mut out = Vec::new();
        for chunk in chunks {
            let mut rest = *chunk;
            while !rest.is_empty() {
                let (used, event) = sniffer.next(rest);
                out.extend(event);
                rest = &rest[used..];
            }
        }
        out
    }

    #[test]
    fn reports_shell_integration_marks() {
        let got = events(&[b"\x1b]133;A;aid=7\x07$ ls\x1b]133;C\x1b\\out\x1b]133;D;2\x07"]);
        assert_eq!(
            got,
            vec![
                VtEvent::Semantic(SemanticMark::PromptStart {
                    aid: Some("7".into())
                }),
                VtEvent::Semantic(SemanticMark::CommandExecuted),
                VtEvent::Semantic(SemanticMark::CommandFinished {
                    exit_code: Some(2),
                    aid: None
                }),
            ]
        );
    }

    #[test]
    fn handles_sequences_split_across_reads() {
        let got = events(&[b"x\x1b", b"]13", b"37;SetUserVar=a=", b"Yg==\x1b", b"\\"]);
        assert_eq!(
            got,
            vec![VtEvent::ITerm2 {
                key: "SetUserVar".into(),
                value: Some("a=Yg==".into())
            }]
        );
    }

    #[test]
    fn ignores_other_oscs_and_string_payloads() {
        let got = events(&[
            b"\x1b]0;title\x07",
            b"\x1bPtmux;\x1b\x1b]1337;Hidden\x07\x1b\\",
            b"\x1b_Gpayload]1337;No\x1b\\",
            b"\x1b]1337;Cancelled\x18",
        ]);
        // The DCS ends at its inner ESC, so the OSC after it is real, as in Ghostty.
        assert_eq!(
            got,
            vec![VtEvent::ITerm2 {
                key: "Hidden".into(),
                value: None
            }]
        );
    }

    #[test]
    fn utf8_c1_bytes_are_data() {
        // "Ü" is C3 9C; 0x9C must not end the OSC.
        let got = events(&["\x1b]1337;SetUserVar=Ü\x07".as_bytes()]);
        assert_eq!(
            got,
            vec![VtEvent::ITerm2 {
                key: "SetUserVar".into(),
                value: Some("Ü".into())
            }]
        );
    }

    #[test]
    fn decodes_badges() {
        // "\\(user.name) 🚀" in base64; an empty format removes the badge.
        let got = events(&[
            b"\x1b]1337;SetBadgeFormat=XCh1c2VyLm5hbWUpIPCfmoA=\x07\x1b]1337;SetBadgeFormat=\x07",
        ]);
        assert_eq!(
            got,
            vec![
                VtEvent::BadgeFormat("\\(user.name) \u{1f680}".into()),
                VtEvent::BadgeFormat(String::new()),
            ]
        );
    }

    #[test]
    fn oversized_payloads_are_dropped() {
        let mut big = b"\x1b]1337;File=".to_vec();
        big.resize(MAX_PAYLOAD + 100, b'A');
        big.push(BEL);
        assert!(events(&[&big]).is_empty());
    }
}
