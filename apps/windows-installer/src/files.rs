//! Which files in an install folder are kukka-setup's. An upgrade replaces the folder, so it
//! first carries over anything else (someone put it there); the uninstaller leaves it.

use std::collections::HashSet;

/// The entries of `found` (relative '/'-separated paths) that are not in `ours`, compared
/// the way Windows compares file names.
pub fn foreign<'a, 'b>(
    found: &'a [String],
    ours: impl IntoIterator<Item = &'b str>,
) -> Vec<&'a str> {
    let ours: HashSet<String> = ours.into_iter().map(str::to_lowercase).collect();
    found
        .iter()
        .map(String::as_str)
        .filter(|path| !ours.contains(&path.to_lowercase()))
        .collect()
}

/// A Windows path compared the way Windows compares them: case-insensitive, either slash,
/// no trailing separator.
fn norm(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Whether two Windows paths name the same file or folder.
pub fn same_path(a: &str, b: &str) -> bool {
    norm(a) == norm(b)
}

/// Whether the Windows path `path` lies inside the folder `dir` (`dir` itself does not count).
pub fn is_inside(dir: &str, path: &str) -> bool {
    let (dir, path) = (norm(dir), norm(path));
    !dir.is_empty()
        && path.len() > dir.len() + 1
        && path.starts_with(&dir)
        && path.as_bytes()[dir.len()] == b'\\'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_means_below_the_folder() {
        let dir = r"C:\Users\u\AppData\Local\Programs\kukka";
        assert!(is_inside(
            dir,
            r"C:\Users\u\AppData\Local\Programs\kukka\kukka.exe"
        ));
        assert!(is_inside(
            &format!(r"{dir}\"),
            r"c:\users\U\appdata\local\programs\KUKKA\bin\kukka.exe"
        ));
        assert!(is_inside(
            dir,
            "C:/Users/u/AppData/Local/Programs/kukka/OpenConsole.exe"
        ));
        assert!(!is_inside(
            dir,
            r"C:\Users\u\AppData\Local\Programs\kukka2\kukka.exe"
        ));
        assert!(!is_inside(dir, r"C:\Users\u\AppData\Local\Programs\kukka"));
        assert!(!is_inside(dir, r"C:\Windows\System32\cmd.exe"));
        assert!(!is_inside("", r"C:\x"));
        assert!(same_path(dir, r"c:\users\U\AppData\Local\Programs\kukka\"));
        assert!(!same_path(dir, r"C:\Users\u\AppData\Local\Programs\kukka2"));
    }

    #[test]
    fn keeps_what_setup_did_not_install() {
        let found: Vec<String> = [
            "kukka.exe",
            "BIN/Kukka.exe",
            "notes.txt",
            "bin/extra.cmd",
            "old.dll",
        ]
        .map(String::from)
        .to_vec();
        // `old.dll` came with the previous version (its recorded list), so it is ours too.
        let ours = ["kukka.exe", "bin/kukka.exe"]
            .into_iter()
            .chain(["old.dll"]);
        assert_eq!(foreign(&found, ours), ["notes.txt", "bin/extra.cmd"]);
    }
}
