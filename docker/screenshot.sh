#!/usr/bin/env bash
# Runs inside the kukka-linux image: starts a headless display server (COMPOSITOR, see
# session.sh), runs kukka on it and lets the app save a PNG of its window (KUKKA_SCREENSHOT,
# see apps/linux/src/ui/debug.rs).
#   screenshot.sh OUT.png
set -euo pipefail

out="$1"
app="${KUKKA_APP:-${CARGO_TARGET_DIR:-/src/target}/debug/kukka-linux}"
source "$(dirname "$0")/session.sh"

if [[ -n "${KUKKA_FLATPAK:-}" ]]; then
    # The installed Flatpak: its environment and writable paths have to be passed in.
    KUKKA_SCREENSHOT="$out" timeout 120 dbus-run-session -- flatpak run \
        --filesystem="$(dirname "$out")" --env=KUKKA_SCREENSHOT="$out" \
        --env=KUKKA_DEBUG_SCRIPT="${KUKKA_DEBUG_SCRIPT:-}" --env=GTK_A11Y="$GTK_A11Y" dev.kukka.Kukka
else
    KUKKA_SCREENSHOT="$out" timeout 90 dbus-run-session -- "$app"
fi
test -s "$out"
# Later launches in the same container (same state directory): session restore checks.
# KUKKA_RELAUNCHES runs the second script that many times (close and open cycles).
if [[ -n "${KUKKA_DEBUG_SCRIPT2:-}" ]]; then
    for run in $(seq "${KUKKA_RELAUNCHES:-1}"); do
        suffix=relaunch
        [[ "$run" == 1 ]] || suffix="relaunch$run"
        KUKKA_DEBUG_SCRIPT="$KUKKA_DEBUG_SCRIPT2" KUKKA_SCREENSHOT="${out%.png}-$suffix.png" \
            timeout 90 dbus-run-session -- "$app"
    done
fi
