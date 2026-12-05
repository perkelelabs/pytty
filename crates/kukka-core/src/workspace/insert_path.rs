//! Insert Path: a list of the files in the folder of a pane, at its cursor. The user picks a
//! file or a folder, and the core types its path, quoted for the shell, at the cursor (it
//! replaces nothing). The folder is read on a worker thread ([`kukka_pty::list_dir`]; in the
//! Flatpak the host agent reads it), so the UI thread never waits for a disk or the agent:
//! [`WorkspaceEvent::InsertPathReady`] tells the frontend to ask for the items again.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use parking_lot::Mutex;

use super::{Notify, PaneId, Unavailable, Workspace, WorkspaceEvent};
use crate::session::{Cwd, Result, Session};
use crate::shell_quote::QuotedPaste;

/// Items that [`Workspace::insert_path_items`] gives at most.
pub const MAX_PATH_ITEMS: usize = 500;

/// Where Insert Path starts ([`Workspace::insert_path_start`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InsertPath {
    /// The folder of the pane's shell, on this machine.
    pub directory: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathItemKind {
    /// Tab or Right goes into it (a link to a folder is a folder).
    Folder,
    /// Anything else, also a link to nothing.
    File,
}

/// One row of the Insert Path list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathItem {
    pub name: String,
    pub kind: PathItemKind,
    /// Character indices into `name` that matched the query, ascending (to embolden).
    pub matched: Vec<u32>,
}

/// What [`Workspace::insert_path_items`] has for a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathList {
    /// The folder is being read: wait for [`WorkspaceEvent::InsertPathReady`].
    Loading,
    /// The items, best first; empty when nothing matches or the folder is empty.
    Ready(Vec<PathItem>),
    /// The folder cannot be listed: show this text.
    Failed(String),
}

/// The entries of a folder, folders first, then by name; or the text that tells why there
/// are none.
type Read = std::result::Result<Vec<(String, PathItemKind)>, String>;

/// The folder that Insert Path read last, or reads now. One is enough: one list shows at a
/// time.
#[derive(Default)]
pub(super) struct Listing(Arc<Mutex<Option<Folder>>>);

struct Folder {
    /// The pane whose list asked for it: the pane of the event.
    pane: PaneId,
    directory: PathBuf,
    /// `None` while the worker reads.
    read: Option<Read>,
    /// [`WorkspaceEvent::InsertPathReady`] went out for this read.
    announced: bool,
}

impl Workspace {
    /// Where Insert Path starts for `pane`: the folder that its shell reports (OSC 7), else
    /// the folder of the program in front or of the shell. `Err` tells why there is no list:
    /// the shell runs on another machine (a host in OSC 7 or OSC 1337 RemoteHost, or a guess
    /// from the programs: `ssh` or `mosh-client` in front, `wsl` under the shell on
    /// Windows), or no folder is known. Show it at the cursor. Each start reads the folders
    /// again.
    pub fn insert_path_start(
        &mut self,
        pane: PaneId,
    ) -> std::result::Result<InsertPath, Unavailable> {
        let directory = self.insert_path_folder(pane)?;
        *self.insert_path.0.lock() = None;
        Ok(InsertPath { directory })
    }

    /// The Insert Path list of `pane` closed: forget its folder. A read that still runs (a
    /// disk that hangs) keeps its thread until the disk answers, and its result is dropped.
    pub fn insert_path_end(&mut self, pane: PaneId) {
        let mut current = self.insert_path.0.lock();
        if current.as_ref().is_some_and(|folder| folder.pane == pane) {
            *current = None;
        }
    }

    /// The items of `directory` for the list of `pane` that match `query`: folders first,
    /// then the files, by name; with a query, ranked as the palette ranks titles (equal
    /// matches keep that order). Names that start with a dot only when the query starts with
    /// one. [`MAX_PATH_ITEMS`] at most; names that are not valid Unicode are left out. The
    /// first call for a folder starts to read it and gives [`PathList::Loading`]; call again
    /// after [`WorkspaceEvent::InsertPathReady`]. Cheap after that: call it on each keystroke.
    pub fn insert_path_items(&self, pane: PaneId, directory: &Path, query: &str) -> PathList {
        let mut current = self.insert_path.0.lock();
        match current.as_ref() {
            Some(folder) if folder.directory == directory => match &folder.read {
                None => PathList::Loading,
                Some(Err(reason)) => PathList::Failed(reason.clone()),
                Some(Ok(entries)) => PathList::Ready(items(entries, query)),
            },
            _ => {
                *current = Some(Folder {
                    pane,
                    directory: directory.to_owned(),
                    read: None,
                    announced: false,
                });
                drop(current);
                self.read_folder(directory.to_owned())
            }
        }
    }

