//! A running pytty: which processes run from the install folder, asking them to close, and
//! waiting for them to exit.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, TRUE, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
    RmStartSession,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR};

use crate::files::is_inside;

/// The app's top-level window class (`apps/windows/src/win/window.rs`).
const WINDOW_CLASS: &str = "PyTTYWindow";

#[derive(Clone, Debug)]
pub struct Running {
    pub pid: u32,
    pub exe: PathBuf,
}

/// Processes whose executable lies in one of `dirs` (pytty, its CLI, the ConPTY hosts),
/// except this one. Windows keeps the path that a program started from, also after the rename
/// of its folder: an old pytty that runs from a backup has the path of the install folder. Processes we may not query (other users') are not ours anyway.
pub fn running_in(dirs: &[PathBuf]) -> Vec<Running> {
    let dirs: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    // SAFETY: no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    let mut found = Vec::new();
    // SAFETY: a process snapshot, closed below.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return found;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` is a PROCESSENTRY32W with dwSize set.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while more {
        let pid = entry.th32ProcessID;
        if pid != me
            && let Some(exe) = image_path(pid)
            && dirs
                .iter()
                .any(|dir| is_inside(dir, &exe.display().to_string()))
        {
            found.push(Running { pid, exe });
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    // SAFETY: the snapshot handle from above.
    let _ = unsafe { CloseHandle(snapshot) };
    found
}

fn image_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: an owned handle, closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 32 * 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` characters.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    // SAFETY: the handle from above.
    let _ = unsafe { CloseHandle(process) };
    ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// The names of the programs that have one of `files` open, as the Restart Manager tells them.
/// It also counts programs that only run from a file, which does not stop a rename: `except`
/// leaves them out. Empty when Windows cannot tell, such as for a working directory.
pub fn with_open_files(files: &[PathBuf], except: &[Running]) -> Vec<String> {
    let files: Vec<HSTRING> = files.iter().map(|f| HSTRING::from(f.as_os_str())).collect();
    let files: Vec<PCWSTR> = files.iter().map(|f| PCWSTR(f.as_ptr())).collect();
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let mut session = 0;
    // SAFETY: `key` has the size that the call needs. The session ends below.
    if unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) }.is_err() {
        return Vec::new();
    }
    let mut found = vec![RM_PROCESS_INFO::default(); 64];
    let (mut needed, mut count, mut reasons) = (0, found.len() as u32, 0);
    // SAFETY: NUL-terminated paths, and `found` holds `count` entries.
    let listed = unsafe {
        RmRegisterResources(session, Some(&files), None, None).is_ok()
            && RmGetList(
                session,
                &mut needed,
                &mut count,
                Some(found.as_mut_ptr()),
                &mut reasons,
            )
            .is_ok()
    };
    // SAFETY: the session from above.
    let _ = unsafe { RmEndSession(session) };
    if !listed {
        return Vec::new();
    }
    let mut names: Vec<String> = found[..count as usize]
        .iter()
        .filter(|info| except.iter().all(|r| r.pid != info.Process.dwProcessId))
        .map(|info| {
            let name = info.strAppName;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..len])
        })
        .filter(|name| !name.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Asks the pytty windows of `running` to close (the app saves its session and asks about
/// tabs with programs still running), like clicking their close buttons. Returns how many.
pub fn close(running: &[Running]) -> usize {
    struct Search {
        pids: HashSet<u32>,
        asked: usize,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the `Search` passed to EnumWindows below, alive for the call.
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut pid = 0;
        // SAFETY: plain queries on a window handle EnumWindows gave us.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if search.pids.contains(&pid) {
            let mut class = [0u16; 64];
            // SAFETY: as above.
            let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
            if String::from_utf16_lossy(&class[..len]) == WINDOW_CLASS
                // SAFETY: posting to another process's window; a stale handle just fails.
                && unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
            {
                search.asked += 1;
            }
        }
        TRUE
    }
    let mut search = Search {
        pids: running.iter().map(|r| r.pid).collect(),
        asked: 0,
    };
    // SAFETY: the callback only uses `search`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize)) };
    search.asked
}

/// Waits until every process of `running` has exited, at most `timeout`.
pub fn wait(running: &[Running], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    running.iter().all(|process| {
        // SAFETY: an owned handle, closed below. A process that is gone cannot be opened.
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, process.pid) }) else {
            return true;
        };
        let left = deadline.saturating_duration_since(Instant::now());
        let millis = u32::try_from(left.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: a process handle with SYNCHRONIZE access.
        let exited = unsafe { WaitForSingleObject(handle, millis) } == WAIT_OBJECT_0;
        // SAFETY: the handle from above.
        let _ = unsafe { CloseHandle(handle) };
        exited
    })
}

/// "pytty.exe (2), OpenConsole.exe" for messages.
pub fn describe(running: &[Running]) -> String {
    let mut names: Vec<(String, usize)> = Vec::new();
    for process in running {
        let name = process
            .exe
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match names.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => names.push((name, 1)),
        }
    }
    names
        .iter()
        .map(|(name, count)| match count {
            1 => name.clone(),
            n => format!("{name} ({n})"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}
