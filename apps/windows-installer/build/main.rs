//! Build script: the payload, and the exe's resources.
//!
//! Payload: with `PYTTY_SETUP_STAGE=<dir>` (packaging sets it) every file below that folder
//! goes into `$OUT_DIR/payload.bin` (layout: `src/payload/format.rs`), which the binary
//! embeds. Without it the payload is empty: that build only uninstalls, and it is the
//! `pytty-setup.exe` the stage itself carries (see `apps/windows/packaging/package.ps1`).
//!
//! Resources, for MSVC targets: pytty's icon (rendered by the app's own `build/icon.rs`),
//! version info, and the manifest. The manifest's `asInvoker` matters: without it Windows'
//! installer detection would ask for elevation because the name contains "setup".

// The reader-side items (HASH_LEN) are unused here.
#[allow(dead_code)]
#[path = "../src/payload/format.rs"]
mod format;
#[path = "../../windows/build/icon.rs"]
mod icon;
#[path = "../src/payload/pack.rs"]
mod pack;
#[path = "../../windows/build/res.rs"]
mod res;

use std::path::{Path, PathBuf};
use std::{env, fs};

/// The app's icon sizes (apps/windows/build/main.rs), so Explorer and the dialogs scale it well.
const ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn main() {
    for path in [
        "build",
        "resources",
        "src/payload/format.rs",
        "src/payload/pack.rs",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-changed=../windows/build/icon.rs");
    println!("cargo:rerun-if-changed=../windows/build/res.rs");
    println!("cargo:rerun-if-env-changed=PYTTY_SETUP_STAGE");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let files = match env::var_os("PYTTY_SETUP_STAGE").filter(|dir| !dir.is_empty()) {
        Some(stage) => stage_files(Path::new(&stage)),
        None => Vec::new(),
    };
    let payload = pack::pack(&files, pack::LEVEL).unwrap_or_else(|err| panic!("payload: {err}"));
    fs::write(out_dir.join("payload.bin"), payload).expect("write payload.bin");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        resources(&out_dir);
    }
}

/// Every file below `stage`, as (payload path, contents), sorted by path.
fn stage_files(stage: &Path) -> Vec<(String, Vec<u8>)> {
    println!("cargo:rerun-if-changed={}", stage.display());
    let mut files = Vec::new();
    collect(stage, "", &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for required in format::REQUIRED {
        assert!(
            files.iter().any(|(path, _)| path == required),
            "PYTTY_SETUP_STAGE={} has no {required}",
            stage.display()
        );
    }
    files
}

fn collect(dir: &Path, prefix: &str, files: &mut Vec<(String, Vec<u8>)>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|err| panic!("{}: {err}", dir.display()));
    for entry in entries {
        let entry = entry.expect("read stage entry");
        let name = entry
            .file_name()
            .into_string()
            .expect("stage file names are UTF-8");
        let path = format!("{prefix}{name}");
        if entry.file_type().expect("stage entry type").is_dir() {
            collect(&entry.path(), &format!("{path}/"), files);
        } else {
            println!("cargo:rerun-if-changed={}", entry.path().display());
            files.push((path, fs::read(entry.path()).expect("read stage file")));
        }
    }
}

fn resources(out_dir: &Path) {
    let part = |name: &str| -> u16 {
        env::var(name)
            .expect(name)
            .parse()
            .expect("numeric version part")
    };
    let numeric = [
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH"),
        0,
    ];
    let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let manifest = fs::read_to_string("resources/pytty-setup.manifest")
        .expect("read resources/pytty-setup.manifest")
        .replace(
            "{version}",
            &format!("{}.{}.{}.0", numeric[0], numeric[1], numeric[2]),
        );
    let icons: Vec<(u32, Vec<u8>)> = ICON_SIZES
        .iter()
        .map(|&size| (size, icon::render_png(size)))
        .collect();

    let mut res = res::ResFile::new();
    res.add_icon_group(res::IDI_APP, &icons);
    res.add_manifest(manifest.as_bytes());
    res.add_version(&res::VersionInfo {
        version: numeric,
        version_string: &version,
        company: "Perkele Labs",
        description: "PyTTY Setup",
        product: "PyTTY",
        internal_name: "pytty-setup",
        original_filename: "pytty-setup.exe",
        copyright: "Copyright (c) 2026 Perkele Labs (GPL-2.0-or-later)",
    });
    fs::write(out_dir.join("pytty-setup.res"), res.finish()).expect("write pytty-setup.res");
    // By bare name through the search path: lld-link would read an absolute macOS path
    // (`/Users/...`) as an option.
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-arg-bins=pytty-setup.res");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
}
