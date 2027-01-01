#!/usr/bin/env bash
# Behaviour checks with assertions, each a focus-safe smoke run (scripts/smoke.sh) of the
# debug app with a private config and state directory. Exits non-zero on the first failure.
#   apps/macos/scripts/checks.sh                 every check, in order
#   apps/macos/scripts/checks.sh <name|group>... only those (in the order of the full run,
#                                                with the checks they need first)
#   apps/macos/scripts/checks.sh --list [...]    the checks (that would run) and their groups
# Groups: main (this file), round2 (checks-round2.sh), problems (checks-problems.sh),
# editors (checks-editors.sh), links (checks-links.sh), keys and navigation (checks-keys.sh),
# agents (checks-agents.sh). Each check is a function check_<name> registered with
# `check <group> <name> [<check it needs first>]`. The full run keeps one config file and state
# directory from check to check (session restore brings back what the one before left); a
# selection starts from an empty config and state like the full run.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

# The registry: "<group> <name> <needs or ->", in the order of the full run.
CHECKS=()
check() { CHECKS+=("$1 $2 ${3:--}"); }

fail() { echo "checks: FAIL, $1" >&2; exit 1; }

# The n-th state a script's `layout:` steps wrote to a file.
block() { awk -v n="$2" '/^---/ { i++ } i == n' "$1"; }

# The pane's screen as the accessibility value (one line per row).
screen() { sed -n '/^value:/,$p' "$tmp/ax.txt"; }

# The windows of the layout file (`layout:` appends a block per call).
layout_windows() { grep -c '^window ' "$1" || true; }

# The three lines of one option in an `options:` file.
option() { grep -A2 "^option $2 " "$1"; }

# The `windows:` line of a panel, by its window controller's class (in windows.txt or $2).
panel() { grep "controller $1 " "${2:-$tmp/windows.txt}" || true; }

# The Settings controls are SwiftUI views that only the accessibility tree reaches: ui-ax
# (scripts/ui-ax.swift, which vm.sh builds) presses and types in them while the app waits for
# the driver (`mark:` / `waitfile:`). It waits for the window, and an action returns once the
# window shows its effect, so no step sleeps. The page's dump is fetched once and kept until
# the next action (`dumped`).
ui_tool=$(cd "$here/../../.." && pwd)/target/macos/vm/ui-ax
ui() {
  rm -f "$tmp/ui-dump.txt"
  "$ui_tool" "$@"
}
dumped() {
  [[ -s $tmp/ui-dump.txt ]] || "$ui_tool" dump > "$tmp/ui-dump.txt"
  cat "$tmp/ui-dump.txt"
}

# Runs "$@" as the driver of the next smoke run: it starts when the app wrote `ui-ready`, and the
# app waits for `ui-done`. `finish_drive` fails the check when the driver did.
drive() {
  rm -f "$tmp/ui-ready" "$tmp/ui-done" "$tmp/ui-failed" "$tmp/ui-dump.txt"
  (
    until [[ -e $tmp/ui-ready ]]; do sleep 0.2; done
    "$@" || echo "$*" > "$tmp/ui-failed"
    touch "$tmp/ui-done"
  ) &
  driver=$!
}
finish_drive() {
  wait "$driver" || true
  [[ ! -e $tmp/ui-failed ]] || fail "the UI driver failed: $(cat "$tmp/ui-failed")"
}
# One line of a command in the config, "(none)" when the key is not in the file.
cfg() { grep -E "^$1 *=" "$PYTTY_CONFIG" || echo "(none)"; }

texts() { dumped | grep '^text'; }
axs() { dumped | grep -v '^text'; }
# One smoke run of a Settings tab while a driver works in it (ui-ax waits for the window).
settings_run() {
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:$1
mark:$tmp/ui-ready
waitfile:$tmp/ui-done
options:$tmp/last-options.txt
quit
STEPS
  finish_drive
}

# Ctrl-C interrupts the foreground program: the shell must give the pane a controlling
# terminal, or SIGINT never reaches `sleep`. (The status is read by a separate command: a
# shell drops the rest of a command line interrupted by Ctrl-C.)
check main ctrl-c
check_ctrl_c() {
  # wait:1: until sleep runs; nothing on the screen shows that it started.
  "$here/smoke.sh" - <<STEPS
until:prompt
type:clear; sleep 100
enter
wait:1
ctrl:c
wait:0.5
type:echo "sleep-ended:\$?"
enter
until:text:sleep-ended:130
ax:$tmp/ax.txt
quit
STEPS
  screen | grep -q 'sleep-ended:130' || fail "ctrl-c did not interrupt sleep: $(screen | tr '\n' ' ')"
  echo "checks: ctrl-c ok"
}

# Closing a pane that runs a program asks first and names the program (the core's
# ConfirmClose; smoke runs log the question, then close).
check main close-confirmation
check_close_confirmation() {
  # wait:1: until sleep runs (see ctrl-c).
  "$here/smoke.sh" - <<STEPS
until:prompt
core:split:right
until:panes:2
type:sleep 100
enter
wait:1
core:close_pane
wait:0.5
notifications:$tmp/log.txt
quit
STEPS
  grep -q 'Close this pane? sleep is still running' "$tmp/log.txt" \
    || fail "close confirmation did not name sleep: $(cat "$tmp/log.txt")"
  echo "checks: close confirmation ok"
}

# Closing a pane while another prints: the panes that stay get frames of their new size
# (an older frame would show scaled to the view, the text stretched), no frame is given up
# for want of a drawable, and the main thread never waits for a render thread (a beach
# ball). The app's log (stderr here) tells: the renderer logs skipped frames, the stall
# watchdog a main thread blocked for 2 s. The waits are the timing under test.
check main close-under-output
check_close_under_output() {
  {
    echo "until:prompt"
    echo 'type:yes "64 bytes from 9.9.9.9: icmp_seq=32118 ttl=55 time=18.311 ms"'
    echo "enter"
    echo "wait:1"
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      printf '%s\n' core:split:right wait:0.35 core:close_pane wait:0.35 core:split:down wait:0.2 core:close_pane wait:0.2
    done
    echo "core:split:right"
    echo "wait:0.5"
    echo "frames:$tmp/frames-split.txt"
    echo "core:close_pane"
    echo "wait:0.5"
    echo "frames:$tmp/frames.txt"
    echo "ctrl:c"
    echo "wait:0.5"
    echo "quit"
  } | "$here/smoke.sh" - 2> "$tmp/close.log" || { cat "$tmp/close.log" >&2; fail "closing panes under output: the run failed"; }
  cat "$tmp/close.log" >&2
  [[ $(wc -l < "$tmp/frames-split.txt") -eq 2 && $(wc -l < "$tmp/frames.txt") -eq 1 ]] \
    || fail "closing panes under output: expected 2 panes, then 1: $(cat "$tmp/frames-split.txt" "$tmp/frames.txt")"
  awk '{ if ($4 != $6 || $6 == "0x0") bad = 1 } END { exit bad }' "$tmp/frames-split.txt" "$tmp/frames.txt" \
    || fail "a pane shows a frame of another size than its view: $(cat "$tmp/frames-split.txt" "$tmp/frames.txt" | tr '\n' ';')"
  ! grep -q 'frame skipped' "$tmp/close.log" || fail "a frame was skipped for want of a drawable"
  ! grep -q 'main thread blocked' "$tmp/close.log" || fail "the main thread was blocked while panes closed"
  ! grep -q 'closing pane .* took' "$tmp/close.log" || fail "closing a pane made the main thread wait"
  # The same with a window server slow to free drawables (a loaded Mac; the VM's never is):
  # the first drawable of each new size comes after more than the second a draw waits
  # (PYTTY_DEBUG_DRAWABLE_DELAY_MS, debug builds), so the draw after each split and close
  # skips its frame. The panes that do not print must still get frames of their new size,
  # and the main thread must not wait for the draws meanwhile. pane1 prints; pane2 runs a
  # program that does not redraw when its pane resizes (a shell's prompt would), is split
  # (pane3) and grows back when pane3 closes.
  printf '%s\n' until:prompt \
    'type:yes "64 bytes from 9.9.9.9: icmp_seq=32118 ttl=55 time=18.311 ms"' enter wait:1 \
    core:split:right until:panes:2 "type:clear; sleep 100" enter wait:2 "frames:$tmp/slow-frames-1.txt" \
    core:split:down until:panes:3 wait:2 "frames:$tmp/slow-frames-2.txt" \
    core:close_pane wait:2 "frames:$tmp/slow-frames-3.txt" quit \
    | PYTTY_DEBUG_DRAWABLE_DELAY_MS=1300 "$here/smoke.sh" - 2> "$tmp/slow.log" \
    || { cat "$tmp/slow.log" >&2; fail "closing panes with slow drawables: the run failed"; }
  cat "$tmp/slow.log" >&2
  local slow_frames
  slow_frames=$(cat "$tmp"/slow-frames-[123].txt)
  grep -q 'frame skipped' "$tmp/slow.log" || fail "slow drawables: no frame was skipped, the delay did not work: ${slow_frames//$'\n'/;}"
  [[ $(grep -c . <<<"$slow_frames") -eq 7 ]] || fail "slow drawables: expected 2, 3, then 2 panes: ${slow_frames//$'\n'/;}"
  awk '{ if ($4 != $6 || $6 == "0x0") bad = 1 } END { exit bad }' <<<"$slow_frames" \
    || fail "slow drawables: a pane shows a frame of another size than its view: ${slow_frames//$'\n'/;}"
  ! grep -q 'main thread blocked\|main thread was busy\|closing pane .* took' "$tmp/slow.log" \
    || fail "slow drawables: the main thread waited for a draw: $(grep 'main thread\|closing pane' "$tmp/slow.log" | tr '\n' ';')"
  echo "checks: closing panes under output ok ($(grep -c 'main thread was busy' "$tmp/close.log" || true) slow main thread turns;" \
    "with slow drawables $(grep -c 'frame skipped' "$tmp/slow.log") frames skipped and drawn again)"
}

# A full repaint under synchronized output (DECSET 2026) never shows half done. Claude Code
# repaints its whole history: it holds rendering, sets the title, clears the screen and the
# scrollback, writes every line, releases. Every frame a pane presents must show one repaint
# complete (the old screen or the new one), never the cleared, partly painted screen. The
# repaints arrive in small writes (a macOS PTY hands out about 1 KiB per read, so the reader
# parses each on its own) with a random gap before the next hold, in three panes at once: a
# render thread wakes for the repaint before (and the title) and waits for the terminal while
# the first read of the next one is parsed. `screens:` records the text of every presented
# frame. PYTTY_SYNC_REPAINTS and PYTTY_SYNC_LINES change how many repaints of how many lines.
check main sync-repaint
check_sync_repaint() {
  rm -rf "$PYTTY_STATE_DIR"
  # repaint.pl <repaints> <lines>: repaint i writes the lines "pytty-sync <i> line <k> xxx..."
  # (k = 1 .. lines, so the screen shows the last ones), then it waits for the check to quit.
  cat > "$tmp/repaint.pl" <<'PERL'
use strict;
use Time::HiRes qw(usleep);
my ($count, $lines) = @ARGV;
sub put { my $s = shift; while (length $s) { my $n = syswrite STDOUT, $s; die "write: $!" unless defined $n; substr($s, 0, $n) = "" } }
for my $i (1 .. $count) {
  my $out = "\e[?2026h\e]0;pytty-sync $i\a\e[2J\e[3J\e[H";
  for my $k (1 .. $lines) {
    my $line = "pytty-sync $i line $k ";
    $out .= $line . ("x" x (40 - length $line)) . ($k < $lines ? "\r\n" : "");
  }
  for (my $at = 0; $at < length $out; $at += 1024) {
    put(substr $out, $at, 1024);
    usleep(int rand 400);
  }
  put("\e[?2026l");
  usleep(int rand 20000);
}
sleep 600;
PERL
  local repaints=${PYTTY_SYNC_REPAINTS:-300} lines=${PYTTY_SYNC_LINES:-2000} pane
  {
    printf '%s\n' until:prompt core:split:right until:panes:2 core:split:down until:panes:3 screens:start
    for pane in 1 2 3; do printf '%s\n' "click:$pane:0.5,0.5" "type:clear; perl $tmp/repaint.pl $repaints $lines" enter; done
    for pane in 1 2 3; do printf '%s\n' "click:$pane:0.5,0.5" "until:text:pytty-sync $repaints line $lines x"; done
    printf '%s\n' wait:0.3 "screens:$tmp/screens.txt" quit
  } | "$here/smoke.sh" -
  # The next check starts from one pane, not these three.
  rm -rf "$PYTTY_STATE_DIR"
  # Per pane: a frame is complete when its rows are the last lines of one repaint ("pytty-sync
  # <i> line <k> x...", k up to $lines); frames before the first one (the prompt, the command)
  # do not count. A frame of a repaint whose hold timed out (1 s) would count as partial too.
  awk -v want="$repaints" -v lines="$lines" '
    function done_frame(   j, f) {
      if (pane == "") return
      frames[pane]++
      bad = rows == 0; repaint = ""; any = 0
      for (j = 1; j <= rows; j++) {
        if (row[j] ~ /^pytty-sync /) any = 1
        split(row[j], f, " ")
        if (f[1] != "pytty-sync" || f[3] != "line" || f[4] != lines - rows + j || f[5] !~ /^x+$/) bad = 1
        else if (repaint == "") repaint = f[2]
        else if (f[2] != repaint) bad = 1
      }
      if (!bad) { started[pane] = 1; shown[pane, repaint] = 1; last[pane] = repaint; return }
      if (started[pane] || any) {
        partial[pane]++
        if (example == "") example = "pane " pane ": " row[1] " / " row[2] " / ... / " row[rows]
      }
    }
    /^pane / { done_frame(); pane = $2; rows = 0; next }
    { row[++rows] = substr($0, 2) }
    END {
      done_frame()
      for (p in frames) {
        n = 0
        for (k in shown) { split(k, key, SUBSEP); if (key[1] == p) n++ }
        printf "pane %s: %d frames, %d repaints shown complete, %d partial, last %s\n", p, frames[p], n, partial[p] + 0, last[p]
        if (partial[p] || last[p] != want || n < want / 10) failed = 1
        panes++
      }
      if (example != "") print "first partial frame, " example
      exit failed || panes != 3
    }' "$tmp/screens.txt" > "$tmp/sync.txt" || fail "a pane presented a partly painted repaint: $(tr '\n' ';' < "$tmp/sync.txt")"
  echo "checks: synchronized repaint ok ($(tr '\n' ';' < "$tmp/sync.txt"))"
}

# A pinned pane (pin_pane) has one view, and it is in the tab on screen: after pinning, in a
# new tab, after core and native tab switches, while another pane is zoomed, with the focus
# moving in and out of it. Unpinning puts it back into the tab's own panes.
check main pinned-pane
check_pinned_pane() {
  "$here/smoke.sh" - <<STEPS
until:prompt
core:split:down
wait:0.5
core:pin_pane
wait:0.3
layout:$tmp/pin.txt
core:new_tab
wait:0.6
layout:$tmp/pin.txt
core:previous_tab
wait:0.3
layout:$tmp/pin.txt
core:next_tab
wait:0.3
layout:$tmp/pin.txt
native:nexttab
wait:0.3
layout:$tmp/pin.txt
core:focus_pane:down
wait:0.2
layout:$tmp/pin.txt
core:focus_pane:up
wait:0.2
core:split:right
wait:0.5
core:toggle_zoom
wait:0.3
layout:$tmp/pin.txt
core:focus_pane:down
wait:0.2
core:pin_pane
wait:0.3
layout:$tmp/pin.txt
notifications:$tmp/log.txt
quit
STEPS
  # Every state: "pinned pane2 in tab <shown> selected <on screen> frame x,y WxH of ...".
  pins=$(grep -c '^  pinned pane2 ' "$tmp/pin.txt" || true)
  [[ $pins -eq 7 ]] || fail "pinned pane missing from a state ($pins of 7): $(cat "$tmp/pin.txt")"
  awk '/^  pinned/ { split($10, size, "x"); if ($5 != $7 || size[1] < 100 || size[2] < 50) bad = 1 } END { exit bad }' \
    "$tmp/pin.txt" || fail "pinned pane not in the tab on screen, or without a size: $(cat "$tmp/pin.txt")"
  state() { block "$tmp/pin.txt" "$1"; }
  [[ $(grep '^  pinned' "$tmp/pin.txt" | awk '{ printf "%s ", $5 }') == "1 2 1 2 1 1 1 " ]] \
    || fail "pinned pane did not follow the tab switches: $(cat "$tmp/pin.txt")"
  state 6 | grep -q 'focus pane2 responder pane2' || fail "focus did not move into the pinned pane: $(state 6)"
  state 7 | grep -q 'focus pane4 responder pane4 zoomed \["pane4"' || fail "zoom did not keep the pinned pane: $(state 7)"
  state 8 | grep -q 'panes \["pane1+pane4+pane2"' || fail "unpinning did not put the pane back: $(state 8)"
  state 8 | grep -q pinned && fail "still pinned after unpinning: $(state 8)"
  # The native tab click moved the view at once, not only when the core answered.
  [[ $(tail -1 "$tmp/log.txt") == "pinned pane2 to tab 1 (native tab)" ]] \
    || fail "native tab click did not take the pinned pane along: $(cat "$tmp/log.txt")"
  echo "checks: pinned pane ok"
}

# Split a bottom-docked pane. Both terminal views must occupy distinct rectangles in
# the selected native tab, with both pin buttons lit, before and after a tab switch.
check main pinned-split
check_pinned_split() {
  rm -rf "$PYTTY_STATE_DIR"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:split:down
wait:0.4
bar:pin
core:new_tab
wait:0.5
core:focus_pane:down
wait:0.3
menu:$tmp/pin-split-menu.txt
core:split:right
wait:0.5
layout:$tmp/pin-split.txt
native:nexttab
wait:0.5
layout:$tmp/pin-split.txt
quit
STEPS
  awk '/^ +Split Right( |$)/ { count++; if (/disabled/) bad = 1 } END { exit !(count == 2 && !bad) }' \
    "$tmp/pin-split-menu.txt" || fail "Split Right unavailable in Shell or context menu"
  for state in 1 2; do
    tab=$((3 - state))
    block "$tmp/pin-split.txt" "$state" | awk -v tab="$tab" '
      $1 == "pinned" && ($2 == "pane2" || $2 == "pane4") {
        split($9, pos, ","); split($10, size, "x")
        if ($5 != tab || $7 != tab || size[1] < 100 || size[2] < 50) bad = 1
        x[$2] = pos[1]; y[$2] = pos[2]; width[$2] = size[1]
      }
      ($1 == "pane2" || $1 == "pane4") && $8 == "on" { lit[$1] = 1 }
      END {
        exit !(length(x) == 2 && length(lit) == 2 && !bad &&
               y["pane2"] == y["pane4"] && x["pane4"] >= x["pane2"] + width["pane2"])
      }' || fail "pinned split in tab $tab: $(block "$tmp/pin-split.txt" "$state")"
  done
  echo "checks: pinned split ok"
}

