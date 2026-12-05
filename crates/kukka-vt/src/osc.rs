//! Watches the output stream for sequences that libghostty-vt handles silently or not at
//! all (OSC 133 shell integration, OSC 1337 iTerm2 extensions and files, OSC 7501 and
//! OSC 7577 reports of programs, sixel graphics) and reports them. The engine never needs
//! to pass them on: this sees the bytes before it does. It mirrors the string-state transitions of Ghostty's parser so it
//! never sees a sequence that the terminal does not: ESC, CAN and SUB end strings, other
//! DCS/SOS/PM/APC payloads are skipped, and 8-bit C1 bytes are plain data (the stream is
//! UTF-8).

use crate::event::{ClipboardTarget, SemanticMark, VtEvent};
use crate::images::Capture;
use crate::status::{
    PROGRAM_STATUS_REPLY, ProgramStatusSequence, parse_program_status, parse_session_status,
};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Captured payloads are bounded; longer ones are dropped. Files and sixel images may be
/// as large as the image budget allows.
const MAX_PAYLOAD: usize = 64 * 1024;

/// Longest DCS parameter string a sixel image may start with.
const MAX_DCS_PARAMS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Osc,
    /// A DCS before its final byte: parameters and intermediates.
    DcsEntry,
    /// Sixel data, after `DCS ... q`.
    Sixel,
    /// Another DCS, SOS, PM or APC payload.
    Skip,
    /// After `CSI`: only `CSI ?` sequences can be graphics queries.
    CsiEntry,
    /// `CSI ?` parameters, an XTSMGRAPHICS query if `S` ends them.
    CsiPrivate,
}

/// What the sniffer found.
#[derive(Debug)]
pub(crate) enum Sniffed {
    Event(VtEvent),
    /// An iTerm2 file or sixel image. The stream is cut before the ESC that ends its
    /// sequence (or after a BEL), so whatever places the image comes before the terminator
    /// and never splits an escape sequence.
    Image(Capture),
    /// XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`), which the engine does not answer: the item
    /// (1 colour registers, 2 sixel geometry, 3 ReGIS geometry) and the action (1 read,
    /// 2 reset, 3 set, 4 read the maximum).
    GraphicsQuery {
        item: u16,
        action: u16,
    },
    /// `DCS 1000 p`: tmux started control mode (`tmux -CC`). Everything after it is tmux's
    /// control protocol until the ST that ends the DCS.
    TmuxControl,
    /// OSC 133 `P;k=r`: a right prompt starts at the cursor (not part of the command line).
    RightPrompt,
}

#[derive(Debug)]
pub(crate) struct OscSniffer {
    state: State,
    payload: Vec<u8>,
    /// Still collecting: the OSC number is one we report and the payload fits.
    capturing: bool,
    /// The OSC number is complete (a `;` followed it) and worth keeping.
    numbered: bool,
    /// An answer for the program (feature detection), to send after the sequence.
    reply: Option<&'static [u8]>,
    /// Largest file or sixel image taken, in bytes; 0 leaves them to the engine, which
    /// ignores them.
    image_limit: usize,
    /// The DCS so far could start a sixel image.
    sixel: bool,
    params: Vec<u8>,
    /// An iTerm2 `MultipartFile` being received: its arguments and the data so far.
    multipart: Option<(String, Vec<u8>)>,
    /// The command line the last OSC 133 `C` reported (`cmdline_url=`, as fish 4 sends).
    command_line: Option<String>,
}

impl Default for OscSniffer {
    fn default() -> Self {
        Self {
            state: State::Ground,
            payload: Vec::new(),
            capturing: false,
            numbered: false,
            reply: None,
            image_limit: 0,
            sixel: false,
            params: Vec::new(),
            multipart: None,
            command_line: None,
        }
    }
}

impl OscSniffer {
    /// Take iTerm2 files and sixel images of up to `limit` bytes; 0 takes none.
    pub(crate) fn set_image_limit(&mut self, limit: usize) {
        self.image_limit = limit;
        if limit == 0 {
            self.multipart = None;
        }
    }

