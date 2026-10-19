//! `Event::Download` (OSC 1337 File with `inline=0`, iTerm2's `it2dl`): a program sent a
//! file. Never written silently: the system Save dialog asks where, starting in Downloads
//! with the sent name.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FOLDERID_Downloads, FileSaveDialog, IFileSaveDialog, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_FILESYSPATH,
};
use windows::core::Result;

use super::util::{pcwstr, wide};

/// Ask where to save `name` (a program-chosen name, reduced to a plain file name). `None`
/// when the user cancels.
pub fn ask_save_path(owner: Option<HWND>, name: &str) -> Result<Option<PathBuf>> {
    let file_name = safe_file_name(name);
    let title = wide("Save file sent by the terminal program");
    let file_name_w = wide(&file_name);
    // SAFETY: the shell's Save dialog, modal on our UI thread; the returned path string is
    // freed with CoTaskMemFree.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(pcwstr(&title))?;
        dialog.SetFileName(pcwstr(&file_name_w))?;
        if let Ok(downloads) =
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None)
        {
            let _ = dialog.SetFolder(&downloads);
        }
        if dialog.Show(owner).is_err() {
            // Cancelled (ERROR_CANCELLED) or the dialog could not open: nothing is saved.
            return Ok(None);
        }
        let item = dialog.GetResult()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(result)
    }
}

/// Keep only the last path component and drop characters Windows forbids in file names.
fn safe_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = last
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') && !c.is_control())
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').to_owned();
    if cleaned.is_empty() {
        "download".to_owned()
    } else {
        cleaned
    }
}
