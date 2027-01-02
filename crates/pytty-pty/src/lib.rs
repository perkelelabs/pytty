//! Pseudo-terminals: run a child process attached to a PTY (Unix) or a ConPTY (Windows).
//!
//! [`spawn`] returns a [`Pty`] split into independently owned parts so each can live on
//! the thread that needs it: a blocking [`PtyReader`] for the reader thread, a
//! [`PtyWriter`] for the writer thread, a [`PtyMaster`] for resizing, and a [`Child`]
//! for exit detection and hang-up.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub mod devices;
mod process_env;
pub use process_env::{ProcessCommand, diff_env, is_ephemeral_env_key};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;
#[cfg(target_os = "macos")]
pub use unix::set_ctty_helper;

#[cfg(windows)]
mod conpty;
#[cfg(windows)]
use conpty as sys;

/// Terminals another process owns: the protocol, its client and the agent's side.
#[cfg(unix)]
mod remote;
#[cfg(unix)]
use remote::{AnyChild as ChildImpl, AnyMaster as MasterImpl};
/// A ConPTY of this process, or a `tyttyy` session on another machine.
#[cfg(windows)]
mod backend;
#[cfg(windows)]
use backend::{AnyChild as ChildImpl, AnyMaster as MasterImpl};

/// Inside a Flatpak sandbox, terminals run on the host through `pytty-host-agent`.
#[cfg(target_os = "linux")]
pub mod flatpak;
#[cfg(target_os = "linux")]
pub mod scope;

/// Whether this process runs inside a Flatpak sandbox and launches host commands via
/// `flatpak-spawn --host`.
pub fn in_flatpak_sandbox() -> bool {
    #[cfg(target_os = "linux")]
    {
        flatpak::in_sandbox()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// The bundled `tyttyy` binary of a Flatpak deployment as the host sees it
/// (`<app-path>/libexec/tyttyy`), or `None` outside Flatpak or when not bundled.
pub fn flatpak_bundled_tyttyy() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        flatpak::bundled_tyttyy_on_host()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Sessions that outlive the app, in the `pytty-ptyd` daemon (macOS and Linux).
#[cfg_attr(not(unix), path = "daemon_unsupported.rs")]
pub mod daemon;
pub use daemon::{AdoptSession, Attached, Daemon, HandedOff, Upgrade};

#[cfg(unix)]
pub mod dial;

/// Client for the standalone `tyttyy` backend daemon (local and remote transports).
pub mod tyttyy;

/// A session of the persistent daemon ([`Daemon`]). Written as 16 hex digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(u64);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl std::str::FromStr for SessionId {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        u64::from_str_radix(text, 16).map(Self)
    }
}

/// Terminal size in cells plus the cell size in pixels (for `TIOCSWINSZ` pixel fields and
/// image protocols). Pixel sizes may be zero when unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl PtySize {
    pub const fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            cell_width: 0,
            cell_height: 0,
        }
    }
}

/// What to run inside the terminal.
///
/// The child always gets `COLORTERM=truecolor`, `TERM_PROGRAM=pytty` and
/// `TERM_PROGRAM_VERSION`, plus `TERM=xterm-256color` on Unix; [`Command::env`] can
/// override any of them.
#[derive(Clone, Debug, Default)]
pub struct Command {
    program: Option<OsString>,
    args: Vec<OsString>,
    cwd: Option<PathBuf>,
    env: Vec<(OsString, Option<OsString>)>,
    /// `env` is everything the child gets, instead of changes to this process's
    /// environment: an agent starting a program for a client next to it.
    #[cfg_attr(not(unix), allow(dead_code))]
    clean_env: bool,
}