    /// Types `path`, which the user picked, at the cursor of `pane`: relative to the folder of
    /// the pane when it is in that folder (`./` first when it starts with `-`, which a program
    /// reads as an option), else in full, quoted for the shell as
    /// [`Workspace::dropped_paths`] quotes a path. When the quoting asks first, nothing is
    /// typed and [`QuotedPaste::NeedsConfirmation`] has the quoted text: show
    /// [`crate::shell_quote::WARNING`] and a preview, and on yes give it to
    /// [`Workspace::paste_unchecked`]. A path that is not valid Unicode types nothing.
    pub fn insert_path_commit(&mut self, pane: PaneId, path: &Path) -> Result<QuotedPaste> {
        let relative = self
            .insert_path_folder(pane)
            .ok()
            .and_then(|folder| path.strip_prefix(folder).ok().map(Path::to_owned));
        let text = match relative {
            Some(relative) if relative.as_os_str().is_empty() => ".".into(),
            Some(relative) if relative.to_string_lossy().starts_with('-') => {
                Path::new(".").join(relative)
            }
            Some(relative) => relative,
            None => path.to_owned(),
        };
        let Some(text) = text.to_str() else {
            return Ok(QuotedPaste::Pasted);
        };
        let quoted = self.dropped_paths(pane, [text]);
        self.paste_quoted(pane, quoted)
    }

    /// See [`Workspace::insert_path_start`]. Asks for the program in front once (in the
    /// Flatpak, a request to the host agent).
    fn insert_path_folder(&self, pane: PaneId) -> std::result::Result<PathBuf, Unavailable> {
        let session = self.session(pane).ok_or(Unavailable::NotNow)?;
        if reports_another_machine(session) {
            return Err(Unavailable::RemoteFolder);
        }
        let foreground = session.foreground_process();
        // ConPTY has no foreground group: a program under the shell can take the input.
        let programs = if cfg!(windows) {
            session.descendants()
        } else {
            foreground.iter().cloned().collect()
        };
        if programs.iter().any(|program| runs_elsewhere(&program.name)) {
            return Err(Unavailable::RemoteFolder);
        }
        if let Some(Cwd { path, .. }) = session.cwd() {
            return Ok(path);
        }
        let shell = Some(session.child_pid()).filter(|&pid| pid != 0);
        foreground
            .and_then(|program| kukka_pty::process_cwd(program.pid))
            .or_else(|| shell.and_then(kukka_pty::process_cwd))
            .ok_or(Unavailable::NoFolder)
    }

    /// Reads `directory` on a worker thread into the listing, if it is still the one asked
    /// for, and wakes the frontend. `Loading`, or `Failed` when no thread starts.
    fn read_folder(&self, directory: PathBuf) -> PathList {
        let listing = self.insert_path.0.clone();
        let notifier = self.notifier.clone();
        let pending = self.notify_pending.clone();
        let read = move || {
            let read =
                kukka_pty::list_dir(&directory)
                    .map(sorted)
                    .map_err(|err| match err.kind() {
                        std::io::ErrorKind::Unsupported => {
                            "The list needs a newer host agent (kukka-host-agent).".to_owned()
                        }
                        _ => format!("The list is not available: {err}"),
                    });
            if keep(&listing, &directory, read) && !pending.swap(true, Ordering::AcqRel) {
                notifier(Notify::Workspace);
            }
        };
        let Err(err) = std::thread::Builder::new()
            .name("kukka-insert-path".into())
            .spawn(read)
        else {
            return PathList::Loading;
        };
        let reason = format!("The list is not available: {err}");
        if let Some(folder) = self.insert_path.0.lock().as_mut() {
            folder.read = Some(Err(reason.clone()));
            folder.announced = true;
        }
        PathList::Failed(reason)
    }

    /// Sends [`WorkspaceEvent::InsertPathReady`] once a read finished (from `poll_events`).
    pub(super) fn take_insert_path_ready(&mut self) {
        let pane = match self.insert_path.0.lock().as_mut() {
            Some(folder) if folder.read.is_some() && !folder.announced => {
                folder.announced = true;
                Some(folder.pane)
            }
            _ => None,
        };
        if let Some(pane) = pane {
            self.push(WorkspaceEvent::InsertPathReady { pane });
        }
    }
}

/// Keeps the `read` of `directory` when the list still asks for that folder. The user can
/// go into another folder before a read ends: then its result is dropped.
fn keep(listing: &Mutex<Option<Folder>>, directory: &Path, read: Read) -> bool {
    let mut current = listing.lock();
    match current
        .as_mut()
        .filter(|folder| folder.directory == directory)
    {
        Some(folder) => {
            folder.read = Some(read);
            true
        }
        None => false,
    }
}

/// The terminal reported a folder or a host on another machine (OSC 7, OSC 1337
/// RemoteHost). Only what the terminal reported, no process queries: the action state asks
/// it on each key press in the palette.
pub(super) fn reports_another_machine(session: &Session) -> bool {
    session.remote_host().is_some_and(|host| !host.is_local())
        || session.cwd().is_some_and(|cwd| !cwd.is_local())
}

/// A program that runs a shell on another machine (or in WSL): the folder that the local
/// shell reported last is not where the typing goes.
// ponytail: names only; misses `sudo ssh`, `autossh`, `gcloud compute ssh`. Add names, or
// ask the remote shell for OSC 7, when users miss one.
fn runs_elsewhere(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(name, "ssh" | "mosh-client" | "wsl")
}

