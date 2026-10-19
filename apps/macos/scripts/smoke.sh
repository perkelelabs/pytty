#!/usr/bin/env bash
# Runs the debug app with a DebugAutomation script (one step per line, see
# Sources/Kukka/App/DebugAutomation.swift) without activating it, so it never takes the
# keyboard focus from whoever is using the machine.
#   apps/macos/scripts/smoke.sh steps.txt     or     ... | apps/macos/scripts/smoke.sh -
set -euo pipefail
repo=$(cd "$(dirname "$0")/../../.." && pwd)
app=${KUKKA_APP:-$repo/target/macos/app/debug/Kukka.app}
script=$(cat "${1:--}")
KUKKA_DEBUG_SCRIPT="$script" "$app/Contents/MacOS/Kukka"
