//! A newer build of pytty that is installed while an older one runs: the notice "Relaunch to
//! Update" (docs/core-api.md#updates). Three steps find it:
//!
//! 1. A sign that the installed files changed, stable for [`SETTLE`]: a package replaces a
//!    file by a rename, so the app executable or the daemon gets another device and inode
//!    than at the start (on Windows another file index, because pytty-setup renames the whole
//!    install folder, ADR 0045); Flatpak writes `/app/.updated` into the old deployment. The
//!    sign is cheap, and a thread looks for it each [`INTERVAL`].
//! 2. The `build-info` of the installed build (docs/building.md#version), read from the
//!    package, or on the host for a Flatpak.
//! 3. The rule of [`notice_due`]: a newer release, or any change of a development build.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::Deserialize;

/// How often the thread looks for the sign.
pub const INTERVAL: Duration = Duration::from_secs(60);
/// How long the sign must stay the same: a package replaces one file after the other.
pub const SETTLE: Duration = Duration::from_secs(10);
/// How long the read of `build-info` on the host (Flatpak) may take.
const HOST_READ_LIMIT: Duration = Duration::from_secs(5);
/// The state file with the key of the build that the user declined (D3).
pub(crate) const DECLINED_STATE: &str = "update-declined";

/// What the `build-info` file of a package says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct BuildInfo {
    /// What `pytty --version` of the package prints: `1.2.3`, `git-4ec246b4f4`, `dev`.
    #[serde(default)]
    pub version: String,
    /// The `git describe` output that the build got: `v1.2.3-0-g4ec246b4f4-dirty`.
    #[serde(default)]
    pub describe: String,
    /// A random text of the package: two packages never have the same one.
    #[serde(default)]
    pub build: String,
}

impl BuildInfo {
    /// `None` when `text` is not TOML of that form.
    pub fn parse(text: &str) -> Option<Self> {
        toml::from_str(text).ok()
    }
}

/// A release is a version that `semver` parses (`1.2.3`, `1.2.3-rc.1`); `git-...` and `dev`
/// are development builds.
fn release(version: &str) -> Option<semver::Version> {
    semver::Version::parse(version).ok()
}

/// Whether the installed build gives the running build `running` (its version text) a
/// notice. `installed` is its `build-info`, `None` when it has none or the file does not
/// parse.
///
/// | Running | Installed | Notice |
/// |---|---|---|
/// | Release a | Release b | When b is newer by semantic version precedence |
/// | Development | Any | Yes: the texts have no order, and the files differ |
/// | Release a | Development from the tag of a with changes (`v<a>-0-g<c>-dirty`) | No |
/// | Release a | Other development build, or none | Yes: a developer installed it |
pub fn notice_due(running: &str, installed: Option<&BuildInfo>) -> bool {
    let Some(running) = release(running) else {
        return true;
    };
    let Some(info) = installed else {
        return true;
    };
    match release(&info.version) {
        Some(installed) => installed.cmp_precedence(&running).is_gt(),
        None => !is_changed_tree_of(&info.describe, &running),
    }
}

/// `describe` is the tree of the tag of `release` with local changes:
/// `v1.2.3-0-g<commit>-dirty`. Not newer than the release (rule of the user).
fn is_changed_tree_of(describe: &str, release: &semver::Version) -> bool {
    describe
        .strip_prefix(&format!("v{release}-0-g"))
        .and_then(|rest| rest.strip_suffix("-dirty"))
        .is_some_and(|commit| !commit.is_empty() && commit.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The identity of a file: device, inode, size and change time. On Windows: the serial number
/// of the volume, the file index, the size and the last write time. A package manager replaces
/// a file by a rename, so the file of a new build has another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FileId {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

impl FileId {
    #[cfg(unix)]
    pub(crate) fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.size(),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    /// The file is open only for the query, and with full sharing. Setup renames the install
    /// folder, and Windows refuses this while a file in the folder is open: setup then tries
    /// again for some seconds.
    #[cfg(windows)]
    pub(crate) fn of(path: &Path) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, GetFileInformationByHandle,
        };
        let file = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .open(path)
            .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open, and `info` is a valid place for the answer.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        drop(file);
        let join = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
        // In units of 100 ns.
        let written = info.ftLastWriteTime;
        let written = join(written.dwHighDateTime, written.dwLowDateTime);
        Some(Self {
            device: u64::from(info.dwVolumeSerialNumber),
            inode: join(info.nFileIndexHigh, info.nFileIndexLow),
            size: join(info.nFileSizeHigh, info.nFileSizeLow),
            changed: (
                (written / 10_000_000).cast_signed(),
                (written % 10_000_000 * 100).cast_signed(),
            ),
        })
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn of(_path: &Path) -> Option<Self> {
        None
    }

    /// The same file: a write in place keeps it, a rename of a new file over it does not.
    fn same_file(self, other: Self) -> bool {
        (self.device, self.inode) == (other.device, other.inode)
    }

    /// The key of a declined build without `build-info`.
    fn key(self) -> String {
        let (seconds, nanos) = self.changed;
        let Self {
            device,
            inode,
            size,
            ..
        } = self;
        format!("file {device}:{inode}:{size}:{seconds}.{nanos:09}")
    }
}

/// Where the `build-info` of the installed build is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InfoSource {
    /// A file that the app can read: in the package that it runs from.
    File(PathBuf),
    /// A file of the host, read with `flatpak-spawn --host cat` (Flatpak).
    Host(PathBuf),
}

