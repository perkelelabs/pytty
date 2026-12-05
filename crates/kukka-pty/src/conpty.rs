//! Windows ConPTY. Prefers a sideloaded `conpty.dll` (with `OpenConsole.exe`) next to the
//! executable, which is newer than the system's and supports grapheme-cluster widths;
//! falls back to the pseudo console in kernel32.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::FileTypeExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use parking_lot::Mutex;
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, FILETIME, HANDLE, HMODULE, STILL_ACTIVE, WAIT_FAILED,
};
use windows::Win32::Security::{
    GetLengthSid, GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation,
    TokenUser,
};
use windows::Win32::System::Console::{COORD, HPCON};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, OpenProcessToken,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{HRESULT, HSTRING, PCSTR, PCWSTR, PWSTR, s, w};

use crate::{
    Command, ExitStatus, ProcessFacts, ProcessInfo, ProgramError, Pty, PtyMaster, PtyReader,
    PtySize, PtyWriter,
};

/// `CreatePseudoConsole` flag from microsoft/terminal `src/inc/conpty-static.h`. Older
/// system conhosts gave bit 0x8 another meaning, so it is only passed to the sideloaded
/// conpty.dll whose version ships with us.
const PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES: u32 = 0x08;

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type CloseFn = unsafe extern "system" fn(HPCON);
type ReleaseFn = unsafe extern "system" fn(HPCON) -> HRESULT;
/// What `GetProcAddress` returns.
type RawProc = unsafe extern "system" fn() -> isize;

struct ConptyApi {
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
    /// Lets the console exit by itself once its last client is gone (newer conhosts only).
    release: Option<ReleaseFn>,
    flags: u32,
}

fn api() -> io::Result<&'static ConptyApi> {
    static API: OnceLock<Option<ConptyApi>> = OnceLock::new();
    API.get_or_init(|| sideloaded_api().or_else(system_api))
        .as_ref()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "ConPTY is unavailable (needs Windows 10 1809 or newer)",
            )
        })
}

fn sideloaded_api() -> Option<ConptyApi> {
    let dll = std::env::current_exe().ok()?.parent()?.join("conpty.dll");
    if !dll.is_file() {
        return None;
    }
    // SAFETY: loading a DLL by absolute path.
    let module = unsafe {
        LoadLibraryExW(
            &HSTRING::from(dll.as_os_str()),
            None,
            LOAD_WITH_ALTERED_SEARCH_PATH,
        )
    }
    .ok()?;
    load_api(
        module,
        [
            s!("ConptyCreatePseudoConsole"),
            s!("ConptyResizePseudoConsole"),
            s!("ConptyClosePseudoConsole"),
            s!("ConptyReleasePseudoConsole"),
        ],
        PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES,
    )
}

fn system_api() -> Option<ConptyApi> {
    // SAFETY: kernel32 is always loaded.
    let module = unsafe { GetModuleHandleW(w!("kernel32.dll")) }.ok()?;
    load_api(
        module,
        [
            s!("CreatePseudoConsole"),
            s!("ResizePseudoConsole"),
            s!("ClosePseudoConsole"),
            s!("ReleasePseudoConsole"),
        ],
        0,
    )
}

fn load_api(
    module: HMODULE,
    [create, resize, close, release]: [PCSTR; 4],
    flags: u32,
) -> Option<ConptyApi> {
    // SAFETY: the symbols have exactly these signatures in both conpty.dll and kernel32.
    unsafe {
        let symbol = |name| GetProcAddress(module, name);
        Some(ConptyApi {
            create: std::mem::transmute::<RawProc, CreateFn>(symbol(create)?),
            resize: std::mem::transmute::<RawProc, ResizeFn>(symbol(resize)?),
            close: std::mem::transmute::<RawProc, CloseFn>(symbol(close)?),
            release: symbol(release).map(|f| std::mem::transmute::<RawProc, ReleaseFn>(f)),
            flags,
        })
    }
}

/// An open pseudo console. Closing it ends the session; all calls are thread-safe.
struct PseudoConsole {
    api: &'static ConptyApi,
    handle: Mutex<Option<Hpcon>>,
}

struct Hpcon(HPCON);
// SAFETY: an HPCON is an opaque handle; the ConPTY functions may be called from any thread.
unsafe impl Send for Hpcon {}

impl PseudoConsole {
    fn resize(&self, size: PtySize) -> io::Result<()> {
        if let Some(handle) = &*self.handle.lock() {
            // SAFETY: the handle is open while we hold the lock.
            unsafe { (self.api.resize)(handle.0, coord(size)) }.ok()?;
        }
        Ok(())
    }

    /// Close the console. Blocks until conhost exits, which needs the output pipe to be
    /// drained, so never call it from the thread that reads the output.
    fn close(&self) {
        if let Some(handle) = self.handle.lock().take() {
            // SAFETY: the handle was open and is closed exactly once.
            unsafe { (self.api.close)(handle.0) };
        }
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        self.close();
    }
}

fn coord(size: PtySize) -> COORD {
    let clamp = |v: u16| i16::try_from(v.max(1)).unwrap_or(i16::MAX);
    COORD {
        X: clamp(size.cols),
        Y: clamp(size.rows),
    }
}

