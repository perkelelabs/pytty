//! The daemon replaces itself with the daemon of the client's build (Linux and macOS,
//! ADR 0023). It keeps its process id, so it stays the parent of the programs, and keeps the
//! lock, the systemd scope (on Linux) and the listening socket. The sessions go to the new
//! image in a memory file ([`DaemonState`]).
//!
//! The steps: refuse while it is not the client's alone; freeze the drains and the reaping;
//! write the state; let the new binary check the state; `exec` it with the descriptors
//! open. When the check or the `exec` fails, everything goes on as before.

use std::ffi::{CString, OsString};
use std::fs::File;
#[cfg(target_os = "linux")]
use std::io::Seek;
#[cfg(not(target_os = "linux"))]
use std::io::Write;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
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

/// Records the identity (device and inode) of the running daemon executable at start.
///
/// On Linux `/proc/self/exe` always names the running file even after an update renames a
/// new file over its path. On macOS `_NSGetExecutablePath` only gives the path, so we capture
/// the device and inode before any update can replace it.
#[cfg(target_os = "linux")]
pub(crate) fn record_self_exe() {}

#[cfg(not(target_os = "linux"))]
static SELF_EXE: std::sync::OnceLock<Option<(u64, u64)>> = std::sync::OnceLock::new();

#[cfg(not(target_os = "linux"))]
pub(crate) fn record_self_exe() {
    let _ = SELF_EXE.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let meta = std::fs::metadata(&exe).ok()?;
        Some((meta.dev(), meta.ino()))
    });
}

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
        if is_running_file(program).map_err(named)? {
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
        let encoded = state.encode();
        let failure = write_state(&encoded).and_then(|mut file| {
            check(program, &encoded, &mut file)?;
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
                "pytty-ptyd: session {:016x} is not read any more: {err}",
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
            external: entry.child.0.is_external(),
        }
    }
}

