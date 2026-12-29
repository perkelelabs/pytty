//! `[web] dictation`: a command of the user changes dictated text, before the user looks at it and
//! sends it.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

/// A user with a watch in front of the face does not wait longer.
pub const PATIENCE: Duration = Duration::from_secs(15);

/// What `command` writes for `text`, which it gets on its standard input.
pub fn change(command: &str, text: &str, patience: Duration) -> Result<String, String> {
    let mut shell = if cfg!(windows) {
        let mut shell = Command::new("cmd");
        shell.arg("/C");
        shell
    } else {
        let mut shell = Command::new("sh");
        shell.arg("-c");
        shell
    };
    let mut child = shell
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| err.to_string())?;
    let (input, output) = (child.stdin.take(), child.stdout.take());
    let text = text.to_owned();
    let (done, result) = channel();
    std::thread::spawn(move || {
        // A command can end without reading all of it.
        let _ = input.map(|mut input| input.write_all(text.as_bytes()));
        let mut changed = String::new();
        let read = output.map(|mut output| output.read_to_string(&mut changed));
        let _ = done.send(read.transpose().map(|_| changed));
    });
    let Ok(read) = result.recv_timeout(patience) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("it takes too long".into());
    };
    let status = child.wait().map_err(|err| err.to_string())?;
    let changed = read.map_err(|err| err.to_string())?;
    let changed = changed.trim();
    if !status.success() {
        return Err(status.to_string());
    }
    if changed.is_empty() {
        return Err("it writes nothing".into());
    }
    Ok(changed.to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_command_changes_the_text() {
        let changed = change("sed s/comic/commit/", "laita se comic\n", PATIENCE);
        assert_eq!(changed.as_deref(), Ok("laita se commit"));
        // As an argument, for a command that does not read its input. The shell runs nothing of it.
        let changed = change("printf %s \"$(cat)\"", "a $(id) `id`; b", PATIENCE);
        assert_eq!(changed.as_deref(), Ok("a $(id) `id`; b"));
    }

    #[test]
    fn a_command_that_fails_is_an_error() {
        for bad in ["false", "true", "echo a; exit 3"] {
            assert!(change(bad, "text", PATIENCE).is_err(), "{bad}");
        }
        assert!(change("exec cat /dev/zero", "text", Duration::from_millis(50)).is_err());
    }
}
