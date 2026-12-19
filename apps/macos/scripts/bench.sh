#!/usr/bin/env bash
# Performance check of PyTTY.app (docs/performance.md). Runs the release-optimized "bench"
# build through DebugAutomation in no-focus smoke mode (it never takes the keyboard), each
# phase in its own launch:
#   L  launch: process start to the first frame and to the prompt on screen, with a minimal
#      shell and with the login shell; per shell a first launch (no saved state: the build's
#      first run, writing its shell integration) and 10 relaunches restoring its window
#   N  new tab / split / window: from the action to the new pane's first frame and prompt
#   S  smoothness: tab switch to the next frame on screen; trackpad scrolling, one event per
#      display refresh, intervals between the frames that reached the display
#   A  throughput: cat of a 100 MB ASCII/ANSI-colour file and `seq 1 5000000`, render-thread
#      cost per tick, and a `sample` profile of every thread during sustained output
#   B  memory: footprint of 1 pane, per idle tab (8 more), after 1M lines of scrollback in
#      1 pane, then in 4 panes
#   C  idle: 4 idle panes for 30 s with a steady cursor, then 30 s blinking: CPU time (`ps`)
#      and idle wakeups (`top`)
#   D  4 panes with heavy output at once: per-tick cost and ticks per pane (does one busy
#      pane delay another?)
#   V  vtebench (scripts/vtebench.sh): its 12 default workloads in one pane of 100 x 37 cells,
#      the mean time to write one sample to the PTY
# Usage: apps/macos/scripts/bench.sh [--no-build]
# BENCH_PHASES=AD runs a subset (default LNSABCDV); extra env (e.g. PYTTY_SHARED_RENDER_THREAD=1)
# is passed to the app.
# Output: target/macos/bench/<timestamp>/ (results.txt plus raw files).
set -euo pipefail
source "$(dirname "$0")/host-gui-guard.sh" # GUI runs happen in the VM (scripts/vm.sh)

pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
bench=$repo/target/macos/bench
out=$bench/$(date +%Y%m%d-%H%M%S)
mkdir -p "$out"
# PYTTY_APP runs another build (an older one, for before/after numbers) without building.
app=${PYTTY_APP:-$repo/target/macos/app/bench/PyTTY.app}
[[ ${1:-} == --no-build || -n ${PYTTY_APP:-} ]] || "$pkg/scripts/bundle.sh" bench >/dev/null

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
  PYTTY_CONFIG=$config PYTTY_DEBUG_SCRIPT="$script" "$app/Contents/MacOS/PyTTY" >>"$out/app.log" 2>&1 &
  pid=$!
}
wait_for() { local f=$1; for _ in $(seq 1 6000); do [[ -f $f ]] && return; sleep 0.05; done; echo "timeout: $f" >&2; return 1; }
# Waits for the app; stops the bench if it became active (FocusPolicy exits with 3).
finish() {
  local status=0
  wait "$pid" || status=$?
  [[ $status -ne 3 ]] || { echo "bench: FAIL, the app became active (focus stolen)" >&2; exit 3; }
}

# The PTY alone, no terminal emulator: the floor any terminal is measured against.
floor_cat=$( { /usr/bin/time -p script -q /dev/null cat "$data" >/dev/null; } 2>&1 | awk '/real/ {print $2}')
floor_seq=$( { /usr/bin/time -p script -q /dev/null seq 1 5000000 >/dev/null; } 2>&1 | awk '/real/ {print $2}')

before=$(frontmost)
printf '' >"$out/config.toml"
# A shell that reads no startup files: what the terminal itself costs until the prompt.
printf '[terminal]\ncommand = ["/bin/zsh", "-f"]\n' >"$out/config-sh.toml"

phases=${BENCH_PHASES:-LNSABCDV}
has() { [[ $phases == *$1* ]]; }

# Phase V needs vtebench. Build it first: a failed build (no network) then loses no results.
# The guest of vm.sh has no git and no cargo: vm.sh builds vtebench on the host and copies
# it and scripts/vtebench.sh into the guest.
vtebench=$repo/target/macos/vtebench
has V && "$repo/scripts/vtebench.sh" build "$vtebench"

