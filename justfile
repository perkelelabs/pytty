# Entry points for the build, test and package scripts (docs/building.md).
# `just` lists the recipes. Linux work runs in Docker (scripts/linux.sh).

# Recipes run in bash whatever the caller's shell is (zsh does not split unquoted words), and
# get their arguments unchanged as "$@".
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

windows_target := "x86_64-pc-windows-msvc"

[private]
default:
    @just --list

# Build the app for this host (macOS: debug Kukka.app; Linux: kukka-linux in Docker)
[macos]
build:
    apps/macos/scripts/bundle.sh

# Build the app for this host (macOS: debug Kukka.app; Linux: kukka-linux in Docker)
[linux]
build:
    scripts/linux.sh build

# Install the Rust part of the Windows cross toolchain: the MSVC target and cargo-xwin
windows-setup target=windows_target:
    rustup target add "$1"
    cargo install --locked cargo-xwin

# Cross-build kukka.exe (release) with cargo-xwin; needs Zig 0.16 and cargo-xwin
windows target=windows_target:
    CARGO_TARGET_DIR=target/windows cargo xwin build --release -p kukka-windows --target "$1"

# Type-check and lint the Windows app with cargo-xwin
windows-clippy target=windows_target:
    CARGO_TARGET_DIR=target/windows cargo xwin clippy --locked -p kukka-windows --all-targets --target "$1"

# Run the tests of this host (macOS: cargo + swift test; Linux: workspace in Docker)
[macos]
test:
    scripts/ci/macos.sh test

# Run the tests of this host (macOS: cargo + swift test; Linux: workspace in Docker)
[linux]
test:
    scripts/ci/linux.sh test

# Compare the renderer against the golden images of this host
[macos]
goldens:
    scripts/ci/macos.sh goldens

# Compare the renderer against the golden images of this host
[linux]
goldens:
    scripts/ci/linux.sh goldens

# Run the lint checks of the lint workflow: workflows, fmt, generated, clippy
lint *checks:
    scripts/ci/lint.sh "$@"

# Format the Rust sources
fmt:
    cargo fmt --all

# List the Rust files that `cargo fmt` would change (the lint workflow fails on any)
fmt-check:
    cargo fmt --all --check -- --files-with-diff

# Headless Linux screenshot of a preset in apps/linux/screenshots -> build/linux/
screenshot name="tour":
    scripts/linux.sh screenshot "$1"

# Headless Linux screenshot of a preset against GNOME Shell 46 of Ubuntu 24.04 -> build/linux/
screenshot-gnome46 name:
    scripts/gnome46.sh "$1"

# Build the .deb (Ubuntu 26.04, GTK 4.22) and install-test it -> dist/
deb:
    scripts/ci/linux.sh package deb

# Build the .rpm (Fedora 44) and install-test it -> dist/
rpm:
    scripts/ci/linux.sh package rpm

# Build the Flatpak bundle (GNOME 51 runtime) and install-test it -> dist/
flatpak:
    scripts/ci/linux.sh package flatpak

# Build all Linux packages -> dist/
packages: deb rpm flatpak

# Build the release disk image -> dist/
[macos]
dmg:
    scripts/ci/macos.sh dmg

# Install for daily use (macOS: /Applications; Linux: the Flatpak from dist/, per user)
[macos]
install:
    apps/macos/scripts/install.sh

# Install for daily use (macOS: /Applications; Linux: the Flatpak from dist/, per user)
[linux]
install: flatpak install-flatpak

# Install dist/'s Flatpak bundle for this user, runtime from Flathub
[linux]
install-flatpak:
    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak install --user -y --reinstall --bundle "$(ls -t dist/kukka-*.flatpak | head -1)"

# Install dist/'s .deb with apt; needs GTK 4.22 (Ubuntu 26.04 or later)
[linux]
install-deb:
    sudo apt-get install -y "./$(ls -t dist/kukka_*.deb | head -1)"

# Remove kukka from this machine (the Flatpak and the .deb, whichever is installed)
[linux]
uninstall:
    -flatpak uninstall --user -y dev.kukka.Kukka
    -if dpkg -s kukka >/dev/null 2>&1; then sudo apt-get remove -y kukka; fi

# Show the latest GitHub Actions runs of this branch
ci-status:
    gh run list --branch "$(git branch --show-current)" --limit 10

# Remove the packages in dist/ and the screenshots in build/
clean:
    rm -rf dist build