# Pinning, unpinning and swapping leave the keyboard focus where it was (core and first
# responder), whether the pane that moves has it or not; clicks still move it both ways.
check main pinned-focus
check_pinned_focus() {
  rm -rf "$PYTTY_STATE_DIR"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:split:right
wait:0.5
core:pin_pane
wait:0.5
layout:$tmp/pin-focus.txt
type:echo \$PYTTY_PANE > $tmp/typed-pinned.txt
enter
wait:0.5
click:1:0.5,0.5
wait:0.3
layout:$tmp/pin-focus.txt
click:2:0.98,-0.02
wait:0.5
layout:$tmp/pin-focus.txt
core:split:down
wait:0.5
click:2:0.98,-0.02
wait:0.5
layout:$tmp/pin-focus.txt
core:pin_pane
wait:0.5
layout:$tmp/pin-focus.txt
type:echo \$PYTTY_PANE > $tmp/typed-swapped.txt
enter
wait:0.5
click:1:0.5,0.5
wait:0.3
layout:$tmp/pin-focus.txt
click:3:0.5,0.5
wait:0.3
layout:$tmp/pin-focus.txt
quit
STEPS
  focus() { block "$tmp/pin-focus.txt" "$1" | grep -o 'focus pane[0-9]* responder pane[0-9]*' | head -1; }
  # State: what happened just before it, and where the focus must be.
  for want in "1 pinned the focused pane: 2" "2 clicked the tab's pane: 1" "3 unpinned another pane: 1" \
              "4 pinned another pane: 3" "5 swapped the focused pane in: 3" "6 clicked the tab's pane: 1" \
              "7 clicked the pinned pane: 3"; do
    state=${want%% *} pane=${want##* } what=${want#* }
    [[ $(focus "$state") == "focus pane$pane responder pane$pane" ]] \
      || fail "focus after ${what%:*} is not on pane$pane: $(block "$tmp/pin-focus.txt" "$state")"
  done
  [[ $(cat "$tmp/typed-pinned.txt" 2>/dev/null) == 2 && $(cat "$tmp/typed-swapped.txt" 2>/dev/null) == 3 ]] \
    || fail "typing after pinning went elsewhere: $(cat "$tmp"/typed-*.txt 2>/dev/null | tr '\n' ' ')"
  echo "checks: pinned focus ok"
}

# Session restore with a pinned pane: focus in the pinned pane comes back there, and focus
# in a tab comes back in the tab (core and first responder).
check main pinned-restore
check_pinned_restore() {
  local state=$tmp/state-pinned-restore
  rm -rf "$state"
  : > "$PYTTY_CONFIG"
  PYTTY_STATE_DIR="$state" "$here/smoke.sh" - <<STEPS
until:prompt
core:split:right
until:panes:2
core:pin_pane
wait:0.5
core:new_tab
until:panes:3
core:focus_pane:right
wait:0.5
layout:$tmp/pin-restore-before.txt
quit
STEPS
  PYTTY_STATE_DIR="$state" "$here/smoke.sh" - <<STEPS
until:prompt
until:panes:3
layout:$tmp/pin-restore-pinned.txt
type:echo \$PYTTY_PANE > $tmp/pin-restore-typed1.txt
enter
wait:0.5
core:focus_pane:left
wait:0.5
layout:$tmp/pin-restore-tab-before.txt
quit
STEPS
  PYTTY_STATE_DIR="$state" "$here/smoke.sh" - <<STEPS
until:prompt
until:panes:3
layout:$tmp/pin-restore-tab.txt
type:echo \$PYTTY_PANE > $tmp/pin-restore-typed2.txt
enter
wait:0.5
quit
STEPS
  pinned_line() { grep '^  pinned ' "$1" | head -1; }
  local line1 pinned1 line2 pinned2 tab_pane
  line1=$(pinned_line "$tmp/pin-restore-pinned.txt")
  pinned1=$(awk '{ print $2 }' <<< "$line1")
  [[ -n $pinned1 ]] || fail "pinned-restore: pinned pane did not come back: $(cat "$tmp/pin-restore-pinned.txt")"
  grep -q "focus $pinned1 responder $pinned1" <<< "$line1" \
    || fail "pinned-restore: focus did not come back in $pinned1: $line1"
  [[ $(cat "$tmp/pin-restore-typed1.txt" 2>/dev/null) == "${pinned1#pane}" ]] \
    || fail "pinned-restore: typing went to $(cat "$tmp/pin-restore-typed1.txt" 2>/dev/null), not $pinned1"

  line2=$(pinned_line "$tmp/pin-restore-tab.txt")
  pinned2=$(awk '{ print $2 }' <<< "$line2")
  [[ -n $pinned2 ]] || fail "pinned-restore: pinned pane missing after second relaunch: $(cat "$tmp/pin-restore-tab.txt")"
  ! grep -q "focus $pinned2 " <<< "$line2" \
    && ! grep -q "responder $pinned2 " <<< "$line2" \
    || fail "pinned-restore: focus stayed in $pinned2 when saved in a tab: $line2"
  tab_pane=$(grep -o 'focus pane[0-9]*' <<< "$line2" | awk '{ print $2 }')
  [[ -n $tab_pane ]] && grep -q "focus $tab_pane responder $tab_pane" <<< "$line2" \
    || fail "pinned-restore: focus and responder disagree in tab: $line2"
  [[ $(cat "$tmp/pin-restore-typed2.txt" 2>/dev/null) == "${tab_pane#pane}" ]] \
    || fail "pinned-restore: typing in tab went to $(cat "$tmp/pin-restore-typed2.txt" 2>/dev/null), not $tab_pane"
  echo "checks: pinned restore focus ok"
}

# Multi input (broadcast_toggle, shift+cmd+I). Tab 1 has pane1 and pane2, pane3 is pinned,
# pane4 is tab 2. A short press: typing in pane1 reaches the tab's own panes only. Holding
# the shortcut opens the core's chooser over the state that was (the press does not leave it
# toggled off); "also pinned panes" adds pane3, "also other tabs" pane4; a short press stops.
# Every shell writes a file named after its pane, so the files tell who got the typing (the
# waits after enter: until the shells wrote them).
check main multi-input
check_multi_input() {
  rm -rf "$PYTTY_STATE_DIR"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:split:right
until:panes:2
core:split:down
until:panes:3
core:pin_pane
wait:0.5
core:new_tab
until:panes:4
core:select_tab:1
wait:0.4
click:1:0.5,0.5
wait:0.3
layout:$tmp/multi-layout.txt
key:cmd+shift+i
wait:0.3
type:: > $tmp/multi-short-\$PYTTY_PANE
enter
wait:0.5
hold:cmd+shift+i
wait:0.3
chooser:$tmp/chooser-tab.txt
chooserrow:Pinned Panes
wait:0.3
type:: > $tmp/multi-pinned-\$PYTTY_PANE
enter
wait:0.5
hold:cmd+shift+i
wait:0.3
chooser:$tmp/chooser-pinned.txt
chooserrow:Other Tabs
wait:0.3
type:: > $tmp/multi-tabs-\$PYTTY_PANE
enter
wait:0.5
key:cmd+shift+i
wait:0.3
chooser:$tmp/chooser-none.txt
type:: > $tmp/multi-off-\$PYTTY_PANE
enter
wait:0.5
notifications:$tmp/multi-log.txt
quit
STEPS
  block "$tmp/multi-layout.txt" 1 | grep -q 'panes \["pane1+pane2", "pane4"\] active 0 .* focus pane1' \
    && block "$tmp/multi-layout.txt" 1 | grep -q '^  pinned pane3 ' \
    || fail "multi input: not two tabs and a pinned pane: $(cat "$tmp/multi-layout.txt")"
  # The panes that got what was typed after each step.
  got() { (cd "$tmp" && ls | sed -n "s/^multi-$1-//p" | sort | tr '\n' ' '); }
  [[ $(got short) == "1 2 " ]] || fail "multi input: a short press reached panes '$(got short)', not the tab's 1 2"
  [[ $(got pinned) == "1 2 3 " ]] || fail "multi input: with the pinned panes typing reached '$(got pinned)', not 1 2 3"
  [[ $(got tabs) == "1 2 3 4 " ]] || fail "multi input: with the other tabs typing reached '$(got tabs)', not 1 2 3 4"
  [[ $(got off) == "1 " ]] || fail "multi input: after stopping typing reached '$(got off)', not 1 alone"
  chooser() {
    printf '%s\n' "Broadcast Input to All Panes in Tab$1" "Broadcast Input Also to Other Tabs of Window" \
      "Broadcast Input Also to Pinned Panes$2" "Broadcast Input to All Panes in All Windows" --- \
      "Broadcast Input Only From This Pane" --- "Stop Broadcasting Input"
  }
  [[ $(cat "$tmp/chooser-tab.txt") == "$(chooser " (on)" "")" ]] \
    || fail "multi input: the chooser of a held shortcut: $(cat "$tmp/chooser-tab.txt")"
  [[ $(cat "$tmp/chooser-pinned.txt") == "$(chooser " (on)" " (on)")" ]] \
    || fail "multi input: the chooser does not show the pinned panes on: $(cat "$tmp/chooser-pinned.txt")"
  [[ ! -s "$tmp/chooser-none.txt" ]] || fail "multi input: a short press opened the chooser: $(cat "$tmp/chooser-none.txt")"
  # Each hold: the press runs the menu's item once, every repeat stops at the view (the core
  # opens the chooser on the first), and the chooser was asked for once.
  [[ $(grep -c '^key cmd+shift+i press: menu On$' "$tmp/multi-log.txt") -eq 4 \
    && $(grep -c '^key cmd+shift+i repeat: held$' "$tmp/multi-log.txt") -eq 6 \
    && $(grep -c '^broadcast chooser at pane1$' "$tmp/multi-log.txt") -eq 2 ]] \
    || fail "multi input: presses, repeats or choosers: $(cat "$tmp/multi-log.txt")"
  ! grep -q 'repeat: menu' "$tmp/multi-log.txt" || fail "multi input: a repeat ran the menu item again: $(cat "$tmp/multi-log.txt")"
  echo "checks: multi input ok"
}

# A held shortcut that acts once per press: cmd+2 held on tab 1 selects tab 2 once, and held
# again on tab 2 does nothing. The menu bar never sends an action for a repeat (what ran
# the item again and flashed the Window menu's title): `key:`/`hold:` dispatch as AppKit
# does (window, then the main menu's own key equivalent matching) and the log has what the
# menu reported (NSMenu's willSendAction), so after the first press the menu sends nothing
# and no menu opens. The same with the keyboard focus in the find bar's field, where a
# shortcut that steps (cmd+g, Find Next) and editing (cmd+z, Undo) still repeat through the
# menu.
check main held-shortcuts
check_held_shortcuts() {
  rm -rf "$PYTTY_STATE_DIR"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_tab
until:panes:2
core:select_tab:1
wait:0.4
layout:$tmp/held.txt
hold:cmd+2
wait:0.4
layout:$tmp/held.txt
hold:cmd+2
wait:0.4
layout:$tmp/held.txt
notifications:$tmp/held-log.txt
find:x
wait:0.3
layout:$tmp/held.txt
hold:cmd+z
hold:cmd+2
hold:cmd+g
wait:0.2
layout:$tmp/held.txt
notifications:$tmp/held-find-log.txt
quit
STEPS
  active() { block "$tmp/held.txt" "$1" | sed -n 's/^window .* active \([0-9]*\) .*/\1/p'; }
  [[ "$(active 1) $(active 2) $(active 3)" == "0 1 1" ]] \
    || fail "held cmd+2: tabs selected $(active 1) $(active 2) $(active 3), not 0 1 1: $(cat "$tmp/held.txt")"
  [[ $(grep -c '^key cmd+2 press: menu Select Tab 2$' "$tmp/held-log.txt") -eq 2 \
    && $(grep -c '^key cmd+2 repeat: held$' "$tmp/held-log.txt") -eq 6 ]] \
    || fail "held cmd+2: the repeats were not swallowed before the menu: $(cat "$tmp/held-log.txt")"
  ! grep -q '^key cmd+2 repeat: menu' "$tmp/held-log.txt" || fail "held cmd+2 reached the menu bar: $(cat "$tmp/held-log.txt")"
  ! grep -q '^menu tracking' "$tmp/held-find-log.txt" || fail "a menu opened while shortcuts were held: $(cat "$tmp/held-find-log.txt")"
  # In the find bar: the log from here on.
  # (The log has no newline after its last line.)
  tail -n +"$(($(grep -c '' "$tmp/held-log.txt") + 1))" "$tmp/held-find-log.txt" > "$tmp/held-find.txt"
  block "$tmp/held.txt" 4 | grep -q 'focus pane2 responder -$' \
    || fail "held cmd+2 in the find bar: the find field does not have the keyboard: $(block "$tmp/held.txt" 4)"
  [[ $(active 5) == 1 ]] || fail "held cmd+2 in the find bar: tab $(active 5) selected: $(block "$tmp/held.txt" 5)"
  [[ $(grep -c '^key cmd+2 press: menu Select Tab 2$' "$tmp/held-find.txt") -eq 1 \
    && $(grep -c '^key cmd+2 repeat: held$' "$tmp/held-find.txt") -eq 3 ]] \
    || fail "held cmd+2 in the find bar: the repeats were not swallowed before the menu: $(cat "$tmp/held-find.txt")"
  [[ $(grep -c '^key cmd+g repeat: menu Find Next$' "$tmp/held-find.txt") -eq 3 ]] \
    || fail "held cmd+g does not repeat through the menu: $(cat "$tmp/held-find.txt")"
  # Held first, while the field has the keyboard (Select Tab 2 gives it to the terminal):
  # the window leaves the press and every repeat to the menu, whose Undo is the field's
  # (disabled here, with nothing to undo), although the core binds cmd+z to Undo Close.
  [[ $(grep -c '^key cmd+z press: menu' "$tmp/held-find.txt") -eq 1 \
    && $(grep -c '^key cmd+z repeat: menu' "$tmp/held-find.txt") -eq 3 ]] \
    || fail "held cmd+z in the find bar does not repeat: $(cat "$tmp/held-find.txt")"
  echo "checks: held shortcuts ok"
}

# A pane's line of $tmp/bars.txt: "  pane1 frame x,y WxH bar <h> pin <on|off|none> terminal x,y WxH grid CxR title ...".
pane() { block "$tmp/bars.txt" "$1" | awk -v p="$2" -v f="$3" '$1 == p { print $f }'; }
bars() { block "$tmp/bars.txt" "$1" | awk '$5 == "bar" { printf "%s:%s:%s ", $1, $6, $8 }'; }
rows() { pane "$1" "$2" 13 | cut -dx -f2; }

# Pane title bars (window.pane_title_bars, "split" by default): a bar on every pane while
# more than one is on screen, inside the pane's frame, so the terminal and its grid are
# that much lower; the pin button pins and unpins; dragging a bar onto another pane moves
# the pane to the nearest side (other windows included), never onto itself or the pinned pane.
check main title-bars
check_title_bars() {
  rm -rf "$PYTTY_STATE_DIR" # not the windows the check before left (session restore)
  "$here/smoke.sh" - <<STEPS
until:prompt
layout:$tmp/bars.txt
core:split:right
wait:0.6
type:printf '\\e]0;hello bar\\a'; sleep 100
enter
wait:0.5
layout:$tmp/bars.txt
bar:pin
wait:0.4
layout:$tmp/bars.txt
core:focus_pane:right
wait:0.2
menu:$tmp/menu.txt
core:focus_pane:left
wait:0.2
core:split:down
wait:0.6
bar:hover:3:0.5,0.5
bar:hover:2:0.5,0.5
bar:drop:1:0.1,0.5
wait:0.4
layout:$tmp/bars.txt
bar:drop:1:0.9,0.5
wait:0.4
layout:$tmp/bars.txt
bar:drop:1:0.5,0.1
wait:0.4
layout:$tmp/bars.txt
bar:drop:1:0.5,0.9
wait:0.4
layout:$tmp/bars.txt
core:toggle_zoom
wait:0.3
layout:$tmp/bars.txt
core:toggle_zoom
wait:0.2
core:focus_pane:right
wait:0.2
bar:pin
wait:0.4
core:toggle_zoom
wait:0.3
layout:$tmp/bars.txt
core:toggle_zoom
wait:0.2
core:new_window
wait:0.8
bar:drop:1:0.5,0.1
wait:0.6
layout:$tmp/bars.txt
notifications:$tmp/log.txt
quit
STEPS
  [[ $(bars 1) == "pane1:0:none " ]] || fail "a single pane has a title bar: $(block "$tmp/bars.txt" 1)"
  [[ $(bars 2) == "pane1:22:off pane2:22:off " ]] || fail "split panes without title bars: $(block "$tmp/bars.txt" 2)"
  [[ $(pane 2 pane1 10) == "0,22" && $(rows 2 pane1) -lt $(rows 1 pane1) ]] \
    || fail "the title bar is not taken from the terminal's grid: $(block "$tmp/bars.txt" 2)"
  block "$tmp/bars.txt" 2 | grep -q 'pane2 .* title "hello bar"' || fail "title bar without the pane's title: $(block "$tmp/bars.txt" 2)"
  [[ $(bars 3) == "pane1:22:off pane2:22:on " ]] || fail "pin button did not pin: $(block "$tmp/bars.txt" 3)"
  block "$tmp/bars.txt" 3 | grep -q '^  pinned pane2 ' || fail "pin button did not pin: $(block "$tmp/bars.txt" 3)"
  [[ $(grep -c 'Show Pane in All Tabs.* (on)' "$tmp/menu.txt") -eq 2 ]] \
    || fail "View and context menus do not check Show Pane in All Tabs: $(grep 'All Tabs' "$tmp/menu.txt")"
  # pane3 dropped on each side of pane1: left, right, above, below.
  [[ $(pane 4 pane3 3) == "0,0" && $(pane 4 pane1 3) == *",0" && $(pane 4 pane1 3) != "0,0" ]] || fail "drop left: $(block "$tmp/bars.txt" 4)"
  [[ $(pane 5 pane1 3) == "0,0" && $(pane 5 pane3 3) == *",0" && $(pane 5 pane3 3) != "0,0" ]] || fail "drop right: $(block "$tmp/bars.txt" 5)"
  [[ $(pane 6 pane3 3) == "0,0" && $(pane 6 pane1 3) == "0,"* && $(pane 6 pane1 3) != "0,0" ]] || fail "drop above: $(block "$tmp/bars.txt" 6)"
  [[ $(pane 7 pane1 3) == "0,0" && $(pane 7 pane3 3) == "0,"* && $(pane 7 pane3 3) != "0,0" ]] || fail "drop below: $(block "$tmp/bars.txt" 7)"
  grep -q '^bar: pane3 on pane3 rejected' "$tmp/log.txt" || fail "a pane can be dropped on itself: $(cat "$tmp/log.txt")"
  grep -q '^bar: pane3 on pane2 rejected' "$tmp/log.txt" || fail "a pane can be dropped on the pinned pane: $(cat "$tmp/log.txt")"
  # Zoomed next to the pinned pane, and zoomed without one: collapsed siblings keep thin bars.
  [[ $(bars 8) == "pane1:22:off pane3:22:off pane2:22:on " ]] || fail "zoom next to a pinned pane: $(block "$tmp/bars.txt" 8)"
  [[ $(bars 9) == "pane1:22:none pane3:22:none pane2:22:off " ]] || fail "zoomed pane without collapsed bars: $(block "$tmp/bars.txt" 9)"
  # The new window's pane went above pane1, and its window closed.
  [[ $(block "$tmp/bars.txt" 10 | grep -c '^window') -eq 1 && $(pane 10 pane4 3) == "0,0" && $(pane 10 pane1 3) == "0,"* ]] \
    || fail "drop from another window: $(block "$tmp/bars.txt" 10)"
  echo "checks: pane title bars ok"
}

# pane_title_bars = "always": a single pane has the bar too, and a new window is that much
# taller, so its grid is the configured one (the grid of a single pane in title-bars).
check main title-bars-always title-bars
check_title_bars_always() {
  want=$(pane 1 pane1 13)
  printf '[window]\npane_title_bars = "always"\n' > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR"
  "$here/smoke.sh" - <<STEPS
until:prompt
layout:$tmp/always.txt
quit
STEPS
  : > "$PYTTY_CONFIG"
  block "$tmp/always.txt" 1 | grep -q "pane1 .* bar 22 pin off .* grid $want " \
    || fail "always: no title bar, or the window does not fit the grid $want: $(cat "$tmp/always.txt")"
  echo "checks: pane title bars always ok"
}

# Programs outlive the app (`[restore] processes`, on by default): the pty daemon owns the
# terminals. A shell with a program waiting for input survives a quit (`quit:keep`, as the
# user quits; a plain `quit` ends the programs so that runs leave none behind); the next
# run with the same state directory shows the same shell with its screen, and the program
# answers. Closing a pane still ends its program, and after the last quit neither the
# daemon nor a shell is left.
check main programs-outlive-app
check_programs_outlive_app() {
  rm -rf "$PYTTY_STATE_DIR"
  printf '[window]\nundo_close_seconds = 0\n' > "$PYTTY_CONFIG"
  daemons() { pgrep -f "pytty-ptyd --ptyd --socket $PYTTY_STATE_DIR/" || true; }
  # The waits after typed lines: their output holds no text that the typed line does not
  # (the pids aside), or there is none (sleep), so nothing on the screen marks the moment.
  # wait:1.5 after close_pane: until the daemon ended the pane's program, which the app
  # does not show.
  "$here/smoke.sh" - <<STEPS
until:prompt
type:clear; echo "shell=\$\$"; sh -c 'echo "inner=\$\$"; read word; echo "got-\$word-\$PPID"'
enter
wait:1
ax:$tmp/ax.txt
quit:keep
STEPS
  shell=$(screen | sed -n 's/^shell=\([0-9][0-9]*\).*/\1/p' | head -1)
  inner=$(screen | sed -n 's/^inner=\([0-9][0-9]*\).*/\1/p' | head -1)
  [[ -n $shell && -n $inner ]] || fail "processes: the shell did not report its pids: $(screen | tr '\n' ' ')"
  kill -0 "$shell" 2>/dev/null || fail "processes: the shell ($shell) ended with the app"
  kill -0 "$inner" 2>/dev/null || fail "processes: the program ($inner) ended with the app"
  [[ -n $(daemons) ]] || fail "processes: no pty daemon serves $PYTTY_STATE_DIR"
  grep -q '^process = ' "$PYTTY_STATE_DIR/pytty/session.toml" \
    || fail "processes: the saved session names no daemon session: $(cat "$PYTTY_STATE_DIR/pytty/session.toml")"
  if ls "$PYTTY_STATE_DIR"/pytty/*.snapshot >/dev/null 2>&1; then fail "processes: the screen was written to disk"; fi
  "$here/smoke.sh" - <<STEPS
until:text:inner=
ax:$tmp/ax-restored.txt
type:again
enter
until:text:got-again-
type:echo "now=\$\$"
enter
wait:0.8
ax:$tmp/ax.txt
core:split:right
until:panes:2
type:sleep 4321
enter
wait:0.8
core:close_pane
wait:1.5
type:echo "sleeps-\$(pgrep -f 'sleep 4321' | wc -l | tr -d ' ')-left"
enter
wait:0.8
ax:$tmp/ax-closed.txt
notifications:$tmp/log.txt
quit
STEPS
  restored=$(sed -n '/^value:/,$p' "$tmp/ax-restored.txt")
  grep -q "^shell=$shell" <<<"$restored" && grep -q "^inner=$inner" <<<"$restored" \
    || fail "processes: the screen did not come back: $(tr '\n' ' ' <<<"$restored")"
  screen | grep -q "^got-again-$shell" || fail "processes: the program did not carry on: $(screen | tr '\n' ' ')"
  screen | grep -q "^now=$shell" || fail "processes: the pane is not attached to shell $shell: $(screen | tr '\n' ' ')"
  grep -q 'Close this pane? sleep is still running' "$tmp/log.txt" \
    || fail "processes: closing the pane did not ask about sleep: $(cat "$tmp/log.txt")"
  sed -n '/^value:/,$p' "$tmp/ax-closed.txt" | grep -q '^sleeps-0-left' \
    || fail "processes: closing the pane did not end its program: $(tr '\n' ' ' < "$tmp/ax-closed.txt")"
  for _ in $(seq 50); do
    if [[ -z $(daemons) ]] && ! kill -0 "$shell" 2>/dev/null; then break; fi
    sleep 0.1
  done
  if kill -0 "$shell" 2>/dev/null; then fail "processes: the shell ($shell) outlived quit"; fi
  [[ -z $(daemons) ]] || fail "processes: a pty daemon was left behind: $(daemons | tr '\n' ' ')"
  : > "$PYTTY_CONFIG"
  echo "checks: programs outlive the app ok (shell $shell)"
}

# Two notifications of a pane in a tab that is not selected go when the pane comes into
# view (ADR 0002): smoke runs log each post and each removal. A smoke run never makes a
# window key, so corefocus gives the window the keyboard focus in the core.
check main notifications-go
check_notifications_go() {
  rm -rf "$PYTTY_STATE_DIR" # not the windows the pane checks left (session restore)
  "$here/smoke.sh" - <<STEPS
until:prompt
type:sleep 1; printf '\033]9;one\007'; printf '\033]9;two\007'
enter
core:new_tab
until:log:: two
core:select_tab:1
corefocus
wait:0.5
notifications:$tmp/notify.txt
quit
STEPS
  [[ $(grep -Ec ': (one|two)$' "$tmp/notify.txt") == 2 ]] || fail "two notifications were not posted: $(cat "$tmp/notify.txt")"
  [[ $(grep -c '^withdraw pane-notification-' "$tmp/notify.txt") == 2 ]] \
    || fail "the notifications of the pane did not go: $(cat "$tmp/notify.txt")"
  echo "checks: notifications go ok"
}

# The pane closes: its notifications go too, with no focus on the pane at all.
check main notifications-go-with-pane
check_notifications_go_with_pane() {
  export PYTTY_STATE_DIR=$tmp/state-notify-close
  "$here/smoke.sh" - <<STEPS
until:prompt
type:sleep 1; printf '\033]9;one\007'; printf '\033]9;two\007'; sleep 1; exit
enter
core:new_tab
until:logs:2:withdraw pane-notification-
notifications:$tmp/notify-close.txt
quit
STEPS
  [[ $(grep -c '^withdraw pane-notification-' "$tmp/notify-close.txt") == 2 ]] \
    || fail "the notifications of a closed pane did not go: $(cat "$tmp/notify-close.txt")"
  echo "checks: notifications go with the pane ok"
}

# The app ends: the ids that the core still has go, none before.
check main notifications-go-at-quit
check_notifications_go_at_quit() {
  export PYTTY_STATE_DIR=$tmp/state-notify-quit
  "$here/smoke.sh" - 2> "$tmp/notify-quit.err" <<STEPS
until:prompt
type:sleep 1; printf '\033]9;one\007'; printf '\033]9;two\007'
enter
core:new_tab
until:log:: two
notifications:$tmp/notify-quit.txt
quit
STEPS
  grep -q '^pane1: .*: two$' "$tmp/notify-quit.txt" || fail "no notification before quit: $(cat "$tmp/notify-quit.txt")"
  ! grep -q '^withdraw' "$tmp/notify-quit.txt" || fail "a notification went before quit: $(cat "$tmp/notify-quit.txt")"
  [[ $(grep -c 'pytty smoke: withdraw pane-notification-' "$tmp/notify-quit.err") == 2 ]] \
    || fail "the notifications did not go at quit: $(cat "$tmp/notify-quit.err")"
  echo "checks: notifications go at quit ok"
}

# A pane in view posts nothing, also while the find field has the focus (the pane stays the
# focused pane of the core).
check main notifications-in-view
check_notifications_in_view() {
  export PYTTY_STATE_DIR=$tmp/state-notify-find
  # wait:2.5: nothing may be posted, so there is nothing to wait for but time.
  "$here/smoke.sh" - <<STEPS
until:prompt
corefocus
find:zzz
type:sleep 1; printf '\033]9;seen\007'
enter
wait:2.5
notifications:$tmp/notify-find.txt
quit
STEPS
  ! grep -q 'seen$' "$tmp/notify-find.txt" || fail "a pane in view posted: $(cat "$tmp/notify-find.txt")"
  echo "checks: no notification for a pane in view ok"
}

# A click on the notification of a pane in the hidden hotkey window shows that window.
check main notification-hotkey-click
check_notification_hotkey_click() {
  export PYTTY_STATE_DIR=$tmp/state-notify-hotkeyclick
  cp "$PYTTY_CONFIG" "$tmp/config-before-hotkey.toml"
  printf '[hotkey]\nshortcut = "ctrl+grave"\n' > "$PYTTY_CONFIG"
  # The waits after hotkey and reveal let the panel slide.
  "$here/smoke.sh" - <<STEPS
until:prompt
hotkey
wait:1.2
type:sleep 2; printf '\033]9;from panel\007'
enter
wait:0.3
hotkey:hide
wait:1.5
windows:$tmp/hotkey-hidden.txt
until:log:: from panel
notifications:$tmp/notify-hotkey.txt
reveal:hotkey
wait:1.5
windows:$tmp/hotkey-shown.txt
quit
STEPS
  cp "$tmp/config-before-hotkey.toml" "$PYTTY_CONFIG"
  grep -q '^pane[0-9]*: .*: from panel$' "$tmp/notify-hotkey.txt" \
    || fail "the hotkey window pane did not post: $(cat "$tmp/notify-hotkey.txt")"
  grep 'HotkeyPanel' "$tmp/hotkey-hidden.txt" | grep -q 'visible false' \
    || fail "the hotkey window was not hidden: $(cat "$tmp/hotkey-hidden.txt")"
  grep 'HotkeyPanel' "$tmp/hotkey-shown.txt" | grep -q 'visible true' \
    || fail "the click did not show the hotkey window: $(cat "$tmp/hotkey-shown.txt")"
  echo "checks: click on a hotkey window notification ok"
  export PYTTY_STATE_DIR=$tmp/state
}

# Escape in the empty search field closes Find in All Panes. A regression check only: it
# also passes without the search field's onKeyPress(.escape), because the field editor then
# sends cancelOperation: and the closable panel clicks its own close button (seen in the
# VM). It fails only if Escape stops closing the panel at all.
check main escape-find-all-empty
check_escape_find_all_empty() {
  "$here/smoke.sh" - <<STEPS
until:prompt
findall:
wait:0.5
escape
wait:0.5
windows:$tmp/windows.txt
quit
STEPS
  panel GlobalFindController | grep -q 'visible false' \
    || fail "escape did not close the empty find in all panes: $(panel GlobalFindController)"
  echo "checks: escape closes empty find in all panes ok"
}

# Escape with a pattern closes the panel and ends every search. The searches are read from
# the core (`searches:`, what the panes draw their highlights from), not from snapshots: a
# snapshot is what the window server last composited, and in a busy VM that can stay a
# frame behind the pane for seconds (seen: highlights the pane had rendered missing from a
# snapshot, and highlights it had removed still in snapshots 4 s later). Like the check
# above, a regression check only.
check main escape-find-all
check_escape_find_all() {
  "$here/smoke.sh" - <<STEPS
until:prompt
type:echo needle-one
enter
wait:0.5
findall:needle
wait:0.5
searches:$tmp/searching.txt
escape
wait:0.5
windows:$tmp/windows.txt
searches:$tmp/searches.txt
quit
STEPS
  panel GlobalFindController | grep -q 'visible false' \
    || fail "escape did not close find in all panes: $(panel GlobalFindController)"
  grep -Eq '^pane [0-9]+ matches [1-9]' "$tmp/searching.txt" \
    || fail "find in all panes found no match: $(cat "$tmp/searching.txt" 2>/dev/null || echo no searches: output)"
  [[ -f $tmp/searches.txt && ! -s $tmp/searches.txt ]] \
    || fail "escape left searches in the panes: $(cat "$tmp/searches.txt" 2>/dev/null || echo no searches: output)"
  echo "checks: escape closes find in all panes and ends the search ok"
}

# Escape still closes the command palette.
check main escape-palette
check_escape_palette() {
  "$here/smoke.sh" - <<STEPS
until:prompt
palette:new
wait:0.5
escape
wait:0.5
windows:$tmp/windows.txt
quit
STEPS
  panel CommandPaletteController | grep -q 'visible false' \
    || fail "escape did not close the command palette: $(panel CommandPaletteController)"
  echo "checks: escape closes the command palette ok"
}

# The activity list (issue 37) in the panel of the command palette. An empty list has one
# disabled row, and Return keeps it open. The menu item, the core action, the row of the
# command palette (with no shortcut) and the step `activity:` open it. Then six tabs report
# with OSC 7501 (report.sh) and print a marker, or post a notification (Copy). While the
# list shows: the rows come in their groups; when the selected pane (Zed) leaves the list,
# the first row is selected; when Build goes from Working to Finished, Release stays
# selected; when every pane leaves, the disabled row shows and Return keeps it open. Return
# goes to Release, to Copy (its notification goes, and its row with it), and to Tests
# through the query "Tests". Not checked: the equal-rows guard of `activityChanged` (rows
# equal to those that show change nothing); only a click with a real pointer on a row shows it.
check main activity
check_activity() {
  export PYTTY_STATE_DIR=$tmp/state-activity
  # report.sh STATE TITLE [FILE NEXT]...: an OSC 7501 report (the title in base64) and the
  # marker reported-STATE; then for each FILE, the report NEXT (then-NEXT) once the file
  # exists. The program keeps running, so that the state stays.
  cat > "$tmp/report.sh" <<'SH'
state=$1 title=$2
shift 2
printf '\033]7501;state=%s:title=%s\033\\' "$state" "$title"
echo "reported-$state"
while [ $# -ge 2 ]; do
  while [ ! -e "$1" ]; do sleep 0.1; done
  printf '\033]7501;state=%s:title=%s\033\\' "$2" "$title"
  echo "then-$2"
  shift 2
done
exec sleep 600
SH
  # The query goes back to empty (activity: then escape) before the rows are selected: a
  # change of the query makes the panel read its rows again and select the first one, on a
  # later pass of SwiftUI.
  "$here/smoke.sh" - <<STEPS
until:prompt
activity:
paletterows:$tmp/activity-empty.txt
paletterun
windows:$tmp/activity-empty-return.txt
escape
windows:$tmp/activity-shut-0.txt
menuitem:Window>Activity
windows:$tmp/activity-open-1.txt
escape
windows:$tmp/activity-shut-1.txt
core:show_activity
windows:$tmp/activity-open-2.txt
escape
windows:$tmp/activity-shut-2.txt
palette:activity
paletterows:$tmp/activity-palette.txt
paletterun
windows:$tmp/activity-open-3.txt
paletterows:$tmp/activity-open-3-rows.txt
escape
windows:$tmp/activity-shut-3.txt
activity:x
windows:$tmp/activity-open-4.txt
escape
activity:
escape
type:printf '\033]0;Copy\007'; sleep 1; printf '\033]9;Copy finished\007'; sleep 600
enter
core:new_tab
until:tabs:2
type:sh $tmp/report.sh working QnVpbGQ= $tmp/build-done done $tmp/all-idle idle
enter
until:text:reported-working
core:new_tab
until:tabs:3
type:sh $tmp/report.sh error VGVzdHM= $tmp/all-idle idle
enter
until:text:reported-error
core:new_tab
until:tabs:4
type:sh $tmp/report.sh done UmVsZWFzZQ== $tmp/all-idle idle
enter
until:text:reported-done
core:new_tab
until:tabs:5
type:sh $tmp/report.sh blocked RGVwbG95 $tmp/all-idle idle
enter
until:text:reported-blocked
core:new_tab
until:tabs:6
type:sh $tmp/report.sh working WmVk $tmp/zed-idle idle
enter
until:text:reported-working
until:log:Copy finished
activity:
paletterows:$tmp/activity-groups.txt
paletteselect:4
mark:$tmp/zed-idle
until:nopalette:Zed
paletterows:$tmp/activity-left.txt
paletteselect:2
mark:$tmp/build-done
until:palette:Finished · Tab 2
paletterows:$tmp/activity-reloaded.txt
paletterun
ax:$tmp/activity-release.txt
corefocus
activity:
paletteselect:3
paletterows:$tmp/activity-copy.txt
paletterun
until:log:withdraw pane-notification-
activity:
paletterows:$tmp/activity-copy-gone.txt
activity:Tests
paletterun
ax:$tmp/ax.txt
activity:
mark:$tmp/all-idle
until:palette:No pane needs you
paletterows:$tmp/activity-emptied.txt
paletterun
windows:$tmp/activity-emptied-return.txt
quit
STEPS
  grep -qx '\* No pane needs you |  | - (disabled)' "$tmp/activity-empty.txt" \
    || fail "activity: the empty list is not one disabled row: $(cat "$tmp/activity-empty.txt")"
  panel CommandPaletteController "$tmp/activity-empty-return.txt" | grep -q 'visible true' \
    || fail "activity: Return on the empty list closed it"
  local i ways=(- 'menuitem:Window>Activity' core:show_activity 'palette:activity, paletterun' activity:x)
  for i in 1 2 3 4; do
    panel CommandPaletteController "$tmp/activity-shut-$((i - 1)).txt" | grep -q 'visible false' \
      || fail "activity: escape did not close the list before ${ways[i]}"
    panel CommandPaletteController "$tmp/activity-open-$i.txt" | grep -q 'visible true' \
      || fail "activity: ${ways[i]} did not open the list"
  done
  grep -q '^\* Activity | [^|]* | -$' "$tmp/activity-palette.txt" \
    || fail "activity: the palette row Activity is not first or has a shortcut: $(cat "$tmp/activity-palette.txt")"
  grep -q 'No pane needs you' "$tmp/activity-open-3-rows.txt" \
    || fail "activity: the palette row did not show the list: $(cat "$tmp/activity-open-3-rows.txt")"
  # activity_rows FILE WHY ROW...: the rows of activity-FILE.txt, each up to its place (the
  # directory after it is the shell's), the selected one with "* ".
  activity_rows() {
    [[ $(sed -E 's/(Tab [0-9]+).*/\1/' "$tmp/activity-$1.txt") == "$(printf '%s\n' "${@:3}")" ]] \
      || fail "activity: $2: $(cat "$tmp/activity-$1.txt")"
  }
  activity_rows groups "the rows are not in their groups" '* Deploy | Needs you · Tab 5' \
    '  Tests | Failed · Tab 3' '  Release | Finished · Tab 4' '  Build | Working · Tab 2' \
    '  Zed | Working · Tab 6' '  Copy | Notifications · Tab 1'
  activity_rows left "the first row is not selected after the selected pane left" \
    '* Deploy | Needs you · Tab 5' '  Tests | Failed · Tab 3' '  Release | Finished · Tab 4' \
    '  Build | Working · Tab 2' '  Copy | Notifications · Tab 1'
  activity_rows reloaded "Release is not selected after Build finished" '  Deploy | Needs you · Tab 5' \
    '  Tests | Failed · Tab 3' '  Build | Finished · Tab 2' '* Release | Finished · Tab 4' \
    '  Copy | Notifications · Tab 1'
  sed -n '/^value:/,$p' "$tmp/activity-release.txt" | grep -qx 'reported-done *' \
    || fail "activity: Return did not go to Release: $(sed -n '/^value:/,$p' "$tmp/activity-release.txt" | tr '\n' ' ')"
  grep -q '^\* Copy | Notifications · Tab 1' "$tmp/activity-copy.txt" \
    || fail "activity: the row of Copy is not selected: $(cat "$tmp/activity-copy.txt")"
  ! grep -q 'Notifications' "$tmp/activity-copy-gone.txt" \
    || fail "activity: the row of Copy stayed after Return on it: $(cat "$tmp/activity-copy-gone.txt")"
  screen | grep -qx 'reported-error *' || fail "activity: Return on Tests did not go to its pane: $(screen | tr '\n' ' ')"
  grep -qx '\* No pane needs you |  | - (disabled)' "$tmp/activity-emptied.txt" \
    || fail "activity: the list did not become the disabled row: $(cat "$tmp/activity-emptied.txt")"
  panel CommandPaletteController "$tmp/activity-emptied-return.txt" | grep -q 'visible true' \
    || fail "activity: Return on the emptied list closed it"
  echo "checks: activity list ok"
  export PYTTY_STATE_DIR=$tmp/state
}

