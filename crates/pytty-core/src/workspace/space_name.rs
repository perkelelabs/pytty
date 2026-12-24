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
//! Until the answer comes, the name is the answer of the nearest parent directory that has
//! one, else the name of the directory.
//!
//! The search ends before the home folder: a home folder that is a repository (dotfiles)
//! does not give its name to the directories in it.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use pytty_pty::PathKind;

use super::{Notifier, Notify, Workspace, WorkspaceEvent};
use crate::layout::{Space, SpaceId, WindowId, WindowLayout};
use crate::session::{Cwd, Event, Session};

/// The directories that a search reads: the directory of the space and its parents.
const SEARCH_DEPTH: usize = 10;
/// A read of an answer older than this starts a new search, because a directory can
/// become a repository. The old answer stays in use until the new one comes.
const REFRESH: Duration = Duration::from_secs(30);
/// The answers that the core keeps. At this number it forgets all of them.
const MAX_KNOWN: usize = 512;

/// The directories that can be the repository of `dir`: `dir` and its parents, nearest
/// first, [`SEARCH_DEPTH`] at most. The list ends before the folder `home`: a home folder
/// that is a repository (dotfiles) would give its name to each directory in it.
fn search_path<'a>(dir: &'a Path, home: Option<&'a Path>) -> impl Iterator<Item = &'a Path> {
    let below_home = dir.ancestors().take_while(move |dir| Some(*dir) != home);
    below_home.take(SEARCH_DEPTH)
}

