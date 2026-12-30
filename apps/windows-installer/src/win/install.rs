//! Installing and upgrading. The payload is extracted into a staging folder next to the
//! install folder, the old folder is renamed aside and the staging folder renamed in, then
//! come the shortcut, the registry and the PATH. Every step records how to undo it; if any
//! step fails, everything is put back, so a failed install never leaves a broken app.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::log::log;
use super::{Report, coded, fsops, process, reg, shell};
use crate::cli::Exit;
use crate::files::{foreign, same_path};
use crate::pathenv;
use crate::payload::{APP, Payload, REQUIRED, native_path};
use crate::registry::{self, FILES, UNINSTALL, VERBS};
use crate::version::{self, Change};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The registered install (its uninstall entry).
#[derive(Clone, Debug)]
pub struct Installed {
    pub dir: PathBuf,
    pub version: Option<String>,
    /// What setup put there (payload paths); empty if unknown.
    pub files: Vec<String>,
}

impl Installed {
    pub fn find() -> Option<Self> {
        let dir = reg::read_string(UNINSTALL, "InstallLocation").filter(|d| !d.is_empty())?;
        Some(Self {
            dir: PathBuf::from(dir),
            version: reg::read_string(UNINSTALL, "DisplayVersion"),
            files: reg::read_multi(UNINSTALL, FILES),
        })
    }

    /// The recorded files, or the ones every payload has.
    pub fn files_or_default(&self) -> Vec<String> {
        if self.files.is_empty() {
            REQUIRED.iter().map(|path| path.to_string()).collect()
        } else {
            self.files.clone()
        }
    }
}

/// What this run will do.
#[derive(Clone, Debug)]
pub struct Plan {
    pub dir: PathBuf,
    pub change: Change,
    pub installed: Option<Installed>,
    pub context_menu: bool,
}

impl Plan {
    /// `dir`: `--dir` (absolute); `context_menu`: `None` keeps what is installed.
    pub fn new(dir: Option<&Path>, context_menu: Option<bool>) -> Result<Self> {
        let installed = Installed::find();
        let dir = match (dir, &installed) {
            (Some(dir), _) => dir.to_path_buf(),
            (None, Some(installed)) => installed.dir.clone(),
            (None, None) => shell::local_app_data()?.join("Programs").join("pytty"),
        };
        // Drops a trailing separator, so the name and parent below are what they look like.
        let dir: PathBuf = dir.components().collect();
        ensure!(
            dir.to_str().is_some(),
            "the install folder's name is not valid Unicode"
        );
        ensure!(
            dir.file_name().is_some() && dir.parent().is_some(),
            "{} cannot be the install folder",
            dir.display()
        );
        let change = version::change(
            installed.as_ref().and_then(|i| i.version.as_deref()),
            VERSION,
        );
        let context_menu =
            context_menu.unwrap_or_else(|| installed.is_none() || reg::exists(VERBS[0]));
        Ok(Self {
            dir,
            change,
            installed,
            context_menu,
        })
    }

    /// The registered install, when it is somewhere else (`--dir` moves it).
    fn moved_from(&self) -> Option<&Installed> {
        self.installed.as_ref().filter(|old| {
            !same_path(
                &old.dir.display().to_string(),
                &self.dir.display().to_string(),
            )
        })
    }

    /// Folders a running pytty must not run from.
    pub fn dirs(&self) -> Vec<&Path> {
        let mut dirs = vec![self.dir.as_path()];
        dirs.extend(self.moved_from().map(|old| old.dir.as_path()));
        dirs
    }

    pub fn app(&self) -> PathBuf {
        self.dir.join(APP)
    }

    pub fn describe(&self) -> String {
        let old = || {
            self.installed
                .as_ref()
                .and_then(|i| i.version.clone())
                .unwrap_or_else(|| "?".into())
        };
        let what = match self.change {
            Change::Fresh => "new install".to_string(),
            Change::Upgrade => format!("upgrade from {}", old()),
            Change::Same => "reinstall".to_string(),
            Change::Downgrade => format!("downgrade from {}", old()),
        };
        format!("pytty {VERSION} into {} ({what})", self.dir.display())
    }
}

/// pytty is running from `dirs`: an error with its exit code, saying what runs.
pub fn in_use(running: &[process::Running]) -> anyhow::Error {
    coded(
        Exit::InUse,
        format!(
            "pytty is running ({}): quit it and run setup again (or pass --close-running)",
            process::describe(running)
        ),
    )
}

