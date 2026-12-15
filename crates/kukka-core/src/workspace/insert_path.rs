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
    /// Anything else, also a link to nothing; Tab or Right completes its name into the filter.
    File,
}

/// What Tab or Right does in the Insert Path list ([`Workspace::insert_path_complete`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathCompletion {
    /// Nothing changes (loading, failed, empty, ambiguous at the common prefix, or already at
    /// the full file name).
    None,
    /// Set the filter text to this prefix or file name and keep the list open.
    Query(String),
    /// Go into this folder with an empty filter.
    Folder(PathBuf),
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

    /// What Tab or Right does in the Insert Path list for `directory`, filter `query`, and the
    /// 0-based `selected` row index. Matches from the start of the name (shell style, exact
    /// case first, then case-insensitive; dot-names only when `query` starts with a dot):
    /// - When `query` is empty or the user moved selection off the first row (`selected > 0`),
    ///   acts on the selected row (enters a folder; puts a file's name into the filter).
    /// - Otherwise, among names starting with `query`: a single match enters a folder or
    ///   completes a file's name; multiple matches extend `query` to their longest common
    ///   prefix when longer, or enter a selected folder whose name already matches `query`.
    /// - When no name starts with `query` (e.g. a fuzzy filter), acts on the selected row.
    ///
    /// Never commits a path (keeps the list open for files; only Enter inserts). Returns
    /// [`PathCompletion::None`] while `directory` is loading, failed, or not the current folder.
    pub fn insert_path_complete(
        &self,
        directory: &Path,
        query: &str,
        selected: usize,
    ) -> PathCompletion {
        let current = self.insert_path.0.lock();
        let Some(folder) = current.as_ref().filter(|f| f.directory == directory) else {
            return PathCompletion::None;
        };
        let Some(Ok(entries)) = &folder.read else {
            return PathCompletion::None;
        };
        complete(entries, directory, query, selected)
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
    let mut ranked = crate::palette::rank_titles(&names, query, |_| true);
    // A file name can start with fzf syntax (`!`, `^`, `'`) or end with `$`. When the user
    // types or Tab-completes such a name, keep literal prefix matches in the list (exact match
    // first) so Enter can still insert the completed file.
    if query.contains(['!', '^', '$', '\'']) {
        let query_chars = query.chars().count();
        let mut extra = Vec::new();
        for (index, (name, _)) in shown.iter().enumerate() {
            if starts_with_ignore_case(name, query) && !ranked.iter().any(|(i, _)| *i == index) {
                let matched = (0..query_chars as u32).collect();
                extra.push((index, matched));
            }
        }
        if !extra.is_empty() {
            extra.sort_by_key(|(index, _)| !eq_for_case(&shown[*index].0, query, false));
            extra.extend(ranked);
            ranked = extra;
        }
    }
    ranked
        .into_iter()
        .take(MAX_PATH_ITEMS)
        .map(|(index, matched)| item(shown[index], matched))
        .collect()
}