# Median of the numbers on stdin.
median() {
  { grep -v '^-$' || true; } | sort -n | awk '{ v[NR] = $1 } END { if (NR) print (NR % 2 ? v[(NR + 1) / 2] : (v[NR / 2] + v[NR / 2 + 1]) / 2); else print "-" }'
}
# p50 / p90 / max of the numbers on stdin (nearest rank).
spread() {
  { grep -v '^-$' || true; } | sort -n | awk 'function q(p,  i) { i = int(p * NR + 0.999999); return v[i < 1 ? 1 : i] }
    { v[NR] = $1 } END { if (NR) printf "p50 %s p90 %s max %s (n %d)", q(0.5), q(0.9), v[NR], NR; else printf "-" }'
}

# ---- L: launch to first frame and prompt ------------------------------------------------
if has L; then
for shell in sh login; do
  config=$out/config-sh.toml
  [[ $shell == login ]] && config=$out/config.toml
  for i in $(seq 0 10); do
    PYTTY_STATE_DIR=$out/state-$shell launch "$config" "launch:$out/launch-$shell-$i.txt
quit"
    finish
  done
done
fi

# ---- N: new tab, split, window ----------------------------------------------------------
if has N; then
steps="wait:1"
for _ in 1 2 3 4 5; do
  for action in new_tab split:right new_window; do
    steps+=$'\n'"newpane:$action:$out/newpane.txt"$'\n'"wait:0.3"
  done
done
launch "$out/config-sh.toml" "$steps"$'\nquit'
finish
fi

# ---- S: tab switch, trackpad scrolling ----------------------------------------------------
if has S; then
steps=$'wait:1\ncore:new_tab\nwait:1'
for _ in $(seq 1 10); do
  steps+=$'\n'"switch:previous_tab:$out/switch.txt"$'\nwait:0.2\n'"switch:next_tab:$out/switch.txt"$'\nwait:0.2'
done
steps+=$'\ntype:seq 1 100000\nenter\nwait:2'
steps+=$'\n'"scroll:20:240:$out/scroll.txt"$'\nwait:0.5\n'"scroll:-20:240:$out/scroll.txt"
steps+=$'\nwait:0.5\n'"scroll:4:240:$out/scroll.txt"$'\nquit'
launch "$out/config-sh.toml" "$steps"
finish
fi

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
finish
fi

# ---- B: memory with 1M lines of scrollback ---------------------------------------------
if has B; then
idle_tabs=$(for _ in 1 2 3 4 5 6 7 8; do printf 'core:new_tab\nwait:0.5\n'; done)
close_tabs=$(for _ in 1 2 3 4 5 6 7 8; do printf 'core:close_tab\nwait:0.3\n'; done)
launch "$out/config.toml" "$(cat <<EOF
wait:2
mem:$out/mem.txt 1 pane, idle
mark:$out/mem-1.mark
wait:3
$idle_tabs
wait:3
mem:$out/mem.txt 9 tabs, idle
mark:$out/mem-9.mark
wait:3
$close_tabs
wait:3
mem:$out/mem.txt 1 pane again, idle
mark:$out/mem-1b.mark
wait:3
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
# Where the memory goes: the system's own breakdowns of 1 idle pane, 9 idle tabs, and 1
# pane again after closing the 8 (what closing gives back).
for n in 1 9 1b; do
  wait_for "$out/mem-$n.mark"
  footprint -p "$pid" >"$out/footprint-$n.txt" 2>&1 || true
  vmmap --summary "$pid" >"$out/vmmap-$n.txt" 2>&1 || true
done
finish
fi

