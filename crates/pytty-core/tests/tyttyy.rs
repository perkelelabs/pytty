//! End-to-end integration tests for `pytty-core` backed by the standalone `tyttyy` binary.

#![cfg(unix)]

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use pytty_core::{
    Action, AgentsSort, CellPoint, Config, Direction, Event, FileToSend, GridSize, HostConfig,
    MachineLink, Mods, MouseAction, MouseButton, MouseEvent, Notify, OwnMachine, ProgramState,
    Session, SessionConfig, SpawnOptions, TabMoveState, Unavailable, Workspace, WorkspaceEvent,
};
use pytty_pty::PtySize;
use pytty_pty::tyttyy::{Role, SessionSummary, TyttyyConnection};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);
static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TempState {
    dir: PathBuf,
    prev: Option<String>,
    _guard: MutexGuard<'static, ()>,
}

impl TempState {
    fn new(label: &str) -> Self {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!("/tmp/ptcore-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var("TYTTYY_STATE_DIR").ok();
        unsafe {
            std::env::set_var("TYTTYY_STATE_DIR", &dir);
        }
        Self {
            dir,
            prev,
            _guard: guard,
        }
    }
}

impl Drop for TempState {
    fn drop(&mut self) {
        if let Ok(bin) = find_tyttyy_bin() {
            let conn = TyttyyConnection::connect("local", vec![bin, "serve".into()]);
            if let Ok(conn) = conn
                && let Ok(list) = conn.sessions()
            {
                for s in list {
                    let _ = conn.kill(&s.id, libc::SIGKILL);
                    thread::sleep(Duration::from_millis(50));
                    let _ = conn.forget(&s.id);
                }
            }
        }
        match &self.prev {
            Some(v) => unsafe { std::env::set_var("TYTTYY_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("TYTTYY_STATE_DIR") },
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn find_tyttyy_bin() -> Result<String, &'static str> {
    Workspace::find_tyttyy()
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or("tyttyy binary not found (set PYTTY_TYTTYY)")
}

fn wait_for_text(session: &Session, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut last = String::new();
    while Instant::now() < deadline {
        last = session.text(true).unwrap_or_default();
        if last.contains(needle) {
            return last;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("session text never contained {needle:?}; got:\n{last}");
}

#[test]
fn local_tyttyy_session_persists_across_reattach() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("loc");
    let conn1 = TyttyyConnection::connect("local", vec![bin.clone(), "serve".into()]).unwrap();

    let cfg1 = SessionConfig {
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf 'CORE_TYTTYY_OK\\n'; sleep 30".into(),
        ],
        tyttyy: Some(conn1),
        ..SessionConfig::default()
    };
    let s1 = Session::spawn(cfg1, Arc::new(|| {})).unwrap();
    wait_for_text(&s1, "CORE_TYTTYY_OK", Duration::from_secs(5));
    let (host, sid) = s1.tyttyy_identity().expect("expected tyttyy identity");
    assert_eq!(host, "local");

    // Detach session 1 and drop connection 1 completely.
    drop(s1);

    // Re-attach using a brand-new `tyttyy serve` connection.
    let conn2 = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let cfg2 = SessionConfig {
        tyttyy: Some(conn2),
        tyttyy_session: Some(sid),
        ..SessionConfig::default()
    };
    let s2 = Session::spawn(cfg2, Arc::new(|| {})).unwrap();
    wait_for_text(&s2, "CORE_TYTTYY_OK", Duration::from_secs(5));
}

#[test]
fn workspace_hosts_config_and_predictive_echo() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("ws");

    let mut cfg = Config::default();
    cfg.restore.processes = false;
    cfg.hosts.push(HostConfig {
        name: "remote-sim".into(),
        move_command: None,
        transport: Some(vec![bin.clone(), "serve".into()]),
        udp: false,
        predictive_echo_ms: 50,
    });

    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let spawn = SpawnOptions {
        host: Some("remote-sim".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), "cat".into()]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    let session = ws.session(pane).unwrap();
    let (_host, sid) = session
        .tyttyy_identity()
        .expect("expected remote-sim identity");

    // Predictive echo at 150 ms simulated latency shows typed text immediately.
    session.set_simulated_rtt_ms(150);
    assert!(session.send_typed_bytes(b"echo"));
    assert_eq!(session.predictive_echo_text().as_deref(), Some("echo"));

    // Confirm input actually arrived via tyttyy and echoed on the screen.
    assert!(session.send_typed_bytes(b"\r"));
    wait_for_text(session, "echo", Duration::from_secs(5));

    // A second connection attaching as writer gets multi-write immediately without
    // demoting the first pane; both can write to the same session.
    let conn_w2 =
        TyttyyConnection::connect("remote-sim", vec![bin.clone(), "serve".into()]).unwrap();
    let mut pty_w2 = conn_w2.attach(&sid, Role::Writer, 0, false, true).unwrap();
    assert_eq!(
        pty_w2.master.tyttyy_echo_state().unwrap().role,
        Role::Writer
    );
    std::io::Write::write_all(&mut pty_w2.writer, b"from_w2\r").unwrap();
    wait_for_text(session, "from_w2", Duration::from_secs(5));

    // Original pane can still write too.
    assert!(session.send_typed_bytes(b"from_w1\r"));
    wait_for_text(session, "from_w1", Duration::from_secs(5));

    // Explicit viewer remains read-only.
    let conn_v = TyttyyConnection::connect("remote-sim", vec![bin, "serve".into()]).unwrap();
    let pty_v = conn_v.attach(&sid, Role::Viewer, 0, false, true).unwrap();
    assert_eq!(pty_v.master.tyttyy_echo_state().unwrap().role, Role::Viewer);
}

/// A machine behind a network that takes `delay` each way.
fn far_machine(bin: String, delay: Duration) -> u16 {
    use std::io::{Read, Write};
    fn carry(
        mut from: impl Read + Send + 'static,
        mut to: impl Write + Send + 'static,
        delay: Duration,
    ) {
        let (tx, rx) = std::sync::mpsc::channel::<(Instant, Vec<u8>)>();
        std::thread::spawn(move || {
            let mut buf = [0; 16384];
            while let Ok(n @ 1..) = from.read(&mut buf) {
                if tx
                    .send((Instant::now() + delay, buf[..n].to_vec()))
                    .is_err()
                {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            for (at, data) in rx {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                if to.write_all(&data).and_then(|()| to.flush()).is_err() {
                    break;
                }
            }
        });
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let client = client.unwrap();
            let mut server = std::process::Command::new(&bin)
                .arg("serve")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            carry(
                client.try_clone().unwrap(),
                server.stdin.take().unwrap(),
                delay,
            );
            carry(server.stdout.take().unwrap(), client, delay);
            std::thread::spawn(move || server.wait());
        }
    });
    port
}

#[test]
fn a_shell_on_a_slow_network_shows_what_is_typed_at_once() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("slow");
    let port = far_machine(bin, Duration::from_millis(600));
    let mut cfg = Config::default();
    cfg.restore.processes = false;
    cfg.hosts.push(HostConfig {
        name: "far".into(),
        move_command: None,
        transport: Some(vec!["tcp".into(), format!("127.0.0.1:{port}")]),
        udp: false,
        predictive_echo_ms: 50,
    });
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    // readline turns the echo of the terminal off, as each shell for people does.
    let shell = "PS1='$ ' exec bash --norc --noprofile -i";
    let spawn = SpawnOptions {
        host: Some("far".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), shell.into()]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let session = ws.session(ws.focused_pane(win).unwrap()).unwrap();
    let mut frame = pytty_frame::Frame::default();
    let mut shown = || {
        session.fill_frame(&mut frame).unwrap();
        frame.preedit.as_ref().map(|p| (p.text.clone(), p.col))
    };
    let wait = Duration::from_secs(20);
    wait_for_text(session, "$", wait);
    shown();

    // The first command tells that this prompt echoes.
    assert!(session.send_typed_bytes(b"echo one"));
    let started = Instant::now();
    while !session.text(false).unwrap().contains("$ echo one") {
        assert!(started.elapsed() < wait);
        shown();
        std::thread::sleep(Duration::from_millis(16));
    }
    shown();
    assert!(session.send_typed_bytes(b"\r"));
    wait_for_text(session, "one\n$", wait);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(shown(), None);

    let line = "cd dev/perkelelabs";
    for key in line.bytes() {
        assert!(session.send_typed_bytes(&[key]));
    }
    assert!(
        !session.text(false).unwrap().contains(line),
        "the machine is not that fast"
    );
    assert_eq!(shown(), Some((line.to_owned(), 2)));
    // A deletion, too, before and after the machine answers.
    assert!(session.send_typed_bytes(b"\x7f"));
    assert_eq!(shown().unwrap().0, "cd dev/perkelelab");
    wait_for_text(session, "$ cd dev/perkelelab", wait);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(shown(), None, "the echo is there");
    assert!(session.send_typed_bytes(b"\x7f"));
    assert_eq!(shown(), Some((" ".to_owned(), 18)));

    // A question for a secret.
    assert!(session.send_typed_bytes(b"\x15read -sp 'Password: ' x\r"));
    wait_for_text(session, "\nPassword:", wait);
    shown();
    assert!(session.send_typed_bytes(b"hunter2"));
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(2500) {
        assert_eq!(shown(), None);
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[test]
fn tyttyy_pane_detaches_on_quit_and_restores_screen() {
    let Ok(_bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("restore");
    let restore_dir = state.dir.join("workspace");
    std::fs::create_dir_all(&restore_dir).unwrap();

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.restore.contents = false;

    let (mut ws1, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    let spawn = SpawnOptions {
        host: Some("local".into()),
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf 'RESTORE_MARKER_42\\n'; sleep 30".into(),
        ]),
        ..SpawnOptions::default()
    };
    let win1 = ws1.open_window_with(None, &spawn).unwrap();
    let pane1 = ws1.focused_pane(win1).unwrap();
    let sess1 = ws1.session(pane1).unwrap();
    wait_for_text(sess1, "RESTORE_MARKER_42", Duration::from_secs(5));
    let (host1, sid1) = sess1.tyttyy_running_identity().expect("expected identity");
    assert_eq!(host1, "local");

    ws1.save_session(&restore_dir, false).unwrap();
    drop(ws1);

    let toml_text = std::fs::read_to_string(restore_dir.join("session.toml")).unwrap();
    assert!(
        toml_text.contains("tyttyy_host = \"local\""),
        "missing tyttyy_host in session.toml:\n{toml_text}"
    );
    assert!(
        toml_text.contains(&format!("tyttyy_session = \"{sid1}\"")),
        "missing tyttyy_session in session.toml:\n{toml_text}"
    );

    let (mut ws2, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let opened = ws2.restore_session(&restore_dir).unwrap();
    assert_eq!(opened.len(), 1);
    let pane2 = ws2.focused_pane(opened[0]).unwrap();
    let sess2 = ws2.session(pane2).unwrap();
    assert_eq!(
        sess2.tyttyy_identity(),
        Some(("local".to_owned(), sid1.clone()))
    );
    wait_for_text(sess2, "RESTORE_MARKER_42", Duration::from_secs(5));
}

#[test]
fn tyttyy_warm_reattach_preserves_reported_title_across_osc_snapshot() {
    let Ok(_bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("reattach-title");
    let restore_dir = state.dir.join("workspace");
    std::fs::create_dir_all(&restore_dir).unwrap();

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.restore.contents = true;

    let (mut ws1, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    let spawn = SpawnOptions {
        host: Some("local".into()),
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf '\\033]2;old-shell-title\\033\\\\TITLE_MARKER_99\\n'; sleep 30".into(),
        ]),
        ..SpawnOptions::default()
    };
    let win1 = ws1.open_window_with(None, &spawn).unwrap();
    let pane1 = ws1.focused_pane(win1).unwrap();
    let sess1 = ws1.session(pane1).unwrap();
    wait_for_text(sess1, "TITLE_MARKER_99", Duration::from_secs(5));
    // Wait briefly so the OSC 2 title is processed before overriding it with reported_title.
    let deadline = Instant::now() + Duration::from_secs(2);
    while sess1.title() != "old-shell-title" && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(sess1.title(), "old-shell-title");
    assert!(sess1.set_reported_title(Some("Agent Task Alpha".into())));
    assert_eq!(sess1.title(), "Agent Task Alpha");

    ws1.save_session(&restore_dir, true).unwrap();
    drop(ws1);

    let (mut ws2, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let opened = ws2.restore_session(&restore_dir).unwrap();
    assert_eq!(opened.len(), 1);
    let pane2 = ws2.focused_pane(opened[0]).unwrap();
    let sess2 = ws2.session(pane2).unwrap();
    wait_for_text(sess2, "TITLE_MARKER_99", Duration::from_secs(5));
    // Give the reader thread a moment to finish draining any replay frames.
    thread::sleep(Duration::from_millis(100));
    assert_eq!(sess2.reported_title().as_deref(), Some("Agent Task Alpha"));
    assert_eq!(sess2.title(), "Agent Task Alpha");
}

/// A session keeps the last report of its program. A result that the user saw must not come
/// back as a new one after a restart; one that the user did not see must.
#[test]
fn a_seen_result_stays_seen_after_a_reattach() {
    if find_tyttyy_bin().is_err() {
        eprintln!("skipping: tyttyy binary not present");
        return;
    }
    let state = TempState::new("seen");
    let restore_dir = state.dir.join("workspace");
    std::fs::create_dir_all(&restore_dir).unwrap();
    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;

    let wait_for_state = |ws: &Workspace, pane, state: ProgramState| {
        let session = ws.session(pane).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let states: Vec<_> = session.status().records.iter().map(|r| r.state).collect();
            if states == [state] {
                return;
            }
            assert!(Instant::now() < deadline, "want {state:?}, got {states:?}");
            thread::sleep(Duration::from_millis(25));
        }
    };
    // The panes of the two tabs come back with new ids.
    let restart = |ws: Workspace| {
        ws.save_session(&restore_dir, false).unwrap();
        drop(ws);
        let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
        let opened = ws.restore_session(&restore_dir).unwrap();
        ws.set_window_focused(opened[0], true);
        let tabs = ws.snapshot(opened[0]).unwrap().tabs;
        let panes: Vec<_> = tabs.iter().map(|tab| tab.focused).collect();
        (ws, panes[0], panes[1])
    };

    let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    // It finishes when its tab is in the background: a result in view is seen at once.
    let script = "sleep 1; printf '\\033]7501;state=done:app=claude\\007'; sleep 30";
    let spawn = |script: &str| SpawnOptions {
        host: Some("local".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn(script)).unwrap();
    let agent = ws.focused_pane(win).unwrap();
    assert!(
        ws.perform_with(Action::NewTab, agent, &spawn("sleep 30"))
            .unwrap()
    );
    let other = ws.focused_pane(win).unwrap();
    assert_ne!(agent, other);
    wait_for_state(&ws, agent, ProgramState::Done);

    let (mut ws, agent, other) = restart(ws);
    wait_for_state(&ws, agent, ProgramState::Done);
    // The user looks at the result and goes back.
    assert!(ws.activate_pane(agent));
    assert!(ws.session(agent).unwrap().status().records.is_empty());
    assert!(ws.activate_pane(other));

    let (ws, agent, _) = restart(ws);
    wait_for_state(&ws, agent, ProgramState::Idle);
}

/// Two agents worked while this device was away: it has no times of its own, and gets the
/// order from the sessions. Needs `tyttyy` 1.8.
#[test]
fn a_device_that_was_away_has_the_newest_work_first() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("order");
    let restore_dir = state.dir.join("workspace");
    std::fs::create_dir_all(&restore_dir).unwrap();
    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.sidebar.agents_sort = AgentsSort::Priority;

    let agent = |seconds: u32| SpawnOptions {
        host: Some("local".into()),
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            format!(
                "printf '\\033]7501;state=working:app=claude\\007'; sleep {seconds}
                printf '\\033]7501;state=idle:app=claude\\007'; sleep 60"
            ),
        ]),
        ..SpawnOptions::default()
    };
    let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    let win = ws.open_window_with(None, &agent(1)).unwrap();
    let first = ws.focused_pane(win).unwrap();
    assert!(ws.perform_with(Action::NewTab, first, &agent(2)).unwrap());
    ws.save_session(&restore_dir, false).unwrap();
    drop(ws);

    let conn = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let sessions = conn.sessions().unwrap();
        let idle = |s: &&SessionSummary| s.status.as_ref().is_some_and(|status| status.state == 0);
        if sessions.iter().filter(idle).count() == 2 {
            if sessions.iter().any(|s| s.status_unix_ms == 0) {
                eprintln!("skipping: tyttyy before 1.8");
                return;
            }
            break;
        }
        assert!(Instant::now() < deadline, "{sessions:?}");
        thread::sleep(Duration::from_millis(50));
    }

    let saved = restore_dir.join("session.toml");
    let text = std::fs::read_to_string(&saved).unwrap();
    let without_times: Vec<&str> = (text.lines())
        .filter(|line| !line.trim_start().starts_with("agent_s"))
        .collect();
    std::fs::write(&saved, without_times.join("\n")).unwrap();
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let win = ws.restore_session(&restore_dir).unwrap()[0];
    let tabs = ws.snapshot(win).unwrap().tabs;
    let newest_first: Vec<_> = tabs.iter().rev().map(|tab| tab.focused).collect();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ws.poll_events();
        let rows: Vec<_> = ws.agent_panes(win).iter().map(|row| row.pane).collect();
        if rows == newest_first {
            return;
        }
        assert!(Instant::now() < deadline, "{rows:?}, want {newest_first:?}");
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn tyttyy_remote_udp_bridge_through_workspace() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("bridge");
    let prev_tr = std::env::var("TYTTYY_TRANSPORT").ok();
    let prev_ip = std::env::var("TYTTYY_UDP_HOST").ok();
    unsafe {
        std::env::set_var("TYTTYY_TRANSPORT", format!("{bin} serve"));
        std::env::set_var("TYTTYY_UDP_HOST", "127.0.0.1");
    }

    let mut cfg = Config::default();
    cfg.restore.processes = false;
    cfg.hosts.push(HostConfig {
        name: "loopback".into(),
        move_command: None,
        transport: Some(vec![bin, "127.0.0.1".into(), "serve".into()]),
        udp: true,
        predictive_echo_ms: 50,
    });

    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let spawn = SpawnOptions {
        host: Some("loopback".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), "cat".into()]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    let session = ws.session(pane).unwrap();
    assert!(session.send_typed_bytes(b"WS_UDP_BRIDGE_OK\r"));
    wait_for_text(session, "WS_UDP_BRIDGE_OK", Duration::from_secs(5));

    drop(ws);
    match prev_tr {
        Some(v) => unsafe { std::env::set_var("TYTTYY_TRANSPORT", v) },
        None => unsafe { std::env::remove_var("TYTTYY_TRANSPORT") },
    }
    match prev_ip {
        Some(v) => unsafe { std::env::set_var("TYTTYY_UDP_HOST", v) },
        None => unsafe { std::env::remove_var("TYTTYY_UDP_HOST") },
    }
}

#[test]
fn default_local_tabs_use_tyttyy_when_enabled_and_end_on_quit_and_end_programs() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("default-local");
    let restore_dir = state.dir.join("workspace");
    std::fs::create_dir_all(&restore_dir).unwrap();

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.restore.contents = false;

    let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    ws.enable_local_tyttyy();
    assert!(ws.keeps_programs());

    // Open a normal window with NO explicit `host` field.
    let spawn = SpawnOptions {
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf 'LOCAL_DEFAULT_OK\\n'; sleep 30".into(),
        ]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    let sess = ws.session(pane).unwrap();
    wait_for_text(sess, "LOCAL_DEFAULT_OK", Duration::from_secs(5));
    let (host, sid) = sess
        .tyttyy_running_identity()
        .expect("expected default local pane to run in tyttyy");
    assert_eq!(host, "local");
    assert!(sess.foreground_process().is_some());

    // Saving and quitting detaches the session and preserves it across restore.
    ws.save_session(&restore_dir, false).unwrap();
    drop(ws);

    let (mut ws2, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    ws2.enable_local_tyttyy();
    let opened = ws2.restore_session(&restore_dir).unwrap();
    assert_eq!(opened.len(), 1);
    let pane2 = ws2.focused_pane(opened[0]).unwrap();
    let sess2 = ws2.session(pane2).unwrap();
    assert_eq!(
        sess2.tyttyy_identity(),
        Some(("local".to_owned(), sid.clone()))
    );
    wait_for_text(sess2, "LOCAL_DEFAULT_OK", Duration::from_secs(5));

    // Quit and End Programs must terminate the `tyttyy` session instead of detaching it.
    ws2.end_programs_on_quit();
    ws2.save_session(&restore_dir, false).unwrap();
    drop(ws2);

    let conn = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let still_running = conn.sessions().unwrap_or_default().into_iter().any(|s| {
            s.id == sid && matches!(s.state, pytty_pty::tyttyy::SessionLifecycle::Running)
        });
        if !still_running {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("session {sid} was still running after end_programs_on_quit");
}

#[test]
fn fallback_pytty_ptyd_keeps_programs_when_tyttyy_absent() {
    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    assert!(!ws.keeps_programs());
    let state =
        std::env::temp_dir().join(format!("pytty-fallback-ptyd-test-{}", std::process::id()));
    ws.enable_process_daemon_in(PathBuf::from("/bin/true"), state);
    assert!(ws.keeps_programs());
}

#[test]
fn bidirectional_live_migration_ptyd_to_tyttyy_and_back() {
    let Ok(_bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let Some(ptyd_bin) = Workspace::find_process_daemon() else {
        eprintln!("skipping: pytty-ptyd binary not present");
        return;
    };

    let state = TempState::new("bidi-mig");
    let ptyd_dir = state.dir.join("ptyd");
    std::fs::create_dir_all(&ptyd_dir).unwrap();

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.restore.contents = false;

    let (mut ws, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    ws.enable_process_daemon_in(ptyd_bin, ptyd_dir);

    // 1. Spawn a live shell inside pytty-ptyd (tyttyy is NOT enabled for local yet).
    let spawn = SpawnOptions {
        command: Some(vec!["/bin/sh".into()]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    let sess = ws.session(pane).unwrap();
    let ptyd_sid = sess
        .daemon_session()
        .expect("expected initial pane in pytty-ptyd");
    assert!(sess.tyttyy_identity().is_none());

    let pid_file = state.dir.join("shell.pid");
    let cmd = format!("echo $$ > {}; echo START_PID_$$\n", pid_file.display());
    assert!(sess.send_typed_bytes(cmd.as_bytes()));
    wait_for_text(sess, "START_PID_", Duration::from_secs(5));
    let orig_pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    assert!(!orig_pid.is_empty());

    // 2. Migrate pytty-ptyd -> tyttyy.
    let rep1 = ws.migrate_sessions(pytty_core::SessionBackend::Tyttyy);
    assert_eq!(rep1.migrated, 1, "rep1={rep1:?}");
    assert!(rep1.failed.is_empty(), "rep1={rep1:?}");

    let sess_t = ws.session(pane).unwrap();
    assert!(sess_t.daemon_session().is_none());
    let (host, tid) = sess_t
        .tyttyy_running_identity()
        .expect("expected pane in tyttyy after migration");
    assert_eq!(host, "local");
    assert!(!tid.is_empty());
    let inside_cmd = b"echo IN_TYTTYY_$$\n";
    assert!(sess_t.send_typed_bytes(inside_cmd));
    wait_for_text(
        sess_t,
        &format!("IN_TYTTYY_{orig_pid}"),
        Duration::from_secs(5),
    );
    // Screen from before migration must also remain visible.
    assert!(
        sess_t
            .text(true)
            .unwrap()
            .contains(&format!("START_PID_{orig_pid}")),
        "screen lost after pytty-ptyd -> tyttyy migration"
    );

    // 3. Migrate tyttyy -> pytty-ptyd.
    let rep2 = ws.migrate_sessions(pytty_core::SessionBackend::Ptyd);
    assert_eq!(rep2.migrated, 1, "rep2={rep2:?}");
    assert!(rep2.failed.is_empty(), "rep2={rep2:?}");

    let sess_back = ws.session(pane).unwrap();
    assert!(sess_back.tyttyy_identity().is_none());
    let new_ptyd_sid = sess_back
        .daemon_session()
        .expect("expected pane back in pytty-ptyd");
    assert_ne!(new_ptyd_sid, ptyd_sid);
    assert!(sess_back.send_typed_bytes(b"echo BACK_PTYD_$$\n"));
    wait_for_text(
        sess_back,
        &format!("BACK_PTYD_{orig_pid}"),
        Duration::from_secs(5),
    );

    // Cleanly terminate the shell.
    assert!(sess_back.send_typed_bytes(b"exit\n"));
}

/// The first launch with `tyttyy` moves the programs of `pytty-ptyd` to it. The launch after
/// that knows only what `tyttyy` has.
#[test]
fn title_directory_modes_and_screen_outlive_the_launch_after_a_migration() {
    let Ok(_bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let Some(ptyd_bin) = Workspace::find_process_daemon() else {
        eprintln!("skipping: pytty-ptyd binary not present");
        return;
    };
    let state = TempState::new("mig-relaunch");
    let ptyd_dir = state.dir.join("ptyd");
    std::fs::create_dir_all(&ptyd_dir).unwrap();
    // SAFETY: `TempState` holds the lock of the tests that use the environment.
    unsafe { std::env::set_var("XDG_STATE_HOME", &state.dir) };

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;

    // A full-screen program that sets its title, directory and modes one time.
    let script = r#"trap 'printf "\033[H\033[2JREPAINTED"' WINCH
        printf '\033]2;My title\007\033]7;file:///usr/share\007\033[?1049h\033[?2004hFIRST'
        while :; do sleep 0.1; done"#;
    let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    ws.enable_process_daemon_in(ptyd_bin.clone(), ptyd_dir.clone());
    let spawn = SpawnOptions {
        command: Some(vec!["/bin/bash".into(), "-c".into(), script.into()]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    wait_for_text(ws.session(pane).unwrap(), "FIRST", Duration::from_secs(5));
    ws.save_on_quit().unwrap();
    drop(ws);

    for launch in ["migration", "launch after it"] {
        let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
        ws.enable_process_daemon_in(ptyd_bin.clone(), ptyd_dir.clone());
        ws.enable_local_tyttyy();
        let opened = ws.restore_on_launch().unwrap();
        let pane = ws.focused_pane(opened[0]).unwrap();
        let session = ws.session(pane).unwrap();
        assert!(session.tyttyy_running_identity().is_some(), "{launch}");
        wait_for_text(session, "REPAINTED", Duration::from_secs(5));
        assert_eq!(session.title(), "My title", "{launch}");
        let cwd = session.cwd().map(|cwd| cwd.path);
        assert_eq!(cwd, Some(PathBuf::from("/usr/share")), "{launch}");
        assert!(ws.diagnostics(false).panes[0].alt_screen, "{launch}");
        ws.save_on_quit().unwrap();
    }
    unsafe { std::env::remove_var("XDG_STATE_HOME") };
}

#[test]
fn tyttyy_exposes_pids_and_preserves_restore_override() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };

    let state = TempState::new("restore-override");
    let session_dir = state.dir.join("session");
    std::fs::create_dir_all(&session_dir).unwrap();

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.restore.commands = true;
    cfg.restore.contents = false;

    let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));

    let spawn = SpawnOptions {
        host: Some("local".into()),
        command: Some(vec!["/bin/sh".into()]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    let shell_pid = ws.session(pane).unwrap().child_pid();
    assert!(shell_pid > 0, "tyttyy pane must report nonzero child_pid");

    // Start a foreground wrapper subshell that spawns `sleep` and records its PIDs.
    let fg_pid_file = state.dir.join("fg.pid");
    let child_pid_file = state.dir.join("child.pid");
    let start_cmd = format!(
        "sh -c 'echo $$ > {}; sleep 30 & c=$!; echo $c > {}; echo WRAPPED_READY; wait $c'\n",
        fg_pid_file.display(),
        child_pid_file.display()
    );
    assert!(
        ws.session(pane)
            .unwrap()
            .send_typed_bytes(start_cmd.as_bytes())
    );
    wait_for_text(
        ws.session(pane).unwrap(),
        "WRAPPED_READY",
        Duration::from_secs(5),
    );

    // Wait for foreground info to observe the running subshell.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut fg_pid = 0u32;
    while Instant::now() < deadline {
        let sess = ws.session(pane).unwrap();
        if let Some(fg) = sess.foreground_process()
            && fg.pid != 0
            && fg.pid != shell_pid
        {
            fg_pid = fg.pid;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        fg_pid > 0 && fg_pid != shell_pid,
        "expected fg_pid != shell_pid ({shell_pid}), got {fg_pid}"
    );

    // The echo of the command line has the text WRAPPED_READY too, so the file can come later.
    let deadline = Instant::now() + Duration::from_secs(5);
    let grandchild_pid: u32 = loop {
        let written = std::fs::read_to_string(&child_pid_file).unwrap_or_default();
        if let Ok(pid) = written.trim().parse() {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "no pid of the child: {written:?}"
        );
        thread::sleep(Duration::from_millis(25));
    };

    // Register a restore override owned by the grandchild PID (exercises process_is_descendant).
    let resume_cmd = vec!["my-agent".into(), "--resume".into(), "sess-42".into()];
    assert_eq!(
        ws.set_pane_restore_command(pane, Some(resume_cmd.clone()), Some(grandchild_pid)),
        Ok(true)
    );

    ws.save_session(&session_dir, false).unwrap();
    let toml_text = std::fs::read_to_string(session_dir.join("session.toml")).unwrap();
    assert!(
        toml_text.contains("command = [\"my-agent\", \"--resume\", \"sess-42\"]"),
        "restore override missing from session.toml:\n{toml_text}"
    );
    assert!(
        toml_text.contains("command_override = true"),
        "command_override flag missing from session.toml:\n{toml_text}"
    );
    let (_, tid) = ws.session(pane).unwrap().tyttyy_running_identity().unwrap();

    // Simulate a PyTTY restart / live re-attach to the same tyttyy session.
    drop(ws);
    let (mut ws2, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let wins = ws2.restore_session(&session_dir).unwrap();
    assert_eq!(wins.len(), 1);
    let restored_pane = ws2.focused_pane(wins[0]).unwrap();
    assert_eq!(
        ws2.pane_restore_command(restored_pane),
        Some((resume_cmd.as_slice(), Some(grandchild_pid))),
        "re-attach must preserve restore_override"
    );

    // Stop the foreground child so the override expires.
    let _ = unsafe { libc::kill(grandchild_pid as i32, libc::SIGKILL) };
    let _ = unsafe { libc::kill(fg_pid as i32, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        ws2.save_session(&session_dir, false).unwrap();
        let saved = std::fs::read_to_string(session_dir.join("session.toml")).unwrap();
        if !saved.contains("my-agent") {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let after_toml = std::fs::read_to_string(session_dir.join("session.toml")).unwrap();
    assert!(
        !after_toml.contains("my-agent"),
        "override should expire once its owning process exits:\n{after_toml}"
    );

    // Clean up holder session.
    let conn = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let _ = conn.kill(&tid, libc::SIGKILL);
    thread::sleep(Duration::from_millis(50));
    let _ = conn.forget(&tid);
}

#[test]
fn tyttyy_save_writes_snapshot_and_cold_reboot_restores_contents_command_and_title() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };

    let state = TempState::new("cold-reboot");
    let session_dir = state.dir.join("session");
    std::fs::create_dir_all(&session_dir).unwrap();

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.restore.commands = true;
    cfg.restore.contents = true;

    let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    let spawn = SpawnOptions {
        host: Some("local".into()),
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf 'BEFORE_REBOOT_MARKER\\n'; sleep 30".into(),
        ]),
        ..SpawnOptions::default()
    };
    let win = ws.open_window_with(None, &spawn).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    wait_for_text(
        ws.session(pane).unwrap(),
        "BEFORE_REBOOT_MARKER",
        Duration::from_secs(5),
    );
    assert_eq!(
        ws.set_pane_reported_title(pane, Some("Important Reboot Session".into())),
        Ok(true)
    );
    let (_, tid) = ws.session(pane).unwrap().tyttyy_running_identity().unwrap();

    ws.save_session(&session_dir, true).unwrap();
    let saved_toml = std::fs::read_to_string(session_dir.join("session.toml")).unwrap();
    assert!(
        saved_toml.contains("contents = \"pane-0.snapshot\""),
        "expected snapshot reference in session.toml:\n{saved_toml}"
    );
    assert!(
        session_dir.join("pane-0.snapshot").is_file(),
        "expected pane-0.snapshot to be written"
    );
    assert!(
        saved_toml.contains("reported_title = \"Important Reboot Session\""),
        "expected reported_title in session.toml:\n{saved_toml}"
    );

    // Simulate reboot: kill and forget the tyttyy holder session before restoring.
    drop(ws);
    let conn = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let _ = conn.kill(&tid, libc::SIGKILL);
    thread::sleep(Duration::from_millis(50));
    let _ = conn.forget(&tid);

    let (mut ws2, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let wins = ws2.restore_session(&session_dir).unwrap();
    assert_eq!(wins.len(), 1);
    let restored_pane = ws2.focused_pane(wins[0]).unwrap();
    let sess = ws2.session(restored_pane).unwrap();
    wait_for_text(sess, "BEFORE_REBOOT_MARKER", Duration::from_secs(5));
    assert_eq!(
        sess.reported_title().as_deref(),
        Some("Important Reboot Session")
    );
    assert_eq!(ws2.pane_title(restored_pane), "Important Reboot Session");
}

#[test]
fn tyttyy_reattach_preserves_alt_screen_size_and_resizes() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("alt-size");
    let restore_dir = state.dir.join("workspace");
    std::fs::create_dir_all(&restore_dir).unwrap();

    let line2 = format!("LINE2:{}", "A".repeat(109));
    let border = format!("BORDER:{}", "B".repeat(113));
    assert_eq!(line2.len(), 115);
    assert_eq!(border.len(), 120);

    let script = format!(
        "trap 'printf \"\\033[1;1HWINCH:%s\\033[K\" \"$(stty size)\"' WINCH; \
         read _go; \
         printf '\\033[?1049h\\033[2J\\033[2;1H{line2}\\033[42;1H{border}\\033[43;3HREADY_ALT'; \
         while :; do sleep 0.1; done"
    );

    let mut cfg = Config::default();
    cfg.restore.enabled = true;
    cfg.restore.processes = true;
    cfg.restore.contents = false;
    cfg.window.columns = 80;
    cfg.window.rows = 24;

    let (mut ws1, _) = Workspace::new(cfg.clone(), Arc::new(|_: Notify| {}));
    let spawn = SpawnOptions {
        host: Some("local".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), script]),
        ..SpawnOptions::default()
    };
    let win1 = ws1.open_window_with(None, &spawn).unwrap();
    let pane1 = ws1.focused_pane(win1).unwrap();
    let sess1 = ws1.session(pane1).unwrap();
    let (_host, sid) = sess1.tyttyy_identity().expect("expected tyttyy identity");

    sess1.resize(GridSize::new(120, 45)).unwrap();
    let probe = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let cur = probe
            .sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.id == sid)
            .map(|s| (s.size.cols, s.size.rows));
        if cur == Some((120, 45)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server did not resize to 120x45; last={cur:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // Trigger drawing after the PTY is confirmed at 120x45.
    sess1.write(b"\n");
    wait_for_text(sess1, "READY_ALT", Duration::from_secs(5));

    // Cleanly detach via save_session so the shell stays alive without SIGHUP.
    ws1.save_session(&restore_dir, false).unwrap();
    drop(ws1);

    // Restore using the deliberately smaller default window size (80x24).
    let (mut ws2, _) = Workspace::new(cfg, Arc::new(|_: Notify| {}));
    let opened = ws2.restore_session(&restore_dir).unwrap();
    assert_eq!(opened.len(), 1);
    let pane2 = ws2.focused_pane(opened[0]).unwrap();
    let s2 = ws2.session(pane2).unwrap();

    assert_eq!((s2.size().cols, s2.size().rows), (120, 45));
    assert_eq!((s2.pane_size().cols, s2.pane_size().rows), (120, 45));

    let text = s2.text(false).unwrap();
    assert!(
        text.contains(&line2),
        "expected unwrapped 115-char line2 immediately on attach; got:\n{text}"
    );
    assert!(
        text.contains(&border),
        "expected unwrapped 120-char border immediately on attach; got:\n{text}"
    );
    assert!(
        text.contains("READY_ALT"),
        "expected READY_ALT at row 43 immediately on attach; got:\n{text}"
    );

    // Resizing to the same logical size must keep the alt-screen intact.
    s2.resize(GridSize::new(120, 45)).unwrap();
    let text_same = s2.text(false).unwrap();
    assert!(text_same.contains(&line2));
    assert!(text_same.contains(&border));
    assert!(text_same.contains("READY_ALT"));

    // Subsequent resize must update the PTY and deliver SIGWINCH.
    s2.resize(GridSize::new(132, 50)).unwrap();
    wait_for_text(s2, "WINCH:50 132", Duration::from_secs(5));
}

#[test]
fn tyttyy_reconnect_restores_client_size_when_server_resized() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("reconn-size");
    let conn1 = TyttyyConnection::connect("local", vec![bin.clone(), "serve".into()]).unwrap();
    let cfg = SessionConfig {
        size: GridSize::new(110, 40),
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf 'RECONN_READY\\n'; sleep 30".into(),
        ],
        tyttyy: Some(conn1),
        ..SessionConfig::default()
    };
    let s1 = Session::spawn(cfg, Arc::new(|| {})).unwrap();
    wait_for_text(&s1, "RECONN_READY", Duration::from_secs(5));
    // Its view gives it the size.
    s1.resize(GridSize::new(110, 40)).unwrap();
    let (_host, sid) = s1.tyttyy_identity().expect("expected tyttyy identity");

    // Simulate another client shrinking the session on the server.
    let conn2 = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let other_pty = conn2.attach(&sid, Role::Writer, 0, false, false).unwrap();
    other_pty
        .master
        .resize(PtySize {
            cols: 80,
            rows: 24,
            cell_width: 0,
            cell_height: 0,
        })
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let cur = conn2
            .sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.id == sid)
            .map(|s| (s.size.cols, s.size.rows));
        if cur == Some((80, 24)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server did not shrink to 80x24; last={cur:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // Reconnect the first session; it should re-apply its own 110x40 size.
    s1.tyttyy_reconnect().unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let cur = conn2
            .sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.id == sid)
            .map(|s| (s.size.cols, s.size.rows));
        if cur == Some((110, 40)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "reconnect did not restore 110x40; last={cur:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn input_after_a_pause_takes_the_size_back_from_another_client() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("input-size");
    let serve = || TyttyyConnection::connect("local", vec![bin.clone(), "serve".into()]).unwrap();
    let cfg = SessionConfig {
        size: GridSize::new(110, 40),
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf '\\033[?1000h'; echo SIZE_READY; while read -r l; do echo \"GOT:$l:$(stty size)\"; done".into(),
        ],
        tyttyy: Some(serve()),
        ..SessionConfig::default()
    };
    let desktop = Session::spawn(cfg, Arc::new(|| {})).unwrap();
    wait_for_text(&desktop, "SIZE_READY", Duration::from_secs(5));
    desktop.resize(GridSize::new(110, 40)).unwrap();
    desktop.focus(true);
    let (_host, sid) = desktop.tyttyy_identity().expect("expected tyttyy identity");

    let phone = serve();
    let pty = phone.attach(&sid, Role::Writer, 0, false, false).unwrap();
    let take = |rows| {
        let size = PtySize {
            cols: 50,
            rows,
            cell_width: 0,
            cell_height: 0,
        };
        pty.master.resize(size).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !phone
            .sessions()
            .unwrap()
            .iter()
            .any(|s| s.id == sid && s.size == size)
        {
            assert!(Instant::now() < deadline, "the phone did not get its size");
            thread::sleep(Duration::from_millis(25));
        }
    };

    take(20);
    thread::sleep(Duration::from_millis(1100));
    desktop.write(b"one\n");
    wait_for_text(&desktop, "GOT:one:40 110", Duration::from_secs(5));

    // A click for the program is input too, and is sent with the terminal locked.
    take(22);
    thread::sleep(Duration::from_millis(1100));
    let click = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::Left),
        mods: Mods::empty(),
        x: 1.0,
        y: 1.0,
    };
    desktop.mouse(&click).unwrap();
    desktop.write(b"click\n");
    wait_for_text(&desktop, "click:40 110", Duration::from_secs(5));

    // Input that goes on leaves the size.
    take(21);
    desktop.write(b"two\n");
    wait_for_text(&desktop, "GOT:two:21 50", Duration::from_secs(5));
    // Input after a pause takes it also without the focus, such as a scroll in a window behind.
    desktop.focus(false);
    thread::sleep(Duration::from_millis(1100));
    desktop.write(b"three\n");
    wait_for_text(&desktop, "GOT:three:40 110", Duration::from_secs(5));
}

/// A program that writes what it gets to a file, and asks for the cursor, the kind of the
/// terminal and the background color each time that there is a file `ask`.
struct Asker(PathBuf);

impl Asker {
    fn command(&self) -> Vec<String> {
        let script = format!(
            "cd {}; stty raw -echo; exec 3<&0; cat <&3 >got & printf 'ready\\033[?1004h'; n=0
             while :; do rm ask 2>/dev/null && n=$((n+1)) &&
                 printf '\\033[6n\\033[c\\033]11;?\\033\\\\asked%d ' $n; sleep 0.02; done",
            self.0.display()
        );
        vec!["/bin/sh".into(), "-c".into(), script]
    }

    fn got(&self) -> String {
        std::fs::read_to_string(self.0.join("got")).unwrap()
    }

    /// What the program gets after question `n`, once `sessions` have seen it and answered.
    fn ask(&self, n: usize, sessions: &[&Session]) -> String {
        std::fs::write(self.0.join("got"), "").unwrap();
        std::fs::write(self.0.join("ask"), "").unwrap();
        for session in sessions {
            wait_for_text(session, &format!("asked{n}"), Duration::from_secs(5));
        }
        thread::sleep(Duration::from_millis(400));
        self.got().replace('\0', "")
    }
}

/// How many cursor reports, kinds of terminal and colors are in `got`, and the first color.
fn answers(got: &str) -> ([usize; 3], Option<&str>) {
    let count = |text: &str| got.matches(text).count();
    let cursors = (got.split("\x1b["))
        .filter(|part| {
            let digits = part.split('R').next().unwrap_or_default();
            part.contains('R') && digits.bytes().all(|b| b.is_ascii_digit() || b == b';')
        })
        .count();
    let color = got.split("]11;rgb:").nth(1).map(|rest| &rest[..14]);
    ([cursors, count("\x1b[?"), count("]11;rgb:")], color)
}

struct Client {
    session: Session,
    pid: PathBuf,
}

impl Client {
    /// Its connection breaks, and the program runs on.
    fn leave(self) {
        let pid = std::fs::read_to_string(&self.pid).unwrap();
        unsafe { libc::kill(pid.trim().parse().unwrap(), libc::SIGKILL) };
        thread::sleep(Duration::from_millis(500));
    }
}

impl std::ops::Deref for Client {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.session
    }
}

fn asked_session(front: &str, asker: &Asker, id: Option<&str>, background: u8) -> Client {
    let pid = asker.0.join(format!("pid-{background}"));
    let serve = format!("echo $$ >{}; exec {front} serve", pid.display());
    let transport = vec!["/bin/sh".into(), "-c".into(), serve];
    let conn = TyttyyConnection::connect("local", transport).unwrap();
    let mut config = SessionConfig {
        size: GridSize::new(80, 24),
        command: asker.command(),
        tyttyy: Some(conn),
        tyttyy_session: id.map(str::to_owned),
        ..SessionConfig::default()
    };
    (config.theme.background.r, config.theme.background.g) = (background, 0);
    config.theme.background.b = 0;
    let session = Session::spawn(config, Arc::new(|| {})).unwrap();
    wait_for_text(&session, "ready", Duration::from_secs(5));
    if id.is_none() {
        // A size makes a client the active one: the later ones get that only from their input.
        session.resize(GridSize::new(80, 24)).unwrap();
    }
    Client { session, pid }
}

#[test]
fn a_program_with_two_clients_gets_one_answer() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("answer");
    let asker = Asker(state.dir.clone());
    let one = asked_session(&bin, &asker, None, 0x11);
    let (_, id) = one.tyttyy_identity().unwrap();
    let two = asked_session(&bin, &asker, Some(&id), 0x22);
    const ONE: ([usize; 3], Option<&str>) = ([1; 3], Some("1111/0000/0000"));
    const TWO: ([usize; 3], Option<&str>) = ([1; 3], Some("2222/0000/0000"));

    one.write(b"typed");
    assert_eq!(answers(&asker.ask(1, &[&one, &two])), ONE);
    two.write(b"typed");
    assert_eq!(answers(&asker.ask(2, &[&one, &two])), TWO);
    // The view that the user goes to reports the focus and answers from then on.
    std::fs::write(state.dir.join("got"), "").unwrap();
    one.focus(true);
    two.focus(false);
    thread::sleep(Duration::from_millis(300));
    // The other one can say first that it lost the focus, but not after this.
    assert!(asker.got().ends_with("\x1b[I"), "{:?}", asker.got());
    assert_eq!(answers(&asker.ask(3, &[&one, &two])), ONE);
    // The active one goes away, and comes back while the user is at the other.
    one.leave();
    assert_eq!(answers(&asker.ask(4, &[&two])), TWO);
    let one = asked_session(&bin, &asker, Some(&id), 0x11);
    two.write(b"typed");
    assert_eq!(answers(&asker.ask(5, &[&one, &two])), TWO);
}

/// Sessions of a holder before 1.4 get all answers, as before. A client of an old server
/// works too.
#[test]
fn answers_with_an_old_tyttyy() {
    let (Ok(bin), Ok(old)) = (find_tyttyy_bin(), std::env::var("PYTTY_TYTTYY_OLD")) else {
        eprintln!("skipping: PYTTY_TYTTYY_OLD is not set");
        return;
    };
    let state = TempState::new("answer-old");
    let asker = Asker(state.dir.clone());
    let one = asked_session(&old, &asker, None, 0x11);
    let (_, id) = one.tyttyy_identity().unwrap();
    assert_eq!(answers(&asker.ask(1, &[&one])).0, [1; 3]);
    let two = asked_session(&bin, &asker, Some(&id), 0x22);
    assert_eq!(answers(&asker.ask(2, &[&one, &two])).0, [2; 3]);
    one.leave();
    assert_eq!(answers(&asker.ask(3, &[&two])).0, [1; 3]);
    two.leave();
    drop(state);

    let state = TempState::new("answer-new");
    let asker = Asker(state.dir.clone());
    let two = asked_session(&bin, &asker, None, 0x22);
    let (_, id) = two.tyttyy_identity().unwrap();
    let one = asked_session(&old, &asker, Some(&id), 0x11);
    let (all, _) = answers(&asker.ask(1, &[&one, &two]));
    assert!(all.iter().all(|n| (1..=2).contains(n)), "{all:?}");
    one.leave();
    assert_eq!(answers(&asker.ask(2, &[&two])).0, [1; 3]);
}

/// A stand-in for ssh: `tyttyy serve` while the file `up` exists, and a broken connection
/// otherwise. Removing `up` and killing the server is a lost network.
struct Network {
    up: PathBuf,
    pids: PathBuf,
}

impl Network {
    fn new(state: &TempState) -> Self {
        Self {
            up: state.dir.join("network-up"),
            pids: state.dir.join("network-pids"),
        }
    }

    fn config(&self, bin: &str) -> Config {
        let (up, pids) = (self.up.display(), self.pids.display());
        // As with ssh, the sessions do not hold the pipes of the transport.
        let script = format!(
            "test -e {up} || exit 255; echo $$ >> {pids}
             sh -c 'echo $$ >> {pids}; exec {bin} serve' | sh -c 'echo $$ >> {pids}; exec cat'"
        );
        let mut config = Config::default();
        config.restore.processes = false;
        config.hosts.push(HostConfig {
            name: "far".into(),
            move_command: None,
            transport: Some(vec!["/bin/sh".into(), "-c".into(), script]),
            udp: false,
            predictive_echo_ms: 50,
        });
        config
    }

    fn connect(&self) {
        std::fs::write(&self.up, "").unwrap();
    }

    fn lose(&self) {
        std::fs::remove_file(&self.up).unwrap();
        for pid in std::fs::read_to_string(&self.pids).unwrap().lines() {
            unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
        }
        std::fs::remove_file(&self.pids).unwrap();
    }
}

fn cat_on(host: &str) -> SpawnOptions {
    SpawnOptions {
        host: Some(host.into()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), "cat".into()]),
        ..SpawnOptions::default()
    }
}

#[test]
fn a_remote_pane_continues_after_a_lost_network_with_what_was_typed() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("lost");
    let network = Network::new(&state);
    network.connect();
    let (mut ws, _) = Workspace::new(network.config(&bin), Arc::new(|_: Notify| {}));
    let win = ws.open_window_with(None, &cat_on("far")).unwrap();
    let session = ws.session(ws.focused_pane(win).unwrap()).unwrap();
    assert!(session.send_typed_bytes(b"before\r"));
    wait_for_text(session, "before", Duration::from_secs(5));

