#!/usr/bin/env bash
# Behaviour checks with assertions, each a focus-safe smoke run (scripts/smoke.sh) of the
# debug app with a private config and state directory. Exits non-zero on the first failure.
#   apps/macos/scripts/checks.sh
set -euo pipefail
source "$(dirname "$0")/host-gui-guard.sh" # GUI runs happen in the VM (scripts/vm.sh)
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export KUKKA_CONFIG=$tmp/config.toml KUKKA_STATE_DIR=$tmp/state
: > "$KUKKA_CONFIG"

fail() { echo "checks: FAIL, $1" >&2; exit 1; }

# The n-th state a script's `layout:` steps wrote to a file.
block() { awk -v n="$2" '/^---/ { i++ } i == n' "$1"; }

# The pane's screen as the accessibility value (one line per row).
screen() { sed -n '/^value:/,$p' "$tmp/ax.txt"; }

# Ctrl-C interrupts the foreground program: the shell must give the pane a controlling
# terminal, or SIGINT never reaches `sleep`. (The status is read by a separate command: a
# shell drops the rest of a command line interrupted by Ctrl-C.)
"$here/smoke.sh" - <<STEPS
wait:1
type:clear; sleep 100
enter
wait:1
ctrl:c
wait:0.5
type:echo "sleep-ended:\$?"
enter
wait:0.5
ax:$tmp/ax.txt
quit
STEPS
screen | grep -q 'sleep-ended:130' || fail "ctrl-c did not interrupt sleep: $(screen | tr '\n' ' ')"
echo "checks: ctrl-c ok"

# Closing a pane that runs a program asks first and names the program (the core's
# ConfirmClose; smoke runs log the question, then close).
"$here/smoke.sh" - <<STEPS
wait:1
core:split:right
wait:0.8
type:sleep 100
enter
wait:1
core:close_pane
wait:0.5
notifications:$tmp/log.txt
quit
STEPS
grep -q 'Close this pane? sleep is still running' "$tmp/log.txt" \
  || fail "close confirmation did not name sleep: $(cat "$tmp/log.txt")"
echo "checks: close confirmation ok"

# Closing a pane while another prints: the panes that stay get frames of their new size
# (an older frame would show scaled to the view, the text stretched), no frame is given up
# for want of a drawable, and the main thread never waits for a render thread (a beach
# ball). The app's log (stderr here) tells: the renderer logs skipped frames, the stall
# watchdog a main thread blocked for 2 s.
{
  echo "wait:1.5"
  echo 'type:yes "64 bytes from 9.9.9.9: icmp_seq=32118 ttl=55 time=18.311 ms"'
  echo "enter"
  echo "wait:1"
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    printf '%s\n' core:split:right wait:0.35 core:close_pane wait:0.35 core:split:down wait:0.2 core:close_pane wait:0.2
  done
  echo "core:split:right"
  echo "wait:0.5"
  echo "frames:$tmp/frames-split.txt"
  echo "core:close_pane"
  echo "wait:0.5"
  echo "frames:$tmp/frames.txt"
  echo "ctrl:c"
  echo "wait:0.5"
  echo "quit"
} | "$here/smoke.sh" - 2> "$tmp/close.log" || { cat "$tmp/close.log" >&2; fail "closing panes under output: the run failed"; }
cat "$tmp/close.log" >&2
[[ $(wc -l < "$tmp/frames-split.txt") -eq 2 && $(wc -l < "$tmp/frames.txt") -eq 1 ]] \
  || fail "closing panes under output: expected 2 panes, then 1: $(cat "$tmp/frames-split.txt" "$tmp/frames.txt")"
awk '{ if ($4 != $6 || $6 == "0x0") bad = 1 } END { exit bad }' "$tmp/frames-split.txt" "$tmp/frames.txt" \
  || fail "a pane shows a frame of another size than its view: $(cat "$tmp/frames-split.txt" "$tmp/frames.txt" | tr '\n' ';')"
! grep -q 'frame skipped' "$tmp/close.log" || fail "a frame was skipped for want of a drawable"
! grep -q 'main thread blocked' "$tmp/close.log" || fail "the main thread was blocked while panes closed"
! grep -q 'closing pane .* took' "$tmp/close.log" || fail "closing a pane made the main thread wait"
echo "checks: closing panes under output ok ($(grep -c 'main thread was busy' "$tmp/close.log" || true) slow main thread turns)"

