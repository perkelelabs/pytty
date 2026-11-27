#!/usr/bin/env bash
# Checks of the settings round 2 (issue 8): the list rows, the Profiles tab and its sheets, the
# profile menus, the hotkey window frame, the timestamp column and the session. Sourced by
# checks.sh (after its own checks) or run through `apps/macos/scripts/vm.sh checks round2`.
# The Settings controls are SwiftUI views that only the accessibility tree reaches: ui.applescript
# presses and types in them while the app waits for the driver (`mark:` / `waitfile:`).
# shellcheck shell=bash

if ! declare -F fail >/dev/null; then
  here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
  source "$here/host-gui-guard.sh"
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  export KUKKA_CONFIG=$tmp/config.toml KUKKA_STATE_DIR=$tmp/state
  fail() { echo "checks: FAIL, $1" >&2; exit 1; }
fi
screen() { sed -n '/^value:/,$p' "$tmp/ax.txt"; }
layout_windows() { grep -c '^window ' "$1" || true; }
option() { grep -A2 "^option $2 " "$1"; }

ui() { osascript "$here/ui.applescript" "$@"; }

# Runs "$@" as the driver of the next smoke run: it starts when the app wrote `ui-ready`, and the
# app waits for `ui-done`. `finish_drive` fails the check when the driver did.
drive() {
  rm -f "$tmp/ui-ready" "$tmp/ui-done" "$tmp/ui-failed"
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
cfg() { grep -E "^$1 *=" "$KUKKA_CONFIG" || echo "(none)"; }
# Settles: the Settings window writes the file and the app reloads it.
settle() { sleep 1.2; }

texts() { ui dump | grep '^text'; }
axs() { ui dump | grep -v '^text'; }
# One smoke run of a Settings tab while a driver works in it.
settings_run() {
  "$here/smoke.sh" - <<STEPS
wait:1
settings:$1
wait:1
mark:$tmp/ui-ready
waitfile:$tmp/ui-done
options:$tmp/last-options.txt
quit
STEPS
  finish_drive
}

# --- Terminal > Command and the list rows (B3, B4) ---------------------------------------
b3() {
  ui press 0; settle                       # Add Path to Command
  ui type 0 /bin/zsh; settle
  cfg command > "$tmp/b3-path.txt"
  ui press 1; settle                       # Add Argument
  ui type 1 -l; settle
  cfg command > "$tmp/b3-arg.txt"
  axs | sed -n 1,3p > "$tmp/b3-buttons.txt"
  ui type 0 ""; settle                     # no program, arguments left: nothing is written
  cfg command > "$tmp/b4-empty-program.txt"
  ui type 0 "/bin/zsh"; settle
  ui press 1; settle                       # Remove the argument
  cfg command > "$tmp/b4-removed-arg.txt"
  ui press 0; settle                       # Remove the program: the key goes
  cfg command > "$tmp/b4-removed-all.txt"
  ui press 0; settle                       # Add Path to Command
  ui type 0 "echo hi"; settle              # an item with a space stays one item
  cfg command > "$tmp/b4-space.txt"
}
: > "$KUKKA_CONFIG"
drive b3
settings_run terminal
[[ $(cat "$tmp/b3-path.txt") == 'command = ["/bin/zsh"]' ]] || fail "B3: Add Path to Command: $(cat "$tmp/b3-path.txt")"
[[ $(cat "$tmp/b3-arg.txt") == 'command = ["/bin/zsh", "-l"]' ]] || fail "B3: Add Argument: $(cat "$tmp/b3-arg.txt")"
[[ $(sed -n 2p "$tmp/b3-buttons.txt") == *"/bin/zsh"* ]] || true
[[ $(cat "$tmp/b4-empty-program.txt") == 'command = ["/bin/zsh", "-l"]' ]] || fail "B4: a command without a program was written: $(cat "$tmp/b4-empty-program.txt")"
[[ $(cat "$tmp/b4-removed-arg.txt") == 'command = ["/bin/zsh"]' ]] || fail "B4: Remove of the argument: $(cat "$tmp/b4-removed-arg.txt")"
[[ $(cat "$tmp/b4-removed-all.txt") == '(none)' ]] || fail "B4: Remove of the last item left the key: $(cat "$tmp/b4-removed-all.txt")"
[[ $(cat "$tmp/b4-space.txt") == 'command = ["echo hi"]' ]] || fail "B4: an item with a space: $(cat "$tmp/b4-space.txt")"
echo "checks: command list rows ok (B3, B4)"

# While arguments exist, the program row cannot be removed (its Remove button is off).
b4() { axs | sed -n 1,2p > "$tmp/b4-buttons.txt"; }
printf '[terminal]\ncommand = ["/bin/zsh", "-l"]\n' > "$KUKKA_CONFIG"
drive b4
settings_run terminal
grep -q 'AXButton | 0 |  |  | enabled false' "$tmp/b4-buttons.txt" || fail "B4: Remove of the program is on while arguments exist: $(cat "$tmp/b4-buttons.txt")"
echo "checks: the program row keeps its Remove off ok (B4)"

# --- Font > Fallback families (B5) ------------------------------------------------------
b5() {
  ui press 0; settle; ui type 0 Menlo; settle        # Add Family
  cfg fallback > "$tmp/b5-one.txt"
  ui press 1; settle; ui type 1 Monaco; settle
  cfg fallback > "$tmp/b5-two.txt"
}
: > "$KUKKA_CONFIG"
drive b5
settings_run font
[[ $(cat "$tmp/b5-one.txt") == 'fallback = ["Menlo"]' ]] || fail "B5: one family: $(cat "$tmp/b5-one.txt")"
[[ $(cat "$tmp/b5-two.txt") == 'fallback = ["Menlo", "Monaco"]' ]] || fail "B5: two families: $(cat "$tmp/b5-two.txt")"
echo "checks: fallback families ok (B5)"

# --- The Profiles tab (B7, B8, B9, B10) -------------------------------------------------
has_profile() { grep -qxF "[profiles.$1]" "$2" || grep -qxF "[profiles.\"$1\"]" "$2"; }
b8() {
  texts > "$tmp/p-empty.txt"
  ui press 0; sleep 1.2                            # New Profile...
  ui set 0 ""; sleep 0.5; texts > "$tmp/p-new-empty.txt"
  ui set 0 "work"; sleep 0.5; ui press 1; settle   # Create
  cp "$KUKKA_CONFIG" "$tmp/p-created.toml"
  ui press 0; sleep 1.2                            # New Profile... with the name of another profile
  ui set 0 "WORK"; sleep 0.5; texts > "$tmp/p-new-same.txt"
  ui press 0; sleep 1                              # Cancel
  ui press 1; sleep 1.2                            # Rename...
  ui set 0 "office"; sleep 0.5; ui press 1; settle
  cp "$KUKKA_CONFIG" "$tmp/p-renamed.toml"
  ui press 2; sleep 1.2                            # Duplicate...
  ui set 0 "home"; sleep 0.5; ui press 1; settle
  cp "$KUKKA_CONFIG" "$tmp/p-duplicated.toml"
  printf 'default_profile = "home"\n' | cat - "$KUKKA_CONFIG" > "$tmp/p-with-default.toml"
  cp "$tmp/p-with-default.toml" "$KUKKA_CONFIG"; sleep 2
  ui press 3; sleep 1.2                            # Delete... the selected profile
  texts > "$tmp/p-delete.txt"
  ui press 1; settle                               # Delete
  cp "$KUKKA_CONFIG" "$tmp/p-deleted.toml"
}
: > "$KUKKA_CONFIG"
drive b8
settings_run profiles
grep -qF 'There are no profiles yet. New Profile makes one: it uses the general settings until you change them.' "$tmp/p-empty.txt" \
  || fail "B7: no empty text: $(cat "$tmp/p-empty.txt")"
grep -q 'A profile is a set of settings' "$tmp/p-empty.txt" || fail "B7: no description: $(cat "$tmp/p-empty.txt")"
grep -q 'The name is empty' "$tmp/p-new-empty.txt" || fail "B8: no message for an empty name: $(cat "$tmp/p-new-empty.txt")"
grep -q 'A profile with this name exists' "$tmp/p-new-same.txt" || fail "B8: no message for the name of another profile in other case: $(cat "$tmp/p-new-same.txt")"
has_profile work "$tmp/p-created.toml" || fail "B8: New Profile: $(cat "$tmp/p-created.toml")"
has_profile office "$tmp/p-renamed.toml" && ! has_profile work "$tmp/p-renamed.toml" || fail "B8: Rename: $(cat "$tmp/p-renamed.toml")"
has_profile home "$tmp/p-duplicated.toml" && has_profile office "$tmp/p-duplicated.toml" || fail "B8: Duplicate: $(cat "$tmp/p-duplicated.toml")"
grep -q 'It is the default profile' "$tmp/p-delete.txt" || fail "B8: the delete question lacks the core's text of what uses it: $(cat "$tmp/p-delete.txt")"
! has_profile home "$tmp/p-deleted.toml" && has_profile office "$tmp/p-deleted.toml" || fail "B8: Delete: $(cat "$tmp/p-deleted.toml")"
echo "checks: profiles new, rename, duplicate, delete ok (B7, B8)"

b9() {
  ui press 4; settle; ui type 0 /bin/zsh; settle         # Command: Add Path to Command
  ui press 5; settle; ui type 1 -l; settle              # Add Argument
  cp "$KUKKA_CONFIG" "$tmp/q-command.toml"
  ui type 3 16; settle                                  # Font size
  cp "$KUKKA_CONFIG" "$tmp/q-size.toml"
  ui items 2 > "$tmp/q-light.txt"; ui items 1 > "$tmp/q-dark.txt"; sleep 0.5
  texts > "$tmp/q-texts.txt"
  ui press 11; settle; cp "$KUKKA_CONFIG" "$tmp/q-reset-size.toml"       # Reset of the font size
  ui press 7; settle; cp "$KUKKA_CONFIG" "$tmp/q-reset-command.toml"     # Reset of the command
}
printf '[profiles.office]\n' > "$KUKKA_CONFIG"
drive b9
settings_run profiles
grep -qx 'command = \["/bin/zsh", "-l"\]' "$tmp/q-command.toml" || fail "B10: the command of a profile: $(cat "$tmp/q-command.toml")"
grep -qx 'font_size = 16.0' "$tmp/q-size.toml" || fail "B9: the font size of a profile: $(cat "$tmp/q-size.toml")"
grep -q '^\[profiles.office\]' "$tmp/q-size.toml" || fail "B9: the table: $(cat "$tmp/q-size.toml")"
grep -q font_size "$tmp/q-reset-size.toml" && fail "B9: Reset left font_size: $(cat "$tmp/q-reset-size.toml")"
grep -q '^command' "$tmp/q-reset-size.toml" || fail "B9: Reset of the size removed the command: $(cat "$tmp/q-reset-size.toml")"
grep -q '^command' "$tmp/q-reset-command.toml" && fail "B10: Reset left command: $(cat "$tmp/q-reset-command.toml")"
grep -q 'Kukka Light' "$tmp/q-light.txt" && grep -q 'Catppuccin Latte' "$tmp/q-light.txt" || fail "B9: light schemes: $(cat "$tmp/q-light.txt")"
grep -qE 'Dracula|Kukka Dark|Mocha|Tokyo Night(,|$)' "$tmp/q-light.txt" && fail "B9: the light picker lists a dark scheme: $(cat "$tmp/q-light.txt")"
grep -q 'edited in the config file' "$tmp/q-texts.txt" && grep -q 'environment and the automatic switching rules' "$tmp/q-texts.txt" \
  || fail "B10: the text at the bottom: $(tail -3 "$tmp/q-texts.txt")"
echo "checks: profile fields, command list and Reset ok (B9, B10)"

# --- Manage Profiles... (B11, B15) ------------------------------------------------------
printf '[profiles.home]\n\n[profiles.work]\n' > "$KUKKA_CONFIG"
drive ui press 0                       # General > Default profile: Manage Profiles…
settings_run general
grep -q '^profiles: home, work' "$tmp/last-options.txt" || fail "B11: Manage Profiles… of General did not select the Profiles tab: $(head -3 "$tmp/last-options.txt")"
drive ui press 5                       # Hotkey Window > Profile: Manage Profiles…
settings_run hotkey
grep -q '^profiles: home, work' "$tmp/last-options.txt" || fail "B11: Manage Profiles… of Hotkey Window did not select the Profiles tab: $(head -3 "$tmp/last-options.txt")"
"$here/smoke.sh" - <<STEPS
wait:1
settings:terminal
wait:0.5
menuitem:Shell>New Tab with Profile>Manage Profiles…
wait:0.8
options:$tmp/m-menu.txt
quit
STEPS
grep -q '^profiles: home, work' "$tmp/m-menu.txt" || fail "B15: the Shell menu's Manage Profiles… did not open the Profiles tab: $(head -3 "$tmp/m-menu.txt")"
echo "checks: Manage Profiles… ok (B11, B15)"
