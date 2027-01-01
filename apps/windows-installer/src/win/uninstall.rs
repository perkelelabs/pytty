//! Removing pytty: its files (all or nothing), the shortcut, the registry entries and the
//! PATH entry, then the uninstaller itself. Settings and state (`%APPDATA%\pytty`,
//! `%LOCALAPPDATA%\pytty`) stay, as do files in the folder that setup did not install.

use std::fs;
use std::io;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::install::Installed;
use super::log::log;
use super::{Report, backup, fsops, reg, shell};
use crate::files::same_path;
use crate::folders::Kind;
use crate::pathenv;
use crate::payload::SETUP;
use crate::registry::{APP_KEY, AUMID_KEY, UNINSTALL, VERBS};

pub fn uninstall(installed: &Installed, report: &dyn Report) -> Result<()> {
    let dir = installed.dir.as_path();
    // Run from the install folder (Apps & features): this exe goes last, see below.
    let me = std::env::current_exe().context("cannot find this program")?;
    let running_inside = same_path(
        &me.display().to_string(),
        &dir.join(SETUP).display().to_string(),
    );
    let files: Vec<String> = installed
        .files_or_default()
        .into_iter()
        .filter(|path| !(running_inside && path == SETUP))
        .collect();

    report.step("Removing pytty's files");
    // First the folders of earlier versions: a file in use stops the uninstall before it
    // changes the install.
    remove_leftovers(installed)?;
    fsops::delete_all_or_nothing(dir, &files)?;
    log!("removed {} files from {}", files.len(), dir.display());
    report.fraction(0.6);

    report.step("Removing the shortcut, the PATH entry and the registration");
    let mut failed = Vec::new();
    let mut attempt = |what: &str, result: Result<()>| {
        if let Err(err) = result {
            log!("{what}: {err:#}");
            failed.push(what.to_string());
        }
    };
    attempt("the Start-menu shortcut", remove_shortcut());
    for root in VERBS {
        attempt(root, reg::delete(root));
    }
    attempt(AUMID_KEY, reg::delete(AUMID_KEY));
    attempt(APP_KEY, reg::delete(APP_KEY));
    attempt("the PATH entry", remove_path_entry(dir));
    if !failed.is_empty() {
        // The uninstall entry and this program stay, so running it again finishes the job.
        bail!("could not remove {}", failed.join(", "));
    }
    report.fraction(0.9);

    if running_inside {
        // Moves this exe out of the folder; a copy deletes it once this process has exited.
        self_replace::self_delete_outside_path(dir).context("cannot remove pytty-setup.exe")?;
    }
    remove_folders(dir, &files);
    reg::delete(UNINSTALL)?;
    report.fraction(1.0);
    Ok(())
}

/// The folders that setup left next to the install folder.
fn remove_leftovers(installed: &Installed) -> Result<()> {
    let dir = installed.dir.as_path();
    for left in backup::find(dir) {
        let path = left.path.as_path();
        let files = if left.kind == Kind::New || left.is_done() {
            fsops::list_files(path)?
        } else {
            // An interrupted setup: it can hold files that setup did not install.
            installed.files_or_default()
        };
        fsops::delete_all_or_nothing(path, &files)?;
        fsops::remove_folders_of(path, &files, dir.parent().unwrap_or(dir));
        // Also when a program works in it: then it has no files.
        if path.exists() {
            log!("kept {}", path.display());
        }
    }
    Ok(())
}

fn remove_shortcut() -> Result<()> {
    let lnk = shell::shortcut_path()?;
    match fs::remove_file(&lnk) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("cannot remove {}", lnk.display()))
        }
        _ => Ok(()),
    }
}

fn remove_path_entry(dir: &Path) -> Result<()> {
    let bin = format!(r"{}\bin", dir.display());
    let current = reg::user_path()?;
    let Some(text) = current.text.as_deref() else {
        return Ok(());
    };
    if let Some(updated) = pathenv::without(text, &[&bin], &reg::expand) {
        reg::set_user_path(&reg::UserPath {
            text: Some(updated),
            expand: current.expand,
        })?;
        reg::broadcast_environment();
        log!("removed {bin} from the user PATH");
    }
    Ok(())
}

/// The install folder and the folders of `files` in it once empty, and `%LOCALAPPDATA%\Programs` when pytty
/// was the last thing in it.
fn remove_folders(dir: &Path, files: &[String]) {
    let parent = dir.parent().unwrap_or(dir);
    fsops::remove_folders_of(dir, files, parent);
    if dir.exists() {
        log!(
            "kept {}: it holds files setup did not install",
            dir.display()
        );
        return;
    }
    if let Ok(local) = shell::local_app_data()
        && same_path(
            &parent.display().to_string(),
            &local.join("Programs").display().to_string(),
        )
    {
        let _ = fs::remove_dir(parent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::{APP, native_path};
    use crate::win::stand_in::StandIn;

    #[test]
    fn the_folders_of_earlier_versions_go_and_files_of_the_user_stay() {
        let temp = tempfile::tempdir().unwrap();
        let installed = Installed {
            dir: temp.path().join("pytty"),
            version: None,
            files: vec![APP.into(), "web/index.html".into()],
        };
        let make = |name: &str, more: &str| {
            let dir = temp.path().join(name);
            for file in installed.files.iter().map(String::as_str).chain([more]) {
                let path = native_path(&dir, file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "x").unwrap();
            }
            dir
        };
        let done = make("pytty.pytty-setup-old-2", "removed/since.dll");
        backup::mark_done(&done).unwrap();
        let interrupted = make("pytty.pytty-setup-old-3", "web/mine.txt");
        let staging = make("pytty.pytty-setup-new-3", "other.dll");
        let other = make("pytty.pytty-setup-old-x", "other.dll");

        // A program that still runs from one stops the uninstall.
        StandIn::copy_to(&done.join(APP));
        let program = StandIn::start(&done.join(APP), temp.path());
        remove_leftovers(&installed).unwrap_err();
        assert!(done.join("removed").join("since.dll").exists());
        drop(program);

        remove_leftovers(&installed).unwrap();
        assert!(!done.exists() && !staging.exists());
        assert!(interrupted.join("web").join("mine.txt").exists());
        assert!(!interrupted.join(APP).exists());
        assert!(other.join(APP).exists());
    }
}
