//! Copies a file to the machine of a connection. The protocol has no request for this, so a
//! short-lived session receives it: that works with each transport and each server version.

use std::io::{self, Read, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::{SessionBridge, TyttyyConnection};
use crate::{Pty, PtySize};

/// Bytes of the file in one block. A multiple of 3, so that only the last block has padding.
const BLOCK: usize = 192 * 1024;
/// The longest silence of the other machine.
const SILENCE: Duration = Duration::from_secs(30);
const SIGKILL: i32 = 9;

/// `$1` is the name, `$2` the length of the base64 text, `$3` that of a block, `$4` the size
/// of the file. It writes one `@` when it is ready and one after each block. The next block
/// comes only then, because `head` of macOS can read more than it gives. Then it writes the
/// path between two newlines. Files older than 30 days go: an agent can come back to a file.
const RECEIVE: &str = r#"
exec 2>/dev/null
stty raw -echo || exit 1
umask 077
d=${XDG_STATE_HOME:-$HOME/.local/state}/pytty/pasted
mkdir -p "$d" || exit 1
find "$d" -mindepth 1 -maxdepth 1 -type d -mtime +30 -exec rm -rf {} +
d=$(mktemp -d "$d/XXXXXXXX") || exit 1
exec 3>&1
printf @ >&3
n=$2
while [ "$n" -gt 0 ]; do
  b=$3
  [ "$n" -lt "$b" ] && b=$n
  head -c "$b" || break
  n=$((n - b))
  printf @ >&3
done | base64 -d > "$d/$1"
if [ "$(wc -c < "$d/$1")" -ne "$4" ]; then
  rm -rf "$d"
  exit 1
fi
printf '\n%s\n' "$d/$1"
"#;

/// Runs `"$@"` and writes its output and its exit status, each with a NUL behind it. A program of the
/// user can be in a folder that only the login shell knows.
const RUN: &str = r#"
stty raw -echo 2>/dev/null
PATH="$HOME/.local/bin:$PATH:/usr/local/bin:/opt/homebrew/bin"
out=$("$@" 2>&1 </dev/null)
printf '%s\000%s\000' "$out" "$?"
"#;

/// What the session wrote and nobody took yet.
struct Answers<'a> {
    bridge: &'a SessionBridge,
    unread: Vec<u8>,
}

impl Answers<'_> {
    /// Everything up to the first `end`, without it.
    fn until(&mut self, end: u8) -> io::Result<Vec<u8>> {
        let deadline = Instant::now() + SILENCE;
        loop {
            if let Some(at) = self.unread.iter().position(|&byte| byte == end) {
                let mut found: Vec<u8> = self.unread.drain(..=at).collect();
                found.pop();
                return Ok(found);
            }
            let mut st = self.bridge.state.lock();
            let chunk = st.initial_replay.pop_front().or_else(|| {
                loop {
                    match st.chunks.pop_front()? {
                        super::StreamItem::Data(data) => break Some(data),
                        super::StreamItem::Resize(_) | super::StreamItem::Status(..) => continue,
                    }
                }
            });
            if let Some(chunk) = chunk {
                self.unread.extend(chunk);
            } else if st.eof {
                return Err(io::Error::other("the command on the machine ended early"));
            } else if self.bridge.cv.wait_until(&mut st, deadline).timed_out() {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
    }
}

impl TyttyyConnection {
    /// Writes `data` to a new file `name` in the state directory of pytty on this machine,
    /// and returns its path there. `name` is one file name, without a `/`. This function
    /// waits for the network: do not call it on the UI thread. Control characters in the
    /// name become `_`: the answer is one line, and a paste of the path would run a newline.
    pub fn put_file(self: &Arc<Self>, name: &str, mut data: &[u8]) -> io::Result<String> {
        let size = data.len() as u64;
        self.put_file_from(name, &mut data, size)
    }

    /// As [`Self::put_file`], with the `size` bytes that `data` gives.
    pub fn put_file_from(
        self: &Arc<Self>,
        name: &str,
        data: &mut dyn Read,
        size: u64,
    ) -> io::Result<String> {
        if name.is_empty() || name.contains(['/', '\0']) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = name.replace(char::is_control, "_");
        let text_len = size.div_ceil(3) * 4;
        let command = [
            "/bin/sh",
            "-c",
            RECEIVE,
            "pytty-receive",
            &name,
            &text_len.to_string(),
            &(BLOCK / 3 * 4).to_string(),
            &size.to_string(),
        ]
        .map(str::to_owned);
        let (id, mut pty) =
            self.spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])?;
        let bridge = self
            .sessions
            .lock()
            .get(&id)
            .and_then(std::sync::Weak::upgrade);
        let path = bridge
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
            .and_then(|bridge| {
                let mut answers = Answers {
                    bridge: &bridge,
                    unread: Vec::new(),
                };
                answers.until(b'@')?;
                let mut left = size;
                let mut block = vec![0; BLOCK];
                while left > 0 {
                    let block = &mut block[..left.min(BLOCK as u64) as usize];
                    data.read_exact(block)?;
                    left -= block.len() as u64;
                    pty.writer.write_all(STANDARD.encode(block).as_bytes())?;
                    answers.until(b'@')?;
                }
                answers.until(b'\n')?;
                String::from_utf8(answers.until(b'\n')?).map_err(io::Error::other)
            });
        self.end_receiver(&id, &pty);
        path
    }

    /// Runs a short command without input on this machine and returns its exit status with its
    /// output and its errors. 127: the machine has no such program. This function waits for the
    /// command: do not call it on the UI thread.
    pub fn run(self: &Arc<Self>, command: &[&str]) -> io::Result<(i32, String)> {
        // The name of the receiver keeps the session out of the lists of all pyttys.
        let command: Vec<String> = (["/bin/sh", "-c", RUN, super::RECEIVER].iter())
            .chain(command)
            .map(|&word| word.to_owned())
            .collect();
        let (id, pty) =
            self.spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])?;
        let bridge = (self.sessions.lock().get(&id)).and_then(std::sync::Weak::upgrade);
        let answer = bridge
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
            .and_then(|bridge| {
                let mut answers = Answers {
                    bridge: &bridge,
                    unread: Vec::new(),
                };
                let output = answers.until(0)?;
                let status = answers.until(0)?;
                let status = String::from_utf8_lossy(&status).parse();
                let output = String::from_utf8_lossy(&output).into_owned();
                Ok((status.map_err(io::Error::other)?, output))
            });
        self.end_receiver(&id, &pty);
        answer
    }

    /// The session must not stay in the list of the machine. The server keeps one that has a
    /// client, although it answers that it forgot it: so detach first.
    fn end_receiver(self: &Arc<Self>, id: &str, pty: &Pty) {
        let _ = pty.child.detach(None);
        let _ = self.kill(id, SIGKILL);
        // The server refuses to forget a session until it saw its end.
        for _ in 0..20 {
            match self.forget(id) {
                Err(_) if self.is_connected() => std::thread::sleep(Duration::from_millis(50)),
                _ => break,
            }
        }
    }
}
