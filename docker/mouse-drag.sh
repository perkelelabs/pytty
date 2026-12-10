#!/usr/bin/env bash
# Drags with the mouse in the kukka window (COMPOSITOR=x11, see session.sh): presses at
# <x1> <y1>, moves in steps to <x2> <y2>, waits <hold> seconds and releases. Coordinates are
# in the content of the window; a negative x counts from its right edge.
#   mouse-drag.sh <x1> <y1> <x2> <y2> [<hold>]
#   mouse-drag.sh --check <stem> <name> moves|stays <x1> <y1> <x2> <y2>
#                 prints "<stem>-check <name>: ok|FAIL": ok when the window moves with the
#                 pointer (moves) or keeps its place (stays)
# With SHOT=<file>, it saves a screenshot of the screen before the release.
set -uo pipefail

# GTK draws a frame of 5 pixels around the content (X11 without a compositor).
FRAME=5

check=''
if [[ "$1" == --check ]]; then
    check="$2-check $3" want="$4"
    shift 4
fi
window=$(xdotool search --onlyvisible --class kukka | tail -1)
eval "$(xdotool getwindowgeometry --shell "$window")"
before="$X,$Y"
at() { echo $(($1 < 0 ? X + WIDTH - FRAME + $1 : X + FRAME + $1)) $((Y + FRAME + $2)); }
read -r x1 y1 <<< "$(at "$1" "$2")"
read -r x2 y2 <<< "$(at "$3" "$4")"
xdotool mousemove "$x1" "$y1"
sleep 0.3
xdotool mousedown 1
for i in $(seq 20); do
    sleep 0.05
    xdotool mousemove $((x1 + (x2 - x1) * i / 20)) $((y1 + (y2 - y1) * i / 20))
done
sleep "${5:-0.3}"
[[ -z "${SHOT:-}" ]] || xwd -root -silent | magick xwd:- "png:$SHOT"
xdotool mouseup 1
sleep 0.5
[[ -n "$check" ]] || exit 0

eval "$(xdotool getwindowgeometry --shell "$window")"
moved=$([[ "$X,$Y" == "$before" ]] && echo stays || echo moves)
[[ "$moved" == "$want" ]] && result=ok || result=FAIL
echo "$check: $result ($before to $X,$Y)"
