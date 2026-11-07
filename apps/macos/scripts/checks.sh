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
