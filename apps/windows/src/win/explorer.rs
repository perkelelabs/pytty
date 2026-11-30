//! The file manager: opens a folder, or the folder of a file with the file selected.
//!
//! A file is selected with `SHOpenFolderAndSelectItems`, not with `explorer.exe /select,`: that
//! command line has its own rules for commas and quotes, which are not the rules that
//! `std::process::Command` quotes for, and it starts a new Explorer window each time.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    ILFree, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, SHParseDisplayName,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{Result, w};

use super::util::{log, pcwstr};

/// Shows `path` in the file manager. On a thread of its own: the shell reads the folder, and a
/// network drive can be slow. A file that cannot be selected opens its folder.
pub fn show(path: PathBuf, directory: bool) {
    std::thread::spawn(move || {
        // SAFETY: this thread has no COM yet; `CoUninitialize` follows a success.
        let com =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let folder = path.parent().filter(|_| !directory);
        let result = match folder {
            None => open_folder(&path),
            Some(folder) => select(&path).or_else(|err| {
                log!("selecting {} failed: {err}", path.display());
                open_folder(folder)
            }),
        };
        if let Err(err) = result {
            log!("showing {} failed: {err}", path.display());
        }
        if com.is_ok() {
            // SAFETY: see above.
            unsafe { CoUninitialize() };
        }
    });
}

/// `path` as the shell reads it: with `\` only and without `..` (a link of the terminal can be
/// `src/../a.rs`), NUL-terminated.
fn shell_path(path: &Path) -> std::io::Result<Vec<u16>> {
    let path = std::path::absolute(path)?;
    Ok(path.as_os_str().encode_wide().chain([0]).collect())
}

/// Opens the folder of the file `path` with the file selected.
fn select(path: &Path) -> Result<()> {
    let path = shell_path(path)?;
    let mut item = std::ptr::null_mut();
    // SAFETY: a NUL-terminated path; the shell allocates `item`, which `ILFree` frees. Without
    // a list of items, the function selects `item` itself in its folder.
    unsafe {
        SHParseDisplayName(pcwstr(&path), None, &mut item, 0, None)?;
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        result
    }
}

/// Opens `folder` with the program of the user for folders. The `\` at the end keeps the shell
/// from running `folder.exe`.
fn open_folder(folder: &Path) -> Result<()> {
    let folder = shell_path(&folder.join(""))?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // This thread has no message loop and ends after the call.
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: pcwstr(&folder),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: a valid struct; its strings outlive the call.
    unsafe { ShellExecuteExW(&mut info) }
}
