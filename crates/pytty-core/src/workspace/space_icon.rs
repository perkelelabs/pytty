//! The icon of a space: the favicon of its project, when all its tabs are in one git
//! repository that has one. A space with tabs of different projects has no icon, because the
//! icon of one of them would name the wrong project.
//!
//! The search reads the file system, and in the Flatpak the host agent answers. So it runs on
//! a thread, and the core keeps the answer for each directory. A space on another machine
//! has no icon: its files are not here.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use pytty_pty::PathKind;

use super::space_name::{search_path, wake};
use super::{Notifier, Workspace};
use crate::layout::Space;

/// A read of an answer older than this starts a new search. The old answer stays in use
/// until the new one comes.
const REFRESH: Duration = Duration::from_secs(300);
/// The answers that the core keeps. At this number it forgets all of them.
const MAX_KNOWN: usize = 512;
/// The folders of a repository that a search lists at most.
const MAX_FOLDERS: usize = 48;
/// How deep below the repository a search goes: `apps/web/src/app`.
const MAX_DEPTH: usize = 4;
/// A larger file is not a favicon.
const MAX_BYTES: usize = 1 << 20;
/// A larger picture is not a favicon.
const MAX_SIDE: u32 = 2048;
/// The largest side of the pixels that a frontend gets: 16 points at a scale of 4.
const SIDE: u32 = 64;

/// The files that are the icon of a project, the best one first.
const FILES: [&str; 6] = [
    "favicon.svg",
    "favicon.png",
    "favicon.ico",
    "icon.svg",
    "icon.png",
    "apple-touch-icon.png",
];
/// The folders where web projects keep the icon, or that have such a folder.
const FOLDERS: [&str; 17] = [
    "public", "static", "app", "src", "assets", "web", "www", "site", "website", "frontend",
    "client", "docs", "images", "img", "icons", "apps", "packages",
];
/// The folders whose folders are each a project.
const PROJECTS: [&str; 2] = ["apps", "packages"];

/// The picture of a favicon.
#[derive(Clone, PartialEq, Eq)]
pub enum ProjectIcon {
    /// An SVG file. Its content comes from the repository, so it can be anything.
    Svg(Vec<u8>),
    /// Rows of red, green, blue and alpha, not premultiplied; at most 64 by 64 pixels.
    Pixels {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

impl std::fmt::Debug for ProjectIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Svg(bytes) => write!(f, "Svg({} bytes)", bytes.len()),
            Self::Pixels { width, height, .. } => write!(f, "Pixels({width}x{height})"),
        }
    }
}

impl ProjectIcon {
    /// The picture in the file `name` with the content `bytes`; none when it is not one.
    fn read(name: &str, bytes: Vec<u8>) -> Option<Self> {
        if name.ends_with(".svg") {
            let text = std::str::from_utf8(&bytes).ok()?;
            return text.contains("<svg").then_some(Self::Svg(bytes));
        }
        // The content decides the format: many a favicon.ico is a PNG file.
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        reader.limits(limits);
        let mut image = reader.decode().ok()?;
        if image.width() > SIDE || image.height() > SIDE {
            image = image.resize(SIDE, SIDE, image::imageops::FilterType::Triangle);
        }
        let image = image.into_rgba8();
        Some(Self::Pixels {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        })
    }
}

/// What a search asks of the file system.
struct Files<K, L, R> {
    kind: K,
    list: L,
    read: R,
}

impl<K, L, R> Files<K, L, R>
where
    K: Fn(&Path) -> io::Result<PathKind>,
    L: Fn(&Path) -> io::Result<Vec<(OsString, PathKind)>>,
    R: Fn(&Path) -> io::Result<Vec<u8>>,
{
    /// The icon of the git repository that has `dir`.
    fn icon_of(&self, dir: &Path, home: Option<&Path>) -> io::Result<Option<ProjectIcon>> {
        for ancestor in search_path(dir, home) {
            if (self.kind)(&ancestor.join(".git"))? != PathKind::Missing {
                return Ok(self.icon_in(ancestor));
            }
        }
        Ok(None)
    }

    /// The icon in the folder nearest to `root`, and there the best one of [`FILES`].
    fn icon_in(&self, root: &Path) -> Option<ProjectIcon> {
        let mut folders = VecDeque::from([(root.to_owned(), 0, false)]);
        for _ in 0..MAX_FOLDERS {
            let (folder, depth, of_projects) = folders.pop_front()?;
            let Ok(entries) = (self.list)(&folder) else {
                continue;
            };
            let has = |wanted: &str, kind| entries.iter().any(|(n, k)| n == wanted && *k == kind);
            let icon = FILES
                .into_iter()
                .filter(|name| has(name, PathKind::File))
                .find_map(|name| ProjectIcon::read(name, (self.read)(&folder.join(name)).ok()?));
            if icon.is_some() {
                return icon;
            }
            if depth == MAX_DEPTH {
                continue;
            }
            if of_projects {
                let mut projects: Vec<_> = entries
                    .iter()
                    .filter(|(_, kind)| *kind == PathKind::Folder)
                    .map(|(name, _)| name)
                    .collect();
                projects.sort();
                let projects = projects.into_iter().map(|name| folder.join(name));
                folders.extend(projects.map(|path| (path, depth + 1, false)));
            } else {
                let found = FOLDERS
                    .into_iter()
                    .filter(|name| has(name, PathKind::Folder));
                folders.extend(found.map(|name| {
                    let of_projects = depth == 0 && PROJECTS.contains(&name);
                    (folder.join(name), depth + 1, of_projects)
                }));
            }
        }
        None
    }
}

