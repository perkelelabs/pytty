//! Everything kukka-setup writes to the registry, as data (all under HKCU). `win/reg.rs`
//! applies a [`Tree`] by replacing the whole key; uninstalling deletes the same keys.

/// Apps & features entry; also where an upgrade finds the installed version and folder.
pub const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\kukka";
/// The app's own key (`WindowsTerminalImportDeclined`); removed on uninstall.
pub const APP_KEY: &str = r"Software\kukka";
/// The AppUserModelID the app adopts; the shortcut carries it (taskbar pins group with it).
pub const AUMID: &str = "Kukka.Terminal";
/// Toast registration, the same key and values `apps/windows/src/win/notify.rs` writes.
pub const AUMID_KEY: &str = r"Software\Classes\AppUserModelId\Kukka.Terminal";
/// "Open kukka here" on folder backgrounds, folders and drives.
pub const VERBS: [&str; 3] = [
    r"Software\Classes\Directory\Background\shell\kukka",
    r"Software\Classes\Directory\shell\kukka",
    r"Software\Classes\Drive\shell\kukka",
];
pub const ENVIRONMENT: &str = "Environment";
pub const PATH: &str = "Path";

pub const PUBLISHER: &str = "Matti Paksula";
pub const URL: &str = "https://github.com/matti/kukka";
/// Our list of installed files (payload paths) in the uninstall entry: what an upgrade or the
/// uninstaller may delete; anything else in the folder is someone else's and stays.
pub const FILES: &str = "InstalledFiles";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    Str(String),
    Dword(u32),
    Multi(Vec<String>),
}

/// One key (path relative to the tree's root, `""` for the root) and its values (`""` is
/// the default value).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub path: &'static str,
    pub values: Vec<(&'static str, Data)>,
}

/// A key kukka-setup owns outright: written from scratch, deleted whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    pub root: &'static str,
    pub keys: Vec<Key>,
}

fn s(text: impl Into<String>) -> Data {
    Data::Str(text.into())
}

/// One "Open kukka here" verb. `%V\.`: a drive root's trailing backslash would otherwise
/// escape the closing quote; the app makes the path absolute, which drops the `.`.
pub fn verb(root: &'static str, app: &str) -> Tree {
    Tree {
        root,
        keys: vec![
            Key {
                path: "",
                values: vec![("", s("Open kukka here")), ("Icon", s(app))],
            },
            Key {
                path: "command",
                values: vec![("", s(format!(r#""{app}" --cwd "%V\.""#)))],
            },
        ],
    }
}

/// `icon`: `%LOCALAPPDATA%\kukka\kukka.png` expanded, which the app writes at startup.
pub fn aumid(icon: &str) -> Tree {
    Tree {
        root: AUMID_KEY,
        keys: vec![Key {
            path: "",
            values: vec![("DisplayName", s("kukka")), ("IconUri", s(icon))],
        }],
    }
}

pub struct Install<'a> {
    pub dir: &'a str,
    pub version: &'a str,
    /// Of the installed files, in KiB.
    pub size_kib: u32,
    /// `YYYYMMDD`.
    pub date: &'a str,
    pub files: Vec<String>,
}

pub fn uninstall_entry(install: &Install) -> Tree {
    let dir = install.dir;
    let setup = format!(r"{dir}\kukka-setup.exe");
    Tree {
        root: UNINSTALL,
        keys: vec![Key {
            path: "",
            values: vec![
                ("DisplayName", s("kukka")),
                ("DisplayVersion", s(install.version)),
                ("Publisher", s(PUBLISHER)),
                ("DisplayIcon", s(format!(r"{dir}\kukka.exe,0"))),
                ("InstallLocation", s(dir)),
                ("InstallDate", s(install.date)),
                ("UninstallString", s(format!(r#""{setup}" --uninstall"#))),
                (
                    "QuietUninstallString",
                    s(format!(r#""{setup}" --uninstall --quiet"#)),
                ),
                ("URLInfoAbout", s(URL)),
                ("EstimatedSize", Data::Dword(install.size_kib)),
                ("NoModify", Data::Dword(1)),
                ("NoRepair", Data::Dword(1)),
                (FILES, Data::Multi(install.files.clone())),
            ],
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value<'a>(tree: &'a Tree, path: &str, name: &str) -> &'a Data {
        let key = tree.keys.iter().find(|k| k.path == path).expect("key");
        &key.values
            .iter()
            .find(|(n, _)| *n == name)
            .expect("value")
            .1
    }

    #[test]
    fn verb_quotes_the_app_and_the_folder() {
        let tree = verb(VERBS[2], r"D:\My Apps\kukka\kukka.exe");
        assert_eq!(value(&tree, "", ""), &s("Open kukka here"));
        assert_eq!(value(&tree, "", "Icon"), &s(r"D:\My Apps\kukka\kukka.exe"));
        assert_eq!(
            value(&tree, "command", ""),
            &s(r#""D:\My Apps\kukka\kukka.exe" --cwd "%V\.""#)
        );
    }

    #[test]
    fn aumid_matches_what_the_app_registers() {
        let tree = aumid(r"C:\Users\u\AppData\Local\kukka\kukka.png");
        assert_eq!(
            tree.root,
            format!(r"Software\Classes\AppUserModelId\{AUMID}")
        );
        assert_eq!(value(&tree, "", "DisplayName"), &s("kukka"));
        assert_eq!(
            value(&tree, "", "IconUri"),
            &s(r"C:\Users\u\AppData\Local\kukka\kukka.png")
        );
    }

    #[test]
    fn uninstall_entry_runs_the_installed_setup() {
        let tree = uninstall_entry(&Install {
            dir: r"C:\Program Files Here\kukka",
            version: "0.1.0",
            size_kib: 41_000,
            date: "20261106",
            files: vec!["kukka.exe".into(), "bin/kukka.exe".into()],
        });
        assert_eq!(
            value(&tree, "", "UninstallString"),
            &s(r#""C:\Program Files Here\kukka\kukka-setup.exe" --uninstall"#)
        );
        assert_eq!(
            value(&tree, "", "QuietUninstallString"),
            &s(r#""C:\Program Files Here\kukka\kukka-setup.exe" --uninstall --quiet"#)
        );
        assert_eq!(
            value(&tree, "", "DisplayIcon"),
            &s(r"C:\Program Files Here\kukka\kukka.exe,0")
        );
        assert_eq!(value(&tree, "", "Publisher"), &s("Matti Paksula"));
        assert_eq!(value(&tree, "", "EstimatedSize"), &Data::Dword(41_000));
        assert_eq!(value(&tree, "", "NoRepair"), &Data::Dword(1));
        assert_eq!(
            value(&tree, "", FILES),
            &Data::Multi(vec!["kukka.exe".into(), "bin/kukka.exe".into()])
        );
    }
}