/// Shell-style Tab/Right completion over `entries` (see [`Workspace::insert_path_complete`]).
fn complete(
    entries: &[(String, PathItemKind)],
    directory: &Path,
    query: &str,
    selected: usize,
) -> PathCompletion {
    let shown = items(entries, query);
    let selected_item = shown.get(selected);
    let act_on = |item: &PathItem| match item.kind {
        PathItemKind::Folder => PathCompletion::Folder(directory.join(&item.name)),
        PathItemKind::File if item.name != query => PathCompletion::Query(item.name.clone()),
        PathItemKind::File => PathCompletion::None,
    };

    if query.is_empty() || selected > 0 {
        return selected_item.map_or(PathCompletion::None, act_on);
    }

    let visible: Vec<&(String, PathItemKind)> = entries
        .iter()
        .filter(|(name, _)| query.starts_with('.') || !name.starts_with('.'))
        .collect();

    let (matches, case_sensitive) = {
        let exact: Vec<&(String, PathItemKind)> = visible
            .iter()
            .copied()
            .filter(|(name, _)| name.starts_with(query))
            .collect();
        if !exact.is_empty() {
            (exact, true)
        } else {
            let folded: Vec<&(String, PathItemKind)> = visible
                .into_iter()
                .filter(|(name, _)| starts_with_ignore_case(name, query))
                .collect();
            (folded, false)
        }
    };

    match matches.as_slice() {
        [] => selected_item.map_or(PathCompletion::None, act_on),
        [(name, PathItemKind::Folder)] => PathCompletion::Folder(directory.join(name)),
        [(name, PathItemKind::File)] => {
            if name != query {
                PathCompletion::Query((*name).clone())
            } else {
                PathCompletion::None
            }
        }
        many => {
            let names: Vec<&str> = many.iter().map(|(name, _)| name.as_str()).collect();
            let lcp = common_prefix(&names, case_sensitive);
            if lcp.chars().count() > query.chars().count() {
                PathCompletion::Query(lcp)
            } else if let Some(item) = selected_item
                && item.kind == PathItemKind::Folder
                && eq_for_case(&item.name, query, case_sensitive)
            {
                PathCompletion::Folder(directory.join(&item.name))
            } else {
                PathCompletion::None
            }
        }
    }
}

/// True when `name` starts with `prefix` without regard to case (character by character).
fn starts_with_ignore_case(name: &str, prefix: &str) -> bool {
    let mut name_chars = name.chars();
    for p in prefix.chars() {
        let Some(n) = name_chars.next() else {
            return false;
        };
        if !n.to_lowercase().eq(p.to_lowercase()) {
            return false;
        }
    }
    true
}

/// True when `name` equals `query`, matching case when `case_sensitive`.
fn eq_for_case(name: &str, query: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        name == query
    } else {
        name.chars().count() == query.chars().count() && starts_with_ignore_case(name, query)
    }
}