/// What the check looks at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watch {
    /// Files that a new build replaces: the app executable and the daemon, at the paths of
    /// the start (later, `/proc/self/exe` says "(deleted)").
    pub files: Vec<PathBuf>,
    /// A file that appears when a newer build is installed: `/app/.updated` (Flatpak).
    pub marker: Option<PathBuf>,
    /// Where the `build-info` of the installed build is.
    pub info: InfoSource,
}

impl Watch {
    /// The watch for the running app, with the daemon at `daemon`. `None` when the system does
    /// not give the path of the app.
    pub fn for_this_app(daemon: Option<&Path>) -> Option<Self> {
        #[cfg(target_os = "linux")]
        if Path::new("/.flatpak-info").exists() {
            let files = pytty_pty::flatpak::installed_files_on_host();
            let info = files.map(|files| files.join("share/pytty/build-info"));
            return Some(Self {
                files: Vec::new(),
                marker: Some(PathBuf::from("/app/.updated")),
                // Without it, the marker is enough for a notice with no version.
                info: InfoSource::Host(info.unwrap_or_default()),
            });
        }
        // On Windows this is the path of the start, also when setup renamed the folder of this
        // process later: there the new build is.
        let exe = std::env::current_exe().ok()?;
        let resources = if cfg!(windows) {
            "build-info"
        } else if cfg!(target_os = "macos") {
            "../Resources/build-info"
        } else {
            "../share/pytty/build-info"
        };
        let info = exe.parent()?.join(resources);
        let files = std::iter::once(exe).chain(daemon.map(Path::to_owned));
        Some(Self {
            files: files.collect(),
            marker: None,
            info: InfoSource::File(info),
        })
    }

    /// The identities of the files, and of the marker, now.
    fn state(&self) -> Vec<Option<FileId>> {
        let marker = self.marker.as_deref().map(FileId::of);
        self.files
            .iter()
            .map(|f| FileId::of(f))
            .chain(marker)
            .collect()
    }

    fn read_info(&self) -> Option<BuildInfo> {
        let text = match &self.info {
            InfoSource::File(path) => std::fs::read_to_string(path).ok()?,
            InfoSource::Host(path) => read_on_host(path)?,
        };
        let info = BuildInfo::parse(&text);
        if info.is_none() {
            log::warn!("the build-info of the installed build does not parse");
        }
        info
    }
}

#[cfg(target_os = "linux")]
fn read_on_host(path: &Path) -> Option<String> {
    let read = pytty_pty::flatpak::read_on_host(path, HOST_READ_LIMIT);
    let read = read.and_then(|bytes| String::from_utf8(bytes).map_err(std::io::Error::other));
    read.inspect_err(|err| log::warn!("{} on the host: {err}", path.display()))
        .ok()
}

#[cfg(not(target_os = "linux"))]
fn read_on_host(_path: &Path) -> Option<String> {
    let _ = HOST_READ_LIMIT;
    None
}

/// What step 1 sees.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sign {
    /// The files are those of the start.
    None,
    /// A file of the start is gone, and no file is new: an uninstall, or setup is between its
    /// two renames.
    Gone,
    /// They changed: look again when they were the same for [`SETTLE`].
    Settling,
    /// They changed and stay the same: these are their identities.
    Stable(Vec<Option<FileId>>),
}

