#!/usr/bin/env bash
# For the presets that check what keeps the programs of the panes: tyttyy when the app has one
# (the packages), else the pty daemon (a build tree).
#   keeper.sh save            remember it, before the app starts again
#   keeper.sh check PREFIX    after it: print "PREFIX daemon: ok|FAIL (...)" on stderr
# With tyttyy, ok means: each session has the same holder process, there is no pty daemon, and what
# the app talks to runs the installed file. With the pty daemon: the same process, and it runs the
# installed file.
set -euo pipefail
saved=/tmp/restart-keeper

# Only those of the state directory of the app: a holder stays for a while after its program ended.
state=${XDG_STATE_HOME:-$HOME/.local/state}/tyttyy
holders() { pgrep -f "^[^ ]*/tyttyy __holder .*--state-dir $state " | sort || true; }
fronts() { pgrep -f '^[^ ]*/tyttyy serve$' || true; }
# Whether process $1 runs the file that is at its place now (a package gives a new inode).
runs_installed() {
    local exe
    exe=$(readlink "/proc/$1/exe") && [[ -e "$exe" ]] \
        && [[ "$(stat -L -c %d:%i "/proc/$1/exe")" == "$(stat -c %d:%i "$exe")" ]]
}

case "$1" in
    save)
        { holders | sed 's/^/tyttyy /'; pgrep -x pytty-ptyd | sed 's/^/ptyd /' || true; } > "$saved"
        cat "$saved" >&2
        ;;
    check)
        result=ok
        why=""
        fail() { result=FAIL; why="$why, $1"; }
        if grep -q '^tyttyy ' "$saved"; then
            now=$(holders | paste -sd' ')
            before=$(sed -n 's/^tyttyy //p' "$saved" | paste -sd' ')
            why="tyttyy, holders $now"
            [[ "$now" == "$before" ]] || fail "before $before"
            ! grep -q '^ptyd ' "$saved" && ! pgrep -x pytty-ptyd >/dev/null || fail "a pty daemon runs too"
            [[ -n "$(fronts)" ]] || fail "no tyttyy serve"
            for pid in $(fronts); do
                runs_installed "$pid" || fail "serve $pid runs $(readlink "/proc/$pid/exe")"
            done
        else
            pid=$(sed -n 's/^ptyd //p' "$saved")
            why="ptyd $pid"
            { [[ -n "$pid" ]] && runs_installed "$pid"; } \
                || fail "now $(pgrep -x pytty-ptyd | paste -sd' ')"
        fi
        echo "$2 daemon: $result ($why)" >&2
        ;;
esac
