//! `set_ctty_helper` is process-global, so it lives in its own test binary.
#![cfg(target_os = "macos")]

use std::io::Read;
use std::path::Path;

use kukka_pty::{Command, PtySize, set_ctty_helper, spawn};

#[test]
fn spawns_through_the_helper_the_app_ships() {
    // Rejected before anything is set: not executable, missing.
    let text = std::env::temp_dir().join(format!("kukka-not-a-helper-{}", std::process::id()));
    std::fs::write(&text, "not a program").unwrap();
    assert!(set_ctty_helper(&text).is_err());
    std::fs::remove_file(&text).unwrap();
    assert!(set_ctty_helper(Path::new("/nonexistent/kukka-ctty-exec")).is_err());

    // The helper's calling convention is `helper PROGRAM ARGV0 ARGS...`. This stand-in follows
    // it but skips TIOCSCTTY, so it checks routing only; the real helper is tested elsewhere.
    let dir = std::env::temp_dir().join(format!("kukka-helper-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let helper = dir.join("stand-in");
    std::fs::write(
        &helper,
        "#!/bin/sh\nprog=$1\nshift 2\nexec \"$prog\" \"$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    set_ctty_helper(&helper).unwrap();
    assert!(set_ctty_helper(&helper).is_err(), "set twice");

    let command = Command::new("/bin/sh")
        .arg("-c")
        .arg("echo through-helper; exit 4");
    let mut pty = spawn(&command, PtySize::new(80, 24)).unwrap();
    let mut output = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n @ 1..) = pty.reader.read(&mut buf) {
        output.extend_from_slice(&buf[..n]);
    }
    let status = pty.child.wait().unwrap();
    drop((pty.writer, pty.master));
    std::fs::remove_dir_all(&dir).unwrap();
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("through-helper"), "output: {output:?}");
    assert_eq!(status.code, Some(4));
}
