//! Opening a link (Ctrl-click): the workspace asks the rules of `[[links.open]]` and
//! `links.editor` and starts the program itself. A frontend gets an event only for what needs
//! the platform.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pytty_core::{
    Action, Axis, CellPoint, ClipboardTarget, Config, Event, GridSize, KeyCode, KeyEvent,
    LayoutNodeKind, Mods, Notify, PaneId, SpawnOptions, WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// A folder with a Markdown file, a source file, an image and the program `record`, removed
/// at the end of the test.
struct Files {
    dir: PathBuf,
}

impl Files {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pytty-open-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The directory as a program sees it (macOS: /var is a link).
        let dir = dir.canonicalize().unwrap();
        for file in ["note.md", "main.rs", "photo.png"] {
            std::fs::write(dir.join(file), "x\n").unwrap();
        }
        std::fs::write(
            dir.join("record"),
            "out=$1; shift; printf '%s\\n' \"$@\" > \"$out.new\" && mv \"$out.new\" \"$out\"\n",
        )
        .unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// A command that writes its arguments, one on each line, to the file `out`.
    fn record(&self, out: &str, args: &str) -> String {
        format!(
            "/bin/sh {} {} {args}",
            self.path("record").display(),
            self.path(out).display()
        )
    }

    /// The arguments that `record` wrote to `out`.
    fn recorded(&self, out: &str) -> Vec<String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(text) = std::fs::read_to_string(self.path(out)) {
                return text.lines().map(str::to_owned).collect();
            }
            assert!(Instant::now() < deadline, "no program wrote {out}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A rule with a program: `kind`, `pattern`, `open` and `program` of `[[links.open]]`.
fn rule(kind: &str, pattern: &str, open: &str, program: &str) -> String {
    format!(
        "[[links.open]]\nkind = \"{kind}\"\npattern = '{pattern}'\nopen = \"{open}\"\n\
         program = '''{program}'''\n"
    )
}

/// A workspace whose panes print a list of links, one on each row.
struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
    events: Vec<WorkspaceEvent>,
    links: Vec<String>,
}

impl Harness {
    fn new(config: &str, links: &[&str]) -> Self {
        let mut config = Config::from_toml(config).unwrap();
        // No link reaches the end of its row.
        config.window.columns = 200;
        config.terminal.command = ["/bin/sh", "-c", "printf '%s\\n' \"$@\"; read x", "sh"]
            .iter()
            .chain(links)
            .map(|word| (*word).to_owned())
            .collect();
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        Self {
            ws,
            woken,
            events: Vec::new(),
            links: links.iter().map(|link| (*link).to_owned()).collect(),
        }
    }

    /// A window with the links; its pane.
    fn window(config: &str, links: &[&str]) -> (Self, PaneId) {
        let mut h = Self::new(config, links);
        let window = h.ws.open_window(None).unwrap();
        let pane = h.ws.focused_pane(window).unwrap();
        h.wait_until("the links", |h| h.shows_links(pane));
        (h, pane)
    }

    /// A window whose pane starts in `directory`.
    fn window_in(&mut self, directory: &Path) -> WindowId {
        let spawn = SpawnOptions {
            cwd: Some(directory.to_owned()),
            ..SpawnOptions::default()
        };
        self.ws.open_window_with(None, &spawn).unwrap()
    }

    fn shows_links(&self, pane: PaneId) -> bool {
        self.links
            .iter()
            .all(|link| self.screen(pane).contains(link.as_str()))
    }

    fn screen(&self, pane: PaneId) -> String {
        self.ws
            .session(pane)
            .map(|s| s.text(true).unwrap())
            .unwrap_or_default()
    }

    /// Take events, as a frontend does, until `done` is true.
    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.poll();
            if done(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: not within {TIMEOUT:?}; events {:#?}",
                self.events
            );
            let _ = self.woken.recv_timeout(Duration::from_millis(50));
        }
    }

