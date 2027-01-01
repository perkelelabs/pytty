//! The folders next to the install folder that a swap leaves (`folders.rs` has their names): a
//! backup that an old pytty still runs from, or what an interrupted setup did not finish.
//!
//! A backup gets the file [`DONE`] when its install is complete. Without the file, a setup can
//! still need the backup to go back, or it holds files that the setup did not carry over yet.
//! Only setup itself touches such a backup. One with the file can go at any time, as soon as no
//! program uses a file in it.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::fsops;
use super::log::log;
use crate::folders::{self, Kind};
use crate::payload::APP;

const DONE: &str = "pytty-setup-done";

#[derive(Clone, Debug)]
pub struct Leftover {
    pub path: PathBuf,
    pub kind: Kind,
    number: u32,
}

impl Leftover {
    /// The install that made this backup is complete.
    pub fn is_done(&self) -> bool {
        self.path.join(DONE).exists()
    }

    /// It holds the app, so it can be put back. A delete takes the app first, so a backup that
    /// is only half there does not count.
    fn has_app(&self) -> bool {
        self.path.join(APP).is_file()
    }
}

/// The folders that setup left next to `dir`, the newest first.
pub fn find(dir: &Path) -> Vec<Leftover> {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return Vec::new();
    };
    let name = name.to_string_lossy();
    let mut found: Vec<Leftover> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        // Not a link or a junction, which could name a folder of the user.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let (kind, number) = folders::parse(&name, entry.file_name().to_str()?)?;
            Some(Leftover {
                path: entry.path(),
                kind,
                number,
            })
        })
        .collect();
    found.sort_by_key(|left| std::cmp::Reverse(left.number));
    found
}

/// `dir` and the folders that setup left next to it: a pytty can run from each of them.
pub fn with_leftovers(dir: &Path) -> Vec<PathBuf> {
    let left = find(dir).into_iter().map(|left| left.path);
    std::iter::once(dir.to_path_buf()).chain(left).collect()
}

/// The paths of the staging folder and the backup of a new swap, with a number that no folder
/// has and that is higher than all.
pub fn next(dir: &Path) -> (PathBuf, PathBuf) {
    let number = find(dir).first().map_or(0, |left| left.number) + 1;
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let path = |kind| dir.with_file_name(folders::name(&name, kind, number));
    (path(Kind::New), path(Kind::Old))
}

/// The newest backup that can be put back.
pub fn newest(dir: &Path) -> Option<Leftover> {
    find(dir)
        .into_iter()
        .find(|left| left.kind == Kind::Old && left.has_app())
}

/// The install that made the backup `path` is complete: nothing needs it from now on.
pub fn mark_done(path: &Path) -> Result<()> {
    let file = path.join(DONE);
    fs::write(&file, "").with_context(|| format!("cannot write {}", file.display()))
}

/// Before the backup `path` becomes the install folder again: the next swap would make a backup
/// of it that looks done too early.
pub fn unmark(path: &Path) -> Result<()> {
    let file = path.join(DONE);
    match fs::remove_file(&file) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("cannot remove {}", file.display()))
        }
        _ => Ok(()),
    }
}

/// Deletes a folder of setup if no program uses a file in it. `wait`: see
/// [`fsops::remove_unused_dir`].
pub fn remove_unused(path: &Path, wait: bool) -> Result<()> {
    fsops::remove_unused_dir(path, (APP, DONE), wait)
}

/// As above, for a folder that a later run removes too.
pub fn try_remove(path: &Path, wait: bool) {
    if !path.exists() {
        return;
    }
    match remove_unused(path, wait) {
        Ok(()) => log!("removed {}", path.display()),
        Err(err) => log!("{err:#} (a later run removes the folder)"),
    }
}

/// `--clean-up`: deletes the backups of finished installs that no program uses.
pub fn clean_up(dir: &Path) {
    for left in find(dir) {
        if left.kind == Kind::Old && left.is_done() {
            try_remove(&left.path, false);
        }
    }
}
