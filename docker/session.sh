# Sourced by screenshot.sh and bench.sh inside the pytty-linux image: a private runtime dir,
# software rendering, and the headless display server picked by COMPOSITOR:
#   weston (default; GNOME-like: no layer-shell)
#   sway   (wlroots: layer-shell; `grim` captures the whole output)
#   x11    (Xvfb + openbox, GDK_BACKEND=x11; `xwd -root` captures the screen)
#   mutter (headless Mutter alone: GNOME's window placement, size limits and automatic
#           maximize; no shell, so no top bar. Fast; for checks that the app makes itself)
#   gnome  (headless GNOME Shell 50: Mutter with the top bar and its work area,
#           XDG_CURRENT_DESKTOP=GNOME; docker/quick-frame.sh reads window frames, moves the
#           pointer and captures the screen. Default two monitors. PYTTY_GNOME_EXTENSION=on
#           or off: pytty's GNOME Shell extension is installed in the container first)
# mutter and gnome run in the image pytty-linux-gnome:dev (scripts/linux.sh), not in the
# main image: Mutter brings GNOME's schemas.
# mutter and gnome take PYTTY_MONITORS (one virtual monitor per size), PYTTY_LAYOUT=physical
# (Mutter without fractional scaling) and PYTTY_SCALE (the
# scale of the first monitor, with gdctl on the bus in $XDG_RUNTIME_DIR/mutter-bus; gdctl
# keeps only the monitors it names, so use PYTTY_SCALE with one monitor).
# Needs $app (the pytty binary) for the X11 hotkey binding. Kills the server on exit.

export XDG_RUNTIME_DIR="$(mktemp -d)"
chmod 700 "$XDG_RUNTIME_DIR"
# Software Vulkan (lavapipe) only, unless PYTTY_GPU=1 passed the GPU of the host;
# accessibility off unless GTK_A11Y=atspi is passed in.
lvp="$(ls /usr/share/vulkan/icd.d/lvp_icd*.json 2>/dev/null | head -1 || true)"
[[ -n "$lvp" && -z "${PYTTY_GPU:-}" ]] && export VK_DRIVER_FILES="$lvp"
export GTK_A11Y="${GTK_A11Y:-none}"
log="$XDG_RUNTIME_DIR/compositor.log"

case "${COMPOSITOR:-weston}" in
    weston)
        export WAYLAND_DISPLAY=pytty-headless
        weston --backend=headless --renderer=gl --width=1280 --height=820 --socket="$WAYLAND_DISPLAY" \
            --idle-time=0 --log="$log" &
        ;;
    sway)
        export WAYLAND_DISPLAY=wayland-1
        # PYTTY_SCALE: output scale (1.25, 1.5, 2...), for HiDPI and fractional scaling checks.
        printf 'output HEADLESS-1 resolution 1600x1000 scale %s\ndefault_border none\n' "${PYTTY_SCALE:-1}" \
            > "$XDG_RUNTIME_DIR/sway.conf"
        # Fedora's sway has file capabilities (cap_sys_nice) a container cannot grant; a copy
        # of the binary has none.
        cp /usr/sbin/sway "$XDG_RUNTIME_DIR/sway"
        WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
            "$XDG_RUNTIME_DIR/sway" --unsupported-gpu -c "$XDG_RUNTIME_DIR/sway.conf" > "$log" 2>&1 &
        ;;
    x11)
        export DISPLAY=:99 GDK_BACKEND=x11 GTK_IM_MODULE=ibus
        Xvfb "$DISPLAY" -screen 0 1600x1000x24 -nolisten tcp > "$log" 2>&1 &
        ;;
    mutter)
        # Headless, one virtual monitor per size in PYTTY_MONITORS. Mutter has its own bus;
        # its address is in $XDG_RUNTIME_DIR/mutter-bus for gdctl (monitor scale, layout).
        export WAYLAND_DISPLAY=pytty-mutter
        bus="$(dbus-daemon --session --fork --print-address)"
        echo "$bus" > "$XDG_RUNTIME_DIR/mutter-bus"
        monitors=()
        for size in ${PYTTY_MONITORS:-1600x1000}; do monitors+=(--virtual-monitor "$size"); done
        DBUS_SESSION_BUS_ADDRESS="$bus" mutter --headless --wayland --no-x11 \
            --wayland-display="$WAYLAND_DISPLAY" "${monitors[@]}" > "$log" 2>&1 &
        ;;
    gnome)
        # The shell's session bus is the app's too (screenshot.sh), as on a GNOME desktop;
        # docker/quick-frame.sh finds it in PYTTY_SHELL_BUS and gdctl in mutter-bus. A
        # private bus stands in for the system bus.
        export WAYLAND_DISPLAY=wayland-gnome XDG_CURRENT_DESKTOP="${XDG_CURRENT_DESKTOP:-GNOME}"
        bus="unix:path=$XDG_RUNTIME_DIR/shell_bus"
        export PYTTY_SHELL_BUS="$bus"
        echo "$bus" > "$XDG_RUNTIME_DIR/mutter-bus"
        system_bus="unix:path=$XDG_RUNTIME_DIR/system_bus"
        dbus-daemon --session --address="$bus" --fork >/dev/null
        dbus-daemon --session --address="$system_bus" --fork >/dev/null
        # PYTTY_GNOME_EXTENSION=on (or off): pytty's GNOME Shell extension is installed in
        # this container before the shell starts, turned on (or off), as after a login.
        # PYTTY_GNOME_EXTENSION_FROM: other directories of its files, relative to the
        # repository and separated by spaces, one extension each (an older version).
        if [[ -n "${PYTTY_GNOME_EXTENSION:-}" ]]; then
            uuids=()
            for dir in ${PYTTY_GNOME_EXTENSION_FROM:-apps/linux/gnome-shell-extension}; do
                from="$(dirname "${BASH_SOURCE[0]}")/../$dir"
                uuid="$(sed -n 's/^ *"uuid": "\(.*\)",$/\1/p' "$from/metadata.json")"
                extension="$HOME/.local/share/gnome-shell/extensions/$uuid"
                mkdir -p "$extension"
                cp "$from"/metadata.json "$from"/*.js "$extension/"
                # PYTTY_GNOME_EXTENSION_VERSION: an older extension, with other files (restart-extension).
                [[ -z "${PYTTY_GNOME_EXTENSION_VERSION:-}" ]] || sed -i \
                    "s/^const VERSION = .*/const VERSION = $PYTTY_GNOME_EXTENSION_VERSION;/" "$extension/extension.js"
                uuids+=("'$uuid'")
            done
            list="@as []"
            [[ "$PYTTY_GNOME_EXTENSION" == on ]] && list="[$(IFS=,; echo "${uuids[*]}")]"
            DBUS_SESSION_BUS_ADDRESS="$bus" gsettings set org.gnome.shell enabled-extensions "$list"
        fi
        monitors=()
        for size in ${PYTTY_MONITORS:-1600x1000 1280x800}; do monitors+=(--virtual-monitor "$size"); done
        # GNOME Shell turns animations off with software rendering; they run as on a desktop.
        DBUS_SESSION_BUS_ADDRESS="$bus" DBUS_SYSTEM_BUS_ADDRESS="$system_bus" \
            gnome-shell --headless --wayland --no-x11 --wayland-display="$WAYLAND_DISPLAY" \
            --force-animations "${monitors[@]}" \
            --automation-script="$(dirname "${BASH_SOURCE[0]}")/gnome-shell-test.js" > "$log" 2>&1 &
        ;;
    *) echo "unknown COMPOSITOR=$COMPOSITOR" >&2; exit 2 ;;
