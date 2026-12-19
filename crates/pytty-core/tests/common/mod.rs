//! Helpers shared by the integration tests that run real programs.

/// `unix` run by `/bin/sh -c`, or `windows` by `cmd.exe /d /c` (`/d`: no AutoRun scripts).
pub fn script<'a>(unix: &'a str, windows: &'a str) -> Vec<&'a str> {
    if cfg!(windows) {
        vec!["cmd.exe", "/d", "/c", windows]
    } else {
        vec!["/bin/sh", "-c", unix]
    }
}

/// Wine runs ConPTY, but its clients get no console handles and print nothing.
#[cfg(windows)]
pub fn without_pty() -> bool {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::core::{s, w};
    // SAFETY: both names are static NUL-terminated strings; ntdll is always loaded.
    let wine = unsafe {
        GetModuleHandleW(w!("ntdll.dll"))
            .is_ok_and(|ntdll| GetProcAddress(ntdll, s!("wine_get_version")).is_some())
    };
    if wine {
        eprintln!("skipped: Wine's ConPTY gives programs no console");
    }
    wine
}

#[cfg(not(windows))]
pub fn without_pty() -> bool {
    false
}