/// Step 1, with the identities of the start.
#[derive(Debug)]
struct Detector {
    watch: Watch,
    start: Vec<Option<FileId>>,
    /// A change seen first at that time, with those identities.
    seen: Option<(Instant, Vec<Option<FileId>>)>,
}

impl Detector {
    fn new(watch: Watch) -> Self {
        let start = watch.state();
        Self {
            watch,
            start,
            seen: None,
        }
    }

    /// Step 1 at `now`: a change is stable when it stayed the same for `settle`.
    fn sign(&mut self, now: Instant, settle: Duration) -> Sign {
        let state = self.watch.state();
        // A file that is gone is no new build; a marker that appeared is one.
        let changed = state.iter().zip(&self.start).any(|(now, start)| match now {
            Some(now) => start.is_none_or(|start| !now.same_file(start)),
            None => false,
        });
        if !changed {
            self.seen = None;
            let gone =
                (state.iter().zip(&self.start)).any(|(now, start)| *now != *start && now.is_none());
            return if gone { Sign::Gone } else { Sign::None };
        }
        match &self.seen {
            Some((at, seen)) if *seen == state && now.duration_since(*at) >= settle => {
                Sign::Stable(state)
            }
            Some((_, seen)) if *seen == state => Sign::Settling,
            _ if settle.is_zero() => Sign::Stable(state),
            _ => {
                self.seen = Some((now, state));
                Sign::Settling
            }
        }
    }

    /// Steps 2 and 3 after a stable sign.
    fn installed(&self, running: &str, state: &[Option<FileId>]) -> Installed {
        let info = self.watch.read_info();
        // The installed executable (or the marker), for the key of a build without
        // build-info.
        let file = state.iter().zip(&self.start).find_map(|(now, start)| {
            now.filter(|id| start.is_none_or(|start| !id.same_file(start)))
        });
        Installed {
            files: state.to_vec(),
            ..Installed::new(running, info, file)
        }
    }
}

/// An installed build that differs from the running one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Installed {
    pub(crate) info: Option<BuildInfo>,
    /// It names the build for "Do not show again for this version".
    pub(crate) key: String,
    /// [`notice_due`].
    pub(crate) newer: bool,
    /// The identities of the watched files when the thread found the build.
    files: Vec<Option<FileId>>,
}

impl Installed {
    pub(crate) fn new(running: &str, info: Option<BuildInfo>, file: Option<FileId>) -> Self {
        let newer = notice_due(running, info.as_ref());
        Self {
            key: declined_key(info.as_ref(), file),
            info,
            newer,
            files: Vec::new(),
        }
    }
}

/// The key of a build for "Do not show again for this version": the version of a release;
/// the version and the build text of a development build, because two builds of `dev` or of
/// `git-<c>-dirty` differ; the identity of the installed file without `build-info`.
fn declined_key(info: Option<&BuildInfo>, file: Option<FileId>) -> String {
    match info {
        Some(info) if release(&info.version).is_some() => info.version.clone(),
        Some(info) => format!("{} {}", info.version, info.build),
        None => file.map_or_else(|| "unknown".to_owned(), FileId::key),
    }
}

/// The notice of a newer installed build: one banner row in each terminal window, the hotkey
/// window too. The core gives the words, so every frontend shows the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateNotice {
    /// The version of the installed build: `1.2.4`, `git-229e5a7640`. `None` without
    /// `build-info`.
    pub version: Option<String>,
    /// The text of the row.
    pub text: String,
}

impl UpdateNotice {
    /// The button that relaunches the app (`relaunch_to_update`).
    pub const RELAUNCH: &'static str = "Relaunch to Update";
    /// The button that hides the row for this run.
    pub const DISMISS: &'static str = "Dismiss";
    /// The check box: "Dismiss" hides the notice of this build for good.
    pub const DECLINE: &'static str = "Do not show again for this version";

    /// The notice for the build of `info`; `keeps_programs`: the programs in the panes
    /// outlive the relaunch.
    pub(crate) fn new(info: Option<&BuildInfo>, keeps_programs: bool) -> Self {
        let version = info.map(|i| i.version.clone()).filter(|v| !v.is_empty());
        let first = match &version {
            Some(version) if release(version).is_some() => {
                format!("New version v{version} is installed.")
            }
            Some(version) => format!("New build ({version}) is installed."),
            None => "A new build is installed.".to_owned(),
        };
        let second = if keeps_programs {
            "Relaunch to update. Programs in the panes keep running."
        } else {
            "Relaunching ends programs in the panes."
        };
        Self {
            version,
            text: format!("{first} {second}"),
        }
    }
}