impl Command {
    /// Run `program` with the given arguments (found through `PATH` if not absolute).
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: Some(program.into()),
            ..Self::default()
        }
    }

    /// Run the user's default shell: their login shell on Unix (as a login shell), PowerShell
    /// (pwsh, else Windows PowerShell, else `%COMSPEC%`) on Windows.
    pub fn default_shell() -> Self {
        Self::default()
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Working directory; defaults to the user's home directory. A directory that does not
    /// exist falls back to the default.
    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), Some(value.into())));
        self
    }

    pub fn env_remove(mut self, key: impl Into<OsString>) -> Self {
        self.env.push((key.into(), None));
        self
    }

    pub fn program(&self) -> Option<&OsStr> {
        self.program.as_deref()
    }

    fn working_dir(&self) -> Option<PathBuf> {
        self.cwd
            .clone()
            .filter(|dir| dir.is_dir())
            .or_else(home_dir)
    }

    /// The environment the child gets: the inherited one with the changes applied.
    #[cfg(unix)]
    fn environment(&self) -> Vec<(OsString, OsString)> {
        let inherited = match self.clean_env {
            true => Vec::new(),
            false => std::env::vars_os().collect(),
        };
        unix::environment(inherited, self.env_changes())
    }

    /// Environment changes applied on top of the inherited environment, in order.
    fn env_changes(&self) -> impl Iterator<Item = (&OsStr, Option<&OsStr>)> {
        let defaults: &[(&str, &str)] = &[
            #[cfg(unix)]
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "pytty"),
            ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
        ];
        // The parent's size variables would override the PTY size for some programs.
        let removed = ["COLUMNS", "LINES"];
        removed
            .into_iter()
            .map(|key| (OsStr::new(key), None))
            .chain(
                defaults
                    .iter()
                    .map(|(key, value)| (OsStr::new(*key), Some(OsStr::new(*value)))),
            )
            .chain(
                self.env
                    .iter()
                    .map(|(key, value)| (key.as_os_str(), value.as_deref())),
            )
    }
}

fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
}

/// How the child process ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExitStatus {
    /// Exit code, `None` if the process was killed by a signal.
    pub code: Option<i32>,
    /// Terminating signal (Unix only).
    pub signal: Option<i32>,
}

impl ExitStatus {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// Why a program that ended like this failed.
    #[cfg(unix)]
    fn failure(&self) -> String {
        match self.code {
            Some(code) => format!("exit status {code}"),
            None => format!("signal {}", self.signal.unwrap_or_default()),
        }
    }
}

/// A spawned child process and its terminal, split into parts that can move to different
/// threads.
pub struct Pty {
    pub reader: PtyReader,
    pub writer: PtyWriter,
    pub master: PtyMaster,
    pub child: Child,
}

/// Spawn `command` attached to a new pseudo-terminal of the given size.
pub fn spawn(command: &Command, size: PtySize) -> io::Result<Pty> {
    #[cfg(target_os = "linux")]
    if let Some(pty) = flatpak::spawn(command, size) {
        return pty;
    }
    sys::spawn(command, size)
}

/// Start a configured program outside the terminal and return without waiting for it.
pub fn spawn_detached(argv: &[String]) -> io::Result<()> {
    spawn_detached_with_env(argv, &[])
}

/// Like [`spawn_detached`], with overrides for the inherited environment.
pub fn spawn_detached_with_env(argv: &[String], env: &[(String, String)]) -> io::Result<()> {
    if argv.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty command"));
    }
    #[cfg(unix)]
    {
        unix::spawn_detached(argv, env)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        Command::new(&argv[0])
            .args(&argv[1..])
            .envs(env.iter().map(|(key, value)| (key, value)))
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
}

/// Start a program of the user (for a link, an editor) outside the terminal and return
/// without waiting for it. Inside Flatpak it runs on the host, never in the sandbox. A program
/// that cannot start is an `Err`; inside Flatpak `failed` tells it, because `flatpak-spawn` itself
/// starts. `failed` also gets the reason, on another thread, when the program ends with an error
/// (an exit status that is not 0, or a signal) within 3 s. Not on Windows, where the exit status
/// does not tell: `explorer.exe` ends with 1 after it showed a folder.
pub fn spawn_on_host(
    argv: &[String],
    failed: impl FnOnce(String) + Send + 'static,
) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if flatpak::in_flatpak() && !argv.is_empty() {
        return flatpak::spawn_on_host(argv, failed);
    }
    #[cfg(unix)]
    if !argv.is_empty() {
        return unix::spawn_watched(argv, unix::START_TIMEOUT, move |status| {
            failed(status.failure());
        });
    }
    #[cfg(windows)]
    let _ = failed;
    spawn_detached(argv)
}

