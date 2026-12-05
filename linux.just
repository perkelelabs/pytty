# Recipes for the Linux app (`just linux <recipe>`). The builds run in Docker
# (scripts/linux.sh), so most of them also run on macOS.

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build kukka-linux in Docker
build:
    scripts/linux.sh build

# Run the workspace tests in Docker
test:
    scripts/ci/linux.sh test

# Run tests in Docker as a user that is not root (default: the program resume tests, which skip as root)
test-as-user *args:
    scripts/linux.sh test-as-user "$@"

# Run a cargo command in Docker, such as `just linux cargo test -p kukka-linux gate`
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

# Install for daily use (the Flatpak from dist/, per user)
[linux]
install: flatpak install-flatpak flatpak-check

# Install for daily use like `install`, without the Flatpak lint and install test
[linux]
install-fast: && install-flatpak flatpak-check
    KUKKA_NO_PACKAGE_TEST=1 KUKKA_NO_FLATPAK_LINT=1 scripts/ci/linux.sh package flatpak

# Install dist/'s Flatpak bundle for this user, runtime from Flathub
[linux]
install-flatpak:
    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak install --user -y --reinstall --bundle "$(ls -t dist/kukka-*.flatpak | head -1)"

# Install dist/'s .deb with apt; needs GTK 4.22 (Ubuntu 26.04 or later)
[linux]
install-deb:
    sudo apt-get install -y "./$(ls -t dist/kukka_*.deb | head -1)"

# Show the version of the running kukka (the Flatpak)
[linux]
flatpak-status:
    flatpak run dev.kukka.Kukka status

# Show the version, the Flatpak commit and the date of the installed Flatpak
[linux]
flatpak-info:
    flatpak info --user dev.kukka.Kukka

# Compare the running kukka and its pty daemon with the installed Flatpak
[linux]
flatpak-check:
    #!/usr/bin/env bash
    set -euo pipefail
    app=dev.kukka.Kukka
    if ! info=$(flatpak info --user "$app" 2> /dev/null); then
        echo "installed: none (just install installs it)"
        exit 1
    fi
    commit=$(flatpak info --user --show-commit "$app")
    started() { date -d "$(LC_ALL=C ps -o lstart= -p "$1")" '+%F %H:%M'; }
    echo "installed: $(awk '$1 == "Version:" {print $2}' <<< "$info") (commit ${commit:0:12})"

    if status=$(flatpak run "$app" status 2> /dev/null); then
        # The app is the oldest instance: an instance of a `kukka <command>` ends at once.
        pids=$(flatpak ps --columns=pid,application | awk -v app="$app" '$2 == app {print $1}' | paste -sd,)
        pid=$(ps -o etimes=,pid= -p "$pids" | sort -rn | awk 'NR == 1 {print $2}')
        app_commit=$(flatpak ps --columns=pid,commit | awk -v pid="$pid" '$1 == pid {print $2}')
        printf 'app:       %s (commit %s), started %s -> ' "$(jq -r .version <<< "$status")" "$app_commit" "$(started "$pid")"
        if [[ $commit == "$app_commit"* ]]; then
            echo "same as installed"
        else
            echo "older than installed: quit kukka and start it again"
        fi
    else
        echo "app:       not running -> the next start uses the installed build"
    fi

    # Only the daemon of the Flatpak's state directory, not the daemons of build trees or tests.
    # The host runs it from the deployment directory, which has the commit in its name.
    daemons=$(pgrep -f -- "--ptyd --socket $HOME/\.var/app/$app/\.local/state/kukka/ptyd-v[0-9]+\.sock$" || true)
    if [[ -z $daemons ]]; then
        echo "daemon:    not running -> the next start of kukka starts it from the installed build"
    fi
    for pid in $daemons; do
        exe=$(tr '\0' '\n' < "/proc/$pid/cmdline" | head -1)
        daemon_commit=$(sed -n 's|.*/\([0-9a-f]\{64\}\)/files/libexec/kukka-host-agent$|\1|p' <<< "$exe")
        removed=""
        if [[ $(readlink "/proc/$pid/exe") == *" (deleted)" ]]; then removed=" (deployment removed)"; fi
        printf 'daemon:    commit %s%s, started %s -> ' "${daemon_commit:0:12}" "$removed" "$(started "$pid")"
        if [[ $daemon_commit == "$commit" ]]; then
            echo "same as installed"
        else
            echo "older than installed"
            echo "           A normal Quit keeps it. Only \"Quit and End Programs\" replaces it, and that"
            echo "           ends the programs in all panes. Most changes need only a restart of the app."
        fi
    done

# Remove kukka from this machine (the Flatpak and the .deb); `force`: also while kukka runs
[linux]
uninstall mode="":
    #!/usr/bin/env bash
    set -euo pipefail
    case "$1" in
        force) ;;
        "")
            if [[ -n "${KUKKA_PANE:-}" ]] || pgrep -x kukka > /dev/null; then
                echo "Stopped: kukka runs, or this runs in a pane of kukka. The removal does not stop" >&2
                echo "kukka or the programs of its panes: they run on from the removed files until kukka" >&2
                echo "quits. After that, kukka does not start until it is installed again, and each" >&2
                echo "program that the quit keeps runs on with no window. Quit kukka first (Quit and End" >&2
                echo "Programs ends all programs), or remove it now: just uninstall force" >&2
                exit 1
            fi
            ;;
        *) echo "usage: just uninstall [force]" >&2; exit 2 ;;
    esac
    echo "Removes kukka: the Flatpak dev.kukka.Kukka of this user and the .deb, if installed."
    echo "Keeps:"
    echo "  the config: ~/.config/kukka"
    echo "  the state and the cache (the session, the log): ~/.var/app/dev.kukka.Kukka"
    echo "  the GNOME Shell extension"
    echo "  the GNOME custom shortcut \"kukka Hotkey Window\""
    if flatpak info --user dev.kukka.Kukka > /dev/null 2>&1; then
        flatpak uninstall --user -y dev.kukka.Kukka
    fi
    if dpkg -s kukka > /dev/null 2>&1; then sudo apt-get remove -y kukka; fi
    echo "To remove the GNOME Shell extension too: just ext-uninstall"

# Remove kukka's GNOME Shell extension of this user, or the extension with this UUID
[linux]
ext-uninstall *uuid:
    scripts/gnome-extension-uninstall.sh "$@"
