//! The transport: a command as a child process with pipes and without a console window, or a
//! TCP connection.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs as _};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// The end of the standard error to keep.
const ERROR_BYTES: usize = 4096;
/// How long to wait for the rest of the standard error of a command that failed.
const ERROR_WAIT: Duration = Duration::from_millis(500);

/// How long a machine of the network can take to answer.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// `tyttyy listen` sends a ping every 20 seconds: a longer silence is a dead network.
const SILENCE: Duration = Duration::from_secs(60);
/// How long the network can take none of what is written.
const SEND_WAIT: Duration = Duration::from_secs(20);

pub(super) type Input = Box<dyn Write + Send>;
type Output = Box<dyn Read + Send>;

/// What the command wrote to its standard error, and whether that ended.
type ErrorOutput = Arc<(Mutex<(Vec<u8>, bool)>, Condvar)>;

/// The running transport.
pub(super) enum Process {
    Command(Running),
    Socket(TcpStream),
}

/// The running transport command.
pub(super) struct Running {
    child: Child,
    errors: ErrorOutput,
    /// Ends the command, and the programs that it started, when this process ends in any
    /// way: `tyttyy serve` does not always end with its input, and then neither does `ssh`.
    _job: Option<OwnedHandle>,
}

impl Process {
    /// Whether it ended.
    pub(super) fn ended(&mut self) -> bool {
        match self {
            Self::Command(running) => matches!(running.child.try_wait(), Ok(Some(_))),
            Self::Socket(_) => {
                self.terminate();
                true
            }
        }
    }

    pub(super) fn terminate(&mut self) {
        match self {
            Self::Command(running) => {
                let _ = running.child.kill();
                let _ = running.child.wait();
            }
            // The reader thread has a copy, so a shutdown must end the connection. A read that
            // waits does not end with it here, but when the server closes too, or after
            // `SILENCE`.
            Self::Socket(socket) => {
                let _ = socket.shutdown(Shutdown::Both);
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

/// `["tcp", "<host>:<port>"]`: `tyttyy listen` on another machine of the tailnet.
fn connect(address: &str) -> io::Result<TcpStream> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for address in address.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_WAIT) {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                stream.set_read_timeout(Some(SILENCE))?;
                stream.set_write_timeout(Some(SEND_WAIT))?;
                return Ok(stream);
            }
            Err(err) => last = err,
        }
    }
    Err(last)
}

/// No transport here takes only one connection: a new one can run next to the old one.
pub(super) fn end_old(_transport: &[String], _old: impl FnOnce() -> bool) {}

/// Start or connect `args`; its standard input and output are the returned ends.
pub(super) fn spawn(args: &[String]) -> io::Result<(Process, Input, Output)> {
    if let [scheme, address] = args
        && scheme == "tcp"
    {
        let socket = connect(address)?;
        let (input, output) = (socket.try_clone()?, socket.try_clone()?);
        return Ok((Process::Socket(socket), Box::new(input), Box::new(output)));
    }
    let mut child = Command::new(&args[0])
        .args(&args[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let job = kill_on_close(&child)
        .inspect_err(|err| log::warn!("the server connection can outlive the app: {err}"))
        .ok();
    let missing = || io::Error::other("the transport command has no pipes");
    let input = child.stdin.take().ok_or_else(missing)?;
    let output = child.stdout.take().ok_or_else(missing)?;
    let mut stderr = child.stderr.take().ok_or_else(missing)?;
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
    let process = Process::Command(Running {
        child,
        errors,
        _job: job,
    });
    Ok((process, Box::new(input), Box::new(output)))
}

/// A job with `child` in it that ends its processes when its handle closes.
fn kill_on_close(child: &Child) -> io::Result<OwnedHandle> {
    // SAFETY: a new unnamed job, owned from here on.
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = u32::try_from(size_of_val(&limits)).map_err(io::Error::other)?;
    // SAFETY: `limits` is the structure of this information class, with its size; both
    // handles are open.
    unsafe {
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size,
        )?;
        AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))?;
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::tyttyy::TyttyyConnection;

    fn cmd(script: &str) -> Vec<String> {
        ["cmd.exe", "/d", "/c", script].map(str::to_owned).to_vec()
    }

    #[test]
    fn a_failed_transport_says_why() {
        let err = TyttyyConnection::connect("srv", cmd("echo Permission denied 1>&2& exit 255"))
            .unwrap_err();
        assert!(err.to_string().contains("Permission denied"), "{err}");
    }

    #[test]
    fn a_missing_transport_program_is_an_error() {
        let args = vec!["pytty-no-such-program".to_owned()];
        let err = TyttyyConnection::connect("srv", args).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn the_programs_of_the_command_end_with_the_connection() {
        let (process, _input, mut output) = spawn(&cmd("ping -n 30 127.0.0.1")).unwrap();
        let started = Instant::now();
        let mut first = [0u8; 1];
        output.read_exact(&mut first).unwrap();
        drop(process);
        // `ping` has the pipe too: it ends only with `ping`.
        let _ = output.read_to_end(&mut Vec::new());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_tcp_transport_ends_for_both_sides() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (mut process, mut input, mut output) = spawn(&["tcp".to_owned(), address]).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        input.write_all(b"in").unwrap();
        peer.write_all(b"out").unwrap();
        let (mut to, mut from) = ([0; 2], [0; 3]);
        peer.read_exact(&mut to).unwrap();
        output.read_exact(&mut from).unwrap();
        assert_eq!((&to, &from), (b"in", b"out"));
        let reader = std::thread::spawn(move || output.read(&mut [0]).unwrap_or(0));
        std::thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        assert!(process.ended());
        assert_eq!(peer.read(&mut [0]).unwrap_or(0), 0);
        // Not a drop: a program that another test starts can inherit an accepted socket.
        peer.shutdown(Shutdown::Both).unwrap();
        assert_eq!(reader.join().unwrap(), 0);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn terminate_ends_the_command() {
        let started = Instant::now();
        let args = ["ping.exe", "-n", "30", "127.0.0.1"].map(str::to_owned);
        let (mut process, _input, _output) = spawn(&args).unwrap();
        assert!(!process.ended());
        process.terminate();
        assert!(process.ended());
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
