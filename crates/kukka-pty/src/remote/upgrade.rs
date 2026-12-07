//! The daemon replaces itself with the daemon of the client's build (Linux, ADR 0023). It
//! keeps its process id, so it stays the parent of the programs, and keeps the lock, the
//! systemd scope and the listening socket. The sessions go to the new image in a memory
//! file ([`DaemonState`]).
//!
//! The steps: refuse while it is not the client's alone; freeze the drains and the reaping;
//! write the state; let the new binary check the state; `exec` it with the descriptors
//! open. When the check or the `exec` fails, everything goes on as before.

use std::ffi::{CString, OsString};
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use parking_lot::MutexGuard;

use super::state::{DaemonState, SessionState};
use super::{AnyChild, Drain, Entry, RESUME_OK, Ring, Server};

/// How long the new binary may take to check the state. The programs wait meanwhile when
/// they fill their terminal. Shorter than the 3 s that a client waits for its hello: one
/// that connects meanwhile waits in the queue of the socket for the new image.
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// A session while the daemon replaces itself: nothing reads its terminal and nothing
/// reaps its program.
struct Frozen<'a> {
    entry: &'a Entry,
    _held: MutexGuard<'a, bool>,
    ring: Ring,
}

impl Server {
    /// Replaces the daemon with `program args --resume-fd N`. Returns only when it already
    /// runs `program` (`Ok`), or did not replace itself.
    pub(super) fn replace(&self, program: &Path, args: &[OsString]) -> io::Result<()> {
        let Some(&[socket_fd, lock_fd]) = self.own_fds.get() else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "this agent cannot replace itself",
            ));
        };
        let named =
            |err: io::Error| io::Error::new(err.kind(), format!("{}: {err}", program.display()));
        if same_file(Path::new("/proc/self/exe"), program).map_err(named)? {
            return Ok(());
        }
        // From here on no client comes and no session changes.
        let _accepting = self.accepting.lock();
        let clients = self.clients.lock();
        if *clients > 1 {
            return Err(io::Error::other("another client is connected"));
        }
        let sessions = self.sessions.lock();
        let attached = sessions.values().any(|entry| {
            let state = entry.state.lock();
            state.owner.is_some() || state.hung
        });
        if attached {
            return Err(io::Error::other("a session is attached"));
        }
        let entries: Vec<Arc<Entry>> = sessions.values().cloned().collect();
        let frozen = freeze(&entries);
        let state = DaemonState {
            socket_fd,
            lock_fd,
            sessions: frozen.iter().map(Frozen::state).collect(),
            reap: self.reap_list(&frozen),
        };
        let failure = write_state(&state).and_then(|mut file| {
            check(program, &mut file)?;
            let mut keep = vec![socket_fd, lock_fd];
            keep.extend(state.sessions.iter().map(|session| session.master_fd));
            Err(exec(program, args, &keep, file.as_raw_fd()))
        });
        thaw(frozen);
        failure
    }

    /// The programs that a thread waits for and that no frozen session has: the `exec`
    /// ends those threads, so the new image waits for them.
    fn reap_list(&self, frozen: &[Frozen<'_>]) -> Vec<u32> {
        let kept: Vec<u32> = frozen.iter().map(|f| f.entry.child.pid()).collect();
        let waiting = self.waiting.lock();
        waiting
            .iter()
            .filter(|pid| !kept.contains(pid))
            .copied()
            .collect()
    }
}

/// Stops each drain and holds each child, so that no output and no exit status goes to a
/// thread that the `exec` ends. A session whose program is reaped already is left out: it
/// ends.
fn freeze(entries: &[Arc<Entry>]) -> Vec<Frozen<'_>> {
    entries
        .iter()
        .filter_map(|entry| {
            let AnyChild::Native(child) = &entry.child.0 else {
                return None;
            };
            let held = child.hold()?;
            let drain = entry.state.lock().drain.take();
            Some(Frozen {
                entry,
                _held: held,
                ring: drain.map(Drain::freeze).unwrap_or_default(),
            })
        })
        .collect()
}

/// After a failure: read the terminals again, with what was read before, and let the
/// children be reaped.
fn thaw(frozen: Vec<Frozen<'_>>) {
    for Frozen { entry, _held, ring } in frozen {
        let drain = super::Drain::start_with(&entry.file, ring);
        if let Err(err) = &drain {
            eprintln!(
                "kukka-ptyd: session {:016x} is not read any more: {err}",
                entry.id
            );
        }
        entry.state.lock().drain = drain.ok();
    }
}

