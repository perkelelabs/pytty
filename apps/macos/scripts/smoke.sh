#!/usr/bin/env bash
# Runs the debug app with a DebugAutomation script (one step per line, see
# Sources/Kukka/App/DebugAutomation.swift). The app runs as an accessory app that never
# activates or takes key status (FocusPolicy), so it cannot take the keyboard from whoever
# is using the machine. Fails if the frontmost app changed or the app reported a focus leak.
#   apps/macos/scripts/smoke.sh steps.txt     or     ... | apps/macos/scripts/smoke.sh -
set -euo pipefail
repo=$(cd "$(dirname "$0")/../../.." && pwd)
app=${KUKKA_APP:-$repo/target/macos/app/debug/Kukka.app}
script=$(cat "${1:--}")

# Bundle id of the frontmost app; empty while there is none (e.g. mid app switch).
frontmost() {
  local id
  for _ in 1 2 3 4 5; do
    # Not fatal under `set -e`: lsappinfo fails while no app is frontmost.
    id=$(lsappinfo info -only bundleid "$(lsappinfo front)" | sed -n 's/.*="\(.*\)"/\1/p') || id=
    [[ -n $id ]] && { echo "$id"; return; }
    sleep 0.1
  done
}

# iTerm2 import reads the test fixture, never the user's iTerm2 settings.
export KUKKA_ITERM2_DIR=${KUKKA_ITERM2_DIR:-$repo/crates/kukka-core/tests/fixtures/iterm2}

before=$(frontmost)
status=0
KUKKA_DEBUG_SCRIPT="$script" "$app/Contents/MacOS/Kukka" || status=$?
after=$(frontmost)

if [[ $status -eq 3 ]]; then
  echo "smoke: FAIL, the app became active (focus stolen)" >&2
  exit 3
fi
if [[ -n $before && -n $after && $before != "$after" ]]; then
  echo "smoke: FAIL, frontmost app changed: $before -> $after" >&2
  exit 4
fi
[[ -n $before && -n $after ]] || echo "smoke: warning, no frontmost app to compare" >&2
exit "$status"