    fn poll(&mut self) {
        self.events.extend(self.ws.poll_events());
        for window in self.ws.windows() {
            if let Some(pane) = self.ws.focused_pane(window)
                && let Some(session) = self.ws.session(pane)
            {
                let _ = session.fill_frame(&mut Default::default());
            }
        }
    }

    /// Ctrl-click on the link `index` in `pane`; what the frontend must do for it comes with
    /// the next events.
    fn click(&mut self, pane: PaneId, index: u16) {
        self.poll();
        self.events.clear();
        let at = CellPoint { col: 1, row: index };
        assert!(self.ws.open_link(pane, Some(at)), "a link on row {index}");
        self.poll();
    }

    /// The events about links that the frontend got for `pane` since the click.
    fn asked(&self, pane: PaneId) -> Vec<Event> {
        self.events
            .iter()
            .filter_map(|event| match event {
                WorkspaceEvent::Pane { pane: p, event } if *p == pane => Some(event),
                _ => None,
            })
            .filter(|event| {
                matches!(
                    event,
                    Event::OpenUrl(_)
                        | Event::OpenFile { .. }
                        | Event::ShowInFileManager { .. }
                        | Event::ProgramFailed { .. }
                )
            })
            .cloned()
            .collect()
    }

    /// Wait for a program that could not start; its name and the reason.
    fn failed(&mut self, pane: PaneId) -> (String, String) {
        self.wait_until("the failure", |h| !h.asked(pane).is_empty());
        match self.asked(pane).as_slice() {
            [Event::ProgramFailed { program, error }] => (program.clone(), error.clone()),
            other => panic!("{other:?}"),
        }
    }

    /// The window that opened beside `first`, with its pane.
    fn other_window(&self, first: WindowId) -> Option<(WindowId, PaneId)> {
        let window = self.ws.windows().into_iter().find(|&w| w != first)?;
        Some((window, self.ws.focused_pane(window)?))
    }

    fn tabs(&self, window: WindowId) -> usize {
        self.ws.snapshot(window).map_or(0, |s| s.tabs.len())
    }
}

fn open_file(path: PathBuf, line: Option<u32>, column: Option<u32>) -> Event {
    Event::OpenFile {
        path,
        line,
        column,
        directory: false,
    }
}

/// Prints its argument and its directory, then waits.
const VIEWER: &str = r#"/bin/sh -c "echo viewer:$1; echo in:$(pwd -P); read x" sh"#;

const ADDRESS: &str = "https://example.com/acme/x";

#[test]
fn a_rule_for_a_web_address_starts_its_program() {
    let files = Files::new("web");
    let config = rule(
        "web",
        "https://example.com/acme/*",
        "program",
        &files.record("browser", "--new-window {url}"),
    );
    let (mut h, pane) = Harness::window(&config, &[ADDRESS, "https://example.com/other"]);

    h.click(pane, 0);
    assert_eq!(files.recorded("browser"), ["--new-window", ADDRESS]);
    assert_eq!(h.asked(pane), [], "the frontend opens nothing");
    assert_eq!(h.ws.windows().len(), 1);

    h.click(pane, 1);
    assert_eq!(
        h.asked(pane),
        [Event::OpenUrl("https://example.com/other".into())],
        "no rule: the browser of the system"
    );
}

#[test]
fn a_window_of_a_rule_starts_in_the_folder_of_the_file() {
    let files = Files::new("window");
    let note = files.path("note.md");
    let config = rule("file", "*.md", "window", VIEWER);
    let (mut h, pane) = Harness::window(&config, &[note.to_str().unwrap()]);
    let first = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    let (window, opened) = h.other_window(first).expect("a second window");
    assert!(h.events.contains(&WorkspaceEvent::WindowOpened(window)));
    h.wait_until("the viewer", |h| h.screen(opened).contains("in:"));
    let text = h.screen(opened);
    assert!(
        text.contains(&format!("viewer:{}", note.display())),
        "{text}"
    );
    assert!(
        text.contains(&format!("in:{}", files.dir.display())),
        "{text}"
    );
    assert_eq!(h.asked(pane), []);
    assert_eq!(h.tabs(first), 1);

    // The end of the program closes the window, as `q` in a pager does.
    h.ws.session(opened).unwrap().write(b"\n");
    h.wait_until("the window closes", |h| h.ws.windows() == [first]);
}