/// The state of the workspace about installed builds.
#[derive(Default)]
pub(crate) struct Updates {
    /// Where `update-declined` is.
    state_dir: Option<PathBuf>,
    /// The key that the user declined (in the state file).
    declined: Option<String>,
    /// The key that the user dismissed in this run.
    dismissed: Option<String>,
    /// The installed build, when it differs from the running one.
    installed: Option<Installed>,
    /// The files that the thread watches.
    watch: Option<Watch>,
    watcher: Option<Watcher>,
}

impl Updates {
    /// Starts the thread that looks for `watch` each [`INTERVAL`].
    pub(crate) fn start(
        &mut self,
        running: &str,
        watch: Watch,
        state_dir: Option<PathBuf>,
        notify: impl Fn() + Send + 'static,
    ) {
        self.declined = state_dir
            .as_deref()
            .and_then(|dir| crate::config::read_state_in(dir, DECLINED_STATE));
        self.state_dir = state_dir;
        self.watch = Some(watch.clone());
        self.watcher = Some(Watcher::start(running.to_owned(), watch, notify));
    }

    /// Looks at once, without the wait for a stable sign.
    pub(crate) fn check_now(&self) {
        if let Some(watcher) = &self.watcher {
            watcher.wake(true);
        }
    }

    /// Takes what the thread found. Returns true when the notice or the menu item changes:
    /// the notice of another build shows, or the notice or the menu item goes (the installed
    /// build is not newer any more).
    pub(crate) fn take_found(&mut self) -> bool {
        let Some(found) = self.watcher.as_ref().and_then(Watcher::take) else {
            return false;
        };
        let before = self.shown();
        self.installed = found;
        self.shown() != before
    }

    /// Whether a newer build waits, and the key of the build whose notice shows.
    fn shown(&self) -> (bool, Option<String>) {
        let key = (self.installed.as_ref())
            .filter(|_| self.notice_shows())
            .map(|installed| installed.key.clone());
        (self.waits(), key)
    }

    /// At "Relaunch to Update": the watched files are still those of the notice. When they
    /// changed again (a package manager works now), the notice goes until they stay the
    /// same for [`SETTLE`]; returns false then.
    pub(crate) fn files_stay(&mut self) -> bool {
        let stay = match (&self.watch, &self.installed) {
            (Some(watch), Some(installed)) => watch.state() == installed.files,
            _ => true,
        };
        if !stay {
            log::info!("the installed build changes now: the relaunch waits for it");
            self.installed = None;
            if let Some(watcher) = &self.watcher {
                // Also the build that it reported last can come back: setup puts it back after
                // a failure.
                watcher.look_again();
            }
        }
        stay
    }

    /// A newer build waits for a relaunch, also after a dismiss.
    pub(crate) fn waits(&self) -> bool {
        self.installed.as_ref().is_some_and(|i| i.newer)
    }

    fn notice_shows(&self) -> bool {
        self.installed.as_ref().is_some_and(|installed| {
            installed.newer
                && Some(&installed.key) != self.dismissed.as_ref()
                && Some(&installed.key) != self.declined.as_ref()
        })
    }

    pub(crate) fn notice(&self, keeps_programs: bool) -> Option<UpdateNotice> {
        let installed = self.installed.as_ref().filter(|_| self.notice_shows())?;
        Some(UpdateNotice::new(installed.info.as_ref(), keeps_programs))
    }

    /// "Dismiss": hides the notice of this build for the run, and with `never_again` for good.
    pub(crate) fn dismiss(&mut self, never_again: bool) {
        let Some(key) = self.installed.as_ref().map(|i| i.key.clone()) else {
            return;
        };
        if never_again {
            let written = self.state_dir.as_deref().map_or_else(
                || Err(std::io::Error::other("no state directory")),
                |dir| crate::config::write_state_in(dir, DECLINED_STATE, Some(&key)),
            );
            match written {
                Ok(()) => self.declined = Some(key.clone()),
                Err(err) => log::warn!("the declined build is not saved: {err}"),
            }
        }
        self.dismissed = Some(key);
    }

    #[cfg(test)]
    pub(crate) fn set_installed(&mut self, installed: Installed) {
        self.installed = Some(installed);
    }

