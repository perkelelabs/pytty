# Checks of the settings round 2 (issue 8): the list rows, the Profiles tab and its sheets, the
# profile menus, the hotkey window frame, the timestamp column and the session. Sourced by
# checks.sh, which runs them after its own (group round2: `apps/macos/scripts/vm.sh checks
# round2`). The Settings controls are SwiftUI views that only the accessibility tree reaches:
# ui-ax.swift presses and types in them while the app waits for the driver (`mark:` /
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
  ui press 0  # Add Path to Command
  ui type 0 /bin/zsh
  cfg command > "$tmp/b3-path.txt"
  ui press 1  # Add Argument
  ui type 1 -l
  cfg command > "$tmp/b3-arg.txt"
  ui type 0 ""  # no program, arguments left: nothing is written
  cfg command > "$tmp/b4-empty-program.txt"
  ui type 0 "/bin/zsh"
  ui press 1  # Remove the argument
  cfg command > "$tmp/b4-removed-arg.txt"
  ui press 0  # Remove the program: the key goes
  cfg command > "$tmp/b4-removed-all.txt"
  ui press 0  # Add Path to Command
  ui type 0 "echo hi"  # an item with a space stays one item
  cfg command > "$tmp/b4-space.txt"
}
check round2 command-rows
check_command_rows() {
  : > "$PYTTY_CONFIG"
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
  printf '[terminal]\ncommand = ["/bin/zsh", "-l"]\n' > "$PYTTY_CONFIG"
  drive b4
  settings_run terminal
  grep -q 'AXButton | 0 |  |  | enabled false' "$tmp/b4-buttons.txt" || fail "B4: Remove of the program is on while arguments exist: $(cat "$tmp/b4-buttons.txt")"
  echo "checks: the program row keeps its Remove off ok (B4)"
}

# --- Font > Fallback families (B5) ------------------------------------------------------
b5() {
  ui press 0; ui type 0 Menlo  # Add Family
  cfg fallback > "$tmp/b5-one.txt"
  ui press 1; ui type 1 Monaco
  cfg fallback > "$tmp/b5-two.txt"
}
check round2 fallback-families
check_fallback_families() {
  : > "$PYTTY_CONFIG"
  drive b5
  settings_run appearance
  [[ $(cat "$tmp/b5-one.txt") == 'fallback = ["Menlo"]' ]] || fail "B5: one family: $(cat "$tmp/b5-one.txt")"
  [[ $(cat "$tmp/b5-two.txt") == 'fallback = ["Menlo", "Monaco"]' ]] || fail "B5: two families: $(cat "$tmp/b5-two.txt")"
  echo "checks: fallback families ok (B5)"
}