#[test]
fn a_tab_of_a_rule_opens_in_the_window_of_the_pane() {
    let files = Files::new("tab");
    let folder = files.dir.clone();
    let config = rule("folder", "", "tab", VIEWER);
    let (mut h, pane) = Harness::window(&config, &[folder.to_str().unwrap()]);
    let window = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    assert_eq!(h.ws.windows(), [window]);
    assert_eq!(h.tabs(window), 2);
    let tab = h.ws.focused_pane(window).unwrap();
    assert_ne!(tab, pane, "the new tab is selected");
    h.wait_until("the viewer", |h| h.screen(tab).contains("in:"));
    let text = h.screen(tab);
    assert!(
        text.contains(&format!("viewer:{}", folder.display()))
            && text.contains(&format!("in:{}", folder.display())),
        "a folder is the directory itself: {text}"
    );

    h.ws.session(tab).unwrap().write(b"\n");
    h.wait_until("the tab closes", |h| h.tabs(window) == 1);
    assert_eq!(h.ws.focused_pane(window), Some(pane));
}

#[test]
fn a_tab_for_a_web_address_starts_in_the_directory_of_the_pane() {
    let files = Files::new("web-tab");
    let config = rule("web", "", "tab", VIEWER);
    let mut h = Harness::new(&config, &[ADDRESS]);
    let window = h.window_in(&files.dir);
    let pane = h.ws.focused_pane(window).unwrap();
    h.wait_until("the link", |h| h.shows_links(pane));

    h.click(pane, 0);
    let tab = h.ws.focused_pane(window).unwrap();
    h.wait_until("the viewer", |h| h.screen(tab).contains("in:"));
    let text = h.screen(tab);
    assert!(text.contains(&format!("viewer:{ADDRESS}")), "{text}");
    assert!(
        text.contains(&format!("in:{}", files.dir.display())),
        "{text}"
    );
}

#[test]
fn without_a_rule_each_kind_has_its_default() {
    let files = Files::new("defaults");
    let names = ["photo.png", "main.rs"].map(|name| files.path(name));
    let links = [
        files.dir.to_str().unwrap(),
        names[0].to_str().unwrap(),
        names[1].to_str().unwrap(),
    ];
    let at = format!("{}:12:5", names[1].display());
    let links = [links[0], links[1], links[2], at.as_str(), ADDRESS];
    let editor = files.record("editor", "{path} {line} {column}");
    let config = format!("[links]\neditor = '''{editor}'''\n");
    let (mut h, pane) = Harness::window(&config, &links);

    h.click(pane, 0);
    assert_eq!(
        h.asked(pane),
        [Event::ShowInFileManager {
            path: files.dir.clone(),
            directory: true,
        }]
    );
    h.click(pane, 1);
    assert_eq!(
        h.asked(pane),
        [open_file(names[0].clone(), None, None)],
        "an image is not for the editor"
    );
    h.click(pane, 3);
    let main = names[1].to_str().unwrap();
    assert_eq!(files.recorded("editor"), [main, "12", "5"]);
    assert_eq!(h.asked(pane), []);
    std::fs::remove_file(files.path("editor")).unwrap();
    h.click(pane, 2);
    assert_eq!(files.recorded("editor"), [main, "1", "1"]);
    assert_eq!(h.asked(pane), []);
    h.click(pane, 4);
    assert_eq!(h.asked(pane), [Event::OpenUrl(ADDRESS.into())]);
    assert_eq!(h.ws.windows().len(), 1);
}

#[test]
fn without_an_editor_files_open_with_the_system() {
    let files = Files::new("system");
    let main = files.path("main.rs");
    let at = format!("{}:12:5", main.display());
    let (mut h, pane) = Harness::window("", &[main.to_str().unwrap(), &at]);

    h.click(pane, 0);
    assert_eq!(h.asked(pane), [open_file(main.clone(), None, None)]);
    h.click(pane, 1);
    assert_eq!(h.asked(pane), [open_file(main, Some(12), Some(5))]);
}