/// Where [`spawn`] finds the program of `command`, without starting it. Unix: a path with a
/// `/` as it is (a relative one in the working directory that the child gets), a bare name
/// in the `PATH` of the child's environment ([`Command::env`] can set it). Windows, as
/// `CreateProcessW` looks: `.exe` added to a name without an extension, a bare name in
/// pytty's directory, its current directory, the system directories, then pytty's `PATH`.
/// Inside a Flatpak sandbox the host agent answers, because it starts the programs. Without
/// a program: the default shell, not checked.
///
/// Blocks on the file system, and on the host agent: call it off the UI thread.
pub fn find_program(command: &Command) -> Result<PathBuf, ProgramError> {
    #[cfg(target_os = "linux")]
    if let Some(found) = flatpak::find_program(command) {
        return found;
    }
    sys::find_program(command)
}

/// Whether this user can run the file at `path`, which must be absolute. It waits as
/// [`path_kind`] does, and is false without an answer.
pub fn is_executable(path: &Path) -> bool {
    let command = Command::new(path);
    #[cfg(target_os = "linux")]
    if let Some(found) = flatpak::is_executable(&command) {
        return found;
    }
    sys::find_program(&command).is_ok()
}

/// What is at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    /// Nothing, or nothing that this user can see.
    Missing,
    /// Anything but a folder.
    File,
    Folder,
}

impl PathKind {
    /// What this process sees at `path`, at the end of symbolic links.
    fn local(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_dir() => Self::Folder,
            Ok(_) => Self::File,
            Err(_) => Self::Missing,
        }
    }
}

/// What the programs in the terminals see at `path`, which must be absolute. Inside a
/// Flatpak sandbox, which does not have the files of the host, the host agent answers. It
/// is an error when the agent does not answer within 100 ms or is still to be started;
/// elsewhere the file system answers, however long that takes.
pub fn path_kind(path: &Path) -> io::Result<PathKind> {
    #[cfg(target_os = "linux")]
    if let Some(kind) = flatpak::path_kind(path) {
        return kind;
    }
    Ok(PathKind::local(path))
}

/// Entries that [`list_dir`] gives at most: a larger folder is cut, in the order of the
/// file system.
// ponytail: a cap, not paging; a folder with more entries lists only some of them.
pub const MAX_LIST_ENTRIES: usize = 100_000;

/// The names in the folder at `path` (absolute) and what each is at the end of its symbolic
/// links ([`PathKind::Missing`] for a link to nothing), as the programs in the terminals see
/// them: inside a Flatpak sandbox the host agent reads the folder. In the order of the file
/// system, [`MAX_LIST_ENTRIES`] at most, without `.` and `..`. It waits for the disk (and the
/// agent) as long as they take: call it on a worker thread.
pub fn list_dir(path: &Path) -> io::Result<Vec<(OsString, PathKind)>> {
    #[cfg(target_os = "linux")]
    if let Some(list) = flatpak::list_dir(path) {
        return list;
    }
    list_dir_local(path)
}

/// The content of the file at `path` (absolute) as the programs in the terminals see it:
/// inside a Flatpak sandbox the host agent reads it. Only of a regular file, and an error when
/// it has more than `max` bytes. It waits for the disk (and the agent) as long as they take:
/// call it on a worker thread.
pub fn read_file(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    #[cfg(target_os = "linux")]
    if let Some(content) = flatpak::read_file(path, max) {
        return content;
    }
    read_file_local(path, max)
}