    network.lose();
    thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    assert!(session.send_typed_bytes(b"while-away\r"));
    session.foreground_process();
    assert!(start.elapsed() < Duration::from_millis(500), "the UI waits");

    network.connect();
    wait_for_text(session, "while-away", Duration::from_secs(10));
    assert!(session.send_typed_bytes(b"after\r"));
    let text = wait_for_text(session, "after", Duration::from_secs(5));
    assert!(text.contains("before"), "{text}");
}

/// Two devices show the same session. A result that the user sees on one of them ends on the
/// other one too: at once, and when the other one had no network at that moment.
#[test]
fn a_result_seen_on_one_device_ends_on_the_other() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("devices");
    let network = Network::new(&state);
    network.connect();
    let (mut far, _) = Workspace::new(network.config(&bin), Arc::new(|_: Notify| {}));
    // Each line that comes in is a new result.
    let script = "stty -echo; echo ready
        while read -r line; do printf '\\033]7501;state=done:app=claude\\007%s\\n' \"$line\"; done";
    let options = SpawnOptions {
        host: Some("far".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
        ..SpawnOptions::default()
    };
    let win = far.open_window_with(None, &options).unwrap();
    let far = far.session(far.focused_pane(win).unwrap()).unwrap();
    wait_for_text(far, "ready", Duration::from_secs(5));
    let (_, id) = far.tyttyy_identity().unwrap();

    let conn = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let config = SessionConfig {
        size: GridSize::new(80, 24),
        tyttyy: Some(conn),
        tyttyy_session: Some(id),
        ..SessionConfig::default()
    };
    let near = Session::spawn(config, Arc::new(|| {})).unwrap();
    wait_for_text(&near, "ready", Duration::from_secs(5));

    let wait_for_done = |session: &Session, want: bool, step: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let records = session.status().records;
            if records.iter().any(|r| r.state == ProgramState::Done) == want {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{step}: want {want}, got {records:?}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    };
    near.write(b"one\n");
    wait_for_done(&near, true, "new here");
    wait_for_done(far, true, "new there");
    // The key is no full line: the program does not answer it.
    assert!(near.send_typed_bytes(b"t"));
    wait_for_done(&near, false, "seen here");
    wait_for_done(far, false, "seen there");

    near.write(b"wo\n");
    wait_for_done(&near, true, "second here");
    wait_for_done(far, true, "second there");
    network.lose();
    thread::sleep(Duration::from_millis(300));
    assert!(near.send_typed_bytes(b"t"));
    wait_for_done(&near, false, "seen while away");
    wait_for_done(far, true, "away");
    network.connect();
    wait_for_done(far, false, "back");

    // A new result comes to both.
    near.write(b"hree\n");
    wait_for_done(&near, true, "third here");
    wait_for_done(far, true, "third there");
    thread::sleep(Duration::from_millis(300));
    wait_for_done(far, true, "third stays");
}

