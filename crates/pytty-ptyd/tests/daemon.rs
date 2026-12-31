//! The daemon as the app uses it: each test starts the real `pytty-ptyd` on a private
//! socket in a directory of its own and talks to it through `pytty_pty::Daemon`, or through
//! the sessions of the core.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use pytty_core::{Frame, GridSize, Session, SessionConfig};
use pytty_pty::{Command, Daemon, Pty, PtyReader, PtySize, PtyWriter, SessionId, Upgrade};

mod support;
use support::{PTYD, TIMEOUT, alive, exe_of, wait_until};

/// What every session of these tests is spawned with, and listed with again.
const TAG: u64 = 77;

/// A private state directory, removed again when the test ends.
struct StateDir(PathBuf);

impl StateDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // Short: a socket path has about a hundred bytes.
        let name = format!(
            "kptyd-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }

    fn connect(&self) -> Daemon {
        Daemon::connect(&self.0, Path::new(PTYD)).unwrap()
    }

    /// A named pipe in the directory, for a program in a session to wait on or report to.
    fn fifo(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        path
    }
}

impl Drop for StateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A terminal's output, read on a thread so a test that waits in vain fails instead of
/// hanging.
struct Output {
    chunks: Receiver<Vec<u8>>,
    seen: Vec<u8>,
}

impl Output {
    fn of(mut reader: PtyReader) -> Self {
        let (sender, chunks) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) if sender.send(buf[..n].to_vec()).is_err() => break,
                    Ok(_) => {}
                }
            }
        });
        Self {
            chunks,
            seen: Vec::new(),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen).into_owned()
    }

    /// Read until `needle` has been written; everything read so far comes back.
    fn wait_for(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + TIMEOUT;
        while !self.text().contains(needle) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.chunks.recv_timeout(left) {
                Ok(chunk) => self.seen.extend(chunk),
                Err(_) => panic!("no {needle:?} in the output: {:?}", self.text()),
            }
        }
        self.text()
    }

    /// Read until the reader reports the end of the terminal.
    fn wait_for_end(&mut self) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self
                .chunks
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(chunk) => self.seen.extend(chunk),
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("the reader did not end"),
            }
        }
    }
}

/// A shell in a session: its output, its input and the rest of the terminal.
struct Shell {
    output: Output,
    writer: PtyWriter,
    child: pytty_pty::Child,
    _master: pytty_pty::PtyMaster,
}

impl Shell {
    fn of(pty: Pty) -> Self {
        Self {
            output: Output::of(pty.reader),
            writer: pty.writer,
            child: pty.child,
            _master: pty.master,
        }
    }

    fn spawn(daemon: &Daemon) -> Self {
        let command = Command::new("/bin/sh").env("PS1", "$ ");
        Self::of(daemon.spawn(&command, PtySize::new(80, 24), TAG).unwrap())
    }

    fn run(&mut self, line: &str) {
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
    }

    /// Replace the shell with a program that `SIGHUP` always ends; the process id stays.
    /// An interactive bash 5.3 can lose a `SIGHUP` that comes just after its prompt, and
    /// the wait for its end would then never return.
    fn become_plain_program(&mut self) {
        // The quotes keep the echo of the command line from matching.
        self.run("exec /bin/sh -c 'echo pl\"\"ain; exec sleep 600'");
        self.output.wait_for("plain");
    }

    /// The process id the shell itself reports, after it returns to its `$ ` prompt.
    /// Waiting for the prompt ensures bash 5.3 has entered readline before a test sends
    /// `SIGHUP` (a `SIGHUP` arriving between a command's output and prompt setup can be
    /// lost by bash).
    fn reported_pid(&mut self) -> u32 {
        let start = self.output.seen.len();
        self.run("echo pid=$$.");
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let text = self.output.wait_for("pid=");
            // Not the echo of the command line, which has `$$` there.
            let found = text
                .get(start..)
                .unwrap_or(&text)
                .split("pid=")
                .find_map(|rest| {
                    let (num, after) = rest.split_once('.')?;
                    let pid = num.parse().ok()?;
                    after.contains("$ ").then_some(pid)
                });
            if let Some(pid) = found {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "the shell did not report its pid: {text:?}"
            );
            let left = deadline.saturating_duration_since(Instant::now());
            let chunk = self.output.chunks.recv_timeout(left).unwrap();
            self.output.seen.extend(chunk);
        }
    }
}