pub(crate) fn spawn(command: &Command, size: PtySize) -> io::Result<Pty> {
    let api = api()?;
    let (input_read, input_write) = pipe()?;
    let (output_read, output_write) = pipe()?;
    let mut hpcon = HPCON::default();
    // SAFETY: valid pipe handles and out pointer.
    unsafe {
        (api.create)(
            coord(size),
            raw(&input_read),
            raw(&output_write),
            api.flags,
            &mut hpcon,
        )
    }
    .ok()?;
    let console = Arc::new(PseudoConsole {
        api,
        handle: Mutex::new(Some(Hpcon(hpcon))),
    });
    // The console holds its own duplicates of these ends.
    drop((input_read, output_write));

    let (process, pid) = start_process(command, hpcon)?;
    if let Some(release) = api.release {
        // Best effort: without it the console is closed when the child exits instead.
        // SAFETY: the handle is open.
        let _ = unsafe { release(hpcon) };
    }

    Ok(Pty {
        reader: PtyReader::new(File::from(output_read)),
        writer: PtyWriter(File::from(input_write)),
        master: PtyMaster(Master(console.clone())),
        child: crate::Child(Child {
            process,
            pid,
            console,
            status: OnceLock::new(),
        }),
    })
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // SAFETY: valid out pointers; the handles are owned by the returned values.
    unsafe {
        CreatePipe(&mut read, &mut write, None, 0)?;
        Ok((
            OwnedHandle::from_raw_handle(read.0),
            OwnedHandle::from_raw_handle(write.0),
        ))
    }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn start_process(command: &Command, hpcon: HPCON) -> io::Result<(OwnedHandle, u32)> {
    let (program, args) = match command.program() {
        Some(program) => (program.to_owned(), command.args.clone()),
        None => (default_shell(), Vec::new()),
    };
    let (application, mut command_line) = start_line(&program, &args)?;
    let environment = environment_block(command);
    let cwd = command.working_dir().map(|dir| wide(dir.as_os_str()));

    let mut attr_size = 0;
    // SAFETY: a size query; it fails by design and reports the needed size.
    let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut attr_size) };
    let mut attr_buf = vec![0u8; attr_size];
    let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr().cast());
    // SAFETY: `attr_buf` has the requested size and outlives the list.
    unsafe { InitializeProcThreadAttributeList(Some(attrs), 1, None, &mut attr_size)? };
    let result = (|| {
        // SAFETY: the pseudo console attribute takes the HPCON value itself.
        unsafe {
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(hpcon.0 as *const c_void),
                size_of::<HPCON>(),
                None,
                None,
            )?;
        }
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>()).unwrap_or(u32::MAX);
        // No std handles, so the child cannot inherit ours instead of the console's.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.lpAttributeList = attrs;
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: all buffers are NUL-terminated and alive for the call.
        unsafe {
            CreateProcessW(
                PCWSTR(application.as_ptr()),
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                Some(environment.as_ptr().cast()),
                cwd.as_ref()
                    .map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
                &startup.StartupInfo,
                &mut info,
            )?;
            drop(OwnedHandle::from_raw_handle(info.hThread.0));
            Ok((
                OwnedHandle::from_raw_handle(info.hProcess.0),
                info.dwProcessId,
            ))
        }
    })();
    // SAFETY: initialized above.
    unsafe { DeleteProcThreadAttributeList(attrs) };
    result
}

pub(crate) fn default_shell_program() -> OsString {
    default_shell()
}

/// pwsh from `PATH`, else Windows PowerShell, else `%COMSPEC%`.
fn default_shell() -> OsString {
    let system_powershell = std::env::var_os("SystemRoot")
        .map(|root| Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    find_in_path("pwsh.exe")
        .or(system_powershell.filter(|path| path.is_file()))
        .map(PathBuf::into_os_string)
        .or_else(|| std::env::var_os("COMSPEC"))
        .unwrap_or_else(|| "cmd.exe".into())
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(exe))
        .find(|path| path.is_file())
}

/// The program as `CreateProcessW` (without an application name) finds it.
pub(crate) fn find_program(command: &Command) -> Result<PathBuf, ProgramError> {
    let Some(program) = command.program() else {
        return Ok(default_shell().into());
    };
    if program.is_empty() {
        return Err(ProgramError::Empty);
    }
    let program = Path::new(program);
    let name = with_exe(program);
    if has_directory(program) {
        return runnable(&name).map(|()| name);
    }
    search_directories()
        .map(|dir| dir.join(&name))
        .find(|candidate| runnable(candidate).is_ok())
        .ok_or_else(|| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            ProgramError::NotInPath(path.to_string_lossy().into_owned())
        })
}

/// A name without an extension gets `.exe`, also with a directory part.
fn with_exe(program: &Path) -> PathBuf {
    match program.extension() {
        Some(_) => program.to_owned(),
        None => program.with_extension("exe"),
    }
}

fn has_directory(program: &Path) -> bool {
    program
        .parent()
        .is_some_and(|dir| !dir.as_os_str().is_empty())
}

