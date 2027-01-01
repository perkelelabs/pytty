//! File operations an installer needs on Windows: renames and deletes that retry while
//! antivirus or the indexer briefly hold a fresh file, listing, and an all-or-nothing delete.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_NONE,
    FileDispositionInfo, OPEN_EXISTING, SetFileInformationByHandle,
};
use windows::core::{HRESULT, HSTRING};

use crate::payload::native_path;

/// Access denied, sharing violation, lock violation: what a scanner holding a file causes.
fn transient(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

/// Retries `op` while `transient` says its error will pass, backing off from 10 ms to 250 ms
/// for about 5 s in all. The first attempt runs at once: this only costs time when a file
/// really is held (antivirus and the indexer open fresh files for a moment).
fn retry<T, E>(
    mut op: impl FnMut() -> Result<T, E>,
    transient: impl Fn(&E) -> bool,
) -> Result<T, E> {
    let mut delay = Duration::from_millis(10);
    let mut waited = Duration::ZERO;
    loop {
        match op() {
            Err(err) if transient(&err) && waited < Duration::from_secs(5) => {
                thread::sleep(delay);
                waited += delay;
                delay = (delay * 2).min(Duration::from_millis(250));
            }
            result => return result,
        }
    }
}

pub fn rename(from: &Path, to: &Path) -> Result<()> {
    retry(|| fs::rename(from, to), transient)
        .with_context(|| format!("cannot move {} to {}", from.display(), to.display()))
}

/// Removes the folder `dir` only if no program uses a file in it, a running program of the
/// folder included: otherwise every file stays. `order`: the files that go first and last, so
/// that a stop in the middle leaves a folder that shows what it is. `wait`: give a scanner that
/// reads a fresh file the time to finish.
pub fn remove_unused_dir(dir: &Path, order: (&str, &str), wait: bool) -> Result<()> {
    let mut files = list_files(dir)?;
    files.sort_by_key(|file| match file {
        file if file == order.0 => 0,
        file if file == order.1 => 2,
        _ => 1,
    });
    if wait {
        delete_all_or_nothing(dir, &files)?;
    } else {
        try_delete(dir, &files).map_err(Busy::error)?;
    }
    // Only folders are left. One that a program has as its working directory stays, empty.
    fs::remove_dir_all(dir).with_context(|| format!("cannot remove {}", dir.display()))
}

/// The Windows error code behind `err`, if it comes from a file operation.
pub fn os_code(err: &anyhow::Error) -> Option<i32> {
    err.chain()
        .find_map(|cause| cause.downcast_ref::<io::Error>()?.raw_os_error())
}

/// Removes `dir` and the folders above it up to (not including) `stop` while they are empty
/// (or already gone).
pub fn remove_empty_dirs(dir: &Path, stop: &Path) {
    let mut current = Some(dir);
    while let Some(path) = current.filter(|path| *path != stop) {
        match fs::remove_dir(path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => break,
            _ => current = path.parent(),
        }
    }
}

/// Removes the folders of the deleted `files` (relative to `dir`), `dir` itself and the
/// folders above it up to (not including) `stop` while they are empty. A folder with a file
/// that setup did not install stays, as does an empty one that setup did not make.
pub fn remove_folders_of(dir: &Path, files: &[String], stop: &Path) {
    let folders: BTreeSet<PathBuf> = files
        .iter()
        .filter_map(|file| native_path(dir, file).parent().map(Path::to_path_buf))
        .collect();
    for folder in folders {
        remove_empty_dirs(&folder, stop);
    }
}

/// Every file below `dir`, as '/'-separated relative paths.
pub fn list_files(dir: &Path) -> Result<Vec<String>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &format!("{prefix}{name}/"), out)?;
            } else {
                out.push(format!("{prefix}{name}"));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out).with_context(|| format!("cannot list {}", dir.display()))?;
    Ok(out)
}

/// Deletes `files` (relative to `dir`) all or nothing. Each is first opened exclusively,
/// which fails while another program has it open, then marked for deletion, which fails for
/// a running executable or a loaded DLL; any failure unmarks the others, so a half-removed
/// app never results. Files that are already gone are skipped. A sharing violation (a
/// scanner reading a file) is retried like the renames above.
pub fn delete_all_or_nothing(dir: &Path, files: &[String]) -> Result<()> {
    retry(|| try_delete(dir, files), |busy| busy.sharing).map_err(Busy::error)
}

struct Busy {
    path: String,
    why: String,
    sharing: bool,
}

impl Busy {
    fn error(self) -> anyhow::Error {
        anyhow!("{} is in use: {}", self.path, self.why)
    }
}