/// A rule can select the file manager for a file, and the system for a folder.
#[test]
fn rules_select_the_file_manager_and_the_system() {
    let files = Files::new("openers");
    let main = files.path("main.rs");
    let config = "[[links.open]]\nkind = \"file\"\nopen = \"file_manager\"\n\
                  [[links.open]]\nkind = \"folder\"\nopen = \"system\"\n";
    let (mut h, pane) = Harness::window(
        config,
        &[main.to_str().unwrap(), files.dir.to_str().unwrap()],
    );

    h.click(pane, 0);
    assert_eq!(
        h.asked(pane),
        [Event::ShowInFileManager {
            path: main,
            directory: false,
        }]
    );
    h.click(pane, 1);
    assert_eq!(
        h.asked(pane),
        [Event::OpenFile {
            path: files.dir.clone(),
            line: None,
            column: None,
            directory: true,
        }]
    );
}

#[test]
fn an_editor_in_the_terminal_gets_a_tab() {
    let files = Files::new("terminal-editor");
    let at = format!("{}:7", files.path("main.rs").display());
    let config = "[links]\neditor = '''/bin/sh -c \"echo $1 at $2; read x\" sh {path} {line}'''\n\
                  editor_in_terminal = true\n";
    let (mut h, pane) = Harness::window(config, &[&at]);
    let window = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    assert_eq!(h.tabs(window), 2);
    let tab = h.ws.focused_pane(window).unwrap();
    let expected = format!("{} at 7", files.path("main.rs").display());
    h.wait_until("the editor", |h| h.screen(tab).contains(&expected));
    assert_eq!(h.asked(pane), []);
}

/// An editor needs the root of the project, which the pane is in: not the folder of the file.
#[test]
fn an_editor_in_a_tab_starts_in_the_directory_of_the_pane() {
    let files = Files::new("editor-directory");
    let project = files.path("project");
    std::fs::create_dir(&project).unwrap();
    let at = format!("{}:7", files.path("main.rs").display());
    let note = files.path("note.md");
    let config = format!(
        "[links]\neditor = '''{VIEWER}'''\neditor_in_terminal = true\n\
         [[links.open]]\nkind = \"file\"\nopen = \"editor\"\n"
    );
    let mut h = Harness::new(&config, &[&at, note.to_str().unwrap()]);
    let window = h.window_in(&project);
    let pane = h.ws.focused_pane(window).unwrap();
    h.wait_until("the links", |h| h.shows_links(pane));
    let expected = format!("in:{}", project.display());

    for (index, what) in ["no rule", "a rule with the editor"]
        .into_iter()
        .enumerate()
    {
        h.click(pane, index as u16);
        let tab = h.ws.focused_pane(window).unwrap();
        assert_ne!(tab, pane, "{what}");
        h.wait_until("the editor", |h| h.screen(tab).contains("in:"));
        let text = h.screen(tab);
        assert!(text.contains(&expected), "{what}: {text}");
    }
}

#[test]
fn a_window_from_the_hotkey_window_is_a_normal_window() {
    let files = Files::new("hotkey");
    let note = files.path("note.md");
    let config = format!(
        "[hotkey]\nprofile = \"drop\"\n[profiles.drop]\nbadge = \"DROP\"\n{}",
        rule("file", "*.md", "window", VIEWER)
    );
    let mut h = Harness::new(&config, &[note.to_str().unwrap()]);
    let hotkey = h.ws.open_hotkey_window().unwrap();
    let pane = h.ws.focused_pane(hotkey).unwrap();
    h.wait_until("the link", |h| h.shows_links(pane));
    let columns = h.ws.config().window.columns;
    let rows = h.ws.config().window.rows;
    let wide = GridSize::new(columns + 40, 8);
    h.ws.session(pane).unwrap().resize(wide).unwrap();

    h.click(pane, 0);
    let (_, opened) = h.other_window(hotkey).expect("a window of its own");
    let size = h.ws.session(opened).unwrap().pane_size();
    assert_eq!(
        (size.cols, size.rows),
        (columns, rows),
        "not the hotkey's size"
    );
    assert_eq!(h.ws.pane_profile(opened), None, "not the hotkey's profile");
    assert_eq!(h.tabs(hotkey), 1);
}

