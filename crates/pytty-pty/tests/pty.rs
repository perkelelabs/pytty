use std::io::Read;
#[cfg(unix)]
use std::io::Write;

use pytty_pty::{Command, PtySize, spawn};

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

/// Outside a Flatpak, this machine is the host.
#[cfg(unix)]
#[test]
fn programs_on_the_host_start_directly_outside_flatpak() {
    use std::sync::mpsc::channel;

    let output = std::env::temp_dir().join(format!("pytty-host-{}", std::process::id()));
    let _ = std::fs::remove_file(&output);
    let argv = |program: &str| {
        let script = r#"printf %s "$1" > "$2.part" && mv "$2.part" "$2""#;
        [program, "-c", script, "sh", "a b", output.to_str().unwrap()].map(String::from)
    };
    let (failed, failure) = channel();
    pytty_pty::spawn_on_host(&argv("/bin/sh"), move |err| failed.send(err).unwrap()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !output.exists() {
        assert!(std::time::Instant::now() < deadline, "did not start");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "a b");
    assert!(failure.try_recv().is_err());
    let _ = std::fs::remove_file(&output);

    assert!(pytty_pty::spawn_on_host(&argv("/no/such/program"), |_| {}).is_err());
    assert!(pytty_pty::spawn_on_host(&[], |_| {}).is_err());
}

#[cfg(unix)]
#[test]
fn a_program_on_the_host_that_ends_with_an_error_is_reported() {
    use std::sync::mpsc::channel;

    let run = |script: &str| {
        let (failed, failure) = channel();
        let argv = ["/bin/sh", "-c", script].map(String::from);
        pytty_pty::spawn_on_host(&argv, move |err| failed.send(err).unwrap()).unwrap();
        // The sender goes when the program has ended.
        failure
            .recv_timeout(std::time::Duration::from_secs(10))
            .ok()
    };
    assert_eq!(run("exit 3").as_deref(), Some("exit status 3"));
    assert_eq!(run("kill -TERM $$").as_deref(), Some("signal 15"));
    assert_eq!(run("exit 0"), None);
}

#[cfg(unix)]
fn sh(script: &str) -> Command {
    Command::new("/bin/sh").arg("-c").arg(script)
}

#[cfg(windows)]
fn sh(script: &str) -> Command {
    Command::new("cmd.exe").arg("/c").arg(script)
}

/// Wine runs ConPTY, but its clients get no console handles and print nothing.
#[cfg(windows)]
fn under_wine() -> bool {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::core::{s, w};
    // SAFETY: both names are static NUL-terminated strings; ntdll is always loaded.
    unsafe {
        GetModuleHandleW(w!("ntdll.dll"))
            .is_ok_and(|ntdll| GetProcAddress(ntdll, s!("wine_get_version")).is_some())
    }
}

#[cfg(not(windows))]
fn under_wine() -> bool {
    false
}

#[test]
fn runs_command_and_reports_exit_code() {
    if under_wine() {
        return;
    }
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
        output.contains("xterm-256color truecolor pytty"),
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

/// An interactive shell runs each command as its own foreground job: the terminal knows
/// which process is in front and where it works.
#[cfg(unix)]
#[test]
fn reports_the_foreground_process_and_its_directory() {
    use std::time::{Duration, Instant};

    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let command = Command::new("/bin/sh")
        .arg("-i")
        .env("PS1", "$ ")
        .env("ENV", "")
        .cwd(&dir);
    let mut pty = spawn(&command, PtySize::new(80, 24)).unwrap();
    // Keep draining the output so the shell never blocks on a full terminal.
    let reader = std::thread::spawn(move || read_to_end(pty.reader));
    let shell = pty.child.pid();
    let wait_for = |what: &str, done: &dyn Fn(&pytty_pty::ProcessInfo) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(process) = pty.master.foreground_process(&pty.child)
                && done(&process)
            {
                return process;
            }
            assert!(Instant::now() < deadline, "no {what}");
            std::thread::yield_now();
        }
    };
    // The shell, once it runs (a moment before, the process is still pytty's exec helper).
    let idle = wait_for("idle shell", &|p| p.pid == shell && p.name.ends_with("sh"));
    assert!(idle.name.ends_with("sh"), "{idle:?}");
    assert_eq!(pytty_pty::process_cwd(shell), Some(dir.clone()));
    pty.writer.write_all(b"sleep 30\n").unwrap();
    let job = wait_for("sleep in front", &|p| p.name == "sleep");
    assert_ne!(job.pid, shell);
    assert_eq!(pytty_pty::process_cwd(job.pid), Some(dir));
    assert!(pytty_pty::hostname().is_some());
    pty.child.hangup().unwrap();
    pty.child.wait().unwrap();
    drop((pty.writer, pty.master));
    reader.join().unwrap();
}

/// On macOS the name of a program is the file that the kernel ran: through a symlink
/// `claude` (the installer of Claude Code links it to `versions/<version>`) the name is
/// that of the file, and `names` adds the name of the symlink from `argv[0]`.
#[cfg(target_vendor = "apple")]
#[test]
fn names_have_the_name_of_the_symlink_that_started_the_program() {
    use std::time::{Duration, Instant};

    let dir = std::env::temp_dir().join(format!("pytty-names-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join("claude");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink("/bin/sleep", &link).unwrap();
    let pty = spawn(&Command::new(&link).arg("30"), PtySize::new(80, 24)).unwrap();
    let reader = std::thread::spawn(move || read_to_end(pty.reader));
    let deadline = Instant::now() + Duration::from_secs(10);
    // The exec helper holds the terminal for a moment before it runs the program.
    let process = loop {
        if let Some(process) = pty.master.foreground_process(&pty.child)
            && process.name == "sleep"
        {
            break process;
        }
        assert!(Instant::now() < deadline, "sleep never had the terminal");
        std::thread::yield_now();
    };
    assert_eq!(process.names(), ["sleep", "claude"]);
    pty.child.hangup().unwrap();
    pty.child.wait().unwrap();
    drop((pty.writer, pty.master));
    reader.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The PTY is the controlling terminal of the program itself, not only of shells that take
/// one (interactive shells may claim it themselves): the terminal knows `sleep` as its
/// foreground process group from the start.
#[cfg(unix)]
#[test]
fn the_terminal_controls_a_program_without_a_shell() {
    use std::time::{Duration, Instant};

    let command = Command::new("sleep").arg("30");
    let pty = spawn(&command, PtySize::new(80, 24)).unwrap();
    let reader = std::thread::spawn(move || read_to_end(pty.reader));
    let deadline = Instant::now() + Duration::from_secs(10);
    // On macOS the exec helper holds the terminal for a moment before it runs `sleep`.
    let mut seen = None;
    let process = loop {
        if let Some(process) = pty.master.foreground_process(&pty.child) {
            if process.name == "sleep" {
                break process;
            }
            seen = Some(process);
        }
        assert!(
            Instant::now() < deadline,
            "sleep never had the terminal; last seen: {seen:?}"
        );
        std::thread::yield_now();
    };
    assert_eq!(process.pid, pty.child.pid());
    pty.child.hangup().unwrap();
    pty.child.wait().unwrap();
    drop((pty.writer, pty.master));
    reader.join().unwrap();
}