/// The name of the git repository that has `dir`: the name of the nearest directory of
/// [`search_path`] that has `.git`. In a worktree `.git` is a file, so a worktree gives the
/// name of its own directory. `kind` tells what is at a path; its error ends the search
/// with no answer.
fn repository_name(
    dir: &Path,
    home: Option<&Path>,
    kind: impl Fn(&Path) -> io::Result<PathKind>,
) -> io::Result<Option<String>> {
    for ancestor in search_path(dir, home) {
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

impl Answers {
    /// The repository name of `dir` as far as it is known: its answer, else the answer of
    /// its nearest parent that has one. A directory in a repository is in that repository
    /// also before its own answer comes, so a `cd` in a repository does not change the
    /// name for a moment.
    fn lookup(&self, dir: &Path, home: Option<&Path>) -> Option<String> {
        let (name, _) = search_path(dir, home).find_map(|dir| self.known.get(dir))?;
        name.clone()
    }
}

/// The repository names of directories, which a thread finds.
#[derive(Clone, Default)]
pub(super) struct RepositoryNames(Arc<Mutex<Answers>>);

impl RepositoryNames {
    /// The repository name of `dir` (absolute) as far as it is known
    /// ([`Answers::lookup`]). A directory with no answer, or with an old one, starts a
    /// search; `wake` runs when its answer changes the name. `home` is the home folder,
    /// where the search ends.
    fn name(
        &self,
        dir: &Path,
        home: Option<&Path>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Option<String> {
        let mut answers = self.0.lock();
        let name = answers.lookup(dir, home);
        let found = answers.known.get(dir).map(|(_, found)| found);
        let fresh = found.is_some_and(|found| found.elapsed() < REFRESH);
        if fresh || answers.searching.contains(dir) {
            return name;
        }
        answers.searching.insert(dir.to_owned());
        drop(answers);
        let shared = self.clone();
        let dir = dir.to_owned();
        let search = {
            let dir = dir.clone();
            let home = home.map(Path::to_owned);
            move || {
                let found = repository_name(&dir, home.as_deref(), pytty_pty::path_kind);
                if shared.finish(dir, home.as_deref(), found) {
                    wake();
                }
            }
        };
        let thread = std::thread::Builder::new().name("pytty-space-name".into());
        if thread.spawn(search).is_err() {
            self.0.lock().searching.remove(&dir);
        }
        name
    }

    /// Keep the result of a search; whether it changes the name that a read gave before
    /// it. A search with no answer (the host agent did not answer in time) keeps nothing,
    /// so the next read asks again.
    fn finish(&self, dir: PathBuf, home: Option<&Path>, found: io::Result<Option<String>>) -> bool {
        let mut answers = self.0.lock();
        answers.searching.remove(&dir);
        let Ok(name) = found else {
            return false;
        };
        let before = answers.lookup(&dir, home);
        if answers.known.len() >= MAX_KNOWN {
            answers.known.clear();
        }
        let found = (name.clone(), Instant::now());
        answers.known.insert(dir.clone(), found);
        let changed = before != name;
        if changed {
            answers.changed.push(dir);
        }
        changed
    }

    fn take_changed(&self) -> Vec<PathBuf> {
        std::mem::take(&mut self.0.lock().changed)
    }
}

/// `path` when it looks like the home folder of a user on another machine, whose environment
/// pytty does not know: `/home/<user>`, `/Users/<user>` or `/root`.
fn remote_home(path: &Path) -> Option<&Path> {
    let of_user = path
        .parent()
        .is_some_and(|dir| dir == Path::new("/home") || dir == Path::new("/Users"));
    (of_user || path == Path::new("/root")).then_some(path)
}

/// Tell the frontend that it must poll, as each worker thread of the workspace does.
pub(super) fn wake(notifier: &Notifier, pending: &AtomicBool) {
    if !pending.swap(true, Ordering::AcqRel) {
        notifier(Notify::Workspace);
    }
}

impl Workspace {
    /// The name of a space for people: the name that the user gave, else the name of the
    /// git repository of its directory, else the name of the directory (`~` for the home
    /// folder), else `Space N`. See the module documentation for the rules. A name from a
    /// repository can come later than the first read, and a `cd` changes the name with no
    /// layout event: [`Workspace::spaces_revision`] changes then.
    pub fn space_name(&self, window: WindowId, space: SpaceId) -> Option<String> {
        let layout = &self.window(window)?.layout;
        let index = layout.space_index(space)?;
        Some(self.name_of_space(&layout.spaces()[index], layout.place_on_machine(index)))
    }

    /// The name of space `index` of `layout` in a text that can name spaces of all machines
    /// (the agents list, the activity list, the palette): `main: pytty` for a space of another
    /// machine.
    pub(super) fn full_name_of_space(&self, layout: &WindowLayout, index: usize) -> String {
        let space = &layout.spaces()[index];
        let name = self.name_of_space(space, layout.place_on_machine(index));
        match space.machine() {
            Some(machine) => format!("{machine}: {name}"),
            None => name,
        }
    }

    /// See [`Workspace::space_name`]; `index` is the position of `space` among the spaces of
    /// its machine in the window.
    pub(super) fn name_of_space(&self, space: &Space, index: usize) -> String {
        let automatic = || {
            let cwd = self.space_directory(space)?;
            let home = etcetera::home_dir().ok().filter(|_| cwd.is_local());
            let repository = (cwd.is_local() && cwd.path.is_absolute()).then(|| {
                let notifier = self.notifier.clone();
                let pending = self.notify_pending.clone();
                let wake = move || wake(&notifier, &pending);
                self.repository_names.name(&cwd.path, home.as_deref(), wake)
            });
            Some(repository.flatten().unwrap_or_else(|| {
                let there = remote_home(&cwd.path).filter(|_| space.machine().is_some());
                directory_name(&cwd.path, home.as_deref().or(there))
            }))
        };
        let given = space.name.clone();
        given
            .or_else(automatic)
            .unwrap_or_else(|| format!("Space {}", index + 1))
    }

    /// The automatic name of a space in the directory `dir` of this computer.
    #[cfg(unix)]
    pub(super) fn name_of_directory(&self, dir: &Path) -> String {
        let home = etcetera::home_dir().ok();
        let notifier = self.notifier.clone();
        let pending = self.notify_pending.clone();
        let wake = move || wake(&notifier, &pending);
        let known = self.repository_names.name(dir, home.as_deref(), wake);
        known.unwrap_or_else(|| directory_name(dir, home.as_deref()))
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

    /// A number that changes each time the list of the spaces of a window can change: a
    /// layout change (a space opens, closes, moves, shows or gets a name, and each change
    /// of its tabs and panes), a new directory of a pane (the name of a space follows it),
    /// and the answer of a search for a repository. While a list of spaces shows, read
    /// [`Workspace::spaces`] again when this number is different after
    /// [`Workspace::poll_events`] and the handling of its events.
    pub fn spaces_revision(&self) -> u64 {
        self.spaces_revision
    }

    /// Whether `event` can change a list of spaces ([`Workspace::spaces_revision`]).
    pub(super) fn changes_spaces(event: &WorkspaceEvent) -> bool {
        matches!(
            event,
            WorkspaceEvent::LayoutChanged(_)
                | WorkspaceEvent::WindowOpened(_)
                | WorkspaceEvent::WindowClosed(_)
                | WorkspaceEvent::Pane {
                    event: Event::CwdChanged(_),
                    ..
                }
        )
    }

    /// Take the answers of the repository searches: a space that gets another name changes
    /// the revision of the spaces. A window with one space changes nothing, because
    /// nothing shows the name of its space.
    pub(super) fn take_space_names(&mut self) {
        let changed = self.repository_names.take_changed();
        if changed.is_empty() {
            return;
        }
        // An answer is also the name of the directories in its directory that have no
        // answer of their own.
        let renamed = |space: &Space| {
            let directory = self.space_directory(space);
            let has_answer = |cwd: Cwd| changed.iter().any(|dir| cwd.path.starts_with(dir));
            space.name.is_none() && directory.is_some_and(has_answer)
        };
        let mut windows = self.windows.iter();
        let shown = windows.any(|window| {
            let spaces = window.layout.spaces();
            spaces.len() > 1 && spaces.iter().any(renamed)
        });
        if shown {
            self.spaces_revision += 1;
        }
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
        repository_name(Path::new(dir), None, kind_in(present)).unwrap()
    }

    #[test]
    fn the_repository_is_the_nearest_directory_with_git() {
        let present = ["/src/pytty/.git", "/src/pytty/third_party/vt/.git"];
        assert_eq!(repository("/src/pytty", &present).as_deref(), Some("pytty"));
        assert_eq!(
            repository("/src/pytty/crates/core/src", &present).as_deref(),
            Some("pytty")
        );
        assert_eq!(
            repository("/src/pytty/third_party/vt/src", &present).as_deref(),
            Some("vt")
        );
        assert_eq!(repository("/src/other", &present), None);
        assert_eq!(repository("/src", &present), None);
    }

    #[test]
    fn a_worktree_gives_the_name_of_its_own_directory() {
        let present = ["/src/pytty/.git", "/src/pytty-worktree/.git"];
        assert_eq!(
            repository("/src/pytty-worktree/crates", &present).as_deref(),
            Some("pytty-worktree")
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
        assert!(repository_name(Path::new("/src/pytty"), None, no_answer).is_err());

        // Nothing is kept, so the next read asks again.
        let names = RepositoryNames::default();
        names.0.lock().searching.insert("/src/pytty".into());
        let no_answer = Err(io::ErrorKind::TimedOut.into());
        assert!(!names.finish("/src/pytty".into(), None, no_answer));
        let answers = names.0.lock();
        assert!(answers.known.is_empty() && answers.searching.is_empty());
    }

    #[test]
    fn a_new_answer_tells_a_change_only_when_the_name_changes() {
        let names = RepositoryNames::default();
        let dir = || PathBuf::from("/src/pytty");
        // "Not in a repository" is what the name showed before the answer.
        assert!(!names.finish(dir(), None, Ok(None)));
        assert!(names.finish(dir(), None, Ok(Some("pytty".into()))));
        assert!(!names.finish(dir(), None, Ok(Some("pytty".into()))));
        assert!(names.finish(dir(), None, Ok(None)));
        assert_eq!(names.take_changed(), [dir(), dir()]);
        assert!(names.take_changed().is_empty());
    }

    #[test]
    fn the_search_ends_before_the_home_folder() {
        let home = Some(Path::new("/home/me"));
        let in_home = |dir: &str, present: &[&str]| {
            repository_name(Path::new(dir), home, kind_in(present)).unwrap()
        };
        // The home folder is a repository (dotfiles): its name tells nothing about a
        // directory in it.
        let dotfiles = ["/home/me/.git"];
        assert_eq!(in_home("/home/me/Downloads", &dotfiles), None);
        assert_eq!(in_home("/home/me/tmp/x", &dotfiles), None);
        assert_eq!(in_home("/home/me", &dotfiles), None);
        // Nor is a directory above the home folder read.
        assert_eq!(in_home("/home/me/src", &["/home/.git"]), None);
        // A repository in the home folder has its name.
        let present = ["/home/me/.git", "/home/me/src/pytty/.git"];
        assert_eq!(
            in_home("/home/me/src/pytty/docs", &present).as_deref(),
            Some("pytty")
        );
        // A directory that is not in the home folder is not changed by the rule.
        assert_eq!(
            in_home("/srv/pytty", &["/srv/.git"]).as_deref(),
            Some("srv")
        );
    }

    #[test]
    fn a_directory_with_no_answer_uses_the_answer_of_its_nearest_parent() {
        let names = RepositoryNames::default();
        let known = |dir: &str| names.0.lock().lookup(Path::new(dir), None);
        let finish = |dir: &str, name: Option<&str>| {
            names.finish(dir.into(), None, Ok(name.map(str::to_owned)))
        };
        assert_eq!(known("/src/pytty/crates/core"), None);
        assert!(!finish("/src", None));
        assert!(finish("/src/pytty", Some("pytty")));
        assert_eq!(known("/src/pytty/crates/core").as_deref(), Some("pytty"));
        // The nearest parent with an answer: `/src` is not in a repository.
        assert_eq!(known("/src/other/docs"), None);
        // An answer that agrees with the parent changes no name.
        assert!(!finish("/src/pytty/crates/core", Some("pytty")));
        // A repository in a repository gets its own name from its answer.
        assert!(finish("/src/pytty/third_party/vt", Some("vt")));
        assert_eq!(
            known("/src/pytty/third_party/vt/src").as_deref(),
            Some("vt")
        );
        // The answers of the home folder and above are not used for a directory in it.
        let home = Some(Path::new("/src/pytty"));
        assert_eq!(
            names.0.lock().lookup(Path::new("/src/pytty/docs"), home),
            None
        );
    }

    #[test]
    fn the_directory_name_is_the_last_part_of_the_path() {
        let home = Some(Path::new("/home/me"));
        assert_eq!(
            directory_name(Path::new("/home/me/src/pytty"), home),
            "pytty"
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
        let root = std::env::temp_dir().join(format!("pytty-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in dirs {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        root
    }

    /// Poll until the space has the name `wanted`; whether the revision of the spaces
    /// changed. No event tells a frontend about the name.
    fn wait_for_name(ws: &mut Workspace, window: WindowId, wanted: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        let before = ws.spaces_revision();
        loop {
            assert_eq!(ws.poll_events(), []);
            let now = name(ws, window, 0);
            if now == wanted {
                // The answer came after the poll above: this poll takes it.
                ws.poll_events();
                return ws.spaces_revision() != before;
            }
            assert!(Instant::now() < deadline, "the name stays {now:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Poll until the search for `dir` has an answer; whether the revision of the spaces
    /// changed. The name of the space is read, as a frontend does.
    fn wait_for_answer(ws: &mut Workspace, window: WindowId, dir: &Path) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        let before = ws.spaces_revision();
        loop {
            name(ws, window, 0);
            let known = ws.repository_names.0.lock().known.contains_key(dir);
            assert_eq!(ws.poll_events(), []);
            if known {
                return ws.spaces_revision() != before;
            }
            assert!(Instant::now() < deadline, "no answer for {dir:?}");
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
        let root = folder("space-repo", &["pytty/.git", "pytty/crates/core"]);
        let dir = root.join("pytty/crates/core");
        report_directory(&mut ws, pane, &format!("file://{}", dir.display()));
        // The name of the directory shows until the search answers.
        let first = name(&ws, window, 0);
        assert!(first == "core" || first == "pytty", "{first}");
        // Nothing shows the name of the one space of a window: the revision stays.
        assert!(!wait_for_name(&mut ws, window, "pytty"));
        // The answer is kept: the next read starts no search.
        assert_eq!(name(&ws, window, 0), "pytty");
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
    fn the_revision_changes_with_the_directory_and_the_layout() {
        let (mut ws, window, pane) = workspace();
        ws.poll_events();
        let mut revision = ws.spaces_revision();
        let mut changed = |ws: &mut Workspace| {
            ws.poll_events();
            let before = std::mem::replace(&mut revision, ws.spaces_revision());
            revision != before
        };
        assert!(!changed(&mut ws), "nothing happened");
        // A `cd` changes the name of a space, and sends no layout event.
        let sink = ws.session(pane).unwrap().output_sink();
        sink.feed(b"\x1b]7;file:///usr/share\x07");
        let events = ws.poll_events();
        assert!(!events.contains(&WorkspaceEvent::LayoutChanged(window)));
        assert!(changed(&mut ws));
        assert!(ws.perform(Action::NewTab, pane).unwrap());
        assert!(changed(&mut ws));
        ws.set_shows_spaces(true);
        let space = ws.spaces(window).unwrap().spaces[0].id;
        assert!(ws.rename_space(space, Some("logs".into())));
        assert!(changed(&mut ws));
        assert!(!changed(&mut ws));
    }

    #[test]
    fn a_window_with_two_spaces_gets_a_new_revision_for_a_new_name() {
        let (mut ws, window, pane) = workspace();
        assert!(ws.perform(Action::NewTab, pane).unwrap());
        ws.split_off_space(window, 1);
        let root = folder("space-event", &["pytty/.git", "pytty/docs", "pytty/src"]);
        let dir = root.join("pytty/docs");
        report_directory(&mut ws, pane, &format!("file://{}", dir.display()));
        let first = name(&ws, window, 0);
        let changed = wait_for_name(&mut ws, window, "pytty");
        assert!(
            changed || first == "pytty",
            "the window must show the new name"
        );

        // The answer of the repository directory is known after a read of its name. A
        // directory in it then has the name of the repository from the first read, and
        // its own answer changes nothing.
        let repository = root.join("pytty");
        report_directory(&mut ws, pane, &format!("file://{}", repository.display()));
        wait_for_answer(&mut ws, window, &repository);
        let src = root.join("pytty/src");
        report_directory(&mut ws, pane, &format!("file://{}", src.display()));
        assert_eq!(name(&ws, window, 0), "pytty");
        assert!(!wait_for_answer(&mut ws, window, &src));
        assert_eq!(name(&ws, window, 0), "pytty");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_directory_on_another_machine_gives_its_name_with_no_search() {
        let (mut ws, window, pane) = workspace();
        report_directory(&mut ws, pane, "file://build.example.com/srv/pytty/src");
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
