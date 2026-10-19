#!/usr/bin/env bash
# Performance check of Kukka.app (docs/performance.md). Runs the release-optimized "bench"
# build through DebugAutomation in no-focus smoke mode (it never takes the keyboard), in
# three separate launches:
#   A  throughput: cat of a 100 MB ASCII/ANSI-colour file and `seq 1 5000000`, render-thread
#      cost per tick, and a `sample` profile of every thread during sustained output
#   B  memory: footprint after 1M lines of scrollback with 1 pane, then 4 panes
#   C  idle CPU: 4 idle panes with a blinking cursor, over 10 s
#   D  4 panes with heavy output at once: per-tick cost and ticks per pane (does one busy
#      pane delay another?)
# Usage: apps/macos/scripts/bench.sh [--no-build]
# BENCH_PHASES=AD runs a subset (default ABCD); extra env (e.g. KUKKA_SHARED_RENDER_THREAD=1)
# is passed to the app.
# Output: target/macos/bench/<timestamp>/ (results.txt plus raw files).
set -euo pipefail

pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
bench=$repo/target/macos/bench
out=$bench/$(date +%Y%m%d-%H%M%S)
mkdir -p "$out"
app=$repo/target/macos/app/bench/Kukka.app
[[ ${1:-} == --no-build ]] || "$pkg/scripts/bundle.sh" bench >/dev/null

# 100 MB of shell-like output with 256-colour and truecolour SGR, deterministic.
data=$bench/ansi-100mb.txt
if [[ ! -f $data ]]; then
  python3 -I - "$data" <<'PY'
import random, sys
random.seed(42)
words = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor".split()
target, size = 100 * 1024 * 1024, 0
with open(sys.argv[1], "w") as f:
    while size < target:
        parts = []
        for _ in range(random.randint(4, 14)):
            w = random.choice(words)
            r = random.random()
            if r < 0.3:
                w = f"\x1b[38;5;{random.randint(0, 255)}m{w}\x1b[0m"
            elif r < 0.45:
                w = f"\x1b[1;38;2;{random.randint(0,255)};{random.randint(0,255)};{random.randint(0,255)}m{w}\x1b[0m"
            parts.append(w)
        line = " ".join(parts) + "\n"
        f.write(line)
        size += len(line.encode())
PY
fi

frontmost() { lsappinfo info -only bundleid "$(lsappinfo front)" | sed -n 's/.*="\(.*\)"/\1/p'; }
seconds() { awk -F: '{ if (NF == 3) print $1 * 3600 + $2 * 60 + $3; else print $1 * 60 + $2 }'; }

# Runs the app with a step script in the background; sets $pid.
launch() {
  local config=$1 script=$2
  KUKKA_CONFIG=$config KUKKA_DEBUG_SCRIPT="$script" "$app/Contents/MacOS/Kukka" >>"$out/app.log" 2>&1 &
  pid=$!
}
wait_for() { local f=$1; for _ in $(seq 1 6000); do [[ -f $f ]] && return; sleep 0.05; done; echo "timeout: $f" >&2; return 1; }

# The PTY alone, no terminal emulator: the floor any terminal is measured against.
floor_cat=$( { /usr/bin/time -p script -q /dev/null cat "$data" >/dev/null; } 2>&1 | awk '/real/ {print $2}')
floor_seq=$( { /usr/bin/time -p script -q /dev/null seq 1 5000000 >/dev/null; } 2>&1 | awk '/real/ {print $2}')

before=$(frontmost)
printf '' >"$out/config.toml"
printf '[terminal]\ncursor_blink = true\n' >"$out/config-blink.toml"

phases=${BENCH_PHASES:-ABCD}
has() { [[ $phases == *$1* ]]; }

# ---- A: throughput, frame cost, profile ------------------------------------------------
if has A; then
launch "$out/config.toml" "$(cat <<EOF
wait:2
stats:$out/stats-warmup.txt
type:clear; /usr/bin/time -p cat $data 2>$out/cat-time.txt; touch $out/cat.done
enter
waitfile:$out/cat.done
stats:$out/stats-cat.txt
type:clear; touch $out/seq.start; /usr/bin/time -p seq 1 5000000 2>$out/seq-time.txt; touch $out/seq.done
enter
waitfile:$out/seq.done
stats:$out/stats-seq.txt
quit
EOF
)"
wait_for "$out/seq.start"
sleep 0.3
sample "$pid" 3 -file "$out/sample-seq.txt" >/dev/null 2>&1 || echo "sample failed" >"$out/sample-seq.txt"
wait "$pid" || true
fi

# ---- B: memory with 1M lines of scrollback ---------------------------------------------
if has B; then
launch "$out/config.toml" "$(cat <<EOF
wait:2
mem:$out/mem.txt 1 pane, idle
type:seq 1 1000000; touch $out/m1.done
enter
waitfile:$out/m1.done
mem:$out/mem.txt 1 pane, 1M lines, right after
wait:6
mem:$out/mem.txt 1 pane, 1M lines, settled
core:split:right
wait:1
type:seq 1 1000000; touch $out/m2.done
enter
core:split:down
wait:1
type:seq 1 1000000; touch $out/m3.done
enter
core:focus_pane:left
core:split:down
wait:1
type:seq 1 1000000; touch $out/m4.done
enter
waitfile:$out/m2.done
waitfile:$out/m3.done
waitfile:$out/m4.done
mem:$out/mem.txt 4 panes, 1M lines each, right after
wait:6
mem:$out/mem.txt 4 panes, 1M lines each, settled
quit
EOF
)"
wait "$pid" || true
fi