/// [`read_file`] as this process sees the file.
pub(crate) fn read_file_local(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    // Before the open: an open of a FIFO waits for a writer.
    if !std::fs::metadata(path)?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut content = Vec::new();
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut content)?;
    if content.len() > max {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(content)
}

/// [`list_dir`] as this process sees the folder.
pub(crate) fn list_dir_local(path: &Path) -> io::Result<Vec<(OsString, PathKind)>> {
    let kind = |entry: &std::fs::DirEntry| match entry.file_type() {
        Ok(kind) if kind.is_dir() => PathKind::Folder,
        Ok(kind) if !kind.is_symlink() => PathKind::File,
        _ => PathKind::local(&entry.path()),
    };
    Ok(std::fs::read_dir(path)?
        .filter_map(Result::ok)
        .take(MAX_LIST_ENTRIES)
        .map(|entry| (entry.file_name(), kind(&entry)))
        .collect())
}

/// Why a program cannot start. `Display` completes "the program ...".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramError {
    /// The program is an empty string.
    Empty,
    /// A relative path with a directory part, which depends on the working directory.
    /// [`find_program`] looks for it there; config checks reject it.
    Relative,
    /// Nothing is at the path.
    NotFound,
    /// No directory of `PATH` (the value that was searched) has a program of this name.
    NotInPath(String),
    Directory,
    /// No execute permission (Unix), or an extension that `PATHEXT` does not list (Windows).
    NotExecutable,
    /// The check did not run, for example because the host agent stopped.
    Unchecked(String),
}

impl fmt::Display for ProgramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("is empty"),
            Self::Relative => f.write_str("is a relative path; use an absolute path or ~/"),
            Self::NotFound => f.write_str("does not exist"),
            Self::NotInPath(path) => write!(f, "is not in PATH ({path})"),
            Self::Directory => f.write_str("is a directory"),
            Self::NotExecutable => f.write_str("is not executable"),
            Self::Unchecked(reason) => write!(f, "cannot be checked: {reason}"),
        }
    }
}

impl ProgramError {
    /// The problem as a message of its own. It does not name the directories of `PATH`, which
    /// can be too long for one.
    pub fn reason(&self) -> String {
        match self {
            Self::NotInPath(_) => "the program is not in PATH".to_owned(),
            _ => format!("the program {self}"),
        }
    }
}

impl std::error::Error for ProgramError {}

impl From<ProgramError> for io::Error {
    fn from(error: ProgramError) -> Self {
        let kind = match error {
            ProgramError::Empty | ProgramError::NotFound | ProgramError::NotInPath(_) => {
                io::ErrorKind::NotFound
            }
            ProgramError::Relative => io::ErrorKind::InvalidInput,
            ProgramError::Directory => io::ErrorKind::IsADirectory,
            ProgramError::NotExecutable => io::ErrorKind::PermissionDenied,
            ProgramError::Unchecked(_) => io::ErrorKind::Other,
        };
        io::Error::new(kind, error)
    }
}

/// Ordered event returned by [`PtyReader::read_or_resize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadEvent {
    Data(usize),
    Resize(PtySize),
    /// The report that a `tyttyy` session keeps now, from its program or from a client,
    /// and its time ([`tyttyy::SessionSummary::status_unix_ms`]).
    Status(Option<tyttyy::StatusReport>, u64),
    Eof,
}

/// Blocking reader for the child's output. Returns `Ok(0)` once the terminal is closed.
///
/// On Unix the PTY is non-blocking underneath (so [`PtyWriter::try_write`] never waits);
/// reads and writes wait for it to be ready instead.
pub struct PtyReader {
    file: Option<std::fs::File>,
    /// A session of an agent: output that came before this reader (read first), and what
    /// ends the reading while the terminal stays open ([`Child::stop_reading`]).
    #[cfg(unix)]
    remote: Option<(io::Cursor<Vec<u8>>, std::sync::Arc<remote::Stop>)>,
    tyttyy: Option<tyttyy::TyttyyReader>,
}