/// The directories where `CreateProcessW` (without an application name) looks for a bare name.
fn search_directories() -> impl Iterator<Item = PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let current_dir = std::env::current_dir()
        .ok()
        .filter(|_| std::env::var_os("NoDefaultCurrentDirectoryInExePath").is_none());
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| [root.join("System32"), root.join("System"), root]);
    let path: Vec<PathBuf> = std::env::split_paths(&path).collect();
    exe_dir
        .into_iter()
        .chain(current_dir)
        .chain(system.into_iter().flatten())
        .chain(path)
}

/// Whether `path` is a file with an extension of `PATHEXT` (the types Windows runs).
fn runnable(path: &Path) -> Result<(), ProgramError> {
    let meta = path.metadata().map_err(|_| ProgramError::NotFound)?;
    if meta.is_dir() {
        return Err(ProgramError::Directory);
    }
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let extension = path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()));
    let listed = extension.is_some_and(|ext| {
        pathext
            .split(';')
            .any(|known| known.eq_ignore_ascii_case(&ext))
    });
    if meta.is_file() && listed {
        Ok(())
    } else {
        Err(ProgramError::NotExecutable)
    }
}

/// The application and the command line (NUL-terminated) that start `program` with `args`.
/// `CreateProcessW` gets the application, because it would otherwise look for the program
/// itself: the quotes are right only for the file that they were made for.
fn start_line(program: &OsStr, args: &[OsString]) -> io::Result<(Vec<u16>, Vec<u16>)> {
    if args.iter().any(|arg| has_byte(arg, b"\0")) {
        return Err(invalid_argument("an argument has a NUL character"));
    }
    let file = program_file(Path::new(program))?;
    if is_batch_file(&file) {
        let line = batch_command_line(&file, args)?;
        Ok((wide(cmd_exe()?.as_os_str()), line))
    } else {
        Ok((wide(file.as_os_str()), command_line(program, args)))
    }
}

/// The full path of the file that `CreateProcessW` starts for `program`, as Windows reads it:
/// without `..`, and without dots and spaces at the end.
fn program_file(program: &Path) -> io::Result<PathBuf> {
    let name = with_exe(program);
    let mut candidates: Box<dyn Iterator<Item = PathBuf>> = if has_directory(program) {
        Box::new([name, program.to_owned()].into_iter())
    } else {
        Box::new(search_directories().map(move |dir| dir.join(&name)))
    };
    candidates
        .find_map(|path| {
            std::path::absolute(path)
                .ok()
                .filter(|path| has_program(path))
        })
        .ok_or_else(file_not_found)
}

/// Whether a file is at `path`, without opening it, as `std::process::Command` looks: Windows
/// starts an app execution alias (`%LOCALAPPDATA%\Microsoft\WindowsApps\pwsh.exe`), but no
/// program can open it.
fn has_program(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|metadata| {
        let kind = metadata.file_type();
        !kind.is_dir() && !kind.is_symlink_dir()
    })
}

/// Never looked for in the directories of a search: a batch file must not run another cmd.exe.
fn cmd_exe() -> io::Result<PathBuf> {
    std::env::var_os("SystemRoot")
        .map(|root| Path::new(&root).join(r"System32\cmd.exe"))
        .ok_or_else(file_not_found)
}

fn file_not_found() -> io::Error {
    io::Error::from_raw_os_error(ERROR_FILE_NOT_FOUND.0.cast_signed())
}

/// Whether `CreateProcessW` runs `file`, a full path, in cmd.exe: the end of the text decides
/// (also for a file with the name `.cmd`, which has no extension).
fn is_batch_file(file: &Path) -> bool {
    let text = file.as_os_str().as_encoded_bytes();
    let end = &text[text.len().saturating_sub(4)..];
    end.eq_ignore_ascii_case(b".cmd") || end.eq_ignore_ascii_case(b".bat")
}

fn has_byte(text: &OsStr, bytes: &[u8]) -> bool {
    text.as_encoded_bytes()
        .iter()
        .any(|byte| bytes.contains(byte))
}