    #[cfg(test)]
    pub(crate) fn set_state_dir(&mut self, dir: PathBuf) {
        self.declined = crate::config::read_state_in(&dir, DECLINED_STATE);
        self.state_dir = Some(dir);
    }
}

/// What the thread shares with the workspace.
#[derive(Default)]
struct Shared {
    /// What the last check found, until the workspace takes it. `Some(None)`: the files of the
    /// start are back.
    found: Option<Option<Installed>>,
    /// Look at once (`true`: without the wait for a stable sign).
    wake: Option<bool>,
    /// Report the installed build again, also when it is the one of the last report.
    report_again: bool,
    stop: bool,
}

/// The thread that looks for a newer build. It ends when the workspace drops it.
struct Watcher {
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

impl Watcher {
    fn start(running: String, watch: Watch, notify: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let theirs = shared.clone();
        // The files as they are now, not when the thread runs: a few local `stat` calls.
        let mut detector = Detector::new(watch);
        let run = move || {
            let mut last: Option<(Vec<Option<FileId>>, Installed)> = None;
            let mut wait = INTERVAL;
            loop {
                let forced = {
                    let (lock, ready) = &*theirs;
                    let mut shared = lock.lock();
                    if shared.wake.is_none() && !shared.stop {
                        ready.wait_for(&mut shared, wait);
                    }
                    if shared.stop {
                        return;
                    }
                    if std::mem::take(&mut shared.report_again) {
                        last = None;
                    }
                    shared.wake.take().unwrap_or(false)
                };
                let settle = if forced { Duration::ZERO } else { SETTLE };
                wait = INTERVAL;
                let state = match detector.sign(Instant::now(), settle) {
                    Sign::None => {
                        // Setup put the running build back after a failure: nothing waits.
                        if last.take().is_some() {
                            theirs.0.lock().found = Some(None);
                            notify();
                        }
                        continue;
                    }
                    Sign::Gone => continue,
                    Sign::Settling => {
                        wait = SETTLE;
                        continue;
                    }
                    Sign::Stable(state) => state,
                };
                // The Flatpak marker stays after the first update: read each time, because a
                // second update changes only the build-info on the host.
                if detector.watch.marker.is_none()
                    && last.as_ref().is_some_and(|(seen, _)| *seen == state)
                {
                    continue;
                }
                let installed = detector.installed(&running, &state);
                if last.as_ref().is_some_and(|(_, old)| *old == installed) {
                    continue;
                }
                last = Some((state, installed.clone()));
                theirs.0.lock().found = Some(Some(installed));
                notify();
            }
        };
        let thread = std::thread::Builder::new()
            .name("pytty-update-check".into())
            .spawn(run);
        if let Err(err) = thread {
            log::warn!("no check for a newer installed build: {err}");
        }
        Self { shared }
    }

    fn wake(&self, forced: bool) {
        let (lock, ready) = &*self.shared;
        lock.lock().wake = Some(forced);
        ready.notify_one();
    }

    /// Look at once, and report the build also when it is the one of the last report.
    fn look_again(&self) {
        self.shared.0.lock().report_again = true;
        self.wake(false);
    }