/// The state in a memory file. On Linux it counts in the control group of the daemon.
#[cfg(target_os = "linux")]
fn write_state(encoded: &[u8]) -> io::Result<File> {
    use std::io::Write;
    let fd = rustix::fs::memfd_create("pytty-ptyd-state", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut file = File::from(fd);
    file.write_all(encoded)?;
    Ok(file)
}

/// The state in an unlinked POSIX shared memory object (macOS has no `memfd_create`).
/// `write()` on a `shm_open` descriptor returns `ENOTSUP` on macOS, so the bytes go in via
/// `ftruncate` + `mmap`.
#[cfg(not(target_os = "linux"))]
fn write_state(encoded: &[u8]) -> io::Result<File> {
    use std::os::fd::FromRawFd;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT_SHM: AtomicU32 = AtomicU32::new(0);
    let pid = std::process::id();
    let mut fd = -1;
    for _ in 0..16 {
        let seq = NEXT_SHM.fetch_add(1, Ordering::Relaxed);
        // macOS limits POSIX shm names to PSHMNAMLEN (31 bytes).
        let name = CString::new(format!("/pytty-ptyd-{pid}-{seq}"))
            .map_err(|_| io::Error::other("invalid shm name"))?;
        // SAFETY: valid NUL-terminated shm name.
        let opened = unsafe {
            libc::shm_open(
                name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
                0o600,
            )
        };
        if opened >= 0 {
            // Unlink at once: the memory object lives only while an open descriptor holds it.
            // SAFETY: valid NUL-terminated shm name.
            unsafe { libc::shm_unlink(name.as_ptr()) };
            fd = opened;
            break;
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    if fd < 0 {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a shared memory object",
        ));
    }
    // SAFETY: newly opened descriptor owned exclusively here.
    let file = unsafe { File::from_raw_fd(fd) };
    // Ensure close-on-exec until `exec` explicitly clears it for the replacement.
    close_on_exec(file.as_raw_fd(), true);

    let len = encoded.len();
    // SAFETY: valid writable shm descriptor.
    if unsafe { libc::ftruncate(file.as_raw_fd(), len as libc::off_t) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if len > 0 {
        // SAFETY: valid shm descriptor sized to at least `len` bytes.
        let mapped = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `mapped` is writable for `len` bytes and does not overlap `encoded`.
        unsafe {
            std::ptr::copy_nonoverlapping(encoded.as_ptr(), mapped.cast::<u8>(), len);
            libc::munmap(mapped, len);
        }
    }
    Ok(file)
}

/// Reads the state that the previous image wrote into descriptor `fd`.
#[cfg(target_os = "linux")]
pub(crate) fn read_state(fd: OwnedFd) -> io::Result<DaemonState> {
    let mut file = File::from(fd);
    // The check of the state read the same file.
    file.seek(io::SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    drop(file);
    DaemonState::decode(&bytes)
}

/// Reads the state from the unlinked POSIX shared memory descriptor `fd` via `fstat` + `mmap`
/// (`read()` fails with `ENOTSUP` on a `shm_open` descriptor on macOS). Falls back to reading
/// if `fd` is a regular file or pipe.
#[cfg(not(target_os = "linux"))]
pub(crate) fn read_state(fd: OwnedFd) -> io::Result<DaemonState> {
    // Defense in depth: `POSIX_SPAWN_SETSIGMASK` already unblocks signals in the new image.
    // SAFETY: `sigemptyset` initializes `empty` before `sigprocmask` reads it.
    unsafe {
        let mut empty = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigemptyset(empty.as_mut_ptr());
        libc::sigprocmask(libc::SIG_SETMASK, empty.as_ptr(), std::ptr::null_mut());
    }
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: valid descriptor and writable `stat` buffer.
    let rc = unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) };
    if rc == 0 {
        // SAFETY: initialized by `fstat`.
        let size = usize::try_from(unsafe { st.assume_init().st_size }).unwrap_or(0);
        if size > 0 {
            // SAFETY: valid descriptor sized to `size` bytes (page-rounded for shm_open;
            // `DaemonState::decode` stops after its known fields).
            let mapped = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    size,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    fd.as_raw_fd(),
                    0,
                )
            };
            if mapped != libc::MAP_FAILED {
                // SAFETY: `mapped` is readable for `size` bytes until `munmap`.
                let slice = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>(), size) };
                let decoded = DaemonState::decode(slice);
                // SAFETY: `mapped` was returned by `mmap` with length `size`.
                unsafe { libc::munmap(mapped, size) };
                drop(fd);
                return decoded;
            }
        }
    }
    let mut file = File::from(fd);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    drop(file);
    DaemonState::decode(&bytes)
}

