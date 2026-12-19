//! On macOS, builds the exec helper that gives a spawned program its PTY as controlling
//! terminal (see `helper/ctty_exec.c` and `src/unix.rs`).

fn main() {
    println!("cargo:rerun-if-changed=helper/ctty_exec.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = std::path::Path::new(&std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"))
        .join("pytty-ctty-exec");
    let status = cc::Build::new()
        .opt_level(2)
        .debug(false)
        .get_compiler()
        .to_command()
        .arg("helper/ctty_exec.c")
        .arg("-o")
        .arg(&out)
        .status()
        .expect("the C compiler runs");
    assert!(status.success(), "building helper/ctty_exec.c failed");
}
