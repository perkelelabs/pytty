#!/usr/bin/env bash
# Runs inside the kukka-linux image: starts a headless display server (COMPOSITOR, see
# session.sh), runs kukka on it and lets the app save a PNG of its window (KUKKA_SCREENSHOT,
# see apps/linux/src/ui/debug.rs).
#   screenshot.sh OUT.png
set -euo pipefail

out="$1"
app="${KUKKA_APP:-${CARGO_TARGET_DIR:-/src/target}/debug/kukka-linux}"
# KUKKA_GTK_LIBS (scripts/linux.sh): a directory with other GTK libraries for the app only,
# not for the display server.
gtk_libs=()
[[ -z "${KUKKA_GTK_LIBS:-}" ]] || gtk_libs=(env LD_LIBRARY_PATH="$KUKKA_GTK_LIBS")
source "$(dirname "$0")/session.sh"

# The app gets a session bus of its own, except under GNOME Shell: there it shares the
# shell's bus, as on a GNOME desktop (the GNOME Shell extension talks to kukka on it). The
# Flatpak test sets KUKKA_SHELL_BUS too: launches that share a desktop session share its
# Flatpak session helper, which runs what the app starts on the host.
with_bus() {
    if [[ -n "${KUKKA_SHELL_BUS:-}" ]]; then
        DBUS_SESSION_BUS_ADDRESS="$KUKKA_SHELL_BUS" "$@"
    else
        dbus-run-session -- "$@"
    fi
}

if [[ -n "${KUKKA_FLATPAK:-}" ]]; then
    # The installed Flatpak: its environment and writable paths have to be passed in. As in
    # a desktop session, the services of the bus get the display (the Flatpak portal starts
    # the new instance of Relaunch to Update with it).
    with_bus gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.UpdateActivationEnvironment \
        "{'WAYLAND_DISPLAY': '${WAYLAND_DISPLAY:-}', 'XDG_RUNTIME_DIR': '$XDG_RUNTIME_DIR', 'GTK_A11Y': '$GTK_A11Y'}" \
        > /dev/null
    rm -f "$out"
    KUKKA_SCREENSHOT="$out" with_bus timeout 120 flatpak run \
        --filesystem="$(dirname "$out")" --env=KUKKA_SCREENSHOT="$out" \
        --env=KUKKA_DEBUG_SCRIPT="${KUKKA_DEBUG_SCRIPT:-}" --env=GTK_A11Y="$GTK_A11Y" dev.kukka.Kukka
    # Relaunch to Update: the first instance ends at once, and the new one, which the portal
    # starts, takes the screenshot. The display server must live until it ends.
    if [[ ! -s "$out" ]]; then
        for _ in $(seq 900); do
            [[ -s "$out" ]] && ! flatpak ps --columns=application | grep -q dev.kukka.Kukka && break
            sleep 0.1
        done
    fi
else
    KUKKA_SCREENSHOT="$out" with_bus timeout 90 ${gtk_libs[@]+"${gtk_libs[@]}"} "$app" \
        2> >(tee -a /tmp/kukka.log >&2)
fi
test -s "$out"
# Later launches in the same container (same state directory): session restore checks.
# KUKKA_RELAUNCHES runs the second script that many times (close and open cycles). A script
# /tmp/before-launch, which a preset writes, runs before each of them with the number of the
# launch (1 for the first relaunch): it can change the session file that kukka wrote at its
# quit, or move the pointer. /tmp/kukka.log has the stderr of each launch (KUKKA_LOG).
if [[ -n "${KUKKA_DEBUG_SCRIPT2:-}" ]]; then
    for run in $(seq "${KUKKA_RELAUNCHES:-1}"); do
        [[ ! -f /tmp/before-launch ]] || bash /tmp/before-launch "$run"
        suffix=relaunch
        [[ "$run" == 1 ]] || suffix="relaunch$run"
        KUKKA_DEBUG_SCRIPT="$KUKKA_DEBUG_SCRIPT2" KUKKA_SCREENSHOT="${out%.png}-$suffix.png" \
            with_bus timeout 90 ${gtk_libs[@]+"${gtk_libs[@]}"} "$app" 2> >(tee -a /tmp/kukka.log >&2)
    done
fi