# A pinned pane (pin_pane) has one view, and it is in the tab on screen: after pinning, in a
# new tab, after core and native tab switches, while another pane is zoomed, with the focus
# moving in and out of it. Unpinning puts it back into the tab's own panes.
"$here/smoke.sh" - <<STEPS
wait:1
core:split:down
wait:0.5
core:pin_pane
wait:0.3
layout:$tmp/pin.txt
core:new_tab
wait:0.6
layout:$tmp/pin.txt
core:previous_tab
wait:0.3
layout:$tmp/pin.txt
core:next_tab
wait:0.3
layout:$tmp/pin.txt
native:nexttab
wait:0.3
layout:$tmp/pin.txt
core:focus_pane:down
wait:0.2
layout:$tmp/pin.txt
core:focus_pane:up
wait:0.2
core:split:right
wait:0.5
core:toggle_zoom
wait:0.3
layout:$tmp/pin.txt
core:focus_pane:down
wait:0.2
core:pin_pane
wait:0.3
layout:$tmp/pin.txt
notifications:$tmp/log.txt
quit
STEPS
# Every state: "pinned pane2 in tab <shown> selected <on screen> frame x,y WxH of ...".
pins=$(grep -c '^  pinned pane2 ' "$tmp/pin.txt" || true)
[[ $pins -eq 7 ]] || fail "pinned pane missing from a state ($pins of 7): $(cat "$tmp/pin.txt")"
awk '/^  pinned/ { split($10, size, "x"); if ($5 != $7 || size[1] < 100 || size[2] < 50) bad = 1 } END { exit bad }' \
  "$tmp/pin.txt" || fail "pinned pane not in the tab on screen, or without a size: $(cat "$tmp/pin.txt")"
state() { block "$tmp/pin.txt" "$1"; }
[[ $(grep '^  pinned' "$tmp/pin.txt" | awk '{ printf "%s ", $5 }') == "1 2 1 2 1 1 1 " ]] \
  || fail "pinned pane did not follow the tab switches: $(cat "$tmp/pin.txt")"
state 6 | grep -q 'focus pane2 responder pane2' || fail "focus did not move into the pinned pane: $(state 6)"
state 7 | grep -q 'focus pane4 responder pane4 zoomed \["pane4"' || fail "zoom did not keep the pinned pane: $(state 7)"
state 8 | grep -q 'panes \["pane1+pane4+pane2"' || fail "unpinning did not put the pane back: $(state 8)"
state 8 | grep -q pinned && fail "still pinned after unpinning: $(state 8)"
# The native tab click moved the view at once, not only when the core answered.
[[ $(tail -1 "$tmp/log.txt") == "pinned pane2 to tab 1 (native tab)" ]] \
  || fail "native tab click did not take the pinned pane along: $(cat "$tmp/log.txt")"
echo "checks: pinned pane ok"

# Split a bottom-docked pane. Both terminal views must occupy distinct rectangles in
# the selected native tab, with both pin buttons lit, before and after a tab switch.
rm -rf "$KUKKA_STATE_DIR"
"$here/smoke.sh" - <<STEPS
wait:1
core:split:down
wait:0.4
bar:pin
core:new_tab
wait:0.5
core:focus_pane:down
wait:0.3
menu:$tmp/pin-split-menu.txt
core:split:right
wait:0.5
layout:$tmp/pin-split.txt
native:nexttab
wait:0.5
layout:$tmp/pin-split.txt
quit
STEPS
awk '/^ +Split Right( |$)/ { count++; if (/disabled/) bad = 1 } END { exit !(count == 2 && !bad) }' \
  "$tmp/pin-split-menu.txt" || fail "Split Right unavailable in Shell or context menu"
for state in 1 2; do
  tab=$((3 - state))
  block "$tmp/pin-split.txt" "$state" | awk -v tab="$tab" '
    $1 == "pinned" && ($2 == "pane2" || $2 == "pane4") {
      split($9, pos, ","); split($10, size, "x")
      if ($5 != tab || $7 != tab || size[1] < 100 || size[2] < 50) bad = 1
      x[$2] = pos[1]; y[$2] = pos[2]; width[$2] = size[1]
    }
    ($1 == "pane2" || $1 == "pane4") && $8 == "on" { lit[$1] = 1 }
    END {
      exit !(length(x) == 2 && length(lit) == 2 && !bad &&
             y["pane2"] == y["pane4"] && x["pane4"] >= x["pane2"] + width["pane2"])
    }' || fail "pinned split in tab $tab: $(block "$tmp/pin-split.txt" "$state")"
