//! tmux control mode (`tmux -CC`): tmux's windows and panes as kukka tabs and splits.
//!
//! A pane that runs `tmux -CC` becomes the gateway: from the `DCS 1000 p` tmux sends on
//! start until the ST that ends it, its output is tmux's control protocol instead of
//! terminal output. The gateway's reader thread reads it ([`protocol::Reader`]) and hands
//! each tmux pane's output straight to that pane's terminal; everything else (replies the
//! workspace asked for, window and layout changes) goes to the workspace, which shows
//! the tmux windows as tabs of their own window ([`crate::workspace`]). Commands, and the
//! keys typed into tmux panes (`send-keys`), go to tmux on the gateway's PTY.

pub(crate) mod layout;
pub(crate) mod protocol;

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::Sender;

use parking_lot::Mutex;

use crate::session::OutputSink;
pub(crate) use protocol::Message;

/// `display-message` format for a pane's cursor and modes: `pane_id cursor_x cursor_y
/// alternate_on scroll_region_upper scroll_region_lower cursor_flag keypad_flag wrap_flag
/// insert_flag mouse_standard_flag mouse_button_flag mouse_any_flag mouse_sgr_flag`.
const PANE_STATE: &str = "#{pane_id} #{cursor_x} #{cursor_y} #{alternate_on} \
#{scroll_region_upper} #{scroll_region_lower} #{cursor_flag} #{keypad_flag} #{wrap_flag} \
#{insert_flag} #{mouse_standard_flag} #{mouse_button_flag} #{mouse_any_flag} #{mouse_sgr_flag}";

/// `list-windows` (and `display-message` for one window) format: `window_id
/// window_active window_layout window_name`.
pub(crate) const WINDOW_INFO: &str = "#{window_id} #{window_active} #{window_layout} \
     #{window_visible_layout} #{window_zoomed_flag} #{window_name}";

/// Why a command was sent, so its reply goes where it is needed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    /// Nothing to do with the reply.
    Ignore,
    /// `#{version}`, for the workspace.
    Version,
    /// Window ids, layouts and names ([`WINDOW_INFO`]), for the workspace.
    Windows,
    /// A pane's cursor and modes, first of the two replies that open it.
    PaneState { pane: u32 },
    /// A pane's history and screen; output to it is shown from then on.
    PaneScreen { pane: u32 },
}

/// What the gateway has for the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Incoming {
    /// Control mode started: list the windows.
    Started,
    /// A reply to a [`Request::Version`] or [`Request::Windows`]; `None` when it failed.
    Reply {
        request: Request,
        lines: Option<Vec<String>>,
    },
    /// A notification (layout, windows, session, `%exit`).
    Notification(Message),
    /// Control mode ended: the gateway is a terminal again.
    Ended,
}

/// Where a tmux pane's output goes.
enum Route {
    /// Its contents are on the way ([`Request::PaneScreen`]) and already hold any output
    /// sent until they arrive.
    Opening {
        sink: OutputSink,
        state: Option<PaneState>,
        /// Shown before (it was paused): its terminal starts over.
        again: bool,
    },
    Live {
        sink: OutputSink,
        titles: ScreenTitles,
    },
}

/// Takes out the window names programs give tmux the way they would give screen (`ESC k`
/// name `ESC \`, sent where TERM is screen or tmux, as zsh frameworks do before each
/// command): tmux keeps them to itself, and a terminal shows the name as text. The place in
/// such a sequence carries over from one `%output` to the next.
#[derive(Debug, Default)]
struct ScreenTitles {
    state: TitleState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TitleState {
    #[default]
    Ground,
    /// An ESC that may start a name, held back until the next byte tells.
    Escape,
    Name,
    /// An ESC in a name: `\` ends it.
    NameEscape,
}

impl ScreenTitles {
    fn strip<'a>(&mut self, data: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        const ESC: u8 = 0x1b;
        if self.state == TitleState::Ground && !data.contains(&ESC) {
            return data.into();
        }
        let mut out = Vec::with_capacity(data.len() + 1);
        for &byte in data {
            self.state = match (self.state, byte) {
                (TitleState::Ground, ESC) => TitleState::Escape,
                (TitleState::Ground, _) => {
                    out.push(byte);
                    TitleState::Ground
                }
                // BEL ends a name as ST does; CAN and SUB cancel it.
                (TitleState::Name, 0x07 | 0x18 | 0x1a) | (TitleState::NameEscape, b'\\') => {
                    TitleState::Ground
                }
                (TitleState::Name, ESC) => TitleState::NameEscape,
                (TitleState::Name, _) => TitleState::Name,
                // After an ESC (any other escape also ends a name): a name, or the escape
                // sequence it starts.
                (TitleState::Escape | TitleState::NameEscape, b'k') => TitleState::Name,
                (TitleState::Escape | TitleState::NameEscape, ESC) => {
                    if self.state == TitleState::Escape {
                        out.push(ESC);
                    }
                    TitleState::Escape
                }
                (TitleState::Escape | TitleState::NameEscape, _) => {
                    out.extend_from_slice(&[ESC, byte]);
                    TitleState::Ground
                }
            };
        }
        out.into()
    }
}