#[derive(Default)]
struct Answers {
    known: HashMap<PathBuf, (Option<Arc<ProjectIcon>>, Instant)>,
    searching: HashSet<PathBuf>,
    changed: bool,
}

/// The icons of the projects of directories, which a thread finds.
#[derive(Clone, Default)]
pub(super) struct ProjectIcons(Arc<Mutex<Answers>>);

impl ProjectIcons {
    /// The icon of the project of `dir` (absolute) as far as it is known. A directory with no
    /// answer, or with an old one, starts a search; `wake` runs when its answer is another one.
    fn icon(
        &self,
        dir: &Path,
        home: Option<&Path>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Option<Arc<ProjectIcon>> {
        let mut answers = self.0.lock();
        // A directory in a project has the icon of the project before its own answer comes.
        let icon = search_path(dir, home)
            .find_map(|dir| answers.known.get(dir))
            .and_then(|(icon, _)| icon.clone());
        let found = answers.known.get(dir).map(|(_, found)| found);
        let fresh = found.is_some_and(|found| found.elapsed() < REFRESH);
        if fresh || !answers.searching.insert(dir.to_owned()) {
            return icon;
        }
        drop(answers);
        let (shared, before) = (self.clone(), icon.clone());
        let (path, home) = (dir.to_owned(), home.map(Path::to_owned));
        let search = move || {
            let files = Files {
                kind: pytty_pty::path_kind,
                list: pytty_pty::list_dir,
                read: |path: &Path| pytty_pty::read_file(path, MAX_BYTES),
            };
            let found = files.icon_of(&path, home.as_deref());
            if shared.finish(path, found, before.as_deref()) {
                wake();
            }
        };
        let thread = std::thread::Builder::new().name("pytty-space-icon".into());
        if thread.spawn(search).is_err() {
            self.0.lock().searching.remove(dir);
        }
        icon
    }

    /// Keep the result of a search; whether it is another icon than `before`. A search with no
    /// answer (the host agent did not answer in time) keeps nothing, so the next read asks
    /// again.
    fn finish(
        &self,
        dir: PathBuf,
        found: io::Result<Option<ProjectIcon>>,
        before: Option<&ProjectIcon>,
    ) -> bool {
        let mut answers = self.0.lock();
        answers.searching.remove(&dir);
        let Ok(icon) = found else {
            return false;
        };
        let changed = icon.as_ref() != before;
        if answers.known.len() >= MAX_KNOWN {
            answers.known.clear();
        }
        // The directories of one project share one picture.
        let same = answers.known.values().find_map(|(known, _)| {
            known
                .as_ref()
                .filter(|known| Some(&***known) == icon.as_ref())
        });
        let icon = same.cloned().or_else(|| icon.map(Arc::new));
        answers.known.insert(dir, (icon, Instant::now()));
        answers.changed |= changed;
        changed
    }
}

/// The one icon of all `icons`; none when one is missing or is another one.
fn common(mut icons: impl Iterator<Item = Option<Arc<ProjectIcon>>>) -> Option<Arc<ProjectIcon>> {
    let first = icons.next()??;
    // No short circuit: each read starts the search of its directory.
    icons
        .fold(true, |same, icon| same & (icon.as_ref() == Some(&first)))
        .then_some(first)
}

impl Workspace {
    /// The icon of `space` as far as it is known ([`super::SpaceSnapshot::icon`]).
    pub(super) fn icon_of_space(&self, space: &Space) -> Option<Arc<ProjectIcon>> {
        if !self.shows_spaces || space.machine().is_some() {
            return None;
        }
        let home = etcetera::home_dir().ok();
        common(space.manual_tabs().iter().map(|tab| {
            let cwd = self.directory_of_pane(tab.focused())?;
            if !cwd.is_local() || !cwd.path.is_absolute() {
                return None;
            }
            let notifier: Notifier = self.notifier.clone();
            let pending = self.notify_pending.clone();
            let wake = move || wake(&notifier, &pending);
            self.project_icons.icon(&cwd.path, home.as_deref(), wake)
        }))
    }

