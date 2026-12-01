//! Gives the crate its version (src/rule.rs) from what git says about the source tree.

#[path = "src/rule.rs"]
mod rule;

use std::env;
use std::path::Path;
use std::process::Command;

/// The output of `git_describe` (scripts/ci/lib.sh), for a build that cannot ask git itself,
/// such as one in a container. Empty: the version is `dev`.
const DESCRIBE: &str = "KUKKA_GIT_DESCRIBE";

fn main() {
    println!("cargo:rerun-if-env-changed={DESCRIBE}");
    let release = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let describe = env::var(DESCRIBE)
        .ok()
        .or_else(|| ask_git(&release))
        .unwrap_or_default();
    println!(
        "cargo:rustc-env=KUKKA_VERSION={}",
        rule::version(&release, &describe)
    );
}

/// What git says about the source tree, the same as `git_describe`. `None` without git or
/// outside a git checkout.
fn ask_git(release: &str) -> Option<String> {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let root = Path::new(&manifest_dir).join("../..");
    // `--git-dir`: a source archive can be inside a git checkout of something else.
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&root)
            .arg("--git-dir=.git")
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        String::from_utf8(output.stdout).ok()
    };
    let describe = git(&[
        "describe",
        "--tags",
        "--always",
        "--long",
        "--dirty",
        "--abbrev=10",
        "--match",
        &format!("v{release}"),
    ])?;

    // A tracked file changes the `-dirty`; a commit, checkout or tag changes the rest.
    for file in git(&["ls-files", "-z"])?.split_terminator('\0') {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    for name in ["HEAD", "logs/HEAD", "packed-refs", "refs/tags"] {
        let path = root.join(git(&["rev-parse", "--git-path", name])?.trim_end());
        // Cargo runs the script each time when a path is not there.
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    Some(describe.trim_end().to_owned())
}
