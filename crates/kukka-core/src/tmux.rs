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
pub(crate) const WINDOW_INFO: &str =
    "#{window_id} #{window_active} #{window_layout} #{window_name}";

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
    },
    Live(OutputSink),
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
        self.state
            .lock()
            .panes
            .insert(pane, Route::Opening { sink, state: None });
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

    pub(crate) fn set_version(&self, version: &str) {
        self.state.lock().literal_bytes = literal_bytes_supported(version);
    }

    /// What arrived for the workspace since it last looked.
    pub(crate) fn take_incoming(&self) -> Vec<Incoming> {
        std::mem::take(&mut self.state.lock().inbox)
    }

    /// Handle one message from tmux (on the gateway's reader thread). Returns whether the
    /// workspace has something new.
    pub(crate) fn handle(&self, message: Message) -> bool {
        match message {
            Message::Output { pane, data } => {
                let sink = match self.state.lock().panes.get(&pane) {
                    Some(Route::Live(sink)) => Some(sink.clone()),
                    // Already in the contents on their way, or not shown.
                    _ => None,
                };
                if let Some(sink) = sink {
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
        let (sink, state) = {
            let mut panes = self.state.lock();
            let Some(Route::Opening { sink, state }) = panes.panes.remove(&pane) else {
                return;
            };
            panes.panes.insert(pane, Route::Live(sink.clone()));
            (sink, state)
        };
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

/// tmux 3.0a added `send-keys -H` (bytes as they are). Versions look like `3.0a`, `2.9`,
/// `next-3.6` or `master`.
fn literal_bytes_supported(version: &str) -> bool {
    let version = version.trim().trim_start_matches("next-");
    let digits: String = version
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = digits.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let letter = version[digits.len()..].chars().next();
    match (major, minor) {
        (0, 0) => true, // `master` and other builds from source.
        (m, _) if m > 3 => true,
        (3, n) if n > 0 => true,
        (3, 0) => letter.is_some_and(|c| c.is_ascii_lowercase()),
        _ => false,
    }
}

/// One line of a [`Request::Windows`] reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowInfo {
    pub(crate) id: u32,
    pub(crate) active: bool,
    pub(crate) layout: String,
    pub(crate) name: String,
}

impl WindowInfo {
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let mut fields = line.splitn(4, ' ');
        Some(Self {
            id: protocol::parse_id(fields.next()?.as_bytes(), '@')?,
            active: fields.next()? == "1",
            layout: fields.next()?.to_owned(),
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
    fn knows_which_tmux_types_bytes() {
        for (version, literal) in [
            ("3.0a", true),
            ("3.7c", true),
            ("3.0", false),
            ("2.9a", false),
            ("next-3.6", true),
            ("master", true),
            ("4.0", true),
        ] {
            assert_eq!(literal_bytes_supported(version), literal, "{version}");
        }
    }

    #[test]
    fn reads_window_info() {
        assert_eq!(
            WindowInfo::parse("@2 1 b25d,80x24,0,0,1 my shell"),
            Some(WindowInfo {
                id: 2,
                active: true,
                layout: "b25d,80x24,0,0,1".into(),
                name: "my shell".into()
            })
        );
    }
}