#[test]
fn restored_remote_panes_wait_for_the_network() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("later");
    let network = Network::new(&state);
    network.connect();
    let mut config = network.config(&bin);
    config.restore.processes = true;
    let saved = state.dir.join("workspace");
    std::fs::create_dir_all(&saved).unwrap();
    {
        let (mut ws, _) = Workspace::new(config.clone(), Arc::new(|_: Notify| {}));
        let win = ws.open_window_with(None, &cat_on("far")).unwrap();
        let session = ws.session(ws.focused_pane(win).unwrap()).unwrap();
        assert!(session.send_typed_bytes(b"kept\r"));
        wait_for_text(session, "kept", Duration::from_secs(5));
        ws.save_session(&saved, false).unwrap();
    }
    network.lose();

    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    let start = Instant::now();
    let windows = ws.restore_session(&saved).unwrap();
    assert!(start.elapsed() < Duration::from_secs(1), "the start waits");
    let session = ws.session(ws.focused_pane(windows[0]).unwrap()).unwrap();
    wait_for_text(session, "Connecting to far", Duration::from_secs(2));
    network.connect();
    wait_for_text(session, "kept", Duration::from_secs(10));
}

#[test]
fn an_ended_remote_pane_does_not_come_back_as_a_local_shell() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("ended-far");
    let network = Network::new(&state);
    network.connect();
    let mut config = network.config(&bin);
    config.restore.processes = true;
    config.terminal.close_on_exit = false;
    let saved = state.dir.join("workspace");
    std::fs::create_dir_all(&saved).unwrap();
    let was = {
        let (mut ws, _) = Workspace::new(config.clone(), Arc::new(|_: Notify| {}));
        let win = ws.open_window_with(None, &cat_on("far")).unwrap();
        let session = ws.session(ws.focused_pane(win).unwrap()).unwrap();
        let was = session.tyttyy_identity().unwrap();
        assert!(session.send_typed_bytes(b"\x04"));
        let start = Instant::now();
        while session.exit_status().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "cat runs on");
            thread::sleep(Duration::from_millis(20));
        }
        ws.save_session(&saved, false).unwrap();
        was
    };

    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    let windows = ws.restore_session(&saved).unwrap();
    let session = ws.session(ws.focused_pane(windows[0]).unwrap()).unwrap();
    assert_eq!(session.tyttyy_identity(), Some(was));
    let start = Instant::now();
    while session.exit_status().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "it did not end");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The machine of the program of `pane`; `None` is this computer.
