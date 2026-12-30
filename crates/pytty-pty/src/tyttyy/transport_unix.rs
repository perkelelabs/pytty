//! The transport: a command as a child process with `posix_spawn` (ADR 0015), or a socket.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read as _};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use rustix::io::FdFlags;
use rustix::process::{Pid, Signal, WaitOptions};

use crate::dial::dial;

/// The end of the standard error to keep.
const ERROR_BYTES: usize = 4096;
/// How long to wait for the rest of the standard error of a command that failed.
const ERROR_WAIT: Duration = Duration::from_millis(500);

/// How long the serial port of a virtual machine stays closed before the next connection.
const PORT_PAUSE: Duration = Duration::from_millis(500);
/// How long a machine of the network can take to answer.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// `tyttyy listen` sends a ping every 20 seconds: a longer silence is a dead network.
const SILENCE: Duration = Duration::from_secs(60);
/// How long the network can take none of what is written.
const SEND_WAIT: Duration = Duration::from_secs(20);

pub(super) type Input = File;

/// A transport that is no command.
#[derive(Debug, PartialEq)]
enum Socket<'a> {
    /// `["unix", "<path>"]`: `tyttyy serve` answers at the other end. An app that cannot start
    /// processes (iOS) uses it for its virtual machine.
    Unix(&'a str),
    /// `["tcp", "<host>:<port>"]`: `tyttyy listen` on another machine of the tailnet.
    Tcp(&'a str),
}

impl<'a> Socket<'a> {
    fn of(transport: &'a [String]) -> Option<Self> {
        match transport {
            [scheme, path] if scheme == "unix" => Some(Self::Unix(path)),
            [scheme, address] if scheme == "tcp" => Some(Self::Tcp(address)),
            _ => None,
        }
    }

    fn connect(&self) -> io::Result<OwnedFd> {
        let socket: OwnedFd = match self {
            Self::Unix(path) => UnixStream::connect(path)?.into(),
            Self::Tcp(address) => dial(address, CONNECT_WAIT)?,
        };
        // An answer that does not come must not stop the process with a signal.
        #[cfg(target_vendor = "apple")]
        rustix::net::sockopt::set_socket_nosigpipe(&socket, true)?;
        Ok(socket)
    }
}

/// Before a new connection of `transport`: the serial port of a virtual machine takes one
/// connection at a time, and its `tyttyy serve` must see the end of the old one.
pub(super) fn end_old(transport: &[String], old: impl FnOnce() -> bool) {
    if matches!(Socket::of(transport), Some(Socket::Unix(_))) && old() {
        std::thread::sleep(PORT_PAUSE);
    }
}

/// What the command wrote to its standard error, and whether that ended.
type ErrorOutput = Arc<(Mutex<(Vec<u8>, bool)>, Condvar)>;

/// The running transport.
pub(super) enum Process {
    Command(Running),
    Socket(OwnedFd),
}

/// The running transport command.
pub(super) struct Running {
    pid: Pid,
    errors: ErrorOutput,
}

impl Process {
    /// Whether it ended (a command is reaped then).
    pub(super) fn ended(&mut self) -> bool {
        match self {
            Self::Command(running) => matches!(
                rustix::process::waitpid(Some(running.pid), WaitOptions::NOHANG),
                Ok(Some(_))
            ),
            Self::Socket(_) => {
                self.terminate();
                true
            }
        }
    }

    pub(super) fn terminate(&mut self) {
        match self {
            Self::Command(running) => {
                let _ = rustix::process::kill_process(running.pid, Signal::TERM);
                // It needs a moment to end, and a caller can be the UI thread.
                let _ = crate::unix::reap_in_background(running.pid, |_| {});
            }
            // The reader thread has a copy: only a shutdown ends the connection.
            Self::Socket(socket) => {
                let _ = rustix::net::shutdown(socket, rustix::net::Shutdown::Both);
            }
        }
    }

    /// The end of what it wrote to its standard error: why `ssh` could not connect. A GUI
    /// app has no console where the user could read it.
    pub(super) fn error_output(&self) -> Option<String> {
        let Self::Command(running) = self else {
            return None;
        };
        let (state, ended) = &*running.errors;
        let mut state = state.lock();
        ended.wait_while_for(&mut state, |(_, ended)| !*ended, ERROR_WAIT);
        let text = String::from_utf8_lossy(&state.0).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}

/// Start or connect `args`; its standard input and output are the returned files.
pub(super) fn spawn(args: &[String]) -> io::Result<(Process, File, File)> {
    if let Some(socket) = Socket::of(args) {
        let network = matches!(socket, Socket::Tcp(_));
        let socket = socket.connect()?;
        if network {
            use rustix::net::sockopt::{Timeout, set_socket_timeout};
            let _ = set_socket_timeout(&socket, Timeout::Recv, Some(SILENCE));
            let _ = set_socket_timeout(&socket, Timeout::Send, Some(SEND_WAIT));
        }
        let (input, output) = (socket.try_clone()?, socket.try_clone()?);
        return Ok((Process::Socket(socket), input.into(), output.into()));
    }
    let (in_r, in_w) = rustix::pipe::pipe()?;
    let (out_r, out_w) = rustix::pipe::pipe()?;
    let (err_r, err_w) = rustix::pipe::pipe()?;
    // Also the ends of the child, which gets them as its stdin, stdout and stderr: with a
    // second copy, a process that it leaves behind (a session, an ssh master) keeps a dead
    // transport open.
    for end in [&in_r, &in_w, &out_r, &out_w, &err_r, &err_w] {
        rustix::io::fcntl_setfd(end, FdFlags::CLOEXEC)?;
    }

    let prog_c = CString::new(OsStr::new(&args[0]).as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in program"))?;
    let mut argv_c = Vec::with_capacity(args.len());
    for a in args {
        argv_c.push(
            CString::new(OsStr::new(a).as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in arg"))?,
        );
    }
    let mut argv_ptrs: Vec<*mut libc::c_char> =
        argv_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
    argv_ptrs.push(ptr::null_mut());

    let env_c: Vec<CString> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let mut buf = Vec::with_capacity(k.len() + 1 + v.len());
            buf.extend_from_slice(k.as_bytes());
            buf.push(b'=');
            buf.extend_from_slice(v.as_bytes());
            CString::new(buf).ok()
        })
        .collect();
    let mut env_ptrs: Vec<*mut libc::c_char> =
        env_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
    env_ptrs.push(ptr::null_mut());

    let mut attrs: MaybeUninit<libc::posix_spawnattr_t> = MaybeUninit::uninit();
    let mut actions: MaybeUninit<libc::posix_spawn_file_actions_t> = MaybeUninit::uninit();
    unsafe {
        let rc = libc::posix_spawnattr_init(attrs.as_mut_ptr());
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let mut attrs = attrs.assume_init();
        let rc = libc::posix_spawn_file_actions_init(actions.as_mut_ptr());
        if rc != 0 {
            libc::posix_spawnattr_destroy(&mut attrs);
            return Err(io::Error::from_raw_os_error(rc));
        }
        let mut actions = actions.assume_init();

        libc::posix_spawn_file_actions_adddup2(&mut actions, in_r.as_raw_fd(), 0);
        libc::posix_spawn_file_actions_adddup2(&mut actions, out_w.as_raw_fd(), 1);
        libc::posix_spawn_file_actions_adddup2(&mut actions, err_w.as_raw_fd(), 2);
        libc::posix_spawn_file_actions_addclose(&mut actions, in_w.as_raw_fd());
        libc::posix_spawn_file_actions_addclose(&mut actions, out_r.as_raw_fd());
        libc::posix_spawn_file_actions_addclose(&mut actions, err_r.as_raw_fd());

        let mut pid: libc::pid_t = 0;
        let rc = libc::posix_spawnp(
            &mut pid,
            prog_c.as_ptr(),
            &actions,
            &attrs,
            argv_ptrs.as_ptr(),
            env_ptrs.as_ptr(),
        );
        libc::posix_spawn_file_actions_destroy(&mut actions);
        libc::posix_spawnattr_destroy(&mut attrs);
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let pid = Pid::from_raw(pid).ok_or_else(|| io::Error::other("invalid transport pid"))?;
        drop(err_w);
        let mut stderr = File::from(err_r);
        let errors = ErrorOutput::default();
        // Read to the end: a full pipe would stop the command.
        std::thread::Builder::new()
            .name("pytty-tyttyy-stderr".into())
            .spawn({
                let errors = errors.clone();
                move || {
                    let mut buf = [0u8; 1024];
                    while let Ok(n @ 1..) = stderr.read(&mut buf) {
                        let kept = &mut errors.0.lock().0;
                        kept.extend_from_slice(&buf[..n]);
                        let excess = kept.len().saturating_sub(ERROR_BYTES);
                        kept.drain(..excess);
                    }
                    errors.0.lock().1 = true;
                    errors.1.notify_all();
                }
            })?;
        Ok((
            Process::Command(Running { pid, errors }),
            File::from(in_w),
            File::from(out_r),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::unix::net::UnixListener;

    use super::*;

    fn transport(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn only_a_scheme_and_an_address_is_a_socket() {
        let unix = transport(&["unix", "tmp/a.sock"]);
        assert_eq!(Socket::of(&unix), Some(Socket::Unix("tmp/a.sock")));
        let tcp = transport(&["tcp", "box:9092"]);
        assert_eq!(Socket::of(&tcp), Some(Socket::Tcp("box:9092")));
        for command in [&["unix"][..], &["ssh", "main"], &["unix", "a", "b"]] {
            assert_eq!(Socket::of(&transport(command)), None);
        }
    }

    #[test]
    fn a_failed_transport_says_why() {
        let err = crate::tyttyy::TyttyyConnection::connect(
            "srv",
            transport(&[
                "sh",
                "-c",
                "echo 'Permission denied (publickey).' >&2; exit 255",
            ]),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("Permission denied (publickey)."),
            "{err}"
        );
    }

    /// One that does not end with its input, as an ssh that still connects.
    #[test]
    fn a_terminated_command_leaves_no_zombie() {
        let (mut process, input, _output) = spawn(&transport(&["sleep", "60"])).unwrap();
        let Process::Command(running) = &process else {
            panic!("not a command");
        };
        let pid = running.pid;
        drop(input);
        assert!(!process.ended());
        process.terminate();
        // The signal 0 still reaches a zombie.
        let start = std::time::Instant::now();
        while rustix::process::test_kill_process(pid).is_ok() {
            assert!(start.elapsed() < Duration::from_secs(5), "{pid:?} stays");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_tcp_transport_goes_both_ways_and_ends_for_both_sides() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (mut process, mut input, mut output) = spawn(&transport(&["tcp", &address])).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        input.write_all(b"in").unwrap();
        peer.write_all(b"out").unwrap();
        let (mut to, mut from) = ([0; 2], [0; 3]);
        peer.read_exact(&mut to).unwrap();
        output.read_exact(&mut from).unwrap();
        assert_eq!((&to, &from), (b"in", b"out"));
        let reader = std::thread::spawn(move || output.read(&mut [0]).unwrap());
        assert!(process.ended());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert_eq!(reader.join().unwrap(), 0);
    }

    /// The other end can be a serial port that takes the next connection only after this one.
    #[test]
    fn an_ended_socket_ends_for_both_sides_while_the_reader_has_a_copy() {
        let path =
            std::env::temp_dir().join(format!("pytty-socket-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (mut process, input, mut output) =
            spawn(&transport(&["unix", path.to_str().unwrap()])).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        std::fs::remove_file(&path).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        drop(input);
        assert!(process.ended());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert_eq!(output.read(&mut [0]).unwrap(), 0);
    }
}
