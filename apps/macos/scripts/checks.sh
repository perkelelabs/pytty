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
state() { awk -v n="$1" '/^---/ { i++ } i == n' "$tmp/pin.txt"; }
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