/// `program --ptyd --resume-check` reads the whole state and says that it can resume from
/// it. The exit status alone does not tell: a binary older than this ignores the argument.
fn check(program: &Path, encoded: &[u8], state: &mut File) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let mut child = {
        let _ = encoded;
        state.seek(io::SeekFrom::Start(0))?;
        std::process::Command::new(program)
            .args(["--ptyd", "--resume-check"])
            .stdin(state.try_clone()?)
            .stdout(std::process::Stdio::piped())
            .spawn()?
    };
    #[cfg(not(target_os = "linux"))]
    let mut child = {
        let _ = state;
        let mut child = std::process::Command::new(program)
            .args(["--ptyd", "--resume-check"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("a piped standard input");
        let payload = encoded.to_vec();
        std::thread::Builder::new()
            .name("pytty-ptyd-check-in".into())
            .spawn(move || {
                let _ = stdin.write_all(&payload);
            })?;
        child
    };

    let mut stdout = child.stdout.take().expect("a piped standard output");
    let (send, said) = mpsc::channel();
    std::thread::Builder::new()
        .name("pytty-ptyd-check".into())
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
#[cfg(target_os = "linux")]
fn exec(program: &Path, args: &[OsString], keep: &[RawFd], state: RawFd) -> io::Error {
    let argv = match build_argv(program, args, state) {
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

/// Runs `program args --resume-fd STATE` in this process via `posix_spawn` with
/// `POSIX_SPAWN_SETEXEC | POSIX_SPAWN_CLOEXEC_DEFAULT` (macOS, ADR 0023).
#[cfg(target_vendor = "apple")]
fn exec(program: &Path, args: &[OsString], keep: &[RawFd], state: RawFd) -> io::Error {
    use std::mem::MaybeUninit;

    // `<sys/spawn.h>`: `#define POSIX_SPAWN_SETEXEC 0x0040` (missing from the libc crate).
    const POSIX_SPAWN_SETEXEC: libc::c_short = 0x0040;
    const POSIX_SPAWN_CLOEXEC_DEFAULT: libc::c_short =
        libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short;

    unsafe extern "C" {
        fn posix_spawn_file_actions_addinherit_np(
            actions: *mut libc::posix_spawn_file_actions_t,
            fd: libc::c_int,
        ) -> libc::c_int;
        fn _NSGetEnviron() -> *mut *mut *mut libc::c_char;
    }

    struct Attr(libc::posix_spawnattr_t);
    impl Drop for Attr {
        fn drop(&mut self) {
            // SAFETY: initialized by `posix_spawnattr_init`.
            unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
        }
    }
    struct Actions(libc::posix_spawn_file_actions_t);
    impl Drop for Actions {
        fn drop(&mut self) {
            // SAFETY: initialized by `posix_spawn_file_actions_init`.
            unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
        }
    }
    let check_rc = |rc: libc::c_int| -> io::Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(rc))
        }
    };

    let argv = match build_argv(program, args, state) {
        Ok(argv) => argv,
        Err(err) => return err,
    };
    let mut pointers: Vec<*mut libc::c_char> =
        argv.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    pointers.push(std::ptr::null_mut());

    // Keep standard descriptors (if open), all session/socket/lock fds, and `state`.
    let mut inherit: Vec<RawFd> = Vec::with_capacity(keep.len() + 4);
    for fd in [0, 1, 2] {
        // SAFETY: queries descriptor flags only.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0 {
            inherit.push(fd);
        }
    }
    for fd in keep.iter().copied().chain([state]) {
        if !inherit.contains(&fd) {
            inherit.push(fd);
        }
    }

    // XNU rejects `addinherit_np` with `EBADF` when `FD_CLOEXEC` is set on the descriptor, so
    // save the flags and clear `FD_CLOEXEC` until `posix_spawn` succeeds or fails.
    let saved_flags: Vec<(RawFd, libc::c_int)> = inherit
        .iter()
        .map(|&fd| {
            // SAFETY: queries descriptor flags only.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags >= 0 && (flags & libc::FD_CLOEXEC) != 0 {
                // SAFETY: clears FD_CLOEXEC on an owned descriptor.
                unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) };
            }
            (fd, flags)
        })
        .collect();

    let restore_fds = || {
        for &(fd, flags) in &saved_flags {
            if flags >= 0 {
                // SAFETY: restores the descriptor's previous flags.
                unsafe { libc::fcntl(fd, libc::F_SETFD, flags) };
            }
        }
    };

    let setup = (|| -> io::Result<(Attr, Actions)> {
        let mut raw_attr = MaybeUninit::<libc::posix_spawnattr_t>::uninit();
        // SAFETY: uninitialized buffer passed to init.
        check_rc(unsafe { libc::posix_spawnattr_init(raw_attr.as_mut_ptr()) })?;
        // SAFETY: initialized by `posix_spawnattr_init`.
        let mut attr = Attr(unsafe { raw_attr.assume_init() });

        let mut raw_actions = MaybeUninit::<libc::posix_spawn_file_actions_t>::uninit();
        // SAFETY: uninitialized buffer passed to init.
        check_rc(unsafe { libc::posix_spawn_file_actions_init(raw_actions.as_mut_ptr()) })?;
        // SAFETY: initialized by `posix_spawn_file_actions_init`.
        let mut actions = Actions(unsafe { raw_actions.assume_init() });

        let flags = POSIX_SPAWN_SETEXEC
            | POSIX_SPAWN_CLOEXEC_DEFAULT
            | libc::POSIX_SPAWN_SETSIGMASK as libc::c_short;
        // SAFETY: initialized `attr`.
        check_rc(unsafe { libc::posix_spawnattr_setflags(&mut attr.0, flags) })?;

        let mut empty = MaybeUninit::<libc::sigset_t>::uninit();
        // SAFETY: initializes `empty` before `setsigmask` reads it.
        unsafe { libc::sigemptyset(empty.as_mut_ptr()) };
        // SAFETY: initialized `attr` and `empty`.
        check_rc(unsafe { libc::posix_spawnattr_setsigmask(&mut attr.0, empty.as_ptr()) })?;

        for &fd in &inherit {
            // SAFETY: initialized `actions` and open descriptor `fd`.
            check_rc(unsafe { posix_spawn_file_actions_addinherit_np(&mut actions.0, fd) })?;
        }
        Ok((attr, actions))
    })();

    let (attr, actions) = match setup {
        Ok(pair) => pair,
        Err(err) => {
            restore_fds();
            return err;
        }
    };

    // Block signals while replacing the image; `POSIX_SPAWN_SETSIGMASK` unblocks them in the
    // new image atomically.
    let mut all = MaybeUninit::<libc::sigset_t>::uninit();
    let mut prev = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: initializes `all` and saves the previous mask in `prev`.
    unsafe {
        libc::sigfillset(all.as_mut_ptr());
        libc::pthread_sigmask(libc::SIG_SETMASK, all.as_ptr(), prev.as_mut_ptr());
    }

    // SAFETY: `pointers` is a NULL-terminated array of NUL-terminated C strings alive across
    // the call, `actions` and `attr` are initialized, and `_NSGetEnviron` returns the current
    // process environment pointer.
    let rc = unsafe {
        let envp = *_NSGetEnviron();
        libc::posix_spawn(
            std::ptr::null_mut(),
            pointers[0],
            &actions.0,
            &attr.0,
            pointers.as_ptr(),
            envp,
        )
    };

    // Reached only when `posix_spawn` failed.
    // SAFETY: `prev` was populated by `pthread_sigmask` above.
    unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, prev.as_ptr(), std::ptr::null_mut());
    }
    restore_fds();
    io::Error::from_raw_os_error(rc)
}

