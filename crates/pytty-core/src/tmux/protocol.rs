//! The text protocol tmux speaks to a control client (`tmux -CC`): notifications such as
//! `%output` and `%layout-change`, and the output of each command wrapped in `%begin` and
//! `%end` (or `%error`). See <https://github.com/tmux/tmux/wiki/Control-Mode>.

/// Something tmux said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Message {
    /// The answer to the oldest command pytty sent that has none yet: its output lines,
    /// and whether it failed.
    Reply {
        lines: Vec<Vec<u8>>,
        error: bool,
    },
    /// Output of a program in a pane, unescaped.
    Output {
        pane: u32,
        data: Vec<u8>,
    },
    /// A window's panes or their sizes changed. `zoom`: what shows while a pane is zoomed
    /// (`resize-pane -Z`), that pane over the whole window.
    LayoutChange {
        window: u32,
        layout: String,
        zoom: Option<String>,
    },
    WindowAdd {
        window: u32,
    },
    WindowClose {
        window: u32,
    },
    WindowRenamed {
        window: u32,
        name: String,
    },
    /// The active pane of a window changed.
    WindowPaneChanged {
        window: u32,
        pane: u32,
    },
    /// The client's session changed (also right after attaching).
    SessionChanged {
        session: u32,
        name: String,
    },
    /// The active window of a session changed.
    SessionWindowChanged {
        session: u32,
        window: u32,
    },
    /// tmux stopped sending a pane's output: pytty fell behind it by `pause-after`.
    Pause {
        pane: u32,
    },
    /// The client detached or tmux exited; the control stream ends after this.
    Exit {
        reason: Option<String>,
    },
    /// The control stream ended (the ST after `%exit`): the gateway is a terminal again.
    /// Bytes after it belong to the terminal.
    End,
}

/// Splits tmux's control stream into [`Message`]s. Feed it bytes as they arrive.
#[derive(Debug, Default)]
pub(crate) struct Reader {
    line: Vec<u8>,
    /// Inside a `%begin` block for one of pytty's commands: the lines so far.
    block: Option<Vec<Vec<u8>>>,
    /// Inside a block for a command pytty did not send (the attach command itself).
    foreign: bool,
    /// `%exit` arrived; the ST that ends the stream follows.
    exited: bool,
    ended: bool,
}

impl Reader {
    /// Read `bytes`, calling `on` for each message. Returns how many bytes belong to the
    /// control stream: fewer than given only once it ended ([`Message::End`]). The rest,
    /// from the ST that ends control mode, is terminal output again: the terminal needs the
    /// ST to end the DCS that started control mode.
    pub(crate) fn feed(&mut self, bytes: &[u8], mut on: impl FnMut(Message)) -> usize {
        let mut used = 0;
        while used < bytes.len() && !self.ended {
            let rest = &bytes[used..];
            // Lines outside replies start with `%`; an ESC there is the ST (also when
            // tmux went away without an %exit line).
            let between = self.line.is_empty() && self.block.is_none() && !self.foreign;
            if self.exited || (between && rest[0] == 0x1b) {
                match memchr::memchr(0x1b, rest) {
                    Some(at) => {
                        used += at;
                        self.ended = true;
                        on(Message::End);
                    }
                    None => used = bytes.len(),
                }
                continue;
            }
            match memchr::memchr(b'\n', rest) {
                Some(end) => {
                    self.line.extend_from_slice(&rest[..end]);
                    used += end + 1;
                    let mut line = std::mem::take(&mut self.line);
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                    if let Some(message) = self.line_done(line) {
                        on(message);
                    }
                }
                None => {
                    self.line.extend_from_slice(rest);
                    used = bytes.len();
                }
            }
        }
        used
    }

    /// The control stream ended: what follows is terminal output.
    pub(crate) fn ended(&self) -> bool {
        self.ended
    }