/// The path of a clean quit: the app leaves with a snapshot, the shell keeps running and
/// writing, and the next app gets the same process, the snapshot, then what was written
/// meanwhile, then what is written now. Hanging up ends the shell, and the daemon ends
/// with its last session.
#[test]
fn a_session_survives_its_client_and_keeps_what_it_wrote_meanwhile() {
    let dir = StateDir::new();
    let (go, done) = (dir.fifo("go"), dir.fifo("done"));
    let daemon = dir.connect();
    let daemon_pid = daemon.pid();
    assert!(alive(daemon_pid));

    let mut shell = Shell::spawn(&daemon);
    let pid = shell.reported_pid();
    assert_eq!(pid, shell.child.pid());
    let id = shell.child.session().expect("a daemon session");
    shell.run(&format!(
        "read word < {}; echo meanwhile-$word; echo x > {}",
        go.display(),
        done.display()
    ));
    // The echo of the command line, not its end, which can wrap: the shell has it.
    shell.output.wait_for("meanwhile-$word");

    // Leave as the app does on quit: stop reading, snapshot, detach, disconnect.
    shell.child.stop_reading();
    shell.output.wait_for_end();
    shell
        .child
        .detach(Some(b"the screen so far".to_vec()))
        .unwrap();
    assert!(
        shell.child.hangup().is_ok(),
        "hanging up a detached session does nothing"
    );
    drop(shell);
    drop(daemon);

    // Nobody is attached while the shell writes.
    std::fs::write(&go, "written\n").unwrap();
    assert_eq!(std::fs::read_to_string(&done).unwrap(), "x\n");
    assert!(alive(pid), "the shell ended with its client");

    let daemon = dir.connect();
    assert_eq!(daemon.pid(), daemon_pid, "another daemon was started");
    assert_eq!(daemon.sessions().unwrap(), [(id, TAG)]);
    let attached = daemon.attach(id).unwrap();
    assert_eq!(
        attached.snapshot.as_deref(),
        Some(&b"the screen so far"[..])
    );
    assert_eq!((attached.size.cols, attached.size.rows), (80, 24));
    assert!(!attached.truncated);
    assert!(daemon.sessions().unwrap().is_empty());
    assert!(daemon.attach(id).is_err(), "attached twice");

    let mut shell = Shell::of(attached.pty);
    assert_eq!(shell.child.pid(), pid);
    assert_eq!(shell.child.session(), Some(id));
    shell.run("echo now-$((6 * 7))");
    let text = shell.output.wait_for("now-42");
    let meanwhile = text
        .find("meanwhile-written")
        .expect("the output written while detached");
    assert!(
        meanwhile < text.find("now-42").unwrap(),
        "out of order: {text:?}"
    );
    assert_eq!(shell.reported_pid(), pid);

    // Closing the pane: the hang-up ends the program.
    shell.become_plain_program();
    shell.child.hangup().unwrap();
    assert_eq!(shell.child.wait().unwrap().signal, Some(libc::SIGHUP));
    assert!(!alive(pid));

    // Nothing left to serve once the client is gone.
    let socket = Daemon::socket_path(&dir.0);
    assert!(socket.exists());
    drop(shell);
    drop(daemon);
    wait_until("the daemon outlived its last session", || {
        !alive(daemon_pid)
    });
    assert!(!socket.exists(), "the daemon left its socket behind");
}

/// A client that just disappears (a crash): its sessions run on without a snapshot.
/// Leaving on purpose instead ends them.
#[test]
fn a_crash_leaves_sessions_running_and_a_goodbye_ends_them() {
    let dir = StateDir::new();
    let daemon = dir.connect();
    let daemon_pid = daemon.pid();
    let mut shell = Shell::spawn(&daemon);
    let pid = shell.reported_pid();
    let id = shell.child.session().unwrap();
    // A crashed app's reader is gone with it; this process lives on, so end the reader.
    shell.child.stop_reading();
    shell.output.wait_for_end();
    drop(shell);
    drop(daemon);

    let daemon = dir.connect();
    assert_eq!(daemon.pid(), daemon_pid);
    wait_until("the session was not released", || {
        daemon.sessions().unwrap() == [(id, TAG)]
    });
    let attached = daemon.attach(id).unwrap();
    assert!(attached.snapshot.is_none());
    let mut shell = Shell::of(attached.pty);
    assert_eq!(shell.reported_pid(), pid);

    shell.become_plain_program();
    daemon.end_sessions().unwrap();
    assert_eq!(shell.child.wait().unwrap().signal, Some(libc::SIGHUP));
    drop(shell);
    drop(daemon);
    wait_until("the daemon outlived its last session", || {
        !alive(daemon_pid)
    });
}

/// A session of the core in the daemon, with timestamps on, running `script` in a pane of
/// 100 columns.
fn core_session(daemon: Daemon, script: &str) -> Session {
    let config = SessionConfig {
        command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        size: GridSize::new(100, 24),
        timestamps: true,
        daemon: Some(daemon),
        ..SessionConfig::default()
    };
    let session = Session::spawn(config, Arc::new(|| {})).unwrap();
    assert!(session.daemon_session().is_some(), "not a daemon session");
    session
}

/// Show session `id` again, as the next app does, with timestamps on.
fn attach(daemon: Daemon, id: SessionId) -> Session {
    let config = SessionConfig {
        timestamps: true,
        daemon: Some(daemon),
        ..SessionConfig::default()
    };
    Session::attach(config, Arc::new(|| {}), id).unwrap()
}

/// The frame the app paints next. The grid fits the pane first.
fn drawn(session: &Session) -> Frame {
    let mut frame = Frame::default();
    session.fill_frame(&mut frame).unwrap();
    frame
}

fn wait_for_text(session: &Session, needle: &str) {
    wait_until(&format!("no {needle:?} on screen"), || {
        session.text(false).unwrap().contains(needle)
    });
}

