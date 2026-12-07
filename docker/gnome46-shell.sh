#!/usr/bin/env bash
# Runs in the GNOME Shell 46 image (scripts/gnome46.sh): headless GNOME Shell on the runtime
# directory /run46, which the kukka container shares (Wayland socket, session bus, log).
# KUKKA_GNOME_EXTENSION=on or off installs kukka's extension first, turned on or off.
# KUKKA_MONITORS: one virtual monitor per size, as for COMPOSITOR=gnome (no KUKKA_SCALE:
# GNOME 46 has no gdctl).
# WAYLAND_DISPLAY before the bus: services that the bus starts get it (the GTK service
# org.gnome.Shell.Extensions behind `gnome-extensions info` exits without a display).
export XDG_RUNTIME_DIR=/run46 HOME=/root WAYLAND_DISPLAY=wayland-46
bus="unix:path=/run46/bus"
system_bus="unix:path=/run46/system_bus"
dbus-daemon --session --address="$bus" --fork >/dev/null
dbus-daemon --session --address="$system_bus" --fork >/dev/null
export DBUS_SESSION_BUS_ADDRESS="$bus" DBUS_SYSTEM_BUS_ADDRESS="$system_bus"
uuids=()
if [[ -n "${KUKKA_GNOME_EXTENSION:-}" ]]; then
    for dir in ${KUKKA_GNOME_EXTENSION_FROM:-apps/linux/gnome-shell-extension}; do
        from="/src/$dir"
        uuid="$(sed -n 's/^ *"uuid": "\(.*\)",$/\1/p' "$from/metadata.json")"
        extension="/root/.local/share/gnome-shell/extensions/$uuid"
        mkdir -p "$extension"
        cp "$from"/metadata.json "$from"/*.js "$extension/"
        # KUKKA_GNOME_EXTENSION_VERSION: an older extension, with other files (restart-extension).
        [[ -z "${KUKKA_GNOME_EXTENSION_VERSION:-}" ]] || sed -i \
            "s/^const VERSION = .*/const VERSION = $KUKKA_GNOME_EXTENSION_VERSION;/" "$extension/extension.js"
        uuids+=("'$uuid'")
    done
    list="@as []"
    [[ "$KUKKA_GNOME_EXTENSION" == on ]] && list="[$(IFS=,; echo "${uuids[*]}")]"
    gsettings set org.gnome.shell enabled-extensions "$list"
fi
gnome-shell --version > /run46/version.txt
monitors=()
for size in ${KUKKA_MONITORS:-1600x1000 1280x800}; do monitors+=(--virtual-monitor "$size"); done
gnome-shell --headless --wayland --no-x11 --wayland-display="$WAYLAND_DISPLAY" --force-animations \
    "${monitors[@]}" \
    --automation-script=/src/docker/gnome-shell-test.js > /run46/compositor.log 2>&1 &
# Ready: the overview is hidden, and the extension is enabled when it is on (GNOME 46 at
# times stalls minutes at its start and then keeps it off: scripts/gnome46.sh starts again).
shell_eval() {
    gdbus call --session --timeout 1 --dest org.gnome.Shell --object-path /org/gnome/Shell \
        --method org.gnome.Shell.Eval "$1" 2>/dev/null
}
ready='Main.overview.hide(); true'
list="[$(IFS=,; echo "${uuids[*]}")]"
[[ "${KUKKA_GNOME_EXTENSION:-}" == on ]] &&
    ready="Main.overview.hide(); $list.every(u => Main.extensionManager.lookup(u)?.state === 1)"
SECONDS=0
until shell_eval "$ready" | grep -q "'true'"; do
    if ((SECONDS >= 30)); then
        state="[$list.map(u => [Main.extensionManager.lookup(u)?.state,
            Main.extensionManager.lookup(u)?.error]), global.settings.get_strv('enabled-extensions')]"
        echo "GNOME Shell not ready in 30 s (extension states and errors, list:" \
            "$(shell_eval "$state"))" >> /run46/version.txt
        break
    fi
    sleep 0.1
done
touch /run46/ready
wait