pub fn install(payload: &Payload, plan: &Plan, report: &dyn Report) -> Result<()> {
    let dir = plan.dir.as_path();
    let dir_text = dir.display().to_string();
    let parent = dir.parent().context("the install folder has no parent")?;
    let name = dir
        .file_name()
        .context("the install folder has no name")?
        .to_string_lossy();
    let staging = parent.join(format!("{name}.pytty-setup-new"));
    let backup = parent.join(format!("{name}.pytty-setup-old"));
    recover(dir, &staging, &backup)?;
    check_target(plan)?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;

    let mut txn = Txn::default();
    report.step(&format!(
        "Extracting {} files ({:.1} MB)",
        payload.entries().len(),
        payload.size() as f64 / 1e6
    ));
    fs::create_dir(&staging).with_context(|| format!("cannot create {}", staging.display()))?;
    txn.push(Undo::RemoveDir(staging.clone()));
    let total = payload.size().max(1) as f64;
    payload.extract(&staging, |done| report.fraction(0.85 * done as f64 / total))?;

    // Checked again right before the swap: pytty may have been started meanwhile.
    let running = process::running_in(&plan.dirs());
    if !running.is_empty() {
        return Err(in_use(&running));
    }
    report.step("Swapping in the new files");
    let had_old = dir.exists();
    if had_old {
        fsops::rename(dir, &backup)?;
        txn.push(Undo::Rename {
            from: backup.clone(),
            to: dir.to_path_buf(),
        });
    }
    fsops::rename(&staging, dir)?;
    txn.push(Undo::Rename {
        from: dir.to_path_buf(),
        to: staging.clone(),
    });
    if had_old {
        carry_over(payload, plan, &backup, &mut txn)?;
    }
    report.fraction(0.9);

    report.step("Adding the shortcut, the PATH entry and the registration");
    integrate(payload, plan, &dir_text, &mut txn)?;
    txn.commit();
    log!("installed {}", plan.describe());

    if had_old && let Err(err) = fsops::remove_dir_all(&backup) {
        log!("{err:#} (the next setup run removes it)");
    }
    if let Some(old) = plan.moved_from() {
        remove_moved(old);
    }
    report.fraction(1.0);
    Ok(())
}

/// Puts back what an interrupted run left: the old install if only its renamed copy is
/// there, and removes a leftover staging folder or backup.
fn recover(dir: &Path, staging: &Path, backup: &Path) -> Result<()> {
    if backup.exists() {
        if dir.exists() {
            log!("removing {}, left by an earlier run", backup.display());
            fsops::remove_dir_all(backup)?;
        } else {
            log!(
                "restoring {} from {}, left by an interrupted run",
                dir.display(),
                backup.display()
            );
            fsops::rename(backup, dir)?;
        }
    }
    if staging.exists() {
        log!("removing {}, left by an earlier run", staging.display());
        fsops::remove_dir_all(staging)?;
    }
    Ok(())
}

/// The target must be new, empty, the registered install, or look like a pytty install:
/// the swap moves the whole folder.
fn check_target(plan: &Plan) -> Result<()> {
    let dir = &plan.dir;
    if !dir.exists() {
        return Ok(());
    }
    ensure!(dir.is_dir(), "{} is a file, not a folder", dir.display());
    let registered = plan
        .installed
        .as_ref()
        .is_some_and(|i| same_path(&i.dir.display().to_string(), &dir.display().to_string()));
    let empty = fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .next()
        .is_none();
    ensure!(
        registered || empty || dir.join(APP).is_file(),
        "{} already holds other files: choose an empty or new folder",
        dir.display()
    );
    Ok(())
}

/// Moves files that setup did not install from the old folder into the new one.
fn carry_over(payload: &Payload, plan: &Plan, backup: &Path, txn: &mut Txn) -> Result<()> {
    let found = fsops::list_files(backup)?;
    let recorded = plan
        .installed
        .iter()
        .filter(|old| {
            same_path(
                &old.dir.display().to_string(),
                &plan.dir.display().to_string(),
            )
        })
        .flat_map(|old| old.files.iter().map(String::as_str));
    let ours = payload
        .entries()
        .iter()
        .map(|e| e.path.as_str())
        .chain(recorded);
    let keep = foreign(&found, ours);
    for path in &keep {
        let from = native_path(backup, path);
        let to = native_path(&plan.dir, path);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        fsops::rename(&from, &to)?;
        txn.push(Undo::Rename { from: to, to: from });
    }
    if !keep.is_empty() {
        log!(
            "kept {} files setup did not install: {}",
            keep.len(),
            keep.join(", ")
        );
    }
    Ok(())
}