/// A full-screen program that a quit left running comes back on the alternate screen: the
/// grid is the size of its terminal and there is no timestamp column. When the program
/// ends, the column comes back, and the rows from before the quit have no time.
#[test]
fn a_full_screen_program_shows_no_timestamps_after_an_attach() {
    let dir = StateDir::new();
    // Enters the alternate screen one time and then only draws, as herdr.
    let script = "stty -echo; printf 'before\\r\\n\\033[?1049h\\033[2J\\033[Hfull-screen'; \
                  read -r line; printf '\\033[5;1Hdrew-%s' \"$line\"; \
                  read -r line; printf '\\033[?1049l'; \
                  read -r line; printf 'back-%s\\r\\n' \"$line\"; exec cat";
    let session = core_session(dir.connect(), script);
    wait_for_text(&session, "full-screen");
    assert!(drawn(&session).timestamps.is_none());
    assert_eq!(session.size().cols, 100);
    let id = session.detach().expect("not left running");
    drop(session);

    let session = attach(dir.connect(), id);
    // The snapshot is newer than the reported modes, which would clear the screen.
    assert!(session.text(false).unwrap().contains("full-screen"));
    assert_eq!(
        session.size().cols,
        100,
        "the grid is not the program's size"
    );
    assert_eq!(session.pane_size().cols, 100);
    assert!(drawn(&session).timestamps.is_none(), "the column shows");
    session.write(b"one\n");
    wait_for_text(&session, "drew-one");
    assert!(drawn(&session).timestamps.is_none(), "the column shows");
    assert_eq!(session.size().cols, 100);

    // The program ends: back on the primary screen, then more output.
    session.write(b"two\n");
    wait_until("the program stayed on the alternate screen", || {
        !session.text(false).unwrap().contains("drew-one")
    });
    session.write(b"three\n");
    wait_for_text(&session, "back-three");
    let times = drawn(&session)
        .timestamps
        .expect("no column on the primary screen");
    assert_eq!(session.size().cols, 90);
    let rows: Vec<u16> = times.rows.iter().map(|time| time.row).collect();
    assert_eq!(rows, [1], "row 0 is from before the quit");
    session.close();
}

/// A program on the primary screen keeps its timestamp column after an attach: the pane is
/// the grid and the column.
#[test]
fn a_program_on_the_primary_screen_keeps_its_timestamps_after_an_attach() {
    let dir = StateDir::new();
    let session = core_session(dir.connect(), "echo plain; exec cat");
    wait_for_text(&session, "plain");
    assert!(drawn(&session).timestamps.is_some());
    assert_eq!(session.size().cols, 90);
    let id = session.detach().expect("not left running");
    drop(session);

    let session = attach(dir.connect(), id);
    assert_eq!((session.size().cols, session.pane_size().cols), (90, 100));
    assert!(drawn(&session).timestamps.is_some());
    assert_eq!(session.size().cols, 90);
    session.close();
}

/// A snapshot that does not decode (from another engine version) shows nothing of the
/// screen: the attach asks the program to paint again, as after a crash.
#[test]
fn an_attach_with_a_snapshot_that_does_not_decode_asks_for_a_repaint() {
    let dir = StateDir::new();
    let daemon = dir.connect();
    let command = Command::new("/bin/sh")
        .arg("-c")
        .arg("trap 'echo repaint' WINCH; echo ready; while :; do sleep 0.1; done");
    let mut program = Shell::of(daemon.spawn(&command, PtySize::new(80, 24), TAG).unwrap());
    program.output.wait_for("ready");
    let id = program.child.session().unwrap();
    program.child.stop_reading();
    program.output.wait_for_end();
    program
        .child
        .detach(Some(b"not a snapshot".to_vec()))
        .unwrap();
    drop(program);

    let session = attach(daemon, id);
    wait_for_text(&session, "repaint");
    session.close();
}

/// What a full-screen program such as herdr sets one time, at its start, in short.
const FULL_SCREEN_MODES: &[u8] = b"\x1b[?1049h\x1b[?1002h\x1b[?2004h";

/// Leave as a crashed app does: no detach, the connection just closes. This process lives
/// on, so end the reader first.
fn crash(mut shell: Shell, daemon: Daemon) {
    shell.child.stop_reading();
    shell.output.wait_for_end();
    drop(shell);
    drop(daemon);
}

