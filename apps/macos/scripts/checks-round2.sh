# Checks of the settings round 2 (issue 8): the list rows, the Profiles tab and its sheets, the
# profile menus, the hotkey window frame, the timestamp column and the session. Sourced by
# checks.sh, which runs them after its own (group round2: `apps/macos/scripts/vm.sh checks
# round2`). The Settings controls are SwiftUI views that only the accessibility tree reaches:
# ui.applescript presses and types in them while the app waits for the driver (`mark:` /
# `waitfile:`; drive, settings_run and the other helpers are in checks.sh).
# shellcheck shell=bash

# "HotkeyPanel frame (x, y, w, h) fullscreen false visible (x, y, w, h) screen (...)": the numbers.
frames() { grep '^HotkeyPanel' "$1" | sed -E 's/fullscreen (true|false)//; s/screen.*//; s/[^0-9. -]+/ /g' | xargs; }
num_eq() { awk -v a="$1" -v b="$2" 'BEGIN { exit !(a + 0 == b + 0) }'; }
# The steps that write the pane's size as tput sees it, and the numbers they wrote.
size_steps() { cat <<STEPS
type:clear; tput cols; tput lines
enter
wait:0.5
ax:$1
STEPS
}
dims() { sed -n '/^value:/,$p' "$1" | grep -E '^[0-9]+$' | tr '\n' ' '; }

