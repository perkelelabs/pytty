#!/usr/bin/env bash
# Behaviour checks with assertions, each a focus-safe smoke run (scripts/smoke.sh) of the
# debug app with a private config and state directory. Exits non-zero on the first failure.
#   apps/macos/scripts/checks.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export KUKKA_CONFIG=$tmp/config.toml KUKKA_STATE_DIR=$tmp/state
: > "$KUKKA_CONFIG"

fail() { echo "checks: FAIL, $1" >&2; exit 1; }

# The pane's screen as the accessibility value (one line per row).
screen() { sed -n '/^value:/,$p' "$tmp/ax.txt"; }

# Ctrl-C interrupts the foreground program: the shell must give the pane a controlling
# terminal, or SIGINT never reaches `sleep`.
"$here/smoke.sh" - <<STEPS
wait:1
type:clear; sleep 100; echo "sleep-ended:\$?"
enter
wait:1
ctrl:c
wait:1
ax:$tmp/ax.txt
quit
STEPS
screen | grep -q 'sleep-ended:130' || fail "ctrl-c did not interrupt sleep: $(screen | tr '\n' ' ')"
echo "checks: ctrl-c ok"
