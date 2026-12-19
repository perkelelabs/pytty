//! The Insert Path list (platform independent, unit-tested): the rows of a core
//! [`PathList`], the keys of its field, the completion or folder that Tab, Right or Left
//! produces, the name of the field for screen readers, and where the popup goes at the text
//! cursor. `win::window` shows it in the palette popup (`palette::Mode::InsertPath`).

use std::path::Path;

use pytty_core::{PathCompletion, PathItem, PathList};

/// A row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// A file or a folder: Enter types its path.
    Item(PathItem),
    /// A text that cannot be picked: the folder is read, cannot be read, or nothing matches.
    Text(String),
}

/// The rows of `list`, which the core filtered with `query`.
pub fn rows(list: PathList, query: &str) -> Vec<Row> {
    match list {
        PathList::Loading => vec![Row::Text("Loading…".into())],
        PathList::Failed(text) => vec![Row::Text(text)],
        PathList::Ready(items) if items.is_empty() => vec![Row::Text(
            if query.is_empty() {
                "No files or folders"
            } else {
                "No match"
            }
            .into(),
        )],
        PathList::Ready(items) => items.into_iter().map(Row::Item).collect(),
    }
}

/// A key of the field that can open another folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    Left,
    Right,
}

/// A key of the list that completes a name or changes folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    /// Tab or Right: complete a file name into the filter or go into a folder.
    Complete,
    /// Left: the folder above.
    Up,
}

/// What `key` does in the list: Tab or Right completes a file name or goes into a folder,
/// Left goes up. `None` while Shift, Ctrl or Alt is `held`: then the key edits the field
/// (Shift+Left selects, Ctrl+Left goes back a word).
pub fn nav(key: Key, held: bool) -> Option<Nav> {
    match key {
        _ if held => None,
        Key::Left => Some(Nav::Up),
        Key::Tab | Key::Right => Some(Nav::Complete),
    }
}

/// What `nav` does from `directory`: `Nav::Up` goes to its parent folder (unless `directory`
/// is the top of a drive and has no parent, or an empty one); `Nav::Complete` delegates to
/// `complete` (`Workspace::insert_path_complete`), which completes a file name into the
/// filter or enters a folder and never commits.
pub fn apply(
    directory: &Path,
    nav: Nav,
    complete: impl FnOnce() -> PathCompletion,
) -> PathCompletion {
    match nav {
        Nav::Complete => complete(),
        Nav::Up => directory
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or(PathCompletion::None, |parent| {
                PathCompletion::Folder(parent.to_owned())
            }),
    }
}

/// The accessible name of the field: what it filters, and in which folder (its name, or the
/// whole path for the top of a drive).
pub fn field_name(directory: &Path) -> String {
    let folder = directory.file_name().map_or_else(
        || directory.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    format!("Filter files and folders in {folder}")
}

/// The top-left corner of a popup of `size` at the text cursor `cursor` (left, top, right,
/// bottom; screen pixels): under the cursor, else over it when the work area `work` has no
/// room under it, else at the bottom of the work area. Moved left into the work area.
pub fn place(cursor: [i32; 4], (width, height): (i32, i32), work: [i32; 4]) -> (i32, i32) {
    let [left, top, right, bottom] = work;
    let x = cursor[0].min(right - width).max(left);
    let y = if cursor[3] + height <= bottom {
        cursor[3]
    } else if cursor[1] - height >= top {
        cursor[1] - height
    } else {
        (bottom - height).max(top)
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;

    use pytty_core::PathItemKind;

    fn item(name: &str, kind: PathItemKind) -> PathItem {
        PathItem {
            name: name.into(),
            kind,
            matched: Vec::new(),
        }
    }

    #[test]
    fn rows_tell_what_the_list_has() {
        assert_eq!(rows(PathList::Loading, ""), [Row::Text("Loading…".into())]);
        let failed = PathList::Failed("The list is not available: denied".into());
        assert_eq!(
            rows(failed, ""),
            [Row::Text("The list is not available: denied".into())]
        );
        let empty = || PathList::Ready(Vec::new());
        assert_eq!(rows(empty(), ""), [Row::Text("No files or folders".into())]);
        assert_eq!(rows(empty(), "x"), [Row::Text("No match".into())]);
        let items = vec![
            item("src", PathItemKind::Folder),
            item("a b.txt", PathItemKind::File),
        ];
        assert_eq!(
            rows(PathList::Ready(items.clone()), "s"),
            items.into_iter().map(Row::Item).collect::<Vec<_>>()
        );
    }

    #[test]
    fn tab_and_right_complete_a_file_or_enter_a_folder() {
        let dir = Path::new("/home/me");
        assert_eq!(
            apply(dir, Nav::Complete, || {
                PathCompletion::Folder(dir.join("src"))
            }),
            PathCompletion::Folder(PathBuf::from("/home/me/src"))
        );
        // On a file row, Tab and Right complete into the filter and keep the list open.
        assert_eq!(
            apply(dir, Nav::Complete, || {
                PathCompletion::Query("notes.txt".into())
            }),
            PathCompletion::Query("notes.txt".into())
        );
        assert_eq!(
            apply(dir, Nav::Complete, || PathCompletion::None),
            PathCompletion::None
        );
    }

    #[test]
    fn modifiers_leave_the_keys_to_the_field() {
        assert_eq!(nav(Key::Left, false), Some(Nav::Up));
        assert_eq!(nav(Key::Right, false), Some(Nav::Complete));
        assert_eq!(nav(Key::Tab, false), Some(Nav::Complete));
        for key in [Key::Tab, Key::Left, Key::Right] {
            assert_eq!(nav(key, true), None);
        }
    }

    #[test]
    fn left_goes_up_to_the_top_of_the_drive() {
        assert_eq!(
            apply(Path::new("/home/me"), Nav::Up, || {
                unreachable!("Up does not call complete")
            }),
            PathCompletion::Folder(PathBuf::from("/home"))
        );
        assert_eq!(
            apply(Path::new("/"), Nav::Up, || PathCompletion::None),
            PathCompletion::None
        );
        // A drive root: no parent on Windows; on other hosts `C:\` is one relative name
        // whose parent is empty.
        assert_eq!(
            apply(Path::new(r"C:\"), Nav::Up, || PathCompletion::None),
            PathCompletion::None
        );
    }

    #[test]
    fn the_field_names_the_folder() {
        assert_eq!(
            field_name(Path::new("/home/me")),
            "Filter files and folders in me"
        );
        assert_eq!(field_name(Path::new("/")), "Filter files and folders in /");
    }

    #[test]
    fn the_popup_stays_in_the_work_area() {
        let work = [0, 0, 1000, 800];
        let size = (300, 200);
        // Under the cursor.
        assert_eq!(place([100, 100, 110, 120], size, work), (100, 120));
        // Over it near the bottom.
        assert_eq!(place([100, 700, 110, 720], size, work), (100, 500));
        // Moved left at the right edge.
        assert_eq!(place([900, 100, 910, 120], size, work), (700, 120));
        // Taller than the room on each side: at the bottom of the work area.
        assert_eq!(place([100, 150, 110, 170], (300, 700), work), (100, 100));
        // Wider than the work area: at its left edge.
        assert_eq!(place([100, 100, 110, 120], (1200, 200), work), (0, 120));
    }
}