    /// Take the answers of the icon searches: another icon changes the revision of the spaces.
    pub(super) fn take_project_icons(&mut self) {
        if std::mem::take(&mut self.project_icons.0.lock().changed) {
            self.spaces_revision += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>";

    fn png(side: u32) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let image = image::RgbaImage::from_pixel(side, side, image::Rgba([1, 2, 3, 255]));
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    /// The icon of `dir` with these files in `/src/site`.
    fn icon(dir: &str, files: &[(&str, &[u8])]) -> Option<ProjectIcon> {
        let files: HashMap<PathBuf, &[u8]> = files
            .iter()
            .map(|(name, bytes)| (Path::new("/src/site").join(name), *bytes))
            .collect();
        let kind = |path: &Path| match files.keys().any(|file| file.starts_with(path)) {
            true if files.contains_key(path) => PathKind::File,
            true => PathKind::Folder,
            false => PathKind::Missing,
        };
        let list = |folder: &Path| {
            let names: HashSet<OsString> = files
                .keys()
                .filter_map(|file| file.strip_prefix(folder).ok()?.iter().next())
                .map(OsString::from)
                .collect();
            let entry = |name: OsString| {
                let kind = kind(&folder.join(&name));
                (name, kind)
            };
            Ok(names.into_iter().map(entry).collect())
        };
        let files = Files {
            kind: |path: &Path| Ok(kind(path)),
            list,
            read: |path: &Path| Ok(files[path].to_vec()),
        };
        files.icon_of(Path::new(dir), None).unwrap()
    }

    #[test]
    fn the_icon_is_the_favicon_of_the_repository() {
        let git: (&str, &[u8]) = (".git/HEAD", b"");
        let svg = Some(ProjectIcon::Svg(SVG.to_vec()));
        for place in [
            "favicon.svg",
            "public/favicon.svg",
            "src/app/icon.svg",
            "apps/dashboard/public/favicon.svg",
        ] {
            assert_eq!(
                icon("/src/site/lib/x", &[git, (place, SVG)]),
                svg,
                "{place}"
            );
        }
        // Not in a repository, no icon, and a folder where no web project keeps one.
        assert_eq!(icon("/src/site", &[("favicon.svg", SVG)]), None);
        assert_eq!(icon("/src/site", &[git]), None);
        assert_eq!(
            icon("/src/site", &[git, ("node_modules/x/favicon.svg", SVG)]),
            None
        );
    }

    #[test]
    fn the_nearest_readable_icon_wins() {
        let git: (&str, &[u8]) = (".git/HEAD", b"");
        let svg = Some(ProjectIcon::Svg(SVG.to_vec()));
        let small = png(16);
        let files = [git, ("favicon.svg", SVG), ("public/favicon.png", &small)];
        assert_eq!(icon("/src/site", &files), svg);
        // A file that is not a picture gives its place to the next one.
        let files = [git, ("favicon.ico", b"no"), ("public/favicon.svg", SVG)];
        assert_eq!(icon("/src/site", &files), svg);
    }

    #[test]
    fn a_picture_is_small_and_its_content_gives_its_format() {
        let size = |bytes| match ProjectIcon::read("favicon.ico", bytes) {
            Some(ProjectIcon::Pixels {
                width,
                height,
                rgba,
            }) => {
                assert_eq!(rgba.len(), (width * height * 4) as usize);
                Some((width, height))
            }
            _ => None,
        };
        assert_eq!(size(png(16)), Some((16, 16)));
        assert_eq!(size(png(512)), Some((SIDE, SIDE)));
        assert_eq!(size(png(MAX_SIDE + 1)), None);
        assert_eq!(size(b"<html>".to_vec()), None);
        assert_eq!(ProjectIcon::read("favicon.svg", b"<html>".to_vec()), None);
    }

    #[test]
    fn a_space_of_two_projects_has_no_icon() {
        let a = Some(Arc::new(ProjectIcon::Svg(b"a".to_vec())));
        let b = Some(Arc::new(ProjectIcon::Svg(b"b".to_vec())));
        let common = |icons: &[&Option<Arc<ProjectIcon>>]| common(icons.iter().copied().cloned());
        assert_eq!(common(&[&a]), a);
        assert_eq!(common(&[&a, &a]), a);
        assert_eq!(common(&[&a, &b]), None);
        assert_eq!(common(&[&a, &None]), None);
        assert_eq!(common(&[&None, &a]), None);
        assert_eq!(common(&[]), None);
    }

    #[test]
    fn an_answer_is_kept_and_only_another_icon_is_a_change() {
        let icons = ProjectIcons::default();
        let svg = || ProjectIcon::Svg(SVG.to_vec());
        assert!(icons.finish("/src/a".into(), Ok(Some(svg())), None));
        assert!(!icons.finish("/src/a/b".into(), Ok(Some(svg())), Some(&svg())));
        assert!(!icons.finish("/src/c".into(), Ok(None), None));
        assert!(!icons.finish("/src/d".into(), Err(io::ErrorKind::TimedOut.into()), None));
        let answers = icons.0.lock();
        assert!(answers.changed && !answers.known.contains_key(Path::new("/src/d")));
        let icon = |dir: &str| answers.known[Path::new(dir)].0.clone().unwrap();
        assert!(Arc::ptr_eq(&icon("/src/a"), &icon("/src/a/b")));
    }
}
