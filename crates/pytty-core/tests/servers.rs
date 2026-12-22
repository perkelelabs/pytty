//! The server list against a real `tyttyy serve`: `PYTTY_TEST_TYTTYY_SERVE` (the transport
//! command, split at spaces; on Windows for example `wsl.exe -- tyttyy serve`), else on Unix
//! the installed `tyttyy`. Skipped without either.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use pytty_core::workspace::ServerPick;
use pytty_core::{Config, HostConfig, Notify, PaneId, SpawnOptions, WindowId, Workspace};
use pytty_pty::tyttyy::{Role, TyttyyConnection};

const HOST: &str = "test-server";
/// One test at a time: one of them ends the connections of this process.
static ONE: Mutex<()> = Mutex::new(());

fn transport() -> Option<Vec<String>> {
    if let Ok(command) = std::env::var("PYTTY_TEST_TYTTYY_SERVE") {
        return Some(command.split_whitespace().map(str::to_owned).collect());
    }
    if cfg!(unix)
        && let Some(program) = Workspace::find_tyttyy()
    {
        return Some(vec![
            program.to_string_lossy().into_owned(),
            "serve".to_owned(),
        ]);
    }
    eprintln!("skipping: no tyttyy server");
    None
}

struct App {
    ws: Workspace,
    window: WindowId,
}

impl App {
    fn new(transport: &[String]) -> Self {
        let mut config = Config::default();
        config.hosts.push(HostConfig {
            name: HOST.to_owned(),
            transport: Some(transport.to_vec()),
            ..HostConfig::default()
        });
        let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
        // The first pane is on the server too: the test needs no local shell.
        let spawn = SpawnOptions {
            host: Some(HOST.to_owned()),
            ..SpawnOptions::default()
        };
        let window = ws.open_window_with(None, &spawn).unwrap();
        Self { ws, window }
    }

    fn pane(&self) -> PaneId {
        self.ws.focused_pane(self.window).unwrap()
    }

    fn identity(&self) -> String {
        let session = self.ws.session(self.pane()).unwrap();
        session.tyttyy_running_identity().unwrap().1
    }

    fn pick(&mut self, pick: &ServerPick) {
        let pane = self.pane();
        self.ws.pick_server_row(pick, pane).unwrap();
        self.ws.poll_events();
    }

    fn wait_for_row(&mut self, wanted: impl Fn(&ServerPick) -> bool) -> ServerPick {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            self.ws.poll_events();
            let mut rows = self.ws.server_rows("").into_iter();
            if let Some(row) = rows.find(|row| wanted(&row.pick)) {
                return row.pick;
            }
            assert!(
                Instant::now() < deadline,
                "no such row: {:?}",
                self.ws.server_rows("")
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn type_and_wait(&self, text: &str, shown: &str) {
        let session = self.ws.session(self.pane()).unwrap();
        session.write(text.as_bytes());
        wait_for_text(session, shown);
    }
}

fn wait_for_text(session: &pytty_core::Session, shown: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !session.text(true).unwrap_or_default().contains(shown) {
        assert!(
            Instant::now() < deadline,
            "{shown:?} never came:\n{}",
            session.text(true).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ends the sessions of the test on the server.
fn forget(transport: &[String], sessions: &[String]) {
    let conn = TyttyyConnection::connect("cleanup", transport.to_vec()).unwrap();
    for id in sessions {
        let _ = conn.kill(id, 9);
        std::thread::sleep(Duration::from_millis(300));
        let _ = conn.forget(id);
    }
}

#[test]
fn a_session_runs_on_after_quit_and_is_picked_from_the_list() {
    let Some(transport) = transport() else { return };
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = std::env::temp_dir().join(format!("pytty-servers-{}", std::process::id()));

    let first = App::new(&transport);
    first.type_and_wait("echo first-$((40+2))\r", "first-42");
    let id = first.identity();
    // Quit leaves it running.
    first.ws.save_session(&dir, false).unwrap();
    drop(first);

    let mut second = App::new(&transport);
    let other = second.identity();
    assert_ne!(other, id);
    second.ws.servers_start();
    let wanted = ServerPick::Session {
        host: HOST.to_owned(),
        id: id.clone(),
    };
    second.wait_for_row(|pick| *pick == wanted);
    second.pick(&wanted);
    assert_eq!(second.identity(), id);
    let pane = second.pane();
    wait_for_text(second.ws.session(pane).unwrap(), "first-42");
    second.type_and_wait("echo again-$((40+3))\r", "again-43");

    // Picked once more, it is the same pane.
    second.pick(&wanted);
    assert_eq!(second.pane(), pane);

    // A new terminal from the list is another session.
    second.pick(&ServerPick::NewSession(HOST.to_owned()));
    let new = second.identity();
    assert!(new != id && new != other);

    second.ws.save_session(&dir, false).unwrap();
    drop(second);
    forget(&transport, &[id, other, new]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_picked_session_takes_the_keyboard_from_another_client() {
    let Some(transport) = transport() else { return };
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let first = App::new(&transport);
    let id = first.identity();

    let mut second = App::new(&transport);
    let other = second.identity();
    second.pick(&ServerPick::Session {
        host: HOST.to_owned(),
        id: id.clone(),
    });
    let session = second.ws.session(second.pane()).unwrap();
    assert_eq!(session.tyttyy_role(), Some(Role::Writer));
    second.type_and_wait("echo mine-$((40+4))\r", "mine-44");

    drop((first, second));
    forget(&transport, &[id, other]);
}

/// Ends the transport commands of this process, as a lost network connection does.
#[cfg(windows)]
fn cut_the_connection() {
    let script = format!(
        "Get-CimInstance Win32_Process -Filter 'ParentProcessId={}' | \
         Where-Object ProcessId -ne $PID | ForEach-Object {{ Stop-Process -Force $_.ProcessId }}",
        std::process::id()
    );
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(windows)]
#[test]
fn a_lost_connection_connects_again_and_the_pane_goes_on() {
    let Some(transport) = transport() else { return };
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut app = App::new(&transport);
    let id = app.identity();
    app.type_and_wait("echo before-$((40+5))\r", "before-45");
    app.ws.servers_start();
    let session = ServerPick::Session {
        host: HOST.to_owned(),
        id: id.clone(),
    };
    app.wait_for_row(|pick| *pick == session);

    cut_the_connection();
    let connect = app.wait_for_row(|pick| matches!(pick, ServerPick::Connect(_)));
    app.pick(&connect);
    app.wait_for_row(|pick| *pick == session);
    assert_eq!(app.identity(), id);
    app.type_and_wait("echo after-$((40+6))\r", "after-46");

    drop(app);
    forget(&transport, &[id]);
}