    fn line_done(&mut self, line: Vec<u8>) -> Option<Message> {
        if let Some(lines) = &mut self.block {
            if let Some(error) = block_end(&line) {
                let lines = std::mem::take(lines);
                self.block = None;
                return Some(Message::Reply { lines, error });
            }
            lines.push(line);
            return None;
        }
        if self.foreign {
            self.foreign = block_end(&line).is_none();
            return None;
        }
        let text = String::from_utf8_lossy(&line);
        let mut words = text.splitn(2, ' ');
        let name = words.next().unwrap_or_default();
        let rest = words.next().unwrap_or_default();
        match name {
            "%begin" => {
                // Flags, the last argument, have bit 1 for commands this client sent
                // (old tmux leaves them out); 0 marks the server's own, like the attach.
                let flags = rest.split(' ').nth(2).and_then(|f| f.parse::<u32>().ok());
                if flags.is_none_or(|flags| flags & 1 == 1) {
                    self.block = Some(Vec::new());
                } else {
                    self.foreign = true;
                }
                None
            }
            "%output" => {
                // Unescape from the raw bytes: the data need not be UTF-8.
                let (pane, data) = split_id(&line["%output ".len()..])?;
                Some(Message::Output {
                    pane: parse_id(pane, '%')?,
                    data: unescape(data),
                })
            }
            "%extended-output" => {
                let body = &line["%extended-output ".len()..];
                let (pane, rest) = split_id(body)?;
                // `%pane age ... : data`
                let at = rest
                    .windows(3)
                    .position(|w| w == b" : ")
                    .map(|at| at + 3)
                    .or_else(|| rest.starts_with(b": ").then_some(2))?;
                Some(Message::Output {
                    pane: parse_id(pane, '%')?,
                    data: unescape(&rest[at..]),
                })
            }
            "%layout-change" => {
                // `@window layout visible-layout flags`; the flags have Z while zoomed.
                let mut args = rest.split(' ');
                let window = parse_id(args.next()?.as_bytes(), '@')?;
                let layout = args.next()?.to_owned();
                let visible = args.next();
                let zoomed = args.next().is_some_and(|flags| flags.contains('Z'));
                Some(Message::LayoutChange {
                    window,
                    layout,
                    zoom: visible.filter(|_| zoomed).map(str::to_owned),
                })
            }
            "%pause" => Some(Message::Pause {
                pane: parse_id(rest.as_bytes(), '%')?,
            }),
            "%window-add" => Some(Message::WindowAdd {
                window: parse_id(rest.as_bytes(), '@')?,
            }),
            "%window-close" => Some(Message::WindowClose {
                window: parse_id(rest.as_bytes(), '@')?,
            }),
            "%window-renamed" => {
                let (window, name) = rest.split_once(' ').unwrap_or((rest, ""));
                Some(Message::WindowRenamed {
                    window: parse_id(window.as_bytes(), '@')?,
                    name: name.to_owned(),
                })
            }
            "%window-pane-changed" => {
                let (window, pane) = rest.split_once(' ')?;
                Some(Message::WindowPaneChanged {
                    window: parse_id(window.as_bytes(), '@')?,
                    pane: parse_id(pane.as_bytes(), '%')?,
                })
            }
            "%session-changed" => {
                let (session, name) = rest.split_once(' ').unwrap_or((rest, ""));
                Some(Message::SessionChanged {
                    session: parse_id(session.as_bytes(), '$')?,
                    name: name.to_owned(),
                })
            }
            "%session-window-changed" => {
                let (session, window) = rest.split_once(' ')?;
                Some(Message::SessionWindowChanged {
                    session: parse_id(session.as_bytes(), '$')?,
                    window: parse_id(window.as_bytes(), '@')?,
                })
            }
            "%exit" => {
                self.exited = true;
                Some(Message::Exit {
                    reason: (!rest.is_empty()).then(|| rest.to_owned()),
                })
            }
            // Other notifications (sessions-changed, pane-mode-changed, unlinked windows,
            // subscriptions, continue, client messages) need nothing here.
            _ => None,
        }
    }
}

/// `%end` or `%error` closing a block: `Some(is_error)`.
fn block_end(line: &[u8]) -> Option<bool> {
    if line.starts_with(b"%end ") {
        Some(false)
    } else if line.starts_with(b"%error ") {
        Some(true)
    } else {
        None
    }
}

/// `id rest` split at the first space.
fn split_id(body: &[u8]) -> Option<(&[u8], &[u8])> {
    match memchr::memchr(b' ', body) {
        Some(at) => Some((&body[..at], &body[at + 1..])),
        None => Some((body, &[])),
    }
}

/// `%12`, `@3`, `$0`: the number after the sigil.
pub(crate) fn parse_id(text: &[u8], sigil: char) -> Option<u32> {
    let text = std::str::from_utf8(text).ok()?;
    text.strip_prefix(sigil)?.parse().ok()
}

/// tmux escapes bytes below 32 and the backslash as `\ooo` (octal).
fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        match memchr::memchr(b'\\', &data[i..]) {
            None => {
                out.extend_from_slice(&data[i..]);
                break;
            }
            Some(at) => {
                out.extend_from_slice(&data[i..i + at]);
                i += at;
                let octal = data
                    .get(i + 1..i + 4)
                    .filter(|digits| digits.iter().all(|d| (b'0'..=b'7').contains(d)))
                    .map(|d| (d[0] - b'0') * 64 + (d[1] - b'0') * 8 + (d[2] - b'0'));
                match octal {
                    Some(byte) => {
                        out.push(byte);
                        i += 4;
                    }
                    None => {
                        out.push(b'\\');
                        i += 1;
                    }
                }
            }
        }
    }
    out
}

