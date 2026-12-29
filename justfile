# Entry points for the build, test and package scripts (docs/building.md).
# `just` lists the recipes. Linux work runs in Docker (scripts/linux.sh).
# This file has the recipes that are the same for each platform or that choose by host. The
# recipes of one platform are in the module of that platform (linux.just, macos.just and
# windows.just; web.just for the browser, wear.just for the watch): `just linux deb`. A module names the target, not the host.

# Recipes run in bash whatever the caller's shell is (zsh does not split unquoted words), and
# get their arguments unchanged as "$@". A module does not inherit these settings.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Linux app, packages and screenshots
mod linux

# macOS app and disk image
mod macos

# Windows app, cross-built (`just windows` builds it)
mod windows

# iPhone app with its own Linux
mod ios

# pytty in a browser: the server and its page
mod web

# Watch app (Wear OS)
mod wear

# App for Garmin watches (Connect IQ)
mod garmin

[private]
default:
    @just --list --list-submodules

# Build the app for this host (macOS: debug PyTTY.app; Linux: pytty-linux in Docker)
[macos]
build: macos::build

# Build the app for this host (macOS: debug PyTTY.app; Linux: pytty-linux in Docker)
[linux]
build: linux::build

# Run the tests of this host (macOS: cargo + swift test; Linux: workspace in Docker)
[macos]
test: macos::test

# Run the tests of this host (macOS: cargo + swift test; Linux: workspace in Docker)
[linux]
test: linux::test

# Compare the renderer against the golden images of this host
[macos]
goldens: macos::goldens

# Compare the renderer against the golden images of this host
[linux]
goldens: linux::goldens

# Run the lint checks of the lint workflow: workflows, fmt, generated, clippy
lint *checks:
    scripts/ci/lint.sh "$@"

# Format the Rust sources
fmt:
    cargo fmt --all

# List the Rust files that `cargo fmt` would change (the lint workflow fails on any)
fmt-check:
    cargo fmt --all --check -- --files-with-diff

# Install for daily use (macOS: /Applications; Linux: the Flatpak from dist/, per user)
[macos]
install: macos::install

# Install for daily use (Linux: the Flatpak from dist/ and the GNOME Shell extension, per user)
[linux]
install: linux::install

# Install like `install`, without the Flatpak lint and install test (Linux)
[linux]
install-fast: linux::install-fast

# Remove pytty from this machine (the Flatpak and the .deb); `force`: also while pytty runs
[linux]
uninstall mode="": (linux::uninstall mode)

# Install or update pytty's GNOME Shell extension for this user (on GNOME only)
[linux]
ext-install:
    @"{{ just_executable() }}" linux ext-install

# Remove pytty's GNOME Shell extension of this user, or the extension with this UUID
[linux]
ext-uninstall *uuid:
    @"{{ just_executable() }}" linux ext-uninstall "$@"

# Show the latest GitHub Actions runs of this branch
ci-status:
    gh run list --branch "$(git branch --show-current)" --limit 10

# Remove the packages in dist/ and the screenshots in build/
clean:
    rm -rf dist build
