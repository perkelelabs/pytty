#!/usr/bin/env bash
# Runs the debug app with a DebugAutomation script (one step per line, see
# Sources/Kukka/App/DebugAutomation.swift). The app runs as an accessory app that never
# activates or takes key status (FocusPolicy), so it cannot take the keyboard from whoever
# is using the machine. Fails if the frontmost app changed or the app reported a focus leak.
# Long runs (benchmarks) set KUKKA_SMOKE_USER_SWITCHES=1: the user switching between their
# own apps meanwhile is then only a warning; Kukka itself frontmost still fails.
#   apps/macos/scripts/smoke.sh steps.txt     or     ... | apps/macos/scripts/smoke.sh -
set -euo pipefail
source "$(dirname "$0")/host-gui-guard.sh" # GUI runs happen in the VM (scripts/vm.sh)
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
# With no app active (loginwindow frontmost: a session just logged in, or the frontmost app
# quit and nothing took over, as when vm.sh ends the apps restored at login), macOS makes
# the first app that shows a window active and its window key: Kukka, accessory or not. So
# some app must be active first; Finder is there in every session.
if [[ -z $before || $before == com.apple.loginwindow ]]; then
  open -a Finder
  for _ in $(seq 50); do
    before=$(frontmost)
    [[ -z $before || $before == com.apple.loginwindow ]] || break
    sleep 0.1
  done
  [[ -n $before && $before != com.apple.loginwindow ]] \
    || { echo "smoke: FAIL, no app is active and Finder did not become active: Kukka would take the focus" >&2; exit 4; }
fi
status=0
KUKKA_DEBUG_SCRIPT="$script" "$app/Contents/MacOS/Kukka" || status=$?
after=$(frontmost)

if [[ $status -eq 3 ]]; then
  echo "smoke: FAIL, the app became active (focus stolen)" >&2
  exit 3
fi
if [[ $status -eq 5 ]]; then
  echo "smoke: FAIL, an until: step's condition did not hold in time (the app's log above says which)" >&2
  exit 5
fi
if [[ $after == dev.kukka.Kukka ]]; then
  echo "smoke: FAIL, Kukka is the frontmost app" >&2
  exit 4
fi
if [[ -n $before && -n $after && $before != "$after" ]]; then
  if [[ -n ${KUKKA_SMOKE_USER_SWITCHES:-} ]]; then
    echo "smoke: warning, frontmost app changed (the user switched apps): $before -> $after" >&2
  else
    echo "smoke: FAIL, frontmost app changed: $before -> $after" >&2
    exit 4
  fi
fi
[[ -n $before && -n $after ]] || echo "smoke: warning, no frontmost app to compare" >&2
exit "$status"