/// Connect as the next app does, once the daemon lists session `id` as free.
fn reconnect(dir: &StateDir, id: SessionId) -> Daemon {
    let daemon = dir.connect();
    wait_until("the session was not released", || {
        daemon.sessions().unwrap() == [(id, TAG)]
    });
    daemon
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The core tells the daemon the modes of its program.
#[test]
fn the_core_reports_the_modes_of_a_program() {
    let dir = StateDir::new();
    let script = "printf '\\033[?1049h\\033[?2004h\\033[?1002hfull-screen'; exec cat";
    let session = core_session(dir.connect(), script);
    wait_for_text(&session, "full-screen");
    let id = session.detach().expect("not left running");
    drop(session);

    let daemon = dir.connect();
    let attached = daemon.attach(id).unwrap();
    let modes = attached.modes.expect("no modes");
    for mode in [&b"\x1b[?1049h"[..], b"\x1b[?2004h", b"\x1b[?1002h"] {
        assert!(contains(&modes, mode), "{mode:?} is not in {modes:?}");
    }
    daemon.end_sessions().unwrap();
}

/// After a crash there is no snapshot. The modes that the app reported bring a full-screen
/// program back on the alternate screen, with no timestamp column and with its mouse
/// reporting.
#[test]
fn a_full_screen_program_keeps_its_screen_and_modes_after_a_crash() {
    let dir = StateDir::new();
    let daemon = dir.connect();
    let shell = Shell::spawn(&daemon);
    let id = shell.child.session().unwrap();
    shell.child.report_modes(FULL_SCREEN_MODES.to_vec());
    crash(shell, daemon);

    let session = attach(reconnect(&dir, id), id);
    assert!(drawn(&session).timestamps.is_none(), "the column shows");
    assert_eq!(session.size().cols, session.pane_size().cols);
    assert!(session.wheel_reported(), "no mouse reporting");
    session.close();
}

/// What the program wrote while nobody was attached comes after the reported modes: a
/// program that left the alternate screen meanwhile is on the primary screen, with
/// timestamps.
#[test]
fn buffered_output_after_the_report_wins() {
    let dir = StateDir::new();
    let (go, done) = (dir.fifo("go"), dir.fifo("done"));
    let daemon = dir.connect();
    let mut shell = Shell::spawn(&daemon);
    let id = shell.child.session().unwrap();
    shell.child.report_modes(FULL_SCREEN_MODES.to_vec());
    shell.run(&format!(
        "read word < {}; printf '\\033[?1049lleft-%s\\r\\n' \"$word\"; echo x > {}",
        go.display(),
        done.display()
    ));
    // The echo of the command line, not its end, which can wrap: the shell has it.
    shell.output.wait_for("left-%s");
    crash(shell, daemon);
    std::fs::write(&go, "meanwhile\n").unwrap();
    assert_eq!(std::fs::read_to_string(&done).unwrap(), "x\n");

    let session = attach(reconnect(&dir, id), id);
    wait_for_text(&session, "left-meanwhile");
    assert!(
        drawn(&session).timestamps.is_some(),
        "no column on the primary screen"
    );
    session.close();
}

/// The daemon keeps the modes for the life of the session, not for one attachment.
#[test]
fn the_modes_stay_through_a_detach_and_a_second_crash() {
    let dir = StateDir::new();
    let daemon = dir.connect();
    let mut shell = Shell::spawn(&daemon);
    let id = shell.child.session().unwrap();
    shell.child.report_modes(FULL_SCREEN_MODES.to_vec());
    shell.child.stop_reading();
    shell.output.wait_for_end();
    shell
        .child
        .detach(Some(b"not a snapshot".to_vec()))
        .unwrap();
    drop(shell);

    let attached = daemon.attach(id).unwrap();
    assert_eq!(attached.modes.as_deref(), Some(FULL_SCREEN_MODES));
    crash(Shell::of(attached.pty), daemon);
    let daemon = reconnect(&dir, id);
    let attached = daemon.attach(id).unwrap();
    assert_eq!(attached.modes.as_deref(), Some(FULL_SCREEN_MODES));
    daemon.end_sessions().unwrap();
}

/// A session nobody shows can be ended without attaching to it.
#[test]
fn a_detached_session_can_be_hung_up() {
    let dir = StateDir::new();
    let daemon = dir.connect();
    let mut shell = Shell::spawn(&daemon);
    let pid = shell.reported_pid();
    let id = shell.child.session().unwrap();
    shell.child.stop_reading();
    shell.child.detach(None).unwrap();
    drop(shell);

    assert_eq!(daemon.sessions().unwrap(), [(id, TAG)]);
    daemon.hangup(id).unwrap();
    wait_until("the shell survived its hang-up", || !alive(pid));
    assert!(daemon.sessions().unwrap().is_empty());
}

/// A detached program that writes more than the daemon keeps is never held up, and the
/// end of what it wrote comes back.
#[test]
fn detached_output_is_bounded_and_never_blocks_the_program() {
    let dir = StateDir::new();
    let done = dir.fifo("done");
    let daemon = dir.connect();
    let mut shell = Shell::spawn(&daemon);
    let id = shell.child.session().unwrap();
    shell.child.stop_reading();
    shell.output.wait_for_end();
    shell.run(&format!(
        "head -c 6000000 /dev/zero | tr '\\0' x; echo; echo the-end; echo x > {}",
        done.display()
    ));
    shell.child.detach(None).unwrap();
    drop(shell);

    assert_eq!(std::fs::read_to_string(&done).unwrap(), "x\n");
    let attached = daemon.attach(id).unwrap();
    assert!(attached.truncated);
    let mut output = Output::of(attached.pty.reader);
    let text = output.wait_for("the-end");
    // The daemon keeps 4 MiB; what the terminal itself still buffered when the client
    // attached comes after it (Linux: up to some KiB), and so may the shell's next prompt.
    let kept = text.find("the-end").unwrap() + "the-end".len();
    assert!(kept <= (4 << 20) + (64 << 10), "{kept} bytes kept");
    assert!(kept > 3 << 20, "only {kept} bytes kept");
    daemon.end_sessions().unwrap();
}

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(payload);
    frame
}

fn read_frame(socket: &mut UnixStream) -> Vec<u8> {
    let mut len = [0u8; 4];
    socket.read_exact(&mut len).unwrap();
    let mut payload = vec![0u8; u32::from_le_bytes(len) as usize];
    socket.read_exact(&mut payload).unwrap();
    payload
}

