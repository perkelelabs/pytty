# Recipes for the Linux app (`just linux <recipe>`). The builds run in Docker
# (scripts/linux.sh), so most of them also run on macOS.

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build pytty-linux in Docker
build:
    scripts/linux.sh build

# Run the workspace tests in Docker
test:
    scripts/ci/linux.sh test

# Run tests in Docker as a user that is not root (default: the restore tests of pytty-core)
test-as-user *args:
    scripts/linux.sh test-as-user "$@"

# Run a cargo command in Docker, such as `just linux cargo test -p pytty-linux gate`
cargo *args:
    scripts/linux.sh cargo "$@"

# Compare the renderer against the Linux golden images
goldens:
    scripts/ci/linux.sh goldens

# Headless Linux screenshot of a preset in apps/linux/screenshots -> build/linux/
screenshot name="tour":
    scripts/linux.sh screenshot "$1"

# Headless Linux screenshot of a preset against GNOME Shell 46 of Ubuntu 24.04 -> build/linux/
screenshot-gnome46 name:
    scripts/gnome46.sh "$1"

# Copy GTK, Pango and GLib of the installed GNOME Flatpak runtime to build/gtk-libs, for
# PYTTY_GTK_LIBS=$PWD/build/gtk-libs (the GTK of the Flatpak in the screenshot harness)
gtk-libs runtime="org.gnome.Platform//51":
    scripts/gtk-libs.sh "$1"

# Measure the release build in Docker, all phases of docs/performance.md -> build/linux/bench/
bench:
    scripts/linux.sh bench

# Run only vtebench, phase V of `bench` -> build/linux/bench/
bench-vtebench:
    BENCH_PHASES=V scripts/linux.sh bench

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

# Install for daily use (the Flatpak from dist/ and the GNOME Shell extension, per user)
[linux]
install: flatpak install-flatpak ext-install flatpak-check

# Install for daily use like `install`, without the Flatpak lint and install test
[linux]
install-fast: && install-flatpak ext-install flatpak-check
    PYTTY_NO_PACKAGE_TEST=1 PYTTY_NO_FLATPAK_LINT=1 scripts/ci/linux.sh package flatpak

# Install dist/'s Flatpak bundle for this user, runtime from Flathub
[linux]
install-flatpak:
    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak install --user -y --reinstall --bundle "$(ls -t dist/pytty-*.flatpak | head -1)"

# Install dist/'s .deb with apt; needs GTK 4.22 (Ubuntu 26.04 or later)
[linux]
install-deb:
    sudo apt-get install -y "./$(ls -t dist/pytty-*.deb | head -1)"

# Show the version of the running pytty (the Flatpak)
[linux]
flatpak-status:
    flatpak run com.perkelelabs.PyTTY status

# Show the version, the Flatpak commit and the date of the installed Flatpak
[linux]
flatpak-info:
    flatpak info --user com.perkelelabs.PyTTY

