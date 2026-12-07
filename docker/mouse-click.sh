#!/usr/bin/env bash
# Clicks in the newest kukka window (COMPOSITOR=x11, see session.sh) at <x> <y> of its content
# with <button> (3: right; 0: no click, only the move). With <dx> <dy>, a left click follows
# that far from the first one: on an item of the menu that the first click opened.
#   mouse-click.sh <x> <y> <button> [<dx> <dy>]
set -uo pipefail

# GTK draws a frame of 5 pixels around the content (X11 without a compositor).
FRAME=5

window=$(xdotool search --onlyvisible --class kukka | tail -1)
eval "$(xdotool getwindowgeometry --shell "$window")"
x=$((X + FRAME + $1)) y=$((Y + FRAME + $2))
xdotool mousemove "$x" "$y"
sleep 0.3
(($3 == 0)) && exit 0
xdotool click "$3"
sleep 0.8
[[ -n "${4:-}" ]] || exit 0

xdotool mousemove $((x + $4)) $((y + $5))
sleep 0.3
xdotool click 1
sleep 1