/// The hello is the part of the protocol that never changes: tag 1, the request number,
/// then major and minor version. A client of another major version is told so and
/// dropped; the daemon serves on.
#[test]
fn another_protocol_version_is_refused_cleanly() {
    let dir = StateDir::new();
    let daemon = dir.connect();
    let mut socket = UnixStream::connect(Daemon::socket_path(&dir.0)).unwrap();
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut hello = vec![1u8];
    hello.extend_from_slice(&7u64.to_le_bytes());
    hello.extend_from_slice(&999u16.to_le_bytes());
    hello.extend_from_slice(&0u16.to_le_bytes());
    socket.write_all(&frame(&hello)).unwrap();

    let reply = read_frame(&mut socket);
    assert_eq!(reply[0], 3, "a failure");
    assert_eq!(reply[1..9], 7u64.to_le_bytes(), "for the hello");
    let message = String::from_utf8_lossy(&reply[13..]).into_owned();
    assert!(message.contains("999.0"), "{message}");
    assert_eq!(
        socket.read(&mut [0u8; 1]).unwrap(),
        0,
        "the connection is closed"
    );

    // A message it does not know, from a client of its own version, is answered.
    let mut socket = UnixStream::connect(Daemon::socket_path(&dir.0)).unwrap();
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    hello[9..11].copy_from_slice(&1u16.to_le_bytes());
    socket.write_all(&frame(&hello)).unwrap();
    let reply = read_frame(&mut socket);
    assert_eq!((reply[0], &reply[9..11]), (1, &1u16.to_le_bytes()[..]));
    let mut unknown = vec![250u8];
    unknown.extend_from_slice(&8u64.to_le_bytes());
    unknown.extend_from_slice(b"from the future");
    socket.write_all(&frame(&unknown)).unwrap();
    let reply = read_frame(&mut socket);
    assert_eq!((reply[0], &reply[1..9]), (3, &8u64.to_le_bytes()[..]));

    let mut shell = Shell::spawn(&daemon);
    assert_eq!(shell.reported_pid(), shell.child.pid());
    daemon.end_sessions().unwrap();
}

/// One daemon per socket: a second one for the same directory gives up at once, and
/// one that finds the directory open to others refuses to serve it.
#[test]
fn a_second_daemon_gives_way_and_a_shared_directory_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let dir = StateDir::new();
    let daemon = dir.connect();
    let socket = Daemon::socket_path(&dir.0);
    let second = std::process::Command::new(PTYD)
        .arg("--socket")
        .arg(&socket)
        .output()
        .unwrap();
    assert!(second.status.success());
    assert!(second.stdout.is_empty(), "it must not claim to listen");
    assert!(
        daemon.sessions().unwrap().is_empty(),
        "the first daemon serves on"
    );

    let open = StateDir::new();
    std::fs::set_permissions(&open.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    let refused = std::process::Command::new(PTYD)
        .arg("--socket")
        .arg(Daemon::socket_path(&open.0))
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("not a private directory"));
}

/// The processor time of process `pid` so far, in clock ticks.
#[cfg(target_os = "linux")]
fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .collect();
    // The fields after the name: utime and stime are the 12th and 13th.
    fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
}

/// A daemon with no free descriptor cannot accept a connection, which stays in the queue
/// of the socket. The daemon waits for a free descriptor without a busy loop and without
/// a log line for each try, and then serves the client that waited. Linux only: the test
/// lowers the limit of the running daemon (`prlimit`) and reads its descriptors and its
/// processor time in `/proc`.
#[cfg(target_os = "linux")]
#[test]
fn a_daemon_without_a_free_descriptor_waits_quietly() {
    let dir = StateDir::new();
    let log = dir.0.join("ptyd.log");
    let mut started = std::process::Command::new(PTYD)
        .arg("--socket")
        .arg(Daemon::socket_path(&dir.0))
        .stdout(std::process::Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut said = String::new();
    let mut stdout = started.stdout.take().unwrap();
    stdout.read_to_string(&mut said).unwrap();
    assert_eq!(said, "ready\n");
    let pid = started.id();
    let first = Daemon::connect_running(&dir.0).unwrap().unwrap();

    // Room for one more client, which takes two descriptors.
    let open = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .count();
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: a valid pointer to a limit, which outlives the calls.
    unsafe {
        assert_eq!(
            libc::prlimit(
                pid as i32,
                libc::RLIMIT_NOFILE,
                std::ptr::null(),
                &mut limit
            ),
            0
        );
        limit.rlim_cur = open as libc::rlim_t + 2;
        assert_eq!(
            libc::prlimit(
                pid as i32,
                libc::RLIMIT_NOFILE,
                &limit,
                std::ptr::null_mut()
            ),
            0
        );
    }
    let second = Daemon::connect_running(&dir.0).unwrap().unwrap();

    let mut waiting = UnixStream::connect(Daemon::socket_path(&dir.0)).unwrap();
    let mut hello = vec![1u8];
    hello.extend_from_slice(&5u64.to_le_bytes());
    hello.extend_from_slice(&1u16.to_le_bytes());
    hello.extend_from_slice(&0u16.to_le_bytes());
    waiting.write_all(&frame(&hello)).unwrap();
    let before = cpu_ticks(pid);
    std::thread::sleep(std::time::Duration::from_secs(1));
    let spent = cpu_ticks(pid) - before;
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(spent < 10, "{spent} clock ticks of processor time in 1 s");
    assert!(
        logged.lines().count() <= 2,
        "{} log lines",
        logged.lines().count()
    );

    drop(second);
    waiting.set_read_timeout(Some(TIMEOUT)).unwrap();
    assert_eq!(
        read_frame(&mut waiting)[0],
        1,
        "no hello for the client that waited"
    );
    drop(first);
    started.kill().unwrap();
    started.wait().unwrap();
}

/// An empty daemon state of format `format`, as `pytty_pty`'s `remote::state` writes it.
fn empty_state(format: u16) -> Vec<u8> {
    let mut state = b"pytty-ptyd-state".to_vec();
    state.extend_from_slice(&format.to_le_bytes());
    for field in [3u32, 4, 0, 0] {
        // The socket, the lock, no session, no program to reap.
        state.extend_from_slice(&field.to_le_bytes());
    }
    state
}

/// `--resume-check` reads a state from its standard input and says `resume-ok` only when
/// it can resume from it. An older binary ignores the argument, so the word is the proof.
#[test]
fn the_resume_check_reads_the_state() {
    let check = |state: &[u8]| {
        let mut child = std::process::Command::new(PTYD)
            .args(["--ptyd", "--resume-check"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(state).unwrap();
        let output = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success(), stdout)
    };
    assert_eq!(check(&empty_state(1)), (true, "resume-ok\n".to_owned()));
    let (ok, stdout) = check(&empty_state(2));
    assert!(!ok && stdout.is_empty(), "a newer format: {stdout:?}");
    let (ok, stdout) = check(b"not a state");
    assert!(!ok && stdout.is_empty(), "{stdout:?}");
}

// ---- the daemon replaces itself (ADR 0023) -------------------------------------------------

/// A copy of the daemon at another path, as an installed new build: another file. `cp` writes
/// it: a program that another test starts meanwhile would have our open file until its exec,
/// and the copy cannot run while it is open for writing ("Text file busy").
fn new_build(dir: &StateDir, name: &str) -> PathBuf {
    let path = dir.0.join(name);
    let cp = std::process::Command::new("cp")
        .arg(PTYD)
        .arg(&path)
        .status();
    assert!(cp.unwrap().success());
    path
}

/// No process `pid` is left, not even a zombie that waits for its parent.
fn gone(pid: u32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid as i32, 0) != 0 }
}