# --- Terminal > Command and the list rows (B3, B4) ---------------------------------------
b3() {
  ui press 0; settle                       # Add Path to Command
  ui type 0 /bin/zsh; settle
  cfg command > "$tmp/b3-path.txt"
  ui press 1; settle                       # Add Argument
  ui type 1 -l; settle
  cfg command > "$tmp/b3-arg.txt"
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
check round2 command-rows
check_command_rows() {
  : > "$KUKKA_CONFIG"
  drive b3
  settings_run terminal
  [[ $(cat "$tmp/b3-path.txt") == 'command = ["/bin/zsh"]' ]] || fail "B3: Add Path to Command: $(cat "$tmp/b3-path.txt")"
  [[ $(cat "$tmp/b3-arg.txt") == 'command = ["/bin/zsh", "-l"]' ]] || fail "B3: Add Argument: $(cat "$tmp/b3-arg.txt")"
  [[ $(cat "$tmp/b4-empty-program.txt") == 'command = ["/bin/zsh", "-l"]' ]] || fail "B4: a command without a program was written: $(cat "$tmp/b4-empty-program.txt")"
  [[ $(cat "$tmp/b4-removed-arg.txt") == 'command = ["/bin/zsh"]' ]] || fail "B4: Remove of the argument: $(cat "$tmp/b4-removed-arg.txt")"
  [[ $(cat "$tmp/b4-removed-all.txt") == '(none)' ]] || fail "B4: Remove of the last item left the key: $(cat "$tmp/b4-removed-all.txt")"
  [[ $(cat "$tmp/b4-space.txt") == 'command = ["echo hi"]' ]] || fail "B4: an item with a space: $(cat "$tmp/b4-space.txt")"
  echo "checks: command list rows ok (B3, B4)"
}

# While arguments exist, the program row cannot be removed (its Remove button is off).
b4() { axs | sed -n 1,2p > "$tmp/b4-buttons.txt"; }
check round2 program-row-remove-off
check_program_row_remove_off() {
  printf '[terminal]\ncommand = ["/bin/zsh", "-l"]\n' > "$KUKKA_CONFIG"
  drive b4
  settings_run terminal
  grep -q 'AXButton | 0 |  |  | enabled false' "$tmp/b4-buttons.txt" || fail "B4: Remove of the program is on while arguments exist: $(cat "$tmp/b4-buttons.txt")"
  echo "checks: the program row keeps its Remove off ok (B4)"
}

# --- Font > Fallback families (B5) ------------------------------------------------------
b5() {
  ui press 0; settle; ui type 0 Menlo; settle        # Add Family
  cfg fallback > "$tmp/b5-one.txt"
  ui press 1; settle; ui type 1 Monaco; settle
  cfg fallback > "$tmp/b5-two.txt"
}
check round2 fallback-families
check_fallback_families() {
  : > "$KUKKA_CONFIG"
  drive b5
  settings_run font
  [[ $(cat "$tmp/b5-one.txt") == 'fallback = ["Menlo"]' ]] || fail "B5: one family: $(cat "$tmp/b5-one.txt")"
  [[ $(cat "$tmp/b5-two.txt") == 'fallback = ["Menlo", "Monaco"]' ]] || fail "B5: two families: $(cat "$tmp/b5-two.txt")"
  echo "checks: fallback families ok (B5)"
}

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
check round2 profiles-tab
check_profiles_tab() {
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
}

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
check round2 profile-fields
check_profile_fields() {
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
  grep -q 'uses the general setting' "$tmp/q-texts.txt" && grep -q 'A terminal switches to this profile' "$tmp/q-texts.txt" \
    || fail "B10: the text at the bottom: $(tail -3 "$tmp/q-texts.txt")"
  echo "checks: profile fields, command list and Reset ok (B9, B10)"
}

# --- Manage Profiles... (B11, B15) ------------------------------------------------------
check round2 manage-profiles
check_manage_profiles() {
  printf '[profiles.home]\n\n[profiles.work]\n' > "$KUKKA_CONFIG"
  drive ui press 0                       # General > Default profile: Manage Profiles…
  settings_run general
  grep -q '^profiles: home, work' "$tmp/last-options.txt" || fail "B11: Manage Profiles… of General did not select the Profiles tab: $(head -3 "$tmp/last-options.txt")"
  drive ui press 3                       # Hotkey Window > Profile: Manage Profiles… (after the recorder and the stepper)
  settings_run hotkey
  grep -q '^profiles: home, work' "$tmp/last-options.txt" || fail "B11: Manage Profiles… of Hotkey Window did not select the Profiles tab: $(head -3 "$tmp/last-options.txt")"
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:terminal
wait:0.5
menuitem:Shell>New Tab with Profile>Manage Profiles…
wait:0.8
options:$tmp/m-menu.txt
quit
STEPS
  grep -q '^profiles: home, work' "$tmp/m-menu.txt" || fail "B15: the Shell menu's Manage Profiles… did not open the Profiles tab: $(head -3 "$tmp/m-menu.txt")"
  echo "checks: Manage Profiles… ok (B11, B15)"
}

# --- Issue 12: the colour override sections are no page; the file's colours have Remove -------
c12() {
  texts > "$tmp/c-texts.txt"
  ui press 0; settle                       # Remove the first colour that the file sets
  cp "$KUKKA_CONFIG" "$tmp/c-removed.toml"
}
c12p() { texts > "$tmp/cp-texts.txt"; }
check round2 color-overrides
check_color_overrides() {
  printf '[colors]\nbackground = "#101820"\n\n[dark_colors]\nforeground = "#ffeedd"\n\n[profiles.work]\n\n[profiles.work.colors]\ncursor = "#ff0000"\n' > "$KUKKA_CONFIG"
  drive c12
  settings_run theme
  grep -q '^tabs:.*\(Colors\|Dark Colors\|Light Colors\)' "$tmp/last-options.txt" && fail "I12: a colour override section is a tab: $(head -2 "$tmp/last-options.txt")"
  grep -qF 'Colors: Background' "$tmp/c-texts.txt" || fail "I12: no list of the colours that the file sets: $(cat "$tmp/c-texts.txt")"
  grep -qF 'Dark Colors: Foreground' "$tmp/c-texts.txt" || fail "I12: the dark colour is not listed: $(cat "$tmp/c-texts.txt")"
  grep -q '^background' "$tmp/c-removed.toml" && fail "I12: Remove left colors.background: $(cat "$tmp/c-removed.toml")"
  grep -q '^foreground = "#ffeedd"' "$tmp/c-removed.toml" || fail "I12: Remove took another colour: $(cat "$tmp/c-removed.toml")"
  drive c12p
  settings_run profiles
  grep -qF 'These colors replace the colors of the color schemes' "$tmp/cp-texts.txt" || fail "I12: the Profiles tab does not list the colour of the profile: $(cat "$tmp/cp-texts.txt")"
  echo "checks: colour overrides are no page, the file's colours have Remove ok (issue 12)"
}

# --- A12, A7: the hotkey animation help and the repeat mark switch -------------------------
b12() {
  texts > "$tmp/h-texts.txt"
  ui type 2 0; settle                      # Animation (ms) = 0 (after the height and width fields)
  cfg animation_ms > "$tmp/h-animation.txt"
}
check round2 hotkey-animation
check_hotkey_animation() {
  : > "$KUKKA_CONFIG"
  drive b12
  settings_run hotkey
  grep -qF 'Slide animation length in milliseconds; 0 turns it off: it shows and hides at once.' "$tmp/h-texts.txt" \
    || fail "A12: the help of the animation: $(grep -i animation "$tmp/h-texts.txt")"
  [[ $(cat "$tmp/h-animation.txt") == 'animation_ms = 0' ]] || fail "A12: animation_ms: $(cat "$tmp/h-animation.txt")"
  echo "checks: animation help ok (A12)"
}
# ADR 0001: the number fields of height and width write a percentage as a string when the
# row shows a share (the default at the top: 40 % high, 100 % wide).
bh() {
  ui type 0 30; settle; cfg height > "$tmp/h-height.txt"
  ui type 1 80; settle; cfg width > "$tmp/h-width.txt"
}
check round2 hotkey-percent
check_hotkey_percent() {
  : > "$KUKKA_CONFIG"
  drive bh
  settings_run hotkey
  [[ $(cat "$tmp/h-height.txt") == 'height = "30%"' ]] || fail "hotkey height row: $(cat "$tmp/h-height.txt")"
  [[ $(cat "$tmp/h-width.txt") == 'width = "80%"' ]] || fail "hotkey width row: $(cat "$tmp/h-width.txt")"
  echo "checks: hotkey height and width rows write a percentage (ADR 0001)"
}
b7() { ui toggle 3; settle; cfg timestamp_repeat_mark > "$tmp/mark.txt"; }
check round2 repeat-mark
check_repeat_mark() {
  : > "$KUKKA_CONFIG"
  drive b7
  settings_run terminal
  [[ $(cat "$tmp/mark.txt") == 'timestamp_repeat_mark = false' ]] || fail "A7: the repeat mark switch: $(cat "$tmp/mark.txt")"
  echo "checks: repeat mark switch ok (A7)"
}

# --- B14: the profile items open a tab after the focused pane, or a window ---------------
check round2 profile-items
check_profile_items() {
  printf '[profiles.work]\nbadge = "WORK"\n' > "$KUKKA_CONFIG"
  export KUKKA_STATE_DIR=$tmp/state-profile-items
  "$here/smoke.sh" - <<STEPS
until:prompt
openprofile:new_tab:work
until:tabs:2
layout:$tmp/pi-tab.txt
openprofile:new_window:work
until:windows:2
layout:$tmp/pi-window.txt
quit
STEPS
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/pi-tab.txt" && [[ $(layout_windows "$tmp/pi-tab.txt") == 1 ]] \
    || fail "B14: the profile item did not open a tab in the window of the pane: $(cat "$tmp/pi-tab.txt")"
  [[ $(layout_windows "$tmp/pi-window.txt") == 2 ]] || fail "B14: the profile item did not open a window: $(cat "$tmp/pi-window.txt")"
  echo "checks: profile items open a tab and a window ok (B14)"
}

# --- B16: the frame of the hotkey window is a share of the visible frame ------------------
check round2 hotkey-frame
check_hotkey_frame() {
  export KUKKA_STATE_DIR=$tmp/state-hotkey-frame
  printf '[hotkey]\nanimation_ms = 0\n' > "$KUKKA_CONFIG"
  "$here/smoke.sh" - <<STEPS
until:prompt
hotkey
wait:0.5
windowinfo:$tmp/hf-top.txt
setconfig:hotkey.position="bottom"
hotkey
wait:0.5
windowinfo:$tmp/hf-bottom.txt
setconfig:hotkey.position="center"
hotkey
wait:0.5
windowinfo:$tmp/hf-center.txt
quit
STEPS
  read -r fx fy fw fh vx vy vw vh < <(frames "$tmp/hf-top.txt")
  want_h=$(awk -v v="$vh" 'BEGIN { printf "%d", int(v * 0.4 + 0.5) }')
  { num_eq "$fh" "$want_h" && num_eq "$fw" "$vw" && num_eq "$fx" "$vx"; } || fail "B16: top frame $fx,$fy ${fw}x$fh, visible $vx,$vy ${vw}x$vh"
  num_eq "$(awk -v y="$fy" -v h="$fh" 'BEGIN { print y + h }')" "$(awk -v y="$vy" -v h="$vh" 'BEGIN { print y + h }')" \
    || fail "B16: the top edge is not the top of the visible frame: $fx,$fy ${fw}x$fh, visible $vx,$vy ${vw}x$vh"
  echo "checks: B16 hotkey frame at the top, size 40 %: panel $fx,$fy ${fw}x$fh in the visible frame $vx,$vy ${vw}x$vh"
  echo "checks: B16 bottom: $(frames "$tmp/hf-bottom.txt"); center: $(frames "$tmp/hf-center.txt")"
}

# --- A1, A2: a command that ends at once: the notice, the login shell, in a new tab too ----
check round2 command-ends-new-tab
check_command_ends_new_tab() {
  printf '[terminal]\ncommand = ["/bin/sh", "echo toinen"]\n' > "$KUKKA_CONFIG"
  export KUKKA_STATE_DIR=$tmp/state-quick
  "$here/smoke.sh" - <<STEPS
until:text:This pane runs your login shell instead.
ax:$tmp/qe-1.txt
core:new_tab
until:panes:2
until:text:This pane runs your login shell instead.
type:echo "sum:\$((40+2))"
enter
until:text:sum:42
ax:$tmp/qe-2.txt
layout:$tmp/qe-layout.txt
quit
STEPS
  for n in 1 2; do
    sed -n '/^value:/,$p' "$tmp/qe-$n.txt" | grep -qF '[kukka] /bin/sh "echo toinen" ended right after it started (exit status 127).' \
      || fail "A$n: no notice in the pane: $(sed -n '/^value:/,$p' "$tmp/qe-$n.txt" | head -8 | tr '\n' '|')"
    sed -n '/^value:/,$p' "$tmp/qe-$n.txt" | grep -qF 'This pane runs your login shell instead.' || fail "A$n: no login shell line"
  done
  sed -n '/^value:/,$p' "$tmp/qe-2.txt" | grep -q 'sum:42' || fail "A2: the new tab's shell did not take the keys: $(sed -n '/^value:/,$p' "$tmp/qe-2.txt" | tr '\n' '|')"
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/qe-layout.txt" || fail "A2: no second tab: $(cat "$tmp/qe-layout.txt")"
  echo "checks: command that ends at once, in a window and in a new tab ok (A1, A2)"
}

# --- A3: a program that ends later closes its pane; with close_on_exit = false it stays ---
# `sleep 4` is the time under test: longer than the 3 s of a program that ends at once.
check round2 close-on-exit
check_close_on_exit() {
  : > "$KUKKA_CONFIG"
  export KUKKA_STATE_DIR=$tmp/state-later
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_tab
until:panes:2
type:sleep 4; exit
enter
until:tabs:1
layout:$tmp/later-closed.txt
quit
STEPS
  grep -q 'core tabs \[[0-9]*\]' "$tmp/later-closed.txt" || fail "A3: the pane of a program that ended after 4 s did not close: $(cat "$tmp/later-closed.txt")"
  printf '[terminal]\nclose_on_exit = false\n' > "$KUKKA_CONFIG"
  export KUKKA_STATE_DIR=$tmp/state-later2
  # wait:2: until the shell runs again; its prompt looks like the one before.
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_tab
until:panes:2
type:sleep 4; exit
enter
until:text:Press Enter to start it again
layout:$tmp/later-stays.txt
ax:$tmp/later-ax.txt
enter
wait:2
type:clear; echo "again:\$((1+1))"
enter
until:text:again:2
ax:$tmp/later-restarted.txt
type:sleep 4; exit
enter
until:text:Press Enter to start it again
ctrl:d
until:tabs:1
layout:$tmp/later-ctrld.txt
quit
STEPS
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/later-stays.txt" || fail "A3: the pane closed with close_on_exit = false: $(cat "$tmp/later-stays.txt")"
  echo "A3 notice: $(sed -n '/^value:/,$p' "$tmp/later-ax.txt" | grep -v '^$' | tail -3 | tr '\n' '|')"
  sed -n '/^value:/,$p' "$tmp/later-restarted.txt" | grep -q 'again:2' || fail "A3: Enter did not start the program again: $(sed -n '/^value:/,$p' "$tmp/later-restarted.txt" | tr '\n' '|')"
  grep -q 'core tabs \[[0-9]*\]' "$tmp/later-ctrld.txt" || fail "A3: Ctrl+D did not close the pane: $(cat "$tmp/later-ctrld.txt")"
  echo "checks: close_on_exit: a later end closes, false keeps; Enter restarts, Ctrl+D closes ok (A3)"
}

# --- A4: quit asks once and names sleep; the windows come back with their tabs -----------
check round2 quit-restore
check_quit_restore() {
  : > "$KUKKA_CONFIG"
  export KUKKA_STATE_DIR=$tmp/state-restore
  "$here/smoke.sh" - <<STEPS 2> "$tmp/restore-err.txt"
until:prompt
type:sleep 600
enter
core:new_tab
until:panes:2
core:new_window
until:panes:3
windowinfo:$tmp/restore-before.txt
layout:$tmp/restore-layout-before.txt
quit
STEPS
  "$here/smoke.sh" - <<STEPS
until:prompt
until:windows:2
windowinfo:$tmp/restore-after.txt
layout:$tmp/restore-layout-after.txt
quit
STEPS
  grep -q 'Quit Kukka?.*sleep' "$tmp/restore-err.txt" || fail "A4: Quit did not ask with sleep: $(grep -i 'confirm' "$tmp/restore-err.txt")"
  [[ $(grep -c 'Quit Kukka?' "$tmp/restore-err.txt") == 1 ]] || fail "A4: Quit asked more than once: $(grep -i 'confirm' "$tmp/restore-err.txt")"
  [[ $(layout_windows "$tmp/restore-layout-after.txt") == 2 ]] || fail "A4: the windows did not come back: $(cat "$tmp/restore-layout-after.txt")"
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/restore-layout-after.txt" || fail "A4: the tabs did not come back: $(cat "$tmp/restore-layout-after.txt")"
  [[ $(grep -o 'NSWindow frame ([^)]*)' "$tmp/restore-before.txt" | sort) == $(grep -o 'NSWindow frame ([^)]*)' "$tmp/restore-after.txt" | sort) ]] \
    || fail "A4: the windows did not come back at their frames: $(cat "$tmp/restore-before.txt" "$tmp/restore-after.txt")"
  echo "checks: quit question and restore of two windows with tabs ok (A4)"
}

# --- A5: the size of a new window, with and without the timestamp column -----------------
check round2 new-window-size
check_new_window_size() {
  : > "$KUKKA_CONFIG"
  export KUKKA_STATE_DIR=$tmp/state-size
  "$here/smoke.sh" - <<STEPS
until:prompt
$(size_steps "$tmp/size-plain.txt")
core:new_window
until:panes:2
$(size_steps "$tmp/size-new.txt")
windowinfo:$tmp/size-frames-plain.txt
setconfig:terminal.timestamps=true
wait:1
core:new_window
until:panes:3
$(size_steps "$tmp/size-times.txt")
windowinfo:$tmp/size-frames-times.txt
setconfig:terminal.timestamps=false
wait:0.5
core:toggle_timestamps
wait:0.5
core:new_window
until:panes:4
$(size_steps "$tmp/size-after-toggle.txt")
windowinfo:$tmp/size-frames-toggle.txt
quit
STEPS
  [[ $(dims "$tmp/size-plain.txt") == '100 30 ' ]] || fail "A5: a window: $(dims "$tmp/size-plain.txt")"
  [[ $(dims "$tmp/size-new.txt") == '100 30 ' ]] || fail "A5: Cmd+N: $(dims "$tmp/size-new.txt")"
  [[ $(dims "$tmp/size-times.txt") == '90 30 ' ]] || fail "A5: a window with timestamps: $(dims "$tmp/size-times.txt")"
  widths() { grep -o 'NSWindow frame ([^)]*)' "$1" | sed -E 's/.*, ([0-9.]+), ([0-9.]+)\)/\1x\2/' | sort -u | tr '\n' ' '; }
  [[ $(widths "$tmp/size-frames-times.txt") == "$(widths "$tmp/size-frames-plain.txt")" ]] \
    || fail "A5: the window with timestamps differs in size: $(widths "$tmp/size-frames-plain.txt") / $(widths "$tmp/size-frames-times.txt")"
  [[ $(dims "$tmp/size-after-toggle.txt") == '100 30 ' ]] || fail "A5: a window opened from a pane with times: $(dims "$tmp/size-after-toggle.txt")"
  [[ $(widths "$tmp/size-frames-toggle.txt") == "$(widths "$tmp/size-frames-plain.txt")" ]] \
    || fail "A5: a window opened from a pane with times has another size: $(widths "$tmp/size-frames-plain.txt") / $(widths "$tmp/size-frames-toggle.txt")"
  echo "checks: the size of a new window, with and without timestamps ok (A5)"
}

# --- ADR 0001: height and width of the hotkey window (rows, columns, shares) ---------------
check round2 hotkey-size
check_hotkey_size() {
  export KUKKA_STATE_DIR=$tmp/state-hotkey-size
  printf '[hotkey]\nanimation_ms = 0\nheight = 20\nwidth = 100\n' > "$KUKKA_CONFIG"
  "$here/smoke.sh" - <<STEPS
until:prompt
hotkey
until:panes:2
target:hotkey
$(size_steps "$tmp/hs-count.txt")
windowinfo:$tmp/hs-count-frames.txt
core:increase_font_size
wait:1
windowinfo:$tmp/hs-zoom-frames.txt
setconfig:hotkey.height="50%"
setconfig:hotkey.width="50%"
wait:1
windowinfo:$tmp/hs-percent-frames.txt
setconfig:terminal.timestamps=true
setconfig:hotkey.width=100
setconfig:hotkey.height=20
wait:1
$(size_steps "$tmp/hs-times.txt")
quit
STEPS
  [[ $(dims "$tmp/hs-count.txt") == '100 20 ' ]] || fail "hotkey size: 20 rows, 100 columns: tput says $(dims "$tmp/hs-count.txt")"
  [[ $(dims "$tmp/hs-times.txt") == '90 20 ' ]] || fail "hotkey size: timestamps take 10 columns: tput says $(dims "$tmp/hs-times.txt")"
  read -r cx cy cw ch _ < <(frames "$tmp/hs-count-frames.txt")
  read -r zx zy zw zh _ < <(frames "$tmp/hs-zoom-frames.txt")
  read -r px py pw ph pvx pvy pvw pvh < <(frames "$tmp/hs-percent-frames.txt")
  { awk -v a="$zw" -v b="$cw" 'BEGIN { exit !(a > b) }' && awk -v a="$zh" -v b="$ch" 'BEGIN { exit !(a > b) }'; } \
    || fail "hotkey size: a zoom did not make the panel larger: $cw x $ch, then $zw x $zh"
  { awk -v a="$pw" -v b="$pvw" 'BEGIN { exit !(a - b / 2 < 1 && b / 2 - a < 1) }' && awk -v a="$ph" -v b="$pvh" 'BEGIN { exit !(a - b / 2 < 1 && b / 2 - a < 1) }'; } \
    || fail "hotkey size: 50 % of the visible frame: panel ${pw}x$ph, visible ${pvw}x$pvh"
  echo "checks: hotkey size 20 rows x 100 columns: tput $(dims "$tmp/hs-count.txt")(panel ${cw}x$ch), zoom ${zw}x$zh, 50 %: ${pw}x$ph of ${pvw}x$pvh, timestamps: tput $(dims "$tmp/hs-times.txt")"
}

# --- A11: the command palette opens a profile ----------------------------------------------
check round2 palette-profile
check_palette_profile() {
  printf '[profiles.work]\nbadge = "WORK"\n' > "$KUKKA_CONFIG"
  export KUKKA_STATE_DIR=$tmp/state-palette
  "$here/smoke.sh" - <<STEPS
until:prompt
palette:work
wait:0.5
paletterun
until:tabs:2
layout:$tmp/palette-layout.txt
quit
STEPS
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/palette-layout.txt" || fail "A11: the palette did not open a tab with the profile: $(cat "$tmp/palette-layout.txt")"
  echo "checks: the palette opens a tab with a profile ok (A11)"
}