/// The link to one tmux client: shared by the gateway's reader thread, the workspace, and
/// the input of the tmux panes.
pub(crate) struct Gateway {
    /// The gateway's PTY input.
    input: Sender<Vec<u8>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Commands sent and not answered yet, oldest first.
    pending: VecDeque<Request>,
    panes: HashMap<u32, Route>,
    inbox: Vec<Incoming>,
    /// tmux 3.0a or later: `send-keys -H` types any byte as it is.
    literal_bytes: bool,
}

impl Gateway {
    pub(crate) fn new(input: Sender<Vec<u8>>) -> Self {
        let gateway = Self {
            input,
            state: Mutex::new(State::default()),
        };
        gateway.state.lock().inbox.push(Incoming::Started);
        gateway
    }

    /// Send a command; its reply goes where `request` says.
    pub(crate) fn send(&self, command: &str, request: Request) {
        let mut state = self.state.lock();
        state.pending.push_back(request);
        // In order with the queue, so replies line up with requests.
        let _ = self.input.send(format!("{command}\n").into_bytes());
    }

    /// Type `bytes` into tmux pane `pane`.
    pub(crate) fn send_keys(&self, pane: u32, bytes: &[u8]) {
        let literal = self.state.lock().literal_bytes;
        for command in protocol::send_keys(pane, bytes, literal) {
            self.send(&command, Request::Ignore);
        }
    }

    /// Show tmux pane `pane` in the session behind `sink`: its state and contents are
    /// fetched, then its output is fed live.
    pub(crate) fn open_pane(&self, pane: u32, sink: OutputSink) {
        self.state.lock().panes.insert(
            pane,
            Route::Opening {
                sink,
                state: None,
                again: false,
            },
        );
        self.fetch_pane(pane);
    }

    /// Ask for a pane's state and contents ([`Route::Opening`]).
    fn fetch_pane(&self, pane: u32) {
        self.send(
            &format!(
                "display-message -p -t %{pane} {}",
                protocol::quote(PANE_STATE)
            ),
            Request::PaneState { pane },
        );
        self.send(
            &format!("capture-pane -p -e -J -t %{pane} -S -"),
            Request::PaneScreen { pane },
        );
    }

    /// Stop showing tmux pane `pane` (it closed).
    pub(crate) fn forget_pane(&self, pane: u32) {
        self.state.lock().panes.remove(&pane);
    }

    /// Take tmux's `#{version}`. Returns whether it has format subscriptions
    /// (`refresh-client -B`, tmux 3.2).
    pub(crate) fn set_version(&self, version: &str) -> bool {
        self.state.lock().literal_bytes = at_least(version, (3, 0, Some('a')));
        at_least(version, (3, 2, None))
    }

    /// What arrived for the workspace since it last looked.
    pub(crate) fn take_incoming(&self) -> Vec<Incoming> {
        std::mem::take(&mut self.state.lock().inbox)
    }

    /// Handle one message from tmux (on the gateway's reader thread). Returns whether the
    /// workspace has something new.
    pub(crate) fn handle(&self, message: Message) -> bool {
        match message {
            // Behind by `pause-after`: what tmux shows of the pane now, then its output
            // again (what came meanwhile is skipped, as iTerm2 does).
            Message::Pause { pane } => {
                let mut state = self.state.lock();
                if let Some(Route::Live { sink, .. }) = state.panes.remove(&pane) {
                    state.panes.insert(
                        pane,
                        Route::Opening {
                            sink,
                            state: None,
                            again: true,
                        },
                    );
                    drop(state);
                    self.fetch_pane(pane);
                    self.send(
                        &format!("refresh-client -A '%{pane}:continue'"),
                        Request::Ignore,
                    );
                }
                false
            }
            Message::Output { pane, data } => {
                let routed = match self.state.lock().panes.get_mut(&pane) {
                    Some(Route::Live { sink, titles }) => Some((sink.clone(), titles.strip(&data))),
                    // Already in the contents on their way, or not shown.
                    _ => None,
                };
                if let Some((sink, data)) = routed {
                    sink.feed(&data);
                }
                false
            }
            Message::Reply { lines, error } => {
                let request = self.state.lock().pending.pop_front();
                match request {
                    Some(Request::PaneState { pane }) => {
                        let state = lines.first().and_then(|line| PaneState::parse(line));
                        if let Some(Route::Opening { state: slot, .. }) =
                            self.state.lock().panes.get_mut(&pane)
                        {
                            *slot = state.filter(|_| !error);
                        }
                        false
                    }
                    Some(Request::PaneScreen { pane }) => {
                        self.show_pane(pane, (!error).then_some(lines));
                        false
                    }
                    Some(request @ (Request::Version | Request::Windows)) => {
                        let lines = (!error).then(|| {
                            lines
                                .iter()
                                .map(|line| String::from_utf8_lossy(line).into_owned())
                                .collect()
                        });
                        self.push(Incoming::Reply { request, lines })
                    }
                    Some(Request::Ignore) | None => false,
                }
            }
            Message::End => self.push(Incoming::Ended),
            notification => self.push(Incoming::Notification(notification)),
        }
    }