/// Leave as the app does on quit: stop reading, detach with a snapshot, disconnect.
fn leave(mut shell: Shell, snapshot: &[u8]) -> SessionId {
    let id = shell.child.session().unwrap();
    shell.child.stop_reading();
    shell.output.wait_for_end();
    shell.child.detach(Some(snapshot.to_vec())).unwrap();
    id
}

/// The daemon runs the new build with the same process id, its lock, its scope and its
/// sessions: the next client attaches to the same shell with its snapshot and the output
/// that it wrote meanwhile, and the shell is still a child of the daemon. The new image
/// can replace itself again.
#[test]
fn a_daemon_replaces_itself_and_keeps_its_sessions() {
    let dir = StateDir::new();
    let (go, done) = (dir.fifo("go"), dir.fifo("done"));
    let daemon = dir.connect();
    let daemon_pid = daemon.pid();
    assert_eq!(daemon.protocol(), (1, 11));
    #[cfg(target_os = "linux")]
    let cgroup = std::fs::read_to_string(format!("/proc/{daemon_pid}/cgroup")).unwrap();
    let mut shell = Shell::spawn(&daemon);
    let pid = shell.reported_pid();
    shell.run(&format!(
        "read word < {}; echo kept-$word; echo x > {}",
        go.display(),
        done.display()
    ));
    // The echo of the command line, which a long path can wrap: the shell has it.
    shell.output.wait_for("kept-$word");
    let id = leave(shell, b"the screen");
    std::fs::write(&go, "meanwhile\n").unwrap();
    assert_eq!(std::fs::read_to_string(&done).unwrap(), "x\n");

    let new = new_build(&dir, "pytty-ptyd-new");
    assert_eq!(daemon.upgrade(&dir.0, &new).unwrap(), Upgrade::Replaced);
    drop(daemon);
    let daemon = dir.connect();
    assert_eq!(daemon.pid(), daemon_pid, "another daemon was started");
    assert_eq!(exe_of(daemon_pid), new.canonicalize().unwrap());
    #[cfg(target_os = "linux")]
    {
        let now = std::fs::read_to_string(format!("/proc/{daemon_pid}/cgroup")).unwrap();
        assert_eq!(now, cgroup, "the daemon left its scope");
    }
    assert_eq!(daemon.sessions().unwrap(), [(id, TAG)]);

    // A second daemon still gives way: the lock lives through the exec.
    let second = std::process::Command::new(PTYD)
        .arg("--socket")
        .arg(Daemon::socket_path(&dir.0))
        .output()
        .unwrap();
    assert!(second.status.success() && second.stdout.is_empty());

    let attached = daemon.attach(id).unwrap();
    assert_eq!(attached.snapshot.as_deref(), Some(&b"the screen"[..]));
    let mut shell = Shell::of(attached.pty);
    shell.output.wait_for("kept-meanwhile");
    assert_eq!(shell.reported_pid(), pid);
    shell.run("echo parent=$PPID.");
    shell.output.wait_for(&format!("parent={daemon_pid}."));

    // The new image replaces itself again, and gives the old file back its place.
    let id = leave(shell, b"the second screen");
    let newer = new_build(&dir, "pytty-ptyd-newer");
    assert_eq!(daemon.upgrade(&dir.0, &newer).unwrap(), Upgrade::Replaced);
    drop(daemon);
    let daemon = dir.connect();
    assert_eq!(daemon.pid(), daemon_pid);
    assert_eq!(exe_of(daemon_pid), newer.canonicalize().unwrap());
    let attached = daemon.attach(id).unwrap();
    assert_eq!(
        attached.snapshot.as_deref(),
        Some(&b"the second screen"[..])
    );
    let mut shell = Shell::of(attached.pty);
    assert_eq!(shell.reported_pid(), pid);
    shell.become_plain_program();
    daemon.end_sessions().unwrap();
    assert_eq!(shell.child.wait().unwrap().signal, Some(libc::SIGHUP));
}