fn machine_of(ws: &Workspace, pane: pytty_core::PaneId) -> Option<String> {
    let identity = ws.session(pane).unwrap().tyttyy_running_identity();
    identity.map(|(host, _)| host).filter(|h| h != "local")
}

/// `(machine, number, tabs, on screen)` of each space of `window`.
fn spaces_of(
    ws: &Workspace,
    window: pytty_core::WindowId,
) -> Vec<(Option<String>, usize, usize, bool)> {
    let all = ws.spaces(window).unwrap();
    let spaces = all.spaces.iter().enumerate();
    spaces
        .map(|(at, space)| {
            let on_screen = at == all.active_space;
            (
                space.machine.clone(),
                space.number,
                space.tabs.len(),
                on_screen,
            )
        })
        .collect()
}

/// A workspace of a frontend that shows spaces and machines.
fn workspace_with_machines(config: Config) -> Workspace {
    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    ws.set_shows_spaces(true);
    ws.set_shows_machines(true);
    ws
}

fn wait_for_link(ws: &mut Workspace, window: pytty_core::WindowId, link: MachineLink) {
    let start = Instant::now();
    while ws.machines(window)[1].link != link {
        assert!(start.elapsed() < Duration::from_secs(10), "no {link:?}");
        thread::sleep(Duration::from_millis(20));
        ws.poll_events();
    }
}

