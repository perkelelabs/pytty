//! End to end: a real workspace with `/bin/sh` sessions, served over a socket, driven by
//! the client from another thread while this thread plays the UI loop.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pytty_core::{Notify, Workspace};
use pytty_ipc::protocol::{
    ActivityInfo, Command, ReportKind, ReportState, Spawn, SplitDirection, WindowInfo,
};
use pytty_ipc::{AppRequest, Client, ClientError, Server};
use serde_json::{Value, json};

fn temp_dir(name: &str) -> PathBuf {
    // Short: Unix socket paths are limited to about 100 bytes.
    let dir = PathBuf::from("/tmp").join(format!("pytty-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `script` against a served workspace; returns what the app was asked to do.
fn with_server(name: &str, script: impl FnOnce(PathBuf) + Send + 'static) -> Vec<AppRequest> {
    let open = |ws: &mut Workspace, _: &std::path::Path| {
        ws.open_window(None).unwrap();
    };
    serve(name, open, script)
}

/// See [`with_server`]; `open` opens the windows, and gets the folder of the test.
fn serve(
    name: &str,
    open: impl FnOnce(&mut Workspace, &std::path::Path),
    script: impl FnOnce(PathBuf) + Send + 'static,
) -> Vec<AppRequest> {
    let dir = temp_dir(name);
    let config = dir.join("config.toml");
    std::fs::write(&config, "[terminal]\ncommand = [\"/bin/sh\"]\n").unwrap();
    let (wake, woken) = mpsc::channel();
    let notifier = Arc::new(move |_: Notify| {
        let _ = wake.send(());
    });
    let (mut ws, problems) = Workspace::load(Some(config), notifier);
    assert!(problems.is_empty(), "{problems:?}");
    let socket = dir.join("s");
    let ipc = Server::start_at(socket.clone(), &mut ws).unwrap();
    assert!(
        Server::start_at(socket.clone(), &mut ws).is_err(),
        "a second server does not displace a live one"
    );
    open(&mut ws, &dir);

    let client = std::thread::spawn(move || script(socket));
    let mut app = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !client.is_finished() {
        assert!(Instant::now() < deadline, "timed out");
        let _ = woken.recv_timeout(Duration::from_millis(20));
        app.extend(ipc.process(&mut ws));
        ws.poll_events();
    }
    client.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    app
}

#[test]
fn drives_the_workspace() {
    let app = with_server("drive", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let hello = c.call(Command::Hello).unwrap();
        assert_eq!(hello["protocol"], json!(1));
        assert_eq!(hello["version"], json!(pytty_version::VERSION));

        let list = |c: &mut Client| -> Vec<WindowInfo> {
            serde_json::from_value(c.call(Command::List).unwrap()).unwrap()
        };
        let windows = list(&mut c);
        assert_eq!(windows.len(), 1);
        let first = windows[0].tabs[0].panes[0].id;

        let split = c
            .call(Command::Split {
                pane: Some(first),
                direction: SplitDirection::Down,
                spawn: Spawn {
                    cwd: Some("/".into()),
                    ..Spawn::default()
                },
            })
            .unwrap();
        let second = split["pane"].as_u64().unwrap();
        assert_ne!(second, first);
        c.call(Command::SetBadge {
            pane: Some(second),
            badge: Some("PROD".into()),
        })
        .unwrap();
        c.call(Command::SetRestoreCommand {
            pane: Some(second),
            command: Some(vec!["nvim".into(), "-S".into(), "session.vim".into()]),
            pid: Some(4242),
        })
        .unwrap();
        // Rejects empty program name, NUL bytes, and pid 0.
        assert!(matches!(
            c.call(Command::SetRestoreCommand {
                pane: Some(second),
                command: Some(vec!["".into()]),
                pid: None,
            }),
            Err(ClientError::Failed(_))
        ));
        assert!(matches!(
            c.call(Command::SetRestoreCommand {
                pane: Some(second),
                command: Some(vec!["nvim".into(), "bad\0arg".into()]),
                pid: None,
            }),
            Err(ClientError::Failed(_))
        ));
        assert!(matches!(
            c.call(Command::SetRestoreCommand {
                pane: Some(second),
                command: Some(vec!["nvim".into()]),
                pid: Some(0),
            }),
            Err(ClientError::Failed(_))
        ));
        c.call(Command::SetRestoreCommand {
            pane: Some(second),
            command: None,
            pid: None,
        })
        .unwrap();
        // SetPaneTitle updates pane.title and automatic tab.title without clobbering SetTitle.
        c.call(Command::SetPaneTitle {
            pane: Some(second),
            title: Some("Agent session".into()),
        })
        .unwrap();
        assert!(matches!(
            c.call(Command::SetPaneTitle {
                pane: Some(second),
                title: Some("bad\ntitle".into()),
            }),
            Err(ClientError::Failed(_))
        ));
        let windows = list(&mut c);
        let tab = &windows[0].tabs[0];
        let pane = tab.panes.iter().find(|p| p.id == second).unwrap();
        assert_eq!(pane.title, "Agent session");
        assert!(tab.title.contains("Agent session"), "{:?}", tab.title);

        c.call(Command::SetTitle {
            pane: Some(second),
            title: Some("scripted".into()),
        })
        .unwrap();
        let windows = list(&mut c);
        let tab = &windows[0].tabs[0];
        assert_eq!(tab.title, "scripted");
        assert_eq!(tab.panes.len(), 2);
        let pane = tab.panes.iter().find(|p| p.id == second).unwrap();
        assert_eq!(pane.title, "Agent session");
        assert_eq!(pane.badge.as_deref(), Some("PROD"));
        assert!(pane.focused);

        c.call(Command::SetPaneTitle {
            pane: Some(second),
            title: None,
        })
        .unwrap();
        let windows = list(&mut c);
        let tab = &windows[0].tabs[0];
        assert_eq!(tab.title, "scripted");
        let pane = tab.panes.iter().find(|p| p.id == second).unwrap();
        assert_ne!(pane.title, "Agent session");

        c.call(Command::SendText {
            pane: Some(second),
            text: "echo pytty-$((40+2))\n".into(),
            paste: false,
        })
        .unwrap();
        // The output shows up in get-text (the typed line reads `$((40+2))`).
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = c
                .call(Command::GetText {
                    pane: Some(second),
                    scrollback: false,
                })
                .unwrap();
            if text["text"].as_str().unwrap().contains("pytty-42") {
                break;
            }
            assert!(Instant::now() < deadline, "no output: {text}");
        }
        let all = c
            .call(Command::GetText {
                pane: Some(second),
                scrollback: true,
            })
            .unwrap();
        assert!(all["text"].as_str().unwrap().contains("pytty-42"));
        let tab = c
            .call(Command::NewTab {
                pane: None,
                space: None,
                spawn: Spawn::default(),
            })
            .unwrap();
        assert!(tab["tab"].as_u64().is_some());
        c.call(Command::Focus {
            pane: Some(first),
            space: None,
        })
        .unwrap();
        assert_eq!(list(&mut c)[0].tabs.iter().filter(|t| t.active).count(), 1);

        c.call(Command::Perform {
            pane: Some(second),
            action: "pin_pane".into(),
        })
        .unwrap();
        let split = c
            .call(Command::Split {
                pane: Some(second),
                direction: SplitDirection::Right,
                spawn: Spawn::default(),
            })
            .unwrap();
        let child = split["pane"].as_u64().unwrap();
        assert_ne!(child, second);
        let windows = list(&mut c);
        assert_eq!(windows[0].tabs.len(), 2);
        for tab in &windows[0].tabs {
            let pinned: Vec<_> = tab
                .panes
                .iter()
                .filter(|p| p.pinned)
                .map(|p| p.id)
                .collect();
            assert_eq!(pinned, [second, child]);
        }

        // Config edits go to the file and come back through get-config.
        c.call(Command::SetConfig {
            key: "window.opacity".into(),
            value: json!(0.9),
        })
        .unwrap();
        assert_eq!(
            c.call(Command::GetConfig {
                key: Some("window.opacity".into())
            })
            .unwrap()["value"],
            json!(0.9)
        );
        let bad = c.call(Command::SetConfig {
            key: "window.opacity".into(),
            value: json!(3),
        });
        assert!(matches!(bad, Err(ClientError::Failed(_))), "{bad:?}");
        assert!(matches!(
            c.call(Command::Focus {
                pane: Some(999_999),
                space: None,
            }),
            Err(ClientError::Failed(_))
        ));

        c.call(Command::ToggleHotkeyWindow).unwrap();
        c.call(Command::Notify {
            title: "t".into(),
            body: "b".into(),
        })
        .unwrap();
    });
    assert_eq!(
        app,
        vec![
            AppRequest::ToggleHotkeyWindow,
            AppRequest::Notify {
                title: "t".into(),
                body: "b".into()
            }
        ]
    );
}

#[test]
fn rejects_bad_requests() {
    with_server("bad", |socket| {
        use std::io::{BufRead, BufReader, Write};

        use interprocess::local_socket::prelude::*;
        use interprocess::local_socket::{GenericFilePath, Stream};
        let stream = Stream::connect(socket.to_fs_name::<GenericFilePath>().unwrap()).unwrap();
        let mut conn = BufReader::new(stream);
        let mut ask = |line: &str| -> Value {
            conn.get_mut()
                .write_all(format!("{line}\n").as_bytes())
                .unwrap();
            let mut answer = String::new();
            conn.read_line(&mut answer).unwrap();
            serde_json::from_str(&answer).unwrap()
        };
        let answer = ask(r#"{"v":2,"id":5,"cmd":"list"}"#);
        assert_eq!(answer["ok"], json!(false));
        assert_eq!(answer["id"], json!(5));
        assert!(answer["error"].as_str().unwrap().contains("version"));
        let answer = ask(r#"{"v":1,"id":6,"cmd":"fly"}"#);
        assert_eq!(
            (answer["ok"].clone(), answer["id"].clone()),
            (json!(false), json!(6))
        );
        assert_eq!(
            ask(r#"{"v":1,"id":7,"cmd":"list"}"#)["ok"],
            json!(true),
            "the connection survives"
        );
    });
}

#[test]
fn socket_is_private() {
    use std::os::unix::fs::PermissionsExt;
    with_server("perm", |socket| {
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    });
}

#[test]
fn lists_the_activity() {
    with_server("activity", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let activity = |c: &mut Client| -> Vec<ActivityInfo> {
            serde_json::from_value(c.call(Command::Activity).unwrap()).unwrap()
        };
        assert!(activity(&mut c).is_empty());
        let windows: Vec<WindowInfo> =
            serde_json::from_value(c.call(Command::List).unwrap()).unwrap();
        let (window, tab) = (windows[0].id, &windows[0].tabs[0]);
        let pane = tab.panes[0].id;
        // A program that failed: `error` stays until the user types in the pane. (A `done`
        // in this pane, which is in view, ends at once.) The title is "Deploy" in base64.
        c.call(Command::SendText {
            pane: Some(pane),
            text: "printf '\\033]7501;state=error:title=RGVwbG95\\033\\\\'\n".into(),
            paste: false,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let listed = loop {
            let listed = activity(&mut c);
            if !listed.is_empty() {
                break listed;
            }
            assert!(Instant::now() < deadline, "no activity");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(
            listed,
            [ActivityInfo {
                pane,
                window,
                tab: Some(tab.id),
                space: tab.space,
                group: "error".into(),
                title: "Deploy".into(),
                subtitle: "Failed \u{b7} Tab 1".into(),
                cwd: None,
            }]
        );
    });
}

/// A session file with two spaces: the tabs `one` and `two` in the space `pytty`, and the
/// tab `three` in a second space, which is on screen.
const WITH_SPACES: &str = r#"
version = 1

[[windows]]
active_tab = 2
font_size = 13.0
active_space = 1

[[windows.spaces]]
name = "pytty"
active_tab = 1

[[windows.spaces]]
name = "logs"

[[windows.tabs]]
title = "one"

[[windows.tabs.nodes]]
kind = "pane"
focused = true

[[windows.tabs]]
title = "two"

[[windows.tabs.nodes]]
kind = "pane"
focused = true

[[windows.tabs]]
title = "three"
space = 1

[[windows.tabs.nodes]]
kind = "pane"
focused = true
"#;

/// Run `script` against a window with the spaces of [`WITH_SPACES`].
fn with_spaces(name: &str, script: impl FnOnce(PathBuf) + Send + 'static) {
    let open = |ws: &mut Workspace, dir: &std::path::Path| {
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("session.toml"), WITH_SPACES).unwrap();
        ws.set_shows_spaces(true);
        assert_eq!(ws.restore_session(&state).unwrap().len(), 1);
    };
    serve(name, open, script);
}

fn list(c: &mut Client) -> Vec<WindowInfo> {
    serde_json::from_value(c.call(Command::List).unwrap()).unwrap()
}

#[test]
fn a_window_with_one_space_lists_its_space() {
    with_server("one-space", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let first = list(&mut c)[0].tabs[0].panes[0].id;
        c.call(Command::NewTab {
            pane: Some(first),
            space: None,
            spawn: Spawn::default(),
        })
        .unwrap();
        let windows = list(&mut c);
        let window = &windows[0];
        assert_eq!(window.spaces.len(), 1);
        assert!(!window.sidebar, "one space has no sidebar");
        let space = &window.spaces[0];
        assert_eq!((space.number, space.active), (1, true));
        assert!(!space.name.is_empty());
        assert_eq!(window.tabs.len(), 2);
        for tab in &window.tabs {
            assert_eq!(tab.space, Some(space.id));
            // With one space, the tab on screen is the active tab of the space.
            assert_eq!(tab.active, tab.active_in_space);
        }
        assert!(!window.tabs[0].active && window.tabs[1].active);
    });
}

#[test]
fn lists_the_tabs_of_all_spaces_in_one_list() {
    with_spaces("spaces", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let windows = list(&mut c);
        let window = &windows[0];
        let spaces: Vec<_> = window
            .spaces
            .iter()
            .map(|space| (space.name.as_str(), space.number, space.active))
            .collect();
        assert_eq!(spaces, [("pytty", 1, false), ("logs", 2, true)]);
        assert!(window.sidebar, "two spaces show the sidebar");
        let [pytty, logs] = [window.spaces[0].id, window.spaces[1].id];
        assert_ne!(pytty, logs);
        let tabs: Vec<_> = window
            .tabs
            .iter()
            .map(|tab| {
                (
                    tab.title.as_str(),
                    tab.space,
                    tab.active,
                    tab.active_in_space,
                )
            })
            .collect();
        // `active` is the tab on screen: one tab in each window.
        assert_eq!(
            tabs,
            [
                ("one", Some(pytty), false, false),
                ("two", Some(pytty), false, true),
                ("three", Some(logs), true, true)
            ]
        );
    });
}

#[test]
fn commands_find_a_pane_of_a_space_that_does_not_show() {
    with_spaces("hidden", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let windows = list(&mut c);
        let pytty = windows[0].spaces[0].id;
        let hidden = windows[0].tabs[0].panes[0].id;
        let shown = windows[0].tabs[2].id;

        c.call(Command::SetTitle {
            pane: Some(hidden),
            title: Some("renamed".into()),
        })
        .unwrap();
        assert_eq!(list(&mut c)[0].tabs[0].title, "renamed");

        // A new tab opens in the space of its pane, and the answer names it. The space on
        // screen stays.
        let made = c
            .call(Command::NewTab {
                pane: Some(hidden),
                space: None,
                spawn: Spawn::default(),
            })
            .unwrap();
        let windows = list(&mut c);
        let window = &windows[0];
        assert_eq!(window.tabs.len(), 4);
        let new = window.tabs.iter().find(|tab| made["tab"] == json!(tab.id));
        let new = new.expect("the answer names a tab of the list");
        assert_eq!(made["pane"], json!(new.panes[0].id));
        assert_eq!(made["space"], json!(pytty));
        assert_ne!(new.panes[0].id, hidden);
        assert_eq!(new.space, Some(pytty));
        assert!(new.active_in_space && !new.active);
        let on_screen: Vec<u64> = window
            .tabs
            .iter()
            .filter(|t| t.active)
            .map(|t| t.id)
            .collect();
        assert_eq!(on_screen, [shown]);
        assert!(window.spaces[1].active);

        // The activity list has the space of a pane.
        c.call(Command::SendText {
            pane: Some(hidden),
            text: "printf '\\033]7501;state=done\\033\\\\'\n".into(),
            paste: false,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let listed: Vec<ActivityInfo> = loop {
            let listed: Vec<ActivityInfo> =
                serde_json::from_value(c.call(Command::Activity).unwrap()).unwrap();
            if !listed.is_empty() {
                break listed;
            }
            assert!(Instant::now() < deadline, "no activity");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(listed[0].space, Some(pytty));
        assert!(
            listed[0].subtitle.contains("Tab 1 of pytty"),
            "{}",
            listed[0].subtitle
        );
    });
}

#[test]
fn the_server_reports_that_it_knows_spaces() {
    with_server("capability", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let hello = c.call(Command::Hello).unwrap();
        assert_eq!(hello["capabilities"], json!(["spaces"]));
    });
}

/// No frontend shows spaces yet: the space commands tell that, and make no space.
#[test]
fn the_space_commands_are_not_available_without_a_frontend_that_shows_spaces() {
    with_server("no-spaces", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let window = &list(&mut c)[0];
        let space = window.spaces[0].id;
        let commands = [
            Command::NewSpace {
                pane: None,
                name: None,
                spawn: Spawn::default(),
            },
            Command::NewTab {
                pane: None,
                space: Some(space),
                spawn: Spawn::default(),
            },
            Command::RenameSpace {
                pane: None,
                space: None,
                name: Some("logs".into()),
            },
            Command::Focus {
                pane: None,
                space: Some(space),
            },
        ];
        for command in commands {
            let text = format!("{command:?}");
            match c.call(command) {
                Err(ClientError::Failed(error)) => {
                    assert!(error.starts_with("not available"), "{text}: {error}")
                }
                other => panic!("{text}: {other:?}"),
            }
        }
        let performed = c
            .call(Command::Perform {
                pane: None,
                action: "new_space".into(),
            })
            .unwrap();
        assert_eq!(performed["performed"], json!(false));
        let window = &list(&mut c)[0];
        assert_eq!((window.spaces.len(), window.tabs.len()), (1, 1));
        assert_ne!(window.spaces[0].name, "logs");
    });
}

#[test]
fn the_space_commands_make_name_and_show_spaces() {
    with_spaces("space-commands", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let windows = list(&mut c);
        let [pytty, logs] = [windows[0].spaces[0].id, windows[0].spaces[1].id];
        let shown = windows[0].tabs[2].panes[0].id;

        // A new space: on screen, with a name, and the answer has its ids.
        let made = c
            .call(Command::NewSpace {
                pane: Some(shown),
                name: Some("build".into()),
                spawn: Spawn {
                    cwd: Some("/".into()),
                    ..Spawn::default()
                },
            })
            .unwrap();
        let windows = list(&mut c);
        let window = &windows[0];
        let names: Vec<_> = window.spaces.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["pytty", "logs", "build"]);
        let build = &window.spaces[2];
        assert!(build.active);
        assert_eq!(made["space"], json!(build.id));
        let tab = window.tabs.last().unwrap();
        assert_eq!(made["tab"], json!(tab.id));
        assert_eq!(made["pane"], json!(tab.panes[0].id));
        assert!(tab.active);
        let build = build.id;

        // A new tab in a space that does not show: the screen stays.
        let made = c
            .call(Command::NewTab {
                pane: Some(shown),
                space: Some(pytty),
                spawn: Spawn::default(),
            })
            .unwrap();
        assert_eq!(made["space"], json!(pytty));
        let windows = list(&mut c);
        let window = &windows[0];
        let new = window.tabs.iter().find(|tab| made["tab"] == json!(tab.id));
        let new = new.expect("the answer names a tab of the list");
        assert_eq!(new.space, Some(pytty));
        assert!(new.active_in_space && !new.active);
        assert!(window.spaces[2].active);

        // The name of a space by its id, and of the space of a pane. No name follows the
        // directory again.
        c.call(Command::RenameSpace {
            pane: None,
            space: Some(pytty),
            name: Some("core".into()),
        })
        .unwrap();
        c.call(Command::RenameSpace {
            pane: Some(shown),
            space: None,
            name: Some("output".into()),
        })
        .unwrap();
        c.call(Command::RenameSpace {
            pane: None,
            space: Some(build),
            name: None,
        })
        .unwrap();
        let windows = list(&mut c);
        let names: Vec<_> = windows[0].spaces.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names[..2], ["core", "output"]);
        assert_ne!(names[2], "build");

        // Focus shows a space, with the focus in its active tab.
        c.call(Command::Focus {
            pane: None,
            space: Some(logs),
        })
        .unwrap();
        let windows = list(&mut c);
        let window = &windows[0];
        assert!(window.spaces[1].active);
        let on_screen = window.tabs.iter().find(|tab| tab.active).unwrap();
        assert_eq!(on_screen.panes[0].id, shown);

        // A space that the app does not have.
        for command in [
            Command::Focus {
                pane: None,
                space: Some(u64::MAX),
            },
            Command::NewTab {
                pane: None,
                space: Some(u64::MAX),
                spawn: Spawn::default(),
            },
            Command::RenameSpace {
                pane: None,
                space: Some(u64::MAX),
                name: None,
            },
        ] {
            match c.call(command) {
                Err(ClientError::Failed(error)) => {
                    assert!(error.starts_with("no space"), "{error}")
                }
                other => panic!("{other:?}"),
            }
        }
    });
}