impl Frozen<'_> {
    fn state(&self) -> SessionState {
        let entry = self.entry;
        SessionState {
            id: entry.id,
            tag: entry.tag,
            pid: entry.child.pid(),
            master_fd: entry.file.as_raw_fd(),
            output: self.ring.data.iter().copied().collect(),
            truncated: self.ring.truncated,
            snapshot: entry.state.lock().snapshot.clone(),
            modes: entry.modes.lock().clone(),
        }
    }
}

/// The state in a memory file. It counts in the control group of the daemon.
fn write_state(state: &DaemonState) -> io::Result<File> {
    let fd = rustix::fs::memfd_create("kukka-ptyd-state", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut file = File::from(fd);
    file.write_all(&state.encode())?;
    Ok(file)
}

/// `program --ptyd --resume-check` reads the whole state and says that it can resume from
/// it. The exit status alone does not tell: a binary older than this ignores the argument.
fn check(program: &Path, state: &mut File) -> io::Result<()> {
    state.seek(io::SeekFrom::Start(0))?;
    let mut child = std::process::Command::new(program)
        .args(["--ptyd", "--resume-check"])
        .stdin(state.try_clone()?)
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("a piped standard output");
    let (send, said) = mpsc::channel();
    std::thread::Builder::new()
        .name("kukka-ptyd-check".into())
        .spawn(move || {
            let mut words = Vec::new();
            let _ = (&mut stdout).take(64).read_to_end(&mut words);
            let _ = send.send(words);
        })?;
    let deadline = Instant::now() + CHECK_TIMEOUT;
    let said = said.recv_timeout(CHECK_TIMEOUT).unwrap_or_default();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the check of the state did not end in time",
        ));
    };
    if status.success() && said == format!("{RESUME_OK}\n").as_bytes() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "it cannot resume this daemon (check: {status}, {:?})",
        String::from_utf8_lossy(&said)
    )))
}

/// Runs `program args --resume-fd STATE` in this process, with `keep` and `state` open.
/// Returns only when the `exec` failed, with the descriptors as they were.
fn exec(program: &Path, args: &[OsString], keep: &[RawFd], state: RawFd) -> io::Error {
    let c_string = |bytes: &[u8]| CString::new(bytes).map_err(|_| io::Error::other("a NUL byte"));
    let resume = [
        OsString::from("--resume-fd"),
        OsString::from(state.to_string()),
    ];
    let argv = std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .chain(resume.iter().map(OsString::as_os_str))
        .map(|arg| c_string(arg.as_bytes()))
        .collect::<io::Result<Vec<_>>>();
    let argv = match argv {
        Ok(argv) => argv,
        Err(err) => return err,
    };
    let mut pointers: Vec<*const libc::c_char> = argv.iter().map(|arg| arg.as_ptr()).collect();
    pointers.push(std::ptr::null());
    let fds = keep.iter().copied().chain([state]);
    fds.clone().for_each(|fd| close_on_exec(fd, false));
    // SAFETY: `argv` is NUL-terminated strings that outlive the call, and `pointers` ends
    // with a null pointer. The environment is this process's.
    unsafe { libc::execv(pointers[0], pointers.as_ptr()) };
    let err = io::Error::last_os_error();
    fds.for_each(|fd| close_on_exec(fd, true));
    err
}

fn close_on_exec(fd: RawFd, on: bool) {
    // SAFETY: changes only the descriptor flags of a descriptor that this process owns.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        let flags = match on {
            true => flags | libc::FD_CLOEXEC,
            false => flags & !libc::FD_CLOEXEC,
        };
        libc::fcntl(fd, libc::F_SETFD, flags);
    }
}

/// Two paths name the same file: the same device and inode. A package replaces a file
/// with a rename, so a new build is another file even at the same path.
fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    let (a, b) = (std::fs::metadata(a)?, std::fs::metadata(b)?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_is_the_same_device_and_inode() {
        let dir = std::env::temp_dir().join(format!("kukka-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (file, link, copy) = (dir.join("file"), dir.join("link"), dir.join("copy"));
        std::fs::write(&file, "a build").unwrap();
        std::fs::hard_link(&file, &link).unwrap();
        std::fs::copy(&file, &copy).unwrap();
        assert!(same_file(&file, &file).unwrap());
        assert!(same_file(&file, &link).unwrap());
        assert!(!same_file(&file, &copy).unwrap());
        // An update renames the new build over the old one.
        std::fs::rename(&copy, &file).unwrap();
        assert!(!same_file(&file, &link).unwrap());
        assert!(same_file(&file, &dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