# ---- C: idle CPU and wakeups, 4 panes, steady then blinking cursors ---------------------
# CPU seconds and idle wakeups (`top`, cumulative) of the app over 30 s.
idle_window() {
  local c0 c1
  c0=$(ps -o time= -p "$pid" | seconds)
  top -l 31 -s 1 -pid "$pid" -stats pid,idlew 2>/dev/null | awk -v p="$pid" '$1 == p { gsub(/[^0-9]/, "", $2); print $2 }' >"$out/idlew-$1.txt"
  c1=$(ps -o time= -p "$pid" | seconds)
  echo "$c0 $c1 $(head -1 "$out/idlew-$1.txt") $(tail -1 "$out/idlew-$1.txt")" \
    | awk '{ printf "CPU %.2f %% (%.2f s), idle wakeups %.1f per s", ($2 - $1) * 100 / 30, $2 - $1, ($4 - $3) / 30 }' >"$out/idle-$1.txt"
}
if has C; then
cp "$out/config.toml" "$out/config-idle.toml"
launch "$out/config-idle.toml" "$(cat <<EOF
wait:2
core:split:right
core:split:down
core:focus_pane:left
core:split:down
wait:2
corefocus
wait:1
mark:$out/idle.start
wait:32
setconfig:terminal.cursor_blink=true
wait:2
mark:$out/blink.start
wait:32
quit
EOF
)"
wait_for "$out/idle.start"
idle_window steady
wait_for "$out/blink.start"
idle_window blink
finish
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
finish
fi

# ---- V: vtebench, in a pane of the size that Tecolot measured ---------------------------
if has V; then
printf '[window]\ncolumns = 100\nrows = 37\n' >"$out/config-vtebench.toml"
# vtebench runs for minutes, and one waitfile: step waits 300 s at most.
# The workloads ask tput for the size with stdout a pipe. The tput of macOS (ncurses 6.0)
# then answers 80 x 24, so the workloads get the size from COLUMNS and LINES.
# vtebench-tput.txt records what tput answers them without and with these. env, not export:
# zsh sets COLUMNS and LINES to the size of the tty again after each command.
launch "$out/config-vtebench.toml" "$(cat <<EOF
wait:2
type:clear; { tput cols; tput lines; } <\$(tty) 2>/dev/null | xargs >$out/vtebench-tput.txt; env COLUMNS=100 LINES=37 sh -c '{ tput cols; tput lines; } <\$(tty) 2>/dev/null | xargs' >>$out/vtebench-tput.txt; stty size >$out/vtebench-size.txt; env COLUMNS=100 LINES=37 $vtebench/vtebench --benchmarks $vtebench/benchmarks --dat $out/vtebench.dat; touch $out/vtebench.done
enter
waitfile:$out/vtebench.done
waitfile:$out/vtebench.done
quit
EOF
)"
finish
# The PTY floor: the same run with no terminal emulator. The workloads ask tput for the size,
# so they need the TERM of a PyTTY pane, and COLUMNS and LINES.
TERM=xterm-256color COLUMNS=100 LINES=37 script -q /dev/null sh -c "stty cols 100 rows 37; $vtebench/vtebench --benchmarks $vtebench/benchmarks --dat $out/vtebench-floor.dat" >/dev/null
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
for f in cat-time seq-time stats-cat stats-seq mem stats-4panes p1-time p2-time p3-time p4-time idle-steady idle-blink switch scroll newpane; do
  [[ -f $out/$f.txt ]] || echo "(not run)" >"$out/$f.txt"
done
[[ -f $out/sample-seq.txt ]] || : >"$out/sample-seq.txt"
# Milestone $2 (ms after exec) of launch files $1-*.txt: the first launch, then the median
# of the rest.
milestone() {
  local first rest
  first=$(awk -v m="$2" '$1 == m { print $2 }' "$out/launch-$1-0.txt" 2>/dev/null)
  rest=$(for f in "$out"/launch-"$1"-*.txt; do [[ $f == *-0.txt ]] || awk -v m="$2" '$1 == m { print $2 }' "$f"; done | median)
  echo "first ${first:--} ms, then median $rest ms"
}
# Milestone $2 of new-pane action $1 (ms after the action).
newpane() { awk -v a="$1" -v m="$2" '$1 == a { for (i = 2; i <= NF; i++) { split($i, kv, "="); if (kv[1] == m) print kv[2] } }' "$out/newpane.txt" | spread; }

