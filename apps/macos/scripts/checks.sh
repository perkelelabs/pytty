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

# The `windows:` line of a panel, by its window controller's class.
panel() { grep "controller $1 " "$tmp/windows.txt" || true; }

# Escape in the empty search field closes Find in All Panes. A regression check only: it
# also passes without the search field's onKeyPress(.escape), because the field editor then
# sends cancelOperation: and the closable panel clicks its own close button (seen in the
# VM). It fails only if Escape stops closing the panel at all.
"$here/smoke.sh" - <<STEPS
wait:1
findall:
wait:0.5
escape
wait:0.5
windows:$tmp/windows.txt
quit
STEPS
panel GlobalFindController | grep -q 'visible false' \
  || fail "escape did not close the empty find in all panes: $(panel GlobalFindController)"
echo "checks: escape closes empty find in all panes ok"

# Escape with a pattern closes the panel and ends every search. The searches are read from
# the core (`searches:`, what the panes draw their highlights from), not from snapshots: a
# snapshot is what the window server last composited, and in a busy VM that can stay a
# frame behind the pane for seconds (seen: highlights the pane had rendered missing from a
# snapshot, and highlights it had removed still in snapshots 4 s later). Like the check
# above, a regression check only.
"$here/smoke.sh" - <<STEPS
wait:1
type:echo needle-one
enter
wait:0.5
findall:needle
wait:0.5
searches:$tmp/searching.txt
escape
wait:0.5
windows:$tmp/windows.txt
searches:$tmp/searches.txt
quit
STEPS
panel GlobalFindController | grep -q 'visible false' \
  || fail "escape did not close find in all panes: $(panel GlobalFindController)"
grep -Eq '^pane [0-9]+ matches [1-9]' "$tmp/searching.txt" \
  || fail "find in all panes found no match: $(cat "$tmp/searching.txt" 2>/dev/null || echo no searches: output)"
[[ -f $tmp/searches.txt && ! -s $tmp/searches.txt ]] \
  || fail "escape left searches in the panes: $(cat "$tmp/searches.txt" 2>/dev/null || echo no searches: output)"
echo "checks: escape closes find in all panes and ends the search ok"

# Escape still closes the command palette.
"$here/smoke.sh" - <<STEPS
wait:1
palette:new
wait:0.5
escape
wait:0.5
windows:$tmp/windows.txt
quit
STEPS
panel CommandPaletteController | grep -q 'visible false' \
  || fail "escape did not close the command palette: $(panel CommandPaletteController)"
echo "checks: escape closes the command palette ok"

# Escape in a pane still goes to the program (cat -v echoes ESC as ^[) and shows no panel.
"$here/smoke.sh" - <<STEPS
wait:1
type:clear; cat -v
enter
wait:0.5
escape
enter
wait:0.5
ax:$tmp/ax.txt
windows:$tmp/windows.txt
ctrl:c
quit
STEPS
screen | grep -q '^\^\[ *$' || fail "escape did not reach the pane: $(screen | tr '\n' ' ')"
if grep -E 'controller (GlobalFind|CommandPalette)Controller ' "$tmp/windows.txt" | grep -q 'visible true'; then
  fail "escape in a pane showed a panel: $(cat "$tmp/windows.txt")"
fi
echo "checks: escape in a pane ok"

# Find in All Panes keeps its shortcut, Cmd+Shift+F (18: the shift and command bits of the
# modifier mask, as `menu:` writes them).
"$here/smoke.sh" - <<STEPS
wait:1
menu:$tmp/menu.txt
quit
STEPS
grep -q '^ *Find in All Panes \[18:"f"\]' "$tmp/menu.txt" \
  || fail "find in all panes is not cmd+shift+f: $(grep 'Find in All Panes' "$tmp/menu.txt" || true)"
echo "checks: find in all panes shortcut ok"