done
echo "checks: pinned split ok"

# Pinning, unpinning and swapping leave the keyboard focus where it was (core and first
# responder), whether the pane that moves has it or not; clicks still move it both ways.
rm -rf "$KUKKA_STATE_DIR"
"$here/smoke.sh" - <<STEPS
wait:1
core:split:right
wait:0.5
core:pin_pane
wait:0.5
layout:$tmp/pin-focus.txt
type:echo \$KUKKA_PANE > $tmp/typed-pinned.txt
enter
wait:0.5
click:1:0.5,0.5
wait:0.3
layout:$tmp/pin-focus.txt
click:2:0.98,-0.02
wait:0.5
layout:$tmp/pin-focus.txt
core:split:down
wait:0.5
click:2:0.98,-0.02
wait:0.5
layout:$tmp/pin-focus.txt
core:pin_pane
wait:0.5
layout:$tmp/pin-focus.txt
type:echo \$KUKKA_PANE > $tmp/typed-swapped.txt
enter
wait:0.5
click:1:0.5,0.5
wait:0.3
layout:$tmp/pin-focus.txt
click:3:0.5,0.5
wait:0.3
layout:$tmp/pin-focus.txt
quit
STEPS
focus() { block "$tmp/pin-focus.txt" "$1" | grep -o 'focus pane[0-9]* responder pane[0-9]*' | head -1; }
# State: what happened just before it, and where the focus must be.
for want in "1 pinned the focused pane: 2" "2 clicked the tab's pane: 1" "3 unpinned another pane: 1" \
            "4 pinned another pane: 3" "5 swapped the focused pane in: 3" "6 clicked the tab's pane: 1" \
            "7 clicked the pinned pane: 3"; do
  state=${want%% *} pane=${want##* } what=${want#* }
  [[ $(focus "$state") == "focus pane$pane responder pane$pane" ]] \
    || fail "focus after ${what%:*} is not on pane$pane: $(block "$tmp/pin-focus.txt" "$state")"
done
[[ $(cat "$tmp/typed-pinned.txt" 2>/dev/null) == 2 && $(cat "$tmp/typed-swapped.txt" 2>/dev/null) == 3 ]] \
  || fail "typing after pinning went elsewhere: $(cat "$tmp"/typed-*.txt 2>/dev/null | tr '\n' ' ')"
echo "checks: pinned focus ok"

# Multi input (broadcast_toggle, shift+cmd+I). Tab 1 has pane1 and pane2, pane3 is pinned,
# pane4 is tab 2. A short press: typing in pane1 reaches the tab's own panes only. Holding
# the shortcut opens the core's chooser over the state that was (the press does not leave it
# toggled off); "also pinned panes" adds pane3, "also other tabs" pane4; a short press stops.
# Every shell writes a file named after its pane, so the files tell who got the typing.
rm -rf "$KUKKA_STATE_DIR"
"$here/smoke.sh" - <<STEPS
wait:1
core:split:right
wait:0.6
core:split:down
wait:0.6
core:pin_pane
wait:0.5
core:new_tab
wait:0.8
core:select_tab:1
wait:0.4
click:1:0.5,0.5
wait:0.3
layout:$tmp/multi-layout.txt
key:cmd+shift+i
wait:0.3
type:: > $tmp/multi-short-\$KUKKA_PANE
enter
wait:0.5
hold:cmd+shift+i
wait:0.3
chooser:$tmp/chooser-tab.txt
choose:Pinned Panes
wait:0.3
type:: > $tmp/multi-pinned-\$KUKKA_PANE
enter
wait:0.5
hold:cmd+shift+i
wait:0.3
chooser:$tmp/chooser-pinned.txt
choose:Other Tabs
wait:0.3
type:: > $tmp/multi-tabs-\$KUKKA_PANE
enter
wait:0.5
key:cmd+shift+i
wait:0.3
chooser:$tmp/chooser-none.txt
type:: > $tmp/multi-off-\$KUKKA_PANE
enter
wait:0.5
notifications:$tmp/multi-log.txt
quit
STEPS
block "$tmp/multi-layout.txt" 1 | grep -q 'panes \["pane1+pane2", "pane4"\] active 0 .* focus pane1' \
  && block "$tmp/multi-layout.txt" 1 | grep -q '^  pinned pane3 ' \
  || fail "multi input: not two tabs and a pinned pane: $(cat "$tmp/multi-layout.txt")"
# The panes that got what was typed after each step.
got() { (cd "$tmp" && ls | sed -n "s/^multi-$1-//p" | sort | tr '\n' ' '); }
[[ $(got short) == "1 2 " ]] || fail "multi input: a short press reached panes '$(got short)', not the tab's 1 2"
[[ $(got pinned) == "1 2 3 " ]] || fail "multi input: with the pinned panes typing reached '$(got pinned)', not 1 2 3"
[[ $(got tabs) == "1 2 3 4 " ]] || fail "multi input: with the other tabs typing reached '$(got tabs)', not 1 2 3 4"
[[ $(got off) == "1 " ]] || fail "multi input: after stopping typing reached '$(got off)', not 1 alone"
chooser() {
  printf '%s\n' "Broadcast Input to All Panes in Tab$1" "Broadcast Input Also to Other Tabs of Window" \
    "Broadcast Input Also to Pinned Panes$2" "Broadcast Input to All Panes in All Windows" --- \
    "Broadcast Input Only From This Pane" --- "Stop Broadcasting Input"
}
[[ $(cat "$tmp/chooser-tab.txt") == "$(chooser " (on)" "")" ]] \
  || fail "multi input: the chooser of a held shortcut: $(cat "$tmp/chooser-tab.txt")"
[[ $(cat "$tmp/chooser-pinned.txt") == "$(chooser " (on)" " (on)")" ]] \
  || fail "multi input: the chooser does not show the pinned panes on: $(cat "$tmp/chooser-pinned.txt")"
[[ ! -s "$tmp/chooser-none.txt" ]] || fail "multi input: a short press opened the chooser: $(cat "$tmp/chooser-none.txt")"
# Each hold: the press runs the menu's item once, every repeat stops at the view (the core
# opens the chooser on the first), and the chooser was asked for once.
[[ $(grep -c '^key cmd+shift+i press: menu On$' "$tmp/multi-log.txt") -eq 4 \
  && $(grep -c '^key cmd+shift+i repeat: held$' "$tmp/multi-log.txt") -eq 6 \
  && $(grep -c '^broadcast chooser at pane1$' "$tmp/multi-log.txt") -eq 2 ]] \
  || fail "multi input: presses, repeats or choosers: $(cat "$tmp/multi-log.txt")"
! grep -q 'repeat: menu' "$tmp/multi-log.txt" || fail "multi input: a repeat ran the menu item again: $(cat "$tmp/multi-log.txt")"
echo "checks: multi input ok"

# A held shortcut that acts once per press: cmd+2 held on tab 1 selects tab 2 once, and held
# again on tab 2 does nothing. No repeat reaches the menu bar's key equivalents, which is
# what ran the item again and flashed the Window menu's title. (A smoke run has no menu bar
# to look at: it is an accessory app. The check is that the window swallows the repeats.) A
# shortcut that steps (cmd+g, Find Next) still repeats through the menu. The same with the
# keyboard focus in the find bar's field, where editing still repeats (cmd+z, Undo).
rm -rf "$KUKKA_STATE_DIR"
"$here/smoke.sh" - <<STEPS
wait:1
core:new_tab
wait:0.8
core:select_tab:1
wait:0.4
layout:$tmp/held.txt
hold:cmd+2
wait:0.4
layout:$tmp/held.txt
hold:cmd+2
wait:0.4
layout:$tmp/held.txt
hold:cmd+g
wait:0.2
notifications:$tmp/held-log.txt
find:x
wait:0.3
layout:$tmp/held.txt
hold:cmd+2
hold:cmd+z
wait:0.2
layout:$tmp/held.txt
notifications:$tmp/held-find-log.txt
quit
STEPS
active() { block "$tmp/held.txt" "$1" | sed -n 's/^window .* active \([0-9]*\) .*/\1/p'; }
[[ "$(active 1) $(active 2) $(active 3)" == "0 1 1" ]] \
  || fail "held cmd+2: tabs selected $(active 1) $(active 2) $(active 3), not 0 1 1: $(cat "$tmp/held.txt")"
[[ $(grep -c '^key cmd+2 press: menu Select Tab 2$' "$tmp/held-log.txt") -eq 2 \
  && $(grep -c '^key cmd+2 repeat: held$' "$tmp/held-log.txt") -eq 6 ]] \
  || fail "held cmd+2: the repeats were not swallowed before the menu: $(cat "$tmp/held-log.txt")"
! grep -q '^key cmd+2 repeat: menu' "$tmp/held-log.txt" || fail "held cmd+2 reached the menu bar: $(cat "$tmp/held-log.txt")"
[[ $(grep -c '^key cmd+g repeat: menu Find Next$' "$tmp/held-log.txt") -eq 3 ]] \
  || fail "held cmd+g does not repeat through the menu: $(cat "$tmp/held-log.txt")"
# In the find bar: the log from here on.
tail -n +"$(($(wc -l < "$tmp/held-log.txt") + 1))" "$tmp/held-find-log.txt" > "$tmp/held-find.txt"
block "$tmp/held.txt" 4 | grep -q 'focus pane2 responder -$' \
  || fail "held cmd+2 in the find bar: the find field does not have the keyboard: $(block "$tmp/held.txt" 4)"
[[ $(active 5) == 1 ]] || fail "held cmd+2 in the find bar: tab $(active 5) selected: $(block "$tmp/held.txt" 5)"
[[ $(grep -c '^key cmd+2 press: menu Select Tab 2$' "$tmp/held-find.txt") -eq 1 \
  && $(grep -c '^key cmd+2 repeat: held$' "$tmp/held-find.txt") -eq 3 ]] \
  || fail "held cmd+2 in the find bar: the repeats were not swallowed before the menu: $(cat "$tmp/held-find.txt")"
[[ $(grep -c '^key cmd+z repeat: menu Undo$' "$tmp/held-find.txt") -eq 3 ]] \
  || fail "held cmd+z in the find bar does not repeat: $(cat "$tmp/held-find.txt")"
echo "checks: held shortcuts ok"

# Pane title bars (window.pane_title_bars, "split" by default): a bar on every pane while
# more than one is on screen, inside the pane's frame, so the terminal and its grid are
# that much lower; the pin button pins and unpins; dragging a bar onto another pane moves
# the pane to the nearest side (other windows included), never onto itself or the pinned pane.
rm -rf "$KUKKA_STATE_DIR" # not the windows the check before left (session restore)
"$here/smoke.sh" - <<STEPS
wait:1
layout:$tmp/bars.txt
core:split:right
wait:0.6
type:printf '\\e]0;hello bar\\a'; sleep 100
enter
wait:0.5
layout:$tmp/bars.txt
bar:pin
wait:0.4
layout:$tmp/bars.txt
core:focus_pane:right
wait:0.2
menu:$tmp/menu.txt
core:focus_pane:left
wait:0.2
core:split:down
wait:0.6
bar:hover:3:0.5,0.5
bar:hover:2:0.5,0.5
bar:drop:1:0.1,0.5
wait:0.4
layout:$tmp/bars.txt
bar:drop:1:0.9,0.5
wait:0.4
layout:$tmp/bars.txt
bar:drop:1:0.5,0.1
wait:0.4
layout:$tmp/bars.txt
bar:drop:1:0.5,0.9
wait:0.4
layout:$tmp/bars.txt
core:toggle_zoom
wait:0.3
layout:$tmp/bars.txt
core:toggle_zoom
wait:0.2
core:focus_pane:right
wait:0.2
bar:pin
wait:0.4
core:toggle_zoom
wait:0.3
layout:$tmp/bars.txt
core:toggle_zoom
wait:0.2
core:new_window
wait:0.8
bar:drop:1:0.5,0.1
wait:0.6
layout:$tmp/bars.txt
notifications:$tmp/log.txt
quit
STEPS
# A pane's line: "  pane1 frame x,y WxH bar <h> pin <on|off|none> terminal x,y WxH grid CxR title ...".
pane() { block "$tmp/bars.txt" "$1" | awk -v p="$2" -v f="$3" '$1 == p { print $f }'; }
bars() { block "$tmp/bars.txt" "$1" | awk '$5 == "bar" { printf "%s:%s:%s ", $1, $6, $8 }'; }
rows() { pane "$1" "$2" 13 | cut -dx -f2; }
[[ $(bars 1) == "pane1:0:none " ]] || fail "a single pane has a title bar: $(block "$tmp/bars.txt" 1)"
[[ $(bars 2) == "pane1:22:off pane2:22:off " ]] || fail "split panes without title bars: $(block "$tmp/bars.txt" 2)"
[[ $(pane 2 pane1 10) == "0,22" && $(rows 2 pane1) -lt $(rows 1 pane1) ]] \
  || fail "the title bar is not taken from the terminal's grid: $(block "$tmp/bars.txt" 2)"
block "$tmp/bars.txt" 2 | grep -q 'pane2 .* title "hello bar"' || fail "title bar without the pane's title: $(block "$tmp/bars.txt" 2)"
[[ $(bars 3) == "pane1:22:off pane2:22:on " ]] || fail "pin button did not pin: $(block "$tmp/bars.txt" 3)"
block "$tmp/bars.txt" 3 | grep -q '^  pinned pane2 ' || fail "pin button did not pin: $(block "$tmp/bars.txt" 3)"
[[ $(grep -c 'Show Pane in All Tabs.* (on)' "$tmp/menu.txt") -eq 2 ]] \
  || fail "View and context menus do not check Show Pane in All Tabs: $(grep 'All Tabs' "$tmp/menu.txt")"
# pane3 dropped on each side of pane1: left, right, above, below.
[[ $(pane 4 pane3 3) == "0,0" && $(pane 4 pane1 3) == *",0" && $(pane 4 pane1 3) != "0,0" ]] || fail "drop left: $(block "$tmp/bars.txt" 4)"
[[ $(pane 5 pane1 3) == "0,0" && $(pane 5 pane3 3) == *",0" && $(pane 5 pane3 3) != "0,0" ]] || fail "drop right: $(block "$tmp/bars.txt" 5)"
[[ $(pane 6 pane3 3) == "0,0" && $(pane 6 pane1 3) == "0,"* && $(pane 6 pane1 3) != "0,0" ]] || fail "drop above: $(block "$tmp/bars.txt" 6)"
[[ $(pane 7 pane1 3) == "0,0" && $(pane 7 pane3 3) == "0,"* && $(pane 7 pane3 3) != "0,0" ]] || fail "drop below: $(block "$tmp/bars.txt" 7)"
grep -q '^bar: pane3 on pane3 rejected' "$tmp/log.txt" || fail "a pane can be dropped on itself: $(cat "$tmp/log.txt")"
grep -q '^bar: pane3 on pane2 rejected' "$tmp/log.txt" || fail "a pane can be dropped on the pinned pane: $(cat "$tmp/log.txt")"
# Zoomed next to the pinned pane the bars stay; zoomed alone (unpinned) they go.
[[ $(bars 8) == "pane3:22:off pane2:22:on " ]] || fail "zoom next to a pinned pane: $(block "$tmp/bars.txt" 8)"
[[ $(bars 9) == "pane2:0:none " ]] || fail "a zoomed pane has a title bar: $(block "$tmp/bars.txt" 9)"
# The new window's pane went above pane1, and its window closed.
[[ $(block "$tmp/bars.txt" 10 | grep -c '^window') -eq 1 && $(pane 10 pane4 3) == "0,0" && $(pane 10 pane1 3) == "0,"* ]] \
  || fail "drop from another window: $(block "$tmp/bars.txt" 10)"
echo "checks: pane title bars ok"

# pane_title_bars = "always": a single pane has the bar too, and a new window is that much
# taller, so its grid is the configured one.
want=$(pane 1 pane1 13)
printf '[window]\npane_title_bars = "always"\n' > "$KUKKA_CONFIG"
rm -rf "$KUKKA_STATE_DIR"
"$here/smoke.sh" - <<STEPS
wait:1
layout:$tmp/always.txt
quit
STEPS
: > "$KUKKA_CONFIG"
block "$tmp/always.txt" 1 | grep -q "pane1 .* bar 22 pin off .* grid $want " \
  || fail "always: no title bar, or the window does not fit the grid $want: $(cat "$tmp/always.txt")"
echo "checks: pane title bars always ok"
