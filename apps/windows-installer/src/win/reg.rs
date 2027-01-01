//! HKCU access: applying `registry::Tree`s, snapshots to roll back to, and the user's PATH.

use anyhow::{Context, Result};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, LPARAM, WPARAM};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{HRESULT, HSTRING, w};
use windows_registry::{CURRENT_USER, Key, Type};

use crate::registry::{Data, ENVIRONMENT, PATH, Tree};

fn not_found(err: &windows::core::Error) -> bool {
    err.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
}

fn open(path: &str) -> Result<Option<Key>> {
    match CURRENT_USER.open(path) {
        Ok(key) => Ok(Some(key)),
        Err(err) if not_found(&err) => Ok(None),
        Err(err) => Err(err).with_context(|| format!(r"cannot open HKCU\{path}")),
    }
}

pub fn exists(path: &str) -> bool {
    matches!(open(path), Ok(Some(_)))
}

pub fn read_string(path: &str, name: &str) -> Option<String> {
    open(path).ok()??.get_string(name).ok()
}

/// windows-registry splits REG_MULTI_SZ data on every NUL, so its terminator comes back as
/// empty items; an empty item cannot be stored, so drop them all.
pub fn read_multi(path: &str, name: &str) -> Vec<String> {
    let mut items = open(path)
        .ok()
        .flatten()
        .and_then(|key| key.get_multi_string(name).ok())
        .unwrap_or_default();
    items.retain(|item| !item.is_empty());
    items
}

/// Deletes a key and everything below it; a missing key is fine.
pub fn delete(path: &str) -> Result<()> {
    match CURRENT_USER.remove_tree(path) {
        Err(err) if !not_found(&err) => {
            Err(err).with_context(|| format!(r"cannot delete HKCU\{path}"))
        }
        _ => Ok(()),
    }
}

/// Replaces the tree's root key with exactly what the tree describes.
pub fn write(tree: &Tree) -> Result<()> {
    delete(tree.root)?;
    set(tree)
}

/// Sets the values of the tree, and leaves other values alone. Unlike [`write`], the key is
/// there all the time.
pub fn set(tree: &Tree) -> Result<()> {
    for key in &tree.keys {
        let path = match key.path {
            "" => tree.root.to_string(),
            sub => format!(r"{}\{sub}", tree.root),
        };
        let handle = CURRENT_USER
            .create(&path)
            .with_context(|| format!(r"cannot create HKCU\{path}"))?;
        for (name, data) in &key.values {
            match data {
                Data::Str(text) => handle.set_string(name, text),
                Data::Dword(value) => handle.set_u32(name, *value),
                Data::Multi(items) => {
                    let items: Vec<&str> = items.iter().map(String::as_str).collect();
                    handle.set_multi_string(*name, &items)
                }
            }
            .with_context(|| format!(r"cannot set HKCU\{path}\{name}"))?;
        }
    }
    Ok(())
}

/// A key's values (raw, with their types) and subkeys, to put back on rollback.
#[derive(Clone, Debug)]
pub struct Snapshot {
    values: Vec<(String, Type, Vec<u8>)>,
    keys: Vec<(String, Snapshot)>,
}

/// `None`: the key does not exist.
pub fn snapshot(path: &str) -> Result<Option<Snapshot>> {
    let Some(key) = open(path)? else {
        return Ok(None);
    };
    let context = || format!(r"cannot read HKCU\{path}");
    let values = key
        .values()
        .with_context(context)?
        .map(|(name, value)| (name, value.ty(), value.to_vec()))
        .collect();
    let mut keys = Vec::new();
    for name in key.keys().with_context(context)? {
        if let Some(sub) = snapshot(&format!(r"{path}\{name}"))? {
            keys.push((name, sub));
        }
    }
    Ok(Some(Snapshot { values, keys }))
}

/// Puts `path` back to `snapshot` (deleting it when there was none).
pub fn restore(path: &str, snapshot: Option<&Snapshot>) -> Result<()> {
    delete(path)?;
    let Some(snapshot) = snapshot else {
        return Ok(());
    };
    let key = CURRENT_USER
        .create(path)
        .with_context(|| format!(r"cannot create HKCU\{path}"))?;
    for (name, ty, data) in &snapshot.values {
        key.set_bytes(name, *ty, data)
            .with_context(|| format!(r"cannot restore HKCU\{path}\{name}"))?;
    }
    for (name, sub) in &snapshot.keys {
        restore(&format!(r"{path}\{name}"), Some(sub))?;
    }
    Ok(())
}