/// An app that cannot start programs has a virtual machine in place of this computer.
#[test]
fn a_machine_of_the_config_takes_the_place_of_this_computer() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("own");
    let network = Network::new(&state);
    network.connect();
    let config = network.config(&bin);
    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    ws.set_shows_spaces(true);
    ws.set_own_machine(Some(OwnMachine {
        host: "far".to_owned(),
        name: "phone".to_owned(),
    }));
    ws.set_shows_machines(true);
    let rows = |ws: &Workspace, window| -> Vec<(Option<String>, String, bool)> {
        let rows = ws.machines(window).into_iter();
        rows.map(|row| (row.machine, row.name, row.active))
            .collect()
    };
    let far = Some("far".to_owned());
    // Also without a window: the user picks a machine first.
    let none = pytty_core::WindowId::from_raw(0);
    let phone = |active| vec![(far.clone(), "phone".to_owned(), active)];
    assert_eq!(rows(&ws, none), phone(false));
    let spawn = SpawnOptions {
        host: far.clone(),
        ..SpawnOptions::default()
    };
    let window = ws.open_window_with(None, &spawn).unwrap();
    assert_eq!(rows(&ws, window), phone(true));
}

#[test]
fn each_machine_has_its_own_spaces() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("machine");
    let network = Network::new(&state);
    network.connect();
    let mut config = network.config(&bin);
    config.window.confirm_close = false;
    config.window.undo_close_seconds = 0;
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "cat".into()];
    let far = Some("far".to_owned());
    let mut ws = workspace_with_machines(config);
    let win = ws.open_window(None).unwrap();
    let here = ws.focused_pane(win).unwrap();
    assert_eq!(machine_of(&ws, here), None);
    assert!(ws.sidebar_shown(win), "the machines need the sidebar");
    wait_for_link(&mut ws, win, MachineLink::Connected);
    let names = |ws: &Workspace| -> Vec<(Option<String>, bool)> {
        let rows = ws.machines(win).into_iter();
        rows.map(|row| (row.machine, row.active)).collect()
    };
    assert_eq!(names(&ws), [(None, true), (far.clone(), false)]);

    // The first look at a machine makes a space with a tab there.
    assert!(ws.select_machine(win, Some("far")).unwrap());
    let there = ws.focused_pane(win).unwrap();
    assert_eq!(machine_of(&ws, there), far);
    assert_eq!(names(&ws), [(None, false), (far.clone(), true)]);
    assert_eq!(
        spaces_of(&ws, win),
        [(None, 1, 1, false), (far.clone(), 1, 1, true)]
    );

    // New tabs, splits, spaces and windows stay on the machine on screen.
    for action in [
        Action::NewTab,
        Action::Split(Direction::Right),
        Action::NewSpace,
    ] {
        let pane = ws.focused_pane(win).unwrap();
        assert!(ws.perform(action, pane).unwrap());
        let pane = ws.focused_pane(win).unwrap();
        assert_eq!(machine_of(&ws, pane), far, "{action}");
    }
    let expected = [
        (None, 1, 1, false),
        (far.clone(), 1, 2, false),
        (far.clone(), 2, 1, true),
    ];
    assert_eq!(spaces_of(&ws, win), expected);
    let pane = ws.focused_pane(win).unwrap();
    assert!(ws.perform(Action::NewWindow, pane).unwrap());
    let other = *ws.windows().last().unwrap();
    assert_eq!(spaces_of(&ws, other), [(far.clone(), 1, 1, true)]);
    ws.close_pane(ws.focused_pane(other).unwrap());

    // The numbers are those of the machine on screen, and next_space stays there.
    assert!(ws.perform(Action::SelectSpace(1), pane).unwrap());
    assert!(spaces_of(&ws, win)[1].3);
    let why = |ws: &Workspace, action| ws.action_info(action, pane).unavailable;
    assert_eq!(
        why(&ws, Action::SelectSpace(3)),
        Some(Unavailable::FewerSpaces(3))
    );
    for _ in 0..2 {
        assert!(ws.perform(Action::NextSpace, pane).unwrap());
        assert_eq!(spaces_of(&ws, win)[0], (None, 1, 1, false));
    }
    assert!(ws.perform(Action::NextSpace, pane).unwrap());

    // A move to another space keeps the machine.
    let all = ws.spaces(win).unwrap();
    let tab = all.spaces[1].tabs[0].id;
    let local = all.spaces[0].id;
    assert_eq!(
        ws.move_tab_to_space_unavailable(tab, local),
        Some(Unavailable::OtherMachine)
    );
    assert!(!ws.move_tab_to_space(tab, local));

    // Each machine comes back with the space that showed last, also through a pane.
    assert!(ws.perform(Action::NextMachine, pane).unwrap());
    assert!(spaces_of(&ws, win)[0].3);
    assert!(ws.perform(Action::PreviousMachine, here).unwrap());
    assert!(spaces_of(&ws, win)[2].3);
    assert!(ws.focus_pane(here));
    assert_eq!(names(&ws), [(None, true), (far.clone(), false)]);

    // `pytty new-tab --host far`, and a command of this computer from the other machine.
    let on = |host: Option<&str>, command: Option<&str>| SpawnOptions {
        host: host.map(str::to_owned),
        command: command.map(|c| vec!["/bin/sh".into(), "-c".into(), c.into()]),
        ..SpawnOptions::default()
    };
    ws.new_tab(here, None, &on(Some("far"), None)).unwrap();
    assert_eq!(spaces_of(&ws, win)[2], (far.clone(), 2, 2, true));
    let pane = ws.focused_pane(win).unwrap();
    ws.new_tab(pane, None, &on(None, Some("cat"))).unwrap();
    assert_eq!(spaces_of(&ws, win)[0], (None, 1, 2, true));
    let local_pane = ws.focused_pane(win).unwrap();
    assert_eq!(machine_of(&ws, local_pane), None);
    let wrong = ws.new_tab(here, Some(local), &on(Some("far"), None));
    assert!(wrong.is_err(), "the space is on this computer");

    // The last space of a machine closes: its row stays.
    for space in ws.spaces(win).unwrap().spaces.into_iter().skip(1) {
        let pane = ws.space_pane(space.id).unwrap();
        ws.perform(Action::CloseSpace, pane).unwrap();
    }
    assert_eq!(spaces_of(&ws, win), [(None, 1, 2, true)]);
    assert_eq!(names(&ws), [(None, true), (far, false)]);
}

