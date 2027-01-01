# Building

Prerequisites (macOS dev machine): Rust 1.98+ (the `rust-version` in `Cargo.toml`), Zig 0.16
(for libghostty-vt), Xcode 26 with its license accepted (see [macOS app](#macos-app)),
`cargo-xwin` and `cbindgen` (`cargo install cargo-xwin cbindgen`), Docker (colima) for Linux.

Prerequisites (Linux dev machine): see [Linux dev machine](#linux-dev-machine) below. It
lists each package and tool, so one pass sets up a new host.

| Target | Command |
|---|---|
| Core, all crates | `cargo test` |
| Windows (from macOS or Linux) | `just windows` (see [Windows](#windows) below) |
| Linux (Docker) | `scripts/linux.sh build` (see [Linux](#linux-docker) below) |
| Without a window, with the web page (Docker) | `just web build` (see [web.md](web.md#on-a-server)) |
| macOS app | see `apps/macos` section below |

The `justfile` gives short names to the common commands: `just` lists them. For example
`just build` and `just test` build and test for the current host, `just linux deb`,
`just linux rpm` and `just linux flatpak` build an install-tested package into `dist/`
(`scripts/ci/linux.sh package`), and `just install` installs the app for daily use (macOS:
`apps/macos/scripts/install.sh`; Linux: the Flatpak, per user, then `just ext-install`,
then the check `just linux flatpak-check`, below). In WSL, `just windows install` installs the
Windows app in Windows (see [Install in Windows from WSL](#install-in-windows-from-wsl)).
`just install-fast` (Linux) installs as
`just install` does, but without the Flatpak lint and the install test, thus it is faster.
It also runs `just ext-install` and the check. On Linux, `just uninstall` removes pytty
(the Flatpak of the user and the `.deb`) and prints what it keeps: the config, the state,
the GNOME Shell extension and the GNOME custom shortcut. While pytty runs, or in a pane of pytty, it stops
with a warning, and `just uninstall force` goes on.
`just ext-install` installs or updates the GNOME Shell extension of pytty for the user
(`scripts/gnome-extension-install.sh`). It writes each file of
`apps/linux/gnome-shell-extension/` that is not the same as the installed file, as Install
in Preferences > Window does. After a write, it adds the UUID to `enabled-extensions` and
removes it from `disabled-extensions`, and tells you to log out and log in: GNOME Shell on
Wayland loads a new extension only at login. When all files are the same, it says that the
extension is up to date, does not change the lists, and still tells you to log out and log in
if GNOME Shell does not have the extension active. It first removes the extensions of an older
kukka/pytty (`terminal-extensions@kukka.dev`, `hotkey-window@kukka.dev`) with
`scripts/gnome-extension-uninstall.sh`. On a desktop that is
not GNOME, it does nothing.
`just ext-uninstall [uuid]` removes the GNOME Shell extension of pytty for the user
(`scripts/gnome-extension-uninstall.sh`): its UUID from `enabled-extensions` and
`disabled-extensions` of `org.gnome.shell`, then its directory. A run with nothing to remove
is no error. `just lint` runs the lint
workflow's checks and `just fmt-check` lists the files `cargo fmt` would change. Recipes run in
bash whatever your shell is. The `.deb` needs GTK 4.22 and libadwaita 1.9 (Ubuntu 26.04 or
later); on older distributions use the Flatpak, which brings them in the GNOME runtime.

The `justfile` has the recipes that are common to all platforms. The recipes of one platform
are in the module of that platform: `linux.just`, `macos.just` and `windows.just`. The name of
the module is the target, not the host: `just linux deb` also runs on macOS, in Docker.
A module without a recipe name runs its `build` recipe: `just windows` is `just windows build`.
To give it an argument, write the recipe name: `just windows build aarch64-pc-windows-msvc`.
`just --list linux` lists one module. On Linux, `just linux flatpak-status` shows the version
of the running pytty, and `just linux flatpak-info` shows the version, the Flatpak commit and
the date of the installed package. `just linux flatpak-check` prints the git commit of the
checkout (`HEAD`), then one line each for the installed package, the running app and the pty
daemon of the Flatpak. Each of these three lines starts with the Flatpak commit, which git
does not know. On GNOME, it also prints an `extension:` line that shows whether the installed
extension files match the checkout and whether GNOME Shell has the extension active. The
installed package and the app also show the git commit of their build (a release
shows its version, and a build with changes that are not committed ends in `-dirty`). The
newest commit is installed when the git commits of `HEAD` and `installed` are the same. An
app with a different commit than the installed package is an older build and needs a quit and
a new start. The daemon has no git commit. Its line tells if it runs the same file as the
installed one: many builds do not change the file, so a daemon with the Flatpak commit of an
older build can be up to date. At the start of the app, the app asks a daemon with a
different file to replace itself with the daemon of the installed build, and the daemon keeps
the programs (ADR 0023). A daemon older than protocol 1.7 cannot do this: only Quit and End
Programs replaces it, and that ends the programs of all panes. Most changes need only the new
start of the app. The check always exits with 0 when pytty is installed. The modules need just
1.42.0 or later.

Sections below are filled in as each part lands.

## Linux dev machine

These steps set up an Ubuntu 24.04 host or a later release. The Linux app, its tests, the
screenshots and the packages build in Docker ([Linux (Docker)](#linux-docker)), so the host
needs no GTK packages. The host toolchain is for `just lint`, `just windows` and `cargo`
commands on the core crates.

1. Install the system packages:

   ```sh
   sudo apt-get install -y --no-install-recommends \
       build-essential pkg-config git curl ca-certificates xz-utils perl \
       libfontconfig-dev shellcheck flatpak podman-docker
   ```

   | Package | Used by |
   |---|---|
   | `libfontconfig-dev`, `pkg-config` | `pytty-text` links fontconfig. Without them `just lint generated`, `just lint clippy` and each `cargo` build on the host stop in `yeslogic-fontconfig-sys` ("The system library `fontconfig` ... was not found"). |
   | `build-essential` | The C compiler and the linker that cargo uses. |
   | `curl`, `perl`, `xz-utils` | `scripts/ci/lib.sh` downloads tools with `curl` and checks them with `shasum`, which is in `perl`. The Zig archive is a `.tar.xz` file. |
   | `shellcheck` | `just lint workflows`. |
   | `flatpak` | `just install` and `just install-fast`, which install the Flatpak for the current user. |
   | `podman-docker` | The `docker` command that `scripts/linux.sh` calls. Docker Engine (`docker.io`) is an alternative. |

2. Install just with [Homebrew](https://brew.sh) (install Homebrew first if it is not there):

   ```sh
   brew install just
   ```

   Do not use the apt package: the modules of the `justfile` need just 1.42.0 or later, and apt
   of Ubuntu 24.04 has 1.21.0, which stops at the `justfile` with a parse error.

3. Install Rust with rustup. The version must be the `rust-version` in `Cargo.toml` or later:

   ```sh
   curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal \
       --default-toolchain stable --component clippy,rustfmt
   ```

4. Install Zig 0.16.0 from the ziglang.org archive (the build of libghostty-vt needs this
   version):

   ```sh
   arch=$(uname -m)
   curl -fsSL "https://ziglang.org/download/0.16.0/zig-${arch}-linux-0.16.0.tar.xz" \
       | sudo tar -xJ -C /opt
   sudo ln -sf "/opt/zig-${arch}-linux-0.16.0/zig" /usr/local/bin/zig
   ```

5. Install the Windows cross toolchain (the Rust MSVC target, the target
   `wasm32-unknown-unknown` for the web page, and `cargo-xwin`): `just windows setup`.

6. Do a check of the host: `just lint` and `just test`.

`just lint` downloads the pinned versions of actionlint and cbindgen into `target/ci-tools`
when they are not on `PATH`. No step installs them.

When a build on the host stops because a system library or a tool is missing, add the package
to the command and the table in step 1.

## Version

pytty shows one of these versions to people: in `pytty --version`, `pytty status`,
`pytty doctor`, the About dialog (macOS, Linux) and, for a Flatpak, `flatpak info`. The macOS
About panel leaves out the build number of `Info.plist` (the count of commits), which AppKit
would add in parentheses:

| Version | The build is from |
|---|---|
| `0.1.0` | the commit of the tag `v0.1.0`, without changes; `0.1.0` is the version of the workspace in `Cargo.toml` |
| `git-4ec246b4f4` | a different commit |
| `git-4ec246b4f4-dirty` | that commit with changes in tracked files |
| `dev` | a source tree that git does not know, or a container run that makes no package (`scripts/linux.sh test` or `screenshot`) |

`crates/pytty-version` makes the string (`src/rule.rs`). Its build script runs `git describe`
in the source tree. The container of a Linux package build cannot do that (the git data of a
worktree is not in it), so `scripts/linux.sh package` runs the same command
(`git_describe` in `scripts/ci/lib.sh`) on the host and gives the output to the build in
`PYTTY_GIT_DESCRIBE`. Set this variable to build from a source archive: for a release,
`PYTTY_GIT_DESCRIBE=v0.1.0-0-g<commit>`.

A change in a tracked file or a commit builds `pytty-version` and the crates that show the
version again (`pytty-ipc`, `pytty-cli`, `pytty-ffi`, the Linux and Windows apps). With
`PYTTY_GIT_DESCRIBE`, only a change of its value does that; `apps/macos/scripts/build-core.sh`
sets it for this reason.

Each Linux package, Windows package and macOS app bundle has a small TOML file `build-info`, which `scripts/build-info.sh` writes
from the built binary:

```toml
version = "0.1.0"                    # what `pytty --version` prints
describe = "v0.1.0-0-g4ec246b4f4"    # PYTTY_GIT_DESCRIBE, empty without it
build = "6f1c0a52"                   # random: no two packages have the same one
```

A running pytty reads the `build-info` of the installed build, not its own, to find out if a
newer build is installed (the notice "Relaunch to Update"). The file is at
`/usr/share/pytty/build-info` in the `.deb` and the `.rpm` (`docker/package.sh`), at
`/app/share/pytty/build-info` in the Flatpak (the manifest), at
`Contents/Resources/build-info` in `PyTTY.app` (`apps/macos/scripts/bundle.sh`), and next to
`pytty.exe` in the Windows packages (`apps/windows/packaging/stage.sh`). The Flatpak app reads the file of
the installed deployment on the host, through the link `active` next to its own deployment.
The install tests check that the file names the version of the installed binary. A build that
is not a package (a source tree, `scripts/linux.sh build`) has no `build-info`: it counts as a
development build with no version.

Programs and package formats compare versions, so they get the version of the workspace:
`TERM_PROGRAM_VERSION`, XTVERSION, `Info.plist`, the Windows version resource and
`DisplayVersion`, pytty-setup, the `.deb` and `.rpm` versions and the names of the package
files.

## Core crates

`pytty-pty`, `pytty-vt` and `pytty-core` build and test on every platform. The first build
of `pytty-vt` fetches the pinned Ghostty commit with git and builds libghostty-vt with Zig
(about a minute on macOS, ten in the Linux container under load). The Zig optimize mode
follows the cargo profile's opt-level, so dev builds get an optimized engine. Use your own
target dir per platform so builds do not invalidate each other.

The built library is cached per user, outside the target dirs, so a new worktree, profile,
target dir or `cargo clean` copies it in about a second instead of building it again
(measured: 45 s cold, 1.2 s from the cache on macOS; 53 s and 1.4 s for the Windows cross
build; 11 min and 7 s in the Linux container). The cache is `$PYTTY_GHOSTTY_CACHE`, else
`~/Library/Caches/pytty/ghostty` (macOS), `%LOCALAPPDATA%\pytty\ghostty` (Windows) or
`$XDG_CACHE_HOME/pytty/ghostty` / `~/.cache/pytty/ghostty`; the Linux container keeps it in
the volume `pytty-ghostty-cache`, shared by all its target volumes. An entry is keyed by
everything that changes the library: the Ghostty pin, the patches, the build script, the
target, host, link mode and zig build arguments (optimize mode, CPU), `zig env` (Zig's
version, the native OS and libc versions it detects and the environment it reads), the
deployment target and SDK variables and, for MSVC cross builds, the libc file and
cargo-xwin's package list. A miss builds into the target dir as before and publishes the
result with a rename; builds of the same entry in other worktrees wait for it on a lock file.
`PYTTY_GHOSTTY_CACHE=off` builds without the cache, and so does `GHOSTTY_SOURCE_DIR`. The
cache only grows by one entry per new key (13 MB each); delete it any time.

| Task | Command |
|---|---|
| Test (macOS) | `CARGO_TARGET_DIR=target/core cargo test -p pytty-pty -p pytty-vt -p pytty-core` |
| Lint (macOS) | `CARGO_TARGET_DIR=target/core cargo clippy -p pytty-pty -p pytty-vt -p pytty-core --all-targets` |
| Windows check, lint and build | `CARGO_TARGET_DIR=target/core-win cargo xwin clippy -p pytty-pty -p pytty-vt -p pytty-core --all-targets --target x86_64-pc-windows-msvc` (then `build --tests`) |
| Windows engine tests under Wine | `WINEPREFIX=/tmp/pytty-wine "$HOME/Library/Application Support/com.isaacmarovitz.Whisky/Libraries/Wine/bin/wine64" target/core-win/x86_64-pc-windows-msvc/debug/deps/vt-<hash>.exe` (also `pytty_vt-<hash>.exe`, `session-<hash>.exe`) |
| Linux test and lint | `scripts/linux.sh cargo test -p pytty-pty -p pytty-vt -p pytty-core` |
| Test the connection to `tyttyy` | `PYTTY_TYTTYY=<tyttyy 1.3> PYTTY_TYTTYY_OLD=<tyttyy 1.2> cargo test -p pytty-pty --test tyttyy_listen` and `PYTTY_TYTTYY=<tyttyy> cargo test -p pytty-core --test tyttyy`. Without the variables these tests do nothing. In the container of `scripts/linux.sh`, give them with `cargo --config 'env.PYTTY_TYTTYY="/src/..."'` |

The headless harness (`crates/pytty-core/tests/session.rs`) spawns real `/bin/sh` processes on
a PTY, or `cmd.exe` through ConPTY on Windows, and waits on the session's wakeup callback, never
sleeping; the whole core suite runs in well under a second after the build. The bracketed
paste, mouse report and alternate screen tests are Unix only (cmd.exe cannot set those
modes). Under Wine the ConPTY tests detect it and pass without running.

Windows MSVC cross builds need nothing extra: the vendored `third_party/libghostty-vt-sys`
build script points Zig at the MSVC CRT and Windows SDK that `cargo xwin` downloads (found
through the `/imsvc` paths in `CFLAGS_<target>`, else cargo-xwin's cache directory; override
with `GHOSTTY_MSVC_SYSROOT`, a directory with cargo-xwin's `crt/` and `sdk/` layout). Ghostty's
own build cannot cross-compile msvc; `patches/0001-msvc-cross-libc.patch` makes it apply that
libc file to msvc compile steps only. Every `*-windows-msvc` build, native ones on Windows CI
included, passes `-Dtarget=<arch>-windows-msvc` to Zig, whose own default on Windows is the
GNU ABI. Wine runs the engine tests but not ConPTY or the config
watcher (Wine gives ConPTY clients no console handles and reports no directory changes on
macOS), so PTY runtime tests need real Windows.

To bump the engine: pick a libghostty-rs commit, set its Ghostty commit as `GHOSTTY_COMMIT` in
`third_party/libghostty-vt-sys/build.rs`, copy its `src/bindings.rs`, check the patches still
apply, bump the `rev` in `crates/pytty-vt/Cargo.toml`, and regenerate
`crates/pytty-vt/src/keycode.rs` with `crates/pytty-vt/tools/gen_keycodes.py`.

## Renderer

`pytty-text` and `pytty-render` (design: [rendering.md](rendering.md)). Use their own target
dir. Tests render offscreen on whatever GPU is there (Metal, lavapipe in Docker) and finish
in about a second after the build.

| Task | Command |
|---|---|
| Test (macOS) | `CARGO_TARGET_DIR=target/render cargo test -p pytty-text -p pytty-render` |
| Lint (macOS) | `CARGO_TARGET_DIR=target/render cargo clippy -p pytty-text -p pytty-render --all-targets` |
| Update macOS goldens after an intended visual change | `PYTTY_UPDATE_GOLDENS=1 CARGO_TARGET_DIR=target/render cargo test -p pytty-render --test golden` |
| Render a sample frame to PNG | `CARGO_TARGET_DIR=target/render cargo run -p pytty-render --example frame_png -- out.png [--scene NAME] [--test-font] [--font FAMILY] [--scale 2]` |
| Frame timings (200x60 cells: new content in every row, scrolling, one row, cursor; CPU time and heap allocations per frame) | `CARGO_TARGET_DIR=target/render cargo run --release -p pytty-render --example frame_png -- /tmp/busy.png --scene busy --bench 300` |
| Startup: font discovery, `Renderer::new` and first frame of two panes, with and without `warm_up` (fresh process each run; macOS draws into windowless `CAMetalLayer`s, no window) | `CARGO_TARGET_DIR=target/render cargo run --release -p pytty-render --example startup [-- --warm-up]` |
| Live resize cost, 2560x1440 to 5120x2880 px in 120 steps (no window; `--offscreen` for the GPU time per frame) | `CARGO_TARGET_DIR=target/render cargo run --release -p pytty-render --example resize_bench [-- --transaction \| --offscreen]` |
| Regenerate the Nerd Font icon rules and the built-in Symbols Nerd Font after a Nerd Fonts release (bump `VERSION`; downloads to `target/nerd-fonts`; check [licenses.md](licenses.md)) | `uv run crates/pytty-text/scripts/nerd_fonts.py` |
| macOS: pytty's text weight against CoreText as Terminal.app draws it | `CARGO_TARGET_DIR=target/render cargo run --release -p pytty-render --example text_parity -- /tmp/parity.png` |
| macOS window: render time, present latency, live-resize gaps (opens a window that never takes focus, about 15 s: a GUI run, so in the Tart VM, `apps/macos/scripts/vm.sh`) | `CARGO_TARGET_DIR=target/render cargo run --release -p pytty-render --example window_bench [render|resize|panes|latency]` |
| Windows type check + lint | `CARGO_TARGET_DIR=target/render-win cargo xwin clippy -p pytty-text -p pytty-render --all-targets --target x86_64-pc-windows-msvc` |
| Linux test + lint (Docker, includes dmabuf export) | `scripts/linux.sh cargo test -p pytty-text -p pytty-render --target-dir /target/render` (and `cargo clippy ... --all-targets`) |
| Update Windows goldens (no local Windows GPU: CI renders them) | download the `golden-diffs-x86_64-pc-windows-msvc` artifact of a run, check the `.diff.png`s, then copy each `<case>.actual.png` to `crates/pytty-render/tests/golden/windows/<case>.png` |
| Update Linux goldens | the test command above with `--config 'env.PYTTY_UPDATE_GOLDENS="1"'` (changes cargo's environment, so it rebuilds once) |

Goldens are in `crates/pytty-render/tests/golden/<platform>/`; failures write
`*.actual.png` and `*.diff.png` to the target dir and print the path. `frame_png` scenes:
showcase (default), text, wide, presentation, preedit, box, decoration, cursor, overlay,
contrast, badge, flash, cursor_guide, background, transparent, image, image_layers,
image_kitty, icons, parity, busy.

## Windows

Built and type-checked from macOS or Linux with `cargo-xwin` (downloads the MSVC CRT and
Windows SDK on first use, then links with `lld-link`). Use a separate target dir so Windows
builds do not invalidate the host build cache. Use cargo-xwin 0.23.1 or later: 0.23.0 cannot
find the headers of Windows SDK 10.0.26100 and stops with "Failed to setup MSVC CRT". A Linux
host needs no clang or LLVM packages: Zig builds the C code of libghostty-vt. Install Zig 0.16
from the ziglang.org tarball, as `scripts/vm/linux-provision.sh` does.

| Task | Command |
|---|---|
| Set up the cross toolchain (Rust MSVC and wasm targets, latest cargo-xwin; Zig separately) | `just windows setup` |
| Installer, in WSL (`dist/pytty-setup-<version>-x64.exe`) | `just windows package` |
| Build and install in Windows, in WSL (see [below](#install-in-windows-from-wsl)) | `just windows install` |
| Release build (`target/windows/x86_64-pc-windows-msvc/release/pytty.exe`) | `just windows` |
| Type check + lints | `just windows clippy` (`CARGO_TARGET_DIR=target/windows cargo xwin clippy --locked -p pytty-windows --all-targets --target x86_64-pc-windows-msvc`) |
| Build `pytty.exe` (debug: console subsystem, logs on stderr) | `CARGO_TARGET_DIR=target/windows cargo xwin build --target x86_64-pc-windows-msvc -p pytty-windows` |
| Release (GUI subsystem) | add `--release` |
| Windows on ARM | `--target aarch64-pc-windows-msvc` |
| Platform-independent tests (any host) | `just windows test` (`cargo test --locked -p pytty-windows`) |
| Scripted self-test on Windows (see [windows.md](windows.md#scripted-self-test-and-ci)) | `` $env:PYTTY_DEBUG_SCRIPT = "type echo ('ku' + 'kka')\n`nexpect pytty`nshot pytty.png`nquit"; target\windows\x86_64-pc-windows-msvc\debug\pytty.exe `` (typed text must not contain the expected output) |
| Sideloaded ConPTY next to the exe (pinned NuGet package) | `apps/windows/scripts/fetch-conpty.sh [triple] [profile]` |
| Installer and zip (on Windows, after a release build and `fetch-conpty.sh <triple> release`, see [windows.md](windows.md#packaging)) | `apps/windows/packaging/package.ps1 -Target x86_64-pc-windows-msvc` |
| Install, self-test, upgrade and uninstall it (on Windows) | `apps/windows/packaging/test-install.ps1 -Setup dist\pytty-setup-<version>-x64.exe -Out install-test` |
| Relaunch to Update with a real pytty (in WSL, opens windows, see [windows.md](windows.md#relaunch-to-update)) | `just windows test-relaunch` |
| Installer logic tests (any host, on Windows also the swap with running programs) | `cargo test -p pytty-setup` |
| Installer from macOS (stage the files that `apps/windows/packaging/stage.sh` lists, without `build-info`, and the payload-less build as `pytty-setup.exe`) | `PYTTY_SETUP_STAGE=<stage> CARGO_TARGET_DIR=target/windows cargo xwin build --release -p pytty-setup --target x86_64-pc-windows-msvc` |
| Wine smoke run (starts without GPU, logs the pane screen, exits 0 after 4 s) | `PYTTY_SMOKE_EXIT_MS=4000 WINEPREFIX=/tmp/pytty-wine "$HOME/Library/Application Support/com.isaacmarovitz.Whisky/Libraries/Wine/bin/wine64" target/windows/x86_64-pc-windows-msvc/debug/pytty.exe` |

Output: `target/windows/<target>/<profile>/pytty.exe` (and `pytty-console.exe`, the console CLI
packaged as `bin\pytty.exe`). Icon, version info and the application
manifest are embedded by the build script without `rc.exe`/`llvm-rc`. On non-Windows hosts the
crate builds as a stub binary so `cargo build --workspace` keeps working. Logs go to
`OutputDebugString` (DebugView) and, in debug builds or while a `PYTTY_DEBUG_SCRIPT` runs, stderr. Design notes: [windows.md](windows.md).

### Install in Windows from WSL

`just windows install` builds pytty in WSL and installs it in the Windows that WSL runs on, for
the current Windows user. It works while pytty runs, also in a pane of pytty. The running pytty
continues with the old version and shows the row "Relaunch to Update" in about a minute
([windows.md](windows.md#relaunch-to-update)). Its button starts the new version with the same
windows and tabs. A pytty from before this function does not show the row: quit it and start it
again. Each of the two ends the programs in the panes. Each part also runs alone:

1. `just windows package` (`apps/windows/packaging/package.sh`) makes
   `dist/pytty-setup-<version>-<arch>.exe`. It stops when a tool is missing and names the
   command that installs it. It installs no tool. It makes no zip and signs nothing.
2. `apps/windows/scripts/install.sh` copies the installer to a new folder in the `%TEMP%` of
   Windows, runs it with `--quiet --replace-running`, removes the folder, and compares the
   version of the installed `bin\pytty.exe` with the build. It also tells if an old pytty still
   runs.

When a step fails, the command says what to do. For a failure of the installer, it also prints
the end of the log, and its exit code is the one of `pytty-setup`
([windows.md](windows.md#packaging)). The installed version stays as it was. The usual cause is a
terminal whose working directory is the install folder, or a program that has a file there open:
close it and run the command again.

The two commands work only in WSL. `build-info` has the version that `pytty-console.exe`
prints, and macOS cannot run that program. An x64 computer cannot run the arm64 build, so it
cannot make the arm64 package.

Time of each step, measured on 2027-01-01 in WSL 2 with 7 cargo jobs:

| Step | New version | No change |
|---|---|---|
| App | 125 s | 1 to 2 s |
| ConPTY (in the cache) | 1 s | 1 s |
| Web page | 50 s | 22 to 56 s |
| Files of the package | 4 s | 1 to 3 s |
| `pytty-setup` without the files (the uninstaller) | 24 s | 8 to 11 s |
| `pytty-setup` with the files (zstd level 19) | 132 s | 56 to 85 s |
| Install | 13 s | 13 s |

"New version" is the first build with a different `git describe` output, such as after a
commit, with the dependencies in the cache. The two web page builds found their crates in the
cache. The first build of the app with an empty cache took 8 min 15 s. A run with no change
still takes 2 min to 2 min 20 s: each run compresses the page again, and `build-info` is
different in each package, so the installer is packed again.

## macOS app

Needs Xcode 26 (Swift 6.2+). Everything runs from the CLI; no Xcode project. Accept the
Xcode license once (`sudo xcodebuild -license accept`): until then every Xcode tool exits
with status 69. The Command Line Tools alone cannot build the app (`xcodebuild
-create-xcframework` and the SwiftUI macro plugin need Xcode), so when `xcode-select -p`
shows them, every recipe that builds the app fails: `just build`, `just test`, also
`just macos bench` and `just macos bench-vtebench`, and `apps/macos/scripts/vm.sh` without
`--no-build` (they run `apps/macos/scripts/bundle.sh`). Select Xcode once
(`sudo xcode-select -s /Applications/Xcode.app`) or set
`DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` for the command.

| Task | Command |
|---|---|
| Debug app, native arch (about 2 s incremental) | `apps/macos/scripts/bundle.sh` |
| Release app, universal arm64 + x86_64 | `apps/macos/scripts/bundle.sh release` |
| Install into /Applications for daily use: release speed, native arch, cargo profile `local` (parallel codegen, no LTO, incremental; about 1 min after a change, the first build about 7 min). A running PyTTY keeps the old build until restarted | `apps/macos/scripts/install.sh [--no-build]` |
| Release disk image (`target/macos/dmg/PyTTY-<version>.dmg`: the app, an /Applications link, Licenses.md; about 3 min) | `apps/macos/scripts/dmg.sh [--no-build]` |
| Core only: `PyTTYCore.xcframework` + `pytty.h` | `apps/macos/scripts/build-core.sh [release]` |
| Model unit tests (needs the xcframework once) | `swift test --package-path apps/macos` |
| FFI unit tests | `CARGO_TARGET_DIR=target/macos cargo test -p pytty-ffi` |
| Run | `open target/macos/app/debug/PyTTY.app` |
| Scripted smoke test + screenshots, in the Tart VM (all GUI runs go there, see [macos.md](macos.md#gui-runs-in-the-vm)) | `apps/macos/scripts/vm.sh smoke steps.txt`, see [macos.md](macos.md#verifying-debug-builds) |
| macOS input latency, keypress to presented frame, idle and busy, wake draw off and on (bench build) | `apps/macos/scripts/vm.sh latency [samples]` |
| macOS behaviour checks with assertions (Ctrl-C interrupts the foreground program, ...) | `apps/macos/scripts/vm.sh checks` |
| Some of them: checks or groups by name (`--list` names them, without the VM) | `apps/macos/scripts/vm.sh checks ctrl-c problems` |
| Performance benchmark (bench build, no focus; VM numbers are relative only) | `just macos bench` (`apps/macos/scripts/vm.sh bench`), see [performance.md](performance.md) |
| Only vtebench, phase V of the benchmark | `just macos bench-vtebench` |

The GUI scripts (`smoke.sh`, `checks.sh`, `bench.sh`, `latency.sh`) refuse to run on the
host: `vm.sh <name>` runs them in the headless VM and copies the results to
`target/macos/vm/<time>-<name>/`. `PYTTY_ALLOW_HOST_GUI=1` runs them on the host, only with
the user's OK.

`bundle.sh` runs `build-core.sh` first: cargo builds `pytty-ffi` into `target/macos`, then
cbindgen regenerates `crates/pytty-ffi/include/pytty.h`. The first release build cross-builds
libghostty-vt with Zig for x86_64 and takes a few minutes, once per user (see the cache in
[Core crates](#core-crates)); after that builds are incremental.
`PYTTY_SKIP_CORE=1` reuses the existing xcframework (when the Rust crates are mid-change).
`PYTTY_SWIFT_WARNINGS_AS_ERRORS=1` makes a warning of the Swift build an error; the CI build
(`scripts/ci/macos.sh build`) sets it, so keep `just build` free of Swift warnings.
Output goes to `target/macos/app/<config>/PyTTY.app` (override with `PYTTY_APP_DIR`). The
bundle is signed ad-hoc with the hardened runtime and `Resources/PyTTY.entitlements`; set
`PYTTY_SIGN_IDENTITY` to a Developer ID identity for distribution. `Resources/AppIcon.icns`
is regenerated by `scripts/make-icon.swift` only if missing. Design notes: [macos.md](macos.md).

## iPhone app

`just ios guest`, `just ios build` and `just ios install`: see [ios.md](ios.md#build).

## Linux (Docker)

Everything Linux runs in Docker image `pytty-linux:dev` built from `docker/linux.Dockerfile`
(`fedora:44`: GTK 4.22, libadwaita 1.9, Rust stable via rustup, Zig 0.16.0, lavapipe Vulkan,
Mesa EGL, weston). `scripts/linux.sh` rebuilds the image when the Dockerfile changes (cached
otherwise), bind-mounts the repo at `/src` and keeps the cargo registry, target dir
(`/target`), Zig cache and built libghostty-vt in named volumes `pytty-*`, so builds are incremental and nothing is
written to the macOS bind mount except `build/linux/*.png`. Containers get `/dev/udmabuf` and
`/dev/dma_heap/system` (present in the colima VM) so lavapipe can export dmabufs;
`PYTTY_NO_DMABUF=1` drops them and the app falls back to offscreen rendering. `PYTTY_GPU=1`
gives the container `/dev/dri` of a Linux host, and the headless session then keeps the
Vulkan driver of that GPU instead of lavapipe. Use it to examine the dmabuf path on a real
GPU; the screenshots can differ from the lavapipe ones. Containers run with
`--ulimit core=0`, so a crash never drops a core file into the repo.
With `PYTTY_LINUX_PREBUILT=1`, `scripts/linux.sh` and `scripts/gnome46.sh` build no image:
they use the images that are there (CI pulls the build image from GHCR). Only
`pytty-linux-gnome:dev` is built also then, on top of `pytty-linux:dev`.

Every git worktree mounts at `/src` and uses the same target volume. When two worktrees build
at the same time, give each one its own volume, or cargo can use a binary of the other
worktree: `PYTTY_TARGET_VOLUME=pytty-target-mybranch just test`. The first build in a new
volume is a full build. Remove the volume with `docker volume rm` when the branch is merged.
For `just linux flatpak`, `PYTTY_FLATPAK_VOLUME` and `PYTTY_FLATPAK_SYSTEM_VOLUME` do the same
for the volumes `pytty-flatpak` and `pytty-flatpak-system`.

Behind a TLS-inspecting proxy, the containers do not trust the certificate of the proxy, and
dnf, apt and curl stop with a certificate error. Set `SSL_CERT_FILE` to a PEM file with the
certificates to trust, for example `export SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt`
(the CA bundle of a Debian or Ubuntu host that trusts the proxy). The scripts then add these
certificates to the system trust store of a copy of each base image
(`docker/extra-ca.Dockerfile`, local tags `pytty-base:<name>-<tag>`), and build the images
and run the package install tests on these copies. Without the variable, the scripts use the
base images as they are. The Dockerfiles give the full names of the base images
(`docker.io/library/fedora:44`), because Podman can resolve a short name such as `fedora:44`
to a registry other than Docker Hub.

| Task | Command |
|---|---|
| Build the Linux app | `scripts/linux.sh build` |
| Tests (whole workspace on Linux) + desktop file check | `scripts/linux.sh test` |
| Tests as a user that is not root (the container runs as root) | `just linux test-as-user [cargo args]`; without arguments `-p pytty-core --test restore`. Shows each test's output (`--show-output`) |
| Headless screenshots | `scripts/linux.sh screenshot [name] [script] [light\|dark]` -> `build/linux/<name>*.png`; presets in `apps/linux/screenshots/` (`tour` is the acceptance run) |
| Debug log of the app (stderr, [linux.md](linux.md#debug-log)) | `PYTTY_LOG=debug scripts/linux.sh screenshot tour` |
| Headless screenshots on the GPU of a Linux host | `PYTTY_GPU=1 scripts/linux.sh screenshot tour` |
| Any cargo command | `scripts/linux.sh cargo clippy -p pytty-linux --all-targets` |
| Shell in the container | `scripts/linux.sh shell` |
| Native packages (+ install test) | `scripts/linux.sh package [rpm\|deb\|flatpak]` -> `build/linux/packages/` |
| Regenerate the Flatpak's offline sources | `scripts/linux.sh flatpak-sources` |

The cargo binary is `pytty-linux` (so it does not collide with `pytty-windows`' `pytty` in
workspace builds); install it as `pytty` together with `apps/linux/data/com.perkelelabs.PyTTY.desktop`
and `apps/linux/data/icons/hicolor/scalable/apps/com.perkelelabs.PyTTY.svg`. On macOS,
`cargo build --workspace` compiles only the platform-independent parts of `pytty-linux`
(`cargo test -p pytty-linux` runs its quoting tests natively). Design notes:
[linux.md](linux.md).

### Linux packages

`scripts/linux.sh package` builds a stripped release binary and packages it; without an
argument it makes the `.rpm` and the `.deb`:

| Kind | Built in | Tool | Install test |
|---|---|---|---|
| `rpm` | `pytty-linux:dev` (Fedora 44) | `cargo-generate-rpm` 0.21; requires found by `find-requires` | clean `fedora:44`: `dnf install`, run `/usr/bin/pytty` headless, `build/linux/package-rpm.png` |
| `deb` | `pytty-linux-deb:dev` (`docker/linux-deb.Dockerfile`, Ubuntu 26.04, own target volume) | `cargo-deb` 3.8; depends from `dpkg-shlibdeps` | clean `ubuntu:26.04`: `apt install`, `build/linux/package-deb.png` |
| `flatpak` | `pytty-linux:dev`, privileged (bubblewrap); runtimes and build state in volumes `pytty-flatpak-system`, `pytty-flatpak` | `flatpak-builder` (GNOME 51 runtime, Flathub `rust-stable`, offline sources refreshed first), `flatpak-builder-lint` (it shows only new findings, see [Before publishing](linux.md#before-publishing)) | install the bundle, run it headless: the shell must run on the host (`package-flatpak-host-shell.png`) and quitting must name the host's `sleep` (`package-flatpak.png`); the app's output goes to `package-flatpak.log`, and the build shows its end only if the test fails |

The rpm and the deb install `/usr/libexec/tyttyy`, and the Flatpak installs a static musl
`/app/libexec/tyttyy`, which keeps the programs of the panes
([architecture](architecture.md#the-pty-daemon)). `scripts/tyttyy.sh` pins the commit of
https://github.com/perkelelabs/tyttyy and builds it with the `Cargo.lock` of that commit. The
Flatpak manifest (`apps/linux/flatpak/com.perkelelabs.PyTTY.yml`) pins the same commit and
`docker/flatpak-sources.sh` checks that they match and generates `tyttyy-cargo-sources.json`.
To take a newer commit, update `commit` in `scripts/tyttyy.sh` and
`apps/linux/flatpak/com.perkelelabs.PyTTY.yml`, then build the packages: the install tests run
with it. `scripts/linux.sh headless` puts it in `libexec/`. The install tests check that a
program outlives a quit in this `tyttyy`, that a program started in `pytty-ptyd` moves to
`tyttyy`, and that a running Flatpak holder survives removal of its old deployment. The macOS
app does not bundle `tyttyy` yet ([linux.md](linux.md#tyttyy-in-the-packages)).

`scripts/ci/linux.sh package` writes the release files to `dist/`:
`pytty-<version>-fedora44-x86_64.rpm`, `pytty-<version>-ubuntu26.04-x86_64.deb`, and
`pytty-<version>-x86_64.flatpak`.

Every package installs `/usr/bin/pytty`, `com.perkelelabs.PyTTY.desktop` (D-Bus activatable, with
New Window and Toggle Quick Terminal actions), the D-Bus service
`com.perkelelabs.PyTTY.service`, the AppStream metainfo, hicolor icons (PNGs rendered from the
SVG by the package step, plus scalable and symbolic SVGs), `LICENSE` (rpm:
`/usr/share/licenses/pytty/`, deb: `/usr/share/doc/pytty/copyright`) and the third-party
notices in `docs/licenses.md`. Shell-integration scripts are compiled into the binary. The
desktop file and metainfo are validated (`desktop-file-validate`, `appstreamcli validate`)
on every package build. `PYTTY_NO_PACKAGE_TEST=1` skips the install tests.
`PYTTY_NO_FLATPAK_LINT=1` skips the `flatpak-builder-lint` runs of the Flatpak build.
`just install-fast` sets the two variables. Packaging
metadata lives in `apps/linux/Cargo.toml`, the Flatpak manifest and its generated
`cargo-sources.json`, `tyttyy-cargo-sources.json` and `zig-packages.json` in `apps/linux/flatpak/`.