/// The user's PATH as stored: unexpanded, with its type.
#[derive(Clone, Debug)]
pub struct UserPath {
    /// `None`: there is no user PATH value.
    pub text: Option<String>,
    /// REG_EXPAND_SZ (what Windows creates) rather than REG_SZ.
    pub expand: bool,
}

pub fn user_path() -> Result<UserPath> {
    let key = CURRENT_USER
        .create(ENVIRONMENT)
        .context(r"cannot open HKCU\Environment")?;
    match key.get_value(PATH) {
        Ok(value) => {
            let expand = value.ty() != Type::String;
            let text = String::try_from(value).context("the user PATH is not a string")?;
            Ok(UserPath {
                text: Some(text),
                expand,
            })
        }
        Err(err) if not_found(&err) => Ok(UserPath {
            text: None,
            expand: true,
        }),
        Err(err) => Err(err).context(r"cannot read HKCU\Environment\Path"),
    }
}

/// Writes the user PATH with the given type; `None` or an empty text deletes the value.
pub fn set_user_path(path: &UserPath) -> Result<()> {
    let key = CURRENT_USER
        .create(ENVIRONMENT)
        .context(r"cannot open HKCU\Environment")?;
    let result = match path.text.as_deref() {
        None | Some("") => match key.remove_value(PATH) {
            Err(err) if not_found(&err) => Ok(()),
            other => other,
        },
        Some(text) if path.expand => key.set_expand_string(PATH, text),
        Some(text) => key.set_string(PATH, text),
    };
    result.context(r"cannot write HKCU\Environment\Path")
}

/// Tells Explorer and other programs to reload the environment (new shells get the PATH).
pub fn broadcast_environment() {
    // SAFETY: a static, NUL-terminated string; hung windows are skipped.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("Environment").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        );
    }
}

/// `%VARIABLES%` expanded as in this process's environment.
pub fn expand(text: &str) -> String {
    let source = HSTRING::from(text);
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: NUL-terminated source; the buffer length is passed along.
        let needed = unsafe { ExpandEnvironmentStringsW(&source, Some(&mut buf)) } as usize;
        if needed == 0 {
            return text.to_string();
        }
        if needed <= buf.len() {
            return String::from_utf16_lossy(&buf[..needed - 1]);
        }
        buf.resize(needed, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Key;

    #[test]
    fn restore_puts_back_exactly_what_was_there() {
        // Its own key: tests run in parallel and on real HKCU.
        const ROOT: &str = r"Software\PyTTY-setup-test-restore";
        delete(ROOT).unwrap();
        assert!(snapshot(ROOT).unwrap().is_none());
        let before = Tree {
            root: ROOT,
            keys: vec![
                Key {
                    path: "",
                    values: vec![("", Data::Str("default".into())), ("keep", Data::Dword(7))],
                },
                Key {
                    path: r"sub\deeper",
                    values: vec![("list", Data::Multi(vec!["a".into(), "b".into()]))],
                },
            ],
        };
        write(&before).unwrap();
        let saved = snapshot(ROOT).unwrap();
        assert!(saved.is_some());

        write(&Tree {
            root: ROOT,
            keys: vec![Key {
                path: "",
                values: vec![("new", Data::Str("x".into()))],
            }],
        })
        .unwrap();
        assert_eq!(read_string(ROOT, "new").as_deref(), Some("x"));
        assert!(
            !exists(&format!(r"{ROOT}\sub")),
            "write replaces the whole key"
        );

        restore(ROOT, saved.as_ref()).unwrap();
        assert_eq!(read_string(ROOT, "").as_deref(), Some("default"));
        assert_eq!(read_string(ROOT, "new"), None);
        assert_eq!(
            read_multi(&format!(r"{ROOT}\sub\deeper"), "list"),
            ["a", "b"]
        );
        let key = CURRENT_USER.open(ROOT).unwrap();
        assert_eq!(key.get_u32("keep").unwrap(), 7);

        restore(ROOT, None).unwrap();
        assert!(!exists(ROOT));
        delete(ROOT).unwrap();
    }

    #[test]
    fn expands_variables_of_any_length() {
        let root = std::env::var("SystemRoot").unwrap();
        assert_eq!(
            expand(r"%SystemRoot%\System32"),
            format!(r"{root}\System32")
        );
        let long = format!("{};%SystemRoot%", "x".repeat(3000));
        assert_eq!(expand(&long), format!("{};{root}", "x".repeat(3000)));
        assert_eq!(expand("no variables"), "no variables");
    }
}