/// Polls until the move of a tab ends, and gives its result.
fn wait_for_move(ws: &mut Workspace) -> TabMoveState {
    let start = Instant::now();
    loop {
        for event in ws.poll_events() {
            match event {
                WorkspaceEvent::TabMove { state, .. } if state != TabMoveState::Started => {
                    return state;
                }
                _ => {}
            }
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no result");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The user names and the numbers of tabs of the spaces, with their machine.
fn named_spaces(
    ws: &Workspace,
    win: pytty_core::WindowId,
) -> Vec<(Option<String>, Option<String>, usize)> {
    let spaces = ws.spaces(win).unwrap().spaces.into_iter();
    spaces
        .map(|s| (s.machine, s.custom_name, s.tabs.len()))
        .collect()
}

#[test]
fn a_tab_moves_to_another_machine_and_back() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("move");
    let network = Network::new(&state);
    network.connect();
    let mut config = network.config(&bin);
    config.window.confirm_close = false;
    config.window.undo_close_seconds = 0;
    config.terminal.command = vec!["/bin/sh".into()];
    // The move command ends the program and continues it with the name of the target.
    let script = state.dir.join("move");
    let asked = state.dir.join("asked");
    std::fs::write(
        &script,
        format!(
            r#"question=$(cat); echo "$question" >> {asked}
to=$(echo "$question" | sed 's/.*"to":\("[a-z]*"\|null\).*/\1/; s/"//g')
for pid in $(echo "$question" | grep -o '"pid":[0-9]*' | cut -d: -f2); do kill -9 $pid; done
if [ -e {fail} ]; then
  echo '{{"panes":[{{"back":["/bin/sh","-c","echo CONTINUES-HERE; cat"]}}]}}'
  echo 'the disk is full' >&2; exit 1
fi
echo '{{"panes":[{{"cwd":"/tmp","command":["/bin/sh","-c","echo MOVED-TO-'$to' $PWD; cat"]}}]}}'
"#,
            asked = asked.display(),
            fail = state.dir.join("fail").display(),
        ),
    )
    .unwrap();
    let command = vec!["/bin/sh".to_owned(), script.display().to_string()];
    let program = SpawnOptions {
        command: Some(vec!["/bin/sh".into(), "-c".into(), "cat".into()]),
        ..SpawnOptions::default()
    };
    // A window with a shell in its first space, and a program in the space `active`.
    let open = |config: Config| {
        let mut ws = workspace_with_machines(config);
        let win = ws.open_window(None).unwrap();
        wait_for_link(&mut ws, win, MachineLink::Connected);
        let first = ws.focused_pane(win).unwrap();
        let here = ws.new_space(first, &program, Some("active".into()));
        (ws, win, first, here.unwrap().unwrap())
    };
    let far = Some("far".to_owned());
    let named = |machine: &Option<String>, tabs| (machine.clone(), Some("active".to_owned()), tabs);

    // A program needs the move command; a shell does not.
    let (mut ws, win, first, here) = open(config.clone());
    let why = |ws: &Workspace, tab, machine| ws.move_tab_to_machine_unavailable(tab, win, machine);
    let needs = Some(Unavailable::NoMoveCommand);
    assert_eq!(why(&ws, here.tab, Some("far")), needs);
    assert_eq!(why(&ws, here.tab, None), Some(Unavailable::SameMachine));
    assert!(!ws.move_tab_to_machine(here.tab, win, Some("far"), None));
    let shell = ws.tab_showing(first).unwrap();
    assert!(ws.move_tab_to_machine(shell, win, Some("far"), None));
    let result = wait_for_move(&mut ws);
    assert!(matches!(result, TabMoveState::Done { .. }), "{result:?}");
    let unnamed = (far.clone(), None, 1);
    assert_eq!(named_spaces(&ws, win), [named(&None, 1), unnamed]);
    drop(ws);
    config.hosts[0].move_command = Some(command);
    let (mut ws, win, first, here) = open(config);
    let why = |ws: &Workspace, tab, machine| ws.move_tab_to_machine_unavailable(tab, win, machine);

    // A failure continues the program here.
    std::fs::write(state.dir.join("fail"), "").unwrap();
    assert!(ws.move_tab_to_machine(here.tab, win, Some("far"), None));
    assert_eq!(why(&ws, here.tab, Some("far")), Some(Unavailable::Moving));
    let failed = TabMoveState::Failed("the disk is full".into());
    assert_eq!(wait_for_move(&mut ws), failed);
    let pane = ws.space_pane(here.space).unwrap();
    let text = |ws: &Workspace, pane| ws.session_handle(pane).unwrap();
    wait_for_text(&text(&ws, pane), "CONTINUES-HERE", Duration::from_secs(5));
    assert_eq!(named_spaces(&ws, win)[1..], [named(&None, 1)]);
    std::fs::remove_file(state.dir.join("fail")).unwrap();

    // The tab goes to a new space with the name of its space, and the screen stays.
    ws.focus_pane(first);
    assert!(ws.move_tab_to_machine(here.tab, win, Some("far"), None));
    let TabMoveState::Done { space } = wait_for_move(&mut ws) else {
        panic!("the move failed");
    };
    assert_eq!(named_spaces(&ws, win)[1..], [named(&far, 1)]);
    assert_eq!(ws.focused_pane(win), Some(first));
    let there = ws.space_pane(space).unwrap();
    assert_eq!(machine_of(&ws, there), far);
    wait_for_text(
        &text(&ws, there),
        "MOVED-TO-far /tmp",
        Duration::from_secs(5),
    );

    // The next one finds the space by its name, and a space that the user chose wins.
    let next = ws.new_space(first, &program, Some("Active".into()));
    let next = next.unwrap().unwrap();
    assert!(ws.move_tab_to_machine(next.tab, win, Some("far"), None));
    assert_eq!(wait_for_move(&mut ws), TabMoveState::Done { space });
    assert_eq!(named_spaces(&ws, win)[1..], [named(&far, 2)]);
    let home = ws.space_showing(first).unwrap();
    let tab = ws.tab_showing(there).unwrap();
    assert!(ws.move_tab_to_machine(tab, win, None, Some(home)));
    assert_eq!(wait_for_move(&mut ws), TabMoveState::Done { space: home });
    assert_eq!(named_spaces(&ws, win), [(None, None, 2), named(&far, 1)]);
    let back = ws.spaces(win).unwrap().spaces[0].active_tab;
    assert_eq!(back, 1, "the moved tab is the active one of its space");
    let back = ws.space_pane(home).unwrap();
    assert_eq!(machine_of(&ws, back), None);
    wait_for_text(
        &text(&ws, back),
        "MOVED-TO-null /tmp",
        Duration::from_secs(5),
    );
    let asked = std::fs::read_to_string(asked).unwrap();
    assert!(asked.contains(r#""from":"far","to":null"#), "{asked}");
}

#[test]
fn a_machine_that_does_not_answer_gets_no_tab_of_this_computer() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("offline");
    let network = Network::new(&state);
    network.connect();
    let mut config = network.config(&bin);
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "cat".into()];
    let mut ws = workspace_with_machines(config);
    let win = ws.open_window(None).unwrap();
    wait_for_link(&mut ws, win, MachineLink::Connected);
    network.lose();
    wait_for_link(&mut ws, win, MachineLink::Offline);

    ws.poll_events();
    let revision = ws.spaces_revision();
    let start = Instant::now();
    assert!(ws.select_machine(win, Some("far")).is_err());
    assert!(start.elapsed() < Duration::from_secs(1), "the UI waits");
    let unreachable = WorkspaceEvent::MachineUnreachable {
        window: win,
        machine: "far".into(),
    };
    assert!(ws.poll_events().contains(&unreachable));
    assert_eq!(spaces_of(&ws, win), [(None, 1, 1, true)]);

    // It comes back by itself, with no pane that needs it.
    network.connect();
    wait_for_link(&mut ws, win, MachineLink::Connected);
    assert_ne!(ws.spaces_revision(), revision, "the sidebar reads the list");
    assert!(ws.select_machine(win, Some("far")).unwrap());
}

#[test]
fn a_restore_brings_the_spaces_of_each_machine_back() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("machine-restore");
    let network = Network::new(&state);
    network.connect();
    let mut config = network.config(&bin);
    config.restore.processes = true;
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "cat".into()];
    let saved = state.dir.join("workspace");
    std::fs::create_dir_all(&saved).unwrap();
    let expected = [(None, 1, 1, false), (Some("far".to_owned()), 1, 1, true)];
    {
        let mut ws = workspace_with_machines(config.clone());
        let win = ws.open_window(None).unwrap();
        wait_for_link(&mut ws, win, MachineLink::Connected);
        ws.select_machine(win, Some("far")).unwrap();
        assert_eq!(spaces_of(&ws, win), expected);
        ws.save_session(&saved, false).unwrap();
    }
    let mut ws = workspace_with_machines(config);
    let windows = ws.restore_session(&saved).unwrap();
    assert_eq!(spaces_of(&ws, windows[0]), expected);
}

