#!/usr/bin/env bash
# Runs inside the kukka-linux image: starts a headless weston, runs kukka on it and lets the app
# save a PNG of its window (KUKKA_SCREENSHOT, see apps/linux/src/ui/debug.rs). Usage: screenshot.sh OUT.png
set -euo pipefail

out="$1"
export XDG_RUNTIME_DIR="$(mktemp -d)"
chmod 700 "$XDG_RUNTIME_DIR"
export WAYLAND_DISPLAY=kukka-headless
# Software Vulkan (lavapipe) only, no accessibility bus in the container.
export VK_DRIVER_FILES="$(ls /usr/share/vulkan/icd.d/lvp_icd.*.json)"
export GTK_A11Y=none

weston --backend=headless --renderer=gl --width=1280 --height=820 --socket="$WAYLAND_DISPLAY" \
    --idle-time=0 --shell=kiosk --log="$XDG_RUNTIME_DIR/weston.log" &
weston_pid=$!
trap 'kill $weston_pid 2>/dev/null || true' EXIT

# Wait for the compositor socket (readiness, not a fixed delay).
for _ in $(seq 200); do
    [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] && break
    sleep 0.02
done
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] || { cat "$XDG_RUNTIME_DIR/weston.log"; exit 1; }

KUKKA_SCREENSHOT="$out" timeout 60 dbus-run-session -- "${CARGO_TARGET_DIR:-/src/target}/debug/kukka-linux"
test -s "$out"
