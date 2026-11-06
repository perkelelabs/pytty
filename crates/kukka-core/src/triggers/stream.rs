//! Output bytes back into text lines, the way they read on the screen, without a terminal:
//! escape sequences (CSI, OSC, DCS and the other strings, charset selection) are dropped,
//! CR LF and LF end a line, a lone CR starts the line over, backspace takes back a
//! character. Lines written on the alternate screen (full-screen programs) are left out.
//! Fast enough to keep up with any PTY: a byte loop with no allocation per byte.

/// Lines longer than this are handed out in pieces (a program printing without newlines).
const MAX_LINE: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    /// `ESC` then intermediate bytes, waiting for the final one (`ESC ( B`).
    EscapeIntermediate,
    Csi,
    /// OSC: ends with BEL or ST (`ESC \`).
    Osc,
    /// DCS, SOS, PM, APC: end with ST.
    Text,
    /// `ESC` inside an OSC or string: `\` ends it.
    TextEscape,
}

/// Turns a byte stream into lines; see the module docs.
pub(crate) struct LineStream {
    state: State,
    line: Vec<u8>,
    /// A CR was seen: the next printable character starts the line over.
    carriage_return: bool,
    /// The alternate screen is active (DECSET 1049, 1047 or 47).
    alternate: bool,
    /// The parameters of the CSI being read (enough of them for mode numbers).
    params: Vec<u8>,
}

impl Default for LineStream {
    fn default() -> Self {
        Self {
            state: State::Ground,
            line: Vec::with_capacity(256),
            carriage_return: false,
            alternate: false,
            params: Vec::with_capacity(16),
        }
    }
}

impl LineStream {
    /// Feed output; `on_line` gets every line it completes (without its newline).
    #[cfg(test)]
    pub(crate) fn feed(&mut self, bytes: &[u8], mut on_line: impl FnMut(&str)) {
        self.feed_until(bytes, |line| {
            on_line(line);
            true
        });
    }

