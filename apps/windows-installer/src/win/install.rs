//! Installing and upgrading. The payload is extracted into a staging folder next to the
//! install folder, the old folder is renamed aside and the staging folder renamed in, then
//! come the shortcut, the registry and the PATH. Every step records how to undo it; if any
//! step fails, everything is put back, so a failed install never leaves a broken app.
//!
//! The swap also works while pytty runs (`--replace-running`): Windows renames a folder whose
//! programs run. The old pytty continues with the files in the backup, which stays until no
//! program uses it (`backup.rs`, ADR 0045).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};

use super::log::log;
use super::{Coded, Report, backup, coded, fsops, process, reg, shell};
use crate::cli::Exit;
use crate::files::{foreign, same_path};
use crate::folders::Kind;
use crate::message::{self, Problem, State};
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
    /// Replace pytty while it runs.
    pub replace_running: bool,
}

impl Plan {
    /// `dir`: `--dir` (absolute); `context_menu`: `None` keeps what is installed.
    pub fn new(
        dir: Option<&Path>,
        context_menu: Option<bool>,
        replace_running: bool,
    ) -> Result<Self> {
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
            replace_running,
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

    /// Folders that no pytty may run from. `--replace-running` is about the install folder: a
    /// move deletes the files of the old folder, so a pytty must not run there.
    pub fn must_close(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if !self.replace_running {
            dirs.extend(backup::with_leftovers(&self.dir));
        }
        if let Some(old) = self.moved_from() {
            dirs.extend(backup::with_leftovers(&old.dir));
        }
        dirs
    }

    /// An older pytty that continues to run after the install.
    pub fn still_running(&self) -> Vec<process::Running> {
        process::running_in(&backup::with_leftovers(&self.dir))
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

/// An error of an install says what failed, what is installed now and how to correct it
/// (`message.rs`), except for an error with its own exit code.
pub fn install(payload: &Payload, plan: &Plan, report: &dyn Report) -> Result<()> {
    install_with(payload, plan, report, |txn| integrate(payload, plan, txn))
}

/// `integrate`: what comes after the files.
fn install_with(
    payload: &Payload,
    plan: &Plan,
    report: &dyn Report,
    integrate: impl FnOnce(&mut Txn) -> Result<()>,
) -> Result<()> {
    let mut txn = Txn::default();
    let swapped = swap(payload, plan, report, &mut txn).and_then(|backup| {
        report.fraction(0.9);
        report.step("Adding the shortcut, the PATH entry and the registration");
        integrate(&mut txn)?;
        Ok(backup)
    });
    let backup = match swapped {
        Ok(backup) => backup,
        Err(err) => {
            let lost = txn.roll_back();
            if err.chain().any(|cause| cause.is::<Coded>()) {
                return Err(err);
            }
            let problem = err
                .downcast::<Problem>()
                .unwrap_or_else(|err| Problem::other(format!("{err:#}."), fsops::os_code(&err)));
            return Err(anyhow!(message::failure(&problem, &state(plan, lost))));
        }
    };
    txn.commit();
    log!("installed {}", plan.describe());

    if let Some(backup) = backup {
        match backup::mark_done(&backup) {
            Ok(()) => backup::try_remove(&backup, true),
            Err(err) => log!("{err:#} (the next setup run removes the folder)"),
        }
    }
    if let Some(old) = plan.moved_from() {
        remove_moved(old);
    }
    let old = plan.still_running();
    if !old.is_empty() {
        log!(
            "pytty still runs ({}): it continues with the old version. To use the new one, select Relaunch to Update in its window, or quit it and start it again",
            process::describe(&old)
        );
    }
    report.fraction(1.0);
    Ok(())
}

/// Puts the new files in the place of the old ones. Gives the backup, if there was a folder.
fn swap(
    payload: &Payload,
    plan: &Plan,
    report: &dyn Report,
    txn: &mut Txn,
) -> Result<Option<PathBuf>> {
    let dir = plan.dir.as_path();
    let parent = dir.parent().context("the install folder has no parent")?;
    recover(payload, plan)?;
    check_target(plan)?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;

    let (staging, backup) = backup::next(dir);
    report.step(&format!(
        "Extracting {} files ({:.1} MB)",
        payload.entries().len(),
        payload.size() as f64 / 1e6
    ));
    fs::create_dir(&staging).with_context(|| format!("cannot create {}", staging.display()))?;
    txn.push(Undo::RemoveStaging(staging.clone()));
    let total = payload.size().max(1) as f64;
    payload.extract(&staging, |done| report.fraction(0.85 * done as f64 / total))?;

    // Checked again right before the swap: pytty may have been started meanwhile.
    let running = process::running_in(&plan.must_close());
    if !running.is_empty() {
        return Err(in_use(&running));
    }
    report.step("Swapping in the new files");
    let had_old = dir.exists();
    // A new pane of a running pytty fails between the two renames: nothing else goes there.
    if had_old {
        rename_folder(dir, &backup)?;
        txn.push(Undo::Folder {
            from: backup.clone(),
            to: dir.to_path_buf(),
        });
    }
    rename_folder(&staging, dir)?;
    txn.push(Undo::Folder {
        from: dir.to_path_buf(),
        to: staging,
    });
    if had_old {
        let keep = foreign_files(payload, plan, &backup)?;
        for path in &keep {
            let (from, to) = (native_path(&backup, path), native_path(dir, path));
            move_file(&from, &to)?;
            txn.push(Undo::KeptFile { from: to, to: from });
        }
        log_kept(&keep);
    }
    Ok(had_old.then_some(backup))
}

/// Renames a whole folder. If Windows refuses it, the error says what is in the way.
fn rename_folder(from: &Path, to: &Path) -> Result<()> {
    fsops::rename(from, to).map_err(|err| {
        log!("{err:#}");
        let Some(code) = fsops::os_code(&err) else {
            return err;
        };
        let programs = if code == message::ERROR_ACCESS_DENIED {
            let files: Vec<PathBuf> = fsops::list_files(from)
                .unwrap_or_default()
                .iter()
                .map(|path| native_path(from, path))
                .collect();
            // A program that runs from the folder does not stop the rename.
            let dirs = [backup::with_leftovers(from), backup::with_leftovers(to)].concat();
            let ours = process::running_in(&dirs);
            process::with_open_files(&files, &ours)
        } else {
            Vec::new()
        };
        match Problem::blocked(&from.display().to_string(), code, &programs) {
            Some(problem) => problem.into(),
            None => err,
        }
    })
}

/// What is installed after a rollback that could not put back `lost`.
fn state(plan: &Plan, lost: Vec<String>) -> State {
    let dir = plan.dir.as_path();
    // `--dir` moves an install: then the old version is in its own folder.
    let has_app = |dir: &Path| dir.join(APP).is_file();
    let installed = has_app(dir) || plan.moved_from().is_some_and(|old| has_app(&old.dir));
    let text = |path: &Path| path.display().to_string();
    match backup::newest(dir) {
        Some(left) if !dir.exists() => State::OldAside {
            folder: text(dir),
            backup: text(&left.path),
        },
        Some(left) if !lost.is_empty() && !left.is_done() => State::NewUnregistered {
            folder: text(dir),
            backup: text(&left.path),
        },
        _ if !installed => State::NotInstalled,
        _ if !lost.is_empty() => State::OldWithout { problems: lost },
        _ => State::OldWorks,
    }
}

/// Finishes what an interrupted run left, and removes the folders of earlier runs that no
/// program uses. The others stay for a later run.
fn recover(payload: &Payload, plan: &Plan) -> Result<()> {
    let dir = plan.dir.as_path();
    if !dir.exists()
        && let Some(left) = backup::newest(dir)
    {
        log!(
            "restoring {} from {}, left by an interrupted run",
            dir.display(),
            left.path.display()
        );
        backup::unmark(&left.path)?;
        rename_folder(&left.path, dir)?;
    }
    for left in backup::find(dir) {
        if left.kind == Kind::Old && !left.is_done() {
            if !dir.exists() {
                continue;
            }
            if let Err(err) = finish(payload, plan, &left.path) {
                log!("kept {}: {err:#}", left.path.display());
                continue;
            }
        }
        backup::try_remove(&left.path, false);
    }
    Ok(())
}

/// The run that made `backup` stopped after the swap: carries over the files that it did not.
fn finish(payload: &Payload, plan: &Plan, backup: &Path) -> Result<()> {
    let keep = foreign_files(payload, plan, backup)?;
    for path in &keep {
        let to = native_path(&plan.dir, path);
        ensure!(!to.exists(), "{} is there already", to.display());
        move_file(&native_path(backup, path), &to)?;
    }
    log_kept(&keep);
    backup::mark_done(backup)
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

/// The files in the old folder `backup` that setup did not install.
fn foreign_files(payload: &Payload, plan: &Plan, backup: &Path) -> Result<Vec<String>> {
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
    Ok(foreign(&found, ours)
        .into_iter()
        .map(str::to_string)
        .collect())
}

fn move_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    fsops::rename(from, to)
}

fn log_kept(files: &[String]) {
    if !files.is_empty() {
        log!(
            "kept {} files setup did not install: {}",
            files.len(),
            files.join(", ")
        );
    }
}

/// The Start-menu shortcut, the registry entries and the PATH entry.
fn integrate(payload: &Payload, plan: &Plan, txn: &mut Txn) -> Result<()> {
    let dir = plan.dir.display().to_string();
    let dir = dir.as_str();
    let app = format!(r"{dir}\pytty.exe");
    let lnk = shell::shortcut_path()?;
    // An error is not "no shortcut": the rollback would delete the one that is there.
    let contents = match fs::read(&lnk) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", lnk.display())),
    };
    txn.push(Undo::File {
        contents,
        path: lnk.clone(),
    });
    shell::create_shortcut(&lnk, Path::new(&app))?;

    let icon = shell::local_app_data()?.join(r"pytty\pytty.png");
    // SAFETY: no preconditions.
    let today = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let date = format!("{:04}{:02}{:02}", today.wYear, today.wMonth, today.wDay);
    // The running pytty shows its notifications with this key, so it must never be away.
    let aumid = registry::aumid(&icon.display().to_string());
    txn.push(Undo::Registry {
        path: aumid.root,
        snapshot: reg::snapshot(aumid.root)?,
    });
    reg::set(&aumid)?;
    let mut trees = vec![registry::uninstall_entry(&registry::Install {
        dir,
        version: VERSION,
        size_kib: u32::try_from(payload.size().div_ceil(1024)).unwrap_or(u32::MAX),
        date: &date,
        files: payload.entries().iter().map(|e| e.path.clone()).collect(),
    })];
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
    for left in backup::find(&old.dir) {
        if left.kind == Kind::New || left.is_done() {
            backup::try_remove(&left.path, true);
        }
    }
}

/// How to take one step back.
enum Undo {
    RemoveStaging(PathBuf),
    /// The install folder, the staging folder or the backup.
    Folder {
        from: PathBuf,
        to: PathBuf,
    },
    /// A file that setup did not install and carried over.
    KeptFile {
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
    /// What a user calls the thing that this puts back.
    fn what(&self) -> String {
        match self {
            Undo::RemoveStaging(path) | Undo::File { path, .. } => path.display().to_string(),
            Undo::Folder { to, .. } | Undo::KeptFile { to, .. } => to.display().to_string(),
            Undo::Registry { path, .. } => format!(r"the registry key HKCU\{path}"),
            Undo::Path(_) => "the PATH of the user".into(),
        }
    }

    fn run(self) -> Result<()> {
        match self {
            Undo::RemoveStaging(dir) => {
                // A new pane of a running pytty can use a file in it. The next run removes it.
                backup::try_remove(&dir, true);
                Ok(())
            }
            Undo::Folder { from, to } => fsops::rename(&from, &to),
            // The staging folder goes next, and it must not take the file of the user with it.
            Undo::KeptFile { from, to } => fsops::rename(&from, &to)
                .or_else(|err| fs::copy(&from, &to).map(drop).map_err(|_| err)),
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
}

impl Txn {
    fn push(&mut self, undo: Undo) {
        self.undo.push(undo);
    }

    fn commit(mut self) {
        self.undo.clear();
        if std::mem::take(&mut self.path_changed) {
            reg::broadcast_environment();
        }
    }

    /// Gives what it could not put back.
    fn roll_back(&mut self) -> Vec<String> {
        let mut lost = Vec::new();
        if !self.undo.is_empty() {
            log!("rolling back");
        }
        while let Some(undo) = self.undo.pop() {
            let what = undo.what();
            if let Err(err) = undo.run() {
                log!("rollback: {err:#}");
                lost.push(what);
            }
        }
        if std::mem::take(&mut self.path_changed) {
            reg::broadcast_environment();
        }
        lost
    }
}

impl Drop for Txn {
    fn drop(&mut self) {
        self.roll_back();
    }
}

/// The files and the processes of an install, in a folder of the test. The registry, the
/// shortcut and the PATH of the user stay out of it (test-install.ps1 covers them in CI).
#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::sync::{Mutex, MutexGuard};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::payload::pack::pack;
    use crate::win::stand_in::StandIn;

    /// The programs of an install that can run.
    const PROGRAMS: [&str; 3] = [APP, "bin/pytty.exe", "OpenConsole.exe"];

    struct Site {
        _temp: tempfile::TempDir,
        dir: PathBuf,
    }

    /// Calls the function at each step.
    struct At<F>(F);

    impl<F: Fn(&str) + Sync> Report for At<F> {
        fn step(&self, text: &str) {
            (self.0)(text);
        }

        fn fraction(&self, _: f64) {}
    }

    impl Site {
        /// Version 1 in the folder `pytty`, with a file of the user in `bin`.
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            // The names that Windows gives are long ones: %TEMP% can have a short one.
            let dir = fs::canonicalize(temp.path()).unwrap().join("pytty");
            let dir = PathBuf::from(dir.to_str().unwrap().trim_start_matches(r"\\?\"));
            let site = Self { _temp: temp, dir };
            site.install("1").unwrap();
            fs::write(site.dir.join(r"bin\mine.cmd"), "mine").unwrap();
            site
        }

        fn plan(&self, replace_running: bool) -> Plan {
            Plan {
                dir: self.dir.clone(),
                change: Change::Same,
                installed: Some(Installed {
                    dir: self.dir.clone(),
                    version: Some(VERSION.into()),
                    files: REQUIRED.map(String::from).to_vec(),
                }),
                context_menu: false,
                replace_running,
            }
        }

        fn install_with(
            &self,
            version: &str,
            at: impl Fn(&str) + Sync,
            integrate: impl FnOnce(&mut Txn) -> Result<()>,
        ) -> Result<()> {
            let files: Vec<_> = REQUIRED
                .iter()
                .map(|path| (path.to_string(), format!("{path} {version}").into_bytes()))
                .collect();
            let blob = pack(&files, 1).unwrap();
            let payload = Payload::parse(&blob).unwrap();
            install_with(&payload, &self.plan(true), &At(at), integrate)
        }

        fn install(&self, version: &str) -> Result<()> {
            self.install_with(version, |_| (), |_| Ok(()))
        }

        fn version(&self) -> String {
            let text = fs::read_to_string(self.dir.join("LICENSE.txt")).unwrap();
            text.trim_start_matches("LICENSE.txt ").to_string()
        }

        /// Starts stand-ins for the programs of the installed version.
        fn run(&self) -> Vec<StandIn> {
            let temp = std::env::temp_dir();
            PROGRAMS
                .map(|program| {
                    let exe = native_path(&self.dir, program);
                    StandIn::copy_to(&exe);
                    StandIn::start(&exe, &temp)
                })
                .into()
        }

        fn backups(&self) -> Vec<PathBuf> {
            backup::find(&self.dir)
                .into_iter()
                .map(|b| b.path)
                .collect()
        }

        fn backup(&self, number: u32) -> PathBuf {
            self.dir
                .with_file_name(format!("pytty.pytty-setup-old-{number}"))
        }

        fn kept(&self) -> bool {
            fs::read(self.dir.join(r"bin\mine.cmd")).is_ok_and(|text| text == b"mine")
        }

        /// Each file of an install is in `dir`.
        fn is_whole(dir: &Path) -> bool {
            REQUIRED.iter().all(|path| native_path(dir, path).is_file())
        }
    }

    #[track_caller]
    fn has(text: &str, parts: &[&str]) {
        for part in parts {
            assert!(text.contains(part), "no {part:?} in:\n{text}");
        }
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn a_running_pytty_is_replaced_two_times() {
        let site = Site::new();
        let mut first = site.run();
        site.install("2").unwrap();
        assert_eq!(site.version(), "2");
        let mut second = site.run();
        site.install("3").unwrap();
        assert_eq!(site.version(), "3");
        assert!(site.kept());

        // The old programs run on, each with all its files, and setup finds them all.
        assert_eq!(site.backups(), [site.backup(2), site.backup(1)]);
        assert!(site.backups().iter().all(|dir| Site::is_whole(dir)));
        assert!(first.iter_mut().chain(&mut second).all(StandIn::runs));
        let mut found: Vec<u32> = process::running_in(&site.plan(false).must_close())
            .iter()
            .map(|r| r.pid)
            .collect();
        let mut pids: Vec<u32> = first.iter().chain(&second).map(StandIn::pid).collect();
        found.sort();
        pids.sort();
        assert_eq!(found, pids);
        assert_eq!(site.plan(true).must_close(), Vec::<PathBuf>::new());

        // One program that is left keeps its folder whole: here only bin\pytty.exe.
        first.remove(2);
        first.remove(0);
        drop(second);
        backup::clean_up(&site.dir);
        assert_eq!(site.backups(), [site.backup(1)]);
        assert!(Site::is_whole(&site.backup(1)));

        // The next number is still higher than the one in use.
        site.install("4").unwrap();
        assert_eq!(site.backups(), [site.backup(1)]);
        drop(first);
        backup::clean_up(&site.dir);
        assert!(site.backups().is_empty());
        assert!(site.version() == "4" && site.kept());
    }

    #[test]
    fn two_programs_can_clean_up_together() {
        let site = Site::new();
        let programs = site.run();
        site.install("2").unwrap();
        drop(programs);
        // An unfinished backup and the folders of others stay.
        let unfinished = site.backup(7);
        let others = [
            "pytty.pytty-setup-old-mine",
            "pytty.pytty-setup-old-1 - Copy",
        ]
        .map(|name| site.dir.with_file_name(name));
        for dir in others.iter().chain([&unfinished]) {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join(APP), "x").unwrap();
        }
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| backup::clean_up(&site.dir));
            }
        });
        backup::clean_up(&site.dir);
        assert!(!site.backup(1).exists());
        for dir in others.iter().chain([&unfinished]) {
            assert!(dir.join(APP).is_file(), "{}", dir.display());
        }
        assert!(Site::is_whole(&site.dir));
    }

    #[test]
    fn a_failure_after_the_swap_puts_everything_back() {
        let site = Site::new();
        let mut old = site.run();
        let mut pane = None;
        let err = site
            .install_with(
                "2",
                |_| (),
                |_| {
                    assert!(site.version() == "2" && site.kept());
                    // The old pytty opens a pane with the new ConPTY host.
                    let exe = site.dir.join("OpenConsole.exe");
                    StandIn::copy_to(&exe);
                    pane = Some(StandIn::start(&exe, &std::env::temp_dir()));
                    anyhow::bail!("the test stops here")
                },
            )
            .unwrap_err();
        assert!(site.version() == "1" && site.kept());
        assert!(old.iter_mut().chain(&mut pane).all(StandIn::runs));
        has(
            &err.to_string(),
            &[
                "the test stops here",
                "The old version of pytty is still installed and works",
                "install again",
            ],
        );
        // The pane uses the staging folder, which does not stop the next install.
        let left = site.backups();
        assert!(left.len() == 1 && Site::is_whole(&left[0]), "{left:?}");
        site.install("3").unwrap();
        assert!(site.version() == "3" && site.kept());
        drop((old, pane));
        site.install("4").unwrap();
        assert!(site.backups().is_empty());
    }

    #[test]
    fn a_shell_in_the_folder_stops_the_install() {
        let site = Site::new();
        let shell = site.dir.with_file_name("shell.exe");
        StandIn::copy_to(&shell);
        let dir = site.dir.display().to_string();
        for (cwd, parts) in [
            (site.dir.clone(), ["error 32", "as its working directory"]),
            (site.dir.join("bin"), ["error 5", "a file or a subfolder"]),
        ] {
            let _shell = StandIn::start(&shell, &cwd);
            // The process has its working directory once it runs.
            thread::sleep(Duration::from_millis(300));
            let err = site.install("2").unwrap_err().to_string();
            has(&err, &parts);
            has(
                &err,
                &[
                    &dir,
                    "does not tell which program",
                    "still installed and works",
                    "Then install again",
                ],
            );
            assert!(site.version() == "1" && site.kept());
            assert!(site.backups().is_empty());
        }
        site.install("2").unwrap();
        assert_eq!(site.version(), "2");
    }

    #[test]
    fn an_open_file_stops_the_install_and_the_error_names_the_program() {
        let site = Site::new();
        let mut old = site.run();
        let file = File::open(site.dir.join("licenses.md")).unwrap();
        let err = site.install("2").unwrap_err().to_string();
        has(
            &err,
            &[
                "error 5",
                // The description in the version resource of this program.
                "have a file in it open: PyTTY Setup.",
                "close PyTTY Setup.",
                "still installed and works",
            ],
        );
        assert!(site.version() == "1" && site.kept() && old.iter_mut().all(StandIn::runs));
        drop(file);
        site.install("2").unwrap();
        assert_eq!(site.version(), "2");
    }

    #[test]
    fn a_new_version_that_cannot_go_away_again_is_completed_later() {
        let site = Site::new();
        let mut file = None;
        let err = site
            .install_with(
                "2",
                |_| (),
                |_| {
                    file = Some(File::open(site.dir.join("licenses.md")).unwrap());
                    anyhow::bail!("the test stops here")
                },
            )
            .unwrap_err()
            .to_string();
        let backup = site.backup(1).display().to_string();
        has(&err, &["the install is not complete", &backup]);
        // pytty does not remove the backup at its start: it holds the file of the user again.
        backup::clean_up(&site.dir);
        assert!(site.backup(1).join(r"bin\mine.cmd").is_file());
        drop(file);
        site.install("3").unwrap();
        assert!(site.version() == "3" && site.kept() && site.backups().is_empty());
    }

    #[test]
    fn an_old_version_that_cannot_come_back_is_restored_by_the_next_install() {
        let site = Site::new();
        let (held, backup) = (Mutex::new(Vec::new()), site.backup(1));
        // Opens the file as soon as it is there, and keeps it open.
        let hold = |path: &Path| loop {
            if let Ok(file) = File::open(path) {
                return lock(&held).push(file);
            }
            thread::yield_now();
        };
        let err = thread::scope(|scope| {
            site.install_with(
                "2",
                |step| {
                    if step.starts_with("Swapping") {
                        hold(
                            &site
                                .dir
                                .with_file_name(r"pytty.pytty-setup-new-1\licenses.md"),
                        );
                        scope.spawn(|| hold(&backup.join("licenses.md")));
                    }
                },
                |_| unreachable!(),
            )
            .unwrap_err()
            .to_string()
        });
        assert!(!site.dir.exists());
        let backup = backup.display().to_string();
        has(
            &err,
            &[
                "could not put the old version of pytty back",
                &format!("complete in {backup}"),
                &format!("rename {backup} to {}", site.dir.display()),
            ],
        );
        lock(&held).clear();
        // The old version is back first: this failure leaves it in place.
        let err = site
            .install_with("3", |_| (), |_| anyhow::bail!("the test stops here"))
            .unwrap_err()
            .to_string();
        has(&err, &["still installed and works"]);
        assert!(site.version() == "1" && site.kept());
        site.install("3").unwrap();
        assert!(site.version() == "3" && site.kept() && site.backups().is_empty());
    }

    #[test]
    fn a_stop_between_the_two_renames_brings_back_the_newest_version() {
        for newest in ["pytty.pytty-setup-old-10", "pytty.pytty-setup-old"] {
            let site = Site::new();
            let program = site.run();
            fs::write(site.dir.join("LICENSE.txt"), "LICENSE.txt newest").unwrap();
            fsops::rename(&site.dir, &site.dir.with_file_name(newest)).unwrap();
            if newest.ends_with("10") {
                // An older version that is done but in use, and a newer one that is half deleted.
                fs::create_dir(site.backup(9)).unwrap();
                fs::write(site.backup(9).join(APP), "old").unwrap();
                backup::mark_done(&site.backup(9)).unwrap();
                fs::create_dir(site.backup(11)).unwrap();
                fs::write(site.backup(11).join("licenses.md"), "x").unwrap();
            }
            let err = site
                .install_with("2", |_| (), |_| anyhow::bail!("the test stops here"))
                .unwrap_err()
                .to_string();
            has(&err, &["still installed and works"]);
            assert!(site.version() == "newest" && site.kept(), "{newest}");
            drop(program);
            site.install("2").unwrap();
            assert!(site.version() == "2" && site.kept());
        }
    }

    #[test]
    fn a_stop_during_the_carry_over_loses_no_file_of_the_user() {
        let site = Site::new();
        let program = site.run();
        // As the swap leaves it before the carry-over: no mark, and the file in the backup.
        fsops::rename(&site.dir, &site.backup(1)).unwrap();
        fs::create_dir_all(site.dir.join("bin")).unwrap();
        for path in REQUIRED {
            fs::write(native_path(&site.dir, path), "new").unwrap();
        }
        backup::clean_up(&site.dir);
        assert!(site.backup(1).join(r"bin\mine.cmd").is_file());
        site.install("3").unwrap();
        assert!(site.version() == "3" && site.kept());
        assert_eq!(site.backups(), [site.backup(1)], "a program uses it");
        drop(program);
        backup::clean_up(&site.dir);
        assert!(site.backups().is_empty());
    }

    #[test]
    fn a_restored_version_is_not_marked_as_done() {
        let site = Site::new();
        fsops::rename(&site.dir, &site.backup(1)).unwrap();
        backup::mark_done(&site.backup(1)).unwrap();
        let _ = site.install_with("2", |_| (), |_| anyhow::bail!("the test stops here"));
        assert_eq!(site.version(), "1");
        assert!(!site.dir.join("pytty-setup-done").exists());
    }

    #[test]
    fn an_error_says_if_pytty_is_installed() {
        let site = Site::new();
        let stop = |plan: &Plan| {
            let blob = pack(&REQUIRED.map(|path| (path.to_string(), vec![0])), 1).unwrap();
            let payload = Payload::parse(&blob).unwrap();
            install_with(&payload, plan, &crate::win::Quiet, |_| {
                anyhow::bail!("the test stops here")
            })
            .unwrap_err()
            .to_string()
        };
        // A move to another folder, which fails.
        let mut plan = site.plan(false);
        plan.dir = site.dir.with_file_name("elsewhere");
        has(
            &stop(&plan),
            &["The old version of pytty is still installed"],
        );
        assert!(!plan.dir.exists() && site.version() == "1");
        // No pytty at all.
        plan.installed = None;
        has(
            &stop(&plan),
            &["pytty is not installed. Setup changed nothing"],
        );
        assert!(!plan.dir.exists());
        // A folder with other files is not a target.
        fs::create_dir(&plan.dir).unwrap();
        fs::write(plan.dir.join("mine.txt"), "x").unwrap();
        has(
            &stop(&plan),
            &["already holds other files", "pytty is not installed"],
        );
        assert!(plan.dir.join("mine.txt").exists());
    }

    #[test]
    fn without_the_option_a_running_pytty_stops_the_install() {
        let site = Site::new();
        let _programs = site.run();
        let blob = pack(&REQUIRED.map(|path| (path.to_string(), b"2".to_vec())), 1).unwrap();
        let payload = Payload::parse(&blob).unwrap();
        let err =
            install_with(&payload, &site.plan(false), &crate::win::Quiet, |_| Ok(())).unwrap_err();
        assert_eq!(crate::win::exit_code(&err), Exit::InUse);
        assert!(site.version() == "1" && site.kept() && site.backups().is_empty());
    }
}
