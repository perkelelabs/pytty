# Sourced by screenshot.sh and bench.sh inside the kukka-linux image: a private runtime dir,
# software rendering, and the headless display server picked by COMPOSITOR:
#   weston (default; GNOME-like: no layer-shell)
#   sway   (wlroots: layer-shell; `grim` captures the whole output)
#   x11    (Xvfb + openbox, GDK_BACKEND=x11; `xwd -root` captures the screen)
#   mutter (GNOME's compositor: its window placement, size limits and automatic maximize)
# Needs $app (the kukka binary) for the X11 hotkey binding. Kills the server on exit.

export XDG_RUNTIME_DIR="$(mktemp -d)"
chmod 700 "$XDG_RUNTIME_DIR"
# Software Vulkan (lavapipe) only, unless KUKKA_GPU=1 passed the GPU of the host;
# accessibility off unless GTK_A11Y=atspi is passed in.
lvp="$(ls /usr/share/vulkan/icd.d/lvp_icd*.json 2>/dev/null | head -1 || true)"
[[ -n "$lvp" && -z "${KUKKA_GPU:-}" ]] && export VK_DRIVER_FILES="$lvp"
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
    x11)
        export DISPLAY=:99 GDK_BACKEND=x11 GTK_IM_MODULE=ibus
        Xvfb "$DISPLAY" -screen 0 1600x1000x24 -nolisten tcp > "$log" 2>&1 &
        ;;
    mutter)
        # Headless, one virtual monitor per size in KUKKA_MONITORS. Mutter has its own bus;
        # its address is in $XDG_RUNTIME_DIR/mutter-bus for gdctl (monitor scale, layout).
        export WAYLAND_DISPLAY=kukka-mutter
        bus="$(dbus-daemon --session --fork --print-address)"
        echo "$bus" > "$XDG_RUNTIME_DIR/mutter-bus"
        monitors=()
        for size in ${KUKKA_MONITORS:-1600x1000}; do monitors+=(--virtual-monitor "$size"); done
        DBUS_SESSION_BUS_ADDRESS="$bus" mutter --headless --wayland --no-x11 \
            --wayland-display="$WAYLAND_DISPLAY" "${monitors[@]}" > "$log" 2>&1 &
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

# KUKKA_SCALE on Mutter: the scale of the first monitor.
if [[ "${COMPOSITOR:-}" == mutter && -n "${KUKKA_SCALE:-}" ]]; then
    DBUS_SESSION_BUS_ADDRESS="$bus" gdctl set --logical-monitor --primary --monitor Meta-0 \
        --scale "$KUKKA_SCALE" >> "$log" 2>&1
fi

if [[ "${COMPOSITOR:-}" == x11 ]]; then
    # The window manager, with the hotkey fallback users set up on X11: a key binding that
    # runs `kukka --toggle-quick-terminal` (Ctrl+grave, kukka's default hotkey).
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
