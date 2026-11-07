#!/usr/bin/env bash
# Input latency of Kukka.app (docs/performance.md): keypress to Metal presentedTime, via
# the `latency:<count>:<path>` DebugAutomation step on the release-optimized bench build in
# no-focus smoke mode. Two runs, each measuring both wake-draw settings (KUKKA_WAKE_DRAW off
# and on) in alternating blocks:
#   idle  `cat` in one pane
#   busy  the same with `yes` running in a split next to it
# Usage: apps/macos/scripts/latency.sh [--no-build] [samples, default 200]
# KUKKA_APP runs another build (an older one, for before/after numbers) without building.
# Output: target/macos/latency/<timestamp>/<run>-wake<0|1>.txt ("frame_ms present_ms" lines).
set -euo pipefail
source "$(dirname "$0")/host-gui-guard.sh" # GUI runs happen in the VM (scripts/vm.sh)
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
if [[ ${1:-} == --no-build ]]; then shift; elif [[ -z ${KUKKA_APP:-} ]]; then "$pkg/scripts/bundle.sh" bench >/dev/null; fi
samples=${1:-200}
out=$repo/target/macos/latency/$(date +%Y%m%d-%H%M%S)
mkdir -p "$out"
config=$out/config.toml
printf '[terminal]\ncursor_blink = false\n' > "$config"
export KUKKA_APP=${KUKKA_APP:-$repo/target/macos/app/bench/Kukka.app} KUKKA_CONFIG=$config KUKKA_STATE_DIR=$out/state
# Minutes of runs: the user switching between their own apps meanwhile is not a failure.
export KUKKA_SMOKE_USER_SWITCHES=1

# Both wake-draw settings in one launch per scenario, in alternating blocks of 20 samples, so
# whatever else the machine does meanwhile affects both alike.
blocks=$(( (samples + 19) / 20 ))
measure() {
  local run=$1 i
  for i in $(seq 1 "$blocks"); do
    printf 'wakedraw:0\nlatency:20:%s\nwakedraw:1\nlatency:20:%s\n' "$out/$run-wake0.txt" "$out/$run-wake1.txt"
  done
}
"$pkg/scripts/smoke.sh" - <<STEPS
wait:1
type:cat
enter
wait:0.5
$(measure idle)
quit
STEPS
"$pkg/scripts/smoke.sh" - <<STEPS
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
$(measure busy)
quit
STEPS
# Percentiles of key event to frame on screen (column 2) and to frame built (column 1).
for f in "$out"/*-wake?.txt; do
  for col in 2 1; do
    sort -n -k"$col" "$f" | awk -v c="$col" -v name="$(basename "$f" .txt)" '
      function q(p,  i) { i = int(p * NR + 0.999999); return v[i < 1 ? 1 : i] }
      { v[NR] = $c }
      END { if (NR) printf "%-11s %s p50 %.2f p90 %.2f p99 %.2f max %.2f ms (n %d)\n", name,
            (c == 2 ? "on screen" : "built    "), q(0.5), q(0.9), q(0.99), v[NR], NR }'
  done
done | tee "$out/summary.txt"
echo "$out"