/// The entries of a folder as the list shows them: folders first, then by name (case does
/// not matter); names that are not valid Unicode are left out, because another name would
/// reach the shell.
fn sorted(entries: Vec<(OsString, kukka_pty::PathKind)>) -> Vec<(String, PathItemKind)> {
    let mut entries: Vec<(String, PathItemKind)> = entries
        .into_iter()
        .filter_map(|(name, kind)| {
            let kind = match kind {
                kukka_pty::PathKind::Folder => PathItemKind::Folder,
                _ => PathItemKind::File,
            };
            Some((name.into_string().ok()?, kind))
        })
        .collect();
    entries.sort_by_cached_key(|(name, kind)| (*kind, name.to_lowercase(), name.clone()));
    entries
}

/// The rows for `query` (see [`Workspace::insert_path_items`]).
fn items(entries: &[(String, PathItemKind)], query: &str) -> Vec<PathItem> {
    let query = query.trim();
    let shown: Vec<&(String, PathItemKind)> = entries
        .iter()
        .filter(|(name, _)| query.starts_with('.') || !name.starts_with('.'))
        .collect();
    let item = |(name, kind): &(String, PathItemKind), matched| PathItem {
        name: name.clone(),
        kind: *kind,
        matched,
    };
    if query.is_empty() {
        return shown
            .into_iter()
            .take(MAX_PATH_ITEMS)
            .map(|entry| item(entry, Vec::new()))
            .collect();
    }
    let names: Vec<&str> = shown.iter().map(|(name, _)| name.as_str()).collect();
    crate::palette::rank_titles(&names, query, |_| true)
        .into_iter()
        .take(MAX_PATH_ITEMS)
        .map(|(index, matched)| item(shown[index], matched))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(list: &[(&str, PathItemKind)]) -> Vec<(String, PathItemKind)> {
        list.iter().map(|(n, k)| ((*n).to_owned(), *k)).collect()
    }

    fn names(items: &[PathItem]) -> Vec<&str> {
        items.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn hidden_names_show_for_a_query_with_a_dot() {
        use PathItemKind::{File, Folder};
        let all = entries(&[
            (".git", Folder),
            ("src", Folder),
            (".env", File),
            ("main.rs", File),
        ]);
        assert_eq!(names(&items(&all, "")), ["src", "main.rs"]);
        assert_eq!(names(&items(&all, ".")), [".git", ".env", "main.rs"]);
        assert_eq!(names(&items(&all, ".e")), [".env"]);
        let found = items(&all, "main");
        assert_eq!(names(&found), ["main.rs"]);
        assert_eq!(found[0].matched, [0, 1, 2, 3]);
    }

    #[test]
    fn folders_come_first_also_in_equal_matches() {
        use kukka_pty::PathKind;
        let all = sorted(vec![
            ("b2".into(), PathKind::File),
            ("B1".into(), PathKind::File),
            ("a2".into(), PathKind::Missing),
            ("b3".into(), PathKind::Folder),
            ("a1".into(), PathKind::Folder),
        ]);
        assert_eq!(names(&items(&all, "")), ["a1", "b3", "a2", "B1", "b2"]);
        // Equal scores keep that order.
        assert_eq!(names(&items(&all, "a")), ["a1", "a2"]);
        let many: Vec<(String, PathItemKind)> = (0..MAX_PATH_ITEMS + 10)
            .map(|i| (format!("f{i}"), PathItemKind::File))
            .collect();
        assert_eq!(items(&many, "").len(), MAX_PATH_ITEMS);
        assert_eq!(items(&many, "f").len(), MAX_PATH_ITEMS);
    }

    /// The user goes into A, then B, then back to A before the read of B ends: the late
    /// result of B is dropped, the read of A is kept.
    #[test]
    fn a_late_read_of_another_folder_is_dropped() {
        let listing = Listing::default();
        let pane = PaneId::new();
        for directory in ["/a", "/b", "/a"] {
            *listing.0.lock() = Some(Folder {
                pane,
                directory: directory.into(),
                read: None,
                announced: false,
            });
        }
        let read = |name: &str| Ok(entries(&[(name, PathItemKind::File)]));
        assert!(!keep(&listing.0, Path::new("/b"), read("from b")));
        assert!(listing.0.lock().as_ref().unwrap().read.is_none());
        assert!(keep(&listing.0, Path::new("/a"), read("from a")));
        let current = listing.0.lock();
        assert_eq!(current.as_ref().unwrap().read, Some(read("from a")));
    }

    #[test]
    fn a_remote_login_in_front_is_another_machine() {
        assert!(runs_elsewhere("ssh"));
        assert!(runs_elsewhere("SSH.EXE"));
        assert!(runs_elsewhere("mosh-client"));
        assert!(runs_elsewhere("wsl.exe"));
        assert!(!runs_elsewhere("zsh"));
        assert!(!runs_elsewhere("sshd"));
    }
}