    fn push(&self, incoming: Incoming) -> bool {
        self.state.lock().inbox.push(incoming);
        true
    }

    /// A pane's contents arrived: draw them, put the cursor and modes where tmux has them,
    /// and show its output from now on.
    fn show_pane(&self, pane: u32, lines: Option<Vec<Vec<u8>>>) {
        let (sink, state, again) = {
            let mut panes = self.state.lock();
            let Some(Route::Opening { sink, state, again }) = panes.panes.remove(&pane) else {
                return;
            };
            panes.panes.insert(
                pane,
                Route::Live {
                    sink: sink.clone(),
                    titles: ScreenTitles::default(),
                },
            );
            (sink, state, again)
        };
        if again {
            // A full reset and no history: the contents come whole.
            sink.feed(b"\x1bc\x1b[3J");
        }
        sink.feed(&screen_bytes(
            lines.as_deref().unwrap_or_default(),
            state.as_ref(),
        ));
    }
}

/// Terminal output that recreates a pane: its alternate screen when tmux is on it, the
/// captured lines (history, then the screen, colours as escape sequences), then the
/// scroll region, cursor and modes tmux reported.
fn screen_bytes(lines: &[Vec<u8>], state: Option<&PaneState>) -> Vec<u8> {
    let mut out = Vec::new();
    if state.is_some_and(|s| s.alternate) {
        out.extend_from_slice(b"\x1b[?1049h");
    }
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(line);
    }
    out.extend_from_slice(b"\x1b[0m");
    if let Some(state) = state {
        state.restore(&mut out);
    }
    out
}

/// A pane's cursor and modes as tmux reports them ([`PANE_STATE`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaneState {
    pub(crate) cursor: (u16, u16),
    pub(crate) alternate: bool,
    pub(crate) scroll_region: (u16, u16),
    pub(crate) cursor_keys: bool,
    pub(crate) keypad: bool,
    pub(crate) wrap: bool,
    pub(crate) insert: bool,
    /// Mouse reporting: standard (1000), button (1002), any (1003), SGR (1006).
    pub(crate) mouse: [bool; 4],
}

impl PaneState {
    fn parse(line: &[u8]) -> Option<Self> {
        let line = std::str::from_utf8(line).ok()?;
        let mut fields = line.split(' ');
        let _pane = fields.next()?;
        let mut number = || fields.next()?.parse::<u16>().ok();
        let cursor = (number()?, number()?);
        let alternate = number()? == 1;
        let scroll_region = (number()?, number()?);
        let mut flag = || number().map(|v| v == 1);
        Some(Self {
            cursor,
            alternate,
            scroll_region,
            cursor_keys: flag()?,
            keypad: flag()?,
            wrap: flag()?,
            insert: flag()?,
            mouse: [flag()?, flag()?, flag()?, flag()?],
        })
    }

    /// Escape sequences that set this state on a terminal of the pane's size.
    fn restore(&self, out: &mut Vec<u8>) {
        use std::io::Write as _;
        let (upper, lower) = self.scroll_region;
        // Moves the cursor home, so before the cursor.
        let _ = write!(out, "\x1b[{};{}r", upper + 1, lower + 1);
        let _ = write!(out, "\x1b[{};{}H", self.cursor.1 + 1, self.cursor.0 + 1);
        let modes = [
            (self.cursor_keys, "\x1b[?1h"),
            (self.keypad, "\x1b="),
            (!self.wrap, "\x1b[?7l"),
            (self.insert, "\x1b[4h"),
            (self.mouse[0], "\x1b[?1000h"),
            (self.mouse[1], "\x1b[?1002h"),
            (self.mouse[2], "\x1b[?1003h"),
            (self.mouse[3], "\x1b[?1006h"),
        ];
        for (on, sequence) in modes {
            if on {
                out.extend_from_slice(sequence.as_bytes());
            }
        }
    }
}

