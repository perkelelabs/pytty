//! Windows ConPTY. Prefers a sideloaded `conpty.dll` (with `OpenConsole.exe`) next to the
//! executable, which is newer than the system's and supports grapheme-cluster widths;
//! falls back to the pseudo console in kernel32.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use windows::Win32::Foundation::{HANDLE, HMODULE, WAIT_FAILED};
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
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{HRESULT, HSTRING, PCSTR, PCWSTR, PWSTR, s, w};

use crate::{
    Command, ExitStatus, ProcessInfo, ProgramError, Pty, PtyMaster, PtyReader, PtySize, PtyWriter,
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
    let mut command_line = command_line(&program, &args);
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
                None,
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
    // A name without an extension gets `.exe`, also with a directory part.
    let name = match program.extension() {
        Some(_) => program.to_owned(),
        None => program.with_extension("exe"),
    };
    if program
        .parent()
        .is_some_and(|dir| !dir.as_os_str().is_empty())
    {
        return runnable(&name).map(|()| name);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| [root.join("System32"), root]);
    exe_dir
        .into_iter()
        .chain(std::env::current_dir().ok())
        .chain(system.into_iter().flatten())
        .chain(std::env::split_paths(&path))
        .map(|dir| dir.join(&name))
        .find(|candidate| runnable(candidate).is_ok())
        .ok_or_else(|| ProgramError::NotInPath(path.to_string_lossy().into_owned()))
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
}