# Insert Path and Paste Escaped (Edit menu, cmd+ctrl+i and cmd+ctrl+v). The shell's folder
# (OSC 7 of the shell integration) has a folder and files whose names need quotes (a space,
# `'`, `$`, a control character). The list opens at the cursor through the shortcut, filters,
# goes into a folder or completes a file into the filter (Tab and Right) and up (Left), and Return types the path relative to
# the shell's folder, quoted: printf shows it as one argument with `$v` not expanded. Escape
# closes it. A name with a control character and clipboard text with a newline ask first
# (the sheet of dropped files) and type nothing on Cancel. With `ssh` in front (a copy of
# sed by that name) a note says why there is no list, in a window named by its text and the
# size of it (after a list). A click in the pane, a split (another first responder) and a
# key in the other pane close it, and that key reaches its pane; Escape, Space and Return in
# its own pane only close it, another key closes it and reaches the program. A remote
# folder in OSC 7 disables the menu item. A pane in a background tab (`pytty perform` from
# it) opens no list; a list closes when its pane goes to another window (a drag of its
# title bar onto a pane there) and when its pane closes. Not checked: the position at the
# cursor; insert-path-keyboard checks the keyboard (no window is key in a smoke run). The
# wait: after `pytty perform` lets its event come; a list or note that does not open shows
# nothing to wait for.
check main insert-path
# The folder of the Insert Path checks; `ssh` is a copy of sed. pane1 is the first pane (not
# the windows of the check before).
ip_files() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp/ip" "$tmp"/ip-* "$tmp"/kb-*
  mkdir -p "$tmp/ip/my dir"
  touch "$tmp/ip/my dir/inner 'q' \$v.txt" "$tmp/ip/it's \$5.txt" "$tmp/ip/ctl"$'\001'"x"
  cp /usr/bin/sed "$tmp/ssh"
}
check_insert_path() {
  local cli=${PYTTY_APP:-$(cd "$here/../../.." && pwd)/target/macos/app/debug/PyTTY.app}/Contents/Resources/bin/pytty
  ip_files
  "$here/smoke.sh" - <<STEPS
until:prompt
type:PS1='%% '; cd '$tmp/ip' && echo ready-\$((6*7))
enter
until:text:ready-42
menu:$tmp/ip-menu.txt
type:printf '<%s>\\n' 
key:cmd+ctrl+i
until:path:my dir
pathrows:$tmp/ip-top.txt
pathquery:it
pathrows:$tmp/ip-it.txt
pathkey:tab
pathrows:$tmp/ip-tab-file.txt
pathkey:tab
pathrows:$tmp/ip-tab-file-again.txt
pathquery:it
pathkey:right
pathrows:$tmp/ip-right-file.txt
pathquery:
pathkey:tab
until:path:inner
pathrows:$tmp/ip-in.txt
pathkey:left
until:path:my dir
pathrows:$tmp/ip-up.txt
pathkey:right
until:path:inner
pathkey:enter
pathrows:$tmp/ip-picked.txt
enter
until:text:<my dir/inner 'q' \$v.txt>
type:printf '<%s>\\n' 
key:cmd+ctrl+i
until:path:it's
pathkey:down
pathkey:down
pathkey:enter
enter
until:text:<it's \$5.txt>
ax:$tmp/ip-ax-pick.txt
key:cmd+ctrl+i
until:path:my dir
pathkey:escape
pathrows:$tmp/ip-escaped.txt
key:cmd+ctrl+i
until:path:my dir
pathquery:ctl
pathkey:enter
until:sheet:a shell may run
alert:$tmp/ip-ctl-alert.txt
alertpress:Cancel
until:nosheet
type:printf '<%s>\\n' 
clip:it's \$5 & more
key:cmd+ctrl+v
enter
until:text:<it's \$5 & more>
type:printf '<%s>\\n' 
clip:a\\nb
key:cmd+ctrl+v
until:sheet:a shell may run
alert:$tmp/ip-paste-alert.txt
alertpress:Cancel
until:nosheet
type:x
enter
until:text:<x>
ax:$tmp/ip-ax-paste.txt
type:(while [ ! -e '$tmp/ip-go2' ]; do sleep 0.1; done; '$cli' perform insert_path; touch '$tmp/ip-done2') &
enter
type:sh -c 'echo ssh-\$((6*7)); exec "\$0" s/^/out:/' '$tmp/ssh'
enter
until:text:ssh-42
key:cmd+ctrl+i
pathrows:$tmp/ip-reason.txt
windows:$tmp/ip-reason-windows.txt
click:1:0.5,0.5
pathrows:$tmp/ip-reason-click.txt
key:cmd+ctrl+i
core:split:right
until:panes:2
pathrows:$tmp/ip-reason-focus.txt
mark:$tmp/ip-go2
waitfile:$tmp/ip-done2
wait:0.5
pathrows:$tmp/ip-reason-other.txt
type:echo other-\$((6*7))
enter
until:text:other-42
pathrows:$tmp/ip-reason-other-key.txt
core:close_pane
until:panes:1
key:cmd+ctrl+i
escape
pathrows:$tmp/ip-reason-escape.txt
key:cmd+ctrl+i
type: 
key:cmd+ctrl+i
enter
key:cmd+ctrl+i
type:q
pathrows:$tmp/ip-reason-closed.txt
type:z
enter
until:text:out:qz
ax:$tmp/ip-ax-reason.txt
ctrl:c
type:printf '\\033]7;file://elsewhere.example/tmp\\007'; echo remote-\$((6*7)); sleep 600
enter
until:text:remote-42
key:cmd+ctrl+i
pathrows:$tmp/ip-remote.txt
notifications:$tmp/ip-log.txt
ctrl:c
type:(while [ ! -e '$tmp/ip-go' ]; do sleep 0.1; done; '$cli' perform insert_path; touch '$tmp/ip-done') &
enter
core:new_tab
until:tabs:2
mark:$tmp/ip-go
waitfile:$tmp/ip-done
wait:0.5
pathrows:$tmp/ip-background.txt
core:new_window
until:windows:2
core:insert_path
until:path:
bar:drop:3:0.5,0.9
until:windows:1
pathrows:$tmp/ip-moved.txt
core:insert_path
until:path:
core:close_pane
until:panes:2
pathrows:$tmp/ip-pane-closed.txt
quit
STEPS
  local f
  for f in 'Paste Escaped \[20:"v"\]' 'Insert Path \[20:"i"\]'; do
    grep -A2 '^  Paste \[' "$tmp/ip-menu.txt" | grep -q "^  $f$" \
      || fail "insert-path: the Edit menu has no $f after Paste: $(grep -A3 '^  Paste \[' "$tmp/ip-menu.txt")"
  done
  # rows FILE WHY ROW...: the rows of the list in FILE.
  rows() {
    [[ $(grep -E '^(\* |  )' "$tmp/ip-$1.txt") == "$(printf '%s\n' "${@:3}")" ]] || fail "insert-path: $2: $(cat "$tmp/ip-$1.txt")"
  }
  rows top "the folder of the shell is not listed, folders first" '* my dir/' "  ctl"$'\001'"x" "  it's \$5.txt"
  rows it "the query does not filter" "* [i][t]'s \$5.txt"
  grep -q '^shown true pane ' "$tmp/ip-tab-file.txt" && grep -qxF "query it's \$5.txt" "$tmp/ip-tab-file.txt" \
    || fail "insert-path: Tab on a file did not complete into the filter and stay open: $(cat "$tmp/ip-tab-file.txt")"
  grep -q '^shown true pane ' "$tmp/ip-tab-file-again.txt" && grep -qxF "query it's \$5.txt" "$tmp/ip-tab-file-again.txt" \
    || fail "insert-path: a second Tab on a file did not keep the list open: $(cat "$tmp/ip-tab-file-again.txt")"
  grep -q '^shown true pane ' "$tmp/ip-right-file.txt" && grep -qxF "query it's \$5.txt" "$tmp/ip-right-file.txt" \
    || fail "insert-path: Right on a file did not complete into the filter and stay open: $(cat "$tmp/ip-right-file.txt")"
  rows in "Tab did not go into the folder" "* inner 'q' \$v.txt"
  grep -qx "folder $tmp/ip/my dir" "$tmp/ip-in.txt" || fail "insert-path: the folder after Tab: $(cat "$tmp/ip-in.txt")"
  rows up "Left did not go up" '* my dir/' "  ctl"$'\001'"x" "  it's \$5.txt"
  grep -qx "folder $tmp/ip" "$tmp/ip-up.txt" || fail "insert-path: the folder after Left: $(cat "$tmp/ip-up.txt")"
  grep -qx 'shown false pane -' "$tmp/ip-picked.txt" || fail "insert-path: Return did not close the list"
  grep -qx 'shown false pane -' "$tmp/ip-escaped.txt" || fail "insert-path: Escape did not close the list"
  local pick
  pick=$(sed -n '/^value:/,$p' "$tmp/ip-ax-pick.txt")
  grep -qF "'my dir/inner '\''q'\'' \$v.txt'" <<<"$pick" && grep -qx "<my dir/inner 'q' \$v.txt> *" <<<"$pick" \
    || fail "insert-path: Return did not type the quoted path of the subfolder: $pick"
  grep -qF "'it'\''s \$5.txt'" <<<"$pick" && grep -qx "<it's \$5.txt> *" <<<"$pick" \
    || fail "insert-path: Return did not type the quoted path of the file: $pick"
  grep -q 'a shell may run' "$tmp/ip-ctl-alert.txt" && grep -qF "'ctl^Ax'" "$tmp/ip-ctl-alert.txt" \
    || fail "insert-path: a name with a control character did not ask first: $(cat "$tmp/ip-ctl-alert.txt")"
  grep -q 'a shell may run' "$tmp/ip-paste-alert.txt" && grep -qF "'a\nb'" "$tmp/ip-paste-alert.txt" \
    || fail "insert-path: Paste Escaped of a newline did not ask first: $(cat "$tmp/ip-paste-alert.txt")"
  local paste
  paste=$(sed -n '/^value:/,$p' "$tmp/ip-ax-paste.txt")
  grep -qF "'it'\''s \$5 & more'" <<<"$paste" && grep -qx "<it's \$5 & more> *" <<<"$paste" \
    || fail "insert-path: Paste Escaped did not type the text as one quoted argument: $paste"
  grep -qx '<x> *' <<<"$paste" && ! grep -q 'ctl' <<<"$paste" \
    || fail "insert-path: Cancel typed something: $paste"
  grep -qx 'reason Needs a shell on this machine' "$tmp/ip-reason.txt" && grep -q '^shown true pane ' "$tmp/ip-reason.txt" \
    || fail "insert-path: ssh in front does not give the reason: $(cat "$tmp/ip-reason.txt")"
  local size
  size=$(sed -n 's/^size \([0-9]*\)x\([0-9]*\)$/\1 \2/p' "$tmp/ip-reason.txt")
  ((${size% *} < 400 && ${size#* } < 60)) || fail "insert-path: the note after a list is not the size of its text: $size"
  grep -q '^0x[0-9a-f]* NSPanel visible true controller - title "Needs a shell on this machine"$' "$tmp/ip-reason-windows.txt" \
    || fail "insert-path: the window of the note is not named by its text: $(cat "$tmp/ip-reason-windows.txt")"
  grep -qx 'shown false pane -' "$tmp/ip-reason-click.txt" || fail "insert-path: a click in the pane did not close the reason"
  grep -qx 'shown false pane -' "$tmp/ip-reason-focus.txt" || fail "insert-path: the reason stayed when its pane lost the keyboard"
  grep -q '^shown true pane pane1$' "$tmp/ip-reason-other.txt" && grep -qx 'reason Needs a shell on this machine' "$tmp/ip-reason-other.txt" \
    || fail "insert-path: the reason did not open in the pane behind: $(cat "$tmp/ip-reason-other.txt")"
  grep -qx 'shown false pane -' "$tmp/ip-reason-other-key.txt" || fail "insert-path: a key in another pane did not close the reason"
  grep -qx 'shown false pane -' "$tmp/ip-reason-escape.txt" || fail "insert-path: Escape did not close the reason"
  grep -qx 'shown false pane -' "$tmp/ip-reason-closed.txt" || fail "insert-path: a letter did not close the reason"
  local reason
  reason=$(sed -n '/^value:/,$p' "$tmp/ip-ax-reason.txt")
  grep -qx 'out:qz *' <<<"$reason" && ! grep -qx 'out: *' <<<"$reason" && ! grep -qF '^[' <<<"$reason" \
    || fail "insert-path: Escape, Space or Return reached the program, or the letter did not: $reason"
  grep -q 'key cmd+ctrl+i press: menu (no action)' "$tmp/ip-log.txt" && grep -qx 'shown false pane -' "$tmp/ip-remote.txt" \
    || fail "insert-path: a remote folder in OSC 7 did not disable Insert Path: $(cat "$tmp/ip-log.txt" "$tmp/ip-remote.txt")"
  grep -qx 'shown false pane -' "$tmp/ip-background.txt" || fail "insert-path: a pane in a background tab opened the list"
  grep -qx 'shown false pane -' "$tmp/ip-moved.txt" || fail "insert-path: the list stayed when its pane went to another window"
  grep -qx 'shown false pane -' "$tmp/ip-pane-closed.txt" || fail "insert-path: the list stayed when its pane closed"
  echo "checks: insert path and paste escaped ok"
}

# Insert Path with the keyboard for real: a keyboard run (PYTTY_SMOKE_KEYBOARD, only in the
# VM; smoke.sh activates the app). Its keys go through NSApp.sendEvent to the key window
# (apptype:, appkey:), and ui-ax reads what VoiceOver reads and clicks through the window
# server. The list takes the keyboard and its field filters; Escape and Return give the
# keyboard back to the pane; Shift+Tab keeps it in the field; VoiceOver names the list, the
# field and the rows, and its press (AXPress) selects a row; a click selects a row and the
# field keeps the keyboard; a double click types the row. Elsewhere than in the VM it is
# skipped (a host run with PYTTY_ALLOW_HOST_GUI). The note of the reason takes no keyboard and Escape there only closes it. In
# the hotkey panel the list keeps the panel shown, Escape gives the keyboard to the panel's
# pane, and the hotkey hides the panel with its list. Another app that becomes active closes
# the list, and PyTTY stays in the background.
check main insert-path-keyboard
check_insert_path_keyboard() {
  if [[ $(sysctl -n kern.hv_vmm_present 2>/dev/null) != 1 ]]; then
    echo "checks: insert-path-keyboard skipped: keyboard runs happen only in the VM"
    return
  fi
  ip_files
  cp "$PYTTY_CONFIG" "$tmp/config-before-kb.toml"
  printf '[hotkey]\nanimation_ms = 0\n' > "$PYTTY_CONFIG"
  # The driver: AX and the window server, at the marks of the steps.
  (
    await() { until [[ -e $tmp/kb-ready$1 ]]; do sleep 0.1; done; }
    await 1
    "$ui_tool" labels "Insert Path" > "$tmp/kb-labels.txt" 2>&1
    "$ui_tool" axpress "Insert Path" "it's \$5.txt" >> "$tmp/kb-driver.txt" 2>&1
    touch "$tmp/kb-done1"
    await 2
    "$ui_tool" click "Insert Path" "my dir, Folder" >> "$tmp/kb-driver.txt" 2>&1
    touch "$tmp/kb-done2"
    await 3
    "$ui_tool" click "Insert Path" "my dir, Folder" 2 >> "$tmp/kb-driver.txt" 2>&1
    touch "$tmp/kb-done3"
    await 4
    open -a Finder
    touch "$tmp/kb-done4"
  ) &
  local driver=$! status
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || { status=$?; kill "$driver" 2>/dev/null; exit "$status"; }
until:prompt
until:key:TerminalWindow
apptype:cd '$tmp/ip' && echo kb-\$((6*7))
appkey:enter
until:text:kb-42
apptype:printf '<%s>\\n' 
appkey:cmd+ctrl+i
until:path:my dir
focus:$tmp/kb-open.txt
apptype:it
pathrows:$tmp/kb-typed.txt
appkey:escape
focus:$tmp/kb-escaped.txt
appkey:cmd+ctrl+i
until:path:my dir
appkey:shift+tab
apptype:it
pathrows:$tmp/kb-shift-tab.txt
appkey:enter
focus:$tmp/kb-picked.txt
appkey:enter
until:text:<it's \$5.txt>
apptype:printf '<%s>\\n' 
appkey:cmd+ctrl+i
until:path:my dir
mark:$tmp/kb-ready1
waitfile:$tmp/kb-done1
wait:0.5
pathrows:$tmp/kb-pressed.txt
mark:$tmp/kb-ready2
waitfile:$tmp/kb-done2
wait:0.5
pathrows:$tmp/kb-clicked.txt
apptype:i
pathrows:$tmp/kb-clicked-typed.txt
mark:$tmp/kb-ready3
waitfile:$tmp/kb-done3
until:text:'my dir'
focus:$tmp/kb-double.txt
appkey:enter
until:text:<my dir>
apptype:sh -c 'echo ssh-\$((6*7)); exec "\$0" "s/^/out:/;q"' '$tmp/ssh'
appkey:enter
until:text:ssh-42
appkey:cmd+ctrl+i
pathrows:$tmp/kb-note.txt
focus:$tmp/kb-note-focus.txt
appkey:escape
pathrows:$tmp/kb-note-closed.txt
apptype:kbnote
appkey:enter
until:text:out:kbnote
ax:$tmp/kb-ax-note.txt
hotkey
until:key:HotkeyPanel
target:hotkey
until:prompt
appkey:cmd+ctrl+i
until:path:
wait:0.5
focus:$tmp/kb-hk-open.txt
windows:$tmp/kb-hk-windows.txt
appkey:escape
focus:$tmp/kb-hk-escaped.txt
appkey:cmd+ctrl+i
until:path:
hotkey
wait:0.5
windows:$tmp/kb-hk-hidden.txt
pathrows:$tmp/kb-hk-rows.txt
target:default
until:key:TerminalWindow
appkey:cmd+ctrl+i
until:path:
mark:$tmp/kb-ready4
waitfile:$tmp/kb-done4
wait:1
pathrows:$tmp/kb-away.txt
focus:$tmp/kb-away-focus.txt
quit
STEPS
  wait "$driver" || true
  cp "$tmp/config-before-kb.toml" "$PYTTY_CONFIG"
  # kb FILE WHY LINE...: each line is a line of kb-FILE.txt.
  kb() {
    local line
    for line in "${@:3}"; do
      grep -qxF "$line" "$tmp/kb-$1.txt" || fail "insert-path-keyboard: $2: $(cat "$tmp/kb-$1.txt")"
    done
  }
  local field=responder\ _SystemTextFieldFieldEditor
  kb open "the list did not take the keyboard into its field" 'active true' 'key InsertPathPanel' "$field"
  kb typed "typing in the list did not filter" 'query it' "* [i][t]'s \$5.txt"
  kb escaped "Escape did not give the keyboard back to the pane" 'key TerminalWindow' 'responder pane pane1'
  kb shift-tab "Shift+Tab took the keyboard from the field" 'query it' "$field"
  kb picked "Return did not give the keyboard back to the pane" 'key TerminalWindow' 'responder pane pane1'
  kb labels "VoiceOver does not name the list, its field or its rows" 'AXWindow | Insert Path' 'AXGroup | Insert Path' \
    'AXTextField | Filter files and folders in ip' 'AXButton | my dir, Folder' "AXButton | it's \$5.txt"
  [[ $(grep -c '^ok$' "$tmp/kb-driver.txt") == 3 ]] || fail "insert-path-keyboard: ui-ax did not press or click: $(cat "$tmp/kb-driver.txt")"
  kb pressed "VoiceOver's press of a row did not select it" "* it's \$5.txt" "$field"
  kb clicked "a click did not select the row, or took the keyboard from the field" '* my dir/' "$field"
  kb clicked-typed "typing after a click did not filter" 'query i'
  kb double "the double click did not give the keyboard back to the pane" 'key TerminalWindow' 'responder pane pane1'
  kb note "ssh in front did not give the reason" 'reason Needs a shell on this machine'
  local size
  size=$(sed -n 's/^size \([0-9]*\)x\([0-9]*\)$/\1 \2/p' "$tmp/kb-note.txt")
  ((${size% *} < 400 && ${size#* } < 60)) || fail "insert-path-keyboard: the note after a list is not the size of its text: $size"
  kb note-focus "the note took the keyboard" 'active true' 'key TerminalWindow' 'responder pane pane1'
  kb note-closed "Escape did not close the note" 'shown false pane -'
  ! grep -qF '^[' "$tmp/kb-ax-note.txt" || fail "insert-path-keyboard: Escape reached the program after the note"
  kb hk-open "the list in the hotkey panel did not take the keyboard into its field" 'key InsertPathPanel' "$field"
  grep 'HotkeyPanel' "$tmp/kb-hk-windows.txt" | grep -q 'visible true' \
    || fail "insert-path-keyboard: the hotkey panel hid when its list took the keyboard: $(cat "$tmp/kb-hk-windows.txt")"
  kb hk-escaped "Escape did not give the keyboard back to the hotkey panel's pane" 'key HotkeyPanel'
  grep 'HotkeyPanel' "$tmp/kb-hk-hidden.txt" | grep -q 'visible false' && grep -qx 'shown false pane -' "$tmp/kb-hk-rows.txt" \
    || fail "insert-path-keyboard: the hotkey did not hide the panel with its list: $(cat "$tmp/kb-hk-hidden.txt" "$tmp/kb-hk-rows.txt")"
  kb away "another app did not close the list" 'shown false pane -'
  kb away-focus "the list took the keyboard back from another app" 'active false'
  echo "checks: insert path with the keyboard ok"
}

# Escape in a pane still goes to the program (cat -v echoes ESC as ^[) and shows no panel.
check main escape-pane
check_escape_pane() {
  "$here/smoke.sh" - <<STEPS
until:prompt
type:clear; cat -v
enter
wait:0.5
escape
enter
until:text:^[
ax:$tmp/ax.txt
windows:$tmp/windows.txt
ctrl:c
quit
STEPS
  screen | grep -q '^\^\[ *$' || fail "escape did not reach the pane: $(screen | tr '\n' ' ')"
  if grep -E 'controller (GlobalFind|CommandPalette)Controller ' "$tmp/windows.txt" | grep -q 'visible true'; then
    fail "escape in a pane showed a panel: $(cat "$tmp/windows.txt")"
  fi
  echo "checks: escape in a pane ok"
}

# Find in All Panes keeps its shortcut, Cmd+Shift+F (18: the shift and command bits of the
# modifier mask, as `menu:` writes them).
check main find-all-shortcut
check_find_all_shortcut() {
  "$here/smoke.sh" - <<STEPS
until:prompt
menu:$tmp/menu.txt
quit
STEPS
  grep -q '^ *Find in All Panes \[18:"f"\]' "$tmp/menu.txt" \
    || fail "find in all panes is not cmd+shift+f: $(grep 'Find in All Panes' "$tmp/menu.txt" || true)"
  echo "checks: find in all panes shortcut ok"
}

# --- Settings, session restore and `terminal.command` (issue 7) ---

# The hotkey panel is not saved with the session: only the window with two tabs comes back.
check main hotkey-not-restored
check_hotkey_not_restored() {
  export PYTTY_STATE_DIR=$tmp/state-hotkey
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_tab
until:panes:2
hotkey
until:panes:3
layout:$tmp/hotkey-before.txt
quit
STEPS
  "$here/smoke.sh" - <<STEPS
until:prompt
layout:$tmp/hotkey-after.txt
quit
STEPS
  [[ $(layout_windows "$tmp/hotkey-before.txt") == 2 ]] \
    || fail "the hotkey panel did not open a core window: $(cat "$tmp/hotkey-before.txt")"
  [[ $(layout_windows "$tmp/hotkey-after.txt") == 1 ]] \
    || fail "restore did not bring back only the window with two tabs: $(cat "$tmp/hotkey-after.txt")"
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/hotkey-after.txt" \
    || fail "restore did not bring back only the window with two tabs: $(cat "$tmp/hotkey-after.txt")"
  echo "checks: hotkey panel not restored ok"
}

# A window closed before quitting does not come back: the next launch opens a new window.
check main closed-window-not-restored
check_closed_window_not_restored() {
  export PYTTY_STATE_DIR=$tmp/state-closed
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_tab
until:panes:2
core:close_window
until:windows:0
quit
STEPS
  "$here/smoke.sh" - <<STEPS
until:prompt
layout:$tmp/closed-after.txt
quit
STEPS
  [[ $(layout_windows "$tmp/closed-after.txt") == 1 ]] \
    || fail "a closed window came back: $(cat "$tmp/closed-after.txt")"
  grep -q 'core tabs \[[0-9]*\]' "$tmp/closed-after.txt" \
    || fail "a closed window came back: $(cat "$tmp/closed-after.txt")"
  echo "checks: closed window not restored ok"
  export PYTTY_STATE_DIR=$tmp/state
}

# Settings without profiles: General is the first tab, "Default profile" offers only None
# and its note sends the user to the Profiles page; the editor chooser lists the editors of
# every Mac.
check main settings-no-profiles
check_settings_no_profiles() {
  : > "$PYTTY_CONFIG"
  # wait:1.5: until the app reloaded the changed file.
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:
wait:0.5
options:$tmp/general.txt
type:printf '\n[profiles.late]\n' >> '$PYTTY_CONFIG'
enter
wait:1.5
options:$tmp/general-late.txt
quit
STEPS
  grep -q '^tabs: General, ' "$tmp/general.txt" || fail "General is not the first Settings tab: $(head -1 "$tmp/general.txt")"
  option "$tmp/general.txt" default_profile | grep -qx '  choices: None' \
    || fail "no profiles: the chooser is not only None: $(option "$tmp/general.txt" default_profile)"
  option "$tmp/general.txt" default_profile | grep -qF 'Create one on the Profiles page' \
    || fail "no profiles: the note does not send to the Profiles page: $(option "$tmp/general.txt" default_profile)"
  grep '^editors: ' "$tmp/general.txt" | grep -q 'Vim.*Nano' || fail "editors: $(grep '^editors: ' "$tmp/general.txt")"
  option "$tmp/general-late.txt" default_profile | grep -qx '  choices: None, late' \
    || fail "a profile added to the file did not show: $(option "$tmp/general-late.txt" default_profile)"
  echo "checks: settings without profiles ok"
}

# The title of the Settings window is the name of the selected tab on each path that selects
# one: the core's Keyboard Shortcuts action, "Show Problems" of the config banner, a tab
# chosen while the window is open, and Settings closed and opened again (on the tab it had).
# It said "Untitled" on all of them (issue 25).
check main settings-title
check_settings_title() {
  # Two problems: the banner's second button is "Show Problems" (with one, "Open Configuration").
  printf '[window]\ncolumns = "wide"\nopacity = "high"\n' > "$PYTTY_CONFIG"
  # wait:0.5: AppKit changed the title after the selection, and nothing else marks it.
  "$here/smoke.sh" - <<STEPS
until:prompt
core:show_shortcuts
wait:0.5
windows:$tmp/title-shortcuts.txt
settings:close
bannermore
wait:0.5
windows:$tmp/title-problems.txt
settings:terminal
wait:0.5
windows:$tmp/title-terminal.txt
settings:close
action:showSettings:
wait:0.5
windows:$tmp/title-settings.txt
settings:close
quit
STEPS
  local file want
  for file in shortcuts:"Keyboard Shortcuts" problems:"Problems (2)" terminal:Terminal settings:Terminal; do
    want=${file#*:} file=$tmp/title-${file%%:*}.txt
    grep -q "controller SettingsWindowController title \"$want\"\$" "$file" \
      || fail "the Settings window is not titled \"$want\": $(grep SettingsWindowController "$file")"
  done
  : > "$PYTTY_CONFIG"
  echo "checks: Settings window titles ok"
}

# Every page of the Settings window can be chosen at a glance at its default size: each page
# (Problems too) has a navigation item that lies inside the window and the visible part of its
# list (ui-ax pages).
# The toolbar tabs of the first window showed 8 of the 22 pages at its default width and hid
# the rest (Notifications to Keyboard Shortcuts) behind the overflow chevron.
check main settings-pages
check_settings_pages() {
  # Two problems: the Problems page is shown too.
  printf '[window]\ncolumns = "wide"\nopacity = "high"\n' > "$PYTTY_CONFIG"
  drive sh -c "'$ui_tool' pages > '$tmp/pages.txt'"
  settings_run ''
  local tabs missing='' page
  tabs=$(sed -n 's/^tabs: //p' "$tmp/last-options.txt")
  [[ $tabs == Problems* ]] || fail "settings-pages: no Problems page: $tabs"
  while IFS= read -r page; do
    grep -qxF "page | $page | reachable" "$tmp/pages.txt" || missing+="$page; "
  done < <(tr ',' '\n' <<<"$tabs" | sed 's/^ *//')
  [[ -z $missing ]] || fail "settings-pages: not reachable at the default size: $missing(the driver saw: $(paste -sd ";" "$tmp/pages.txt"))"
  : > "$PYTTY_CONFIG"
  echo "checks: Settings pages reachable ok"
}

# The search field of the Settings sidebar lists the options in the order of the core, the order
# that Linux and Windows show (the golden test `a_query_gives_the_same_options_in_the_same_order`
# in crates/pytty-core/src/config/search.rs): "scroll" through titles and help texts, "quake"
# through a search keyword, "link". Then the pages whose title has each word ("keyboard"), but
# not Link Rules and Open Links: their options are results already. A click on a result shows
# the page of its option, a second click leads there again. Escape in the list, a query of only
# spaces (as on Linux and Windows), a page chosen from outside the sidebar and an empty field
# show the pages again. The Keyboard
# Shortcuts page orders its search as the core too ("font size" finds the ids
# `increase_font_size`...).
check main settings-search
check_settings_search() {
  : > "$PYTTY_CONFIG"
  local blank='  '
  drive sh -c "'$ui_tool' type 0 'font size' > /dev/null && '$ui_tool' dump > '$tmp/search-shortcuts.txt'"
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:
settingssearch:scroll
settingsrows:$tmp/search-scroll.txt
settingssearch:quake
settingsrows:$tmp/search-quake.txt
settingssearch:keyboard
settingsrows:$tmp/search-keyboard.txt
settingssearch:link
settingsrows:$tmp/search-link.txt
settingssearch:scroll
settingsrow:0
settingsrow:0
options:$tmp/search-open.txt
settingskey:escape
settingsrows:$tmp/search-escape.txt
settingssearch:$blank
settingsrows:$tmp/search-blank.txt
settingssearch:scroll
settings:appearance
settingsrows:$tmp/search-outside.txt
settingssearch:scroll
settingssearch:
settingsrows:$tmp/search-none.txt
settings:shortcuts
mark:$tmp/ui-ready
waitfile:$tmp/ui-done
quit
STEPS
  finish_drive
  keys() { sed -n 's/^option \([^ ]*\) .*/\1/p' "$1" | paste -sd ' ' -; }
  local want
  want='terminal.scrollback_mb restore.contents restore.processes restore.skip'
  [[ $(keys "$tmp/search-scroll.txt") == "$want" ]] \
    || fail "settings-search: scroll is not $want: $(paste -sd ';' "$tmp/search-scroll.txt")"
  grep -qx 'option terminal.scrollback_mb | Scrollback (MiB) | Terminal' "$tmp/search-scroll.txt" \
    || fail "settings-search: the first row of scroll: $(head -1 "$tmp/search-scroll.txt")"
  want='hotkey.shortcut hotkey.position hotkey.screen hotkey.height hotkey.width hotkey.animation_ms'
  want+=' hotkey.hide_on_focus_loss hotkey.all_workspaces hotkey.profile'
  [[ $(keys "$tmp/search-quake.txt") == "$want" ]] \
    || fail "settings-search: quake is not $want: $(paste -sd ';' "$tmp/search-quake.txt")"
  want='links.open web.link_ports terminal.cursor_blink links.editor links.editor_in_terminal links.rules terminal.close_on_exit'
  [[ $(keys "$tmp/search-link.txt") == "$want" ]] \
    || fail "settings-search: link is not $want: $(paste -sd ';' "$tmp/search-link.txt")"
  [[ $(grep '^page ' "$tmp/search-link.txt") == 'page links | Links' ]] \
    || fail "settings-search: the page rows of link are not only Links: $(grep '^page ' "$tmp/search-link.txt" | paste -sd ';' -)"
  ! grep -q '^page ' "$tmp/search-scroll.txt" "$tmp/search-quake.txt" \
    || fail "settings-search: a page row for scroll or quake"
  [[ $(tail -1 "$tmp/search-keyboard.txt") == 'page shortcuts | Keyboard Shortcuts' ]] \
    || fail "settings-search: keyboard does not end with the Keyboard Shortcuts page: $(paste -sd ';' "$tmp/search-keyboard.txt")"
  option "$tmp/search-open.txt" terminal.scrollback_mb > /dev/null \
    || fail "settings-search: the Scrollback result did not show the Terminal page: $(grep -m3 '^option' "$tmp/search-open.txt")"
  grep -qx 'revealed: terminal.scrollback_mb 2' "$tmp/search-open.txt" \
    || fail "settings-search: two clicks on the result did not lead twice: $(grep '^revealed' "$tmp/search-open.txt")"
  local file
  for file in escape blank outside none; do
    grep -q '^page terminal | Terminal$' "$tmp/search-$file.txt" && ! grep -qv '^page ' "$tmp/search-$file.txt" \
      || fail "settings-search: $file does not show the pages: $(paste -sd ';' "$tmp/search-$file.txt")"
  done
  want='Make Text Bigger;Make Text Smaller;Make Text Normal Size'
  [[ $(sed -n 's/^text | \(Make Text .*\)/\1/p' "$tmp/search-shortcuts.txt" | paste -sd ';' -) == "$want" ]] \
    || fail "settings-search: font size on the Keyboard Shortcuts page is not $want: $(grep '^text' "$tmp/search-shortcuts.txt" | paste -sd ';' -)"
  echo "checks: Settings search ok"
}

# The About panel shows the version that `pytty --version`, `pytty status` and the app line of
# `pytty doctor` show, without the build number of Info.plist (issue 32).
check main about-version
check_about_version() {
  local cli=${PYTTY_APP:-$(cd "$here/../../.." && pwd)/target/macos/app/debug/PyTTY.app}/Contents/Resources/bin/pytty
  local version
  version=$("$cli" --version)
  version=${version#pytty }
  [[ $version =~ ^(git-[0-9a-f]{10}(-dirty)?|[0-9]+\.[0-9]+\.[0-9]+)$ ]] || fail "pytty --version: $version"
  "$here/smoke.sh" - <<STEPS
until:prompt
menuitem:PyTTY>About PyTTY
texts:$tmp/about.txt
type:clear; '$cli' status > '$tmp/status.txt'; '$cli' doctor > '$tmp/doctor.txt'; echo "cli-""done"
enter
until:text:cli-done
quit
STEPS
  grep -A3 '^window NSPanel ' "$tmp/about.txt" | grep -qx "text \"$version\"" \
    || fail "the About panel does not show $version: $(cat "$tmp/about.txt")"
  grep -qw -- "$version" "$tmp/status.txt" || fail "pytty status does not show $version: $(cat "$tmp/status.txt")"
  grep 'app' "$tmp/doctor.txt" | grep -q "pytty $version answers" \
    || fail "the app line of pytty doctor does not show $version: $(cat "$tmp/doctor.txt")"
  echo "checks: About panel, pytty --version, status and doctor show $version"
}

# `snapshot:` writes a PNG of the terminal window and of the Settings window (760 points
# wide) without the Screen Recording permission (ScreenCaptureKit, issue 25).
check main snapshot
check_snapshot() {
  rm -f "$tmp/snap-terminal.png" "$tmp/snap-settings.png"
  "$here/smoke.sh" - <<STEPS
until:prompt
snapshot:$tmp/snap-terminal.png
settings:appearance
snapshot:$tmp/snap-settings.png
settings:close
quit
STEPS
  local png width
  for png in "$tmp/snap-terminal.png" "$tmp/snap-settings.png"; do
    [[ -s $png ]] || fail "snapshot: no $(basename "$png")"
  done
  width=$(sips -g pixelWidth "$tmp/snap-settings.png" | awk '/pixelWidth/ { print $2 }')
  ((width == 760 || width == 1520)) || fail "snapshot: the Settings window is $width pixels wide"
  echo "checks: snapshots of the terminal and the Settings window ok"
}

# Profile choosers with profiles: the value of the file is selected; a profile is written,
# None removes the key. The same chooser is on the Hotkey Window tab.
check main profile-choosers
check_profile_choosers() {
  cat > "$PYTTY_CONFIG" <<TOML
default_profile = "work"

[hotkey]
profile = "home"

[profiles.home]

[profiles.work]
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:
wait:0.5
options:$tmp/profiles.txt
settings:hotkey
wait:0.5
options:$tmp/profiles-hotkey.txt
setconfig:default_profile="home"
wait:0.5
type:cp '$PYTTY_CONFIG' '$tmp/profiles-home.toml'
enter
wait:0.5
setconfig:default_profile=
wait:0.5
quit
STEPS
  option "$tmp/profiles.txt" default_profile | grep -q 'value "work" missing false' \
    || fail "default_profile chooser: $(option "$tmp/profiles.txt" default_profile)"
  option "$tmp/profiles.txt" default_profile | grep -qx '  choices: None, home, work' \
    || fail "default_profile chooser: $(option "$tmp/profiles.txt" default_profile)"
  option "$tmp/profiles-hotkey.txt" hotkey.profile | grep -q 'value "home" missing false' \
    || fail "hotkey.profile chooser: $(option "$tmp/profiles-hotkey.txt" hotkey.profile)"
  option "$tmp/profiles-hotkey.txt" hotkey.profile | grep -qx '  choices: None, home, work' \
    || fail "hotkey.profile chooser: $(option "$tmp/profiles-hotkey.txt" hotkey.profile)"
  grep -qx 'default_profile = "home"' "$tmp/profiles-home.toml" \
    || fail "selecting home did not write it: $(cat "$tmp/profiles-home.toml")"
  if grep -q '^default_profile' "$PYTTY_CONFIG"; then fail "None did not remove default_profile: $(cat "$PYTTY_CONFIG")"; fi
  echo "checks: profile choosers ok"
}

# The Profiles page lists the profiles and the fields of the selected one; a field is
# written into the profile's table, and empty removes it again.
check main profiles-page
check_profiles_page() {
  cat > "$PYTTY_CONFIG" <<TOML
[profiles.home]

[profiles.work]
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:profiles
wait:0.5
options:$tmp/profiles-page.txt
setconfig:profiles.home.font_size=16
wait:0.5
type:cp '$PYTTY_CONFIG' '$tmp/profiles-page.toml'
enter
wait:0.5
setconfig:profiles.home.font_size=
wait:0.5
quit
STEPS
  grep -q '^tabs: .*Terminal, Profiles, ' "$tmp/profiles-page.txt" || fail "no Profiles tab after Terminal: $(head -1 "$tmp/profiles-page.txt")"
  grep -qx 'profiles: home, work' "$tmp/profiles-page.txt" || fail "Profiles page: $(grep '^profiles' "$tmp/profiles-page.txt")"
  grep -q '^option profiles.home.font_size ' "$tmp/profiles-page.txt" || fail "no fields of home: $(cat "$tmp/profiles-page.txt")"
  grep -qx 'font_size = 16.0' "$tmp/profiles-page.toml" || fail "the field was not written: $(cat "$tmp/profiles-page.toml")"
  if grep -q 'font_size' "$PYTTY_CONFIG"; then fail "an empty field was not removed: $(cat "$PYTTY_CONFIG")"; fi
  echo "checks: profiles page ok"
}

# The profile submenus of the Shell menu list the profiles of the config each time they open,
# cut a long name, and open a window with the profile.
check main profile-menus
check_profile_menus() {
  long=abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz
  cat > "$PYTTY_CONFIG" <<TOML
[profiles.home]

[profiles.'R&D']
badge = "RD"

[profiles.my_work]

[profiles.$long]
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
menu:$tmp/profile-menu.txt
menuitem:Shell>New Tab with Profile>R&D
until:windows:2
layout:$tmp/profile-tab.txt
menuitem:Shell>New Window with Profile>home
until:windows:3
layout:$tmp/profile-window.txt
quit
STEPS
  for name in home 'R&D' my_work 'Manage Profiles'; do
    [[ $(grep -c "^ *$name" "$tmp/profile-menu.txt") -ge 2 || $name == 'Manage Profiles' ]] || fail "profile menu lacks $name: $(cat "$tmp/profile-menu.txt")"
  done
  [[ $(grep -c '^ *Manage Profiles' "$tmp/profile-menu.txt") -eq 2 ]] || fail "profile menus: $(cat "$tmp/profile-menu.txt")"
  grep -q "^ *${long:0:39}…$" "$tmp/profile-menu.txt" || fail "long name not cut: $(cat "$tmp/profile-menu.txt")"
  grep -q "$long\$" "$tmp/profile-menu.txt" && fail "long name not cut"
  # No window is key in a smoke run, so the tab item opens a window, as it does with no window.
  [[ $(grep -c '^window' "$tmp/profile-tab.txt") -eq 2 && $(grep -c '^window' "$tmp/profile-window.txt") -eq 3 ]] \
    || fail "profile items did not open windows: $(cat "$tmp/profile-tab.txt" "$tmp/profile-window.txt")"
  echo "checks: profile menus ok"
}

# A profile that does not exist: the banner shows, the chooser has it as "(Missing)", and
# None removes the key and the banner. A hotkey that has no key on a US layout: Settings
# says why it does not work.
check main missing-profile
check_missing_profile() {
  cat > "$PYTTY_CONFIG" <<TOML
default_profile = "Petrus"

[hotkey]
shortcut = "ctrl+§"
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:
wait:0.5
options:$tmp/missing.txt
problem:$tmp/missing-problem.txt
setconfig:default_profile=
wait:0.8
problem:$tmp/missing-fixed.txt
quit
STEPS
  option "$tmp/missing.txt" default_profile | grep -q 'value "Petrus" missing true' \
    || fail "missing profile chooser: $(option "$tmp/missing.txt" default_profile)"
  option "$tmp/missing.txt" default_profile | grep -qx '  choices: None, Petrus (Missing)' \
    || fail "missing profile chooser: $(option "$tmp/missing.txt" default_profile)"
  grep -q '^problem: .*Petrus' "$tmp/missing-problem.txt" || fail "no banner for the missing profile: $(cat "$tmp/missing-problem.txt")"
  grep -q '^problem: nil' "$tmp/missing-fixed.txt" || fail "the banner stayed after None: $(cat "$tmp/missing-fixed.txt")"
  if grep -q '^default_profile' "$PYTTY_CONFIG"; then fail "None did not remove default_profile: $(cat "$PYTTY_CONFIG")"; fi
  grep -q '^hotkey problem: ctrl+§ is not a key that macOS can register' "$tmp/missing.txt" \
    || fail "no hotkey problem for ctrl+§: $(grep '^hotkey problem' "$tmp/missing.txt")"
  echo "checks: missing profile and hotkey problem ok"
}

# A `terminal.command` that cannot start: the pane runs the login shell and the banner
# says why.
check main bad-command
check_bad_command() {
  cat > "$PYTTY_CONFIG" <<TOML
[terminal]
command = ["/no/such/program"]
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
type:clear; echo "sum:\$((40+2))"
enter
until:text:sum:42
ax:$tmp/ax.txt
problem:$tmp/command-problem.txt
quit
STEPS
  screen | grep -q 'sum:42' || fail "no shell with a bad terminal.command: $(screen | tr '\n' ' ')"
  grep -q '^problem: .*/no/such/program' "$tmp/command-problem.txt" \
    || fail "no banner for the bad terminal.command: $(cat "$tmp/command-problem.txt")"
  grep -q '^banners: \[true' "$tmp/command-problem.txt" \
    || fail "no banner for the bad terminal.command: $(cat "$tmp/command-problem.txt")"
  echo "checks: bad terminal.command ok"
}

# A `terminal.command` that ends right after it started (sh reads the argument as a script
# file and ends with 127): the window stays, the pane runs the login shell, and the banner
# names the command.
check main command-ends-at-once
check_command_ends_at_once() {
  cat > "$PYTTY_CONFIG" <<TOML
[terminal]
command = ["/bin/sh", "echo toinen"]
TOML
  "$here/smoke.sh" - <<STEPS
until:text:This pane runs your login shell instead.
type:clear; echo "sum:\$((40+2))"
enter
until:text:sum:42
ax:$tmp/ax.txt
problem:$tmp/quick-problem.txt
quit
STEPS
  screen | grep -q 'sum:42' || fail "no shell after a command that ends at once: $(screen | tr '\n' ' ')"
  grep -q '^problem: .*ended right after it started (exit status 127' "$tmp/quick-problem.txt" \
    || fail "no banner for a command that ends at once: $(cat "$tmp/quick-problem.txt")"
  echo "checks: command that ends at once ok"
}

# A command that is only in the `PATH` of `terminal.env` starts.
check main command-env-path
check_command_env_path() {
  mkdir -p "$tmp/bin"
  printf '#!/bin/sh\nPYTTY_CHECK=via-env exec /bin/sh\n' > "$tmp/bin/pytty-check-shell"
  chmod +x "$tmp/bin/pytty-check-shell"
  cat > "$PYTTY_CONFIG" <<TOML
[terminal]
command = ["pytty-check-shell"]
env = { PATH = "$tmp/bin:/usr/bin:/bin" }
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
type:clear; echo "\$PYTTY_CHECK:\$((40+2))"
enter
until:text:via-env:42
ax:$tmp/ax.txt
problem:$tmp/env-problem.txt
quit
STEPS
  screen | grep -q 'via-env:42' || fail "the command in terminal.env's PATH did not start: $(screen | tr '\n' ' ')"
  grep -q '^problem: nil' "$tmp/env-problem.txt" || fail "banner with a command in terminal.env's PATH: $(cat "$tmp/env-problem.txt")"
  echo "checks: command through terminal.env ok"
}

# "Open Config File" runs `links.editor` when it is set (here a copy stands in for an editor).
check main open-config-editor
check_open_config_editor() {
  cat > "$PYTTY_CONFIG" <<TOML
[links]
editor = "/bin/cp {path} $tmp/opened.toml"
TOML
  rm -f "$tmp/opened.toml"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:open_config
waitfile:$tmp/opened.toml
quit
STEPS
  cmp -s "$PYTTY_CONFIG" "$tmp/opened.toml" || fail "open_config did not run links.editor"
  echo "checks: open config with links.editor ok"
}

# The editor chooser through its controls ("Choose…" without the Open panel): Vim writes its
# command and editor_in_terminal, System Default removes both, a command that cannot run is
# not written, and a chosen /usr/bin/vim gives Vim's arguments.
check main editor-chooser
check_editor_chooser() {
  vim_args="'+call cursor({line},{column})' {path}"
  : > "$PYTTY_CONFIG"
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:links
wait:0.5
pick:Vim
wait:0.5
type:cp '$PYTTY_CONFIG' '$tmp/editor-vim.toml'
enter
wait:0.5
pick:System Default
wait:0.5
type:cp '$PYTTY_CONFIG' '$tmp/editor-default.toml'
enter
wait:0.5
pick:Custom Command
wait:0.5
field:nosuch {path}
wait:0.5
type:cp '$PYTTY_CONFIG' '$tmp/editor-nosuch.toml'
enter
wait:0.5
choose:/usr/bin/vim
wait:0.5
quit
STEPS
  grep -qxF "editor = \"vim $vim_args\"" "$tmp/editor-vim.toml" && grep -qx 'editor_in_terminal = true' "$tmp/editor-vim.toml" \
    || fail "selecting Vim: $(cat "$tmp/editor-vim.toml")"
  if grep -q '^editor' "$tmp/editor-default.toml"; then fail "System Default kept: $(cat "$tmp/editor-default.toml")"; fi
  if grep -q '^editor' "$tmp/editor-nosuch.toml"; then fail "a missing program was written: $(cat "$tmp/editor-nosuch.toml")"; fi
  grep -qxF "editor = \"/usr/bin/vim $vim_args\"" "$PYTTY_CONFIG" || fail "choosing /usr/bin/vim: $(cat "$PYTTY_CONFIG")"
  echo "checks: editor chooser ok"
}

# The shortcut recorder: keys are written, Escape cancels, Delete turns the hotkey off.
check main shortcut-recorder
check_shortcut_recorder() {
  : > "$PYTTY_CONFIG"
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:hotkey
wait:0.5
record:ctrl+alt+k
wait:0.5
record:escape
wait:0.5
type:cp '$PYTTY_CONFIG' '$tmp/recorder-k.toml'
enter
wait:0.5
record:backspace
wait:0.5
quit
STEPS
  grep -qx 'shortcut = "ctrl+alt+k"' "$tmp/recorder-k.toml" || fail "recording ctrl+alt+k: $(cat "$tmp/recorder-k.toml")"
  grep -qx 'shortcut = ""' "$PYTTY_CONFIG" || fail "delete did not turn the hotkey off: $(cat "$PYTTY_CONFIG")"
  echo "checks: shortcut recorder ok"
}

# The find bar is an overlay that the core knows about (ADR 0003). On a first screen without
# scrollback a match under the bar cannot scroll clear: the bar turns translucent (0.35).
# The match sits in the right half, under the bar; `need%s le` keeps the typed command
# line from matching.
check main findbar-translucent
check_findbar_translucent() {
  "$here/smoke.sh" - <<STEPS
until:prompt
type:printf "%*sneed%s\\n" \$((COLUMNS-8)) '' le
enter
until:text:needle
find:needle
wait:0.8
core:find_next
wait:0.8
findbar:$tmp/find-first.txt
quit
STEPS
  grep -qx 'alpha 0.35' "$tmp/find-first.txt" && grep -qx 'covered true' "$tmp/find-first.txt" \
    || fail "a match under the bar on the first screen did not make it translucent: $(cat "$tmp/find-first.txt")"
  echo "checks: find bar translucent over a match on the first screen ok"
}

# With scrollback the core scrolls a match under the bar clear of it: the bar stays opaque.
# A scroll by a core action (not the wheel) then moves the match under the bar (translucent)
# and on out of it (opaque): the pane's frames re-check it, whatever scrolled.
check main findbar-scroll
check_findbar_scroll() {
  # wait:2: until the 300 lines are out; the last looks like the others.
  "$here/smoke.sh" - <<STEPS
until:prompt
type:for i in \$(seq 300); do printf "%*sneed%s\\n" \$((COLUMNS-8)) '' le; done
enter
wait:2
find:needle
wait:0.5
$(for _ in $(seq 31); do printf 'core:find_next\nwait:0.1\n'; done)
findbar:$tmp/find-scroll.txt
core:scroll_line_down
wait:0.5
findbar:$tmp/find-scroll-under.txt
core:scroll_line_down
core:scroll_line_down
core:scroll_line_down
wait:0.5
findbar:$tmp/find-scroll-past.txt
quit
STEPS
  grep -qx 'alpha 1.0' "$tmp/find-scroll.txt" && grep -qx 'covered false' "$tmp/find-scroll.txt" \
    || fail "a match under the bar with scrollback was not scrolled clear: $(cat "$tmp/find-scroll.txt")"
  grep -qx 'alpha 0.35' "$tmp/find-scroll-under.txt" \
    || fail "a scroll by a core action that put the match under the bar did not make it translucent: $(cat "$tmp/find-scroll-under.txt")"
  grep -qx 'alpha 1.0' "$tmp/find-scroll-past.txt" \
    || fail "a scroll by a core action that moved the match clear did not make the bar opaque: $(cat "$tmp/find-scroll-past.txt")"
  echo "checks: find bar match scrolls clear, any scroll re-checks ok"
}

# A narrow pane gets a narrower bar that hides Match Case and Regular Expression first.
check main findbar-narrow
check_findbar_narrow() {
  "$here/smoke.sh" - <<STEPS
until:prompt
find:x
resize:360x300
wait:1
findbar:$tmp/find-narrow.txt
quit
STEPS
  grep -q '^controls count,navigation,close$' "$tmp/find-narrow.txt" \
    || fail "a narrow pane did not drop Match Case and Regular Expression: $(cat "$tmp/find-narrow.txt")"
  echo "checks: find bar narrow layout ok"
}

# A selection dragged below the pane scrolls it while the pointer stays there (no more mouse
# events: the view's timer ticks the core), and the selection follows: from the top of the
# history to the end of 300 lines of output, far more than the pane's ~20 rows.
check main selection-autoscroll
check_selection_autoscroll() {
  "$here/smoke.sh" - <<STEPS
until:prompt
resize:600x400
type:seq 1001 1300
enter
until:text:1299
core:scroll_to_top
until:text:seq 1001 1300
mouse:down:20,60
mouse:drag:300,200
mouse:drag:300,460
until:text:1299
mouse:up:300,460
core:copy
pbdump:$tmp/autoscroll-copy.txt
quit
STEPS
  local lines
  lines=$(wc -l <"$tmp/autoscroll-copy.txt")
  ((lines > 250)) && grep -qx 1010 "$tmp/autoscroll-copy.txt" && grep -qx 1299 "$tmp/autoscroll-copy.txt" \
    || fail "a selection dragged below the pane did not scroll to the end ($lines lines): $(head -c 400 "$tmp/autoscroll-copy.txt")"
  echo "checks: selection autoscroll below the pane ok ($lines lines copied)"
}

# Spaces (ADR 0030, ADR 0035) in a state directory of their own, so the checks after it keep
# one space: a space change gives the tab windows of the space that hid to the tabs of the
# new one and keeps the window on screen; the sidebar shows with two spaces, takes its
# width from the panes, leaves them 240 pt in a narrow window (and widens a window that is
# too narrow, also a restored one) and has a menu, a drag, a click (as mouse events to the
# window) and the selection of navigation mode on its rows; Rename Space is a sheet.
check main spaces
check_spaces() {
  PYTTY_STATE_DIR=$tmp/spaces-state "$here/smoke.sh" - <<STEPS
until:prompt
layout:$tmp/sp.txt
core:new_space
wait:0.5
until:prompt
layout:$tmp/sp.txt
sidebar:$tmp/sp-rows1.txt
core:new_tab
wait:0.8
core:new_tab
wait:0.8
layout:$tmp/sp.txt
core:select_space:1
wait:0.6
layout:$tmp/sp.txt
windowinfo:$tmp/sp-windows.txt
core:select_space:2
wait:0.6
layout:$tmp/sp.txt
sidebarmenu:1:$tmp/sp-menu.txt
sidebardrag:2:1
wait:0.4
sidebar:$tmp/sp-rows2.txt
core:rename_space
until:sheet:Rename Space
alertfield:logs
alertpress:Rename
wait:0.4
sidebar:$tmp/sp-rows3.txt
core:toggle_sidebar
wait:0.4
layout:$tmp/sp.txt
core:toggle_sidebar
wait:0.4
sidebarwidth:300
setframe:100,100,420,400
wait:0.6
layout:$tmp/sp.txt
core:navigate_sidebar
wait:0.4
sidebar:$tmp/sp-rows4.txt
core:navigate_sidebar
sidebarclick:2
wait:0.6
layout:$tmp/sp.txt
core:toggle_sidebar
wait:0.4
setframe:1200,100,300,400
wait:0.6
core:toggle_sidebar
wait:0.6
layout:$tmp/sp.txt
windowinfo:$tmp/sp-narrow.txt
notifications:$tmp/sp-log.txt
quit
STEPS
  state() { block "$tmp/sp.txt" "$1"; }
  state 1 | grep -q ' sidebar false/200 width 0 ' || fail "one space showed a sidebar: $(state 1)"
  state 2 | grep -q ' sidebar true/200 width 200 host tab 2' || fail "no sidebar with two spaces: $(state 2)"
  state 2 | grep -q '^  pane2 frame 201,0 ' || fail "the sidebar did not take its width from the pane: $(state 2)"
  state 3 | grep -q 'core tabs \[2, 3, 4\] .* native \[2, 3, 4\]' || fail "three tabs in the second space: $(state 3)"
  state 4 | grep -q 'core tabs \[1\] panes \["pane1"\] active 0 native \[\] focus pane1 responder pane1' \
    || fail "the first space did not show: $(state 4)"
  # The window of the selected tab (4) took the tab of the first space; the others closed.
  grep -qx 'tab window of 4 to tab 1' "$tmp/sp-log.txt" || fail "the window on screen did not stay: $(cat "$tmp/sp-log.txt")"
  [[ $(grep -c '^TerminalWindow ' "$tmp/sp-windows.txt") == 1 ]] || fail "tab windows were left over: $(cat "$tmp/sp-windows.txt")"
  state 5 | grep -q 'core tabs \[2, 3, 4\] .* native \[2, 3, 4\] focus pane4 responder pane4' \
    || fail "the tabs of the second space did not come back: $(state 5)"
  grep -q '^2 | [^|]* | - | current | - | Space 2, ' "$tmp/sp-rows1.txt" || fail "rows: $(cat "$tmp/sp-rows1.txt")"
  grep -qx 'Move Up (disabled)' "$tmp/sp-menu.txt" && grep -qx 'Move Down' "$tmp/sp-menu.txt" \
    || fail "the menu of the first row: $(cat "$tmp/sp-menu.txt")"
  head -1 "$tmp/sp-rows2.txt" | grep -q '| current |' || fail "the drag did not move the space: $(cat "$tmp/sp-rows2.txt")"
  head -1 "$tmp/sp-rows3.txt" | grep -q '| logs | .* | Space 1, logs$' || fail "Rename Space: $(cat "$tmp/sp-rows3.txt")"
  state 6 | grep -q ' sidebar false/200 width 0 ' && state 6 | grep -q '^  pane4 frame 0,0 ' \
    || fail "Show Sidebar did not hide it: $(state 6)"
  # 420 - 1 - 240 = 179: the saved 300 stays.
  state 7 | grep -q ' sidebar true/300 width 179 ' && state 7 | grep -q '^  pane4 frame 180,0 240x' \
    || fail "a narrow window did not keep the panes 240 pt: $(state 7)"
  head -1 "$tmp/sp-rows4.txt" | grep -q '| selected |' || fail "navigation mode drew no selection: $(cat "$tmp/sp-rows4.txt")"
  state 8 | grep -q 'core tabs \[1\] panes \["pane1"\]' || fail "a click on the second row did not show its space: $(state 8)"
  # A window 300 wide grows to 140 + 1 + 240 when the sidebar shows.
  grep -q '^TerminalWindow frame ([0-9.]*, [0-9.]*, 381.0, ' "$tmp/sp-narrow.txt" \
    && state 9 | grep -q ' sidebar true/300 width 140 ' && state 9 | grep -q '^  pane1 frame 141,0 240x' \
    || fail "a window too narrow for the sidebar did not grow: $(state 9) $(cat "$tmp/sp-narrow.txt")"
  # It grew to the left where the screen ends, and the core keeps the frame.
  sed -n 's/^TerminalWindow frame (\([0-9.]*\), [0-9.]*, \([0-9.]*\), .* visible (\([0-9.]*\), [0-9.]*, \([0-9.]*\), .*/\1 \2 \3 \4/p' \
    "$tmp/sp-narrow.txt" | awk '{ exit !($1 + $2 <= $3 + $4) }' || fail "the window grew off its screen: $(cat "$tmp/sp-narrow.txt")"
  local session=$tmp/spaces-state/pytty/session.toml
  grep -Eq '(^|[ {,])width = 381(\.0)?([ },]|$)' "$session" || fail "the core did not get the grown frame: $(grep -n 'width' "$session")"
  # A saved frame narrower than that (a session of an older version) grows at the restore.
  sed -E -i '' 's/(^|[ {,])width = 381(\.0)?/\1width = 300.0/' "$session"
  PYTTY_STATE_DIR=$tmp/spaces-state "$here/smoke.sh" - <<STEPS
wait:2
windowinfo:$tmp/sp-restored.txt
layout:$tmp/sp-restored-layout.txt
quit
STEPS
  grep -q '^TerminalWindow frame ([0-9.]*, [0-9.]*, 381.0, ' "$tmp/sp-restored.txt" \
    && grep -q '^  pane[0-9]* frame 141,0 240x' "$tmp/sp-restored-layout.txt" \
    || fail "a restored window too narrow for the sidebar did not grow: $(cat "$tmp/sp-restored.txt" "$tmp/sp-restored-layout.txt")"
  # So does a window of 20 columns, restored as a new window.
  printf '[window]\ncolumns = 20\n[restore]\nwindow_frame = "default"\n' > "$PYTTY_CONFIG"
  PYTTY_STATE_DIR=$tmp/spaces-state "$here/smoke.sh" - <<STEPS
wait:2
windowinfo:$tmp/sp-default.txt
layout:$tmp/sp-default-layout.txt
quit
STEPS
  : > "$PYTTY_CONFIG"
  grep -q '^TerminalWindow frame ([0-9.]*, [0-9.]*, 381.0, ' "$tmp/sp-default.txt" \
    && grep -q '^  pane[0-9]* frame 141,0 240x' "$tmp/sp-default-layout.txt" \
    || fail "a new window of few columns did not grow for the sidebar: $(cat "$tmp/sp-default.txt" "$tmp/sp-default-layout.txt")"
  # And a window of 20 columns whose sidebar opened in full screen, after it (AppKit does
  # that), and a window whose sidebar opened while the app was hidden, when it shows (full
  # screen and Hide need a keyboard run).
  printf '[window]\ncolumns = 20\n' > "$PYTTY_CONFIG"
  PYTTY_SMOKE_KEYBOARD=1 PYTTY_STATE_DIR=$tmp/spaces-fullscreen-state "$here/smoke.sh" - <<STEPS
until:prompt
windowinfo:$tmp/sp-fs0.txt
fullscreen
wait:3
core:toggle_sidebar
wait:1
fullscreen
wait:3
windowinfo:$tmp/sp-fs.txt
layout:$tmp/sp-fs-layout.txt
core:toggle_sidebar
wait:0.4
setframe:100,100,300,400
wait:0.6
action:hide:
wait:1.5
core:toggle_sidebar
wait:0.6
action:unhide:
wait:1.5
windowinfo:$tmp/sp-hide.txt
layout:$tmp/sp-fs-layout.txt
quit
STEPS
  : > "$PYTTY_CONFIG"
  grep -q '^TerminalWindow frame ([0-9.]*, [0-9.]*, [12][0-9][0-9]\.0, ' "$tmp/sp-fs0.txt" \
    || fail "a window of 20 columns: $(cat "$tmp/sp-fs0.txt")"
  grep -q '^TerminalWindow frame ([0-9.]*, [0-9.]*, 381.0, .* fullscreen false ' "$tmp/sp-fs.txt" \
    && block "$tmp/sp-fs-layout.txt" 1 | grep -q '^  pane[0-9]* frame 141,0 240x' \
    || fail "a sidebar opened in full screen left the window narrow: $(cat "$tmp/sp-fs.txt" "$tmp/sp-fs-layout.txt")"
  grep -q '^TerminalWindow frame ([0-9.]*, [0-9.]*, 381.0, ' "$tmp/sp-hide.txt" \
    && block "$tmp/sp-fs-layout.txt" 2 | grep -q '^  pane[0-9]* frame 141,0 240x' \
    || fail "a sidebar opened while the app was hidden left the window narrow: $(cat "$tmp/sp-hide.txt" "$tmp/sp-fs-layout.txt")"
  echo "checks: spaces ok"
}

# tmux -CC with two spaces (issue 51): a new tmux window opens in the space of its client while
# another space shows, and the app makes its tab window when that space shows; Move Tab to
# Space gives "Not for a tmux tab"; Close Space detaches the client, whose tabs are all there:
# the gateway's shell goes on and tmux keeps its windows. Needs tmux (docs/macos.md). A
# keyboard run: the palette is for the window that has the keyboard, else for the first one.
check main tmux-spaces
check_tmux_spaces() {
  keyboard_vm tmux-spaces || return 0
  local tmux status=0 sock=$tmp/tmux.sock
  local cli=${PYTTY_APP:-$(cd "$here/../../.." && pwd)/target/macos/app/debug/PyTTY.app}/Contents/Resources/bin/pytty
  tmux=$(PATH=$PATH:/opt/homebrew/bin command -v tmux) || fail "tmux-spaces needs tmux: brew install tmux in the VM"
  # The gateway is hung up 3 s after detach-client if it is still there: the last layout
  # comes later.
  PYTTY_SMOKE_KEYBOARD=1 PYTTY_STATE_DIR=$tmp/tmux-state "$here/smoke.sh" - <<STEPS || status=$?
until:prompt
until:key:TerminalWindow
type:'$tmux' -S '$sock' -f /dev/null -CC new -s kk
enter
until:windows:2
until:prompt
core:new_space
wait:0.5
until:prompt
type:'$tmux' -S '$sock' new-window -n second; until '$cli' list | grep -q ': second\$'; do sleep 0.1; done; echo tmux-""added
enter
until:text:tmux-added
layout:$tmp/tx.txt
core:select_space:1
wait:0.6
layout:$tmp/tx.txt
palette:Move Tab to Space 2
paletterows:$tmp/tx-rows.txt
escape
core:move_tab_to_space:2
wait:0.4
layout:$tmp/tx.txt
core:close_space
until:logs:2:to tab 3
wait:3.5
layout:$tmp/tx.txt
quit
STEPS
  "$tmux" -S "$sock" list-windows -F '#W' > "$tmp/tx-windows.txt" 2>&1 || true
  "$tmux" -S "$sock" kill-server 2>/dev/null || true
  ((status == 0)) || fail "tmux-spaces: the smoke run failed ($status)"
  tx() { block "$tmp/tx.txt" "$1"; }
  tx 1 | grep -q '^window 2: core tabs \[3\] ' && tx 1 | grep -q ' spaces 2:"[^"]*":\[2, 4\] 3:"[^"]*":\[3\] shown 3 ' \
    || fail "the new tmux window is not in the hidden space of its client: $(tx 1)"
  tx 2 | grep -q '^window 2: core tabs \[2, 4\] .* native \[2, 4\] focus pane4 responder pane4' \
    || fail "the space of tmux showed without the tab window of its new window: $(tx 2)"
  grep -q '^. Move Tab to Space 2 | .*Not for a tmux tab | .*(disabled)$' "$tmp/tx-rows.txt" \
    || fail "Move Tab to Space of a tmux tab: $(cat "$tmp/tx-rows.txt")"
  tx 3 | grep -q ' spaces 2:"[^"]*":\[2, 4\] 3:"[^"]*":\[3\] shown 2 ' || fail "a tmux tab moved to another space: $(tx 3)"
  tx 4 | grep -q '^window 2: core tabs \[3\] ' && tx 4 | grep -q ' spaces 3:"[^"]*":\[3\] shown 3 ' \
    || fail "Close Space left the tmux tabs: $(tx 4)"
  tx 4 | grep -q '^  pane1 .* title "~"$' || fail "the gateway's shell did not go on after Close Space: $(tx 4)"
  [[ $(grep -c . "$tmp/tx-windows.txt") == 2 ]] || fail "tmux did not keep its windows: $(cat "$tmp/tx-windows.txt")"
  echo "checks: tmux with spaces ok"
}

# A space that does not show: its pinned pane shows in the space on screen; 20 space changes
# keep the views and the windows; a pane under output there does not render (its view is in
# no window), and back on screen it presents frames of its size; a pane that ends there
# takes its Dock progress away; its questions (OSC 52, OSC 1337 File), a notification
# (OSC 9) and Close Space from the menu of its row name its place.
check main spaces-hidden
check_spaces_hidden() {
  PYTTY_STATE_DIR=$tmp/spaces-hidden-state "$here/smoke.sh" - <<STEPS
until:prompt
core:split:down
wait:0.6
until:prompt
core:pin_pane
wait:0.4
core:new_space
wait:0.5
until:prompt
layout:$tmp/sh.txt
core:select_space:1
wait:0.5
core:focus_pane:down
wait:0.2
core:pin_pane
wait:0.4
layout:$tmp/sh.txt
mem:$tmp/sh-mem.txt before
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.2
core:select_space:2
wait:0.2
core:select_space:1
wait:0.5
mem:$tmp/sh-mem.txt after
core:focus_pane:up
wait:0.2
type:yes
enter
wait:0.5
stats:$tmp/sh-stats0.txt
wait:1
stats:$tmp/sh-stats-shown.txt
core:select_space:2
wait:0.5
stats:$tmp/sh-stats0.txt
wait:2
stats:$tmp/sh-stats.txt
core:select_space:1
wait:0.5
ctrl:c
wait:0.3
type:clear; echo back-\$((6*7))
enter
until:text:back-42
frames:$tmp/sh-frames.txt
core:focus_pane:down
wait:0.2
type:printf '\\033]9;4;1;50\\007'; sleep 2; exit
enter
wait:0.5
core:select_space:2
until:log:dock progress 0
layout:$tmp/sh.txt
core:select_space:1
wait:0.5
layout:$tmp/sh.txt
type:sleep 2; printf '\\033]52;c;?\\007\\033]1337;File=name=dGVzdC50eHQ=;size=2;inline=0:aGk=\\007\\033]9;hidden-note\\007'; sleep 100
enter
core:select_space:2
until:log:hidden-note
sidebarpick:1:Close Space
wait:1
layout:$tmp/sh.txt
notifications:$tmp/sh-log.txt
quit
STEPS
  state() { block "$tmp/sh.txt" "$1"; }
  state 1 | grep -q 'core tabs \[2\] .*' && state 1 | grep -q '^  pinned pane2 in tab 2 ' \
    || fail "the pinned pane did not show in the other space: $(state 1)"
  ! state 2 | grep -q 'pinned' || fail "the pane stayed pinned: $(state 2)"
  local field
  for field in windows tab_controllers views; do
    [[ $(sed -n "s/^before .* $field \([0-9]*\).*/\1/p" "$tmp/sh-mem.txt") == \
      $(sed -n "s/^after .* $field \([0-9]*\).*/\1/p" "$tmp/sh-mem.txt") ]] \
      || fail "20 space changes changed the $field: $(cat "$tmp/sh-mem.txt")"
  done
  head -1 "$tmp/sh-stats-shown.txt" | grep -q '^ticks [1-9]' || fail "yes on screen did not render: $(cat "$tmp/sh-stats-shown.txt")"
  head -1 "$tmp/sh-stats.txt" | grep -qx 'ticks 0' || fail "a pane of a space that does not show rendered: $(cat "$tmp/sh-stats.txt")"
  awk '$1 == "pane" { n++; if ($4 != $6) bad = 1 } END { exit bad || !n }' "$tmp/sh-frames.txt" \
    || fail "a pane back on screen presents frames of another size: $(cat "$tmp/sh-frames.txt")"
  grep -qx 'dock progress 1' "$tmp/sh-log.txt" && grep -qx 'dock progress 0' "$tmp/sh-log.txt" \
    || fail "the Dock progress of a pane that ended in a hidden space stayed: $(cat "$tmp/sh-log.txt")"
  state 4 | grep -q 'core tabs \[1\] panes \["pane1"\]' || fail "the pane that ended is still there: $(state 4)"
  grep -q '^clipboard read: Allow the program in Tab 1 of ' "$tmp/sh-log.txt" \
    && grep -q '^download test.txt 2 bytes in Tab 1 of ' "$tmp/sh-log.txt" \
    && grep -q ': Tab 1 of [^:]*: hidden-note$' "$tmp/sh-log.txt" \
    || fail "a question or a notification of a hidden pane does not name its place: $(cat "$tmp/sh-log.txt")"
  grep -q '^confirm close: Close this space?' "$tmp/sh-log.txt" || fail "Close Space of a hidden row did not ask: $(cat "$tmp/sh-log.txt")"
  state 5 | grep -q '^  spaces [0-9]*:"[^"]*":\[2\] shown ' || fail "Close Space of a hidden row: $(state 5)"
  echo "checks: hidden spaces ok"
}

# Native gestures with two spaces. Move Tab to New Window takes a tab of the space on screen
# to a window of its own (which tab is AppKit's choice in a smoke run), and Merge All Windows
# puts the two tabs together again. Then a window with a hidden space that shows one tab, and
# a window of two tabs: Merge All Windows takes the one tab to the other window, its space
# closes and the hidden one shows in a new tab window; the window that went to the other tab
# group is not taken back for it (ADR 0035).
check main spaces-gestures
check_spaces_gestures() {
  PYTTY_STATE_DIR=$tmp/spaces-gestures-state "$here/smoke.sh" - <<STEPS
until:prompt
core:new_space
wait:0.5
until:prompt
core:new_tab
wait:0.6
until:prompt
layout:$tmp/sg.txt
native:tabout
wait:1.5
layout:$tmp/sg.txt
native:merge
wait:1.5
layout:$tmp/sg.txt
notifications:$tmp/sg-log.txt
quit
STEPS
  state() { block "$tmp/sg.txt" "$1"; }
  state 1 | grep -q 'core tabs \[2, 3\] .* native \[2, 3\]' || fail "two tabs in the second space: $(state 1)"
  [[ $(state 2 | grep -c '^window [12]: core tabs \[[23]\] ') == 2 ]] || fail "Move Tab to New Window with two spaces: $(state 2)"
  state 3 | grep -q 'core tabs \[\([23]\), \([23]\)\] .* native \[\1, \2\]' || fail "Merge All Windows with two spaces: $(state 3)"
  ! grep -q '^tab window of [23] to tab 1$' "$tmp/sg-log.txt" || fail "a merged window was taken back: $(cat "$tmp/sg-log.txt")"
  rm -rf "$tmp/sg.txt" "$tmp/spaces-gestures-state"
  PYTTY_STATE_DIR=$tmp/spaces-gestures-state "$here/smoke.sh" - <<STEPS
until:prompt
core:new_tab
wait:0.6
until:prompt
core:new_window
wait:1
until:prompt
core:new_space
wait:0.6
until:prompt
layout:$tmp/sg.txt
native:merge
wait:1.5
layout:$tmp/sg.txt
notifications:$tmp/sg-log.txt
quit
STEPS
  state 1 | grep -q '^window 2: core tabs \[4\] ' && state 1 | grep -q '^  spaces [0-9]*:"[^"]*":\[3\] [0-9]*:"[^"]*":\[4\] shown ' \
    || fail "a second window with two spaces: $(state 1)"
  state 2 | grep -q '^window 1: core tabs \[\([124]\), \([124]\), \([124]\)\] .* native \[\1, \2, \3\]' \
    && state 2 | grep -q '^window 2: core tabs \[3\] ' \
    || fail "Merge All Windows from a window with a hidden space: $(state 2)"
  ! grep -q '^tab window of 4 to tab 3$' "$tmp/sg-log.txt" \
    || fail "the window merged into the other tab group was taken back: $(cat "$tmp/sg-log.txt")"
  echo "checks: spaces and native gestures ok"
}

# A drag of a native tab with the mouse (through the window server: a keyboard run) to the tab
# bar of another window with two spaces: the tab goes into the space on screen there. The
# space it leaves, whose only tab it was, closes, and its window shows its other space, of two
# tabs with the second one active, behind the other window. The pane keeps its view (the same
# object), its text and the keyboard, and its program reads.
# The tab bar of a window with one tab shows with Show Tab Bar, which AppKit keeps in the
# defaults of the app: removed again after the run.
check main spaces-tab-drag
check_spaces_tab_drag() {
  keyboard_vm spaces-tab-drag || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$tmp/tab-drag-state" "$tmp"/td*
  tab_bar_defaults() {
    defaults read com.perkelelabs.PyTTY 2> /dev/null | sed -n 's/^ *"\{0,1\}\(NSWindowTabbingShoudShowTabBarKey[^"=]*\)"\{0,1\} = .*/\1/p' \
      | while IFS= read -r key; do defaults delete com.perkelelabs.PyTTY "$key"; done
  }
  tab_bar_defaults
  (
    until [[ -e $tmp/td-ready ]]; do sleep 0.1; done
    title() { sed -n "s/.* TerminalWindow visible true controller TabWindowController title \"\(.*$1.*\)\"$/\1/p" "$tmp/td-windows.txt" | head -1; }
    local a b
    a=$(title drag-a) b=$(title drag-b)
    { "$ui_tool" labels "$a"; "$ui_tool" labels "$b"; } > "$tmp/td-labels.txt" 2>&1
    "$ui_tool" drag "$a" "$a" "$b" "$b" > "$tmp/td-driver.txt" 2>&1
    touch "$tmp/td-done"
  ) &
  local driver=$! status=0
  # The waits after the drop and the typed line: AppKit's animation of the drop, and cat's
  # copy of the line, which is the same text as the terminal's echo.
  PYTTY_SMOKE_KEYBOARD=1 PYTTY_STATE_DIR=$tmp/tab-drag-state "$here/smoke.sh" - <<STEPS || status=$?
until:prompt
until:key:TerminalWindow
setframe:40,300,640,420
apptype:printf '\033]0;drag-a\007'; echo drag-\$((6*7)); cat
appkey:enter
until:text:drag-42
core:new_space
wait:0.5
until:prompt
core:new_tab
until:tabs:2
until:prompt
core:select_space:1
wait:0.5
action:toggleTabBar:
core:new_window
until:windows:2
until:prompt
setframe:720,300,640,420
core:new_space
wait:0.5
until:prompt
core:new_tab
until:tabs:2
until:prompt
apptype:printf '\033]0;drag-b\007'; cat
appkey:enter
wait:0.5
layout:$tmp/td.txt
mem:$tmp/td-mem.txt before
windows:$tmp/td-windows.txt
mark:$tmp/td-ready
waitfile:$tmp/td-done
wait:1.5
layout:$tmp/td.txt
mem:$tmp/td-mem.txt after
focus:$tmp/td-focus.txt
apptype:typed-after
appkey:enter
wait:0.5
ax:$tmp/td-ax.txt
notifications:$tmp/td-log.txt
quit
STEPS
  kill "$driver" 2> /dev/null || true
  tab_bar_defaults
  ((status == 0)) || fail "tab drag: the run failed ($status; driver: $(cat "$tmp/td-driver.txt" 2> /dev/null))"
  td() { block "$tmp/td.txt" "$1"; }
  view() { td "$1" | sed -n 's/^  pane1 .* view \(0x[0-9a-f]*\) .*/\1/p'; }
  td 1 | grep -q '^window 1: core tabs \[1\] ' && td 1 | grep -q '^  spaces [0-9]*:"[^"]*":\[1\] [0-9]*:"[^"]*":\[2, 3\] shown ' \
    && td 1 | grep -q '^window 2: core tabs \[5, 6\] ' \
    || fail "tab drag: two windows with two spaces: $(td 1)"
  td 2 | grep -q '^window 2: core tabs \[\([156]\), \([156]\), \([156]\)\] .* native \[\1, \2, \3\] focus pane1 responder pane1' \
    && td 2 | grep -q '^  spaces [0-9]*:"[^"]*":\[4\] [0-9]*:"[^"]*":\[[156], [156], [156]\] shown ' \
    || fail "tab drag: the tab is not in the space on screen of the other window: $(td 2) (driver: $(cat "$tmp/td-driver.txt"); labels: $(cat "$tmp/td-labels.txt"))"
  td 2 | grep -q '^window 1: core tabs \[2, 3\] .* active 1 native \[2, 3\] focus pane3 responder pane3' \
    && td 2 | grep -q '^  spaces [0-9]*:"[^"]*":\[2, 3\] shown [0-9]* sidebar false' \
    || fail "tab drag: the space that lost its only tab did not close, or its window has no tab window: $(td 2)"
  [[ -n $(view 1) && $(view 1) == "$(view 2)" ]] || fail "tab drag: pane1 got another view: $(view 1) $(view 2)"
  [[ $(sed -n 's/^before .* views \([0-9]*\).*/\1/p' "$tmp/td-mem.txt") == $(sed -n 's/^after .* views \([0-9]*\).*/\1/p' "$tmp/td-mem.txt") ]] \
    || fail "tab drag: the views changed: $(cat "$tmp/td-mem.txt")"
  # The keyboard stays with the tab where it was dropped, not with the window it left, whose
  # active tab is selected behind it.
  grep -qx 'key TerminalWindow' "$tmp/td-focus.txt" && grep -qx 'responder pane pane1' "$tmp/td-focus.txt" \
    && sed -n 's/^window \([12]\) selected \([0-9]*\) order \([0-9]*\)$/\1 \2 \3/p' "$tmp/td-focus.txt" \
      | awk '$1 == 1 { sel = $2; back = $3 } $1 == 2 { sel2 = $2; front = $3 } END { exit !(sel == 3 && sel2 == 1 && back > front) }' \
    || fail "tab drag: the dropped tab does not have the keyboard: $(cat "$tmp/td-focus.txt") (log: $(cat "$tmp/td-log.txt"))"
  local screen
  screen=$(sed -n '/^value:/,$p' "$tmp/td-ax.txt")
  grep -q '^drag-42' <<< "$screen" && [[ $(grep -c '^typed-after' <<< "$screen") == 2 ]] \
    || fail "tab drag: the pane lost its text, or cat did not read: $(tr '\n' ' ' <<< "$screen")"
  echo "checks: a tab dragged to a window with two spaces ok"
}

# A full-screen program that prints its size at each SIGWINCH (stty size), in $tmp/winch.pl.
winch_script() {
  cat > "$tmp/winch.pl" << 'PERL'
$| = 1;
print "\e[?1049h\e[H";
$SIG{WINCH} = sub { print "WINCH ", `stty size` };
print "SIZE ", `stty size`;
sleep 1 while 1;
PERL
}
# The sizes that winch.pl printed in an ax: dump, as "SIZE r c,WINCH r c,...".
winch_sizes() { sed -En 's/^(SIZE|WINCH) ([0-9]+ [0-9]+) *$/\1 \2/p' "$1" | tr '\n' ','; }
# "rows cols" of the grid of pane $3 in layout block $2 of file $1.
grid_size() { block "$1" "$2" | awk -v p="$3" '$1 == p { for (i = 1; i < NF; i++) if ($i == "grid") { split($(i + 1), g, "x"); print g[2], g[1] } }'; }

# Native full screen with two spaces and two tabs (a keyboard run: the transition activates
# the app): the window fills the screen below its tab bar and the sidebar keeps its width; a
# full-screen program ends at the size of full screen, gets one resize for each toggle of the
# sidebar there and ends at its first size out of it; the indicator of a key sequence that waits shows at the top right of the
# content, 8 pt in, so below the tab bar. (AppKit's bar of the title and the tabs is a window
# of its own whose frame covers the top 72 pt, the title part clear while the pointer is not
# at the top: `snapshot:` composites it.)
check main spaces-fullscreen
check_spaces_fullscreen() {
  keyboard_vm spaces-fullscreen || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$tmp/fullscreen-state" "$tmp"/fs*
  winch_script
  # wait: the full screen animation, with nothing that marks its end.
  PYTTY_SMOKE_KEYBOARD=1 PYTTY_STATE_DIR=$tmp/fullscreen-state "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
core:new_space
wait:0.5
until:prompt
core:new_tab
until:tabs:2
until:prompt
apptype:perl $tmp/winch.pl
appkey:enter
until:text:SIZE
layout:$tmp/fs.txt
fullscreen
wait:3
layout:$tmp/fs.txt
appkey:ctrl+f
windowinfo:$tmp/fs-info.txt
texts:$tmp/fs-texts.txt
appkey:escape
core:toggle_sidebar
wait:0.5
layout:$tmp/fs.txt
core:toggle_sidebar
wait:0.5
layout:$tmp/fs.txt
fullscreen
wait:3
layout:$tmp/fs.txt
windowinfo:$tmp/fs-info-after.txt
ax:$tmp/fs-ax.txt
quit
STEPS
  # "TerminalWindow frame (0.0, 0.0, 1504.0, 912.0) fullscreen true ... screen (0.0, 0.0, 1504.0, 940.0)":
  # the whole width, up to the tab bar.
  sed -n 's/^TerminalWindow frame (\(.*\)) fullscreen true space true .* screen (\(.*\))$/\1, \2/p' "$tmp/fs-info.txt" | tr -d , \
    | awk 'NF == 8 && $1 == $5 && $2 == $6 && $3 == $7 && $4 < $8 && $4 > $8 - 60 { ok = 1 } END { exit !ok }' \
    || fail "full screen: the window does not fill the screen: $(cat "$tmp/fs-info.txt")"
  grep -q '^TerminalWindow .* fullscreen false space true ' "$tmp/fs-info-after.txt" || fail "full screen: did not end: $(cat "$tmp/fs-info-after.txt")"
  block "$tmp/fs.txt" 2 | grep -q ' sidebar true/200 width 200 ' && block "$tmp/fs.txt" 2 | grep -q '^  pane3 frame 201,0 ' \
    && block "$tmp/fs.txt" 3 | grep -q ' sidebar false/200 width 0 ' \
    || fail "full screen: the sidebar: $(block "$tmp/fs.txt" 2) $(block "$tmp/fs.txt" 3)"
  grep -qx 'text "⌃F …"' "$tmp/fs-texts.txt" || fail "full screen: no indicator: $(cat "$tmp/fs-texts.txt")"
  # "  sequence (x, y, w, h) hidden false content (x, y, w, h)" on the screen: 8 pt from the
  # top and the right.
  sed -n 's/^  sequence (\(.*\)) hidden false content (\(.*\))$/\1, \2/p' "$tmp/fs-info.txt" | tr -d , \
    | awk 'NF == 8 && $1 + $3 == $5 + $7 - 8 && $2 + $4 == $6 + $8 - 8 && $1 > $5 + $7 / 2 { ok = 1 } END { exit !ok }' \
    || fail "full screen: the indicator is not at the top right: $(cat "$tmp/fs-info.txt")"
  local g=() i sizes
  for i in 1 2 3 4 5; do g+=("$(grid_size "$tmp/fs.txt" "$i" pane3)"); done
  sizes=$(winch_sizes "$tmp/fs-ax.txt")
  # Any number of resizes at a toggle of full screen: AppKit takes the title bar and the tab
  # bar away before the window grows, and brings them back before it shrinks (two each way).
  local want="^SIZE ${g[0]},(WINCH [0-9]+ [0-9]+,)*WINCH ${g[1]},WINCH ${g[2]},WINCH ${g[3]},(WINCH [0-9]+ [0-9]+,)*WINCH ${g[4]},\$"
  [[ $sizes =~ $want && ${g[1]} == "${g[3]}" && ${g[0]} == "${g[4]}" && ${g[0]} != "${g[1]}" && ${g[1]} != "${g[2]}" ]] \
    || fail "full screen: the program got '$sizes', the grids were '${g[*]}': $(sed -n '/^value:/,$p' "$tmp/fs-ax.txt" | tr '\n' ' ')"
  echo "checks: full screen with the sidebar and the indicator ok"
}

# Issue 62: ordering in a new tab window while a full-screen window is key must not make the
# new window full screen or auto-tab it into the full-screen Space.
# 1. Merge All Windows from a full-screen window (window 2) when the source window (window 1)
#    has a hidden space with two tabs: window 2 keeps the keyboard on its full-screen Space
#    (`fullscreen true space true`) and window 1's replacement tab window opens normally on the
#    desktop Space (`fullscreen false space false`).
# 2. New Window (`core:new_window`) from the full-screen window opens an independent normal
#    window (`fullscreen false`), not a tab in the full-screen window.
check main spaces-fullscreen-merge
check_spaces_fullscreen_merge() {
  keyboard_vm spaces-fullscreen-merge || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$tmp/fs-merge-state" "$tmp"/fsm*
  PYTTY_SMOKE_KEYBOARD=1 PYTTY_STATE_DIR=$tmp/fs-merge-state "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
core:new_space
wait:0.5
until:prompt
core:new_tab
until:tabs:2
until:prompt
core:select_space:1
wait:0.5
core:new_window
until:windows:2
wait:1
fullscreen
wait:3
native:merge
wait:2
layout:$tmp/fsm.txt
windowinfo:$tmp/fsm-after-merge.txt
focus:$tmp/fsm-focus.txt
core:new_window
until:windows:3
wait:1.5
layout:$tmp/fsm.txt
windowinfo:$tmp/fsm-after-new.txt
quit
STEPS
  block "$tmp/fsm.txt" 1 | grep -q '^window 1: core tabs \[2, 3\] .* active 1 native \[2, 3\]' \
    && block "$tmp/fsm.txt" 1 | grep -q '^window 2: core tabs \[\([14]\), \([14]\)\] .* native \[\1, \2\]' \
    || fail "full-screen merge: wrong layout after merge: $(block "$tmp/fsm.txt" 1)"
  [[ $(grep -c '^TerminalWindow .* fullscreen true space true ' "$tmp/fsm-after-merge.txt") == 2 ]] \
    && [[ $(grep -c '^TerminalWindow .* fullscreen false ' "$tmp/fsm-after-merge.txt") == 2 ]] \
    || fail "full-screen merge: replacement tabs entered full screen or left active Space: $(cat "$tmp/fsm-after-merge.txt")"
  grep -qx 'key TerminalWindow' "$tmp/fsm-focus.txt" \
    && grep -qE '^responder pane pane[14]$' "$tmp/fsm-focus.txt" \
    || fail "full-screen merge: full-screen window lost focus: $(cat "$tmp/fsm-focus.txt")"
  block "$tmp/fsm.txt" 2 | grep -q '^window 3: core tabs \[5\] ' \
    && [[ $(grep -c '^TerminalWindow .* fullscreen true ' "$tmp/fsm-after-new.txt") == 2 ]] \
    && [[ $(grep -c '^TerminalWindow .* fullscreen false ' "$tmp/fsm-after-new.txt") == 3 ]] \
    || fail "full-screen merge: new window from full screen was auto-tabbed or entered full screen: $(block "$tmp/fsm.txt" 2) $(cat "$tmp/fsm-after-new.txt")"
  echo "checks: full-screen merge and new window ok"
}

# Moving a tab to a space with the mouse (issue 51):
# 1. Right-click menu on a space row offers "Move Tab Here" (disabled on the current space,
#    enabled on another space), moving the active tab to that space.
# 2. Dragging a native tab onto a space row in the sidebar moves the tab to that space,
#    keeps its pane view and text, and leaves no stray window.
check main spaces-tab-to-space
check_spaces_tab_to_space() {
  keyboard_vm spaces-tab-to-space || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$tmp/tab-space-state" "$tmp"/ts*
  (
    trap 'touch "$tmp/ts-done"' EXIT
    until [[ -e $tmp/ts-ready ]]; do sleep 0.1; done
    local win space_row
    win=$(sed -n 's/.* TerminalWindow visible true controller TabWindowController title "\(.*ts-drag.*\)"$/\1/p' "$tmp/ts-windows.txt" | head -1)
    "$ui_tool" labels "$win" > "$tmp/ts-labels.txt" 2>&1 || true
    space_row=$(sed -n 's/^AXButton | \(Space 2, .*\)$/\1/p' "$tmp/ts-labels.txt" | head -1)
    "$ui_tool" drag "$win" "$win" "$win" "$space_row" > "$tmp/ts-driver.txt" 2>&1 || true
  ) &
  local driver=$! status=0
  PYTTY_SMOKE_KEYBOARD=1 PYTTY_STATE_DIR=$tmp/tab-space-state "$here/smoke.sh" - <<STEPS || status=$?
until:prompt
until:key:TerminalWindow
setframe:80,200,760,460
core:new_space
wait:0.5
until:prompt
core:select_space:1
wait:0.5
sidebarmenu:1:$tmp/ts-menu-same.txt
sidebarmenu:2:$tmp/ts-menu-other.txt
core:new_tab
until:tabs:2
until:prompt
core:new_tab
until:tabs:3
until:prompt
apptype:printf '\033]0;ts-drag\007'; echo ts-kept-\$((6*7)); cat
appkey:enter
until:text:ts-kept-42
wait:0.4
layout:$tmp/ts.txt
windows:$tmp/ts-windows.txt
mark:$tmp/ts-ready
waitfile:$tmp/ts-done
wait:1.2
layout:$tmp/ts.txt
windowinfo:$tmp/ts-wi.txt
notifications:$tmp/ts-log.txt
core:select_space:2
wait:0.6
layout:$tmp/ts.txt
ax:$tmp/ts-ax.txt
sidebarpick:1:Move Tab Here
wait:0.6
layout:$tmp/ts.txt
quit
STEPS
  pkill -P "$driver" 2>/dev/null || true
  kill "$driver" 2>/dev/null || true
  wait "$driver" 2>/dev/null || true
  ((status == 0)) || fail "tab to space: the run failed ($status; driver: $(cat "$tmp/ts-driver.txt" 2>/dev/null); labels: $(cat "$tmp/ts-labels.txt" 2>/dev/null))"
  grep -qx 'Move Tab Here (disabled)' "$tmp/ts-menu-same.txt" \
    && grep -qx 'Move Tab Here' "$tmp/ts-menu-other.txt" \
    || fail "tab to space: space menu Move Tab Here: same=$(cat "$tmp/ts-menu-same.txt") other=$(cat "$tmp/ts-menu-other.txt")"
  ts() { block "$tmp/ts.txt" "$1"; }
  ts 2 | grep -q '^window 1: core tabs \[1, 3\] ' \
    && ts 2 | grep -q '^  spaces [0-9]*:"[^"]*":\[1, 3\] [0-9]*:"[^"]*":\[2, 4\] shown ' \
    || fail "tab to space: dragging tab onto space 2 did not move it: $(ts 2) (driver: $(cat "$tmp/ts-driver.txt"); log: $(cat "$tmp/ts-log.txt"))"
  [[ $(grep -c '^TerminalWindow ' "$tmp/ts-wi.txt") == 2 ]] \
    || fail "tab to space: torn-off window left behind: $(cat "$tmp/ts-wi.txt")"
  grep -q '^ts-kept-42' "$tmp/ts-ax.txt" \
    || fail "tab to space: moved tab lost its text: $(cat "$tmp/ts-ax.txt")"
  ts 4 | grep -q '^  spaces [0-9]*:"[^"]*":\[1, 3, 4\] [0-9]*:"[^"]*":\[2\] shown ' \
    || fail "tab to space: Move Tab Here from space menu did not move tab back to space 1: $(ts 4)"
  echo "checks: moving a tab to a space with the mouse ok"
}

# Split zoom root and Zoom Pane Group (issue 59): in (pane1 | pane3) / pane2, Zoom Pane on
# pane1 + Split Right keeps the zoom on the new split (pane1 | pane4) while pane3 and pane2
# stay strips; Zoom Pane Group on pane1 shows (pane1 | pane3) with pane2 as a strip and a
# draggable divider between pane1 and pane3; View and pane context menus list Zoom Pane Group.
check main zoom-group
check_zoom_group() {
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/zg*
  "$here/smoke.sh" - <<STEPS
until:prompt
core:split:down
until:panes:2
core:focus_pane:up
wait:0.2
core:split:right
until:panes:3
core:focus_pane:left
wait:0.2
menu:$tmp/zg-menu.txt
core:toggle_zoom
wait:0.3
layout:$tmp/zg.txt
core:split:right
until:panes:4
layout:$tmp/zg.txt
core:close_pane
until:panes:3
core:toggle_zoom
wait:0.3
core:zoom_pane_group
wait:0.3
layout:$tmp/zg.txt
mouse:down:406,200
mouse:drag:250,200
mouse:up:250,200
wait:0.3
layout:$tmp/zg.txt
quit
STEPS
  zg() { block "$tmp/zg.txt" "$1"; }
  pane_dim() { zg "$1" | sed -n "s/^  $2 frame [^ ]* \([0-9]*\)x\([0-9]*\) .*/\1 \2/p"; }
  # 1: Zoom Pane on pane1 -> zoom pane1, pane3 vertical strip (22w), pane2 horizontal strip (22h)
  zg 1 | grep -q '^  zoom pane1$' || fail "zoom-group: Zoom Pane did not zoom pane1: $(zg 1)"
  read -r w1 h1 < <(pane_dim 1 pane1)
  read -r w2 h2 < <(pane_dim 1 pane2)
  read -r w3 h3 < <(pane_dim 1 pane3)
  ((w1 > 700 && h1 > 400 && w3 == 22 && h2 == 22)) || fail "zoom-group: pane1 zoom dims unexpected: p1=${w1}x${h1} p2=${w2}x${h2} p3=${w3}x${h3}"
  # 2: Split Right while pane1 zoomed -> split zoom root (pane1 | pane4), pane3 & pane2 stay strips
  zg 2 | grep -q '^  zoom split[0-9]' || fail "zoom-group: Split Right did not keep a split zoom root: $(zg 2)"
  read -r w1 h1 < <(pane_dim 2 pane1)
  read -r w4 h4 < <(pane_dim 2 pane4)
  read -r w2 h2 < <(pane_dim 2 pane2)
  read -r w3 h3 < <(pane_dim 2 pane3)
  ((w1 > 300 && w4 > 300 && h1 > 400 && h4 > 400 && w3 == 22 && h2 == 22)) \
    || fail "zoom-group: split while zoomed dims unexpected: p1=${w1}x${h1} p4=${w4}x${h4} p2=${w2}x${h2} p3=${w3}x${h3}"
  # 3: Zoom Pane Group on pane1 -> split zoom root (pane1 | pane3), pane2 horizontal strip (22h)
  zg 3 | grep -q '^  zoom split[0-9]' || fail "zoom-group: Zoom Pane Group did not zoom split: $(zg 3)"
  read -r w1 h1 < <(pane_dim 3 pane1)
  read -r w3 h3 < <(pane_dim 3 pane3)
  read -r w2 h2 < <(pane_dim 3 pane2)
  ((w1 > 350 && w3 > 350 && h1 > 400 && h3 > 400 && h2 == 22)) \
    || fail "zoom-group: Zoom Pane Group dims unexpected: p1=${w1}x${h1} p3=${w3}x${h3} p2=${w2}x${h2}"
  # 4: Dragging the divider between pane1 and pane3 inside the zoom root resizes them and keeps zoom
  zg 4 | grep -q '^  zoom split[0-9]' || fail "zoom-group: divider drag lost the split zoom root: $(zg 4)"
  read -r nw1 nh1 < <(pane_dim 4 pane1)
  read -r nw3 nh3 < <(pane_dim 4 pane3)
  read -r nw2 nh2 < <(pane_dim 4 pane2)
  ((nw1 < w1 - 80 && nw3 > w3 + 80 && nh2 == 22)) \
    || fail "zoom-group: divider drag did not resize zoomed group: before p1=${w1} p3=${w3}, after p1=${nw1} p3=${nw3} p2h=${nh2}"
  # View menu and pane context menu order + shortcut (26 = cmd+shift+alt, "\r" = Return -> ⌥⇧⌘↩)
  awk '/^View$/,/^Window$/' "$tmp/zg-menu.txt" | grep -A 1 'Zoom Pane \[18:"\\r"\]' | grep -q 'Zoom Pane Group \[26:"\\r"\]' \
    || fail "zoom-group: View menu missing Zoom Pane Group after Zoom Pane with ⌥⇧⌘↩: $(awk '/^View$/,/^Window$/' "$tmp/zg-menu.txt")"
  awk '/^Pane context menu$/,0' "$tmp/zg-menu.txt" | grep -A 3 'Split Down' | tr '\n' '|' \
    | grep -q 'Split Down|  Zoom Pane|  Zoom Pane Group|  Show Pane in All Tabs' \
    || fail "zoom-group: pane context menu order wrong: $(awk '/^Pane context menu$/,0' "$tmp/zg-menu.txt")"
  echo "checks: split zoom root, Zoom Pane Group, zoomed divider drag and menus ok"
}

# A build from before the space UI (main at 6707380, before the app set
# pytty_app_set_shows_spaces) with a state directory of two spaces: all tabs open in one list,
# and the programs that this build left running (`quit:keep`) are the same processes and still
# read. Only with PYTTY_OLDER_APP, the path of that build's PyTTY.app, which vm.sh brings to
# the same path in the guest (docs/macos.md).
check main older-build
check_older_build() {
  [[ -n ${PYTTY_OLDER_APP:-} ]] || { echo "checks: older-build skipped: no PYTTY_OLDER_APP"; return 0; }
  local state=$tmp/older-state
  rm -rf "$state" "$tmp"/ob*
  : > "$PYTTY_CONFIG"
  sleeps() { pgrep -f 'sleep 105[12]' | sort -n | tr '\n' ' '; }
  # The daemon and the programs of this check, also of a run that failed before the end.
  older_end() {
    pkill -f 'pytty-ptyd --ptyd --socket .*/older-state/' || true
    pkill -f 'sleep 105[12]' || true
  }
  local driver=
  older_fail() {
    if [[ -n $driver ]]; then kill "$driver" 2> /dev/null || true; fi
    older_end
    fail "older build: $1"
  }
  older_end
  PYTTY_STATE_DIR=$state "$here/smoke.sh" - <<STEPS || older_fail "the run of this build failed"
until:prompt
type:clear; echo "one-\$((6*7))-\$\$"; sleep 1051
enter
until:text:one-42-
core:new_space
wait:0.5
until:prompt
type:clear; echo "two-\$((6*7))-\$\$"; sleep 1052
enter
until:text:two-42-
ax:$tmp/ob-ax2.txt
core:select_space:1
wait:0.5
ax:$tmp/ob-ax1.txt
quit:keep
STEPS
  local before one two
  before=$(sleeps)
  one=$(sed -n 's/^one-42-\([0-9][0-9]*\).*/\1/p' "$tmp/ob-ax1.txt" | head -1)
  two=$(sed -n 's/^two-42-\([0-9][0-9]*\).*/\1/p' "$tmp/ob-ax2.txt" | head -1)
  [[ $before =~ ^[0-9]+\ [0-9]+\ $ && -n $one && -n $two ]] || older_fail "no two programs: '$before' '$one' '$two'"
  [[ $(grep -c '^\[\[windows.spaces\]\]' "$state/pytty/session.toml") == 2 ]] \
    || older_fail "the state has no two spaces: $(cat "$state/pytty/session.toml")"
  (
    until [[ -e $tmp/ob-ready ]]; do sleep 0.1; done
    sleeps > "$tmp/ob-sleeps.txt"
    touch "$tmp/ob-done"
  ) &
  driver=$!
  PYTTY_APP=$PYTTY_OLDER_APP PYTTY_STATE_DIR=$state "$here/smoke.sh" - <<STEPS || older_fail "the run of the older build failed"
until:text:one-42-
layout:$tmp/ob.txt
mark:$tmp/ob-ready
waitfile:$tmp/ob-done
ctrl:c
type:echo "again-\$\$"
enter
until:text:again-
ax:$tmp/ob-again1.txt
core:next_tab
wait:0.5
ctrl:c
type:echo "again-\$\$"
enter
until:text:again-
ax:$tmp/ob-again2.txt
quit
STEPS
  wait
  block "$tmp/ob.txt" 1 | grep -q '^window [0-9]*: core tabs \[[0-9]*, [0-9]*\] ' && [[ $(grep -c '^window ' "$tmp/ob.txt") == 1 ]] \
    || older_fail "the tabs are not in one list: $(cat "$tmp/ob.txt")"
  [[ $(cat "$tmp/ob-sleeps.txt") == "$before" ]] || older_fail "the programs changed: '$before' -> '$(cat "$tmp/ob-sleeps.txt")'"
  grep -Eq "^again-$one *\$" "$tmp/ob-again1.txt" && grep -Eq "^again-$two *\$" "$tmp/ob-again2.txt" \
    || older_fail "not the same shells $one and $two: $(sed -n '/^value:/,$p' "$tmp"/ob-again[12].txt | tr '\n' ' ')"
  older_end
  echo "checks: a build from before the space UI keeps the tabs and the programs ok"
}

# The checks of the settings round 2 (issue 8), the config problems: banner, fixes, the
# Problems page (issue 10), the editors of triggers, link rules, shortcuts and environment
# variables (issue 13), what opens a link, the key sequences, navigation mode and the agents
# list (issue 51).
source "$here/checks-round2.sh"
source "$here/checks-problems.sh"
source "$here/checks-editors.sh"
source "$here/checks-links.sh"
source "$here/checks-keys.sh"
source "$here/checks-agents.sh"

# --- The runner -------------------------------------------------------------------------

# Its variables start with __: the checks set globals of their own (name, state, want ...).

__list_only=
if [[ ${1:-} == --list ]]; then __list_only=1; shift; fi

# " name name ... ": the checks to run (all without arguments), then what they need.
__selected=" "
for __want in "$@"; do
  __found=
  for __entry in "${CHECKS[@]}"; do
    read -r __group __name __needs <<<"$__entry"
    [[ $__want == "$__name" || $__want == "$__group" ]] || continue
    __found=1
    __selected+="$__name "
  done
  [[ -n $__found ]] || { echo "checks: no check or group '$__want'; checks.sh --list names them" >&2; exit 2; }
done
for __entry in "${CHECKS[@]}"; do
  read -r __group __name __needs <<<"$__entry"
  if (($# == 0)); then __selected+="$__name "; fi
  [[ $__needs == - || $__selected != *" $__name "* ]] || __selected+="$__needs "
done

if [[ -n $__list_only ]]; then
  for __entry in "${CHECKS[@]}"; do
    read -r __group __name __needs <<<"$__entry"
    [[ $__selected == *" $__name "* ]] || continue
    if [[ $__needs == - ]]; then echo "$__name ($__group)"; else echo "$__name ($__group, needs $__needs)"; fi
  done
  exit 0
fi
source "$here/host-gui-guard.sh" # GUI runs happen in the VM (scripts/vm.sh)
# vm.sh brings ui-ax to the guest; a host run (PYTTY_ALLOW_HOST_GUI) builds it here.
if [[ ! -x $ui_tool || $here/ui-ax.swift -nt $ui_tool ]]; then
  mkdir -p "$(dirname "$ui_tool")"
  swiftc -O -target arm64-apple-macos14 "$here/ui-ax.swift" -o "$ui_tool"
fi

tmp=$(mktemp -d)
__current=
__voiceover= # set while VoiceOver runs (checks-keys.sh)
__on_exit() {
  local status=$?
  [[ -z $__voiceover ]] || voiceover off
  # A failed check can leave a driver or a file watcher waiting for the app that is gone
  # (`until [[ -e $tmp/... ]]`): it would hold the VM's SSH session open until its time limit.
  local jobs
  jobs=$(jobs -p)
  [[ -z $jobs ]] || kill $jobs 2>/dev/null || true
  rm -rf "$tmp"
  [[ $status == 0 || -z $__current ]] || echo "checks: FAILED in $__current (status $status)" >&2
}
trap __on_exit EXIT
export PYTTY_CONFIG=$tmp/config.toml PYTTY_STATE_DIR=$tmp/state
: > "$PYTTY_CONFIG"

__count=0
for __entry in "${CHECKS[@]}"; do
  read -r __group __name __needs <<<"$__entry"
  [[ $__selected == *" $__name "* ]] || continue
  __current=$__name
  __start=$SECONDS
  touch "$tmp/check-start"
  "check_${__name//-/_}"
  # Some drivers write the messages of ui-ax to a file: its notes about slow reads go to the log.
  find "$tmp" -maxdepth 1 -name '*.txt' -newer "$tmp/check-start" -exec grep -h 'was slow to read' {} + || true
  echo "checks: [$__name] $((SECONDS - __start)) s"
  __count=$((__count + 1))
done
__current=
echo "checks: $__count passed in $SECONDS s"
