#!/usr/bin/env bash
# Runs inside the kukka-linux image: starts a headless compositor, runs kukka on it and lets
# the app save a PNG of its window (KUKKA_SCREENSHOT, see apps/linux/src/ui/debug.rs).
#   screenshot.sh OUT.png
# COMPOSITOR=weston (default; GNOME-like: no layer-shell) or sway (wlroots: layer-shell, and
# `grim` can capture the whole output from a script step).
set -euo pipefail

out="$1"
export XDG_RUNTIME_DIR="$(mktemp -d)"
chmod 700 "$XDG_RUNTIME_DIR"
# Software Vulkan (lavapipe) only; accessibility off unless GTK_A11Y=atspi is passed in.
lvp="$(ls /usr/share/vulkan/icd.d/lvp_icd*.json 2>/dev/null | head -1 || true)"
[[ -n "$lvp" ]] && export VK_DRIVER_FILES="$lvp"
export GTK_A11Y="${GTK_A11Y:-none}"
log="$XDG_RUNTIME_DIR/compositor.log"

case "${COMPOSITOR:-weston}" in
    weston)
        export WAYLAND_DISPLAY=kukka-headless
        weston --backend=headless --renderer=gl --width=1280 --height=820 --socket="$WAYLAND_DISPLAY" \
            --idle-time=0 --log="$log" &
        ;;
    sway)
        export WAYLAND_DISPLAY=wayland-1
        # KUKKA_SCALE: output scale (1.25, 1.5, 2...), for HiDPI and fractional scaling checks.
        printf 'output HEADLESS-1 resolution 1600x1000 scale %s\ndefault_border none\n' "${KUKKA_SCALE:-1}" \
            > "$XDG_RUNTIME_DIR/sway.conf"
        # Fedora's sway has file capabilities (cap_sys_nice) a container cannot grant; a copy
        # of the binary has none.
        cp /usr/sbin/sway "$XDG_RUNTIME_DIR/sway"
        WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
            "$XDG_RUNTIME_DIR/sway" --unsupported-gpu -c "$XDG_RUNTIME_DIR/sway.conf" > "$log" 2>&1 &
        ;;
    *) echo "unknown COMPOSITOR=$COMPOSITOR" >&2; exit 2 ;;
esac
compositor_pid=$!
trap 'kill $compositor_pid 2>/dev/null || true' EXIT

# Wait for the compositor socket (readiness, not a fixed delay).
for _ in $(seq 250); do
    [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] && break
    sleep 0.02
done
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] || { cat "$log"; exit 1; }

app="${KUKKA_APP:-${CARGO_TARGET_DIR:-/src/target}/debug/kukka-linux}"
if [[ -n "${KUKKA_FLATPAK:-}" ]]; then
    # The installed Flatpak: its environment and writable paths have to be passed in.
    KUKKA_SCREENSHOT="$out" timeout 120 dbus-run-session -- flatpak run \
        --filesystem="$(dirname "$out")" --env=KUKKA_SCREENSHOT="$out" \
        --env=KUKKA_DEBUG_SCRIPT="${KUKKA_DEBUG_SCRIPT:-}" --env=GTK_A11Y="$GTK_A11Y" dev.kukka.Kukka
else
    KUKKA_SCREENSHOT="$out" timeout 90 dbus-run-session -- "$app"
fi
test -s "$out"
# A second launch in the same container (same state directory): session restore checks.
if [[ -n "${KUKKA_DEBUG_SCRIPT2:-}" ]]; then
    KUKKA_DEBUG_SCRIPT="$KUKKA_DEBUG_SCRIPT2" KUKKA_SCREENSHOT="${out%.png}-relaunch.png" \
        timeout 90 dbus-run-session -- "$app"
fi
