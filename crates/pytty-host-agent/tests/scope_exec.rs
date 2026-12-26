//! The `--scope-exec` launcher, run as the built agent binary.

// The agent does its work only on Linux.
#![cfg(target_os = "linux")]

use std::process::{Command, Output, Stdio};

fn scope_exec(path: Option<&str>, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pytty-host-agent"));
    command.arg("--scope-exec").args(args);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    command.output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// An empty `PATH` hides `busctl`, so the launcher has no user manager to ask.
#[test]
fn starts_the_program_with_the_given_argv0_without_a_user_manager() {
    let output = scope_exec(Some(""), &["/bin/sh", "pytty-test", "-c", "echo $0"]);
    assert_eq!(stdout(&output), "pytty-test\n");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn starts_the_program_with_sigpipe_at_its_default() {
    let output = scope_exec(Some(""), &["/bin/cat", "cat", "/proc/self/status"]);
    let status = stdout(&output);
    let mask = status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .unwrap();
    let mask = u64::from_str_radix(mask.trim(), 16).unwrap();
    const SIGPIPE: u32 = 13;
    assert_eq!(mask & (1 << (SIGPIPE - 1)), 0, "SigIgn is {mask:x}");
}

#[test]
fn exits_with_127_when_the_program_does_not_start() {
    let output = scope_exec(Some(""), &["/no/such/program", "x"]);
    assert_eq!(output.status.code(), Some(127));
    assert!(String::from_utf8_lossy(&output.stderr).contains("/no/such/program"));
}

#[test]
fn exits_with_usage_when_arguments_are_missing() {
    let output = scope_exec(None, &["/bin/sh"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage"));
}

fn user_manager_answers() -> bool {
    Command::new("busctl")
        .args([
            "--user",
            "--timeout=1",
            "status",
            "org.freedesktop.systemd1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[test]
fn puts_the_program_in_a_scope_of_the_pytty_slice() {
    if !user_manager_answers() {
        eprintln!("skipped: busctl cannot reach the systemd user manager");
        return;
    }
    let output = scope_exec(None, &["/bin/cat", "cat", "/proc/self/cgroup"]);
    let cgroup = stdout(&output);
    println!("{cgroup}");
    assert!(
        cgroup.contains("app-com.perkelelabs.PyTTY.slice/pytty-spawn-"),
        "cgroup is {cgroup}"
    );
}
