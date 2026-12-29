//! Paste Escaped and Insert Path with a real shell: the text that the core types is read
//! back by `sh` as one argument, or the core asks first. Insert Path lists a temporary
//! folder on a worker thread. (cmd.exe and PowerShell quoting: unit tests of `shell_quote`.)
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pytty_core::shell_quote::QuotedPaste;
use pytty_core::workspace::AppUi;
use pytty_core::{
    Action, Config, Frame, Notify, PaneId, PathItemKind, PathList, Unavailable, Workspace,
    WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Reads lines and prints the words that `sh` reads in each, as `[word]` and their count.
/// `READ_ARGS_IN` reports a folder first (OSC 7, on `host`).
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

fn read_args_in(host: &str, dir: &Path) -> String {
    format!(
        "printf '\\033]7;file://{host}{}\\007'; {READ_ARGS}",
        dir.display()
    )
}

/// A new empty folder (its real path: OSC 7 reports that).
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pytty-insert-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::canonicalize(dir).unwrap()
}

/// The list of `dir` for `query`, read on the worker thread first when it is not yet.
fn list(h: &mut Harness, pane: PaneId, dir: &Path, query: &str) -> PathList {
    if h.ws.insert_path_items(pane, dir, query) == PathList::Loading {
        h.wait_until("the folder", |h| {
            h.ws.insert_path_items(pane, dir, query) != PathList::Loading
        });
    }
    h.ws.insert_path_items(pane, dir, query)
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

/// The folder of the shell is listed on a worker thread; the picked names reach the shell as
/// they are, one argument each, relative to its folder; a name with a control character asks
/// first.
#[test]
fn insert_path_lists_the_folder_and_types_the_pick() {
    let dir = temp_dir("list");
    std::fs::create_dir(dir.join("a folder")).unwrap();
    for name in [
        "with space.txt",
        "it's.txt",
        "$HOME.txt",
        "ctrl\x01.txt",
        ".hidden",
    ] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    let mut h = Harness::new(&read_args_in("localhost", &dir));
    let pane = h.open();
    h.wait_for_text(pane, "ready");
    let window = h.ws.window_of(pane).unwrap();
    assert!(h.ws.action_info(Action::InsertPath, pane).enabled);
    assert!(h.ws.perform(Action::InsertPath, pane).unwrap());
    assert!(h.ws.poll_events().contains(&WorkspaceEvent::Ui {
        window,
        ui: AppUi::InsertPath(pane),
    }));
    let start = h.ws.insert_path_start(pane).unwrap();
    assert_eq!(start.directory, dir);

    // The first call starts the read; the event says when to ask again.
    assert_eq!(h.ws.insert_path_items(pane, &dir, ""), PathList::Loading);
    let mut events = h.wait_until("the items", |h| {
        h.ws.insert_path_items(pane, &dir, "") != PathList::Loading
    });
    // The read can end after the last look at the events.
    events.extend(h.ws.poll_events());
    assert!(
        events.contains(&WorkspaceEvent::InsertPathReady { pane }),
        "{events:?}"
    );
    let PathList::Ready(items) = h.ws.insert_path_items(pane, &dir, "") else {
        panic!("no items");
    };
    let rows: Vec<(&str, PathItemKind)> = items.iter().map(|i| (i.name.as_str(), i.kind)).collect();
    assert_eq!(
        rows,
        [
            ("a folder", PathItemKind::Folder),
            ("$HOME.txt", PathItemKind::File),
            ("ctrl\x01.txt", PathItemKind::File),
            ("it's.txt", PathItemKind::File),
            ("with space.txt", PathItemKind::File),
        ]
    );
    let PathList::Ready(hidden) = h.ws.insert_path_items(pane, &dir, ".hid") else {
        panic!("no items");
    };
    assert_eq!(hidden[0].name, ".hidden");
    assert_eq!(
        h.ws.insert_path_complete(&dir, "with", 0),
        pytty_core::PathCompletion::Query("with space.txt".into())
    );
    assert_eq!(
        h.ws.insert_path_complete(&dir, "with space.txt", 0),
        pytty_core::PathCompletion::None
    );
    assert_eq!(
        h.ws.insert_path_complete(&dir, "a", 0),
        pytty_core::PathCompletion::Folder(dir.join("a folder"))
    );
    assert_eq!(
        h.ws.insert_path_complete(&dir, "", 3),
        pytty_core::PathCompletion::Query("it's.txt".into())
    );
    // The list closed: the next list reads the folder again.
    h.ws.insert_path_end(pane);
    assert_eq!(
        h.ws.insert_path_complete(&dir, "with", 0),
        pytty_core::PathCompletion::None
    );
    assert_eq!(h.ws.insert_path_items(pane, &dir, ""), PathList::Loading);
    assert!(matches!(list(&mut h, pane, &dir, ""), PathList::Ready(items) if items.len() == 5));

    for (name, typed) in [
        ("with space.txt", "with space.txt"),
        ("it's.txt", "it's.txt"),
        ("$HOME.txt", "$HOME.txt"),
        ("a folder", "a folder"),
        ("", "."),
        ("-n", "./-n"),
    ] {
        let path = dir.join(name);
        assert_eq!(
            h.ws.insert_path_commit(pane, &path).unwrap(),
            QuotedPaste::Pasted,
            "{name}"
        );
        h.ws.session(pane).unwrap().write(b"\n");
        h.wait_for_text(pane, &format!("[{typed}] 1 args"));
    }
    // Outside the folder of the shell: the whole path.
    let parent = dir.parent().unwrap();
    h.ws.insert_path_commit(pane, parent).unwrap();
    h.ws.session(pane).unwrap().write(b"\n");
    h.wait_for_text(pane, &format!("[{}] 1 args", parent.display()));

    assert_eq!(
        h.ws.insert_path_commit(pane, &dir.join("ctrl\x01.txt"))
            .unwrap(),
        QuotedPaste::NeedsConfirmation("'ctrl\x01.txt'".into())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_that_cannot_be_read_says_why() {
    let dir = temp_dir("missing");
    let mut h = Harness::new(&read_args_in("", &dir));
    let pane = h.open();
    h.wait_for_text(pane, "ready");
    h.ws.insert_path_start(pane).unwrap();
    let PathList::Failed(reason) = list(&mut h, pane, &dir.join("gone"), "") else {
        panic!("a list of a missing folder");
    };
    assert!(
        reason.starts_with("The list is not available: "),
        "{reason}"
    );
    // The folder of the shell is still there.
    assert_eq!(list(&mut h, pane, &dir, ""), PathList::Ready(Vec::new()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A shell on another machine: by its folder report, or by `ssh` in front of a shell that
/// reported a folder here. The action says why, and the frontend can too.
#[test]
fn insert_path_is_not_for_a_shell_on_another_machine() {
    let dir = temp_dir("remote");
    let mut h = Harness::new(&read_args_in("elsewhere.example", Path::new("/srv")));
    let pane = h.open();
    h.wait_for_text(pane, "ready");
    let info = h.ws.action_info(Action::InsertPath, pane);
    assert_eq!(info.unavailable, Some(Unavailable::RemoteFolder));
    assert_eq!(
        Unavailable::RemoteFolder.to_string(),
        "Needs a shell on this machine"
    );
    assert_eq!(h.ws.insert_path_start(pane), Err(Unavailable::RemoteFolder));
    // The frontend asks for the list, and shows the reason at the cursor.
    assert!(h.ws.perform(Action::InsertPath, pane).unwrap());

    // macOS names a process after the file at the end of its links, and kills a copy of a
    // system program: only Linux runs a program named `ssh` here.
    #[cfg(target_os = "linux")]
    {
        let ssh = dir.join("ssh");
        std::os::unix::fs::symlink("/bin/sleep", &ssh).unwrap();
        let script = format!(
            "printf '\\033]7;file://localhost{}\\007ready'; exec '{}' 30",
            dir.display(),
            ssh.display()
        );
        let mut h = Harness::new(&script);
        let pane = h.open();
        h.wait_for_text(pane, "ready");
        h.wait_until("ssh in front", |h| {
            let session = h.ws.session(pane).unwrap();
            session
                .foreground_process()
                .is_some_and(|p| p.name == "ssh")
        });
        assert_eq!(h.ws.insert_path_start(pane), Err(Unavailable::RemoteFolder));
        // The action state uses only what the terminal reported: the list tells why.
        assert!(h.ws.action_info(Action::InsertPath, pane).enabled);
        h.ws.session(pane).unwrap().hangup();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
