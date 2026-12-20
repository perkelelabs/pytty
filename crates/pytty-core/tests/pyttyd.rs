//! End-to-end integration tests for `pytty-core` backed by the standalone `pyttyd` binary.

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use pytty_core::{Config, HostConfig, Notify, Session, SessionConfig, SpawnOptions, Workspace};
use pytty_pty::pyttyd::{PyttydConnection, Role};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempState {
    dir: PathBuf,
    prev: Option<String>,
}

impl TempState {
    fn new(label: &str) -> Self {
        let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!("/tmp/ptcore-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var("PYTTYD_STATE_DIR").ok();
        unsafe {
            std::env::set_var("PYTTYD_STATE_DIR", &dir);
        }
        Self { dir, prev }
    }
}

impl Drop for TempState {
    fn drop(&mut self) {
        if let Ok(bin) = find_pyttyd_bin() {
            let conn = PyttydConnection::connect("local", vec![bin, "serve".into()]);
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
            Some(v) => unsafe { std::env::set_var("PYTTYD_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("PYTTYD_STATE_DIR") },
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn find_pyttyd_bin() -> Result<String, &'static str> {
    Workspace::find_pyttyd()
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or("pyttyd binary not found (set PYTTY_PYTTYD)")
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
fn local_pyttyd_session_persists_across_reattach() {
    let Ok(bin) = find_pyttyd_bin() else {
        eprintln!("skipping: pyttyd binary not present");
        return;
    };
    let _state = TempState::new("loc");
    let conn1 = PyttydConnection::connect("local", vec![bin.clone(), "serve".into()]).unwrap();

    let cfg1 = SessionConfig {
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            "printf 'CORE_PYTTYD_OK\\n'; sleep 30".into(),
        ],
        pyttyd: Some(conn1),
        ..SessionConfig::default()
    };
    let s1 = Session::spawn(cfg1, Arc::new(|| {})).unwrap();
    wait_for_text(&s1, "CORE_PYTTYD_OK", Duration::from_secs(5));
    let (host, sid) = s1.pyttyd_identity().expect("expected pyttyd identity");
    assert_eq!(host, "local");

    // Detach session 1 and drop connection 1 completely.
    drop(s1);

    // Re-attach using a brand-new `pyttyd serve` connection.
    let conn2 = PyttydConnection::connect("local", vec![bin, "serve".into()]).unwrap();
    let cfg2 = SessionConfig {
        pyttyd: Some(conn2),
        pyttyd_session: Some(sid),
        ..SessionConfig::default()
    };
    let s2 = Session::spawn(cfg2, Arc::new(|| {})).unwrap();
    wait_for_text(&s2, "CORE_PYTTYD_OK", Duration::from_secs(5));
}

#[test]
fn workspace_hosts_config_and_predictive_echo() {
    let Ok(bin) = find_pyttyd_bin() else {
        eprintln!("skipping: pyttyd binary not present");
        return;
    };
    let _state = TempState::new("ws");

    let mut cfg = Config::default();
    cfg.restore.processes = false;
    cfg.hosts.push(HostConfig {
        name: "remote-sim".into(),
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
        .pyttyd_identity()
        .expect("expected remote-sim identity");

    // Predictive echo at 150 ms simulated latency shows typed text immediately.
    session.set_simulated_rtt_ms(150);
    assert!(session.send_typed_bytes(b"echo"));
    assert_eq!(session.predictive_echo_text().as_deref(), Some("echo"));

    // Confirm input actually arrived via pyttyd and echoed on the screen.
    assert!(session.send_typed_bytes(b"\r"));
    wait_for_text(session, "echo", Duration::from_secs(5));

    // A second connection attaching as writer gets multi-write immediately without
    // demoting the first pane; both can write to the same session.
    let conn_w2 =
        PyttydConnection::connect("remote-sim", vec![bin.clone(), "serve".into()]).unwrap();
    let mut pty_w2 = conn_w2.attach(&sid, Role::Writer, 0, false, true).unwrap();
    assert_eq!(
        pty_w2.master.pyttyd_echo_state().unwrap().role,
        Role::Writer
    );
    std::io::Write::write_all(&mut pty_w2.writer, b"from_w2\r").unwrap();
    wait_for_text(session, "from_w2", Duration::from_secs(5));

    // Original pane can still write too.
    assert!(session.send_typed_bytes(b"from_w1\r"));
    wait_for_text(session, "from_w1", Duration::from_secs(5));

    // Explicit viewer remains read-only.
    let conn_v = PyttydConnection::connect("remote-sim", vec![bin, "serve".into()]).unwrap();
    let pty_v = conn_v.attach(&sid, Role::Viewer, 0, false, true).unwrap();
    assert_eq!(pty_v.master.pyttyd_echo_state().unwrap().role, Role::Viewer);
}