esac
compositor_pid=$!
trap 'kill $compositor_pid 2>/dev/null || true' EXIT
if [[ -n "${DISPLAY:-}" ]]; then
    socket="/tmp/.X11-unix/X${DISPLAY#:}"
else
    socket="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
fi

# Wait for the compositor socket (readiness, not a fixed delay).
for _ in $(seq 250); do
    [[ -S "$socket" ]] && break
    sleep 0.02
done
[[ -S "$socket" ]] || { cat "$log"; exit 1; }

if [[ "${COMPOSITOR:-}" == gnome ]]; then
    # Ready when Eval answers (unsafe mode from gnome-shell-test.js); leave the overview
    # that the shell shows at start.
    for _ in $(seq 300); do
        DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" gdbus call --session --dest org.gnome.Shell \
            --object-path /org/gnome/Shell --method org.gnome.Shell.Eval 'Main.overview.hide()' \
            2>/dev/null | grep -q true && break
        sleep 0.1
    done
fi

# PYTTY_SCALE on Mutter and GNOME Shell: the scale of the first monitor. PYTTY_LAYOUT=physical:
# the layout of Mutter without fractional scaling (the stage in physical pixels).
if [[ ("${COMPOSITOR:-}" == mutter || "${COMPOSITOR:-}" == gnome) && -n "${PYTTY_SCALE:-}" ]]; then
    DBUS_SESSION_BUS_ADDRESS="$bus" gdctl set ${PYTTY_LAYOUT:+--layout-mode "$PYTTY_LAYOUT"} \
        --logical-monitor --primary --monitor Meta-0 --scale "$PYTTY_SCALE" >> "$log" 2>&1
fi

if [[ "${COMPOSITOR:-}" == x11 ]]; then
    # The window manager, with the hotkey fallback users set up on X11: a key binding that
    # runs `pytty --toggle-quick-terminal` (Ctrl+grave, the key that a user records in pytty).
    cat > "$XDG_RUNTIME_DIR/openbox.xml" <<XML
<?xml version="1.0"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <keyboard>
    <keybind key="C-grave"><action name="Execute"><command>$app --toggle-quick-terminal</command></action></keybind>
  </keyboard>
</openbox_config>
XML
    openbox --config-file "$XDG_RUNTIME_DIR/openbox.xml" >> "$log" 2>&1 &
    trap 'kill $compositor_pid $! 2>/dev/null || true' EXIT
fi