/// Whether tmux `version` is `wanted` (major, minor, letter) or later. Versions look like
/// `3.0a`, `2.9`, `next-3.6` or `master`; builds from source count as the newest.
/// (tmux 3.0a added `send-keys -H`, bytes as they are.)
fn at_least(version: &str, wanted: (u32, u32, Option<char>)) -> bool {
    let version = version.trim().trim_start_matches("next-");
    let digits: String = version
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = digits.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    if (major, minor) == (0, 0) {
        return true;
    }
    let letter = version[digits.len()..]
        .chars()
        .next()
        .filter(char::is_ascii_lowercase);
    (major, minor, letter) >= wanted
}

/// One line of a [`Request::Windows`] reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowInfo {
    pub(crate) id: u32,
    pub(crate) active: bool,
    pub(crate) layout: String,
    /// While a pane is zoomed: the layout that shows (that pane over the whole window).
    pub(crate) zoom: Option<String>,
    pub(crate) name: String,
}

impl WindowInfo {
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let mut fields = line.splitn(6, ' ');
        let id = protocol::parse_id(fields.next()?.as_bytes(), '@')?;
        let active = fields.next()? == "1";
        let layout = fields.next()?.to_owned();
        let visible = fields.next()?;
        let zoomed = fields.next()? == "1";
        Some(Self {
            id,
            active,
            layout,
            zoom: (zoomed && !visible.is_empty()).then(|| visible.to_owned()),
            name: fields.next().unwrap_or_default().to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pane_state() {
        let state = PaneState::parse(b"%3 5 2 0 0 23 1 0 1 0 1 0 0 1").unwrap();
        assert_eq!(state.cursor, (5, 2));
        assert_eq!(state.scroll_region, (0, 23));
        assert!(state.cursor_keys && state.wrap && !state.alternate);
        assert_eq!(state.mouse, [true, false, false, true]);
        let mut out = Vec::new();
        state.restore(&mut out);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\x1b[1;24r\x1b[3;6H\x1b[?1h\x1b[?1000h\x1b[?1006h"
        );
        assert!(PaneState::parse(b"%3 x").is_none());
    }

    #[test]
    fn rebuilds_a_screen() {
        let lines = vec![b"one".to_vec(), b"\x1b[1mtwo".to_vec()];
        assert_eq!(
            screen_bytes(&lines, None),
            b"one\r\n\x1b[1mtwo\x1b[0m".to_vec()
        );
    }

    #[test]
    fn takes_out_screen_window_names() {
        let mut titles = ScreenTitles::default();
        let mut strip = |data: &[u8]| titles.strip(data).into_owned();
        // What zsh frameworks print before running `echo`, and other escapes untouched.
        assert_eq!(
            strip(b"\x1b]2;echo hi\x1b\\\x1bkecho\x1b\\hi\r\n\x1b[1m"),
            b"\x1b]2;echo hi\x1b\\hi\r\n\x1b[1m"
        );
        // Split anywhere across `%output` lines, also between ESC and `k`.
        assert_eq!(strip(b"a\x1b"), b"a");
        assert_eq!(strip(b"kna"), b"");
        assert_eq!(strip(b"me\x1b"), b"");
        assert_eq!(strip(b"\\b"), b"b");
        // A held ESC that starts something else comes out with it; BEL ends a name too.
        assert_eq!(strip(b"\x1b"), b"");
        assert_eq!(strip(b"[Kc\x1bkx\x07d"), b"\x1b[Kcd");
        // An escape inside a name ends it and is kept.
        assert_eq!(strip(b"\x1bkx\x1b[0me"), b"\x1b[0me");
        assert_eq!(strip(b"plain"), b"plain");
    }

    #[test]
    fn compares_tmux_versions() {
        for (version, bytes, subscriptions) in [
            ("3.0a", true, false),
            ("3.7c", true, true),
            ("3.0", false, false),
            ("2.9a", false, false),
            ("3.2", true, true),
            ("3.1c", true, false),
            ("next-3.6", true, true),
            ("master", true, true),
            ("4.0", true, true),
        ] {
            assert_eq!(at_least(version, (3, 0, Some('a'))), bytes, "{version}");
            assert_eq!(at_least(version, (3, 2, None)), subscriptions, "{version}");
        }
    }

    #[test]
    fn reads_window_info() {
        assert_eq!(
            WindowInfo::parse("@2 1 b25d,80x24,0,0,1 b25d,80x24,0,0,1 0 my shell"),
            Some(WindowInfo {
                id: 2,
                active: true,
                layout: "b25d,80x24,0,0,1".into(),
                zoom: None,
                name: "my shell".into()
            })
        );
        let zoomed = WindowInfo::parse(
            "@3 0 58c0,80x24,0,0{40x24,0,0,1,39x24,41,0,2} c0de,80x24,0,0,2 1 vim",
        )
        .unwrap();
        assert_eq!(zoomed.zoom.as_deref(), Some("c0de,80x24,0,0,2"));
    }
}