    fn take(&self) -> Option<Option<Installed>> {
        self.shared.0.lock().found.take()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        let (lock, ready) = &*self.shared;
        lock.lock().stop = true;
        ready.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(version: &str, describe: &str, build: &str) -> BuildInfo {
        BuildInfo {
            version: version.into(),
            describe: describe.into(),
            build: build.into(),
        }
    }

    fn release_info(version: &str) -> BuildInfo {
        info(version, &format!("v{version}-0-g4ec246b4f4"), "6f1c0a52")
    }

    #[test]
    fn build_info_parses_and_ignores_more_keys() {
        let text = "version = \"1.2.3\"\ndescribe = \"v1.2.3-0-g4ec246b4f4\"\nbuild = \"6f1c0a52\"\nlater = 1\n";
        assert_eq!(
            BuildInfo::parse(text),
            Some(info("1.2.3", "v1.2.3-0-g4ec246b4f4", "6f1c0a52"))
        );
        assert_eq!(BuildInfo::parse("version = \"dev\"\n").unwrap().build, "");
        assert_eq!(BuildInfo::parse("not toml"), None);
    }

    #[test]
    fn the_rule_of_the_notice() {
        let dev = |describe: &str| info("git-4ec246b4f4", describe, "6f1c0a52");
        let cases: [(&str, Option<BuildInfo>, bool); 13] = [
            // Row 1: a newer release; a pre-release is older than its release.
            ("1.2.3", Some(release_info("1.2.4")), true),
            ("1.2.3-rc.1", Some(release_info("1.2.3")), true),
            ("1.2.3", Some(release_info("1.2.4-rc.1")), true),
            // Row 2: the same release, or an older one.
            ("1.2.3", Some(release_info("1.2.3")), false),
            ("1.2.4", Some(release_info("1.2.3")), false),
            ("1.2.3", Some(release_info("1.2.3-rc.1")), false),
            // Row 3: development over development, or no build-info.
            ("dev", Some(info("dev", "", "1")), true),
            ("git-4ec246b4f4", None, true),
            // Row 4: a release over a development build.
            ("git-a", Some(release_info("1.2.3")), true),
            // Row 5: the tree of the running release with changes.
            ("1.2.3", Some(dev("v1.2.3-0-g4ec246b4f4-dirty")), false),
            // Row 6: each other development build, or no build-info.
            ("1.2.3", Some(dev("v1.2.3-5-g4ec246b4f4")), true),
            ("1.2.3", Some(dev("v1.2.4-0-g4ec246b4f4-dirty")), true),
            ("1.2.3", None, true),
        ];
        for (running, installed, due) in cases {
            assert_eq!(
                notice_due(running, installed.as_ref()),
                due,
                "{running} -> {installed:?}"
            );
        }
    }

    #[test]
    fn the_key_of_a_declined_build() {
        let file = FileId {
            device: 2049,
            inode: 77,
            size: 5,
            changed: (1_796_600_000, 12),
        };
        assert_eq!(
            declined_key(Some(&release_info("1.2.4")), Some(file)),
            "1.2.4"
        );
        // Two builds of the same development version have two keys.
        let one = declined_key(Some(&info("dev", "", "6f1c0a52")), Some(file));
        let two = declined_key(Some(&info("dev", "", "0b1d2e3f")), Some(file));
        assert_eq!(one, "dev 6f1c0a52");
        assert_ne!(one, two);
        assert_eq!(
            declined_key(None, Some(file)),
            "file 2049:77:5:1796600000.000000012"
        );
        let other = FileId { inode: 78, ..file };
        assert_ne!(
            declined_key(None, Some(other)),
            declined_key(None, Some(file))
        );
    }

    #[test]
    fn the_text_of_the_notice() {
        let notice = UpdateNotice::new(Some(&release_info("1.2.4")), true);
        assert_eq!(notice.version.as_deref(), Some("1.2.4"));
        assert_eq!(
            notice.text,
            "New version v1.2.4 is installed. Relaunch to update. Programs in the panes keep running."
        );
        let dev = info("git-229e5a7640", "229e5a7640", "1");
        assert_eq!(
            UpdateNotice::new(Some(&dev), true).text,
            "New build (git-229e5a7640) is installed. \
             Relaunch to update. Programs in the panes keep running."
        );
        let none = UpdateNotice::new(None, false);
        assert_eq!(none.version, None);
        assert_eq!(
            none.text,
            "A new build is installed. Relaunching ends programs in the panes."
        );
        assert_eq!(UpdateNotice::RELAUNCH, "Relaunch to Update");
        assert_eq!(UpdateNotice::DISMISS, "Dismiss");
        assert_eq!(UpdateNotice::DECLINE, "Do not show again for this version");
    }

    /// A directory of its own for each test.
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pytty-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Replaces `path` as a package manager does: a new file, then a rename over the old one.
    fn replace(path: &Path, text: &str) {
        let new = path.with_extension("new");
        std::fs::write(&new, text).unwrap();
        std::fs::rename(&new, path).unwrap();
    }

    #[test]
    fn the_sign_is_a_replaced_file_that_stays_the_same() {
        let dir = temp("sign");
        let (app, daemon) = (dir.join("pytty"), dir.join("pytty-ptyd"));
        std::fs::write(&app, "a").unwrap();
        std::fs::write(&daemon, "a").unwrap();
        let watch = Watch {
            files: vec![app.clone(), daemon.clone()],
            marker: None,
            info: InfoSource::File(dir.join("build-info")),
        };
        let mut detector = Detector::new(watch);
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(detector.sign(at(0), SETTLE), Sign::None);
        // Writing in place keeps the inode: not how a package replaces a file.
        std::fs::write(&app, "a").unwrap();
        assert_eq!(detector.sign(at(1), SETTLE), Sign::None);
        replace(&app, "b");
        assert_eq!(detector.sign(at(2), SETTLE), Sign::Settling);
        assert_eq!(detector.sign(at(5), SETTLE), Sign::Settling);
        // The daemon comes 5 s later: the wait starts again.
        replace(&daemon, "b");
        assert_eq!(detector.sign(at(7), SETTLE), Sign::Settling);
        assert_eq!(detector.sign(at(12), SETTLE), Sign::Settling);
        let Sign::Stable(state) = detector.sign(at(17), SETTLE) else {
            panic!("stable after 10 s");
        };
        // No build-info: a development build with no version, named by the new app file.
        let installed = detector.installed("1.2.3", &state);
        assert_eq!(installed.info, None);
        assert!(installed.newer);
        assert_eq!(installed.key, FileId::of(&app).unwrap().key());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_removed_file_is_no_sign_and_a_check_now_does_not_wait() {
        let dir = temp("removed");
        let app = dir.join("pytty");
        std::fs::write(&app, "a").unwrap();
        std::fs::write(dir.join("build-info"), "version = \"1.2.4\"\n").unwrap();
        let watch = Watch {
            files: vec![app.clone()],
            marker: None,
            info: InfoSource::File(dir.join("build-info")),
        };
        let mut detector = Detector::new(watch);
        // The running app holds its file, so the file system cannot give its inode to the
        // new file.
        let _running = std::fs::File::open(&app).unwrap();
        std::fs::remove_file(&app).unwrap();
        assert_eq!(detector.sign(Instant::now(), SETTLE), Sign::Gone);
        replace(&app, "b");
        let Sign::Stable(state) = detector.sign(Instant::now(), Duration::ZERO) else {
            panic!("a check now does not wait");
        };
        let installed = detector.installed("1.2.3", &state);
        assert_eq!(installed.info.unwrap().version, "1.2.4");
        assert_eq!(installed.key, "1.2.4");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_flatpak_marker_is_a_sign() {
        let dir = temp("marker");
        let marker = dir.join(".updated");
        let watch = Watch {
            files: Vec::new(),
            marker: Some(marker.clone()),
            info: InfoSource::File(dir.join("build-info")),
        };
        let mut detector = Detector::new(watch);
        assert_eq!(detector.sign(Instant::now(), Duration::ZERO), Sign::None);
        std::fs::write(&marker, "").unwrap();
        assert!(matches!(
            detector.sign(Instant::now(), Duration::ZERO),
            Sign::Stable(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_watch_of_this_app_is_its_executable_and_its_build_info() {
        let watch = Watch::for_this_app(None).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(watch.files, std::slice::from_ref(&exe));
        assert!(watch.state()[0].is_some(), "the file has an identity");
        let InfoSource::File(info) = watch.info else {
            panic!("a file of this system");
        };
        assert!(info.ends_with("build-info"));
        // In the Windows packages the file is next to pytty.exe.
        assert_eq!(info.parent() == exe.parent(), cfg!(windows));
    }

    /// As `pytty-setup --replace-running` does it: the whole folder gets another name, then the
    /// new one takes its place, and after a failure the old one comes back. The thread must not
    /// take a moment without files for a new build, and its look must not stop a rename.
    #[test]
    fn the_rename_of_the_whole_folder_is_a_sign_and_its_undo_takes_the_notice_back() {
        let dir = temp("folder");
        let install = dir.join("pytty");
        let fill = |folder: &Path, version: &str| {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("pytty.exe"), version).unwrap();
            let info = format!("version = \"{version}\"\nbuild = \"1\"\n");
            std::fs::write(folder.join("build-info"), info).unwrap();
        };
        fill(&install, "1.2.3");
        let watch = Watch {
            files: vec![install.join("pytty.exe")],
            marker: None,
            info: InfoSource::File(install.join("build-info")),
        };
        let (sender, notified) = std::sync::mpsc::channel();
        let mut updates = Updates::default();
        updates.start("1.2.3", watch, Some(dir.clone()), move || {
            let _ = sender.send(());
        });
        let quiet = Duration::from_millis(300);
        let soon = Duration::from_secs(10);

        // Between the two renames.
        std::fs::rename(&install, dir.join("old")).unwrap();
        updates.check_now();
        assert!(notified.recv_timeout(quiet).is_err(), "no file, no build");

        fill(&dir.join("new"), "1.2.4");
        std::fs::rename(dir.join("new"), &install).unwrap();
        updates.check_now();
        notified.recv_timeout(soon).unwrap();
        assert!(updates.take_found());
        let text = updates.notice(false).unwrap().text;
        assert!(
            text.starts_with("New version v1.2.4 is installed."),
            "{text}"
        );

        // A second install is between its renames while the user selects the relaunch. It fails
        // and puts 1.2.4 back: the notice of the same build comes again.
        std::fs::rename(&install, dir.join("newer")).unwrap();
        assert!(!updates.files_stay());
        assert!(!updates.waits());
        std::fs::rename(dir.join("newer"), &install).unwrap();
        updates.check_now();
        notified.recv_timeout(soon).unwrap();
        assert!(updates.take_found());
        assert!(updates.files_stay() && updates.notice(false).is_some());

        // The running build comes back: nothing to relaunch any more.
        std::fs::rename(&install, dir.join("failed")).unwrap();
        std::fs::rename(dir.join("old"), &install).unwrap();
        updates.check_now();
        notified.recv_timeout(soon).unwrap();
        assert!(updates.take_found());
        assert!(!updates.waits() && updates.notice(false).is_none());
        drop(updates);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn installed(version: &str, build: &str) -> Installed {
        Installed::new("1.2.3", Some(info(version, "", build)), None)
    }

    #[test]
    fn dismiss_hides_this_build_and_declined_hides_it_for_good() {
        let dir = temp("declined");
        let mut updates = Updates::default();
        updates.set_state_dir(dir.clone());
        updates.set_installed(installed("1.2.4", "1"));
        assert!(updates.notice(true).is_some());
        updates.dismiss(false);
        assert_eq!(updates.notice(true), None, "a dismiss hides it for the run");
        assert!(updates.waits(), "the build still waits for a relaunch");
        assert_eq!(crate::config::read_state_in(&dir, DECLINED_STATE), None);
        // One more build: the row shows again.
        updates.set_installed(installed("1.2.5", "2"));
        assert!(updates.notice(true).is_some());
        updates.dismiss(true);
        assert_eq!(
            crate::config::read_state_in(&dir, DECLINED_STATE).as_deref(),
            Some("1.2.5")
        );
        // The next run reads the declined key: no notice for that build, one for the next.
        let mut next = Updates::default();
        next.set_state_dir(dir.clone());
        next.set_installed(installed("1.2.5", "3"));
        assert_eq!(next.notice(true), None);
        next.set_installed(installed("1.2.6", "4"));
        assert!(
            next.notice(true).is_some(),
            "a declined key does not hide the next build"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_build_that_is_not_newer_gives_no_notice() {
        let mut updates = Updates::default();
        updates.set_installed(installed("1.2.3", "1"));
        assert_eq!(updates.notice(true), None);
        assert!(!updates.waits());
    }

    #[test]
    fn without_a_state_directory_the_check_box_is_a_plain_dismiss() {
        let mut updates = Updates::default();
        updates.set_installed(installed("1.2.4", "1"));
        updates.dismiss(true);
        assert_eq!(updates.notice(true), None);
        assert_eq!(updates.declined, None);
    }

    #[test]
    fn the_thread_reports_a_new_build_once() {
        let dir = temp("thread");
        let app = dir.join("pytty");
        std::fs::write(&app, "a").unwrap();
        let watch = Watch {
            files: vec![app.clone()],
            marker: None,
            info: InfoSource::File(dir.join("build-info")),
        };
        let (sender, notified) = std::sync::mpsc::channel();
        let mut updates = Updates::default();
        updates.start("1.2.3", watch, Some(dir.clone()), move || {
            let _ = sender.send(());
        });
        replace(
            &dir.join("build-info"),
            "version = \"1.2.4\"\nbuild = \"1\"\n",
        );
        replace(&app, "b");
        updates.check_now();
        notified.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(updates.take_found(), "a notice comes");
        assert_eq!(
            updates.notice(true).unwrap().version.as_deref(),
            Some("1.2.4")
        );
        // The same files: no second report.
        updates.check_now();
        assert!(notified.recv_timeout(Duration::from_millis(500)).is_err());
        assert!(!updates.take_found());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
