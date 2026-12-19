#!/usr/bin/env bash
# Runs the debug app with a DebugAutomation script (one step per line, see
# Sources/PyTTY/App/DebugAutomation.swift). The app runs as an accessory app that never
# activates or takes key status (FocusPolicy), so it cannot take the keyboard from whoever
# is using the machine. Fails if the frontmost app changed or the app reported a focus leak.
# Long runs (benchmarks) set PYTTY_SMOKE_USER_SWITCHES=1: the user switching between their
# own apps meanwhile is then only a warning; PyTTY itself frontmost still fails.
# PYTTY_SMOKE_KEYBOARD=1 is a keyboard run (FocusPolicy.keyboard): the app activates and takes
# the keyboard. Only in the VM, also with PYTTY_ALLOW_HOST_GUI; the frontmost app is not compared.
#   apps/macos/scripts/smoke.sh steps.txt     or     ... | apps/macos/scripts/smoke.sh -
set -euo pipefail
source "$(dirname "$0")/host-gui-guard.sh" # GUI runs happen in the VM (scripts/vm.sh)
keyboard=
[[ ${PYTTY_SMOKE_KEYBOARD:-} != 1 ]] || keyboard=1
if [[ -n $keyboard && $(sysctl -n kern.hv_vmm_present 2>/dev/null) != 1 ]]; then
  echo "smoke: refusing a keyboard run (PYTTY_SMOKE_KEYBOARD) outside the VM" >&2
  exit 2
fi
repo=$(cd "$(dirname "$0")/../../.." && pwd)
app=${PYTTY_APP:-$repo/target/macos/app/debug/PyTTY.app}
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
export PYTTY_ITERM2_DIR=${PYTTY_ITERM2_DIR:-$repo/crates/pytty-core/tests/fixtures/iterm2}

before=$(frontmost)
# With no app active (loginwindow frontmost: a session just logged in, or the frontmost app
# quit and nothing took over, as when vm.sh ends the apps restored at login), macOS makes
# the first app that shows a window active and its window key: PyTTY, accessory or not. So
# some app must be active first; Finder is there in every session.
if [[ -z $before || $before == com.apple.loginwindow ]]; then
  open -a Finder
  for _ in $(seq 50); do
    before=$(frontmost)
    [[ -z $before || $before == com.apple.loginwindow ]] || break
    sleep 0.1
  done
  [[ -n $before && $before != com.apple.loginwindow ]] \
    || { echo "smoke: FAIL, no app is active and Finder did not become active: PyTTY would take the focus" >&2; exit 4; }
fi
status=0
if [[ -n $keyboard ]]; then
  # macOS turns down the activation of an app started in the background: Launch Services
  # activates it, as for a click in the Dock, once it has checked in (else `open` would
  # start a second one). Right after the check-in `open` can fail (error -600, seen once in
  # a full run; under `set -e` that ended the run while the app went on): it tries again,
  # and shows the error only when the last try fails.
  # The script waits for it with until:key:<window class>.
  PYTTY_DEBUG_SCRIPT="$script" "$app/Contents/MacOS/PyTTY" &
  pid=$!
  open_error=
  for _ in $(seq 100); do
    if [[ -n $(lsappinfo find pid=$pid) ]] && open_error=$(open -a "$app" 2>&1); then open_error=; break; fi
    sleep 0.1
  done
  [[ -z $open_error ]] || echo "$open_error" >&2
  wait "$pid" || status=$?
else
  PYTTY_DEBUG_SCRIPT="$script" "$app/Contents/MacOS/PyTTY" || status=$?
fi
after=$(frontmost)

if [[ $status -eq 3 ]]; then
  echo "smoke: FAIL, the app became active (focus stolen)" >&2
  exit 3
fi
if [[ $status -eq 5 ]]; then
  echo "smoke: FAIL, an until: step's condition did not hold in time (the app's log above says which)" >&2
  exit 5
fi
[[ -z $keyboard ]] || exit "$status"
if [[ $after == com.perkelelabs.PyTTY ]]; then
  echo "smoke: FAIL, PyTTY is the frontmost app" >&2
  exit 4
fi
if [[ -n $before && -n $after && $before != "$after" ]]; then
  if [[ -n ${PYTTY_SMOKE_USER_SWITCHES:-} ]]; then
    echo "smoke: warning, frontmost app changed (the user switched apps): $before -> $after" >&2
  else
    echo "smoke: FAIL, frontmost app changed: $before -> $after" >&2
    exit 4
  fi
fi
[[ -n $before && -n $after ]] || echo "smoke: warning, no frontmost app to compare" >&2
exit "$status"
