use std::io::Read;
#[cfg(unix)]
use std::io::Write;

use kukka_pty::{Command, PtySize, spawn};

fn read_to_end(mut reader: impl Read) -> String {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(err) => panic!("read failed: {err}"),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(unix)]
fn sh(script: &str) -> Command {
    Command::new("/bin/sh").arg("-c").arg(script)
}

#[cfg(windows)]
fn sh(script: &str) -> Command {
    Command::new("cmd.exe").arg("/c").arg(script)
}

#[test]
fn runs_command_and_reports_exit_code() {
    let pty = spawn(&sh("echo hello && exit 3"), PtySize::new(80, 24)).unwrap();
    let output = std::thread::spawn(move || read_to_end(pty.reader));
    let status = pty.child.wait().unwrap();
    // The reader only ends once the terminal closes; keep the writer and master alive
    // until then like a real session does.
    let output = output.join().unwrap();
    drop((pty.writer, pty.master));
    assert!(output.contains("hello"), "output: {output:?}");
    assert_eq!(status.code, Some(3));
    assert_eq!(pty.child.exit_status(), Some(status));
}

#[cfg(unix)]
#[test]
fn sets_terminal_environment_and_size() {
    let size = PtySize {
        cols: 100,
        rows: 30,
        cell_width: 8,
        cell_height: 16,
    };
    let pty = spawn(
        &sh("echo \"$TERM $COLORTERM $TERM_PROGRAM\"; stty size"),
        size,
    )
    .unwrap();
    let output = read_to_end(pty.reader);
    assert!(
        output.contains("xterm-256color truecolor kukka"),
        "output: {output:?}"
    );
    assert!(output.contains("30 100"), "output: {output:?}");
    assert!(pty.child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn resize_reaches_the_child() {
    // The child reports its size each time it gets SIGWINCH, then reads one line to exit.
    let script = "trap 'stty size' WINCH; echo ready; read line; stty size";
    let mut pty = spawn(&sh(script), PtySize::new(80, 24)).unwrap();
    let mut reader = pty.reader;
    let mut seen = String::new();
    let mut buf = [0u8; 1024];
    while !seen.contains("ready") {
        let n = reader.read(&mut buf).unwrap();
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    pty.master.resize(PtySize::new(120, 40)).unwrap();
    pty.writer.write_all(b"\n").unwrap();
    let rest = read_to_end(reader);
    assert!(rest.contains("40 120"), "output: {rest:?}");
    assert!(pty.child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn hangup_ends_the_child() {
    let pty = spawn(
        &sh("echo ready; while :; do read x; done"),
        PtySize::new(80, 24),
    )
    .unwrap();
    let mut reader = pty.reader;
    let mut seen = String::new();
    let mut buf = [0u8; 1024];
    while !seen.contains("ready") {
        let n = reader.read(&mut buf).unwrap();
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    pty.child.hangup().unwrap();
    let status = pty.child.wait().unwrap();
    assert_eq!(status.signal, Some(1), "SIGHUP");
    // Hanging up a reaped child is a no-op.
    pty.child.hangup().unwrap();
}
