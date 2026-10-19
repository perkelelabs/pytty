#!/usr/bin/env bash
# Input latency of Kukka.app (docs/performance.md): keypress to Metal presentedTime, via
# the `latency:<count>:<path>` DebugAutomation step on the release-optimized bench build in
# no-focus smoke mode. For each wake-draw setting (KUKKA_WAKE_DRAW off, then on) two runs:
#   idle  `cat` in one pane
#   busy  the same with `yes` running in a split next to it
# Usage: apps/macos/scripts/latency.sh [--no-build] [samples, default 200]
# Output: target/macos/latency/<timestamp>/<run>-wake<0|1>.txt ("frame_ms present_ms" lines).
set -euo pipefail
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
[[ ${1:-} == --no-build ]] && { shift; } || "$pkg/scripts/bundle.sh" bench >/dev/null
samples=${1:-200}
out=$repo/target/macos/latency/$(date +%Y%m%d-%H%M%S)
mkdir -p "$out"
config=$out/config.toml
printf '[terminal]\ncursor_blink = false\n' > "$config"
export KUKKA_APP=$repo/target/macos/app/bench/Kukka.app KUKKA_CONFIG=$config KUKKA_STATE_DIR=$out/state

for wake in 0 1; do
  KUKKA_WAKE_DRAW=$wake "$pkg/scripts/smoke.sh" - <<STEPS
wait:1
type:cat
enter
wait:0.5
latency:$samples:$out/idle-wake$wake.txt
quit
STEPS
  KUKKA_WAKE_DRAW=$wake "$pkg/scripts/smoke.sh" - <<STEPS
wait:1
core:split:right
wait:0.8
type:yes
enter
wait:0.5
core:focus_pane:left
wait:0.3
type:cat
enter
wait:0.5
latency:$samples:$out/busy-wake$wake.txt
quit
STEPS
done
echo "$out"
