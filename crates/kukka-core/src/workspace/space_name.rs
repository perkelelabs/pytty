//! The name of a space for people, in this order:
//!
//! 1. The name that the user gave.
//! 2. The name of the git repository of the directory of the space.
//! 3. The name of that directory.
//! 4. `Space N`, when the core has no directory.
//!
//! The directory of a space is that of the focused pane of its first tab in the order of
//! the user, so the name does not change when `window.tab_order = "attention"` moves the
//! tabs. An automatic name changes with the directory.
//!
//! The repository search reads the file system, and in the Flatpak the host agent answers
//! (ADR 0021). So it runs on a thread, and the core keeps the answer for each directory.
//! Until the answer comes, the name is that of the directory.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kukka_pty::PathKind;
use parking_lot::Mutex;

use super::{Notifier, Notify, Workspace, WorkspaceEvent};
use crate::layout::{Space, SpaceId, WindowId};
use crate::session::{Cwd, Session};

/// The directories that a search reads: the directory of the space and its parents.
const SEARCH_DEPTH: usize = 10;
/// A read of an answer older than this starts a new search, because a directory can
/// become a repository. The old answer stays in use until the new one comes.
const REFRESH: Duration = Duration::from_secs(30);
/// The answers that the core keeps. At this number it forgets all of them.
const MAX_KNOWN: usize = 512;

/// The name of the git repository that has `dir`: the name of the nearest directory, of
/// `dir` and its parents, that has `.git`. In a worktree `.git` is a file, so a worktree
/// gives the name of its own directory. `kind` tells what is at a path; its error ends the
/// search with no answer.
fn repository_name(
    dir: &Path,
    kind: impl Fn(&Path) -> io::Result<PathKind>,
) -> io::Result<Option<String>> {
    for ancestor in dir.ancestors().take(SEARCH_DEPTH) {
        if kind(&ancestor.join(".git"))? != PathKind::Missing {
            return Ok(ancestor.file_name().map(lossy));
        }
    }
    Ok(None)
}

fn lossy(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().into_owned()
}

/// The name of the directory `path`, with `~` for the folder `home`.
fn directory_name(path: &Path, home: Option<&Path>) -> String {
    if home == Some(path) {
        return "~".to_owned();
    }
    let name = path.file_name().filter(|name| !name.is_empty());
    name.map_or_else(|| path.display().to_string(), lossy)
}

#[derive(Default)]
struct Answers {
    /// The repository name of a directory (none: it is not in a repository), and when the
    /// search found it.
    known: HashMap<PathBuf, (Option<String>, Instant)>,
    searching: HashSet<PathBuf>,
    /// The directories with a new answer that [`RepositoryNames::take_changed`] did not
    /// take yet.
    changed: Vec<PathBuf>,
}

/// The repository names of directories, which a thread finds.
#[derive(Clone, Default)]
pub(super) struct RepositoryNames(Arc<Mutex<Answers>>);

impl RepositoryNames {
    /// The repository name of `dir` (absolute) as far as it is known. A directory with no
    /// answer, or with an old one, starts a search; `wake` runs when its answer is new.
    fn name(&self, dir: &Path, wake: impl FnOnce() + Send + 'static) -> Option<String> {
        let mut answers = self.0.lock();
        let known = answers.known.get(dir);
        let name = known.and_then(|(name, _)| name.clone());
        let fresh = known.is_some_and(|(_, found)| found.elapsed() < REFRESH);
        if fresh || answers.searching.contains(dir) {
            return name;
        }
        answers.searching.insert(dir.to_owned());
        drop(answers);
        let shared = self.clone();
        let dir = dir.to_owned();
        let search = {
            let dir = dir.clone();
            move || {
                let found = repository_name(&dir, kukka_pty::path_kind);
                if shared.finish(dir, found) {
                    wake();
                }
            }
        };
        let thread = std::thread::Builder::new().name("kukka-space-name".into());
        if thread.spawn(search).is_err() {
            self.0.lock().searching.remove(&dir);
        }
        name
    }

