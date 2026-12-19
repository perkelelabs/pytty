# Recipes for the Windows app (`just windows <recipe>`). They cross-build with cargo-xwin on
# macOS and Linux.

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

windows_target := "x86_64-pc-windows-msvc"

# Cross-build pytty.exe (release) with cargo-xwin; needs Zig 0.16 and cargo-xwin
build target=windows_target:
    CARGO_TARGET_DIR=target/windows cargo xwin build --release -p pytty-windows --target "$1"

# Type-check and lint the Windows app with cargo-xwin
clippy target=windows_target:
    CARGO_TARGET_DIR=target/windows cargo xwin clippy --locked -p pytty-windows --all-targets --target "$1"

# Run the platform-independent tests of the Windows app (its model modules) on this host
test:
    cargo test --locked -p pytty-windows

# Install the Rust part of the Windows cross toolchain: the MSVC target and cargo-xwin
setup target=windows_target:
    rustup target add "$1"
    cargo install --locked cargo-xwin