# ---- C: idle CPU, 4 panes, blinking cursors ---------------------------------------------
cpu0=0 cpu1=0
if has C; then
launch "$out/config-blink.toml" "$(cat <<EOF
wait:2
core:split:right
core:split:down
core:focus_pane:left
core:split:down
wait:2
corefocus
wait:1
mark:$out/idle.start
wait:12
quit
EOF
)"
wait_for "$out/idle.start"
cpu0=$(ps -o time= -p "$pid" | seconds)
sleep 10
cpu1=$(ps -o time= -p "$pid" | seconds)
wait "$pid" || true
fi

# ---- D: 4 panes with heavy output at once ------------------------------------------------
if has D; then
launch "$out/config.toml" "$(cat <<EOF
wait:2
core:split:right
core:split:down
core:focus_pane:left
core:split:down
wait:2
stats:$out/stats-warmup4.txt
type:/usr/bin/time -p seq 1 3000000 2>$out/p1-time.txt; touch $out/p1.done
enter
core:focus_pane:up
type:/usr/bin/time -p seq 1 3000000 2>$out/p2-time.txt; touch $out/p2.done
enter
core:focus_pane:right
type:/usr/bin/time -p seq 1 3000000 2>$out/p3-time.txt; touch $out/p3.done
enter
core:focus_pane:down
type:/usr/bin/time -p seq 1 3000000 2>$out/p4-time.txt; touch $out/p4.done
enter
waitfile:$out/p1.done
waitfile:$out/p2.done
waitfile:$out/p3.done
waitfile:$out/p4.done
stats:$out/stats-4panes.txt
quit
EOF
)"
wait "$pid" || true
fi
after=$(frontmost)

# Share of `sample` ticks a thread spent outside its idle wait (run loop or blocking call).
busy() {
  awk -v name="$1" -v idle="$2" '
    $0 ~ "Thread_" { inside = index($0, name) > 0; if (inside) total = $1 + 0; next }
    inside && index($0, idle) && !seen { gsub(/[^0-9 ]/, " "); split($0, f, " "); idle_n = f[1]; seen = 1 }
    END { if (total) printf "%.0f %% of %d samples", 100 * (total - idle_n) / total, total }
  ' "$out/sample-seq.txt"
}

# ---- results ---------------------------------------------------------------------------
for f in cat-time seq-time stats-cat stats-seq mem stats-4panes p1-time p2-time p3-time p4-time; do
  [[ -f $out/$f.txt ]] || echo "(not run)" >"$out/$f.txt"
done
[[ -f $out/sample-seq.txt ]] || : >"$out/sample-seq.txt"
{
  echo "Kukka bench $(date '+%Y-%m-%d %H:%M'), $(sysctl -n machdep.cpu.brand_string), macOS $(sw_vers -productVersion)"
  echo "cat 100 MB ANSI: $(awk '/real/ {print $2}' "$out/cat-time.txt") s"
  echo "seq 1 5000000:   $(awk '/real/ {print $2}' "$out/seq-time.txt") s"
  echo "render ticks during cat:"; sed 's/^/  /' "$out/stats-cat.txt"
  echo "render ticks during seq:"; sed 's/^/  /' "$out/stats-seq.txt"
  echo "busy during seq (share of samples not waiting): main thread $(busy com.apple.main-thread __CFRunLoopServiceMachPort)," \
    "pty reader $(busy kukka-pty-reader 'read  (in libsystem_kernel')"
  echo "render thread blocked in -[CAMetalLayer nextDrawable]: $(grep -m1 'CAMetalLayerPrivateNextDrawableLocked' "$out/sample-seq.txt" | awk '{for (i = 1; i <= NF; i++) if ($i ~ /^[0-9]+$/) { print $i; exit }}') samples"
  echo "pty floor (no terminal: script -q /dev/null ... > /dev/null): cat $floor_cat s, seq $floor_seq s"
  echo "memory:"; sed 's/^/  /' "$out/mem.txt"
  echo "4 panes, seq 1 3000000 in each at once: $(cat "$out"/p?-time.txt | awk '/real/ {printf "%s s ", $2}')"
  sed 's/^/  /' "$out/stats-4panes.txt"
  echo "idle CPU, 4 panes, blinking cursor: $(echo "$cpu0 $cpu1" | awk '{printf "%.2f", ($2 - $1) * 10}') % (over 10 s)"
  echo "frontmost app before/after: $before / $after"
} | tee "$out/results.txt"
[[ -z $before || -z $after || $before == "$after" ]] || { echo "bench: FAIL, focus changed" >&2; exit 4; }