fn invalid_argument(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

/// The command line that runs the batch file `script` in cmd.exe, which reads it as a command
/// before the program in the script sees it: the quotes of [`command_line`] let `&calc` in an
/// argument run (CVE-2024-24576). The rules are those of `std::process::Command`.
fn batch_command_line(script: &Path, args: &[OsString]) -> io::Result<Vec<u16>> {
    // `/v:OFF`: `!` is text. `/e:ON`: for `%` in `append_for_cmd`. `/d`: no AutoRun commands.
    let mut line: Vec<u16> = "cmd.exe /e:ON /v:OFF /d /c \"".encode_utf16().collect();
    append_for_cmd(&mut line, script.as_os_str(), true);
    for arg in args {
        if has_byte(arg, b"\r\n") {
            return Err(invalid_argument(
                "a batch file cannot get an argument with a line break",
            ));
        }
        line.push(u16::from(b' '));
        append_for_cmd(&mut line, arg, needs_quotes_for_cmd(arg));
    }
    line.extend([u16::from(b'"'), 0]);
    Ok(line)
}

/// All text but what is known to be safe. A `\` at the end too: a script can put the argument
/// in quotes of its own.
fn needs_quotes_for_cmd(arg: &OsStr) -> bool {
    let safe = |c: char| c.is_alphanumeric() || r"#$*+-./:?@\_".contains(c);
    arg.is_empty()
        || arg.as_encoded_bytes().ends_with(br"\")
        || char::decode_utf16(arg.encode_wide()).any(|c| !c.is_ok_and(safe))
}

fn append_for_cmd(line: &mut Vec<u16>, text: &OsStr, quoted: bool) {
    let (quote, backslash, percent) = (u16::from(b'"'), u16::from(b'\\'), u16::from(b'%'));
    if quoted {
        line.push(quote);
    }
    let mut backslashes = 0;
    for c in text.encode_wide() {
        if c == backslash {
            backslashes += 1;
        } else {
            if c == quote {
                // `""` is a quote for the program, and stays in the quotes for cmd.exe.
                line.extend(std::iter::repeat_n(backslash, backslashes));
                line.push(quote);
            } else if c == percent {
                // `%cd:~,%` is always empty: it takes the `%` that would start a variable.
                line.extend("%%cd:~,".encode_utf16());
            }
            backslashes = 0;
        }
        line.push(c);
    }
    if quoted {
        line.extend(std::iter::repeat_n(backslash, backslashes));
        line.push(quote);
    }
}

/// Join program and arguments with the quoting rules of the MSVC runtime (as std does).
fn command_line(program: &OsStr, args: &[OsString]) -> Vec<u16> {
    let mut line = Vec::new();
    for (i, arg) in std::iter::once(program)
        .chain(args.iter().map(OsString::as_os_str))
        .enumerate()
    {
        if i > 0 {
            line.push(u16::from(b' '));
        }
        append_quoted(&mut line, arg);
    }
    line.push(0);
    line
}

fn append_quoted(line: &mut Vec<u16>, arg: &OsStr) {
    let (quote, backslash, space, tab) = (
        u16::from(b'"'),
        u16::from(b'\\'),
        u16::from(b' '),
        u16::from(b'\t'),
    );
    let needs_quotes = arg.is_empty()
        || arg
            .encode_wide()
            .any(|c| c == space || c == tab || c == quote);
    if !needs_quotes {
        line.extend(arg.encode_wide());
        return;
    }
    line.push(quote);
    let mut backslashes = 0;
    for c in arg.encode_wide() {
        if c == backslash {
            backslashes += 1;
        } else {
            if c == quote {
                line.extend(std::iter::repeat_n(backslash, backslashes + 1));
            }
            backslashes = 0;
        }
        line.push(c);
    }
    line.extend(std::iter::repeat_n(backslash, backslashes));
    line.push(quote);
}

/// The inherited environment with the command's changes, as a sorted, double-NUL
/// terminated UTF-16 block. Keys compare case-insensitively.
fn environment_block(command: &Command) -> Vec<u16> {
    let mut vars: BTreeMap<String, (OsString, OsString)> = std::env::vars_os()
        .map(|(key, value)| (env_key(&key), (key, value)))
        .collect();
    for (key, value) in command.env_changes() {
        match value {
            Some(value) => vars.insert(env_key(key), (key.to_owned(), value.to_owned())),
            None => vars.remove(&env_key(key)),
        };
    }
    let mut block = Vec::new();
    for (key, value) in vars.values() {
        block.extend(key.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

fn env_key(key: &OsStr) -> String {
    key.to_string_lossy().to_uppercase()
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

pub(crate) struct Master(Arc<PseudoConsole>);

impl Master {
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        self.0.resize(size)
    }

    /// Every process started under the shell, children before grandchildren; not the shell.
    pub(crate) fn descendants(&self, shell: u32) -> Vec<ProcessInfo> {
        let Some(processes) = processes() else {
            return Vec::new();
        };
        let mut found: Vec<ProcessInfo> = Vec::new();
        let mut parents = vec![shell];
        let mut next = 0;
        // Bounded: recycled pids can make the parent links loop.
        while next < parents.len() && parents.len() < 256 {
            let parent = parents[next];
            next += 1;
            for (pid, ppid, name) in &processes {
                if *ppid == parent && *pid != parent && !parents.contains(pid) {
                    parents.push(*pid);
                    found.push(ProcessInfo {
                        pid: *pid,
                        name: name.clone(),
                    });
                }
            }
        }
        found
    }

    /// Consoles have no foreground process group: follow the processes started under the
    /// shell, newest first, to the end of the chain.
    pub(crate) fn foreground_process(&self, shell: u32) -> Option<ProcessInfo> {
        let processes = processes()?;
        let name_of = |pid: u32| processes.iter().find(|p| p.0 == pid).map(|p| p.2.clone());
        let mut current = ProcessInfo {
            pid: shell,
            name: name_of(shell)?,
        };
        // The pseudo console's own host process is not a program the user started.
        let host = |name: &str| {
            name.eq_ignore_ascii_case("conhost.exe") || name.eq_ignore_ascii_case("OpenConsole.exe")
        };
        // Bounded: recycled pids can make the parent links loop.
        for _ in 0..64 {
            let Some((pid, _, name)) = processes.iter().rev().find(|&&(pid, parent, ref name)| {
                parent == current.pid && pid != parent && !host(name)
            }) else {
                break;
            };
            current = ProcessInfo {
                pid: *pid,
                name: name.clone(),
            };
        }
        Some(current)
    }

    #[expect(clippy::unused_self, reason = "the API of every system")]
    pub(crate) fn process_facts(
        &self,
        shell: u32,
        pid: u32,
        _deadline: Instant,
    ) -> io::Result<Option<ProcessFacts>> {
        process_facts(shell, pid)
    }

    #[expect(clippy::unused_self, reason = "the API of every system")]
    #[expect(clippy::unnecessary_wraps, reason = "the API of every system")]
    pub(crate) fn process_start(&self, pid: u32, _deadline: Instant) -> io::Result<Option<u64>> {
        Ok(process_start(pid))
    }

    #[expect(clippy::unused_self, reason = "the API of every system")]
    pub(crate) fn process_cwd(&self, pid: u32, _deadline: Instant) -> Option<PathBuf> {
        process_cwd(pid)
    }
}

/// [`crate::PtyMaster::process_facts`]: the parents from a snapshot of every process.
fn process_facts(shell: u32, pid: u32) -> io::Result<Option<ProcessFacts>> {
    let Some(processes) = processes() else {
        return Err(io::Error::last_os_error());
    };
    let parent_of = |pid: u32| processes.iter().find(|p| p.0 == pid).map(|p| p.1);
    if parent_of(pid).is_none() {
        return Ok(None);
    }
    let mut depth = None;
    let mut current = pid;
    // Bounded: recycled pids can make the parent links loop. ponytail: a parent that
    // ended can have its pid reused by an unrelated process; compare start times if
    // that ever matters (the mac is the real proof).
    for steps in 0..64 {
        if current == shell {
            depth = Some(steps);
            break;
        }
        match parent_of(current) {
            Some(parent) if parent != current && parent != 0 => current = parent,
            _ => break,
        }
    }
    // A process this user cannot open is not this user's.
    let (start, user) = open_process(pid).map_or((0, None), |process| {
        (start_time(&process), token_user(raw(&process)))
    });
    Ok(Some(ProcessFacts {
        start,
        // SAFETY: the pseudo handle of this process needs no closing.
        same_user: user.is_some() && user == token_user(unsafe { GetCurrentProcess() }),
        depth,
    }))
}

/// [`crate::PtyMaster::process_start`] without a snapshot: the process opened by its pid.
/// One that this user cannot open does not run as far as an owner check goes: an owner
/// was this user's.
fn process_start(pid: u32) -> Option<u64> {
    let process = open_process(pid)?;
    let mut code = 0u32;
    // SAFETY: an open process handle.
    unsafe { GetExitCodeProcess(raw(&process), &mut code) }.ok()?;
    // An ended process stays open while someone holds a handle to it.
    (code == STILL_ACTIVE.0.cast_unsigned()).then(|| start_time(&process))
}

fn open_process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: the handle is owned from here on.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: as above.
    Some(unsafe { OwnedHandle::from_raw_handle(process.0) })
}

/// When the process started, in 100 ns steps since 1601 (0: unknown).
fn start_time(process: &OwnedHandle) -> u64 {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: four writable FILETIMEs and an open process handle.
    if unsafe { GetProcessTimes(raw(process), created, exited, kernel, user) }.is_err() {
        return 0;
    }
    (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
}

/// The bytes of the SID of the user `process` runs as.
fn token_user(process: HANDLE) -> Option<Vec<u8>> {
    let mut token = HANDLE::default();
    // SAFETY: `token` is written on success and owned from then on.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
    // SAFETY: as above.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    // Aligned for TOKEN_USER; 256 bytes hold it and the longest SID (68 bytes).
    let mut buffer = [0u64; 32];
    let mut len = 0u32;
    // SAFETY: the buffer is writable for the size passed.
    unsafe {
        GetTokenInformation(
            raw(&token),
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            256,
            &mut len,
        )
    }
    .ok()?;
    // SAFETY: the call filled a TOKEN_USER at the start of the buffer.
    let sid = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() }.User.Sid;
    // SAFETY: the SID lies in the buffer, which lives until the copy.
    let bytes =
        unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize) };
    Some(bytes.to_vec())
}

pub(crate) fn elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle of this process; `token` is owned from then on.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    // SAFETY: as above.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY: `elevation` is writable for the size passed.
    let read = unsafe {
        GetTokenInformation(
            raw(&token),
            TokenElevation,
            Some((&raw mut elevation).cast()),
            u32::try_from(std::mem::size_of::<TOKEN_ELEVATION>()).unwrap_or(0),
            &mut len,
        )
    };
    read.is_ok() && elevation.TokenIsElevated != 0
}

pub(crate) fn user_id() -> String {
    // SAFETY: the pseudo handle of this process.
    token_user(unsafe { GetCurrentProcess() })
        .unwrap_or_default()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// (pid, parent pid, executable name) of every process, in the order the system lists
/// them.
fn processes() -> Option<Vec<(u32, u32, String)>> {
    // SAFETY: a process snapshot needs no other arguments; it is closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    // SAFETY: the snapshot handle was just created and is owned from here on.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.0) };
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).ok()?,
        ..PROCESSENTRY32W::default()
    };
    let mut out = Vec::new();
    // SAFETY: `entry` is a writable PROCESSENTRY32W with `dwSize` set.
    let mut more = unsafe { Process32FirstW(raw(&snapshot), &mut entry) }.is_ok();
    while more {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        out.push((
            entry.th32ProcessID,
            entry.th32ParentProcessID,
            String::from_utf16_lossy(&entry.szExeFile[..len]),
        ));
        // SAFETY: as above.
        more = unsafe { Process32NextW(raw(&snapshot), &mut entry) }.is_ok();
    }
    Some(out)
}

