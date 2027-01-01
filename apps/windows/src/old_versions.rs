//! What an update of a running pytty leaves. pytty-setup renames the install folder and puts
//! the new version in its place; the old folder stays while the old pytty uses it
//! (docs/windows.md#packaging, ADR 0045). The next pytty asks pytty-setup to remove it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The uninstaller in the install folder. The portable zip does not have it.
const SETUP: &str = "pytty-setup.exe";
/// The waits before each try. Right after Relaunch to Update, a shell of the old pytty or its
/// console host can still be at its end and use the old folder.
const TRIES: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(10),
    Duration::from_secs(60),
];
/// Between the name of the install folder and a number (`apps/windows-installer/src/folders.rs`).
const OLD: &str = ".pytty-setup-old";

/// Call before the first pane starts. A program that has the install folder as its working
/// directory stops an update, because Windows then cannot rename the folder. That is where
/// pytty starts after a double click on `pytty.exe`.
pub fn leave_install_folder() {
    let Some(dir) = install_folder() else { return };
    if std::env::current_dir().is_ok_and(|cwd| is_in(&cwd, &dir))
        && let Some(home) = std::env::home_dir()
    {
        // When it fails, only the update does not work, and setup tells the user why.
        let _ = std::env::set_current_dir(home);
    }
}

/// Starts pytty-setup if there is an old version next to the install folder. It removes only
/// what no program uses, and nothing while another setup runs. Works on a thread, which tries
/// again when something stays. What is left after that, the next start or setup removes.
pub fn remove() {
    let Some(dir) = install_folder() else { return };
    let started = std::thread::Builder::new()
        .name("old-versions".into())
        .spawn(move || {
            let setup = dir.join(SETUP);
            for wait in TRIES {
                std::thread::sleep(wait);
                if !has_old_version(&dir) || !setup.is_file() {
                    return;
                }
                // It has no window.
                let _ = Command::new(&setup)
                    .args(["--quiet", "--clean-up"])
                    .current_dir(std::env::temp_dir())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        });
    drop(started);
}

/// Whether `path` is `dir` or below it, as Windows compares names.
fn is_in(path: &Path, dir: &Path) -> bool {
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(dir))
}

fn install_folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_path_buf())
}

/// Only a hint: setup itself decides by the exact name.
fn has_old_version(dir: &Path) -> bool {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return false;
    };
    let old = format!("{}{OLD}", name.to_string_lossy()).to_lowercase();
    std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.starts_with(&old)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_in_itself_and_in_the_folders_above() {
        let dir = Path::new("/Programs/pytty");
        assert!(is_in(dir, dir) && is_in(Path::new("/programs/PyTTY/bin"), dir));
        assert!(!is_in(Path::new("/Programs/pytty2"), dir));
        assert!(!is_in(Path::new("/Programs"), dir));
    }

    #[test]
    fn finds_an_old_version_next_to_the_install_folder() {
        let temp = std::env::temp_dir().join(format!("pytty-old-versions-{}", std::process::id()));
        let dir = temp.join("pytty");
        std::fs::create_dir_all(&dir).unwrap();
        for other in ["pytty2.pytty-setup-old-1", "pytty.pytty-setup-new-1"] {
            std::fs::create_dir(temp.join(other)).unwrap();
        }
        let before = has_old_version(&dir);
        std::fs::create_dir(temp.join("PyTTY.pytty-setup-old-1")).unwrap();
        let after = has_old_version(&dir);
        std::fs::remove_dir_all(&temp).unwrap();
        assert!(!before && after);
    }
}