# Show the Flatpak and git commits of the installed pytty, the running app, its pty daemon and the GNOME extension
[linux]
flatpak-check:
    #!/usr/bin/env bash
    set -euo pipefail
    app=com.perkelelabs.PyTTY
    if ! commit=$(flatpak info --user --show-commit "$app" 2> /dev/null); then
        echo "installed: none"
        exit 1
    fi
    # `git-<commit>` is the version of a build that is not a release: print a commit that
    # `git show` accepts.
    version=$(flatpak list --user --app --columns=application,version | awk -v app="$app" '$1 == app {print $2}')
    if head=$(git rev-parse --short=10 HEAD 2> /dev/null); then
        echo "HEAD:                    git $head"
    fi
    echo "installed: ${commit:0:12}  ${version/#git-/git }"

    if status=$(flatpak run "$app" status 2> /dev/null); then
        # The app is the oldest instance: an instance of a `pytty <command>` ends at once.
        pids=$(flatpak ps --columns=pid,application | awk -v app="$app" '$2 == app {print $1}' | paste -sd,)
        pid=$(ps -o etimes=,pid= -p "$pids" | sort -rn | awk 'NR == 1 {print $2}')
        app_commit=$(flatpak ps --columns=pid,commit | awk -v pid="$pid" '$1 == pid {print $2}')
        app_version=$(sed -n 's/.*"version": "\([^"]*\)".*/\1/p' <<< "$status")
        echo "app:       ${app_commit:0:12}  ${app_version/#git-/git }"
    else
        echo "app:       not running"
    fi

    installed_tyttyy=$(flatpak info --user --show-location "$app")/files/libexec/tyttyy
    holders=$(pgrep -fc -- "tyttyy __holder" || true)
    if [[ -x "$installed_tyttyy" ]]; then
        tyttyy_ver=$("$installed_tyttyy" --version 2> /dev/null || true)
        tyttyy_info="bundled"
        [[ -z $tyttyy_ver ]] || tyttyy_info="bundled, $tyttyy_ver"
        echo "tyttyy:    ${commit:0:12}  $tyttyy_info ($holders holders)"
    elif tyttyy_bin=$(PATH="$HOME/.local/bin:/usr/local/bin:$PATH" command -v tyttyy 2> /dev/null); then
        echo "tyttyy:    $tyttyy_bin ($holders holders)"
    else
        echo "tyttyy:    not found (using pytty-ptyd fallback)"
    fi
    daemons=$(pgrep -f -- "^[^ ]*/pytty-host-agent --ptyd --socket $HOME/\.var/app/$app/\.local/state/pytty/ptyd-v[0-9]+\.sock( --resume-fd [0-9]+)?$" || true)
    if [[ -n $daemons ]]; then
        installed_agent=$(flatpak info --user --show-location "$app")/files/libexec/pytty-host-agent
        for pid in $daemons; do
            exe=$(tr '\0' '\n' < "/proc/$pid/cmdline" | head -1)
            daemon_commit=$(sed -n 's|.*/\([0-9a-f]\{64\}\)/files/libexec/pytty-host-agent$|\1|p' <<< "$exe")
            if cmp -s "/proc/$pid/exe" "$installed_agent"; then
                state="same file as installed"
            else
                state="not the installed file"
            fi
            echo "daemon:    ${daemon_commit:0:12}  $state"
        done
    fi

    if [[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]]; then
        ext_uuid=pytty@perkelelabs.com
        ext_src=apps/linux/gnome-shell-extension
        ext_dir="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$ext_uuid"
        if [[ ! -d "$ext_dir" ]]; then
            echo "extension: not installed"
        else
            ext_files="up to date"
            for f in metadata.json extension.js frame.js windows.js; do
                if ! cmp -s "$ext_src/$f" "$ext_dir/$f"; then
                    ext_files="out of date"
                    break
                fi
            done
            if [[ ! -x /usr/bin/gnome-extensions ]]; then
                ext_state="unknown"
            elif ext_info=$(LC_ALL=C /usr/bin/gnome-extensions info "$ext_uuid" 2> /dev/null); then
                state=$(awk '/^[[:space:]]*State:[[:space:]]*/ { sub(/^[[:space:]]*State:[[:space:]]*/, ""); print; exit }' <<< "$ext_info")
                if [[ "$state" == "ACTIVE" || "$state" == "ENABLED" ]]; then
                    ext_state="$state"
                else
                    ext_state="${state:-unknown} (log out and log in)"
                fi
            else
                ext_state="not loaded (log out and log in)"
            fi
            echo "extension: $ext_files, $ext_state"
        fi
    fi

# Remove pytty from this machine (the Flatpak and the .deb); `force`: also while pytty runs
[linux]
uninstall mode="":
    #!/usr/bin/env bash
    set -euo pipefail
    case "$1" in
        force) ;;
        "")
            if [[ -n "${PYTTY_PANE:-}" ]] || pgrep -x pytty > /dev/null; then
                echo "Stopped: pytty runs, or this runs in a pane of pytty. The removal does not stop" >&2
                echo "pytty or the programs of its panes: they run on from the removed files until pytty" >&2
                echo "quits. After that, pytty does not start until it is installed again, and each" >&2
                echo "program that the quit keeps runs on with no window. Quit pytty first (Quit and End" >&2
                echo "Programs ends all programs), or remove it now: just uninstall force" >&2
                exit 1
            fi
            ;;
        *) echo "usage: just uninstall [force]" >&2; exit 2 ;;
    esac
    echo "Removes pytty: the Flatpak com.perkelelabs.PyTTY of this user and the .deb, if installed."
    echo "Keeps:"
    echo "  the config: ~/.config/pytty"
    echo "  the state and the cache (the session, the log): ~/.var/app/com.perkelelabs.PyTTY"
    echo "  the GNOME Shell extension"
    echo "  the GNOME custom shortcut \"PyTTY Hotkey Window\""
    if flatpak info --user com.perkelelabs.PyTTY > /dev/null 2>&1; then
        flatpak uninstall --user -y com.perkelelabs.PyTTY
    fi
    if dpkg -s pytty > /dev/null 2>&1; then sudo apt-get remove -y pytty; fi
    echo "To remove the GNOME Shell extension too: just ext-uninstall"

# Install or update pytty's GNOME Shell extension for this user (on GNOME only)
[linux]
ext-install:
    scripts/gnome-extension-install.sh

# Remove pytty's GNOME Shell extension of this user, or the extension with this UUID
[linux]
ext-uninstall *uuid:
    scripts/gnome-extension-uninstall.sh "$@"

# Check the frame rules of the GNOME Shell extension against the tables of the core tests (gjs)
[linux]
ext-test:
    gjs -m apps/linux/gnome-shell-extension/test-frame.js