# --- The Profiles tab (B7, B8, B9, B10) -------------------------------------------------
has_profile() { grep -qxF "[profiles.$1]" "$2" || grep -qxF "[profiles.\"$1\"]" "$2"; }
b8() {
  texts > "$tmp/p-empty.txt"
  ui press 0  # New Profile...
  ui set 0 ""; texts > "$tmp/p-new-empty.txt"
  ui set 0 "work"; ui press 1  # Create
  cp "$PYTTY_CONFIG" "$tmp/p-created.toml"
  ui press 0  # New Profile... with the name of another profile
  ui set 0 "WORK"; texts > "$tmp/p-new-same.txt"
  ui press 0  # Cancel
  ui press 1  # Rename...
  ui set 0 "office"; ui press 1
  cp "$PYTTY_CONFIG" "$tmp/p-renamed.toml"
  ui press 2  # Duplicate...
  ui set 0 "home"; ui press 1
  cp "$PYTTY_CONFIG" "$tmp/p-duplicated.toml"
  printf 'default_profile = "home"\n' | cat - "$PYTTY_CONFIG" > "$tmp/p-with-default.toml"
  cp "$tmp/p-with-default.toml" "$PYTTY_CONFIG"
  # The app reloads a file it did not write, which nothing on the page shows: the question is
  # asked again (Cancel) until it has the core's text of the new default, 10 s at most.
  local try
  for try in $(seq 20); do
    ui press 4  # Delete... the selected profile (3 resets it)
    texts > "$tmp/p-delete.txt"
    { grep -q 'It is the default profile' "$tmp/p-delete.txt" || ((try == 20)); } && break
    ui press 0  # Cancel
    sleep 0.5
  done
  ui press 1  # Delete
  cp "$PYTTY_CONFIG" "$tmp/p-deleted.toml"
}
check round2 profiles-tab
check_profiles_tab() {
  : > "$PYTTY_CONFIG"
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
  ui press 5; ui type 0 /bin/zsh  # Command: Add Path to Command
  ui press 6; ui type 1 -l  # Add Argument
  cp "$PYTTY_CONFIG" "$tmp/q-command.toml"
  ui type 3 16  # Font size
  cp "$PYTTY_CONFIG" "$tmp/q-size.toml"
  ui items 2 > "$tmp/q-light.txt"; ui items 1 > "$tmp/q-dark.txt"
  texts > "$tmp/q-texts.txt"
  ui press 12; cp "$PYTTY_CONFIG" "$tmp/q-reset-size.toml"  # Reset of the font size
  ui press 8; cp "$PYTTY_CONFIG" "$tmp/q-reset-command.toml"  # Reset of the command
}
check round2 profile-fields
check_profile_fields() {
  printf '[profiles.office]\n' > "$PYTTY_CONFIG"
  drive b9
  settings_run profiles
  grep -qx 'command = \["/bin/zsh", "-l"\]' "$tmp/q-command.toml" || fail "B10: the command of a profile: $(cat "$tmp/q-command.toml")"
  grep -qx 'font_size = 16.0' "$tmp/q-size.toml" || fail "B9: the font size of a profile: $(cat "$tmp/q-size.toml")"
  grep -q '^\[profiles.office\]' "$tmp/q-size.toml" || fail "B9: the table: $(cat "$tmp/q-size.toml")"
  grep -q font_size "$tmp/q-reset-size.toml" && fail "B9: Reset left font_size: $(cat "$tmp/q-reset-size.toml")"
  grep -q '^command' "$tmp/q-reset-size.toml" || fail "B9: Reset of the size removed the command: $(cat "$tmp/q-reset-size.toml")"
  grep -q '^command' "$tmp/q-reset-command.toml" && fail "B10: Reset left command: $(cat "$tmp/q-reset-command.toml")"
  grep -q 'PyTTY Light' "$tmp/q-light.txt" && grep -q 'Catppuccin Latte' "$tmp/q-light.txt" || fail "B9: light schemes: $(cat "$tmp/q-light.txt")"
  # Each picker lists every scheme.
  grep -q 'Dracula' "$tmp/q-light.txt" && grep -q 'Catppuccin Latte' "$tmp/q-dark.txt" \
    || fail "B9: a scheme picker does not list every scheme: $(cat "$tmp/q-light.txt" "$tmp/q-dark.txt")"
  grep -q 'uses the general setting' "$tmp/q-texts.txt" && grep -q 'A terminal switches to this profile' "$tmp/q-texts.txt" \
    || fail "B10: the text at the bottom: $(tail -3 "$tmp/q-texts.txt")"
  echo "checks: profile fields, command list and Reset ok (B9, B10)"
}

