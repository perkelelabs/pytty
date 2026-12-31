#!/usr/bin/env bash
# Runs inside the pytty-linux image: starts a headless display server (COMPOSITOR, see
# session.sh), runs pytty on it and lets the app save a PNG of its window (PYTTY_SCREENSHOT,
# see apps/linux/src/ui/debug.rs).
#   screenshot.sh OUT.png
set -euo pipefail

out="$1"
app="${PYTTY_APP:-${CARGO_TARGET_DIR:-/src/target}/debug/pytty-linux}"
# PYTTY_GTK_LIBS (scripts/linux.sh): a directory with other GTK libraries for the app only,
# not for the display server.
gtk_libs=()
[[ -z "${PYTTY_GTK_LIBS:-}" ]] || gtk_libs=(env LD_LIBRARY_PATH="$PYTTY_GTK_LIBS")
source "$(dirname "$0")/session.sh"

# The app gets a session bus of its own, except under GNOME Shell: there it shares the
# shell's bus, as on a GNOME desktop (the GNOME Shell extension talks to pytty on it). The
# Flatpak test sets PYTTY_SHELL_BUS too: launches that share a desktop session share its
# Flatpak session helper, which runs what the app starts on the host.
with_bus() {
    if [[ -n "${PYTTY_SHELL_BUS:-}" ]]; then
        DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" "$@"
    else
        dbus-run-session -- "$@"
    fi
}

# Bash leaves the pipe of a `>(tee)` open in the program too, as 63 or a lower number. What
# outlives the app (tyttyy) would inherit it, and who reads the output of this script would wait
# for that.
without_other_files() (
    for fd in /proc/"$BASHPID"/fd/*; do
        fd="${fd##*/}"
        ((fd <= 2 || fd == 255)) || eval "exec $fd>&-"
    done
    "$@"
)

if [[ -n "${PYTTY_FLATPAK:-}" ]]; then
    # The installed Flatpak: its environment and writable paths have to be passed in. As in
    # a desktop session, the services of the bus get the display (the Flatpak portal starts
    # the new instance of Relaunch to Update with it).
    with_bus gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.UpdateActivationEnvironment \
        "{'WAYLAND_DISPLAY': '${WAYLAND_DISPLAY:-}', 'XDG_RUNTIME_DIR': '$XDG_RUNTIME_DIR', 'GTK_A11Y': '$GTK_A11Y'}" \
        > /dev/null
    rm -f "$out"
    PYTTY_SCREENSHOT="$out" with_bus timeout 120 flatpak run \
        --filesystem="$(dirname "$out")" --env=PYTTY_SCREENSHOT="$out" \
        --env=PYTTY_DEBUG_SCRIPT="${PYTTY_DEBUG_SCRIPT:-}" --env=GTK_A11Y="$GTK_A11Y" com.perkelelabs.PyTTY
    # Relaunch to Update: the first instance ends at once, and the new one, which the portal
    # starts, takes the screenshot. The display server must live until it ends.
    if [[ ! -s "$out" ]]; then
        for _ in $(seq 900); do
            [[ -s "$out" ]] && ! flatpak ps --columns=application | grep -q com.perkelelabs.PyTTY && break
            sleep 0.1
        done
    fi
else
    PYTTY_SCREENSHOT="$out" without_other_files with_bus timeout 180 ${gtk_libs[@]+"${gtk_libs[@]}"} "$app" \
        2> >(tee -a /tmp/pytty.log >&2)
fi
test -s "$out"
# Later launches in the same container (same state directory): session restore checks.
# PYTTY_RELAUNCHES runs the second script that many times (close and open cycles). A script
# /tmp/before-launch, which a preset writes, runs before each of them with the number of the
# launch (1 for the first relaunch): it can change the session file that pytty wrote at its
# quit, or move the pointer. /tmp/pytty.log has the stderr of each launch (PYTTY_LOG).
if [[ -n "${PYTTY_DEBUG_SCRIPT2:-}" ]]; then
    for run in $(seq "${PYTTY_RELAUNCHES:-1}"); do
        [[ ! -f /tmp/before-launch ]] || bash /tmp/before-launch "$run"
        suffix=relaunch
        [[ "$run" == 1 ]] || suffix="relaunch$run"
        PYTTY_DEBUG_SCRIPT="$PYTTY_DEBUG_SCRIPT2" PYTTY_SCREENSHOT="${out%.png}-$suffix.png" \
            without_other_files with_bus timeout 180 ${gtk_libs[@]+"${gtk_libs[@]}"} "$app" 2> >(tee -a /tmp/pytty.log >&2)
    done
fi
