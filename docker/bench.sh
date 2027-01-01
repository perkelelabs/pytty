#!/usr/bin/env bash
# Linux performance check (docs/performance.md), inside the pytty-linux image on a headless
# display server (COMPOSITOR, default weston; see session.sh) with software rendering
# (lavapipe/llvmpipe, so CPU-bound). Headless weston and sway have no keyboard, so windows
# never get focus and cursors do not blink; COMPOSITOR=x11 (Xvfb) has one. The release build
# runs a step script (apps/linux/src/ui/debug.rs) per phase, each in a fresh launch:
#   A  throughput: cat of the 100 MB ANSI file and `seq 1 5000000`, frame time and interval
#   B  memory: RSS and PSS after 1M lines of scrollback in 1 pane, then 4 panes
#   C  idle CPU: 4 idle panes with a blinking cursor, over 10 s
#   D  4 panes with heavy output at once: frame time and per-pane frame interval
#   V  vtebench (scripts/vtebench.sh): its 12 default workloads in one pane of 100 x 37 cells,
#      the mean time to write one sample to the PTY
# The PTY floor is the same commands under script(1) with no terminal emulator.
#   bench.sh OUT_DIR    (BENCH_PHASES=AD runs a subset)
# BENCH_KEEPER says what keeps the programs of the panes: tyttyy (the default, as in the packages)
# or ptyd (as in an app that has no tyttyy).
set -euo pipefail

out="$1"
mkdir -p "$out"
app="${PYTTY_APP:-${CARGO_TARGET_DIR:-/target}/release/pytty-linux}"
source "$(dirname "$0")/session.sh"

# The app takes the tyttyy next to it.
keeper="${BENCH_KEEPER:-tyttyy}"
case "$keeper" in
    tyttyy) install -s -m 755 "$(scripts/tyttyy.sh)" "$(dirname "$app")/tyttyy" ;;
    ptyd) rm -f "$(dirname "$app")/tyttyy" ;;
    *) echo "BENCH_KEEPER: tyttyy or ptyd" >&2; exit 2 ;;
esac

data="${CARGO_TARGET_DIR:-/target}/bench/ansi-100mb.txt"
if [[ ! -f "$data" ]]; then
    mkdir -p "$(dirname "$data")"
    python3 -I scripts/bench-data.py "$data"
fi

