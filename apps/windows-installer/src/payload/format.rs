//! The payload layout, shared by the build script (`pack.rs` writes it) and the installer
//! (`mod.rs` reads it). Little-endian throughout:
//!
//! ```text
//! magic    b"KUKKAPAY"
//! format   u32 = 1
//! count    u32                     number of files
//! count x  { len u16, path [len], size u64 }   UTF-8, '/'-separated, relative
//! stream   ..                      one zstd frame (with checksum): the files' bytes in table order
//! sha256   [32]                    SHA-256 of everything above
//! ```
//!
//! A payload without files (and without a stream) is what builds without a staged app
//! carry: that binary only uninstalls, and is what gets installed as `kukka-setup.exe`.

pub const MAGIC: &[u8; 8] = b"KUKKAPAY";
pub const FORMAT: u32 = 1;
pub const HASH_LEN: usize = 32;

/// The app, started by the shortcut, the verbs and `bin\kukka.exe`.
pub const APP: &str = "kukka.exe";
/// The console CLI; only its folder goes on PATH.
pub const CLI: &str = "bin/kukka.exe";
/// The uninstaller (a payload-less build of kukka-setup), registered in Apps & features.
pub const SETUP: &str = "kukka-setup.exe";
/// Every payload has these; the build script refuses to pack a stage without them.
pub const REQUIRED: [&str; 7] = [
    APP,
    CLI,
    SETUP,
    "conpty.dll",
    "OpenConsole.exe",
    "LICENSE.txt",
    "licenses.md",
];

/// A relative path of Windows file names joined by '/': no empty, `.` or `..` components,
/// no characters Windows forbids in names, no trailing dots or spaces, no device names.
pub fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.split('/').all(valid_name)
}

fn valid_name(name: &str) -> bool {
    const FORBIDDEN: &[char] = &['<', '>', ':', '"', '\\', '|', '?', '*'];
    const DEVICES: &[&str] = &["CON", "PRN", "AUX", "NUL"];
    if name.is_empty() || name.ends_with(['.', ' ']) {
        return false;
    }
    if name.chars().any(|c| c < ' ' || FORBIDDEN.contains(&c)) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.as_bytes()[3].is_ascii_digit();
    !(DEVICES.contains(&stem.as_str()) || numbered)
}
