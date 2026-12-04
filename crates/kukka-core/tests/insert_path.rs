//! Paste Escaped with a real shell: the text that the core types is read back by `sh` as one
//! argument, or the core asks first. (cmd.exe and PowerShell quoting: unit tests of
//! `shell_quote`.)
#![cfg(unix)]

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use kukka_core::shell_quote::QuotedPaste;
use kukka_core::{Action, Config, Frame, Notify, PaneId, Workspace, WorkspaceEvent};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Reads lines and prints the words that `sh` reads in each, as `[word]` and their count.
const READ_ARGS: &str = r#"printf 'ready\n'; while read -r x; do eval "set -- $x"; printf '[%s]' "$@"; printf ' %d args\n' $#; done"#;

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Harness {
    fn new(script: &str) -> Self {
        let mut config = Config::default();
        config.terminal.command = ["/bin/sh", "-c", script].map(str::to_owned).to_vec();
        let (wake, woken) = mpsc::channel();
        let notifier = Arc::new(move |_: Notify| {
            let _ = wake.send(());
        });
        let (ws, problems) = Workspace::new(config, notifier);
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    fn open(&mut self) -> PaneId {
        let window = self.ws.open_window(None).unwrap();
        self.ws.focused_pane(window).unwrap()
    }

    /// Take events, as a frontend does, until `done` is true; returns the events.
    fn wait_until(&mut self, what: &str, done: impl Fn(&Self) -> bool) -> Vec<WorkspaceEvent> {
        let deadline = Instant::now() + TIMEOUT;
        let mut events = Vec::new();
        loop {
            events.extend(self.ws.poll_events());
            if done(self) {
                return events;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    fn wait_for_text(&mut self, pane: PaneId, text: &str) {
        self.wait_until(&format!("{text:?} in pane {}", pane.get()), |h| {
            screen(&h.ws, pane).contains(text)
        });
    }
}

fn screen(ws: &Workspace, pane: PaneId) -> String {
    let Some(session) = ws.session(pane) else {
        return String::new();
    };
    let _ = session.fill_frame(&mut Frame::default());
    session.text(true).unwrap_or_default()
}

#[test]
fn paste_escaped_types_the_clipboard_as_one_argument() {
    let mut h = Harness::new(READ_ARGS);
    let pane = h.open();
    h.wait_for_text(pane, "ready");
    assert!(h.ws.perform(Action::PasteEscaped, pane).unwrap());
    assert!(
        h.ws.poll_events()
            .contains(&WorkspaceEvent::PasteEscapedRequested { pane })
    );

    let text = r#"it's $HOME "x" a|b>c \ `id`"#;
    assert_eq!(h.ws.paste_escaped(pane, text).unwrap(), QuotedPaste::Pasted);
    h.ws.session(pane).unwrap().write(b"\n");
    h.wait_for_text(pane, &format!("[{text}] 1 args"));

    // One line ending at the end comes with many copies: it is dropped.
    for (copied, typed) in [("one line\n", "one line"), ("dos\r\n", "dos"), ("\n", "")] {
        assert_eq!(
            h.ws.paste_escaped(pane, copied).unwrap(),
            QuotedPaste::Pasted
        );
        h.ws.session(pane).unwrap().write(b"!\n");
        h.wait_for_text(pane, &format!("[{typed}!] 1 args"));
    }

    // A control character could edit the shell's line: nothing is typed before a question.
    assert_eq!(
        h.ws.paste_escaped(pane, "a\x15b\nc").unwrap(),
        QuotedPaste::NeedsConfirmation("'a\x15b\nc'".into())
    );
    for two_lines in ["a\n\n", "a\r", "a\n\r\n"] {
        assert!(
            matches!(
                h.ws.paste_escaped(pane, two_lines).unwrap(),
                QuotedPaste::NeedsConfirmation(_)
            ),
            "{two_lines:?}"
        );
    }
    assert_eq!(h.ws.paste_escaped(pane, "").unwrap(), QuotedPaste::Pasted);
    h.ws.session(pane).unwrap().write(b"after\n");
    h.wait_for_text(pane, "[after] 1 args");
}