/// The Start-menu shortcut, the registry entries and the PATH entry.
fn integrate(payload: &Payload, plan: &Plan, dir: &str, txn: &mut Txn) -> Result<()> {
    let app = format!(r"{dir}\pytty.exe");
    let lnk = shell::shortcut_path()?;
    txn.push(Undo::File {
        contents: fs::read(&lnk).ok(),
        path: lnk.clone(),
    });
    shell::create_shortcut(&lnk, Path::new(&app))?;

    let icon = shell::local_app_data()?.join(r"pytty\pytty.png");
    // SAFETY: no preconditions.
    let today = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let date = format!("{:04}{:02}{:02}", today.wYear, today.wMonth, today.wDay);
    let mut trees = vec![
        registry::aumid(&icon.display().to_string()),
        registry::uninstall_entry(&registry::Install {
            dir,
            version: VERSION,
            size_kib: u32::try_from(payload.size().div_ceil(1024)).unwrap_or(u32::MAX),
            date: &date,
            files: payload.entries().iter().map(|e| e.path.clone()).collect(),
        }),
    ];
    if plan.context_menu {
        trees.extend(VERBS.map(|root| registry::verb(root, &app)));
    }
    for tree in &trees {
        txn.push(Undo::Registry {
            path: tree.root,
            snapshot: reg::snapshot(tree.root)?,
        });
        reg::write(tree)?;
    }
    if !plan.context_menu {
        for root in VERBS.into_iter().filter(|root| reg::exists(root)) {
            txn.push(Undo::Registry {
                path: root,
                snapshot: reg::snapshot(root)?,
            });
            reg::delete(root)?;
        }
    }
    let bin = format!(r"{dir}\bin");
    let stale: Vec<String> = plan
        .moved_from()
        .map(|old| format!(r"{}\bin", old.dir.display()))
        .into_iter()
        .collect();
    let stale: Vec<&str> = stale.iter().map(String::as_str).collect();
    let current = reg::user_path()?;
    let text = current.text.as_deref().unwrap_or("");
    if let Some(updated) = pathenv::with_entry(text, &bin, &stale, &reg::expand) {
        txn.push(Undo::Path(current.clone()));
        txn.path_changed = true;
        reg::set_user_path(&reg::UserPath {
            text: Some(updated),
            expand: current.expand,
        })?;
        log!("added {bin} to the user PATH");
    }
    Ok(())
}

/// After moving the install with `--dir`: the old folder's files go (best effort).
fn remove_moved(old: &Installed) {
    let files = old.files_or_default();
    match fsops::delete_all_or_nothing(&old.dir, &files) {
        Ok(()) => {
            fsops::remove_folders_of(&old.dir, &files, old.dir.parent().unwrap_or(&old.dir));
            log!("removed the previous install in {}", old.dir.display());
        }
        Err(err) => log!("could not remove the previous install: {err:#}"),
    }
}

/// How to take one step back.
enum Undo {
    RemoveDir(PathBuf),
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    File {
        path: PathBuf,
        contents: Option<Vec<u8>>,
    },
    Registry {
        path: &'static str,
        snapshot: Option<reg::Snapshot>,
    },
    Path(reg::UserPath),
}

impl Undo {
    fn run(self) -> Result<()> {
        match self {
            Undo::RemoveDir(dir) => fsops::remove_dir_all(&dir),
            Undo::Rename { from, to } => fsops::rename(&from, &to),
            Undo::File {
                path,
                contents: Some(bytes),
            } => fs::write(&path, bytes)
                .with_context(|| format!("cannot restore {}", path.display())),
            Undo::File {
                path,
                contents: None,
            } => match fs::remove_file(&path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    Err(err).with_context(|| format!("cannot remove {}", path.display()))
                }
                _ => Ok(()),
            },
            Undo::Registry { path, snapshot } => reg::restore(path, snapshot.as_ref()),
            Undo::Path(old) => reg::set_user_path(&old),
        }
    }
}

/// The undo log: rolled back, last step first, unless committed (also when a panic unwinds).
#[derive(Default)]
struct Txn {
    undo: Vec<Undo>,
    path_changed: bool,
    committed: bool,
}

impl Txn {
    fn push(&mut self, undo: Undo) {
        self.undo.push(undo);
    }

    fn commit(mut self) {
        self.committed = true;
        if self.path_changed {
            reg::broadcast_environment();
        }
    }
}

impl Drop for Txn {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        log!("rolling back");
        while let Some(undo) = self.undo.pop() {
            if let Err(err) = undo.run() {
                log!("rollback: {err:#}");
            }
        }
        if self.path_changed {
            reg::broadcast_environment();
        }
    }
}