fn build_argv(program: &Path, args: &[OsString], state: RawFd) -> io::Result<Vec<CString>> {
    let c_string = |bytes: &[u8]| CString::new(bytes).map_err(|_| io::Error::other("a NUL byte"));
    let resume = [
        OsString::from("--resume-fd"),
        OsString::from(state.to_string()),
    ];
    std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .chain(resume.iter().map(OsString::as_os_str))
        .map(|arg| c_string(arg.as_bytes()))
        .collect()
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

/// Whether `program` is the exact file this daemon is already running.
#[cfg(target_os = "linux")]
fn is_running_file(program: &Path) -> io::Result<bool> {
    same_file(Path::new("/proc/self/exe"), program)
}

#[cfg(not(target_os = "linux"))]
fn is_running_file(program: &Path) -> io::Result<bool> {
    let target = std::fs::metadata(program)?;
    let self_id = SELF_EXE.get().and_then(|id| *id).or_else(|| {
        let exe = std::env::current_exe().ok()?;
        let meta = std::fs::metadata(&exe).ok()?;
        Some((meta.dev(), meta.ino()))
    });
    Ok(self_id == Some((target.dev(), target.ino())))
}

/// Two paths name the same file: the same device and inode. A package replaces a file
/// with a rename, so a new build is another file even at the same path.
#[cfg(any(target_os = "linux", test))]
fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    let (a, b) = (std::fs::metadata(a)?, std::fs::metadata(b)?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_is_the_same_device_and_inode() {
        let dir = std::env::temp_dir().join(format!("pytty-same-{}", std::process::id()));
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