#[test]
fn lists_the_agent_of_an_agent_pane() {
    with_server("agents", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let panes = |c: &mut Client| -> Vec<Value> {
            let list = c.call(Command::List).unwrap();
            list[0]["tabs"][0]["panes"].as_array().unwrap().clone()
        };
        let pane = panes(&mut c)[0]["id"].as_u64().unwrap();
        assert_eq!(panes(&mut c)[0].get("agent"), None, "sh is no agent");
        assert_eq!(panes(&mut c)[0].get("agent_state"), None);
        // A program that failed reports it (OSC 7501): `error` stays until the user types
        // in the pane, also after the next prompt. (A `done` in this pane, which is in view,
        // ends at once.)
        c.call(Command::SendText {
            pane: Some(pane),
            text: "printf '\\033]7501;state=error:app=deploy\\033\\\\'\n".into(),
            paste: false,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let listed = loop {
            let listed = panes(&mut c).remove(0);
            if listed.get("agent").is_some() {
                break listed;
            }
            assert!(Instant::now() < deadline, "no agent pane");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(listed["agent"], json!("deploy"));
        assert_eq!(listed["agent_state"], json!("error"));
    });
}

#[test]
fn lists_the_status_of_each_space() {
    with_spaces("space-status", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let windows = list(&mut c);
        assert_eq!(windows[0].spaces[0].status, None);
        let hidden = windows[0].tabs[0].panes[0].id;
        c.call(Command::SendText {
            pane: Some(hidden),
            text: "printf '\\033]7501;state=error\\033\\\\'\n".into(),
            paste: false,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let windows = loop {
            let windows = list(&mut c);
            if windows[0].spaces[0].status.is_some() {
                break windows;
            }
            assert!(Instant::now() < deadline, "no status");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(windows[0].spaces[0].status.as_deref(), Some("error"));
        assert_eq!(windows[0].spaces[1].status, None);
    });
}

/// `report` gives the same record as an OSC 7501 report from a program in the pane.
#[test]
fn a_report_sets_the_state_of_its_pane() {
    with_server("report", |socket| {
        let mut c = Client::connect_to(&socket).unwrap();
        let pane = list(&mut c)[0].tabs[0].panes[0].id;
        let listed = |c: &mut Client| list(c)[0].tabs[0].panes[0].clone();
        let report = |state, app: Option<&str>| Command::Report {
            pane,
            state,
            kind: None,
            app: app.map(str::to_owned),
            msg: None,
        };

        c.call(Command::Report {
            pane,
            state: ReportState::Blocked,
            kind: Some(ReportKind::Permission),
            app: Some("codex".into()),
            msg: Some("approve Bash: ls".into()),
        })
        .unwrap();
        let blocked = listed(&mut c);
        assert_eq!(blocked.agent.as_deref(), Some("codex"));
        assert_eq!(blocked.agent_state.as_deref(), Some("blocked"));
        c.call(report(ReportState::Clear, None)).unwrap();
        assert_eq!(listed(&mut c).agent, None, "clear removes the record");

        // The value checks of OSC 7501, and no other pane.
        let refused = |c: &mut Client, command| match c.call(command) {
            Err(ClientError::Failed(error)) => error,
            other => panic!("{other:?}"),
        };
        let error = refused(&mut c, report(ReportState::Idle, Some("my app")));
        assert!(error.starts_with("app must have"), "{error}");
        let error = refused(
            &mut c,
            Command::Report {
                pane: u64::MAX,
                state: ReportState::Done,
                kind: None,
                app: None,
                msg: None,
            },
        );
        assert_eq!(error, format!("no pane {}", u64::MAX));

        // A prompt ends `working`, as it ends the record of a program that ended.
        c.call(report(ReportState::Working, Some("codex"))).unwrap();
        assert_eq!(listed(&mut c).agent_state.as_deref(), Some("working"));
        c.call(Command::SendText {
            pane: Some(pane),
            text: "printf '\\033]133;A\\007'\n".into(),
            paste: false,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while listed(&mut c).agent.is_some() {
            assert!(
                Instant::now() < deadline,
                "the prompt did not end `working`"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // A result in the pane in view stays until the user acts.
        c.call(report(ReportState::Done, Some("codex"))).unwrap();
        assert_eq!(listed(&mut c).agent_state.as_deref(), Some("done"));
    });
}