    /// Keep the result of a search; whether it changes the name. A search with no answer
    /// (the host agent did not answer in time) keeps nothing, so the next read asks again.
    fn finish(&self, dir: PathBuf, found: io::Result<Option<String>>) -> bool {
        let mut answers = self.0.lock();
        answers.searching.remove(&dir);
        let Ok(name) = found else {
            return false;
        };
        if answers.known.len() >= MAX_KNOWN {
            answers.known.clear();
        }
        let old = answers
            .known
            .insert(dir.clone(), (name.clone(), Instant::now()));
        let changed = old.map_or(name.is_some(), |(old, _)| old != name);
        if changed {
            answers.changed.push(dir);
        }
        changed
    }

    fn take_changed(&self) -> Vec<PathBuf> {
        std::mem::take(&mut self.0.lock().changed)
    }
}

/// Tell the frontend that it must poll, as each worker thread of the workspace does.
fn wake(notifier: &Notifier, pending: &AtomicBool) {
    if !pending.swap(true, Ordering::AcqRel) {
        notifier(Notify::Workspace);
    }
}

impl Workspace {
    /// The name of a space for people: the name that the user gave, else the name of the
    /// git repository of its directory, else the name of the directory (`~` for the home
    /// folder), else `Space N`. See the module documentation for the rules. A name from a
    /// repository can come later than the first read: the window then gets
    /// [`WorkspaceEvent::LayoutChanged`].
    pub fn space_name(&self, window: WindowId, space: SpaceId) -> Option<String> {
        let layout = &self.window(window)?.layout;
        let index = layout.space_index(space)?;
        Some(self.name_of_space(&layout.spaces()[index], index))
    }

    /// See [`Workspace::space_name`]; `index` is the position of `space` in its window.
    pub(super) fn name_of_space(&self, space: &Space, index: usize) -> String {
        let automatic = || {
            let cwd = self.space_directory(space)?;
            let repository = (cwd.is_local() && cwd.path.is_absolute()).then(|| {
                let notifier = self.notifier.clone();
                let pending = self.notify_pending.clone();
                self.repository_names
                    .name(&cwd.path, move || wake(&notifier, &pending))
            });
            let home = etcetera::home_dir().ok().filter(|_| cwd.is_local());
            Some(
                repository
                    .flatten()
                    .unwrap_or_else(|| directory_name(&cwd.path, home.as_deref())),
            )
        };
        let given = space.name.clone();
        given
            .or_else(automatic)
            .unwrap_or_else(|| format!("Space {}", index + 1))
    }

    /// The directory that gives the automatic name of `space`: the directory that the
    /// shell of the pane reported (OSC 7), else the one that the pane started in. It does
    /// not ask the system for the directory of the process, because a read of a name must
    /// not wait for the PTY.
    fn space_directory(&self, space: &Space) -> Option<Cwd> {
        let pane = space.manual_tabs().first()?.focused();
        let reported = self.session(pane).and_then(Session::cwd);
        reported.or_else(|| {
            let path = self.panes.get(&pane)?.cwd.clone()?;
            Some(Cwd { path, host: None })
        })
    }