{
  echo "PyTTY bench $(date '+%Y-%m-%d %H:%M'), $(sysctl -n machdep.cpu.brand_string), macOS $(sw_vers -productVersion)"
  # Times on screen come from Metal's presentation times, which a VM does not report ("-").
  if has L; then
    for shell in sh login; do
      echo "launch ($shell shell), exec to: window shown $(milestone $shell window_shown); window visible $(milestone $shell window_visible)"
      echo "  first frame rendered $(milestone $shell first_render), on screen $(milestone $shell first_present)"
      echo "  prompt rendered $(milestone $shell prompt_render), on screen $(milestone $shell prompt_present)"
    done
    echo "  milestones of the last launch (ms after exec): $(tr '\n' ' ' <"$out/launch-sh-10.txt" 2>/dev/null)"
  fi
  if has N; then
    for action in new_tab split:right new_window; do
      echo "$action, action to: first frame rendered $(newpane $action first_render), on screen $(newpane $action first_present)"
      echo "  prompt rendered $(newpane $action prompt_render), on screen $(newpane $action prompt_present)"
    done
    echo "  per step (ms after the action): $(tail -1 "$out/newpane.txt")"
  fi
  if has S; then
    field() { awk -v k="$1" '{ for (i = 2; i <= NF; i++) { split($i, kv, "="); if (kv[1] == k) print kv[2] } }' "$out/switch.txt"; }
    echo "tab switch to the next frame: rendered $(field rendered | spread), on screen $(field on_screen | spread) ms"
    sed 's/^/  /' "$out/scroll.txt"
  fi
  echo "cat 100 MB ANSI: $(awk '/real/ {print $2}' "$out/cat-time.txt") s"
  echo "seq 1 5000000:   $(awk '/real/ {print $2}' "$out/seq-time.txt") s"
  echo "render ticks during cat:"; sed 's/^/  /' "$out/stats-cat.txt"
  echo "render ticks during seq:"; sed 's/^/  /' "$out/stats-seq.txt"
  echo "busy during seq (share of samples not waiting): main thread $(busy com.apple.main-thread __CFRunLoopServiceMachPort)," \
    "pty reader $(busy pytty-pty-reader 'read  (in libsystem_kernel')"
  echo "render thread blocked in -[CAMetalLayer nextDrawable]: $(grep -m1 'CAMetalLayerPrivateNextDrawableLocked' "$out/sample-seq.txt" | awk '{for (i = 1; i <= NF; i++) if ($i ~ /^[0-9]+$/) { print $i; exit }}') samples"
  echo "pty floor (no terminal: script -q /dev/null ... > /dev/null): cat $floor_cat s, seq $floor_seq s"
  echo "memory:"; sed 's/^/  /' "$out/mem.txt"
  for n in 1 9 1b; do
    [[ -f $out/footprint-$n.txt ]] || continue
    echo "  footprint breakdown ($n), dirty: $(awk '/Footprint:/ { total = $(NF - 5) " " $(NF - 4) }
      / IOSurface$| MALLOC_SMALL$|\(graphics\)$/ { cat = $0; sub(/^.*[0-9] +/, "", cat); parts = parts $1 " " $2 " " cat "; " }
      END { print "total " total "; " parts }' "$out/footprint-$n.txt")"
  done
  echo "4 panes, seq 1 3000000 in each at once: $(cat "$out"/p?-time.txt | awk '/real/ {printf "%s s ", $2}')"
  sed 's/^/  /' "$out/stats-4panes.txt"
  echo "idle, 4 panes, 30 s: steady cursor $(cat "$out/idle-steady.txt"); blinking $(cat "$out/idle-blink.txt")"
  if has V; then
    echo "vtebench $(head -c 10 "$vtebench/commit"), pane rows and columns (stty size): $(cat "$out/vtebench-size.txt" 2>/dev/null)"
    echo "tput cols and lines as the workloads read them, without/with COLUMNS and LINES: $(paste -sd/ "$out/vtebench-tput.txt" 2>/dev/null)"
    echo "mean time to write one sample of at least 1 MiB (lower is better):"
    "$repo/scripts/vtebench.sh" table "$out/vtebench.dat"
    echo "the same on the pty floor (script -q /dev/null ... > /dev/null):"
    "$repo/scripts/vtebench.sh" table "$out/vtebench-floor.dat"
  fi
  echo "frontmost app before/after: $before / $after"
} | tee "$out/results.txt"
# The user switching between their own apps during the minutes of runs is not a failure.
[[ $after != com.perkelelabs.PyTTY ]] || { echo "bench: FAIL, PyTTY is the frontmost app" >&2; exit 4; }
