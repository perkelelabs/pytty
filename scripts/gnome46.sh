#!/usr/bin/env bash
# A screenshot preset against GNOME Shell 46 (Ubuntu 24.04), as COMPOSITOR=gnome runs it
# against the GNOME Shell of Fedora:
#   scripts/gnome46.sh <preset>   -> build/linux/<preset>.png; the log of GNOME Shell goes
#                                    to build/linux/<preset>-gnome46.log; <preset>.steps2
#                                    runs in a second launch of pytty, as for COMPOSITOR=gnome
#                                    (its line `# relaunches: <n>` or PYTTY_RELAUNCHES: n
#                                    launches; /tmp/before-launch runs before each, as in
#                                    docker/screenshot.sh)
# GNOME Shell 46 runs in its own container (docker/linux-gnome46.Dockerfile); pytty, built
# for GTK 4.22, runs in the GNOME image of the harness. The two share the Wayland socket, the
# session bus and the log (a runtime directory), and the dconf database and the extension
# directory of the user (bind mounts). PYTTY_GNOME_EXTENSION=on|off,
# PYTTY_GNOME_EXTENSION_VERSION, PYTTY_MONITORS,
# PYTTY_EXTRA_CA_CERTS and PYTTY_GTK_LIBS as for COMPOSITOR=gnome. PYTTY_LAYOUT=physical:
# pyttyLayout of docker/gnome-shell-test.js keeps the physical layout mode, which GNOME 46
# has without scale-monitor-framebuffer.
# (timeout fails as PID 1 of a container: a shell runs it, and its last command is `exit`, as
# bash runs the last command of `bash -c` in its own process.)
set -euo pipefail

# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/ci/lib.sh"
name="$1"
preset="$ROOT/apps/linux/screenshots/$name.steps"
TARGET_VOLUME="${PYTTY_TARGET_VOLUME:-pytty-target}"

main() {
    # The pytty build and the GNOME image of the harness. PYTTY_LINUX_PREBUILT=1 uses the
    # images as they are, as scripts/linux.sh does.
    COMPOSITOR=gnome "$ROOT/scripts/linux.sh" build > /dev/null
    [[ -n "${PYTTY_LINUX_PREBUILT:-}" ]] ||
        docker_build linux-gnome46.Dockerfile pytty-linux-gnome46:dev
    local lvp
    run="$(mktemp -d "${TMPDIR:-/tmp}/pytty-gnome46.XXXXXX")"
    mkdir -p "$run/home-dconf" "$run/home-gnome-shell"
    local shared=(-v "$run:/run46" -v "$run/home-dconf:/root/.config/dconf"
        -v "$run/home-gnome-shell:/root/.local/share/gnome-shell")
    shell="pytty-gnome46-$$"
    trap 'docker stop -t 2 "$shell" > /dev/null 2>&1; rm -rf "$run"' EXIT
    # GNOME Shell 46 at times stalls minutes at its start and then keeps the extension off:
    # docker/gnome46-shell.sh notes "not ready", and a second shell starts.
    for attempt in 1 2; do
        rm -f "$run/ready" "$run/bus" "$run/system_bus" "$run"/wayland-46*
        docker run -d --rm --name "$shell" "${shared[@]}" -v "$ROOT:/src:ro" \
            -e PYTTY_GNOME_EXTENSION -e PYTTY_GNOME_EXTENSION_FROM -e PYTTY_GNOME_EXTENSION_VERSION \
            -e PYTTY_MONITORS \
            -e PYTTY_LAYOUT pytty-linux-gnome46:dev /src/docker/gnome46-shell.sh > /dev/null
        for _ in $(seq 300); do
            [[ -e "$run/ready" ]] && break
            sleep 0.2
        done
        cat "$run/version.txt"
        if ((attempt == 2)) || ! grep -q 'not ready' "$run/version.txt"; then
            break
        fi
        docker rm -f "$shell" > /dev/null 2>&1
    done
    lvp="$(docker run --rm pytty-linux-gnome:dev sh -c 'ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -1')"
    mkdir -p "$ROOT/build/linux"
    rm -f "$ROOT/build/linux/$name.png" "$ROOT/build/linux/$name"-*.png
    local relaunches
    relaunches="$(sed -n 's/^# relaunches: *\([0-9]*\)$/\1/p' "${preset}2" 2>/dev/null || true)"
    export PYTTY_RELAUNCHES="${PYTTY_RELAUNCHES:-${relaunches:-1}}"
    local gtk_libs=()
    [[ -z "${PYTTY_GTK_LIBS:-}" ]] ||
        gtk_libs=(-v "$PYTTY_GTK_LIBS:/gtk-libs:ro" -e LD_LIBRARY_PATH=/gtk-libs)
    docker run --rm --ulimit core=0 "${shared[@]}" ${gtk_libs[@]+"${gtk_libs[@]}"} -v "$ROOT:/src" -v "$TARGET_VOLUME:/target" \
        -e XDG_RUNTIME_DIR=/run46 -e WAYLAND_DISPLAY=wayland-46 \
        -e DBUS_SESSION_BUS_ADDRESS=unix:path=/run46/bus -e PYTTY_SHELL_BUS=unix:path=/run46/bus \
        -e COMPOSITOR=gnome -e XDG_CURRENT_DESKTOP=GNOME -e GTK_A11Y=none -e VK_DRIVER_FILES="$lvp" \
        -e ADW_DEBUG_COLOR_SCHEME=prefer-dark -e WAYLAND_DEBUG -e PYTTY_LOG -e PYTTY_GNOME_EXTENSION_VERSION \
        -e PYTTY_DEBUG_SCRIPT="$(cat "$preset")" -e PYTTY_SCREENSHOT="/src/build/linux/$name.png" \
        -e PYTTY_DEBUG_SCRIPT2="$(cat "${preset}2" 2>/dev/null)" -e PYTTY_RELAUNCHES \
        -w /src pytty-linux-gnome:dev \
        bash -c 'timeout 120 /target/debug/pytty-linux 2> >(tee -a /tmp/pytty.log >&2) || exit $?
            [[ -n "$PYTTY_DEBUG_SCRIPT2" ]] || exit 0
            for run in $(seq "$PYTTY_RELAUNCHES"); do
                [[ ! -f /tmp/before-launch ]] || bash /tmp/before-launch "$run"
                suffix=relaunch
                [[ "$run" == 1 ]] || suffix="relaunch$run"
                PYTTY_DEBUG_SCRIPT="$PYTTY_DEBUG_SCRIPT2" \
                    PYTTY_SCREENSHOT="${PYTTY_SCREENSHOT%.png}-$suffix.png" \
                    timeout 120 /target/debug/pytty-linux 2> >(tee -a /tmp/pytty.log >&2) || exit $?
            done
            exit 0'
    cp "$run/compositor.log" "$ROOT/build/linux/$name-gnome46.log"
}

main "$@"
