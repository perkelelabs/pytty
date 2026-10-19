//! Build script: embeds the application manifest, icon and version info into `kukka.exe`.
//!
//! The `.res` file is written directly in Rust (see `res.rs`) instead of compiling an `.rc`
//! script, so cross-compiling from macOS/Linux with `cargo xwin` needs no `rc.exe`/`llvm-rc`.
//! Both `link.exe` and `lld-link` accept `.res` files as plain linker inputs.

mod icon;
mod res;

use std::{env, fs, path::PathBuf};

const ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn main() {
    println!("cargo:rerun-if-changed=build");
    println!("cargo:rerun-if-changed=resources");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" {
        return;
    }
    if target_env != "msvc" {
        println!("cargo:warning=kukka-windows resources are only embedded for *-pc-windows-msvc");
        return;
    }

    let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let numeric = parse_version(&version);
    let manifest = fs::read_to_string("resources/kukka.manifest")
        .expect("read resources/kukka.manifest")
        .replace(
            "{version}",
            &format!("{}.{}.{}.0", numeric[0], numeric[1], numeric[2]),
        );

    let icons: Vec<(u32, Vec<u8>)> = ICON_SIZES
        .iter()
        .map(|&size| (size, icon::render_png(size)))
        .collect();

    let mut out = res::ResFile::new();
    out.add_icon_group(res::IDI_APP, &icons);
    out.add_manifest(manifest.as_bytes());
    out.add_version(&res::VersionInfo {
        version: numeric,
        version_string: &version,
        company: "kukka",
        description: "kukka terminal",
        product: "kukka",
        internal_name: "kukka",
        original_filename: "kukka.exe",
        copyright: "MIT License",
    });

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("kukka.res"), out.finish()).expect("write kukka.res");

    // Pass the file by bare name and let the linker find it via the search path: lld-link
    // would parse an absolute macOS path (`/Users/...`) as a `/option`.
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-arg-bins=kukka.res");
    // Our manifest is embedded as RT_MANIFEST #1; keep the linker from generating its own.
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
}

fn parse_version(version: &str) -> [u16; 4] {
    let mut parts = [0u16; 4];
    let core = version.split(['-', '+']).next().unwrap_or(version);
    for (slot, part) in parts.iter_mut().zip(core.split('.')) {
        *slot = part.parse().unwrap_or(0);
    }
    parts
}
