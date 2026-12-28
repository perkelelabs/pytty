//! Removing pytty: its files (all or nothing), the shortcut, the registry entries and the
//! PATH entry, then the uninstaller itself. Settings and state (`%APPDATA%\pytty`,
//! `%LOCALAPPDATA%\pytty`) stay, as do files in the folder that setup did not install.

use std::fs;
use std::io;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::install::Installed;
use super::log::log;
use super::{Report, fsops, reg, shell};
use crate::files::same_path;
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