fn try_delete(dir: &Path, files: &[String]) -> Result<(), Busy> {
    struct Held(Vec<(HANDLE, String)>);
    impl Drop for Held {
        fn drop(&mut self) {
            for (handle, _) in &self.0 {
                // SAFETY: handles opened below and not closed elsewhere.
                let _ = unsafe { CloseHandle(*handle) };
            }
        }
    }
    let mut held = Held(Vec::new());
    for file in files {
        let path = native_path(dir, file);
        // SAFETY: a NUL-terminated path; the handle goes into `held`.
        let opened = unsafe {
            CreateFileW(
                &HSTRING::from(path.as_os_str()),
                DELETE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        };
        match opened {
            Ok(handle) => held.0.push((handle, path.display().to_string())),
            Err(err)
                if err.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
                    || err.code() == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0) => {}
            Err(err) => {
                return Err(Busy {
                    path: path.display().to_string(),
                    why: err.message(),
                    sharing: err.code() == HRESULT::from_win32(ERROR_SHARING_VIOLATION.0),
                });
            }
        }
    }
    let mark = |handle: HANDLE, delete: bool| {
        let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
        // SAFETY: an open handle with DELETE access and a FILE_DISPOSITION_INFO of the right size.
        unsafe {
            SetFileInformationByHandle(
                handle,
                FileDispositionInfo,
                &info as *const FILE_DISPOSITION_INFO as *const _,
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        }
    };
    for (i, (handle, path)) in held.0.iter().enumerate() {
        if let Err(err) = mark(*handle, true) {
            for (earlier, _) in &held.0[..i] {
                let _ = mark(*earlier, false);
            }
            return Err(Busy {
                path: path.clone(),
                why: err.message(),
                sharing: false,
            });
        }
    }
    // Closing the handles deletes the files.
    drop(held);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::stand_in::StandIn;

    #[test]
    fn nothing_goes_while_one_file_is_open() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        for name in ["a.txt", "bin/b.txt"] {
            fs::write(native_path(dir.path(), name), name).unwrap();
        }
        let files: Vec<String> = ["a.txt", "bin/b.txt", "gone.txt"]
            .map(String::from)
            .to_vec();
        let open = fs::File::open(dir.path().join("bin").join("b.txt")).unwrap();
        // Without the retries: an open file is a sharing violation, which they would wait out.
        let busy = try_delete(dir.path(), &files).expect_err("an open file stops the delete");
        assert!(
            busy.sharing && busy.path.ends_with("b.txt"),
            "{}: {}",
            busy.path,
            busy.why
        );
        assert!(dir.path().join("a.txt").exists() && dir.path().join("bin").join("b.txt").exists());
        drop(open);
        delete_all_or_nothing(dir.path(), &files).unwrap();
        assert!(
            !dir.path().join("a.txt").exists() && !dir.path().join("bin").join("b.txt").exists()
        );
        remove_empty_dirs(&dir.path().join("bin"), dir.path());
        assert!(!dir.path().join("bin").exists() && dir.path().exists());
    }

    #[test]
    fn the_folders_of_the_files_go_and_those_of_others_stay() {
        let temp = tempfile::tempdir().unwrap();
        let files: Vec<String> = [
            "pytty.exe",
            "bin/pytty.exe",
            "web/index.html",
            "web/client/hash/client.wasm",
            "web/fonts/a.ttf",
        ]
        .map(String::from)
        .to_vec();
        let install = |name: &str| {
            let dir = temp.path().join(name);
            for file in &files {
                let path = native_path(&dir, file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"x").unwrap();
            }
            dir
        };

        let dir = install("all");
        delete_all_or_nothing(&dir, &files).unwrap();
        remove_folders_of(&dir, &files, temp.path());
        assert!(!dir.exists() && temp.path().exists());

        let dir = install("notes");
        let notes = dir.join("web").join("fonts").join("notes.txt");
        fs::write(&notes, b"x").unwrap();
        delete_all_or_nothing(&dir, &files).unwrap();
        remove_folders_of(&dir, &files, temp.path());
        assert!(notes.exists());
        assert!(!dir.join("bin").exists() && !dir.join("web").join("client").exists());
    }

    #[test]
    fn a_running_exe_is_never_half_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("running.exe");
        StandIn::copy_to(&exe);
        fs::write(dir.path().join("data.txt"), b"x").unwrap();
        let child = StandIn::start(&exe, dir.path());
        let files: Vec<String> = ["data.txt", "running.exe"].map(String::from).to_vec();
        let result = try_delete(dir.path(), &files);
        drop(child);
        let busy = result.expect_err("a running exe stops the delete");
        assert!(
            busy.path.ends_with("running.exe"),
            "{}: {}",
            busy.path,
            busy.why
        );
        assert!(
            dir.path().join("data.txt").exists(),
            "data.txt was deleted although running.exe was not"
        );
        // With the retries: a scanner may still be looking at the fresh exe.
        delete_all_or_nothing(dir.path(), &files).unwrap();
        assert!(!exe.exists());
    }
}