impl PtyReader {
    fn new(file: std::fs::File) -> Self {
        Self {
            file: Some(file),
            #[cfg(unix)]
            remote: None,
            tyttyy: None,
        }
    }

    #[cfg(unix)]
    fn remote(file: std::fs::File, stop: std::sync::Arc<remote::Stop>, replay: Vec<u8>) -> Self {
        Self {
            file: Some(file),
            remote: Some((io::Cursor::new(replay), stop)),
            tyttyy: None,
        }
    }

    pub(crate) fn tyttyy(reader: tyttyy::TyttyyReader) -> Self {
        Self {
            file: None,
            #[cfg(unix)]
            remote: None,
            tyttyy: Some(reader),
        }
    }

    /// Reads the next output bytes or an in-band resize or status event (for `tyttyy` streams).
    pub fn read_or_resize(&mut self, buf: &mut [u8]) -> io::Result<ReadEvent> {
        if let Some(reader) = &mut self.tyttyy {
            return reader.read_or_resize(buf);
        }
        match self.read(buf)? {
            0 => Ok(ReadEvent::Eof),
            n => Ok(ReadEvent::Data(n)),
        }
    }

    #[cfg(unix)]
    fn into_file(self) -> std::fs::File {
        self.file.expect("not a file-backed PtyReader")
    }
}

impl Read for PtyReader {
    // The loop waits again only on Unix, where the PTY is non-blocking; on Windows it is
    // one read.
    #[cfg_attr(windows, allow(clippy::never_loop))]
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(reader) = &mut self.tyttyy {
            return reader.read(buf);
        }
        #[cfg(unix)]
        let stop = match &mut self.remote {
            Some((replay, stop)) => {
                let replayed = replay.read(buf)?;
                if replayed > 0 || buf.is_empty() {
                    return Ok(replayed);
                }
                Some(&**stop)
            }
            None => None,
        };
        let Some(file) = self.file.as_mut() else {
            return Ok(0);
        };
        loop {
            #[cfg(unix)]
            if stop.is_some_and(remote::Stop::stopped) {
                return Ok(0);
            }
            match file.read(buf) {
                #[cfg(unix)]
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    let wake = stop.map(remote::Stop::wake_fd);
                    unix::wait_ready(file, libc::POLLIN, wake)?;
                }
                // Linux reports a closed PTY as EIO; normalize to end of file.
                Err(err) if is_closed_error(&err) => return Ok(0),
                other => return other,
            }
        }
    }
}

fn is_closed_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        err.raw_os_error() == Some(libc::EIO)
    }
    #[cfg(windows)]
    {
        err.kind() == io::ErrorKind::BrokenPipe
    }
}

/// Blocking writer for the child's input.
pub struct PtyWriter(WriterImpl);

/// Who made the bytes for the program. Several clients can show one `tyttyy` session: then the
/// program gets what each user types, but only one of the answers of their terminals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    /// Keys, pastes, mouse reports.
    User,
    /// Replies to queries, focus reports.
    Terminal,
}

enum WriterImpl {
    File(std::fs::File),
    Tyttyy(tyttyy::TyttyyWriter),
}

impl PtyWriter {
    pub(crate) fn tyttyy(writer: tyttyy::TyttyyWriter) -> Self {
        Self(WriterImpl::Tyttyy(writer))
    }

    #[cfg(any(unix, windows))]
    #[allow(dead_code)]
    fn file(file: std::fs::File) -> Self {
        Self(WriterImpl::File(file))
    }

    /// Write what the terminal takes right now, without waiting: `WouldBlock` when it takes
    /// nothing (the program stopped reading its input). Always `WouldBlock` on Windows,
    /// where only [`Write::write`] writes.
    pub fn try_write(&mut self, buf: &[u8], source: InputSource) -> io::Result<usize> {
        match &mut self.0 {
            WriterImpl::File(f) => {
                #[cfg(unix)]
                {
                    f.write(buf)
                }
                #[cfg(windows)]
                {
                    let _ = (f, buf);
                    Err(io::ErrorKind::WouldBlock.into())
                }
            }
            WriterImpl::Tyttyy(w) => w.send(buf, source),
        }
    }