# --- Manage Profiles... (B11, B15) ------------------------------------------------------
check round2 manage-profiles
check_manage_profiles() {
  printf '[profiles.home]\n\n[profiles.work]\n' > "$PYTTY_CONFIG"
  drive ui press 0                       # General > Default profile: Manage Profiles…
  settings_run general
  grep -q '^profiles: home, work' "$tmp/last-options.txt" || fail "B11: Manage Profiles… of General did not select the Profiles tab: $(head -3 "$tmp/last-options.txt")"
  drive ui press 8                       # Hotkey Window > Profile: Manage Profiles… (after the 2 recorders and 3 steppers)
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
  ui press 0  # Remove the first colour that the file sets
  cp "$PYTTY_CONFIG" "$tmp/c-removed.toml"
}
c12p() { texts > "$tmp/cp-texts.txt"; }
check round2 color-overrides
check_color_overrides() {
  printf '[colors]\nbackground = "#101820"\n\n[dark_colors]\nforeground = "#ffeedd"\n\n[profiles.work]\n\n[profiles.work.colors]\ncursor = "#ff0000"\n' > "$PYTTY_CONFIG"
  drive c12
  settings_run appearance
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
  ui type 4 0  # Animation (ms) = 0 (after 2 fields of the visor, the height and the width)
  cfg animation_ms > "$tmp/h-animation.txt"
}
check round2 hotkey-animation
check_hotkey_animation() {
  : > "$PYTTY_CONFIG"
  drive b12
  settings_run hotkey
  grep -qF 'Slide animation length in milliseconds; 0 turns it off: it shows and hides at once.' "$tmp/h-texts.txt" \
    || fail "A12: the help of the animation: $(grep -i animation "$tmp/h-texts.txt")"
  [[ $(cat "$tmp/h-animation.txt") == 'animation_ms = 0' ]] || fail "A12: animation_ms: $(cat "$tmp/h-animation.txt")"
  echo "checks: animation help ok (A12)"
}
# ADR 0001: the number fields of height and width write a percentage as a string when the
# row shows a share (the default: 80 % both ways, ADR 0025; typing it writes nothing).
bh() {
  ui type 2 30; cfg height > "$tmp/h-height.txt"
  ui type 3 60; cfg width > "$tmp/h-width.txt"
}
check round2 hotkey-percent
check_hotkey_percent() {
  : > "$PYTTY_CONFIG"
  drive bh
  settings_run hotkey
  [[ $(cat "$tmp/h-height.txt") == 'height = "30%"' ]] || fail "hotkey height row: $(cat "$tmp/h-height.txt")"
  [[ $(cat "$tmp/h-width.txt") == 'width = "60%"' ]] || fail "hotkey width row: $(cat "$tmp/h-width.txt")"
  echo "checks: hotkey height and width rows write a percentage (ADR 0001)"
}
b7() { ui toggle 3; cfg timestamp_repeat_mark > "$tmp/mark.txt"; }
check round2 repeat-mark
check_repeat_mark() {
  : > "$PYTTY_CONFIG"
  drive b7
  settings_run terminal
  [[ $(cat "$tmp/mark.txt") == 'timestamp_repeat_mark = false' ]] || fail "A7: the repeat mark switch: $(cat "$tmp/mark.txt")"
  echo "checks: repeat mark switch ok (A7)"
}