/// By hand, against a real machine: `PYTTY_TEST_TRANSPORT="koppi connect main"`. It ends the
/// transport in the middle, as a lost network does.
#[test]
fn a_real_machine_continues_after_its_transport_ends() {
    let Ok(transport) = std::env::var("PYTTY_TEST_TRANSPORT") else {
        eprintln!("skipping: PYTTY_TEST_TRANSPORT is not set");
        return;
    };
    let pid = std::env::temp_dir().join(format!("pytty-transport-{}", std::process::id()));
    let script = format!("echo $$ > {}; exec {transport}", pid.display());
    let mut config = Config::default();
    config.restore.processes = false;
    config.hosts.push(HostConfig {
        name: "real".into(),
        move_command: None,
        transport: Some(vec!["/bin/sh".into(), "-c".into(), script]),
        ..HostConfig::default()
    });
    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    let real = SpawnOptions {
        host: Some("real".into()),
        ..SpawnOptions::default()
    };
    let start = Instant::now();
    let win = ws.open_window_with(None, &real).unwrap();
    eprintln!("first tab: {:?}", start.elapsed());
    let session = ws.session(ws.focused_pane(win).unwrap()).unwrap();
    assert_eq!(session.tyttyy_identity().unwrap().0, "real");
    assert!(session.send_typed_bytes(b"echo on-$(hostname)-$((40+2))\r"));
    let text = wait_for_text(session, "-42", Duration::from_secs(15));
    eprintln!("{}", text.trim());

    let old = std::fs::read_to_string(&pid).unwrap();
    unsafe { libc::kill(old.trim().parse().unwrap(), libc::SIGKILL) };
    thread::sleep(Duration::from_millis(100));
    let start = Instant::now();
    assert!(session.send_typed_bytes(b"echo again-$((50+5))\r"));
    wait_for_text(session, "again-55", Duration::from_secs(20));
    eprintln!("back after {:?}", start.elapsed());

    let start = Instant::now();
    let second = ws.open_window_with(None, &real).unwrap();
    eprintln!("second tab: {:?}", start.elapsed());
    for win in [win, second] {
        let session = ws.session(ws.focused_pane(win).unwrap()).unwrap();
        assert!(session.send_typed_bytes(b"exit\r"));
    }
    thread::sleep(Duration::from_secs(1));
}

/// The text to paste, or the reason why there is none.
fn wait_for_files(ws: &mut Workspace) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        for event in ws.poll_events() {
            match event {
                WorkspaceEvent::FilesReady { text, confirm, .. } => {
                    assert!(!confirm, "{text}");
                    return Ok(text);
                }
                WorkspaceEvent::FilesFailed { error, .. } => return Err(error),
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("no answer to send_files");
}

#[test]
fn an_image_and_files_go_to_the_machine_of_the_pane() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("files");
    let there = state.dir.join("there");
    let mut config = Config::default();
    config.restore.processes = false;
    config.hosts.push(HostConfig {
        name: "far".into(),
        move_command: None,
        transport: Some(vec![
            "/usr/bin/env".into(),
            format!("XDG_STATE_HOME={}", there.display()),
            bin,
            "serve".into(),
        ]),
        udp: false,
        predictive_echo_ms: 50,
    });
    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    let win = ws.open_window_with(None, &cat_on("far")).unwrap();
    let pane = ws.focused_pane(win).unwrap();

    // Each byte value, more than one block, and a size that needs padding.
    let image: Vec<u8> = (0..700_001u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let file = |name: &str, data: &[u8]| FileToSend::Data {
        name: name.into(),
        data: data.to_vec(),
    };
    assert!(ws.send_files(pane, vec![file("image.png", &image)]));
    let text = wait_for_files(&mut ws).unwrap();
    let path = PathBuf::from(text.trim_end().trim_matches('\''));
    assert!(path.starts_with(there.join("pytty/pasted")), "{text}");
    assert!(std::fs::read(&path).unwrap() == image, "other bytes");
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "others can read it");

    let here = state.dir.join("-a file @2.txt");
    std::fs::write(&here, "").unwrap();
    assert!(ws.send_files(
        pane,
        vec![FileToSend::Path(here.clone()), file("b.txt", b"b")]
    ));
    let text = wait_for_files(&mut ws).unwrap();
    assert!(
        text.contains("/-a file @2.txt") && text.contains("/b.txt"),
        "{text}"
    );
    assert!(!text.contains(here.to_str().unwrap()), "{text}");

    assert!(ws.send_files(pane, vec![file("two\nlines.txt", b"c")]));
    let text = wait_for_files(&mut ws).unwrap();
    let path = PathBuf::from(text.trim_end().trim_matches('\''));
    assert!(path.ends_with("two_lines.txt"), "{text}");
    assert_eq!(std::fs::read(&path).unwrap(), b"c");

    assert!(ws.send_files(pane, vec![FileToSend::Path(state.dir.clone())]));
    assert!(
        wait_for_files(&mut ws)
            .unwrap_err()
            .contains("is not a file")
    );

    let sessions = ws.tyttyy_connection("far").unwrap().sessions().unwrap();
    assert_eq!(
        sessions.len(),
        1,
        "a receiver stays in the list: {sessions:?}"
    );
}

#[test]
fn a_pane_of_this_computer_reads_paths_as_they_are() {
    let mut config = Config::default();
    config.restore.processes = false;
    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    let win = ws.open_window(None).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    assert!(!ws.send_files(pane, vec![FileToSend::Path("/etc/hosts".into())]));
}

/// What a click on the address at the start of the screen of `pane` opens.
fn opened_address(ws: &mut Workspace, pane: pytty_core::PaneId) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ws.open_link(pane, Some(CellPoint { col: 2, row: 0 })) {
        assert!(Instant::now() < deadline, "no link");
        ws.poll_events();
        thread::sleep(Duration::from_millis(20));
    }
    while Instant::now() < deadline {
        for event in ws.poll_events() {
            match event {
                WorkspaceEvent::Pane {
                    event: Event::OpenUrl(url),
                    ..
                } => return url,
                WorkspaceEvent::Pane {
                    event: Event::ProgramFailed { program, error },
                    ..
                } => panic!("{program}: {error}"),
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("nothing opened");
}

#[test]
fn a_link_to_the_loopback_of_another_machine_opens_its_port_here() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("ports");
    let mut config = Config::default();
    config.restore.processes = false;
    config.hosts.push(HostConfig {
        name: "far".into(),
        transport: Some(vec![
            "/usr/bin/env".into(),
            format!("XDG_STATE_HOME={}", state.dir.join("there").display()),
            bin,
            "serve".into(),
        ]),
        udp: false,
        ..HostConfig::default()
    });
    // The machine is this computer, so the port is in use here and the link gets another one.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut got = [0; 4];
            // The check for a free port connects and says nothing.
            if stream.read_exact(&mut got).is_ok() {
                stream.write_all(&got).unwrap();
            }
        }
    });
    let address = format!("http://127.0.0.1:{port}/a");
    let prints = |host: Option<&str>| SpawnOptions {
        host: host.map(Into::into),
        command: Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("echo {address}; cat"),
        ]),
        ..SpawnOptions::default()
    };
    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    let win = ws.open_window_with(None, &prints(Some("far"))).unwrap();
    let pane = ws.focused_pane(win).unwrap();
    assert_eq!(opened_address(&mut ws, pane), address, "not asked for");

    ws.set_opens_machine_ports(true);
    let url = opened_address(&mut ws, pane);
    assert_ne!(url, address);
    assert_eq!(opened_address(&mut ws, pane), url, "one port for each");
    let here = url
        .strip_prefix("http://")
        .and_then(|url| url.strip_suffix("/a"))
        .unwrap();
    let mut stream = TcpStream::connect(here).unwrap();
    stream.write_all(b"ping").unwrap();
    let mut got = [0; 4];
    stream.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"ping");

    let own = ws.open_window_with(None, &prints(None)).unwrap();
    let own = ws.focused_pane(own).unwrap();
    assert_eq!(opened_address(&mut ws, own), address, "of this computer");

    ws.close_pane(pane);
    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(here).is_ok() {
        assert!(Instant::now() < deadline, "the port stays open");
        ws.poll_events();
        thread::sleep(Duration::from_millis(20));
    }
}

/// Polls until `done`, as a frontend does.
fn poll_until(ws: &mut Workspace, what: &str, mut done: impl FnMut(&Workspace) -> bool) {
    let start = Instant::now();
    while !done(ws) {
        assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
        thread::sleep(Duration::from_millis(20));
        ws.poll_events();
    }
}

/// Polls long enough for a wrong tab to show.
fn poll_for_a_while(ws: &mut Workspace) {
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(20));
        ws.poll_events();
    }
}

fn tab_count(ws: &Workspace, window: pytty_core::WindowId) -> usize {
    let spaces = ws.spaces(window).unwrap().spaces;
    spaces.iter().map(|space| space.tabs.len()).sum()
}

/// A terminal of another client, as the web version starts it.
fn start_elsewhere(conn: &Arc<TyttyyConnection>) -> String {
    let command = ["/bin/sh".into(), "-c".into(), "echo ELSEWHERE; cat".into()];
    let size = PtySize::new(80, 24);
    let started = conn.spawn_and_attach(None, &command, None, &[], size, &[]);
    started.unwrap().0
}

fn following(mut config: Config) -> Config {
    config.restore.show_new_sessions = true;
    // Not `enable_local_tyttyy`: "far" is the `tyttyy` of this computer too.
    config.restore.processes = true;
    config.window.confirm_close = false;
    config.window.undo_close_seconds = 0;
    config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "cat".into()];
    config
}

#[test]
fn a_terminal_that_starts_elsewhere_gets_a_tab() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("follow");
    let network = Network::new(&state);
    network.connect();
    let web = TyttyyConnection::connect("local", vec![bin.clone(), "serve".into()]).unwrap();
    let before = start_elsewhere(&web);

    for machines in [true, false] {
        let (mut ws, _) = Workspace::new(following(network.config(&bin)), Arc::new(|_: Notify| {}));
        ws.set_shows_spaces(true);
        ws.set_shows_machines(machines);
        let win = ws.open_window(None).unwrap();
        let focused = ws.focused_pane(win).unwrap();
        // What ran before the start.
        poll_until(&mut ws, "tab of the old session", |ws| {
            tab_count(ws, win) == 2
        });
        // What starts while pytty runs.
        let id = start_elsewhere(&web);
        poll_until(&mut ws, "tab of the new session", |ws| {
            tab_count(ws, win) == 3
        });
        poll_for_a_while(&mut ws);
        assert_eq!(tab_count(&ws, win), 3, "a session has two tabs");
        assert_eq!(ws.focused_pane(win), Some(focused), "the view changed");

        let spaces = ws.spaces(win).unwrap().spaces;
        assert_eq!(spaces.len(), 2, "both are in the space of the machine");
        assert_eq!(spaces[1].machine.as_deref(), machines.then_some("far"));
        let pane = spaces[1].tabs[1].focused;
        let session = ws.session(pane).unwrap();
        assert_eq!(session.tyttyy_identity(), Some(("far".into(), id.clone())));
        assert_eq!(session.tyttyy_role(), Some(Role::Writer));
        wait_for_text(session, "ELSEWHERE", Duration::from_secs(5));
        assert!(session.send_typed_bytes(b"typed-here\r"));
        wait_for_text(session, "typed-here", Duration::from_secs(5));

        // It ends for both, and does not come back.
        ws.close_pane(pane);
        poll_until(&mut ws, "end of the session", |_| {
            let list = web.sessions().unwrap();
            !list
                .iter()
                .any(|s| s.id == id && s.state == pytty_pty::tyttyy::SessionLifecycle::Running)
        });
        poll_for_a_while(&mut ws);
        assert_eq!(tab_count(&ws, win), 2);
        // A quit leaves the terminals of the others running.
        ws.save_session(&state.dir.join("saved"), false).unwrap();
        drop(ws);
        thread::sleep(Duration::from_millis(300));
        let list = web.sessions().unwrap();
        let old = list.iter().find(|s| s.id == before).unwrap();
        assert_eq!(old.state, pytty_pty::tyttyy::SessionLifecycle::Running);
    }
}

