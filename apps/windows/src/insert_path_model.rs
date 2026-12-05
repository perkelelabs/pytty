//! The Insert Path list (platform independent, unit-tested): the rows of a core
//! [`PathList`], the keys of its field, the folder that Tab, Right or Left opens, the name of
//! the field for screen readers, and where the popup goes at the text cursor. `win::window`
//! shows it in the palette popup (`palette::Mode::InsertPath`).

use std::path::{Path, PathBuf};

use kukka_core::{PathItem, PathItemKind, PathList};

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

/// A key of the list that opens another folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    /// Tab or Right: into the selected folder.
    Into,
    /// Left: the folder above.
    Up,
}

/// What `key` does in the list: Tab or Right goes into a folder, Left up. `None` while
/// Shift, Ctrl or Alt is `held`: then the key edits the field (Shift+Left selects, Ctrl+Left
/// goes back a word).
pub fn nav(key: Key, held: bool) -> Option<Nav> {
    match key {
        _ if held => None,
        Key::Left => Some(Nav::Up),
        Key::Tab | Key::Right => Some(Nav::Into),
    }
}

/// The folder that `nav` opens from `directory`, with `selected` the item of the selected
/// row. `None`: the key does nothing (a file or no item is selected, or `directory` is the
/// top of a drive and has no parent, or an empty one).
pub fn target(directory: &Path, nav: Nav, selected: Option<&PathItem>) -> Option<PathBuf> {
    match nav {
        Nav::Into => selected
            .filter(|item| item.kind == PathItemKind::Folder)
            .map(|item| directory.join(&item.name)),
        Nav::Up => directory
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_owned),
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
    fn tab_and_right_go_into_a_folder_only() {
        let dir = Path::new("/home/me");
        let folder = item("src", PathItemKind::Folder);
        let file = item("notes.txt", PathItemKind::File);
        assert_eq!(
            target(dir, Nav::Into, Some(&folder)),
            Some(PathBuf::from("/home/me/src"))
        );
        assert_eq!(target(dir, Nav::Into, Some(&file)), None);
        assert_eq!(target(dir, Nav::Into, None), None);
    }

    #[test]
    fn modifiers_leave_the_keys_to_the_field() {
        assert_eq!(nav(Key::Left, false), Some(Nav::Up));
        assert_eq!(nav(Key::Right, false), Some(Nav::Into));
        assert_eq!(nav(Key::Tab, false), Some(Nav::Into));
        for key in [Key::Tab, Key::Left, Key::Right] {
            assert_eq!(nav(key, true), None);
        }
    }

    #[test]
    fn left_goes_up_to_the_top_of_the_drive() {
        let folder = item("src", PathItemKind::Folder);
        assert_eq!(
            target(Path::new("/home/me"), Nav::Up, Some(&folder)),
            Some(PathBuf::from("/home"))
        );
        assert_eq!(target(Path::new("/"), Nav::Up, None), None);
        // A drive root: no parent on Windows; on other hosts `C:\` is one relative name
        // whose parent is empty.
        assert_eq!(target(Path::new(r"C:\"), Nav::Up, None), None);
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