    /// Take the answers of the repository searches: a window whose space gets another
    /// name has a layout change.
    pub(super) fn take_space_names(&mut self) {
        let changed = self.repository_names.take_changed();
        if changed.is_empty() {
            return;
        }
        let renamed = |space: &Space| {
            let directory = self.space_directory(space);
            space.name.is_none() && directory.is_some_and(|cwd| changed.contains(&cwd.path))
        };
        let windows = self.windows.iter();
        let windows: Vec<WindowId> = windows
            .filter(|window| window.layout.spaces().iter().any(renamed))
            .map(|window| window.id)
            .collect();
        let events = windows.into_iter().map(WorkspaceEvent::LayoutChanged);
        self.events.extend(events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is at a path when only the paths of `present` exist: `.git` folders, and
    /// `.git` files for the names that end in `worktree/.git`.
    fn kind_in<'a>(present: &'a [&'a str]) -> impl Fn(&Path) -> io::Result<PathKind> + 'a {
        move |path| {
            let found = present.iter().find(|p| Path::new(p) == path);
            Ok(match found {
                Some(p) if p.ends_with("worktree/.git") => PathKind::File,
                Some(_) => PathKind::Folder,
                None => PathKind::Missing,
            })
        }
    }

    fn repository(dir: &str, present: &[&str]) -> Option<String> {
        repository_name(Path::new(dir), kind_in(present)).unwrap()
    }

    #[test]
    fn the_repository_is_the_nearest_directory_with_git() {
        let present = ["/src/kukka/.git", "/src/kukka/third_party/vt/.git"];
        assert_eq!(repository("/src/kukka", &present).as_deref(), Some("kukka"));
        assert_eq!(
            repository("/src/kukka/crates/core/src", &present).as_deref(),
            Some("kukka")
        );
        assert_eq!(
            repository("/src/kukka/third_party/vt/src", &present).as_deref(),
            Some("vt")
        );
        assert_eq!(repository("/src/other", &present), None);
        assert_eq!(repository("/src", &present), None);
    }

    #[test]
    fn a_worktree_gives_the_name_of_its_own_directory() {
        let present = ["/src/kukka/.git", "/src/kukka-worktree/.git"];
        assert_eq!(
            repository("/src/kukka-worktree/crates", &present).as_deref(),
            Some("kukka-worktree")
        );
    }

    #[test]
    fn the_search_reads_ten_directories_at_most() {
        let present = ["/repo/.git"];
        // `/repo/1/.../9` is the tenth directory from `/repo`.
        let nine = "/repo/1/2/3/4/5/6/7/8/9";
        assert_eq!(repository(nine, &present).as_deref(), Some("repo"));
        assert_eq!(repository(&format!("{nine}/10"), &present), None);
        // A repository at the root has no name.
        assert_eq!(repository("/etc", &["/.git"]), None);
    }

    #[test]
    fn a_path_with_no_answer_ends_the_search_with_no_answer() {
        let no_answer = |_: &Path| Err(io::ErrorKind::TimedOut.into());
        assert!(repository_name(Path::new("/src/kukka"), no_answer).is_err());

        // Nothing is kept, so the next read asks again.
        let names = RepositoryNames::default();
        names.0.lock().searching.insert("/src/kukka".into());
        assert!(!names.finish("/src/kukka".into(), Err(io::ErrorKind::TimedOut.into())));
        let answers = names.0.lock();
        assert!(answers.known.is_empty() && answers.searching.is_empty());
    }

    #[test]
    fn a_new_answer_tells_a_change_only_when_the_name_changes() {
        let names = RepositoryNames::default();
        let dir = || PathBuf::from("/src/kukka");
        // "Not in a repository" is what the name showed before the answer.
        assert!(!names.finish(dir(), Ok(None)));
        assert!(names.finish(dir(), Ok(Some("kukka".into()))));
        assert!(!names.finish(dir(), Ok(Some("kukka".into()))));
        assert!(names.finish(dir(), Ok(None)));
        assert_eq!(names.take_changed(), [dir(), dir()]);
        assert!(names.take_changed().is_empty());
    }

    #[test]
    fn the_directory_name_is_the_last_part_of_the_path() {
        let home = Some(Path::new("/home/me"));
        assert_eq!(
            directory_name(Path::new("/home/me/src/kukka"), home),
            "kukka"
        );
        assert_eq!(directory_name(Path::new("/home/me"), home), "~");
        assert_eq!(directory_name(Path::new("/home/me"), None), "me");
        assert_eq!(directory_name(Path::new("/"), home), "/");
    }
}

#[cfg(all(test, unix))]
mod workspace_tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::action::Action;
    use crate::config::Config;
    use crate::layout::PaneId;

    fn workspace() -> (Workspace, WindowId, PaneId) {
        let mut config = Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (mut ws, problems) = Workspace::new(config, Arc::new(|_| {}));
        assert!(problems.is_empty(), "{problems:?}");
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        (ws, window, pane)
    }

    /// The shell of `pane` reports the directory `url` (OSC 7).
    fn report_directory(ws: &mut Workspace, pane: PaneId, url: &str) {
        let sink = ws.session(pane).unwrap().output_sink();
        sink.feed(format!("\x1b]7;{url}\x07").as_bytes());
        ws.poll_events();
    }

    fn name(ws: &Workspace, window: WindowId, index: usize) -> String {
        let space = ws.spaces(window).unwrap().spaces[index].id;
        ws.space_name(window, space).unwrap()
    }

    /// A new folder for a test, with the folders `dirs` in it.
    fn folder(test: &str, dirs: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("kukka-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in dirs {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        root
    }

    /// Poll until the space has the name `wanted`; whether the window got a layout change.
    fn wait_for_name(ws: &mut Workspace, window: WindowId, wanted: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut changed = false;
        loop {
            let events = ws.poll_events();
            changed |= events.contains(&WorkspaceEvent::LayoutChanged(window));
            let now = name(ws, window, 0);
            if now == wanted {
                return changed;
            }
            assert!(Instant::now() < deadline, "the name stays {now:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_space_with_no_directory_has_its_number() {
        let (mut ws, window, pane) = workspace();
        ws.panes.get_mut(&pane).unwrap().cwd = None;
        assert_eq!(name(&ws, window, 0), "Space 1");
        assert!(ws.perform(Action::NewTab, pane).unwrap());
        let second = ws.focused_pane(window).unwrap();
        ws.panes.get_mut(&second).unwrap().cwd = None;
        ws.split_off_space(window, 1);
        assert_eq!(name(&ws, window, 1), "Space 2");
    }

    #[test]
    fn the_name_of_the_user_comes_first() {
        let (mut ws, window, pane) = workspace();
        report_directory(&mut ws, pane, "file:///srv/data");
        ws.name_space(window, 0, "logs");
        assert_eq!(name(&ws, window, 0), "logs");
        // A name of the user starts no search.
        assert!(ws.repository_names.0.lock().searching.is_empty());
        assert!(ws.repository_names.0.lock().known.is_empty());
    }

    #[test]
    fn a_directory_in_a_repository_gives_the_name_of_the_repository() {
        let (mut ws, window, pane) = workspace();
        let root = folder("space-repo", &["kukka/.git", "kukka/crates/core"]);
        let dir = root.join("kukka/crates/core");
        report_directory(&mut ws, pane, &format!("file://{}", dir.display()));
        // The name of the directory shows until the search answers.
        let first = name(&ws, window, 0);
        assert!(first == "core" || first == "kukka", "{first}");
        let changed = wait_for_name(&mut ws, window, "kukka");
        assert!(
            changed || first == "kukka",
            "the window must show the new name"
        );
        // The answer is kept: the next read starts no search.
        assert_eq!(name(&ws, window, 0), "kukka");
        assert!(ws.repository_names.0.lock().searching.is_empty());

        // The name follows the directory.
        let other = folder("space-plain", &["notes"]).join("notes");
        report_directory(&mut ws, pane, &format!("file://{}", other.display()));
        assert_eq!(name(&ws, window, 0), "notes");
        for root in [root, other] {
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn a_directory_on_another_machine_gives_its_name_with_no_search() {
        let (mut ws, window, pane) = workspace();
        report_directory(&mut ws, pane, "file://build.example.com/srv/kukka/src");
        assert_eq!(name(&ws, window, 0), "src");
        let answers = ws.repository_names.0.lock();
        assert!(answers.searching.is_empty() && answers.known.is_empty());
    }

    #[test]
    fn the_first_tab_in_the_order_of_the_user_gives_the_name() {
        let (mut ws, window, first) = workspace();
        assert!(ws.perform(Action::NewTab, first).unwrap());
        let second = ws.focused_pane(window).unwrap();
        report_directory(&mut ws, first, "file://far.example.com/srv/one");
        report_directory(&mut ws, second, "file://far.example.com/srv/two");
        // The second tab has the focus; the first tab gives the name.
        assert_eq!(name(&ws, window, 0), "one");
        // The focused pane of that tab gives it.
        assert!(
            ws.perform(Action::Split(crate::action::Direction::Right), first)
                .unwrap()
        );
        let split = ws.spaces(window).unwrap().spaces[0].tabs[0].focused;
        assert_ne!(split, first);
        report_directory(&mut ws, split, "file://far.example.com/srv/three");
        assert_eq!(name(&ws, window, 0), "three");
    }
}