    /// Feed output until `on_line` returns false for a line it completes; returns how many
    /// bytes were used (all, unless it stopped).
    pub(crate) fn feed_until(
        &mut self,
        bytes: &[u8],
        mut on_line: impl FnMut(&str) -> bool,
    ) -> usize {
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            match self.state {
                State::Ground => {
                    // Copy a run of printable bytes at once.
                    if b >= 0x20 && b != 0x7f {
                        let end = bytes[i..]
                            .iter()
                            .position(|&c| c < 0x20 || c == 0x7f)
                            .map_or(bytes.len(), |n| i + n);
                        if !self.alternate {
                            if self.carriage_return {
                                self.carriage_return = false;
                                self.line.clear();
                            }
                            self.line.extend_from_slice(&bytes[i..end]);
                            if self.line.len() >= MAX_LINE && !self.end_line(&mut on_line) {
                                return end;
                            }
                        }
                        i = end;
                        continue;
                    }
                    match b {
                        0x1b => self.state = State::Escape,
                        b'\n' | 0x0b | 0x0c => {
                            if !self.end_line(&mut on_line) {
                                return i + 1;
                            }
                        }
                        b'\r' => self.carriage_return = true,
                        0x08 => {
                            // Take back the last character (all of a UTF-8 sequence).
                            while let Some(c) = self.line.pop() {
                                if c & 0xc0 != 0x80 {
                                    break;
                                }
                            }
                        }
                        b'\t' if !self.alternate => self.line.push(b'\t'),
                        _ => {}
                    }
                }
                State::Escape => {
                    self.state = match b {
                        b'[' => {
                            self.params.clear();
                            State::Csi
                        }
                        b']' => State::Osc,
                        b'P' | b'X' | b'^' | b'_' => State::Text,
                        0x20..=0x2f => State::EscapeIntermediate,
                        0x18 | 0x1a => State::Ground,
                        0x1b => State::Escape,
                        _ => State::Ground,
                    };
                }
                State::EscapeIntermediate => {
                    if !(0x20..=0x2f).contains(&b) {
                        self.state = State::Ground;
                    }
                }
                State::Csi => match b {
                    0x20..=0x3f => {
                        // Parameters and intermediates up to the next byte that ends it.
                        let end = bytes[i..]
                            .iter()
                            .position(|&c| !(0x20..=0x3f).contains(&c))
                            .map_or(bytes.len(), |n| i + n);
                        let room = 32usize.saturating_sub(self.params.len());
                        self.params
                            .extend(bytes[i..end].iter().filter(|&&c| c >= 0x30).take(room));
                        i = end;
                        continue;
                    }
                    0x40..=0x7e => {
                        if matches!(b, b'h' | b'l') {
                            self.private_mode(b == b'h');
                        }
                        self.state = State::Ground;
                    }
                    0x1b => self.state = State::Escape,
                    0x18 | 0x1a => self.state = State::Ground,
                    // Controls inside a CSI act as usual; nothing to do for text.
                    _ => {}
                },
                State::Osc => match b {
                    0x07 | 0x18 | 0x1a => self.state = State::Ground,
                    0x1b => self.state = State::TextEscape,
                    _ => {
                        // Skip to the next byte that can end it.
                        let end = bytes[i..]
                            .iter()
                            .position(|&c| matches!(c, 0x07 | 0x18 | 0x1a | 0x1b))
                            .map_or(bytes.len(), |n| i + n);
                        i = end;
                        continue;
                    }
                },
                State::Text => match b {
                    0x18 | 0x1a => self.state = State::Ground,
                    0x1b => self.state = State::TextEscape,
                    _ => {
                        let end = bytes[i..]
                            .iter()
                            .position(|&c| matches!(c, 0x18 | 0x1a | 0x1b))
                            .map_or(bytes.len(), |n| i + n);
                        i = end;
                        continue;
                    }
                },
                State::TextEscape => {
                    // `ESC \` is ST; any other escape ends the string and starts anew.
                    self.state = if b == b'\\' {
                        State::Ground
                    } else {
                        State::Escape
                    };
                    if b != b'\\' {
                        continue;
                    }
                }
            }
            i += 1;
        }
        bytes.len()
    }

    /// The line being written, if any (for instant triggers).
    pub(crate) fn partial(&self) -> Option<std::borrow::Cow<'_, str>> {
        (!self.alternate && !self.line.is_empty()).then(|| String::from_utf8_lossy(&self.line))
    }

    /// Hand out the line; whether to go on.
    fn end_line(&mut self, on_line: &mut impl FnMut(&str) -> bool) -> bool {
        self.carriage_return = false;
        let go_on = self.alternate || on_line(&String::from_utf8_lossy(&self.line));
        self.line.clear();
        go_on
    }

    /// `CSI ? Pm h` / `l`: track the alternate screen modes.
    fn private_mode(&mut self, set: bool) {
        let Some(params) = self.params.strip_prefix(b"?") else {
            return;
        };
        let alternate = params
            .split(|&b| b == b';')
            .any(|p| matches!(p, b"1049" | b"1047" | b"47"));
        if alternate {
            self.alternate = set;
            self.line.clear();
            self.carriage_return = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(input: &[&[u8]]) -> (Vec<String>, Option<String>) {
        let mut stream = LineStream::default();
        let mut out = Vec::new();
        for chunk in input {
            stream.feed(chunk, |line| out.push(line.to_owned()));
        }
        let partial = stream.partial().map(|p| p.into_owned());
        (out, partial)
    }

    #[test]
    fn strips_sequences_and_splits_lines() {
        let (out, partial) = lines(&[
            b"\x1b[1;31merror:\x1b[0m disk\r\n",
            b"\x1b]0;title\x07plain\n\x1b]8;;https://x\x1b\\link\x1b]8;;\x1b\\ text\r\n",
            b"\x1bP+q4d\x1b\\dcs gone\n",
            b"\x1b(Bcharset\nprompt$ ",
        ]);
        assert_eq!(
            out,
            ["error: disk", "plain", "link text", "dcs gone", "charset"]
        );
        assert_eq!(partial.as_deref(), Some("prompt$ "));
    }

    #[test]
    fn handles_carriage_returns_backspace_and_split_chunks() {
        let (out, _) = lines(&[
            b"progress 10%\rprogress 100%\r\n",
            b"ab\x08c\n",
            b"\xc3",
            b"\xa4 split \x1b[3",
            b"1mutf8\n",
        ]);
        assert_eq!(out, ["progress 100%", "ac", "\u{e4} split utf8"]);
    }

    #[test]
    fn stops_after_a_line_and_goes_on() {
        let mut stream = LineStream::default();
        let input = b"one\r\ntwo\nthree\nfour";
        let mut lines = Vec::new();
        let used = stream.feed_until(input, |line| {
            lines.push(line.to_owned());
            line != "two"
        });
        assert_eq!(&input[used..], b"three\nfour");
        stream.feed(&input[used..], |line| lines.push(line.to_owned()));
        assert_eq!(lines, ["one", "two", "three"]);
        assert_eq!(stream.partial().as_deref(), Some("four"));
    }

    #[test]
    fn skips_the_alternate_screen() {
        let (out, partial) = lines(&[
            b"before\n\x1b[?1049hvim screen\nstuff",
            b"\x1b[?1049lafter\n",
        ]);
        assert_eq!(out, ["before", "after"]);
        assert_eq!(partial, None);
    }
}