/// Longest common prefix of `names` (non-empty), using the casing of `names[0]`.
fn common_prefix(names: &[&str], case_sensitive: bool) -> String {
    let first = names[0];
    let mut end = first.len();
    for &other in &names[1..] {
        let mut next_end = 0;
        for ((idx, a), b) in first[..end].char_indices().zip(other.chars()) {
            let same = if case_sensitive {
                a == b
            } else {
                a.to_lowercase().eq(b.to_lowercase())
            };
            if !same {
                break;
            }
            next_end = idx + a.len_utf8();
        }
        end = next_end;
        if end == 0 {
            break;
        }
    }
    first[..end].to_owned()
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

    #[test]
    fn tab_completes_files_and_folders_from_the_start_like_a_shell() {
        use PathItemKind::{File, Folder};
        let dir = Path::new("/work");
        let all = entries(&[
            ("docs", Folder),
            ("docs-old", Folder),
            ("my dir", Folder),
            ("scripts", Folder),
            ("src", Folder),
            ("my_report.txt", File),
            ("notes.txt", File),
            ("report-2025.txt", File),
            ("report-2026.txt", File),
        ]);

        // Multiple prefix matches extend to their longest common prefix (ignoring non-prefix
        // fuzzy matches such as `my_report.txt`).
        assert_eq!(
            complete(&all, dir, "rep", 0),
            PathCompletion::Query("report-202".into())
        );
        // At the common prefix, another Tab does not arbitrarily pick one file.
        assert_eq!(complete(&all, dir, "report-202", 0), PathCompletion::None);
        // One more character narrows to one file: Tab completes its full name and keeps open.
        assert_eq!(
            complete(&all, dir, "report-2026", 0),
            PathCompletion::Query("report-2026.txt".into())
        );
        // Already at the full file name: Tab does nothing (only Enter commits).
        assert_eq!(
            complete(&all, dir, "report-2026.txt", 0),
            PathCompletion::None
        );

        // Moving selection off row 0 acts on the chosen row directly.
        assert_eq!(
            complete(&all, dir, "report-202", 1),
            PathCompletion::Query("report-2026.txt".into())
        );

        // `"my"` is ambiguous between `my dir` and `my_report.txt`; `"my "` uniquely enters the
        // folder.
        assert_eq!(complete(&all, dir, "my", 0), PathCompletion::None);
        assert_eq!(
            complete(&all, dir, "my ", 0),
            PathCompletion::Folder(dir.join("my dir"))
        );
        // Multiple folders with a shared prefix complete the prefix first, then exact match
        // enters the folder.
        assert_eq!(
            complete(&all, dir, "d", 0),
            PathCompletion::Query("docs".into())
        );
        assert_eq!(
            complete(&all, dir, "docs", 0),
            PathCompletion::Folder(dir.join("docs"))
        );
        // Ambiguous folder prefix (`scripts`, `src`) stays at `"s"` until narrowed or moved.
        assert_eq!(complete(&all, dir, "s", 0), PathCompletion::None);
        assert_eq!(
            complete(&all, dir, "s", 1),
            PathCompletion::Folder(dir.join("src"))
        );

        // Empty query acts on the selected row: folder enters, file fills the filter.
        assert_eq!(
            complete(&all, dir, "", 0),
            PathCompletion::Folder(dir.join("docs"))
        );
        assert_eq!(
            complete(&all, dir, "", 6),
            PathCompletion::Query("notes.txt".into())
        );

        // Fuzzy query (no prefix matches) acts on the selected row.
        assert_eq!(
            complete(&all, dir, "dir", 0),
            PathCompletion::Folder(dir.join("my dir"))
        );
        assert_eq!(
            complete(&all, dir, "tes", 0),
            PathCompletion::Query("notes.txt".into())
        );
    }

    #[test]
    fn tab_completion_handles_case_unicode_hidden_and_fzf_characters() {
        use PathItemKind::{File, Folder};
        let dir = Path::new("/work");
        let all = entries(&[
            (".git", Folder),
            ("!note.txt", File),
            (".env", File),
            (".env.local", File),
            ("Makefile", File),
            ("main.rs", File),
            ("price$", File),
            ("README.md", File),
            ("ReadMe.txt", File),
            ("Ääni-1.txt", File),
            ("Ääni-2.txt", File),
        ]);

        // Exact case is preferred when it matches.
        assert_eq!(
            complete(&all, dir, "ma", 0),
            PathCompletion::Query("main.rs".into())
        );
        assert_eq!(
            complete(&all, dir, "Ma", 0),
            PathCompletion::Query("Makefile".into())
        );
        // Case-insensitive fallback when no exact-case prefix matches, including Unicode.
        assert_eq!(
            complete(&all, dir, "read", 0),
            PathCompletion::Query("README.".into())
        );
        assert_eq!(
            complete(&all, dir, "ää", 0),
            PathCompletion::Query("Ääni-".into())
        );
        // Hidden names only complete when the query starts with a dot.
        assert_eq!(
            complete(&all, dir, ".e", 0),
            PathCompletion::Query(".env".into())
        );
        assert_eq!(
            complete(&all, dir, ".g", 0),
            PathCompletion::Folder(dir.join(".git"))
        );
        let hidden_only = entries(&[(".env", File), ("main.rs", File)]);
        assert_eq!(complete(&hidden_only, dir, "e", 0), PathCompletion::None);

        // Completed names with fzf syntax (`!`, `$`) still appear first in `items`.
        assert_eq!(
            complete(&all, dir, "!n", 0),
            PathCompletion::Query("!note.txt".into())
        );
        assert_eq!(names(&items(&all, "!note.txt"))[0], "!note.txt");
        assert_eq!(
            complete(&all, dir, "pr", 0),
            PathCompletion::Query("price$".into())
        );
        assert_eq!(names(&items(&all, "price$"))[0], "price$");
    }
}