    /// Scan `bytes` up to and including the next reported sequence (see [`Sniffed::Image`]
    /// for where images cut). Returns how many bytes were consumed and what was found. Call
    /// repeatedly on the remainder; the state carries over between calls, so sequences may
    /// be split anywhere.
    pub(crate) fn next(&mut self, bytes: &[u8]) -> (usize, Option<Sniffed>) {
        let mut i = 0;
        while i < bytes.len() {
            // Runs of payload are taken at once; only control bytes go one by one.
            let rest = &bytes[i..];
            match self.state {
                State::Ground => {
                    let Some(offset) = memchr::memchr(ESC, rest) else {
                        return (bytes.len(), None);
                    };
                    // Most escapes are colours and cursor moves, which matter here only as
                    // `CSI ?`: step over them without going through the state machine.
                    let at = i + offset;
                    let plain = |byte: Option<&u8>, special: &[u8]| {
                        byte.is_some_and(|b| !special.contains(b) && !matches!(*b, ESC | CAN | SUB))
                    };
                    i = match bytes.get(at + 1) {
                        Some(b'[') if plain(bytes.get(at + 2), b"?") => at + 3,
                        Some(b'[') => at + 1,
                        next if plain(next, b"]cPX^_") => at + 2,
                        _ => at + 1,
                    };
                    if i == at + 1 {
                        self.state = State::Escape;
                    }
                    continue;
                }
                State::Osc => {
                    let run = rest.iter().position(|&b| b < 0x20).unwrap_or(rest.len());
                    self.collect(&rest[..run]);
                    i += run;
                }
                State::Sixel | State::Skip => {
                    let run = memchr::memchr3(ESC, CAN, SUB, rest).unwrap_or(rest.len());
                    if self.state == State::Sixel {
                        self.collect_sixel(&rest[..run]);
                    }
                    i += run;
                }
                State::Escape | State::DcsEntry | State::CsiEntry | State::CsiPrivate => {}
            }
            let Some(&byte) = bytes.get(i) else {
                break;
            };
            i += 1;
            match (self.state, byte) {
                (State::Sixel, ESC) => match self.finish_sixel() {
                    Some(image) => {
                        self.state = State::Ground;
                        return (i - 1, Some(Sniffed::Image(image)));
                    }
                    // Too large: the ESC starts the next escape, as for other strings.
                    None => self.state = State::Escape,
                },
                (_, CAN | SUB) => {
                    self.state = State::Ground;
                    self.capturing = false;
                    if self.payload.capacity() > MAX_PAYLOAD {
                        self.payload = Vec::new();
                    }
                }
                (State::Osc, BEL | ESC) => {
                    let found = self.finish();
                    let image = matches!(found, Some(Sniffed::Image(_)));
                    // ESC ends an OSC (ESC \ is the usual terminator) and starts a new
                    // escape, unless an image is placed before it.
                    self.state = if byte == ESC && !image {
                        State::Escape
                    } else {
                        State::Ground
                    };
                    if let Some(found) = found {
                        let used = if image && byte == ESC { i - 1 } else { i };
                        return (used, Some(found));
                    }
                }
                (State::Osc, _) => {}
                (_, ESC) => self.state = State::Escape,
                (State::Escape, b']') => self.start_osc(),
                (State::Escape, b'c') => {
                    self.state = State::Ground;
                    return (i, Some(Sniffed::Event(VtEvent::FullReset)));
                }
                (State::Escape, b'P') => {
                    self.state = State::DcsEntry;
                    self.sixel = self.image_limit > 0;
                    self.params.clear();
                }
                (State::Escape, b'X' | b'^' | b'_') => self.state = State::Skip,
                (State::Escape, b'[') => self.state = State::CsiEntry,
                (State::Escape, _) => self.state = State::Ground,
                (State::DcsEntry, b'0'..=b'9' | b';') if self.params.len() < MAX_DCS_PARAMS => {
                    self.params.push(byte);
                }
                (State::DcsEntry, 0x40..=0x7e) => {
                    if byte == b'q' && self.sixel {
                        self.state = State::Sixel;
                        self.payload = Vec::new();
                        self.capturing = true;
                    } else {
                        self.state = State::Skip;
                        if byte == b'p' && self.params == b"1000" {
                            return (i, Some(Sniffed::TmuxControl));
                        }
                    }
                }
                // Intermediates, private markers, long parameters: not a sixel image (and
                // kept, so the parameters match nothing else either).
                (State::DcsEntry, 0x20..=0x3f | 0x80..) => {
                    self.sixel = false;
                    if self.params.len() < MAX_DCS_PARAMS {
                        self.params.push(byte);
                    }
                }
                (State::DcsEntry, _) => {}
                (State::CsiEntry, b'?') => {
                    self.state = State::CsiPrivate;
                    self.params.clear();
                }
                (State::CsiPrivate, b'0'..=b'9' | b';') if self.params.len() < MAX_DCS_PARAMS => {
                    self.params.push(byte);
                }
                (State::CsiPrivate, b'S') => {
                    self.state = State::Ground;
                    let mut values = self
                        .params
                        .split(|&b| b == b';')
                        .map(|value| std::str::from_utf8(value).ok()?.parse::<u16>().ok());
                    if let (Some(Some(item)), Some(Some(action))) = (values.next(), values.next()) {
                        return (i, Some(Sniffed::GraphicsQuery { item, action }));
                    }
                }
                (State::CsiEntry | State::CsiPrivate, _) => self.state = State::Ground,
                (State::Ground | State::Sixel | State::Skip, _) => {
                    unreachable!("payload runs stop at controls only")
                }
            }
        }
        (bytes.len(), None)
    }

