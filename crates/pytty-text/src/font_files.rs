//! The font files of `[font] files`, for a frontend that gives them to the font system of
//! the platform (the Linux sidebar gives them to Pango).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The depth of folders that the scan goes into: the depth of fontique, which loads the
/// same paths for the terminal.
const MAX_DEPTH: u32 = 16;

/// The files of `paths`: a file as it is, and for a folder each file in it and in its
/// folders, at most [`MAX_DEPTH`] folders deep. A folder comes only once, also through a
/// symbolic link, so a link loop ends. A path that does not exist gives nothing. The files
/// are not checked: a file that is not a font is for the font system to refuse.
pub fn font_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = HashSet::new();
    for path in paths {
        add_files(path, 0, &mut folders, &mut files);
    }
    files
}

fn add_files(path: &Path, depth: u32, folders: &mut HashSet<PathBuf>, files: &mut Vec<PathBuf>) {
    let Ok(metadata) = path.metadata() else {
        return;
    };
    if !metadata.is_dir() {
        files.push(path.to_owned());
        return;
    }
    let Ok(real) = path.canonicalize() else {
        return;
    };
    if depth > MAX_DEPTH || !folders.insert(real) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for entry in entries {
        add_files(&entry, depth + 1, folders, files);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_gives_its_files_and_a_link_loop_ends() {
        let root = std::env::temp_dir().join(format!("pytty-font-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fonts = root.join("fonts");
        std::fs::create_dir_all(fonts.join("sub")).unwrap();
        std::fs::write(fonts.join("a.ttf"), b"").unwrap();
        std::fs::write(fonts.join("sub/b.otf"), b"").unwrap();
        std::fs::write(root.join("c.ttf"), b"").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&fonts, fonts.join("sub/loop")).unwrap();

        let files = font_files(&[fonts.clone(), root.join("c.ttf"), root.join("missing")]);

        assert_eq!(
            files,
            [
                fonts.join("a.ttf"),
                fonts.join("sub/b.otf"),
                root.join("c.ttf")
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_scan_stops_at_the_depth_of_fontique() {
        let root = std::env::temp_dir().join(format!("pytty-font-depth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut deep = root.clone();
        for _ in 0..MAX_DEPTH {
            deep.push("d");
        }
        std::fs::create_dir_all(deep.join("d")).unwrap();
        std::fs::write(deep.join("in.ttf"), b"").unwrap();
        std::fs::write(deep.join("d/out.ttf"), b"").unwrap();

        assert_eq!(
            font_files(std::slice::from_ref(&root)),
            [deep.join("in.ttf")]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