# --- B14: the profile items open a tab after the focused pane, or a window ---------------
check round2 profile-items
check_profile_items() {
  printf '[profiles.work]\nbadge = "WORK"\n' > "$PYTTY_CONFIG"
  export PYTTY_STATE_DIR=$tmp/state-profile-items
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
# ADR 0025: 80 % both ways at the centre of its edge, rounded half up like the core.
check round2 hotkey-frame
check_hotkey_frame() {
  export PYTTY_STATE_DIR=$tmp/state-hotkey-frame
  printf '[hotkey]\nanimation_ms = 0\n' > "$PYTTY_CONFIG"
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
  read -r want_w want_h want_x < <(awk -v x="$vx" -v w="$vw" -v h="$vh" \
    'BEGIN { ww = int(w * 0.8 + 0.5); print ww, int(h * 0.8 + 0.5), x + int((w - ww) / 2 + 0.5) }')
  { num_eq "$fh" "$want_h" && num_eq "$fw" "$want_w" && num_eq "$fx" "$want_x"; } || fail "B16: top frame $fx,$fy ${fw}x$fh, visible $vx,$vy ${vw}x$vh"
  num_eq "$(awk -v y="$fy" -v h="$fh" 'BEGIN { print y + h }')" "$(awk -v y="$vy" -v h="$vh" 'BEGIN { print y + h }')" \
    || fail "B16: the top edge is not the top of the visible frame: $fx,$fy ${fw}x$fh, visible $vx,$vy ${vw}x$vh"
  echo "checks: B16 hotkey frame at the top, size 80 %: panel $fx,$fy ${fw}x$fh in the visible frame $vx,$vy ${vw}x$vh"
  echo "checks: B16 bottom: $(frames "$tmp/hf-bottom.txt"); center: $(frames "$tmp/hf-center.txt")"
}

# --- A1, A2: a command that ends at once: the notice, the login shell, in a new tab too ----
check round2 command-ends-new-tab
check_command_ends_new_tab() {
  printf '[terminal]\ncommand = ["/bin/sh", "echo toinen"]\n' > "$PYTTY_CONFIG"
  export PYTTY_STATE_DIR=$tmp/state-quick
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
    sed -n '/^value:/,$p' "$tmp/qe-$n.txt" | grep -qF '[pytty] /bin/sh "echo toinen" ended right after it started (exit status 127).' \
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
  : > "$PYTTY_CONFIG"
  export PYTTY_STATE_DIR=$tmp/state-later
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
  printf '[terminal]\nclose_on_exit = false\n' > "$PYTTY_CONFIG"
  export PYTTY_STATE_DIR=$tmp/state-later2
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_tab
until:panes:2
type:sleep 4; exit
enter
until:text:Press Ctrl+D to close this pane
layout:$tmp/later-stays.txt
ax:$tmp/later-ax.txt
enter
wait:1
ax:$tmp/later-enter.txt
ctrl:d
until:tabs:1
layout:$tmp/later-ctrld.txt
quit
STEPS
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/later-stays.txt" || fail "A3: the pane closed with close_on_exit = false: $(cat "$tmp/later-stays.txt")"
  echo "A3 notice: $(sed -n '/^value:/,$p' "$tmp/later-ax.txt" | grep -v '^$' | tail -3 | tr '\n' '|')"
  # A program that starts again would add its prompt below the notice.
  [ "$(sed -n '/^value:/,$p' "$tmp/later-enter.txt")" = "$(sed -n '/^value:/,$p' "$tmp/later-ax.txt")" ] || fail "A3: Enter changed the ended pane: $(sed -n '/^value:/,$p' "$tmp/later-enter.txt" | tr '\n' '|')"
  grep -q 'core tabs \[[0-9]*\]' "$tmp/later-ctrld.txt" || fail "A3: Ctrl+D did not close the pane: $(cat "$tmp/later-ctrld.txt")"
  echo "checks: close_on_exit: a later end closes, false keeps; Enter does nothing, Ctrl+D closes ok (A3)"
}

# --- A4: quit asks once and names sleep; the windows come back with their tabs -----------
check round2 quit-restore
check_quit_restore() {
  : > "$PYTTY_CONFIG"
  export PYTTY_STATE_DIR=$tmp/state-restore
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
  # The smoke run's quit is Quit and End Programs.
  grep -q 'Quit PyTTY and end programs?.*sleep' "$tmp/restore-err.txt" || fail "A4: Quit did not ask with sleep: $(grep -i 'confirm' "$tmp/restore-err.txt")"
  [[ $(grep -c 'Quit PyTTY' "$tmp/restore-err.txt") == 1 ]] || fail "A4: Quit asked more than once: $(grep -i 'confirm' "$tmp/restore-err.txt")"
  [[ $(layout_windows "$tmp/restore-layout-after.txt") == 2 ]] || fail "A4: the windows did not come back: $(cat "$tmp/restore-layout-after.txt")"
  grep -q 'core tabs \[[0-9]*, [0-9]*\]' "$tmp/restore-layout-after.txt" || fail "A4: the tabs did not come back: $(cat "$tmp/restore-layout-after.txt")"
  [[ $(grep -o 'NSWindow frame ([^)]*)' "$tmp/restore-before.txt" | sort) == $(grep -o 'NSWindow frame ([^)]*)' "$tmp/restore-after.txt" | sort) ]] \
    || fail "A4: the windows did not come back at their frames: $(cat "$tmp/restore-before.txt" "$tmp/restore-after.txt")"
  echo "checks: quit question and restore of two windows with tabs ok (A4)"
}

# --- A5: the size of a new window, with and without the timestamp column -----------------
check round2 new-window-size
check_new_window_size() {
  : > "$PYTTY_CONFIG"
  export PYTTY_STATE_DIR=$tmp/state-size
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
  export PYTTY_STATE_DIR=$tmp/state-hotkey-size
  printf '[hotkey]\nanimation_ms = 0\nheight = 20\nwidth = 100\n' > "$PYTTY_CONFIG"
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
  printf '[profiles.work]\nbadge = "WORK"\n' > "$PYTTY_CONFIG"
  export PYTTY_STATE_DIR=$tmp/state-palette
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

# --- Relaunch to Update (issue 43): update banner, menu item, detached waiter, daemon
# self-exec, surviving programs, restored frame (with restore.enabled = false), and decline ---
check round2 relaunch-update
check_relaunch_update() {
  keyboard_vm relaunch-update || return 0
  local src=${PYTTY_APP:-$(cd "$here/../../.." && pwd)/target/macos/app/debug/PyTTY.app}
  local ru=$tmp/ru state=$tmp/ru-state
  rm -rf "$ru" "$state"
  mkdir -p "$ru/install" "$ru/staging" "$ru/staging2" "$state"
  cp -R "$src" "$ru/install/PyTTY.app"
  cp -R "$src" "$ru/staging/PyTTY.app"
  cp -R "$src" "$ru/staging2/PyTTY.app"
  printf 'version = "99.0.0"\ndescribe = "v99.0.0-0-g0123456789"\nbuild = "beefcafe"\n' \
    > "$ru/staging/PyTTY.app/Contents/Resources/build-info"
  printf 'version = "100.0.0"\ndescribe = "v100.0.0-0-g0123456789"\nbuild = "cafebabe"\n' \
    > "$ru/staging2/PyTTY.app/Contents/Resources/build-info"
  printf '[restore]\nenabled = true\nprocesses = true\n' > "$PYTTY_CONFIG"

  # Background driver waits for the pane to signal do-swap, captures pytty-ptyd's PID,
  # and atomically replaces Build A with Build B (as install.sh does).
  (
    set +e
    for _ in $(seq 200); do [[ -f "$ru/do-swap" ]] && break; sleep 0.1; done
    [[ -f "$ru/do-swap" ]] || exit 0
    ps -eo pid=,args= | awk -v s="$state/pytty/ptyd-v1.sock" \
      'index($0, "pytty-ptyd") && index($0, s) { print $1; exit }' > "$ru/ptyd-before.pid"
    mv "$ru/install/PyTTY.app" "$ru/install/PyTTY.app.old"
    mv "$ru/staging/PyTTY.app" "$ru/install/PyTTY.app"
    touch "$ru/swapped"
  ) &
  local driver=$!

  local post_script
  post_script=$(cat <<POST
until:prompt
wait:0.5
spaceinfo:$ru/after-space.txt
updatebanner:$ru/after-banner.txt
type:ps -p \$(cat '$ru/sleep.pid') -o pid= > '$ru/sleep-alive.txt'; lsof -Fn -p \$(cat '$ru/ptyd-before.pid') > '$ru/ptyd-lsof.txt'; ps -eo pid=,args= | awk -v s='$state/pytty/ptyd-v1.sock' 'index(\$0, "pytty-ptyd") && index(\$0, s) { print \$1; exit }' > '$ru/ptyd-after.pid'; echo verify-""done
enter
until:text:verify-done
quit
POST
)

  local status=0
  PYTTY_APP="$ru/install/PyTTY.app" \
  PYTTY_SMOKE_KEYBOARD=1 \
  PYTTY_STATE_DIR="$state" \
  PYTTY_RELAUNCH_DEBUG_SCRIPT="$post_script" \
  "$here/smoke.sh" - <<STEPS || status=$?
until:prompt
until:key:TerminalWindow
setframe:210,160,720,430
wait:0.3
type:sleep 300 & echo \$! > '$ru/sleep.pid'; echo sleep-""ready
enter
until:text:sleep-ready
spaceinfo:$ru/before-space.txt
menu:$ru/before-menu.txt
type:touch '$ru/do-swap'; until [ -f '$ru/swapped' ]; do sleep 0.1; done; echo swap-""done
enter
until:text:swap-done
updatecheck
until:updatebanner
updatebanner:$ru/banner.txt
menu:$ru/after-menu.txt
updatebannerrelaunch
STEPS
  wait "$driver" || true
  [[ $status -eq 0 ]] || fail "relaunch-update: Build A exited with $status"

  # Wait for the relaunched Build B to finish its verification script and exit.
  for _ in $(seq 250); do
    [[ -f "$ru/ptyd-after.pid" ]] && ! pgrep -x PyTTY >/dev/null 2>&1 && break
    sleep 0.1
  done

  ! grep -q 'Relaunch to Update' "$ru/before-menu.txt" \
    || fail "relaunch-update: Relaunch to Update shown before update"
  grep -q 'Relaunch to Update' "$ru/after-menu.txt" \
    || fail "relaunch-update: Relaunch to Update missing from menu after update"
  grep -q 'New version v99.0.0 is installed. Relaunch to update. Programs in the panes keep running.' "$ru/banner.txt" \
    && grep -q 'waits: true' "$ru/banner.txt" \
    && grep -q 'banners: \[true\]' "$ru/banner.txt" \
    || fail "relaunch-update: unexpected update banner: $(cat "$ru/banner.txt")"
  [[ -f "$ru/after-space.txt" ]] || fail "relaunch-update: relaunched Build B did not run"
  local before_pid after_pid sleep_pid sleep_alive ptyd_before ptyd_after
  before_pid=$(awk '/^pid / { print $2 }' "$ru/before-space.txt")
  after_pid=$(awk '/^pid / { print $2 }' "$ru/after-space.txt")
  [[ -n $before_pid && -n $after_pid && $before_pid != "$after_pid" ]] \
    || fail "relaunch-update: expected new app pid ($before_pid -> $after_pid)"
  grep -q 'restarted true' "$ru/after-space.txt" \
    || fail "relaunch-update: restarted was not true: $(cat "$ru/after-space.txt")"
  grep -q 'frame (210.0, 160.0, 720.0, 430.0)' "$ru/after-space.txt" \
    || fail "relaunch-update: window frame not restored: $(cat "$ru/after-space.txt")"
  sleep_pid=$(tr -d ' \n' < "$ru/sleep.pid")
  sleep_alive=$(tr -d ' \n' < "$ru/sleep-alive.txt")
  [[ -n $sleep_pid && $sleep_pid == "$sleep_alive" ]] \
    || fail "relaunch-update: sleep pid $sleep_pid did not survive relaunch ($sleep_alive)"
  ptyd_before=$(tr -d ' \n' < "$ru/ptyd-before.pid")
  ptyd_after=$(tr -d ' \n' < "$ru/ptyd-after.pid")
  [[ -n $ptyd_before && $ptyd_before == "$ptyd_after" ]] \
    || fail "relaunch-update: pytty-ptyd pid changed ($ptyd_before -> $ptyd_after)"
  grep -q 'install/PyTTY.app/Contents/Helpers/pytty-ptyd' "$ru/ptyd-lsof.txt" \
    && ! grep -q 'PyTTY.app.old' "$ru/ptyd-lsof.txt" \
    || fail "relaunch-update: pytty-ptyd did not self-exec to Build B: $(grep pytty-ptyd "$ru/ptyd-lsof.txt" || true)"
  grep -q 'notice: nil' "$ru/after-banner.txt" && grep -q 'waits: false' "$ru/after-banner.txt" \
    || fail "relaunch-update: Build B still showed an update banner: $(cat "$ru/after-banner.txt")"

  # Sub-test 2: Dismiss with "Do not show again for this version" hides the banner across
  # windows, writes update-declined, and keeps Relaunch to Update in the app menu.
  (
    set +e
    for _ in $(seq 200); do [[ -f "$ru/do-swap2" ]] && break; sleep 0.1; done
    [[ -f "$ru/do-swap2" ]] || exit 0
    mv "$ru/install/PyTTY.app" "$ru/install/PyTTY.app.old2"
    mv "$ru/staging2/PyTTY.app" "$ru/install/PyTTY.app"
    touch "$ru/swapped2"
  ) &
  local driver2=$!
  PYTTY_APP="$ru/install/PyTTY.app" \
  PYTTY_SMOKE_KEYBOARD=1 \
  PYTTY_STATE_DIR="$state" \
  "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
type:touch '$ru/do-swap2'; until [ -f '$ru/swapped2' ]; do sleep 0.1; done; echo swap2-""done
enter
until:text:swap2-done
updatecheck
until:updatebanner
updatebannerdecline
until:noupdatebanner
updatebanner:$ru/declined.txt
menu:$ru/declined-menu.txt
quit
STEPS
  wait "$driver2" || true
  grep -q 'notice: nil' "$ru/declined.txt" && grep -q 'waits: true' "$ru/declined.txt" \
    || fail "relaunch-update: decline did not hide banner while keeping waits: $(cat "$ru/declined.txt")"
  grep -q 'Relaunch to Update' "$ru/declined-menu.txt" \
    || fail "relaunch-update: Relaunch to Update disappeared from menu after decline"
  grep -qx '100.0.0' "$state/pytty/update-declined" \
    || fail "relaunch-update: update-declined missing 100.0.0: $(cat "$state/pytty/update-declined" 2>/dev/null || true)"
  rm -rf "$ru" "$state"
  echo "checks: relaunch to update ok (banner, menu, waiter, ptyd self-exec, sleep=$sleep_pid, ptyd=$ptyd_before, frame, decline)"
}