# Helpers the step scripts call through `exec` (`$PPID` there is the app).
bin="$XDG_RUNTIME_DIR/bench-bin"
mkdir -p "$bin"
cat > "$bin/mem" <<'SH'
#!/bin/sh
# mem PID LABEL: resident and proportional set size (lavapipe's "GPU" memory included).
mb() { awk -v k="$1:" '$1 == k {print int($2 / 1024)}' "$2"; }
status=/proc/$1/status
echo "$2: RSS $(mb VmRSS "$status") MB (anonymous $(mb RssAnon "$status"), files $(mb RssFile "$status"), shared $(mb RssShmem "$status")), PSS $(mb Pss "/proc/$1/smaps_rollup") MB"
SH
cat > "$bin/cpu" <<'SH'
#!/bin/sh
# cpu PID SECONDS: the process's CPU use (all threads) over SECONDS, in percent of one core.
ticks() { awk '{print $14 + $15}' "/proc/$1/stat"; }
t0=$(ticks "$1"); sleep "$2"; t1=$(ticks "$1")
awk -v d=$((t1 - t0)) -v hz="$(getconf CLK_TCK)" -v s="$2" 'BEGIN {printf "%.2f %%\n", 100 * d / hz / s}'
SH
cat > "$bin/waitfile" <<'SH'
#!/bin/sh
for f; do while [ ! -f "$f" ]; do sleep 0.05; done; done
SH
chmod +x "$bin"/*

# Each launch has a new state directory: else it reopens the panes of the last launch.
launch() {
    XDG_STATE_HOME="$(mktemp -d)" PYTTY_CONFIG="$1" PYTTY_DEBUG_SCRIPT="$2" timeout 900 dbus-run-session -- "$app" >>"$out/app.log" 2>&1 || true
}

printf '' >"$out/config.toml"
printf '[terminal]\ncursor_blink = true\n' >"$out/config-blink.toml"
four_panes='do split:right
do split:down
do focus_pane:left
do split:down'

# The PTY alone, no terminal emulator: the floor any terminal is measured against.
TIMEFORMAT=%R
floor_cat=$( { time script -qc "cat $data" /dev/null >/dev/null; } 2>&1 )
floor_seq=$( { time script -qc "seq 1 5000000" /dev/null >/dev/null; } 2>&1 )

phases=${BENCH_PHASES:-ABCDV}
has() { [[ $phases == *$1* ]]; }

# Phase V needs vtebench. Build it first: a failed build (no network) then loses no results.
vtebench="${CARGO_TARGET_DIR:-/target}/bench/vtebench"
has V && scripts/vtebench.sh build "$vtebench"

# ---- A: throughput, frame time ----------------------------------------------------------
has A && launch "$out/config.toml" "$(cat <<EOF
stats /dev/null
type clear; TIMEFORMAT=%R; { time cat $data; } 2>$out/cat-time.txt; touch $out/cat.done\n
exec $bin/waitfile $out/cat.done
stats $out/stats-cat.txt
type clear; { time seq 1 5000000; } 2>$out/seq-time.txt; touch $out/seq.done\n
exec $bin/waitfile $out/seq.done
stats $out/stats-seq.txt
do quit
EOF
)"

# ---- B: memory with 1M lines of scrollback ----------------------------------------------
has B && launch "$out/config.toml" "$(cat <<EOF
exec $bin/mem \$PPID "1 pane, idle" >> $out/mem.txt
type seq 1 1000000; touch $out/m1.done\n
exec $bin/waitfile $out/m1.done && $bin/mem \$PPID "1 pane, 1M lines, right after" >> $out/mem.txt
exec sleep 6 && $bin/mem \$PPID "1 pane, 1M lines, settled" >> $out/mem.txt
do split:right
type seq 1 1000000; touch $out/m2.done\n
do split:down
type seq 1 1000000; touch $out/m3.done\n
do focus_pane:left
do split:down
type seq 1 1000000; touch $out/m4.done\n
exec $bin/waitfile $out/m2.done $out/m3.done $out/m4.done && $bin/mem \$PPID "4 panes, 1M lines each, right after" >> $out/mem.txt
exec sleep 6 && $bin/mem \$PPID "4 panes, 1M lines each, settled" >> $out/mem.txt
do quit
EOF
)"

# ---- C: idle CPU, 4 panes, blinking cursors ---------------------------------------------
has C && launch "$out/config-blink.toml" "$(cat <<EOF
$four_panes
exec sleep 2
stats /dev/null
exec $bin/cpu \$PPID 10 > $out/idle-cpu.txt
stats $out/stats-idle.txt
do quit
EOF
)"

# ---- D: 4 panes with heavy output at once -----------------------------------------------
has D && launch "$out/config.toml" "$(cat <<EOF
$four_panes
stats /dev/null
type TIMEFORMAT=%R; { time seq 1 3000000; } 2>$out/p1-time.txt; touch $out/p1.done\n
do focus_pane:up
type TIMEFORMAT=%R; { time seq 1 3000000; } 2>$out/p2-time.txt; touch $out/p2.done\n
do focus_pane:right
type TIMEFORMAT=%R; { time seq 1 3000000; } 2>$out/p3-time.txt; touch $out/p3.done\n
do focus_pane:down
type TIMEFORMAT=%R; { time seq 1 3000000; } 2>$out/p4-time.txt; touch $out/p4.done\n
exec $bin/waitfile $out/p1.done $out/p2.done $out/p3.done $out/p4.done
stats $out/stats-4panes.txt
do quit
EOF
)"

# ---- V: vtebench, in a pane of the size that Tecolot measured ---------------------------
if has V; then
    printf '[window]\ncolumns = 100\nrows = 37\n' >"$out/config-vtebench.toml"
    launch "$out/config-vtebench.toml" "$(cat <<EOF
type clear; stty size >$out/vtebench-size.txt; $vtebench/vtebench --benchmarks $vtebench/benchmarks --dat $out/vtebench.dat; touch $out/vtebench.done\n
exec $bin/waitfile $out/vtebench.done
do quit
EOF
)"
    # The PTY floor: the same run with no terminal emulator. The workloads ask tput for the
    # size, so they need the TERM of a pytty pane.
    TERM=xterm-256color script -qc "stty cols 100 rows 37; $vtebench/vtebench --benchmarks $vtebench/benchmarks --dat $out/vtebench-floor.dat" /dev/null >/dev/null
fi

# ---- results ----------------------------------------------------------------------------
for f in cat-time seq-time stats-cat stats-seq mem idle-cpu stats-idle stats-4panes p1-time p2-time p3-time p4-time; do
    [[ -f $out/$f.txt ]] || echo "(not run)" >"$out/$f.txt"
done
indent() { sed 's/^/  /' "$1"; }
{
    echo "pytty Linux bench $(date '+%Y-%m-%d %H:%M'), $(nproc) CPUs ($(uname -m), $(awk -F': ' '/^(model name|CPU part)/ {print $2; exit}' /proc/cpuinfo)), $(. /etc/os-release && echo "$PRETTY_NAME"), ${COMPOSITOR:-weston} headless, lavapipe/llvmpipe (software rendering: CPU-bound), programs in $keeper"
    echo "cat 100 MB ANSI: $(cat "$out/cat-time.txt") s"
    echo "seq 1 5000000:   $(cat "$out/seq-time.txt") s"
    echo "pty floor (script -qc ... /dev/null > /dev/null): cat $floor_cat s, seq $floor_seq s"
    echo "frames during cat:"; indent "$out/stats-cat.txt"
    echo "frames during seq:"; indent "$out/stats-seq.txt"
    echo "memory:"; indent "$out/mem.txt"
    echo "idle CPU, 4 panes, blinking cursor, over 10 s: $(cat "$out/idle-cpu.txt")"
    indent "$out/stats-idle.txt"
    echo "4 panes, seq 1 3000000 in each at once: $(cat "$out"/p?-time.txt | tr '\n' ' ')s"
    indent "$out/stats-4panes.txt"
    if has V; then
        echo "vtebench $(head -c 10 "$vtebench/commit"), pane rows and columns (stty size): $(cat "$out/vtebench-size.txt" 2>/dev/null)"
        echo "mean time to write one sample of at least 1 MiB (lower is better):"
        scripts/vtebench.sh table "$out/vtebench.dat"
        echo "the same on the pty floor (script -qc ... /dev/null > /dev/null):"
        scripts/vtebench.sh table "$out/vtebench-floor.dat"
    fi
} | tee "$out/results.txt"