    /// [`Write::write_all`] for bytes of `source`.
    pub fn write_all_from(&mut self, buf: &[u8], source: InputSource) -> io::Result<()> {
        match &mut self.0 {
            WriterImpl::File(_) => self.write_all(buf),
            WriterImpl::Tyttyy(w) => w.send(buf, source).map(|_| ()),
        }
    }

    /// Another writer for the same terminal.
    pub fn try_clone(&self) -> io::Result<Self> {
        match &self.0 {
            WriterImpl::File(f) => Ok(Self(WriterImpl::File(f.try_clone()?))),
            WriterImpl::Tyttyy(w) => Ok(Self(WriterImpl::Tyttyy(w.try_clone()?))),
        }
    }
}

impl Write for PtyWriter {
    // As in `PtyReader::read`: the loop waits again only on Unix.
    #[cfg_attr(windows, allow(clippy::never_loop))]
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            WriterImpl::File(f) => loop {
                match f.write(buf) {
                    #[cfg(unix)]
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        unix::wait_ready(f, libc::POLLOUT, None)?;
                    }
                    other => return other,
                }
            },
            WriterImpl::Tyttyy(w) => w.send(buf, InputSource::User),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            WriterImpl::File(f) => f.flush(),
            WriterImpl::Tyttyy(_) => Ok(()),
        }
    }
}

/// Controls the terminal itself. `Send + Sync`, so it can be shared.
pub struct PtyMaster(MasterImpl);