    /// An answer the last sequence asked for.
    pub(crate) fn take_reply(&mut self) -> Option<&'static [u8]> {
        self.reply.take()
    }

    /// The command line the shell reported with the last command it ran, if it did.
    pub(crate) fn take_command_line(&mut self) -> Option<String> {
        self.command_line.take()
    }

    fn start_osc(&mut self) {
        self.state = State::Osc;
        self.payload.clear();
        self.capturing = true;
        self.numbered = false;
    }

    fn collect(&mut self, mut run: &[u8]) {
        if !self.capturing || run.is_empty() {
            return;
        }
        if !self.numbered {
            // The OSC number decides whether this one is worth keeping.
            let Some(end) = memchr::memchr(b';', run) else {
                self.payload.extend_from_slice(run);
                self.capturing = self.payload.len() <= 5;
                return;
            };
            self.payload.extend_from_slice(&run[..end]);
            if !matches!(
                &self.payload[..],
                b"52" | b"133" | b"1337" | b"7501" | b"7577" | b"21337"
            ) {
                self.capturing = false;
                return;
            }
            self.numbered = true;
            run = &run[end..];
        }
        // Enough of the key to tell files from the rest.
        let head = 16usize.saturating_sub(self.payload.len()).min(run.len());
        self.payload.extend_from_slice(&run[..head]);
        run = &run[head..];
        let len = self.payload.len() + run.len();
        let file =
            self.payload.starts_with(b"1337;File=") || self.payload.starts_with(b"1337;FilePart=");
        let limit = if file {
            self.image_limit.max(MAX_PAYLOAD)
        } else {
            MAX_PAYLOAD
        };
        if len > limit {
            self.drop_payload();
            return;
        }
        self.payload.extend_from_slice(run);
    }

    fn collect_sixel(&mut self, run: &[u8]) {
        if !self.capturing {
            return;
        }
        if self.payload.len() + run.len() > self.image_limit {
            self.drop_payload();
            return;
        }
        self.payload.extend_from_slice(run);
    }

    /// Give up on the payload, freeing a large buffer.
    fn drop_payload(&mut self) {
        if self.payload.starts_with(b"1337;FilePart=") {
            self.multipart = None;
        }
        self.capturing = false;
        self.payload = Vec::new();
    }

    fn finish_sixel(&mut self) -> Option<Capture> {
        if !std::mem::take(&mut self.capturing) {
            return None;
        }
        Some(Capture::Sixel {
            params: std::mem::take(&mut self.params),
            data: std::mem::take(&mut self.payload),
        })
    }

    fn finish(&mut self) -> Option<Sniffed> {
        let capturing = std::mem::take(&mut self.capturing);
        if !capturing || !self.numbered {
            return None;
        }
        if let Some(key) = self.payload.strip_prefix(b"1337;")
            && (key.starts_with(b"File") || key.starts_with(b"MultipartFile="))
        {
            return self.file().map(Sniffed::Image);
        }
        // Raw: the mac is a hash of the bytes as sent.
        if let Some(body) = self.payload.strip_prefix(b"7577;") {
            return Some(Sniffed::Event(VtEvent::ProgramResume(body.to_vec())));
        }
        let payload = String::from_utf8_lossy(&self.payload);
        if let Some(rest) = payload.strip_prefix("133;") {
            if rest.starts_with('C') {
                self.command_line = rest
                    .split(';')
                    .find_map(|field| field.strip_prefix("cmdline_url="))
                    .map(|url| {
                        percent_encoding::percent_decode_str(url)
                            .decode_utf8_lossy()
                            .into_owned()
                    });
            }
            // `P` with a kind: `k=r` a right prompt, `k=s` a continuation line, else a
            // prompt.
            if let Some(kind) = rest
                .strip_prefix("P;")
                .and_then(|fields| fields.split(';').find_map(|f| f.strip_prefix("k=")))
            {
                match kind {
                    "r" => return Some(Sniffed::RightPrompt),
                    "s" => return None,
                    _ => {}
                }
            }
            parse_osc133(rest).map(|mark| Sniffed::Event(VtEvent::Semantic(mark)))
        } else if let Some(rest) = payload.strip_prefix("52;") {
            // Writes go through the engine; only reads (`?`) are reported here.
            let (selection, data) = rest.split_once(';')?;
            (data == "?").then(|| {
                Sniffed::Event(VtEvent::ClipboardRead {
                    target: match selection.chars().next() {
                        Some('p' | 's') => ClipboardTarget::Primary,
                        _ => ClipboardTarget::Standard,
                    },
                })
            })
        } else if let Some(rest) = payload.strip_prefix("7501;") {
            match parse_program_status(rest)? {
                ProgramStatusSequence::Query => {
                    self.reply = Some(PROGRAM_STATUS_REPLY);
                    None
                }
                ProgramStatusSequence::Report(report) => {
                    Some(Sniffed::Event(VtEvent::ProgramStatus(report)))
                }
            }
        } else if let Some(rest) = payload.strip_prefix("21337;") {
            Some(Sniffed::Event(VtEvent::SessionStatus(
                parse_session_status(rest),
            )))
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
                return Some(Sniffed::Event(VtEvent::BadgeFormat(
                    String::from_utf8_lossy(&decoded).into_owned(),
                )));
            }
            (!key.is_empty()).then(|| {
                Sniffed::Event(VtEvent::ITerm2 {
                    key: key.to_owned(),
                    value,
                })
            })
        } else {
            None
        }
    }

    /// OSC 1337 `File=args:data`, or the `MultipartFile=args`, `FilePart=data`, `FileEnd`
    /// sequence, whose last part completes the file.
    fn file(&mut self) -> Option<Capture> {
        if self.image_limit == 0 {
            return None;
        }
        let payload = &self.payload["1337;".len()..];
        if let Some(args) = payload.strip_prefix(b"MultipartFile=") {
            self.multipart = Some((String::from_utf8_lossy(args).into_owned(), Vec::new()));
            return None;
        }
        if let Some(part) = payload.strip_prefix(b"FilePart=") {
            let (_, data) = self.multipart.as_mut()?;
            if data.len() + part.len() > self.image_limit {
                self.multipart = None;
            } else {
                data.extend_from_slice(part);
            }
            return None;
        }
        if payload == b"FileEnd" {
            let (args, data) = self.multipart.take()?;
            return Some(Capture::File {
                args,
                data,
                start: 0,
            });
        }
        let rest = payload.strip_prefix(b"File=")?;
        let colon = memchr::memchr(b':', rest)?;
        let args = String::from_utf8_lossy(&rest[..colon]).into_owned();
        let start = "1337;File=".len() + colon + 1;
        Some(Capture::File {
            args,
            data: std::mem::take(&mut self.payload),
            start,
        })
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

    fn sniff(sniffer: &mut OscSniffer, chunks: &[&[u8]]) -> Vec<Sniffed> {
        let mut out = Vec::new();
        for chunk in chunks {
            let mut rest = *chunk;
            while !rest.is_empty() {
                let (used, found) = sniffer.next(rest);
                out.extend(found);
                rest = &rest[used..];
            }
        }
        out
    }

    fn events(chunks: &[&[u8]]) -> Vec<VtEvent> {
        sniff(&mut OscSniffer::default(), chunks)
            .into_iter()
            .map(|found| match found {
                Sniffed::Event(event) => event,
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    fn images(chunks: &[&[u8]]) -> Vec<Capture> {
        let mut sniffer = OscSniffer::default();
        sniffer.set_image_limit(1 << 20);
        sniff(&mut sniffer, chunks)
            .into_iter()
            .filter_map(|found| match found {
                Sniffed::Image(image) => Some(image),
                _ => None,
            })
            .collect()
    }

    fn file(capture: &Capture) -> (&str, &[u8]) {
        match capture {
            Capture::File { args, data, start } => (args, &data[*start..]),
            Capture::Sixel { .. } => panic!("not a file"),
        }
    }

    #[test]
    fn takes_iterm2_files() {
        let got = images(&[b"\x1b]1337;File=inline=1;width=10:QUJD\x07"]);
        assert_eq!(got.len(), 1);
        assert_eq!(file(&got[0]), ("inline=1;width=10", &b"QUJD"[..]));
        // In pieces, ended by ESC \, with line breaks in the base64.
        let got = images(&[
            b"x\x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart=QU",
            b"JD\r\n\x07out\x1b]1337;FilePart=REVG\x1b\\\x1b]1337;FileEnd\x1b",
            b"\\",
        ]);
        assert_eq!(got.len(), 1);
        assert_eq!(file(&got[0]), ("inline=1", &b"QUJDREVG"[..]));
        // Larger than other payloads may be, in one piece.
        let mut big = b"\x1b]1337;File=inline=1:".to_vec();
        big.resize(MAX_PAYLOAD * 2, b'A');
        big.push(BEL);
        let got = images(&[&big]);
        assert_eq!(
            file(&got[0]).1.len(),
            MAX_PAYLOAD * 2 - b"\x1b]1337;File=inline=1:".len()
        );
    }

    #[test]
    fn cuts_before_the_terminator_of_an_image() {
        let mut sniffer = OscSniffer::default();
        sniffer.set_image_limit(1 << 20);
        let stream = b"a\x1bP0;1;0q#0;2;100;0;0#0~~\x1b\\b";
        let (used, found) = sniffer.next(stream);
        assert_eq!(&stream[..used], b"a\x1bP0;1;0q#0;2;100;0;0#0~~");
        match found {
            Some(Sniffed::Image(Capture::Sixel { params, data })) => {
                assert_eq!(
                    (&params[..], &data[..]),
                    (&b"0;1;0"[..], &b"#0;2;100;0;0#0~~"[..])
                );
            }
            other => panic!("expected a sixel image, got {other:?}"),
        }
        // The terminator follows as an ordinary ST.
        let (rest, found) = sniffer.next(&stream[used..]);
        assert!(rest == 3 && found.is_none());
    }

    #[test]
    fn leaves_other_dcs_and_disabled_images_alone() {
        // DECRQSS and XTGETTCAP end in `q` too.
        assert!(images(&[b"\x1bP$qm\x1b\\\x1bP+q544e\x1b\\"]).is_empty());
        assert!(images(&[b"\x1bP?1;2q#0~\x1b\\"]).is_empty());
        // Cancelled.
        assert!(images(&[b"\x1bPq#0~~\x18\x1b]1337;File=inline=1:QQ==\x1a"]).is_empty());
        let mut off = OscSniffer::default();
        assert!(
            sniff(
                &mut off,
                &[b"\x1bPq#0~\x1b\\\x1b]1337;File=inline=1:QQ==\x07"]
            )
            .is_empty()
        );
    }

    #[test]
    fn finds_tmux_control_mode() {
        let mut sniffer = OscSniffer::default();
        let stream = b"$ tmux -CC\r\n\x1bP1000p%begin 1 1 0\n";
        let (used, found) = sniffer.next(stream);
        assert_eq!(&stream[..used], b"$ tmux -CC\r\n\x1bP1000p");
        assert!(matches!(found, Some(Sniffed::TmuxControl)));
        // Other DCS ending in `p` are not it.
        assert!(
            sniff(
                &mut OscSniffer::default(),
                &[b"\x1bP100p\x1b\\\x1bP$p\x1b\\"]
            )
            .is_empty()
        );
    }

    #[test]
    fn finds_graphics_queries() {
        let mut sniffer = OscSniffer::default();
        let found = sniff(
            &mut sniffer,
            &[
                b"\x1b[?25h\x1b[31m\x1b[?1;1;0S\x1b[",
                b"?2;4S\x1b[?2S\x1b[1;2S",
            ],
        );
        let queries: Vec<(u16, u16)> = found
            .into_iter()
            .map(|found| match found {
                Sniffed::GraphicsQuery { item, action } => (item, action),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(queries, vec![(1, 1), (2, 4)]);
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

    #[test]
    fn passes_program_resume_reports_on_as_raw_bytes() {
        // Bytes that are not UTF-8 stay as they are, split anywhere, with either ST.
        let got = events(&[b"\x1b]75", b"77;pid=1:\xff\x1b", b"\\x\x1b]7577;b\x07"]);
        assert_eq!(
            got,
            [
                VtEvent::ProgramResume(b"pid=1:\xff".to_vec()),
                VtEvent::ProgramResume(b"b".to_vec())
            ]
        );
        // Cancelled, or longer than a payload may be: nothing.
        let mut big = b"\x1b]7577;".to_vec();
        big.resize(MAX_PAYLOAD + 10, b'x');
        big.push(BEL);
        assert!(events(&[b"\x1b]7577;pid=1\x18", &big]).is_empty());
    }

    #[test]
    fn whole_reads_and_single_bytes_find_the_same() {
        // Ground skips plain escapes by looking ahead; one byte at a time cannot.
        let stream: &[u8] = b"\x1b[0m\x1b[38;5;1mred\x1b[m \x1b(B\x1b7\x1b[?2;1S\x1b[\x18\
            \x1b]133;A\x07$ \x1b[\x1b]133;B\x07ls\x1b\x1b]1337;SetUserVar=a=Yg==\x07\
            \x1b[1;2S\x1b[?1;1;0S\x1bc\x1b[\x1b[?2;4S\x1b[\x1a\x1bP1000p";
        let found = |chunks: &[&[u8]]| -> Vec<String> {
            sniff(&mut OscSniffer::default(), chunks)
                .iter()
                .map(|found| format!("{found:?}"))
                .collect()
        };
        let whole = found(&[stream]);
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(whole, found(&bytes));
        assert_eq!(whole.len(), 8, "{whole:?}");
    }
}