/// A tmux command argument in single quotes, safe for any text. Control characters are
/// dropped: a line break would end the command.
pub(crate) fn quote(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `send-keys` commands that type `bytes` into pane `pane`, each at most about 1000
/// characters (longer command lines upset old tmux versions). With `literal_bytes`
/// (tmux 3.0a and later) every byte goes through `-H` as it is; otherwise as characters.
pub(crate) fn send_keys(pane: u32, bytes: &[u8], literal_bytes: bool) -> Vec<String> {
    const MAX: usize = 300;
    if literal_bytes {
        return bytes
            .chunks(MAX)
            .map(|chunk| {
                let mut command = format!("send-keys -H -t %{pane}");
                for byte in chunk {
                    command.push_str(&format!(" {byte:02x}"));
                }
                command
            })
            .collect();
    }
    // Older tmux: characters as hex code points (`0x41`), which it encodes itself.
    let text = String::from_utf8_lossy(bytes);
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(MAX / 3)
        .map(|chunk| {
            let mut command = format!("send-keys -t %{pane}");
            for c in chunk {
                command.push_str(&format!(" 0x{:x}", u32::from(*c)));
            }
            command
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(chunks: &[&[u8]]) -> Vec<Message> {
        let mut reader = Reader::default();
        let mut out = Vec::new();
        for chunk in chunks {
            reader.feed(chunk, |message| out.push(message));
        }
        out
    }

    #[test]
    fn reads_notifications_and_replies() {
        let got = read(&[
            b"%begin 1578920019 258 0\n%end 1578920019 258 0\n%window-add @1\n",
            b"%sessions-changed\n%session-changed $1 main\n%output %1 ls /\\015\\015\\012\n",
            b"%begin 1 2 1\n%output in a reply\nsecond\n%end 1 2 1\n%layout-",
            b"change @1 b25d,80x24,0,0,1 b25d,80x24,0,0,1 *\n%begin 1 3 1\nbad\n%error 1 3 1\n",
            b"%layout-change @1 58c0,80x24,0,0{40x24,0,0,1,39x24,41,0,2} c0de,80x24,0,0,2 *Z\n",
            b"%pause %2\n%window-renamed @1 my shell\n%window-close @1\n",
        ]);
        assert_eq!(
            got,
            vec![
                Message::WindowAdd { window: 1 },
                Message::SessionChanged {
                    session: 1,
                    name: "main".into()
                },
                Message::Output {
                    pane: 1,
                    data: b"ls /\r\r\n".to_vec()
                },
                Message::Reply {
                    lines: vec![b"%output in a reply".to_vec(), b"second".to_vec()],
                    error: false
                },
                Message::LayoutChange {
                    window: 1,
                    layout: "b25d,80x24,0,0,1".into(),
                    zoom: None,
                },
                Message::Reply {
                    lines: vec![b"bad".to_vec()],
                    error: true
                },
                Message::LayoutChange {
                    window: 1,
                    layout: "58c0,80x24,0,0{40x24,0,0,1,39x24,41,0,2}".into(),
                    zoom: Some("c0de,80x24,0,0,2".into()),
                },
                Message::Pause { pane: 2 },
                Message::WindowRenamed {
                    window: 1,
                    name: "my shell".into()
                },
                Message::WindowClose { window: 1 },
            ]
        );
    }

    #[test]
    fn output_is_unescaped_from_bytes() {
        let got = read(&[b"%output %12 a\\134b\\033[1m\xff\\9\n"]);
        assert_eq!(
            got,
            vec![Message::Output {
                pane: 12,
                data: b"a\\b\x1b[1m\xff\\9".to_vec()
            }]
        );
        let got = read(&[b"%extended-output %3 150 : hi\\012\n"]);
        assert_eq!(
            got,
            vec![Message::Output {
                pane: 3,
                data: b"hi\n".to_vec()
            }]
        );
    }

    #[test]
    fn the_stream_ends_after_exit() {
        let mut reader = Reader::default();
        let mut got = Vec::new();
        let stream = b"%output %1 bye\n%exit\n\x1b\\$ prompt";
        let used = reader.feed(stream, |m| got.push(m));
        // The ST goes back to the terminal with what follows.
        assert_eq!(&stream[used..], b"\x1b\\$ prompt");
        assert!(reader.ended());
        assert_eq!(
            got,
            vec![
                Message::Output {
                    pane: 1,
                    data: b"bye".to_vec()
                },
                Message::Exit { reason: None },
                Message::End,
            ]
        );
        // Split anywhere; a reply may start with an ESC (captured colours).
        let mut reader = Reader::default();
        let mut got = Vec::new();
        for chunk in [
            &b"%begin 1 1 1\n\x1b[31mred\n%end 1 1 1\n%ex"[..],
            b"it detached\n\x1b",
        ] {
            let used = reader.feed(chunk, |m| got.push(m));
            if reader.ended() {
                assert_eq!(&chunk[used..], b"\x1b");
            }
        }
        assert_eq!(
            got,
            vec![
                Message::Reply {
                    lines: vec![b"\x1b[31mred".to_vec()],
                    error: false
                },
                Message::Exit {
                    reason: Some("detached".into())
                },
                Message::End,
            ]
        );
    }

    #[test]
    fn types_keys() {
        assert_eq!(
            send_keys(3, b"a\x1b[A", true),
            vec!["send-keys -H -t %3 61 1b 5b 41".to_owned()]
        );
        assert_eq!(
            send_keys(3, "aé".as_bytes(), false),
            vec!["send-keys -t %3 0x61 0xe9".to_owned()]
        );
        assert_eq!(send_keys(1, &[b'x'; 700], true).len(), 3);
        assert_eq!(quote("it's"), r"'it'\''s'");
    }
}