/// A program that writes through the replacement loses no line.
#[test]
fn output_in_the_gap_is_not_lost() {
    const LINES: usize = 3000;
    let dir = StateDir::new();
    let go = dir.fifo("go");
    let daemon = dir.connect();
    let mut shell = Shell::spawn(&daemon);
    shell.run(&format!(
        "read word < {}; i=0; while [ $i -lt {LINES} ]; do echo n$i; \
         [ $((i % 100)) -eq 0 ] && sleep 0.05; i=$((i + 1)); done; echo the-end",
        go.display()
    ));
    shell.output.wait_for("the-end"); // the command line's echo: the shell has it
    let id = leave(shell, b"");
    std::fs::write(&go, "go\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let new = new_build(&dir, "pytty-ptyd-new");
    assert_eq!(daemon.upgrade(&dir.0, &new).unwrap(), Upgrade::Replaced);
    drop(daemon);

    let daemon = dir.connect();
    let attached = daemon.attach(id).unwrap();
    assert!(!attached.truncated);
    let mut output = Output::of(attached.pty.reader);
    let text = output.wait_for("\nthe-end");
    let numbers: Vec<usize> = text
        .split_whitespace()
        .filter_map(|word| word.strip_prefix('n')?.parse().ok())
        .collect();
    assert_eq!(numbers, (0..LINES).collect::<Vec<_>>());
    daemon.end_sessions().unwrap();
}

/// The new image waits for the programs: a session's exit status reaches the client that
/// attaches after the replacement, and a program that was hung up just before it and had
/// not ended yet does not stay a zombie.
#[test]
fn the_new_image_waits_for_the_programs() {
    let dir = StateDir::new();
    let go = dir.fifo("go");
    let daemon = dir.connect();
    let mut shell = Shell::spawn(&daemon);
    shell.run(&format!("read word < {}; exit 3", go.display()));
    shell.output.wait_for("exit 3");
    let id = leave(shell, b"");

    let command = Command::new("/bin/sh")
        .arg("-c")
        .arg("trap 'sleep 2; exit 0' HUP; echo ready; while :; do sleep 0.1; done");
    let mut slow = Shell::of(daemon.spawn(&command, PtySize::new(80, 24), TAG).unwrap());
    slow.output.wait_for("ready");
    let slow_pid = slow.child.pid();
    let slow_id = leave(slow, b"");
    daemon.hangup(slow_id).unwrap();
    wait_until("the hung up session is listed", || {
        daemon.sessions().unwrap() == [(id, TAG)]
    });
    assert!(alive(slow_pid), "the program ended before the replacement");

    let new = new_build(&dir, "pytty-ptyd-new");
    assert_eq!(daemon.upgrade(&dir.0, &new).unwrap(), Upgrade::Replaced);
    drop(daemon);
    let daemon = dir.connect();
    wait_until("the hung up program stays a zombie", || gone(slow_pid));

    let attached = daemon.attach(id).unwrap();
    let shell = Shell::of(attached.pty);
    std::fs::write(&go, "end\n").unwrap();
    assert_eq!(shell.child.wait().unwrap().code, Some(3));
}

/// A program that ends while the daemon replaces itself is reaped by the new image, which
/// ends its session as any other. Its exit status does not go to a thread that the `exec`
/// ends: the new image would then find no such child and log the session as lost.
#[test]
fn a_program_that_ends_in_the_gap_is_reaped_by_the_new_image() {
    use std::os::unix::fs::PermissionsExt;
    let dir = StateDir::new();
    let go = dir.fifo("go");
    let daemon = dir.connect();
    let mut shell = Shell::spawn(&daemon);
    let pid = shell.child.pid();
    shell.run(&format!("read word < {}; exit 3", go.display()));
    shell.output.wait_for("exit 3");
    let id = leave(shell, b"");

    // The new build ends the program in its check of the state, while the daemon waits.
    let new = dir.0.join("pytty-ptyd-new");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *--resume-check*) echo end > {}; sleep 0.5;; esac\n\
         exec {PTYD} \"$@\"\n",
        go.display()
    );
    std::fs::write(&new, script).unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(daemon.sessions().unwrap(), [(id, TAG)]);
    assert_eq!(daemon.upgrade(&dir.0, &new).unwrap(), Upgrade::Replaced);
    drop(daemon);

    let daemon = dir.connect();
    wait_until("the session of the ended program is listed", || {
        daemon.sessions().unwrap().is_empty()
    });
    wait_until("the ended program stays a zombie", || gone(pid));
    let log = std::fs::read_to_string(dir.0.join("ptyd.log")).unwrap_or_default();
    assert!(!log.contains("is lost"), "{log}");
}

