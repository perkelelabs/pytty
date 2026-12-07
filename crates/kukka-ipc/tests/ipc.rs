//! End to end: a real workspace with `/bin/sh` sessions, served over a socket, driven by
//! the client from another thread while this thread plays the UI loop.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kukka_core::{Notify, Workspace};
use kukka_ipc::protocol::{ActivityInfo, Command, Spawn, SplitDirection, WindowInfo};
use kukka_ipc::{AppRequest, Client, ClientError, Server};
use serde_json::{Value, json};

fn temp_dir(name: &str) -> PathBuf {
    // Short: Unix socket paths are limited to about 100 bytes.
    let dir = PathBuf::from("/tmp").join(format!("kukka-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `script` against a served workspace; returns what the app was asked to do.
fn with_server(name: &str, script: impl FnOnce(PathBuf) + Send + 'static) -> Vec<AppRequest> {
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
    ws.open_window(None).unwrap();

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
        assert_eq!(hello["version"], json!(kukka_version::VERSION));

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
        assert_eq!(pane.badge.as_deref(), Some("PROD"));
        assert!(pane.focused);

        c.call(Command::SendText {
            pane: Some(second),
            text: "echo kukka-$((40+2))\n".into(),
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
            if text["text"].as_str().unwrap().contains("kukka-42") {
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
        assert!(all["text"].as_str().unwrap().contains("kukka-42"));
        let tab = c
            .call(Command::NewTab {
                pane: None,
                spawn: Spawn::default(),
            })
            .unwrap();
        assert!(tab["tab"].as_u64().is_some());
        c.call(Command::Focus { pane: Some(first) }).unwrap();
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
                pane: Some(999_999)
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
        // A program that finished: `done` stays until the user types in the pane. The title
        // is "Deploy" in base64.
        c.call(Command::SendText {
            pane: Some(pane),
            text: "printf '\\033]7501;state=done:title=RGVwbG95\\033\\\\'\n".into(),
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
                group: "done".into(),
                title: "Deploy".into(),
                subtitle: "Finished \u{b7} Tab 1".into(),
                cwd: None,
            }]
        );
    });
}
