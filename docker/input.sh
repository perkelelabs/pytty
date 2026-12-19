#!/usr/bin/env bash
# Real keys and clicks for the newest pytty window (COMPOSITOR=x11 or gnome, see session.sh):
# xdotool on X11, the virtual devices of docker/gnome-shell-test.js on GNOME Shell.
#   input.sh key <keys>...   presses and releases each <keys> in turn: X keysyms (Alt_L,
#                            F10, Escape, b), and keysyms joined by "+" are held together
#                            (Alt_L+b)
#   input.sh slow <keys>...  as key, but holds each key 0.1 s (PYTTY_KEY_HOLD: other
#                            seconds), as a hand does (GNOME Shell 46 shows the next menu of
#                            the menu bar only at the release)
#   input.sh down|up <key>   only presses or only releases the key
#   input.sh click <x> <y>   a left click at x, y logical pixels of the window content
#   input.sh hold <x> <y>    a left click there that holds the button 0.1 s, as a hand
#                            does
#   input.sh point <x> <y>   moves the pointer there, with no click
set -uo pipefail

shell_eval() {
    DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" gdbus call --session --dest org.gnome.Shell \
        --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "$1" > /dev/null
}

# The JavaScript that presses (true) or releases (false) each key of <keys>.
gnome_keys() {
    local keys=() key
    IFS=+ read -ra keys <<< "$2"
    if [[ "$1" == true ]]; then
        for key in "${keys[@]}"; do echo "pyttyKey('$key', true);"; done
    else
        for ((i = ${#keys[@]} - 1; i >= 0; i--)); do echo "pyttyKey('${keys[i]}', false);"; done
    fi
}

command="$1"
shift
if [[ "$command" == slow ]]; then
    for keys in "$@"; do
        case "$COMPOSITOR" in
            x11) xdotool keydown "$keys" && sleep "${PYTTY_KEY_HOLD:-0.1}" && xdotool keyup "$keys" ;;
            gnome) shell_eval "$(gnome_keys true "$keys")" && sleep "${PYTTY_KEY_HOLD:-0.1}" &&
                shell_eval "$(gnome_keys false "$keys")" ;;
        esac
    done
    sleep 0.3
    exit
fi
case "$COMPOSITOR:$command" in
    x11:key)
        # xdotool sends the keysym F10 with Alt held on Xvfb; its keycode (76) comes alone.
        keys=()
        for keys_of in "$@"; do keys+=("$([[ "$keys_of" == F10 ]] && echo 76 || echo "$keys_of")"); done
        xdotool key "${keys[@]}"
        ;;
    x11:down) xdotool keydown "$1" ;;
    x11:up) xdotool keyup "$1" ;;
    x11:click) "$(dirname "$0")/mouse-click.sh" "$1" "$2" 1 ;;
    x11:point) "$(dirname "$0")/mouse-click.sh" "$1" "$2" 0 ;;
    gnome:key)
        for keys in "$@"; do
            shell_eval "$(gnome_keys true "$keys") $(gnome_keys false "$keys")"
        done
        ;;
    gnome:down) shell_eval "$(gnome_keys true "$1")" ;;
    gnome:up) shell_eval "$(gnome_keys false "$1")" ;;
    gnome:click) shell_eval "pyttyClick($1, $2)" ;;
    gnome:hold) shell_eval "pyttyPoint($1, $2); pyttyButton(true)" && sleep 0.1 &&
        shell_eval "pyttyButton(false)" ;;
    x11:hold) "$(dirname "$0")/mouse-click.sh" "$1" "$2" 0 && xdotool mousedown 1 && sleep 0.1 &&
        xdotool mouseup 1 ;;
    gnome:point) shell_eval "pyttyPoint($1, $2)" ;;
    *) echo "input.sh: no $command on COMPOSITOR=$COMPOSITOR" >&2; exit 1 ;;
esac
sleep 0.3
