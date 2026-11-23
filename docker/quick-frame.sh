#!/usr/bin/env bash
# The frame of the quick terminal as the display server has it (COMPOSITOR=x11 or gnome, see
# session.sh): the newest visible kukka window that is not the Preferences window.
#   quick-frame.sh <stem> <name> <pattern>  prints "<stem>-check <name>: ok|FAIL (<frame>)":
#                                           ok when the frame matches the bash pattern
#                                           within 3 s (a compositor can take a while)
#   quick-frame.sh --shot <png>             captures the whole screen
#   quick-frame.sh --pointer <x> <y>        moves the pointer
#   quick-frame.sh --activate               gives the quick terminal the focus (GNOME Shell 50
#                                           gives a new window without an activation token
#                                           the focus only now and then)
# The frame is "x,y wxh", then on GNOME " fullscreen" for a full-screen window, on X11
# " skip-taskbar" and " all-desktops" for those window manager hints.
set -uo pipefail

# Runs JavaScript in the test shell (gnome-shell-test.js turns on unsafe mode).
shell_eval() {
    DBUS_SESSION_BUS_ADDRESS="$KUKKA_SHELL_BUS" gdbus call --session --dest org.gnome.Shell \
        --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "$1"
}

if [[ "$1" == --pointer ]]; then
    case "$COMPOSITOR" in
        gnome) shell_eval "kukkaPointerTo($2, $3)" > /dev/null ;;
        x11) xdotool mousemove "$2" "$3" ;;
    esac
    exit
fi
if [[ "$1" == --shot ]]; then
    case "$COMPOSITOR" in
        gnome) DBUS_SESSION_BUS_ADDRESS="$KUKKA_SHELL_BUS" gdbus call --session \
            --dest org.gnome.Shell --object-path /org/gnome/Shell/Screenshot \
            --method org.gnome.Shell.Screenshot.Screenshot false false "$2" > /dev/null ;;
        x11) xwd -root -silent | magick xwd:- "png:$2" ;;
    esac
    exit
fi

quick='global.get_window_actors().map(a => a.meta_window)
    .filter(w => w.get_wm_class() === "dev.kukka.Kukka" && w.get_title() !== "Preferences")
    .sort((a, b) => b.get_stable_sequence() - a.get_stable_sequence())[0]'
x11_quick() {
    comm -23 <(xdotool search --onlyvisible --class kukka | sort) \
        <(xdotool search --onlyvisible --name '^Preferences$' | sort) | sort -n | tail -1
}

if [[ "$1" == --activate ]]; then
    case "$COMPOSITOR" in
        gnome) shell_eval "Main.activateWindow($quick)" > /dev/null ;;
        x11) xdotool windowactivate "$(x11_quick)" ;;
    esac
    exit
fi

# The frame as the display server has it now.
frame() {
    case "$COMPOSITOR" in
        gnome)
            shell_eval "const w = $quick;
                const r = w?.get_frame_rect();
                w ? \`\${r.x},\${r.y} \${r.width}x\${r.height}\${w.is_fullscreen() ? ' fullscreen' : ''}\` : 'none'" |
                sed -E "s/^\(true, '\"?//; s/\"?'\)$//"
            ;;
        x11)
            local window X Y WIDTH HEIGHT frame
            window=$(x11_quick)
            eval "$(xdotool getwindowgeometry --shell "$window")"
            frame="$X,$Y ${WIDTH}x$HEIGHT"
            xprop -id "$window" _NET_WM_STATE | grep -q SKIP_TASKBAR && frame+=" skip-taskbar"
            xprop -id "$window" _NET_WM_DESKTOP | grep -q 4294967295 && frame+=" all-desktops"
            echo "$frame"
            ;;
    esac
}

for _ in $(seq 30); do
    frame=$(frame)
    # shellcheck disable=SC2053 # the expected frame is a pattern
    [[ "$frame" == $3 ]] && { echo "$1-check $2: ok ($frame)"; exit; }
    sleep 0.1
done
echo "$1-check $2: FAIL ($frame, expected $3)"