#[test]
fn own_and_closed_terminals_get_no_second_tab() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("follow-own");
    let network = Network::new(&state);
    network.connect();
    let mut config = following(network.config(&bin));
    config.window.undo_close_seconds = 60;
    let mut ws = workspace_with_machines(config);
    let win = ws.open_window(None).unwrap();
    wait_for_link(&mut ws, win, MachineLink::Connected);
    assert!(ws.select_machine(win, Some("far")).unwrap());
    let pane = ws.focused_pane(win).unwrap();
    assert!(ws.perform(Action::NewTab, pane).unwrap());
    poll_for_a_while(&mut ws);
    assert_eq!(tab_count(&ws, win), 3);

    // Closed with Undo Close: the program still runs, also when the host tells it again.
    let pane = ws.focused_pane(win).unwrap();
    assert!(ws.perform(Action::CloseTab, pane).unwrap());
    network.lose();
    network.connect();
    poll_for_a_while(&mut ws);
    wait_for_link(&mut ws, win, MachineLink::Connected);
    poll_for_a_while(&mut ws);
    assert_eq!(tab_count(&ws, win), 2);
    let pane = ws.focused_pane(win).unwrap();
    assert!(ws.perform(Action::UndoClose, pane).unwrap());
    assert_eq!(tab_count(&ws, win), 3);
}

#[test]
fn a_terminal_that_starts_while_the_network_is_away_gets_a_tab_later() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("follow-lost");
    let network = Network::new(&state);
    network.connect();
    let mut ws = workspace_with_machines(following(network.config(&bin)));
    let win = ws.open_window(None).unwrap();
    wait_for_link(&mut ws, win, MachineLink::Connected);
    network.lose();
    poll_for_a_while(&mut ws);
    let web = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    start_elsewhere(&web);
    poll_for_a_while(&mut ws);
    assert_eq!(tab_count(&ws, win), 1);
    network.connect();
    poll_until(&mut ws, "tab after the reconnect", |ws| {
        tab_count(ws, win) == 2
    });
}

#[test]
fn a_terminal_that_starts_elsewhere_gets_no_tab_by_default() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("follow-off");
    let network = Network::new(&state);
    network.connect();
    let mut config = following(network.config(&bin));
    config.restore.show_new_sessions = false;
    let mut ws = workspace_with_machines(config);
    let win = ws.open_window(None).unwrap();
    wait_for_link(&mut ws, win, MachineLink::Connected);
    let web = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    start_elsewhere(&web);
    poll_for_a_while(&mut ws);
    assert_eq!(tab_count(&ws, win), 1);
}

/// Quitting then ends the programs, so pytty must not hold the terminals of others.
#[test]
fn a_terminal_that_starts_elsewhere_gets_no_tab_when_quitting_ends_programs() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("follow-ends");
    let network = Network::new(&state);
    network.connect();
    let mut config = following(network.config(&bin));
    config.restore.processes = false;
    let mut ws = workspace_with_machines(config);
    let win = ws.open_window(None).unwrap();
    wait_for_link(&mut ws, win, MachineLink::Connected);
    let web = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let id = start_elsewhere(&web);
    poll_for_a_while(&mut ws);
    assert_eq!(tab_count(&ws, win), 1);
    drop(ws);
    thread::sleep(Duration::from_millis(300));
    let list = web.sessions().unwrap();
    let session = list.iter().find(|s| s.id == id).unwrap();
    assert_eq!(session.state, pytty_pty::tyttyy::SessionLifecycle::Running);
}

#[test]
fn the_session_that_receives_a_file_gets_no_tab() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let state = TempState::new("follow-file");
    let network = Network::new(&state);
    network.connect();
    let mut ws = workspace_with_machines(following(network.config(&bin)));
    let win = ws.open_window(None).unwrap();
    wait_for_link(&mut ws, win, MachineLink::Connected);
    let web = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let command = ["/bin/sh", "-c", "cat", "pytty-receive", "a.png"].map(str::to_owned);
    let size = PtySize::new(80, 24);
    web.spawn_and_attach(None, &command, None, &[], size, &[])
        .unwrap();
    poll_for_a_while(&mut ws);
    assert_eq!(tab_count(&ws, win), 1);

    assert!(web.sessions().unwrap()[0].receives_file());
}

#[test]
fn focus_and_resize_on_tyttyy_session_do_not_deadlock() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("focus-resize");
    let conn = TyttyyConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let cfg = SessionConfig {
        command: vec!["/bin/cat".into()],
        cwd: Some(PathBuf::from("/")),
        size: GridSize::new(80, 24),
        tyttyy: Some(conn),
        ..SessionConfig::default()
    };
    let session = Arc::new(Session::spawn(cfg, Arc::new(|| {})).unwrap());
    let grid = session.size();

    let s = Arc::clone(&session);
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        s.resize(grid).unwrap();
        s.focus(true);
        s.release_size();
        s.focus(true);
        s.resize(grid).unwrap();
        s.focus(true);
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("Session::focus/resize deadlocked on tyttyy session");
}

/// A client that shows a session with no size of its own (a preview on a phone, a pytty with no
/// window) draws it in the size that it has. The program must not get the default size.
#[test]
fn a_client_with_no_size_does_not_resize_the_session() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("view-size");
    let owner = size_teller(&bin);
    let viewer = SessionConfig {
        tyttyy: Some(
            TyttyyConnection::connect("local", vec![bin.clone(), "serve".into()]).unwrap(),
        ),
        tyttyy_session: owner.tyttyy_identity().map(|(_, id)| id),
        timestamps: true,
        ..SessionConfig::default()
    };
    let viewer = Session::spawn(viewer, Arc::new(|| {})).unwrap();
    wait_for_text(&viewer, "size 40 140", Duration::from_secs(5));
    viewer.fill_frame(&mut Default::default()).unwrap();
    assert_eq!((viewer.size().cols, viewer.size().rows), (140, 40));
    // Through the viewer, so that the owner does not take its size back.
    viewer.write(b"\n");
    thread::sleep(Duration::from_millis(500));
    let text = viewer.text(true).unwrap_or_default();
    assert_eq!(text.matches("size 40 140").count(), 2, "{text}");

    // A view that gives it a size does change it, until it only shows the terminal again: then
    // the size of the owner stays.
    viewer.resize(GridSize::new(90, 20)).unwrap();
    viewer.fill_frame(&mut Default::default()).unwrap();
    viewer.write(b"\n");
    wait_for_text(&viewer, "size 20 ", Duration::from_secs(5));
    viewer.release_size();
    owner.reclaim_size();
    owner.write(b"\n");
    wait_for_count(&owner, "size 40 140", 3);
    viewer.scroll(pytty_core::Scroll::Bottom);
    viewer.fill_frame(&mut Default::default()).unwrap();
    viewer.write(b"\n");
    wait_for_count(&owner, "size 40 140", 4);
    // Nor does it send its old size when its connection comes back.
    viewer.tyttyy_reconnect().unwrap();
    thread::sleep(Duration::from_millis(300));
    viewer.write(b"\n");
    wait_for_count(&owner, "size 40 140", 5);
}

/// The same when the machine answers only after the terminal is there: until then the client
/// does not know the size of the session.
#[test]
fn a_client_that_attaches_late_does_not_resize_the_session() {
    let Ok(bin) = find_tyttyy_bin() else {
        eprintln!("skipping: tyttyy binary not present");
        return;
    };
    let _state = TempState::new("late-size");
    let owner = size_teller(&bin);
    let later = vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("sleep 0.5; exec {bin} serve"),
    ];
    let late = SessionConfig {
        tyttyy: Some(TyttyyConnection::connect_later("box", later).unwrap()),
        tyttyy_session: owner.tyttyy_identity().map(|(_, id)| id),
        ..SessionConfig::default()
    };
    let late = Session::spawn(late, Arc::new(|| {})).unwrap();
    wait_for_text(&late, "size 40 140", Duration::from_secs(10));
    late.fill_frame(&mut Default::default()).unwrap();
    assert_eq!((late.size().cols, late.size().rows), (140, 40));
    late.write(b"\n");
    wait_for_count(&owner, "size 40 140", 2);
}

/// A session of 140 x 40 whose program tells its size after each Enter, and did once.
fn size_teller(bin: &str) -> Session {
    let script = "echo ready; while read -r x; do echo \"size $(stty size)\"; done";
    let config = SessionConfig {
        command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        tyttyy: Some(TyttyyConnection::connect("local", vec![bin.into(), "serve".into()]).unwrap()),
        ..SessionConfig::default()
    };
    let session = Session::spawn(config, Arc::new(|| {})).unwrap();
    wait_for_text(&session, "ready", Duration::from_secs(5));
    session.resize(GridSize::new(140, 40)).unwrap();
    session.write(b"\n");
    wait_for_text(&session, "size 40 140", Duration::from_secs(5));
    session
}

fn wait_for_count(session: &Session, needle: &str, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let text = session.text(true).unwrap_or_default();
        if text.matches(needle).count() == count {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "not {count} of {needle:?}:\n{text}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn a_failing_transport_reports_its_error_to_machines_and_waiting_panes() {
    let script = "echo 'Permission denied (publickey).' >&2; exit 255";
    let transport = vec!["/bin/sh".into(), "-c".into(), script.into()];
    let mut config = Config::default();
    config.hosts.push(pytty_core::config::HostConfig {
        name: "broken".into(),
        transport: Some(transport.clone()),
        ..Default::default()
    });
    let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
    ws.set_shows_spaces(true);
    ws.set_shows_machines(true);
    let win = ws.open_window(None).unwrap();

    // Machine row exposes the transport's stderr message.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ws.poll_events();
        let row = ws
            .machines(win)
            .into_iter()
            .find(|m| m.machine.as_deref() == Some("broken"));
        if let Some(row) = row
            && row
                .error
                .as_deref()
                .is_some_and(|e| e.contains("Permission denied (publickey)."))
        {
            break;
        }
        assert!(Instant::now() < deadline, "no machine error reported");
        thread::sleep(Duration::from_millis(25));
    }

    // A waiting pane on that transport shows both Connecting and the error reason.
    let conn = TyttyyConnection::connect_later("broken", transport).unwrap();
    let cfg = SessionConfig {
        tyttyy: Some(conn),
        tyttyy_session: Some("dead-session".into()),
        ..SessionConfig::default()
    };
    let session = Session::spawn(cfg, Arc::new(|| {})).unwrap();
    wait_for_text(&session, "Connecting to broken", Duration::from_secs(5));
    wait_for_text(
        &session,
        "Permission denied (publickey).",
        Duration::from_secs(5),
    );
}