#[test]
fn a_tab_from_the_hotkey_window_is_a_tab_of_it() {
    let files = Files::new("hotkey-tab");
    let note = files.path("note.md");
    let config = rule("file", "*.md", "tab", VIEWER);
    let mut h = Harness::new(&config, &[note.to_str().unwrap()]);
    let hotkey = h.ws.open_hotkey_window().unwrap();
    let pane = h.ws.focused_pane(hotkey).unwrap();
    h.wait_until("the link", |h| h.shows_links(pane));

    h.click(pane, 0);
    assert_eq!(h.ws.windows(), [hotkey]);
    assert_eq!(h.tabs(hotkey), 2);
}

#[test]
fn a_program_that_is_missing_is_reported() {
    let files = Files::new("missing");
    let [note, main, photo] = ["note.md", "main.rs", "photo.png"].map(|name| files.path(name));
    let config = [
        rule("file", "*.md", "window", "/no/such/viewer {path}"),
        rule("file", "*.rs", "tab", "no-such-viewer-in-path"),
        rule("image", "", "program", "/no/such/viewer {path}"),
    ]
    .concat();
    let (mut h, pane) = Harness::window(
        &config,
        &[
            note.to_str().unwrap(),
            main.to_str().unwrap(),
            photo.to_str().unwrap(),
        ],
    );
    let window = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    assert_eq!(
        h.failed(pane),
        (
            "/no/such/viewer".to_owned(),
            "the program does not exist".to_owned()
        )
    );
    h.click(pane, 1);
    assert_eq!(
        h.failed(pane),
        (
            "no-such-viewer-in-path".to_owned(),
            // Without the value of PATH, which can be too long for a message.
            "the program is not in PATH".to_owned()
        )
    );
    h.click(pane, 2);
    assert_eq!(h.failed(pane).0, "/no/such/viewer");
    assert_eq!(h.ws.windows(), [window]);
    assert_eq!(h.tabs(window), 1);
}