impl PtyMaster {
    /// Resize the terminal; the foreground process gets `SIGWINCH` (or the ConPTY
    /// equivalent).
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        self.0.resize(size)
    }

    /// The process in the terminal's foreground, `shell` itself when nothing else runs:
    /// the leader of the foreground process group on Unix, the newest process at the end
    /// of the chain of processes started under `shell` on Windows. `None` when it cannot
    /// be read.
    pub fn foreground_process(&self, shell: &Child) -> Option<ProcessInfo> {
        self.0.foreground_process(shell.pid())
    }

    /// The top-level foreground command started under `shell`: identical to
    /// [`Self::foreground_process`] on Unix (the foreground process group leader), and
    /// `shell`'s direct non-host child on Windows so grandchildren (such as search tools or
    /// helper servers spawned by an interactive CLI) are not captured in place of the
    /// command the user ran.
    pub fn foreground_command_process(&self, shell: &Child) -> Option<ProcessInfo> {
        #[cfg(windows)]
        {
            self.0.foreground_command_process(shell.pid())
        }
        #[cfg(not(windows))]
        {
            self.0.foreground_process(shell.pid())
        }
    }

    /// Names of the foreground command started under `shell`. On Linux and for `tyttyy`
    /// sessions on all platforms this walks descendants in the foreground process group so
    /// wrapped agents (for example `tokenhub run agy` or `agentleman launch -- claude`)
    /// expose both the wrapper and the agent name.
    pub fn foreground_command_names(&self, shell: &Child) -> Option<Vec<String>> {
        self.0.foreground_command_names(shell.pid())
    }

    /// [`process_cwd`] of a process of this terminal. Inside a Flatpak `None` also when
    /// the agent has not answered at `deadline`.
    pub fn process_cwd(&self, pid: u32, deadline: Instant) -> Option<PathBuf> {
        self.0.process_cwd(pid, deadline)
    }

    /// How process `pid` of this terminal was started: its command line, executable path,
    /// and environment diff against the host baseline. Inside a Flatpak `None` also when
    /// the agent is older than protocol 1.6 or has not answered by `deadline`.
    pub fn process_command(&self, pid: u32, deadline: Instant) -> Option<ProcessCommand> {
        self.0.process_command(pid, deadline)
    }

    /// Whether `pid` is `ancestor` or a live non-zombie descendant of `ancestor`. Returns
    /// `None` when the check could not be performed (for example, inside a Flatpak when the
    /// host agent is older than protocol 1.8, unavailable, or timed out before `deadline`,
    /// or for remote/uninspectable `tyttyy` sessions).
    pub fn process_is_descendant(
        &self,
        pid: u32,
        ancestor: u32,
        deadline: Instant,
    ) -> Option<bool> {
        self.0.process_is_descendant(pid, ancestor, deadline)
    }

    /// Every process started under `shell` (Windows: the whole tree, including the pseudo
    /// console's host); elsewhere the foreground process only.
    pub fn descendants(&self, shell: &Child) -> Vec<ProcessInfo> {
        #[cfg(windows)]
        return self.0.descendants(shell.pid());
        #[cfg(not(windows))]
        self.foreground_process(shell).into_iter().collect()
    }

    /// If backed by `tyttyy`, return current echo/role/input_ack telemetry.
    pub fn tyttyy_echo_state(&self) -> Option<tyttyy::EchoState> {
        self.0.tyttyy_echo_state()
    }

    /// If backed by `tyttyy`, its connection and the id of the session there.
    pub fn tyttyy_connection(&self) -> Option<(std::sync::Arc<tyttyy::TyttyyConnection>, String)> {
        self.0.tyttyy_connection()
    }

    /// If backed by `tyttyy`, return `(host, session_id)`.
    pub fn tyttyy_identity(&self) -> Option<(String, String)> {
        self.0.tyttyy_identity()
    }

    /// Number of leading bytes from the reader that belong to an attach snapshot/replay
    /// rather than newly emitted live program output.
    pub fn initial_replay_bytes(&self) -> u64 {
        self.0.initial_replay_bytes()
    }

    /// If backed by `tyttyy`, return the session's size as reported on attach or last resize.
    pub fn tyttyy_size(&self) -> Option<PtySize> {
        self.0.tyttyy_size()
    }

    /// Forget any size this client last sent to `tyttyy` so reconnect will not push it.
    pub fn clear_tyttyy_size(&self) {
        self.0.clear_tyttyy_size();
    }

    /// Drain any initial attach snapshot/replay chunks so the caller can parse them before
    /// starting background reading (for example after sizing the terminal grid to match).
    pub fn take_initial_replay(&self) -> Vec<Vec<u8>> {
        self.0.take_initial_replay()
    }

    /// If backed by `tyttyy`, take over the writer role for this session.
    pub fn tyttyy_takeover_writer(&self) -> io::Result<()> {
        self.0.tyttyy_takeover_writer()
    }

    /// If backed by `tyttyy`, the status report that the session keeps (`Some(None)`: it
    /// keeps none). It can be newer than the last one in the output: see
    /// [`Self::tyttyy_report_status`].
    pub fn tyttyy_kept_status(&self) -> Option<tyttyy::KeptStatus> {
        self.0.tyttyy_kept_status()
    }

    /// If backed by `tyttyy`, replace the status report that the session keeps for the next
    /// attach.
    pub fn tyttyy_report_status(&self, report: &tyttyy::StatusReport) {
        self.0.tyttyy_report_status(report);
    }

    /// If backed by `tyttyy`, reconnect the transport and resume active sessions.
    pub fn tyttyy_reconnect(&self) -> io::Result<()> {
        self.0.tyttyy_reconnect()
    }
}

/// A process running in a terminal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProcessInfo {
    pub pid: u32,
    /// The executable's name: `vim`, `cargo.exe`.
    pub name: String,
}

