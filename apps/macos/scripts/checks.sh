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

# Programs outlive the app (`[restore] processes`, on by default): the pty daemon owns the
# terminals. A shell with a program waiting for input survives a quit (`quit:keep`, as the
# user quits; a plain `quit` ends the programs so that runs leave none behind); the next
# run with the same state directory shows the same shell with its screen, and the program
# answers. Closing a pane still ends its program, and after the last quit neither the
# daemon nor a shell is left.
rm -rf "$KUKKA_STATE_DIR"
daemons() { pgrep -f "kukka-ptyd --socket $KUKKA_STATE_DIR/" || true; }
"$here/smoke.sh" - <<STEPS
wait:1
type:clear; echo "shell=\$\$"; sh -c 'echo "inner=\$\$"; read word; echo "got-\$word-\$PPID"'
enter
wait:1
ax:$tmp/ax.txt
quit:keep
STEPS
shell=$(screen | sed -n 's/^shell=\([0-9][0-9]*\).*/\1/p' | head -1)
inner=$(screen | sed -n 's/^inner=\([0-9][0-9]*\).*/\1/p' | head -1)
[[ -n $shell && -n $inner ]] || fail "processes: the shell did not report its pids: $(screen | tr '\n' ' ')"
kill -0 "$shell" 2>/dev/null || fail "processes: the shell ($shell) ended with the app"
kill -0 "$inner" 2>/dev/null || fail "processes: the program ($inner) ended with the app"
[[ -n $(daemons) ]] || fail "processes: no pty daemon serves $KUKKA_STATE_DIR"
grep -q '^process = ' "$KUKKA_STATE_DIR/kukka/session.toml" \
  || fail "processes: the saved session names no daemon session: $(cat "$KUKKA_STATE_DIR/kukka/session.toml")"
if ls "$KUKKA_STATE_DIR"/kukka/*.snapshot >/dev/null 2>&1; then fail "processes: the screen was written to disk"; fi
"$here/smoke.sh" - <<STEPS
wait:1.5
ax:$tmp/ax-restored.txt
type:again
enter
wait:0.8
type:echo "now=\$\$"
enter
wait:0.8
ax:$tmp/ax.txt
core:split:right
wait:0.8
type:sleep 4321
enter
wait:0.8
core:close_pane
wait:1.5
type:echo "sleeps-\$(pgrep -f 'sleep 4321' | wc -l | tr -d ' ')-left"
enter
wait:0.8
ax:$tmp/ax-closed.txt
notifications:$tmp/log.txt
quit
STEPS
restored=$(sed -n '/^value:/,$p' "$tmp/ax-restored.txt")
grep -q "^shell=$shell" <<<"$restored" && grep -q "^inner=$inner" <<<"$restored" \
  || fail "processes: the screen did not come back: $(tr '\n' ' ' <<<"$restored")"
screen | grep -q "^got-again-$shell" || fail "processes: the program did not carry on: $(screen | tr '\n' ' ')"
screen | grep -q "^now=$shell" || fail "processes: the pane is not attached to shell $shell: $(screen | tr '\n' ' ')"
grep -q 'Close this pane? sleep is still running' "$tmp/log.txt" \
  || fail "processes: closing the pane did not ask about sleep: $(cat "$tmp/log.txt")"
sed -n '/^value:/,$p' "$tmp/ax-closed.txt" | grep -q '^sleeps-0-left' \
  || fail "processes: closing the pane did not end its program: $(tr '\n' ' ' < "$tmp/ax-closed.txt")"
for _ in $(seq 50); do
  if [[ -z $(daemons) ]] && ! kill -0 "$shell" 2>/dev/null; then break; fi
  sleep 0.1
done
if kill -0 "$shell" 2>/dev/null; then fail "processes: the shell ($shell) outlived quit"; fi
[[ -z $(daemons) ]] || fail "processes: a pty daemon was left behind: $(daemons | tr '\n' ' ')"
echo "checks: programs outlive the app ok (shell $shell)"