#[test]
fn a_program_that_ends_at_once_with_an_error_leaves_its_window_open() {
    let files = Files::new("error");
    let note = files.path("note.md");
    let script = "echo no such theme; exit 3";
    let config = rule(
        "file",
        "*.md",
        "window",
        &format!(r#"/bin/sh -c "{script}" viewer"#),
    );
    let (mut h, pane) = Harness::window(&config, &[note.to_str().unwrap()]);
    let first = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    let (window, opened) = h.other_window(first).unwrap();
    let notice = "ended right after it started (exit status 3).";
    h.wait_until("the notice", |h| {
        h.screen(opened)
            .contains("Press Enter to start it again, or Ctrl+D to close this pane.")
    });
    let text = h.screen(opened);
    assert!(text.contains("no such theme"), "the output stays: {text}");
    // The command in the notice can wrap: the whole text on one line.
    let line = text.replace('\n', "");
    assert!(line.contains("[pytty] /bin/sh -c"), "{text}");
    assert!(line.contains(notice), "{text}");

    // Enter starts it again: it fails again and the window stays again.
    let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
    assert!(h.ws.key(opened, &enter).unwrap());
    h.wait_until("the second notice", |h| {
        let pane = h.ws.focused_pane(window);
        pane.is_some_and(|pane| h.screen(pane).matches("Press Enter").count() == 2)
    });
    let again = h.ws.focused_pane(window).unwrap();
    let ctrl_d = KeyEvent::text(KeyCode::KeyD, Mods::CTRL, "d");
    assert!(h.ws.key(again, &ctrl_d).unwrap());
    h.wait_until("the window closes", |h| h.ws.windows() == [first]);
}

#[test]
fn a_tab_that_ends_at_once_with_an_error_stays_open() {
    let files = Files::new("tab-error");
    let note = files.path("note.md");
    let config = rule("file", "*.md", "tab", r#"/bin/sh -c "exit 3""#);
    let (mut h, pane) = Harness::window(&config, &[note.to_str().unwrap()]);
    let window = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    let tab = h.ws.focused_pane(window).unwrap();
    h.wait_until("the notice", |h| {
        h.screen(tab).contains("exit status 3") && h.screen(tab).contains("Press Enter")
    });
    assert_eq!(h.tabs(window), 2);
}

#[test]
fn a_program_that_ends_at_once_without_an_error_closes_its_window() {
    let files = Files::new("early-exit");
    let note = files.path("note.md");
    let config = rule("file", "*.md", "window", r#"/bin/sh -c "exit 0""#);
    let (mut h, pane) = Harness::window(&config, &[note.to_str().unwrap()]);
    let first = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    let (window, _) = h.other_window(first).unwrap();
    h.wait_until("the window closes", |h| {
        h.events.contains(&WorkspaceEvent::WindowClosed(window))
    });
    assert_eq!(h.ws.windows(), [first]);
}

/// Scripting (`pytty new-window -- command`) is as before: the caller asked for the command.
#[test]
fn a_window_of_scripting_that_ends_at_once_with_an_error_closes() {
    let mut h = Harness::new("", &[]);
    let spawn = SpawnOptions {
        command: Some(["/bin/sh", "-c", "exit 3"].map(str::to_owned).into()),
        ..SpawnOptions::default()
    };
    let window = h.ws.open_window_with(None, &spawn).unwrap();
    h.wait_until("the window closes", |h| {
        h.events.contains(&WorkspaceEvent::WindowClosed(window))
    });
}

fn config_file(files: &Files, links: &str) -> PathBuf {
    let path = files.path("config.toml");
    std::fs::write(
        &path,
        format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n{links}"),
    )
    .unwrap();
    path
}

fn load(path: &Path) -> (Harness, PaneId) {
    let (wake, woken) = mpsc::channel();
    let (ws, problems) = Workspace::load(
        Some(path.to_owned()),
        Arc::new(move |_: Notify| {
            let _ = wake.send(());
        }),
    );
    assert!(problems.is_empty(), "{problems:?}");
    let mut h = Harness {
        ws,
        woken,
        events: Vec::new(),
        links: Vec::new(),
    };
    let window = h.ws.open_window(None).unwrap();
    let pane = h.ws.focused_pane(window).unwrap();
    h.poll();
    h.events.clear();
    (h, pane)
}

/// The rules are for links: Open Configuration always uses the editor.
#[test]
fn open_configuration_uses_the_editor_and_no_rule() {
    let files = Files::new("config");
    let editor = files.record("editor", "{path}");
    let path = config_file(
        &files,
        &format!(
            "[links]\neditor = '''{editor}'''\n\
             [[links.open]]\nkind = \"file\"\nopen = \"system\"\n"
        ),
    );
    let (mut h, pane) = load(&path);

    assert!(h.ws.perform(Action::OpenConfig, pane).unwrap());
    h.poll();
    assert_eq!(files.recorded("editor"), [path.to_str().unwrap()]);
    assert_eq!(h.asked(pane), []);
    let frontend_opens = |event: &WorkspaceEvent| matches!(event, WorkspaceEvent::OpenConfig(_));
    assert!(!h.events.iter().any(frontend_opens), "{:?}", h.events);
}

#[test]
fn open_configuration_runs_a_terminal_editor_in_a_tab() {
    let files = Files::new("config-tab");
    let path = config_file(
        &files,
        &format!("[links]\neditor = '''{VIEWER}'''\neditor_in_terminal = true\n"),
    );
    let (mut h, _) = load(&path);
    let project = files.path("project");
    std::fs::create_dir(&project).unwrap();
    let window = h.window_in(&project);
    let pane = h.ws.focused_pane(window).unwrap();

    assert!(h.ws.perform(Action::OpenConfig, pane).unwrap());
    assert_eq!(h.tabs(window), 2);
    let tab = h.ws.focused_pane(window).unwrap();
    h.wait_until("the editor", |h| h.screen(tab).contains("in:"));
    let text = h.screen(tab);
    assert!(
        text.contains(&format!("viewer:{}", path.display()))
            && text.contains(&format!("in:{}", project.display())),
        "{text}"
    );
}

#[test]
fn open_configuration_without_an_editor_is_for_the_frontend() {
    let files = Files::new("config-system");
    let path = config_file(
        &files,
        &rule("file", "", "program", &files.record("viewer", "{path}")),
    );
    let (mut h, pane) = load(&path);

    assert!(h.ws.perform(Action::OpenConfig, pane).unwrap());
    h.poll();
    assert!(h.events.contains(&WorkspaceEvent::OpenConfig(path)));
    assert_eq!(h.asked(pane), []);
}

fn tab_panes(ws: &Workspace, window: WindowId) -> Vec<PaneId> {
    let snap = ws.snapshot(window).unwrap();
    snap.tabs[snap.active_tab]
        .nodes
        .iter()
        .filter_map(|node| match node.kind {
            LayoutNodeKind::Pane(id) => Some(id),
            LayoutNodeKind::Split { .. } => None,
        })
        .collect()
}

#[test]
fn a_split_pane_of_a_rule_splits_the_pane_in_its_direction() {
    let files = Files::new("split");
    let note = files.path("note.md");
    let main = files.path("main.rs");
    let config = [
        rule("file", "*.md", "split_right", VIEWER),
        rule("file", "*.rs", "split_down", VIEWER),
    ]
    .concat();
    let (mut h, pane) = Harness::window(&config, &[note.to_str().unwrap(), main.to_str().unwrap()]);
    let window = h.ws.window_of(pane).unwrap();

    for (index, file, expected_axis) in [(0, &note, Axis::Horizontal), (1, &main, Axis::Vertical)] {
        h.click(pane, index);
        assert_eq!(h.ws.windows(), [window]);
        assert_eq!(h.tabs(window), 1);
        let panes = tab_panes(&h.ws, window);
        assert_eq!(panes.len(), 2);
        let snap = h.ws.snapshot(window).unwrap();
        assert!(matches!(
            snap.tabs[snap.active_tab].nodes[0].kind,
            LayoutNodeKind::Split { axis, .. } if axis == expected_axis
        ));
        let opened = h.ws.focused_pane(window).unwrap();
        assert_ne!(opened, pane);
        h.wait_until("the viewer", |h| h.screen(opened).contains("in:"));
        let text = h.screen(opened);
        assert!(
            text.contains(&format!("viewer:{}", file.display()))
                && text.contains(&format!("in:{}", files.dir.display())),
            "{text}"
        );

        h.ws.session(opened).unwrap().write(b"\n");
        h.wait_until("the split pane closes", |h| {
            tab_panes(&h.ws, window) == [pane]
        });
        assert_eq!(h.ws.focused_pane(window), Some(pane));
    }
}

#[test]
fn a_rule_with_on_exit_stay_keeps_the_pane_after_a_clean_exit() {
    let files = Files::new("on-exit-stay");
    let note = files.path("note.md");
    let config = format!(
        "{}on_exit = \"stay\"\n",
        rule(
            "file",
            "*.md",
            "split_down",
            r#"/bin/sh -c "echo done; exit 0""#
        )
    );
    let (mut h, pane) = Harness::window(&config, &[note.to_str().unwrap()]);
    let window = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    let opened = h.ws.focused_pane(window).unwrap();
    assert_ne!(opened, pane);
    h.wait_until("the stay notice", |h| {
        h.screen(opened).contains("exit status 0")
            && h.screen(opened)
                .contains("Press Enter to start it again, or Ctrl+D to close this pane.")
    });
    assert!(h.screen(opened).contains("done"));

    assert!(h.ws.action_info(Action::CopyLastCommand, opened).enabled);
    h.events.clear();
    assert!(h.ws.perform(Action::CopyLastCommand, opened).unwrap());
    h.poll();
    let copied = h.events.iter().find_map(|event| match event {
        WorkspaceEvent::CopyToClipboard {
            text,
            target: ClipboardTarget::Standard,
        } => Some(text.clone()),
        _ => None,
    });
    let copied = copied.expect("CopyLastCommand should copy to clipboard");
    assert!(copied.contains("/bin/sh -c"), "{copied:?}");
    assert!(copied.ends_with("\ndone"), "{copied:?}");
    assert!(!copied.contains("[pytty]"), "{copied:?}");
    assert!(!copied.contains("Press Enter"), "{copied:?}");

    assert!(h.ws.perform(Action::SelectLastOutput, opened).unwrap());
    assert_eq!(
        h.ws.session(opened).unwrap().selected_text().as_deref(),
        Some("done")
    );

    let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
    assert!(h.ws.key(opened, &enter).unwrap());
    h.wait_until("the second notice", |h| {
        let current = h.ws.focused_pane(window);
        current.is_some_and(|p| h.screen(p).matches("Press Enter").count() == 2)
    });
    let again = h.ws.focused_pane(window).unwrap();
    h.events.clear();
    assert!(h.ws.perform(Action::CopyLastCommand, again).unwrap());
    h.poll();
    let copied_again = h.events.iter().find_map(|event| match event {
        WorkspaceEvent::CopyToClipboard {
            text,
            target: ClipboardTarget::Standard,
        } => Some(text.clone()),
        _ => None,
    });
    let copied_again = copied_again.expect("CopyLastCommand after re-run");
    assert!(copied_again.ends_with("\ndone"), "{copied_again:?}");
    assert!(!copied_again.contains("[pytty]"), "{copied_again:?}");
    assert!(!copied_again.contains("Press Enter"), "{copied_again:?}");

    let ctrl_d = KeyEvent::text(KeyCode::KeyD, Mods::CTRL, "d");
    assert!(h.ws.key(again, &ctrl_d).unwrap());
    h.wait_until("the pane closes", |h| tab_panes(&h.ws, window) == [pane]);
}

#[test]
fn a_rule_with_on_exit_shell_starts_a_login_shell_below_the_output() {
    let files = Files::new("on-exit-shell");
    let note = files.path("note.md");
    let config = format!(
        "{}on_exit = \"shell\"\n",
        rule(
            "file",
            "*.md",
            "split_down",
            r#"/bin/sh -c "echo script-out; exit 0""#,
        )
    );
    let (mut h, pane) = Harness::window(&config, &[note.to_str().unwrap()]);
    let window = h.ws.window_of(pane).unwrap();

    h.click(pane, 0);
    let opened = h.ws.focused_pane(window).unwrap();
    assert_ne!(opened, pane);
    h.wait_until("the shell notice", |h| {
        h.ws.focused_pane(window).is_some_and(|current| {
            current != pane
                && current != opened
                && h.screen(current).contains("script-out")
                && h.screen(current).contains("ended (exit status 0).")
        })
    });

    // The replacement shell pane carries the finished link script's command and output.
    let current = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.action_info(Action::CopyLastCommand, current).enabled);
    h.events.clear();
    assert!(h.ws.perform(Action::CopyLastCommand, current).unwrap());
    h.poll();
    let copied = h.events.iter().find_map(|event| match event {
        WorkspaceEvent::CopyToClipboard {
            text,
            target: ClipboardTarget::Standard,
        } => Some(text.clone()),
        _ => None,
    });
    let copied = copied.expect("CopyLastCommand in replacement shell");
    assert!(copied.contains("/bin/sh -c"), "{copied:?}");
    assert!(copied.ends_with("\nscript-out"), "{copied:?}");
    assert!(!copied.contains("[pytty]"), "{copied:?}");

    // The pane now runs a login shell: a command runs in it and `exit` closes it.
    h.ws.session(current)
        .unwrap()
        .write(b"echo shell-alive-marker; exit\n");
    h.wait_until("the shell runs and exits", |h| {
        tab_panes(&h.ws, window) == [pane]
    });
}