impl ProcessInfo {
    /// The names that a program name of the config matches: [`Self::name`], then on macOS
    /// the last component of `argv[0]` when it is another one. `name` is there the file
    /// that the kernel ran after it resolved the symlinks (`2.1.345` for `claude`), and
    /// it stays `node` when the program sets its title (`pi`); `argv[0]` has the name
    /// that started the program and the title. On Linux `name` (`comm`) already is that
    /// name or the title. On macOS each call asks the system (`KERN_PROCARGS2`, ADR 0034).
    pub fn names(&self) -> Vec<String> {
        #[cfg_attr(not(target_vendor = "apple"), allow(unused_mut))]
        let mut names = vec![self.name.clone()];
        #[cfg(target_vendor = "apple")]
        names.extend(unix::process_argv0_name(self.pid).filter(|name| *name != self.name));
        names
    }
}

/// The working directory of process `pid` (macOS, Linux); `None` on Windows and where it
/// cannot be read (another user's process).
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(cwd) = flatpak::process_cwd(pid) {
        return cwd;
    }
    sys::process_cwd(pid)
}

/// The program [`Command::default_shell`] runs: the user's login shell on Unix (`$SHELL`,
/// else the password database, else `/bin/sh`), PowerShell on Windows (pwsh, else Windows
/// PowerShell, else `%COMSPEC%`).
pub fn default_shell_program() -> OsString {
    #[cfg(target_os = "linux")]
    if let Some(shell) = flatpak::default_shell_program() {
        return shell;
    }
    sys::default_shell_program()
}

/// This machine's name, to tell local working directories (OSC 7 `file://host/...`) from
/// remote ones.
pub fn hostname() -> Option<String> {
    sys::hostname()
}

/// The child process. `Send + Sync`: one thread may block in [`Child::wait`] while another
/// calls [`Child::hangup`].
pub struct Child(ChildImpl);

impl Child {
    pub fn pid(&self) -> u32 {
        self.0.pid()
    }

    /// Block until the child exits. Later calls return the same status.
    pub fn wait(&self) -> io::Result<ExitStatus> {
        self.0.wait()
    }

    /// The exit status if the child has already been waited for.
    pub fn exit_status(&self) -> Option<ExitStatus> {
        self.0.exit_status()
    }

    /// Hang up the terminal, as when its window is closed: `SIGHUP` to the child's process
    /// group on Unix, closing the pseudo console on Windows. A no-op once the child exited.
    pub fn hangup(&self) -> io::Result<()> {
        self.0.hangup()
    }

    /// The daemon session the child runs in ([`Daemon::spawn`], [`Daemon::attach`]): it can
    /// be left running with [`Child::detach`]. `None` for a child of this process.
    pub fn session(&self) -> Option<SessionId> {
        #[cfg(unix)]
        {
            self.0.session().map(SessionId)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Make the [`PtyReader`] of a daemon session report the end of the terminal instead of
    /// reading on (it returns `Ok(0)` from then on): the first step of leaving the session.
    /// Output the reader has not read stays in the terminal for the daemon. Does nothing
    /// for a child of this process.
    pub fn stop_reading(&self) {
        self.0.stop_reading();
    }

    /// Tell the daemon the modes of a daemon session's terminal, as escape sequences that
    /// give a new terminal the same modes. The daemon keeps the last report and gives it
    /// back with the next [`Daemon::attach`] ([`Attached::modes`]). Not answered: a failure
    /// is only logged. Does nothing for a child of this process.
    pub fn report_modes(&self, modes: Vec<u8>) {
        #[cfg(unix)]
        self.0.report_modes(modes);
        #[cfg(not(unix))]
        let _ = modes;
    }

    /// Leave a daemon session running and give it up: the daemon reads its terminal from
    /// now on and keeps `snapshot` (the terminal's contents as this side saw them, in
    /// memory only) for [`Daemon::attach`]. Call [`Child::stop_reading`] first and take the
    /// snapshot once the reader is done. Afterwards [`Child::hangup`] does nothing and
    /// [`Child::wait`] fails.
    pub fn detach(&self, snapshot: Option<Vec<u8>>) -> io::Result<()> {
        self.0.detach(snapshot)
    }
}