/// The daemon already runs that file: it says so and does not exec.
#[test]
fn the_same_file_is_not_replaced() {
    let dir = StateDir::new();
    let daemon = dir.connect();
    let id = leave(Shell::spawn(&daemon), b"");
    assert_eq!(
        daemon.upgrade(&dir.0, Path::new(PTYD)).unwrap(),
        Upgrade::Current
    );
    assert!(daemon.is_connected(), "the daemon replaced itself");
    assert_eq!(daemon.sessions().unwrap(), [(id, TAG)]);
    daemon.hangup(id).unwrap();
}

/// Only a daemon that one client holds alone, with no session attached, replaces itself.
#[test]
fn a_busy_daemon_refuses_to_replace_itself() {
    let dir = StateDir::new();
    let new = new_build(&dir, "pytty-ptyd-new");
    let daemon = dir.connect();
    let shell = Shell::spawn(&daemon);
    let error = daemon.upgrade(&dir.0, &new).unwrap_err();
    assert!(error.to_string().contains("attached"), "{error}");

    let id = leave(shell, b"");
    let other = dir.connect();
    let error = daemon.upgrade(&dir.0, &new).unwrap_err();
    assert!(error.to_string().contains("another client"), "{error}");
    assert_eq!(other.sessions().unwrap(), [(id, TAG)]);
    drop(other);
    wait_until("the other client is still counted", || {
        daemon.upgrade(&dir.0, &new).is_ok()
    });
    drop(daemon);
    dir.connect().hangup(id).unwrap();
}

/// A file that is not a daemon of this version fails the check, and the daemon goes on
/// with its sessions, which keep their output: what was read before the failure and what
/// comes after it.
#[test]
fn a_target_that_is_not_a_daemon_is_refused() {
    let dir = StateDir::new();
    let (go, done) = (dir.fifo("go"), dir.fifo("done"));
    let daemon = dir.connect();
    let daemon_pid = daemon.pid();
    let mut shell = Shell::spawn(&daemon);
    let pid = shell.reported_pid();
    shell.run(&format!(
        "for i in 1 2; do read word < {}; echo kept-$word; echo x > {}; done",
        go.display(),
        done.display()
    ));
    // The echo of the command line, which a long path can wrap: the shell has it.
    shell.output.wait_for("kept-$word");
    let id = leave(shell, b"");
    std::fs::write(&go, "before\n").unwrap();
    assert_eq!(std::fs::read_to_string(&done).unwrap(), "x\n");
    for program in ["/bin/true", "/no/such/daemon"] {
        let error = daemon.upgrade(&dir.0, Path::new(program)).unwrap_err();
        assert!(daemon.is_connected(), "{program}: {error}");
    }
    assert_eq!(exe_of(daemon_pid), Path::new(PTYD).canonicalize().unwrap());

    std::fs::write(&go, "after\n").unwrap();
    assert_eq!(std::fs::read_to_string(&done).unwrap(), "x\n");
    let attached = daemon.attach(id).unwrap();
    let mut shell = Shell::of(attached.pty);
    let text = shell.output.wait_for("kept-after");
    assert!(text.contains("kept-before"), "{text:?}");
    assert_eq!(shell.reported_pid(), pid);
    assert_eq!(daemon.pid(), daemon_pid);
    daemon.end_sessions().unwrap();
}

/// `--detach`: the process that was started ends at once, and the daemon that it started
/// says on the same pipe that it listens. A second detached start gives way: its pipe
/// closes with no line.
#[test]
fn a_detached_start_ends_and_leaves_the_daemon_listening() {
    let dir = StateDir::new();
    let start = || {
        let mut starter = std::process::Command::new(PTYD)
            .args(["--ptyd", "--detach", "--socket"])
            .arg(Daemon::socket_path(&dir.0))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = starter.stdout.take().unwrap();
        assert!(starter.wait().unwrap().success());
        let mut said = String::new();
        stdout.read_to_string(&mut said).unwrap();
        (starter.id(), said)
    };
    let (starter, said) = start();
    assert_eq!(said, "ready\n");
    let daemon = Daemon::connect_running(&dir.0)
        .unwrap()
        .expect("no daemon listens");
    assert_ne!(daemon.pid(), starter);
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", daemon.pid())).unwrap();
        let fields: Vec<&str> = stat
            .rsplit_once(')')
            .unwrap()
            .1
            .split_whitespace()
            .collect();
        // The fields after the name: state, parent, process group, session.
        assert_eq!(
            fields[3],
            daemon.pid().to_string(),
            "not in a session of its own"
        );
        let cmdline = std::fs::read(format!("/proc/{}/cmdline", daemon.pid())).unwrap();
        let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
        assert_eq!(args[0], PTYD.as_bytes(), "argv[0] changed");
        assert!(!args.contains(&&b"--detach"[..]), "{args:?}");
    }
    let (_, said) = start();
    assert_eq!(said, "", "a second daemon claims to listen");
    let mut shell = Shell::spawn(&daemon);
    assert_eq!(shell.reported_pid(), shell.child.pid());
    daemon.end_sessions().unwrap();
}