/// Another process's directory lives in its memory; not read on Windows.
pub(crate) fn process_cwd(_pid: u32) -> Option<PathBuf> {
    None
}

pub(crate) fn hostname() -> Option<String> {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.is_empty())
}

pub(crate) struct Child {
    process: OwnedHandle,
    pid: u32,
    console: Arc<PseudoConsole>,
    status: OnceLock<ExitStatus>,
}

impl Child {
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status.get() {
            return Ok(*status);
        }
        let process = raw(&self.process);
        // SAFETY: the process handle is open for the lifetime of `self`.
        if unsafe { WaitForSingleObject(process, INFINITE) } == WAIT_FAILED {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0u32;
        // SAFETY: as above.
        unsafe { GetExitCodeProcess(process, &mut code)? };
        // A console that was not released stays open after its client exits, and the reader
        // would never see end of file. A released one exits by itself.
        if self.console.api.release.is_none() {
            self.console.close();
        }
        let status = ExitStatus {
            code: Some(code.cast_signed()),
            signal: None,
        };
        Ok(*self.status.get_or_init(|| status))
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        self.status.get().copied()
    }

    pub(crate) fn hangup(&self) -> io::Result<()> {
        if self.status.get().is_none() {
            // Closing sends CTRL_CLOSE_EVENT to the clients and waits for conhost, so do it
            // off the caller's (usually the UI) thread.
            let console = self.console.clone();
            std::thread::Builder::new()
                .name("kukka-conpty-close".into())
                .spawn(move || console.close())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Arguments survive the trip through a command line as Windows programs split it.
    #[test]
    fn command_lines_split_back_into_the_arguments() {
        use std::os::windows::ffi::OsStringExt;
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::UI::Shell::CommandLineToArgvW;
        use windows::core::PCWSTR;

        let args: Vec<OsString> = [
            "-NoExit",
            "-Command",
            ". 'C:\\Program Files\\kukka\\kukka.ps1'",
            "",
            "say \"hi\"",
            "C:\\dir with space\\",
            "back\\\\slashes\\\"quote",
            "tab\there",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let program = OsStr::new("C:\\Program Files\\PowerShell\\7\\pwsh.exe");
        let line = command_line(program, &args);
        let mut count = 0;
        // SAFETY: `line` is NUL-terminated; the result is freed with LocalFree below.
        let argv = unsafe { CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count) };
        assert!(!argv.is_null());
        // SAFETY: CommandLineToArgvW returned `count` valid strings.
        let split: Vec<OsString> = (0..count as usize)
            .map(|i| unsafe { OsString::from_wide((*argv.add(i)).as_wide()) })
            .collect();
        // SAFETY: allocated by CommandLineToArgvW.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(argv.cast())));
        }
        assert_eq!(split[0], program);
        assert_eq!(&split[1..], &args[..]);
    }

    /// Text that cmd.exe reads as more than text when it is not quoted for it.
    const HOSTILE: &[&str] = &[
        "https://example.com/?a=1&b=2",
        "https://example.com/&echo.>pwned",
        r#"https://example.com/"&echo.>pwned&""#,
        r#"https://example.com/\"&echo.>pwned&rem "#,
        "https://example.com/^&echo.>pwned",
        "https://example.com/|echo.>pwned",
        "https://example.com/100%OS%25?x=%PATH%",
        "https://example.com/%CMDCMDLINE:~-1%&echo.>pwned",
        "https://example.com/!OS!",
        "https://example.com/<a>(b)",
        "a,b;c=d",
        r"C:\dir with space\a & b, c.txt",
        r"C:\dir with space\",
        r"C:\dir\",
        "tab\there",
        "'single' `back`",
        "a\u{a0}b\u{3000}c",
        "J\u{f6}rg",
        "",
    ];

    /// An empty directory whose name has `name`.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kukka {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const OUTPUT: &str = "KUKKA_TEST_ARGUMENTS";

    /// The arguments of `--exact` that run only [`writes_its_arguments`].
    fn writer() -> [String; 2] {
        let module = module_path!().split_once("::").unwrap().1;
        ["--exact".into(), format!("{module}::writes_its_arguments")]
    }

    /// The program of the test below (this test binary): it writes the arguments that it got
    /// after those of [`writer`]. Without that test it does nothing.
    #[test]
    fn writes_its_arguments() {
        if let Some(output) = std::env::var_os(OUTPUT) {
            let args: Vec<String> = std::env::args().skip(3).collect();
            std::fs::write(output, args.join("\n")).unwrap();
        }
    }

    /// Runs `program` in a terminal with `args`; what [`writes_its_arguments`] got.
    fn arguments_in_a_pane(program: &Path, args: &[&str], cwd: &Path) -> Option<String> {
        use std::io::Read;

        let output = cwd.join("output");
        let command = Command::new(program)
            .args(args)
            .env(OUTPUT, &output)
            .cwd(cwd);
        let mut pty = crate::spawn(&command, PtySize::new(80, 24)).unwrap();
        let reader = std::thread::spawn(move || {
            let _ = pty.reader.read_to_end(&mut Vec::new());
        });
        pty.child.wait().unwrap();
        reader.join().unwrap();
        drop((pty.writer, pty.master));
        let text = std::fs::read_to_string(&output).ok();
        let _ = std::fs::remove_file(output);
        text
    }

    /// Each text of `texts` that does not come unchanged as the last argument of a pane, or
    /// that ran a command. The programs: this test binary, and batch files that give it their
    /// arguments, as `code.cmd` does. `name` is in the directory of the batch files.
    fn not_text(name: &str, texts: &[&str]) -> Vec<String> {
        let dir = temp_dir(name);
        let exe = std::env::current_exe().unwrap();
        let [exact, test] = writer();
        let script = format!("@echo off\r\n\"{}\" {exact} {test} %*\r\n", exe.display());
        for name in ["tool.cmd", "tool.BAT"] {
            std::fs::write(dir.join(name), &script).unwrap();
        }
        let mut wrong = Vec::new();
        for text in texts {
            for (program, args) in [
                (exe.clone(), vec![exact.as_str(), &test, text]),
                (dir.join("tool.cmd"), vec![text]),
                // Windows reads it as `tool.BAT`.
                (dir.join("tool.BAT. ."), vec![text]),
            ] {
                let got = arguments_in_a_pane(&program, &args, &dir);
                let files = std::fs::read_dir(&dir).unwrap().count();
                if got.as_deref() != Some(text) || files != 2 {
                    let program = program.file_name().unwrap().display();
                    wrong.push(format!(
                        "{program}: {text:?} came as {got:?}, {files} files"
                    ));
                }
                let _ = std::fs::remove_file(dir.join("pwned"));
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        wrong
    }

    fn text(wide: &[u16]) -> String {
        let (end, text) = wide.split_last().unwrap();
        assert_eq!(*end, 0, "NUL-terminated");
        String::from_utf16(text).unwrap()
    }

    /// The application and the command line for `program`.
    fn start(program: &Path, args: &[&str]) -> io::Result<(String, String)> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (application, line) = start_line(program.as_os_str(), &args)?;
        Ok((text(&application), text(&line)))
    }

    #[test]
    fn the_file_that_starts_decides_how_arguments_are_quoted() {
        let dir = temp_dir("types");
        let files = [
            "tool.cmd",
            "Other.BaT",
            ".cmd",
            "plain.exe",
            "tool.cmd.exe",
            "noext",
        ];
        for file in files {
            std::fs::write(dir.join(file), "").unwrap();
        }
        let cmd = text(&wide(cmd_exe().unwrap().as_os_str()));
        for (name, file) in [
            ("tool.cmd", "tool.cmd"),
            ("TOOL.CMD", "TOOL.CMD"),
            ("tool.cmd.", "tool.cmd"),
            ("tool.cmd ", "tool.cmd"),
            ("tool.cmd. . ", "tool.cmd"),
            ("other.bat", "other.bat"),
            (".cmd", ".cmd"),
            (r".\x\..\tool.cmd", "tool.cmd"),
            ("x/../tool.cmd", "tool.cmd"),
        ] {
            let (application, line) = start(&dir.join(name), &["&calc"]).unwrap();
            assert_eq!(application, cmd, "{name}");
            let script = dir.join(file);
            assert_eq!(
                line,
                format!(
                    r#"cmd.exe /e:ON /v:OFF /d /c ""{}" "&calc"""#,
                    script.display()
                ),
                "{name}"
            );
        }
        for (name, file) in [
            ("plain.exe", "plain.exe"),
            ("plain", "plain.exe"),
            ("plain.exe. ", "plain.exe"),
            ("tool.cmd.exe", "tool.cmd.exe"),
            ("noext", "noext"),
        ] {
            let program = dir.join(name);
            let (application, line) = start(&program, &["&calc"]).unwrap();
            assert_eq!(application, dir.join(file).to_str().unwrap(), "{name}");
            assert_eq!(line, format!("\"{}\" &calc", program.display()), "{name}");
        }
        std::fs::create_dir(dir.join("folder.exe")).unwrap();
        for name in [
            "missing.cmd",
            "tool",
            "",
            "folder.exe",
            "tool.cmd\"",
            "tool.cmd\0",
        ] {
            let err = start(&dir.join(name), &["&calc"]).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::NotFound, "{name:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The name that `CreateProcessW` gets decides, not the file that a link leads to: Windows
    /// does not run `link.exe` in cmd.exe.
    #[test]
    fn a_link_counts_by_its_own_name() {
        use std::os::windows::fs::symlink_file;

        let dir = temp_dir("links");
        for (file, link) in [("tool.cmd", "link.exe"), ("tool.exe", "link.cmd")] {
            std::fs::write(dir.join(file), "").unwrap();
            if symlink_file(dir.join(file), dir.join(link)).is_err() {
                eprintln!("no permission to make a link: not tested");
                return;
            }
        }
        let cmd = text(&wide(cmd_exe().unwrap().as_os_str()));
        let link = dir.join("link.exe");
        let (application, line) = start(&link, &["&calc"]).unwrap();
        assert_eq!(application, link.to_str().unwrap());
        assert!(line.ends_with("\" &calc"), "{line}");
        let (application, line) = start(&dir.join("link.cmd"), &["&calc"]).unwrap();
        assert_eq!(application, cmd);
        assert!(line.ends_with("\" \"&calc\"\""), "{line}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `cmd /c ...` as the command of a pane: the user writes for cmd.exe.
    #[test]
    fn cmd_itself_gets_its_arguments_as_they_are() {
        let cmd = text(&wide(cmd_exe().unwrap().as_os_str()));
        for program in ["cmd", "cmd.exe", "CMD.EXE"] {
            let (application, line) =
                start(Path::new(program), &["/d", "/c", "echo %OS% & echo 1>x"]).unwrap();
            assert!(application.eq_ignore_ascii_case(&cmd), "{application}");
            assert_eq!(line, format!("{program} /d /c \"echo %OS% & echo 1>x\""));
        }
    }

    #[test]
    fn arguments_that_cannot_be_text_are_an_error() {
        let dir = temp_dir("errors");
        let script = dir.join("tool.cmd");
        std::fs::write(&script, "").unwrap();
        let exe = std::env::current_exe().unwrap();
        for (program, arg) in [
            (&script, "a\nb"),
            (&script, "a\r&calc"),
            (&script, "a\0b"),
            (&exe, "a\0b"),
        ] {
            let err = start(program, &[arg]).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{arg:?}");
        }
        let (_, line) = start(&exe, &["a\nb"]).unwrap();
        assert!(line.ends_with("a\nb"), "a program can get a line break");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn arguments_of_a_batch_file_are_quoted_for_cmd() {
        let line = |arg: &str| {
            let line = batch_command_line(Path::new(r"C:\a b\t.cmd"), &[arg.into()]).unwrap();
            let line = text(&line);
            let start = r#"cmd.exe /e:ON /v:OFF /d /c ""C:\a b\t.cmd" "#;
            let rest = line.strip_prefix(start).unwrap();
            rest.strip_suffix('"').unwrap().to_owned()
        };
        for (arg, quoted) in [
            // A script can compare it with `%1`.
            ("build", "build"),
            (r"C:\dir\a-b_1.txt", r"C:\dir\a-b_1.txt"),
            ("", r#""""#),
            ("a b", r#""a b""#),
            ("a&b", r#""a&b""#),
            (r"C:\dir\", r#""C:\dir\\""#),
            (r#"a"b"#, r#""a""b""#),
            (r#"a\"b"#, r#""a\\""b""#),
            ("%OS%", r#""%%cd:~,%OS%%cd:~,%""#),
            ("a\u{a0}b", "\"a\u{a0}b\""),
            ("J\u{f6}rg", "J\u{f6}rg"),
        ] {
            assert_eq!(line(arg), quoted, "{arg:?}");
        }
    }

    /// A link of the terminal is an argument of the program of a pane: it must never run a
    /// command, also when the program is a batch file, which cmd.exe runs.
    #[test]
    fn arguments_reach_a_pane_as_text() {
        let wrong = not_text("arguments", HOSTILE);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_batch_file_can_be_in_any_directory() {
        let wrong = not_text(
            "a & 100%OS% (b) ^c",
            &["https://example.com/?a=1&b=2", "plain"],
        );
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// The owner check sees this process and its parent, its user and when it started,
    /// and nothing for a pid that is not in use.
    #[test]
    fn process_facts_follow_the_parents() {
        let me = std::process::id();
        let parent = processes().unwrap().iter().find(|p| p.0 == me).unwrap().1;
        let facts = process_facts(me, me).unwrap().unwrap();
        assert_eq!((facts.same_user, facts.depth), (true, Some(0)));
        assert_ne!(facts.start, 0);
        assert_eq!(process_facts(me, me).unwrap().unwrap().start, facts.start);
        assert_eq!(process_start(me), Some(facts.start));
        assert_eq!(process_facts(parent, me).unwrap().unwrap().depth, Some(1));
        let above = process_facts(me, parent).unwrap();
        assert!(above.is_none_or(|facts| facts.depth.is_none()), "{above:?}");
        // Pids are multiples of 4 far below this one.
        assert_eq!(process_facts(me, u32::MAX - 3).unwrap(), None);
        assert_eq!(process_start(u32::MAX - 3), None);
        // A SID: revision 1, then the rest.
        assert!(
            user_id().starts_with("01") && user_id().len() >= 24,
            "{}",
            user_id()
        );
        // Elevated or not as the runner is; the token must be readable either way.
        let _ = elevated();
    }
}
