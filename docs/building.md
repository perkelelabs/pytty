# Building

Prerequisites (macOS dev machine): Rust 1.99+, Zig 0.16 (for libghostty-vt), Xcode 26,
`cargo-xwin` and `cbindgen` (`cargo install cargo-xwin cbindgen`), Docker (colima) for Linux.

| Target | Command |
|---|---|
| Core, all crates | `cargo test` |
| Windows (from macOS) | `cargo xwin build --target x86_64-pc-windows-msvc -p kukka-windows` |
| Linux (Docker) | see `apps/linux/README` section below |
| macOS app | see `apps/macos` section below |

Sections below are filled in as each part lands.
