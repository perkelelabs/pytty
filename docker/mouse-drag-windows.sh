#!/usr/bin/env bash
# Drags a tab with the mouse from one kukka window to another (COMPOSITOR=x11, see
# session.sh). It puts window <to> at 0,0 and window <from> at 560,380 over it, clicks at
# <cx> <cy> of the content of <from> (the selected tab: after an earlier tab drag, the next
# press on a tab moves the window), presses at <x1> <y1> of <from>, moves in steps to
# <x2> <y2> of the content of <to> and releases. It prints "<check>: ok|FAIL": ok when
# <from> keeps its place (the press dragged a tab, not the window).
#   mouse-drag-windows.sh <check> <from> <to> <cx> <cy> <x1> <y1> <x2> <y2>
# <from> and <to> are X window ids.
set -uo pipefail

# GTK draws a frame of 5 pixels around the content (X11 without a compositor).
FRAME=5

check=$1 from=$2 to=$3
shift 3
xdotool windowmove "$to" 0 0
xdotool windowmove "$from" 560 380
xdotool windowraise "$from"
sleep 0.5
eval "$(xdotool getwindowgeometry --shell "$from")"
fx=$X fy=$Y
eval "$(xdotool getwindowgeometry --shell "$to")"
xdotool mousemove $((fx + FRAME + $1)) $((fy + FRAME + $2))
sleep 0.3
xdotool click 1
sleep 0.5
x1=$((fx + FRAME + $3)) y1=$((fy + FRAME + $4))
x2=$((X + FRAME + $5)) y2=$((Y + FRAME + $6))
xdotool mousemove "$x1" "$y1"
sleep 0.3
xdotool mousedown 1
for i in $(seq 20); do
    sleep 0.05
    xdotool mousemove $((x1 + (x2 - x1) * i / 20)) $((y1 + (y2 - y1) * i / 20))
done
sleep 0.6
[[ -z "${SHOT:-}" ]] || xwd -root -silent | magick xwd:- "png:$SHOT"
xdotool mouseup 1
sleep 0.8

# The window can close when its last tab moves.
if geometry=$(xdotool getwindowgeometry --shell "$from" 2>/dev/null); then
    eval "$geometry"
    [[ "$X,$Y" == "$fx,$fy" ]] && result=ok || result=FAIL
    echo "$check: $result (window at $fx,$fy before, $X,$Y after)"
else
    echo "$check: ok (window closed)"
fi
