# Checks of the key sequences and the prefix key (ADR 0029, ADR 0033; issue 51, part 2) and of
# Last Focused Pane (part 3), with the default prefix ctrl+f. Sourced by checks.sh (group keys:
# `apps/macos/scripts/vm.sh checks keys`). The keyboard checks are keyboard runs
# (KUKKA_SMOKE_KEYBOARD, only in the VM; smoke.sh activates the app): their keys go through
# NSApp.sendEvent to the key window (appkey:, apptype:, appdown:, apprepeat:, appup:), as the
# window server delivers them, past the key equivalents and the main menu. In each pane `cat -v`
# shows what reached the program.
# shellcheck shell=bash

# Whether this is the VM: keyboard runs happen only there.
keyboard_vm() {
  [[ $(sysctl -n kern.hv_vmm_present 2>/dev/null) == 1 ]] && return
  echo "checks: $1 skipped: keyboard runs happen only in the VM"
  return 1
}

# What `cat -v` (or `cat`) printed in an ax: dump: the lines after the line of the command, without the
# empty ones (the terminal echoes each typed line, then cat prints it again).
cat_out() { sed -n '/^value:/,$p' "$1" | awk 'f && NF { print } /% cat( -v)? *$/ { f = 1 }' | tr '\n' ' '; }

# The value of field $3 ("focus", "active") of window line $2 of layout block $1 of $tmp/ks.txt.
ks() { block "$tmp/ks.txt" "$1" | grep '^window ' | sed -n "${2}p" | sed -n "s/.* $3 \\([^ ]*\\).*/\\1/p"; }
# The panes on screen in layout block $1.
ks_panes() { block "$tmp/ks.txt" "$1" | grep -c '^  pane' || true; }
# The columns of the grid of pane $2 in layout block $1.
ks_cols() { block "$tmp/ks.txt" "$1" | awk -v p="$2" '$1 == p { for (i = 1; i < NF; i++) if ($i == "grid") { split($(i + 1), g, "x"); print g[1] } }'; }
ks_tabs() { block "$tmp/ks.txt" "$1" | grep '^window ' | sed -n "${2:-1}p" | sed -n 's/.*core tabs \[\([^]]*\)\].*/\1/p'; }

# Each key of the default prefix table runs its action, and no key reaches `cat -v`: Ctrl+F, F
# types ^F; Escape and a key with no sequence (1, the space keys without spaces, shift+n, shift+a
# with no agent) end the wait and send nothing; Cmd+T while the wait is on goes to the core
# (not to the menu bar), which ends the wait and opens no tab (ADR 0029). The window shows the
# first key, also with one tab, and VoiceOver hears it in words.
check keys key-sequences-keyboard
check_key_sequences_keyboard() {
  keyboard_vm key-sequences-keyboard || return 0
  : > "$KUKKA_CONFIG"
  rm -rf "$KUKKA_STATE_DIR" "$tmp/ks.txt"
  KUKKA_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
apptype:cat -v
appkey:enter
wait:0.3
appkey:ctrl+f
texts:$tmp/ks-indicator.txt
appkey:f
appkey:ctrl+f
appkey:escape
appkey:ctrl+f
appkey:1
apptype:A1
appkey:enter
until:text:A1
appkey:ctrl+f
appkey:v
until:panes:2
apptype:cat -v
appkey:enter
wait:0.3
appkey:ctrl+f
appkey:-
until:panes:3
apptype:cat -v
appkey:enter
wait:0.3
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:k
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:h
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:l
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:j
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:z
wait:0.3
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:z
wait:0.3
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:ctrl+f
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:ctrl+f
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:c
until:tabs:2
until:prompt
wait:0.5
appkey:ctrl+f
texts:$tmp/ks-indicator-tabs.txt
appkey:p
wait:0.5
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:n
wait:0.5
layout:$tmp/ks.txt
apptype:echo T2-
appkey:enter
until:text:T2-
ax:$tmp/ks-tab2.txt
appkey:ctrl+f
appkey:x
until:tabs:1
wait:0.5
layout:$tmp/ks.txt
appkey:ctrl+f
appkey:shift+a
appkey:ctrl+f
appkey:shift+n
appkey:ctrl+f
appkey:cmd+t
wait:0.5
layout:$tmp/ks.txt
apptype:M3
appkey:enter
until:text:M3
ax:$tmp/ks-pane3.txt
core:focus_pane:up
wait:0.3
apptype:M2
appkey:enter
until:text:M2
ax:$tmp/ks-pane2.txt
core:focus_pane:left
wait:0.3
apptype:M1
appkey:enter
until:text:M1
ax:$tmp/ks-pane1.txt
notifications:$tmp/ks-log.txt
quit
STEPS
  grep -qx 'text "⌃F …"' "$tmp/ks-indicator.txt" || fail "key sequences: no indicator with one tab: $(cat "$tmp/ks-indicator.txt")"
  grep -qx 'text "⌃F …"' "$tmp/ks-indicator-tabs.txt" || fail "key sequences: no indicator with two tabs: $(cat "$tmp/ks-indicator-tabs.txt")"
  grep -q 'sequence waits ⌃F in tab .*: Control F: press the second key, or Escape to cancel' "$tmp/ks-log.txt" \
    || fail "key sequences: no announcement in words: $(cat "$tmp/ks-log.txt")"
  [[ $(ks 1 1 focus) == pane3 && $(ks_panes 1) == 3 ]] || fail "key sequences: v and - did not split: $(block "$tmp/ks.txt" 1)"
  [[ $(ks 2 1 focus) == pane2 ]] || fail "key sequences: k did not go up: $(block "$tmp/ks.txt" 2)"
  [[ $(ks 3 1 focus) == pane1 ]] || fail "key sequences: h did not go left: $(block "$tmp/ks.txt" 3)"
  [[ $(ks 4 1 focus) == pane[23] ]] || fail "key sequences: l did not go right: $(block "$tmp/ks.txt" 4)"
  [[ $(ks 5 1 focus) == pane3 ]] || fail "key sequences: j did not go down: $(block "$tmp/ks.txt" 5)"
  # Zoomed, the other panes keep only their title bars.
  local zoomed unzoomed
  zoomed=$(ks_cols 6 pane3) unzoomed=$(ks_cols 7 pane3)
  ((zoomed > unzoomed && unzoomed == $(ks_cols 5 pane3))) \
    || fail "key sequences: z did not zoom and back: $(block "$tmp/ks.txt" 6) $(block "$tmp/ks.txt" 7)"
  [[ $(ks 8 1 focus) == pane[12] && $(ks 9 1 focus) == pane3 ]] \
    || fail "key sequences: ctrl+f two times did not go to the last pane and back: $(block "$tmp/ks.txt" 8) $(block "$tmp/ks.txt" 9)"
  [[ $(ks_tabs 10) == "1, 2" && $(ks 10 1 active) == 0 && $(ks 11 1 active) == 1 ]] \
    || fail "key sequences: c, p and n did not open a tab and go between the tabs: $(block "$tmp/ks.txt" 10) $(block "$tmp/ks.txt" 11)"
  grep -qE '% echo T2-$' "$tmp/ks-tab2.txt" || fail "key sequences: a key reached the shell of the new tab: $(cat "$tmp/ks-tab2.txt")"
  [[ $(ks_tabs 12) == 1 && $(ks 12 1 focus) == pane3 ]] || fail "key sequences: x did not close the pane: $(block "$tmp/ks.txt" 12)"
  [[ $(ks_tabs 13) == 1 ]] || fail "key sequences: cmd+t opened a tab while the wait was on: $(block "$tmp/ks.txt" 13)"
  local want
  for want in "1:^FA1 ^FA1 M1 M1 " "2:M2 M2 " "3:M3 M3 "; do
    [[ $(cat_out "$tmp/ks-pane${want%%:*}.txt") == "${want#*:}" ]] \
      || fail "key sequences: cat -v in pane${want%%:*} got '$(cat_out "$tmp/ks-pane${want%%:*}.txt")', not '${want#*:}'"
  done
  echo "checks: key sequences of the prefix table with the keyboard ok"
}

# Held keys: a held Ctrl+F (its repeats) does not run prefix+prefix; a held c opens one tab and
# its repeats reach neither shell; a held l repeats the move. Ends of the wait: a click in the
# pane, a click in the field of the find bar, another app that becomes active, and a paste (the
# Paste item; Cmd+V while the wait is on is a key that only ends it). In the find field Ctrl+F
# moves the cursor and starts no wait.
check keys key-sequences-held
check_key_sequences_held() {
  keyboard_vm key-sequences-held || return 0
  : > "$KUKKA_CONFIG"
  rm -rf "$KUKKA_STATE_DIR" "$tmp/ks.txt" "$tmp/kh-ready" "$tmp/kh-done"
  local app=${KUKKA_APP:-$(cd "$here/../../.." && pwd)/target/macos/app/debug/Kukka.app}
  # The driver: another app becomes active, then Kukka again (Cmd+Tab and back).
  (
    until [[ -e $tmp/kh-ready ]]; do sleep 0.1; done
    open -a Finder
    sleep 1
    open -a "$app"
    touch "$tmp/kh-done"
  ) &
  local driver=$! status
  KUKKA_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || { status=$?; kill "$driver" 2>/dev/null; exit "$status"; }
until:prompt
until:key:TerminalWindow
apptype:cat -v
appkey:enter
core:split:right
until:panes:2
apptype:cat -v
appkey:enter
wait:0.3
core:focus_pane:left
wait:0.3
appdown:ctrl+f
apprepeat:ctrl+f
apprepeat:ctrl+f
apprepeat:ctrl+f
appup:ctrl+f
wait:0.3
layout:$tmp/ks.txt
notifications:$tmp/kh-held-prefix.txt
appkey:escape
appkey:ctrl+f
appdown:c
until:tabs:2
wait:0.5
apprepeat:c
apprepeat:c
apprepeat:c
appup:c
wait:0.5
layout:$tmp/ks.txt
apptype:echo HC-
appkey:enter
until:text:HC-
ax:$tmp/kh-tab2.txt
core:close_pane
until:tabs:1
wait:0.5
core:split:right
until:panes:3
core:focus_pane:left
core:focus_pane:left
wait:0.3
layout:$tmp/ks.txt
appkey:ctrl+f
appdown:l
apprepeat:l
appup:l
wait:0.3
layout:$tmp/ks.txt
apptype:K0
appkey:enter
until:text:K0
ax:$tmp/kh-pane2.txt
core:focus_pane:left
core:focus_pane:left
wait:0.3
appkey:ctrl+f
click:1:0.5,0.5
apptype:K1
appkey:enter
until:text:K1
appkey:ctrl+f
mark:$tmp/kh-ready
waitfile:$tmp/kh-done
until:key:TerminalWindow
apptype:K2
appkey:enter
until:text:K2
clip:K3
appkey:ctrl+f
action:paste:
appkey:enter
until:text:K3
clip:K4
appkey:ctrl+f
appkey:cmd+v
apptype:K5
appkey:enter
until:text:K5
find:zz
wait:0.3
click:1:0.3,0.8
wait:0.3
appkey:ctrl+f
findclick
wait:0.3
focus:$tmp/kh-field.txt
appkey:ctrl+a
appkey:ctrl+f
apptype:X
wait:0.3
texts:$tmp/kh-texts.txt
notifications:$tmp/kh-log.txt
appkey:escape
wait:0.3
apptype:K6
appkey:enter
until:text:K6
ax:$tmp/kh-pane1.txt
quit
STEPS
  wait "$driver" || true
  [[ $(ks 1 1 focus) == pane1 ]] || fail "held keys: a held ctrl+f ran prefix+prefix: $(block "$tmp/ks.txt" 1)"
  [[ $(grep -c '^sequence waits' "$tmp/kh-held-prefix.txt") == 1 && $(grep -c '^sequence ends' "$tmp/kh-held-prefix.txt") == 0 ]] \
    || fail "held keys: a held ctrl+f did not wait once: $(cat "$tmp/kh-held-prefix.txt")"
  [[ $(ks_tabs 2) == "1, 2" ]] || fail "held keys: a held c did not open one tab: $(block "$tmp/ks.txt" 2)"
  grep -qE '% echo HC-$' "$tmp/kh-tab2.txt" || fail "held keys: the repeats of c reached the new shell: $(cat "$tmp/kh-tab2.txt")"
  [[ $(ks 3 1 focus) == pane1 && $(ks_panes 3) == 3 && $(ks 4 1 focus) != pane1 && $(ks 4 1 focus) != "$(ks 3 1 focus)" ]] \
    || fail "held keys: setup of three panes: $(block "$tmp/ks.txt" 3)"
  local right
  right=$(block "$tmp/ks.txt" 4 | awk '/^  pane/ { x = $3; sub(/,.*/, "", x); if (x + 0 >= max) { max = x + 0; p = $1 } } END { print p }')
  [[ $(ks 4 1 focus) == "$right" ]] || fail "held keys: a held l did not repeat the move to $right: $(block "$tmp/ks.txt" 4)"
  grep -q 'responder _SystemTextFieldFieldEditor\|responder NSTextView' "$tmp/kh-field.txt" \
    || fail "held keys: the click in the find field did not give it the keyboard: $(cat "$tmp/kh-field.txt")"
  grep -qx 'text "zXz"' "$tmp/kh-texts.txt" || fail "held keys: ctrl+f in the find field did not move its cursor: $(cat "$tmp/kh-texts.txt")"
  local waits ends
  waits=$(grep -c '^sequence waits' "$tmp/kh-log.txt") ends=$(grep -c '^sequence ends' "$tmp/kh-log.txt")
  [[ $waits == 8 && $ends == 8 ]] \
    || fail "held keys: $waits waits and $ends ends, not 8 (ctrl+f in the find field waits?): $(cat "$tmp/kh-log.txt")"
  [[ $(cat_out "$tmp/kh-pane1.txt") == "K1 K1 K2 K2 K3 K3 K5 K5 K6 K6 " ]] \
    || fail "held keys: cat -v in pane1 got '$(cat_out "$tmp/kh-pane1.txt")'"
  [[ $(cat_out "$tmp/kh-pane2.txt") == "K0 K0 " ]] || fail "held keys: cat -v in pane2 got '$(cat_out "$tmp/kh-pane2.txt")'"
  echo "checks: held keys and the ends of the wait with the keyboard ok"
}

# Last Focused Pane (Ctrl+F, Ctrl+F) between two panes, two tabs, two windows and the hotkey
# panel, which shows again when it was hidden (ACTIVATE_WINDOW). A click that activates a window
# records the pane under the click, not the one the window had. The prefix, its indicator and the
# table work in the hotkey panel too.
check keys last-focused-pane
check_last_focused_pane() {
  keyboard_vm last-focused-pane || return 0
  printf '[hotkey]\nanimation_ms = 0\n' > "$KUKKA_CONFIG"
  rm -rf "$KUKKA_STATE_DIR" "$tmp"/kl-*.txt
  local n=0 steps=""
  # A step that writes where the keyboard is, as kl-<n>.txt.
  at() { n=$((n + 1)); steps+="wait:0.5"$'\n'"focus:$tmp/kl-$n.txt"$'\n'; }
  last() { steps+="appkey:ctrl+f"$'\n'"appkey:ctrl+f"$'\n'; at; }
  steps+="appkey:ctrl+f"$'\n'"appkey:v"$'\n'"until:panes:2"$'\n'
  last # 1: pane1
  last # 2: pane2
  steps+="appkey:ctrl+f"$'\n'"appkey:c"$'\n'"until:tabs:2"$'\n'"until:prompt"$'\n'
  last # 3: pane2 in the first tab
  last # 4: pane3 in the second tab
  steps+="appkey:ctrl+f"$'\n'"appkey:p"$'\n'"appkey:cmd+n"$'\n'"until:windows:2"$'\n'"until:prompt"$'\n'
  last # 5: pane2 in the first window
  last # 6: pane4 in the second window
  steps+="click:1:0.5,0.5"$'\n'
  at   # 7: pane1, its window key
  last # 8: pane4: not pane2, which the first window had before the click
  last # 9: pane1
  steps+="hotkey"$'\n'"until:key:HotkeyPanel"$'\n'"target:hotkey"$'\n'"until:prompt"$'\n'
  steps+="apptype:cat -v"$'\n'"appkey:enter"$'\n'"wait:0.3"$'\n'"appkey:ctrl+f"$'\n'"texts:$tmp/kl-hk-texts.txt"$'\n'
  steps+="appkey:v"$'\n'
  at   # 10: the new pane of the panel
  steps+="appkey:ctrl+f"$'\n'"appkey:h"$'\n'"appkey:ctrl+f"$'\n'"appkey:f"$'\n'"apptype:H1"$'\n'"appkey:enter"$'\n'
  steps+="until:text:H1"$'\n'"ax:$tmp/kl-hk.txt"$'\n'
  at   # 11: pane5, the first pane of the panel
  steps+="hotkey"$'\n'"target:default"$'\n'"until:key:TerminalWindow"$'\n'
  at   # 12: pane1
  steps+="windows:$tmp/kl-hidden.txt"$'\n'
  last # 13: pane5 in the panel, shown again
  steps+="windows:$tmp/kl-shown.txt"$'\n'
  last # 14: pane1
  KUKKA_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
$steps
notifications:$tmp/kl-log.txt
quit
STEPS
  local want i
  want=(- pane1 pane2 pane2 pane3 pane2 pane4 pane1 pane4 pane1 pane6 pane5 pane1 pane5 pane1)
  for i in $(seq 14); do
    grep -qx "responder pane ${want[i]}" "$tmp/kl-$i.txt" \
      || fail "last focused pane: step $i: not ${want[i]}: $(cat "$tmp/kl-$i.txt") (log: $(cat "$tmp/kl-log.txt"))"
  done
  grep -qx 'key HotkeyPanel' "$tmp/kl-13.txt" || fail "last focused pane: the hotkey panel did not get the keyboard: $(cat "$tmp/kl-13.txt")"
  grep 'HotkeyPanel' "$tmp/kl-hidden.txt" | grep -q 'visible false' \
    && grep 'HotkeyPanel' "$tmp/kl-shown.txt" | grep -q 'visible true' \
    || fail "last focused pane: the hidden hotkey panel did not show: $(cat "$tmp/kl-hidden.txt" "$tmp/kl-shown.txt")"
  grep -q 'show hotkey window' "$tmp/kl-log.txt" || fail "last focused pane: no ACTIVATE_WINDOW of the panel: $(cat "$tmp/kl-log.txt")"
  grep -q '^window HotkeyPanel' "$tmp/kl-hk-texts.txt" && grep -qx 'text "⌃F …"' "$tmp/kl-hk-texts.txt" \
    || fail "last focused pane: no indicator in the hotkey panel: $(cat "$tmp/kl-hk-texts.txt")"
  [[ $(cat_out "$tmp/kl-hk.txt") == "^FH1 ^FH1 " ]] || fail "last focused pane: cat -v in the panel got '$(cat_out "$tmp/kl-hk.txt")'"
  echo "checks: last focused pane and the prefix in the hotkey panel with the keyboard ok"
}

# The same with an input method that composes (Japanese, Romaji), typed through the window
# server (`ui-ax keys`: an input method does not get the app's own key events): the keys of
# the prefix table do not go to it, also while its marked text is on screen (the text stays,
# and Return commits it after the wait), and text that it commits while the wait is on ends
# the wait and goes to the program (an event with no key, `commit:`). `cat`: `cat -v` would
# print the bytes of the kana.
check keys key-sequences-input-method
check_key_sequences_input_method() {
  keyboard_vm key-sequences-input-method || return 0
  : > "$KUKKA_CONFIG"
  rm -rf "$KUKKA_STATE_DIR" "$tmp/ks.txt" "$tmp"/ki-*
  local before status=0
  before=$(defaults read com.apple.HIToolbox AppleCurrentKeyboardLayoutInputSourceID 2>/dev/null || echo com.apple.keylayout.ABC)
  # The driver: the keys of each step, when the app is ready for them.
  (
    keys() {
      until [[ -e $tmp/ki-ready$1 ]]; do sleep 0.1; done
      "$ui_tool" keys "${@:2}" >> "$tmp/ki-driver.txt" 2>&1
      touch "$tmp/ki-done$1"
    }
    keys 1 k a return return
    keys 2 ctrl+f c
    keys 3 k a ctrl+f
    keys 4 escape return return
    keys 5 ctrl+f
  ) &
  local driver=$!
  KUKKA_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || status=$?
until:prompt
until:key:TerminalWindow
apptype:cat
appkey:enter
wait:0.3
inputsource:com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese
wait:1
mark:$tmp/ki-ready1
waitfile:$tmp/ki-done1
until:text:か
mark:$tmp/ki-ready2
waitfile:$tmp/ki-done2
until:tabs:2
wait:0.5
layout:$tmp/ks.txt
core:close_pane
until:tabs:1
wait:0.5
mark:$tmp/ki-ready3
waitfile:$tmp/ki-done3
wait:0.3
texts:$tmp/ki-texts.txt
mark:$tmp/ki-ready4
waitfile:$tmp/ki-done4
until:logs:2:sequence ends
wait:0.5
mark:$tmp/ki-ready5
waitfile:$tmp/ki-done5
wait:0.3
commit:き
appkey:enter
wait:0.5
ax:$tmp/ki-pane.txt
notifications:$tmp/ki-log.txt
inputsource:
quit
STEPS
  kill "$driver" 2>/dev/null || true
  # Back to the layout of before, also after a failure: the next runs type through it.
  "$here/smoke.sh" - <<STEPS
until:prompt
inputsource:$before
quit
STEPS
  ((status == 0)) || exit "$status"
  [[ $(grep -c '^ok$' "$tmp/ki-driver.txt") == 5 ]] || fail "input method: ui-ax did not type: $(cat "$tmp/ki-driver.txt")"
  grep -q 'inputsource com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese status 0' "$tmp/ki-log.txt" \
    || fail "input method: Japanese was not selected: $(cat "$tmp/ki-log.txt")"
  [[ $(ks_tabs 1) == "1, 2" ]] || fail "input method: ctrl+f, c did not open a tab: $(block "$tmp/ks.txt" 1)"
  grep -qx 'text "⌃F …"' "$tmp/ki-texts.txt" || fail "input method: no indicator over marked text: $(cat "$tmp/ki-texts.txt")"
  [[ $(cat_out "$tmp/ki-pane.txt") == "か か か か き き " ]] \
    || fail "input method: cat got '$(cat_out "$tmp/ki-pane.txt")', not 'か か か か き き '"
  echo "checks: key sequences with an input method that composes ok"
}

# The repeats of a held second key stop at the window (swallowsHeldShortcut) before the menu bar:
# Ctrl+F, then a held c opens one tab, and Ctrl+F, then a held Cmd+T (a key with no sequence,
# which only ends the wait) opens none.
check keys held-second-key
check_held_second_key() {
  : > "$KUKKA_CONFIG"
  rm -rf "$KUKKA_STATE_DIR"
  "$here/smoke.sh" - <<STEPS
until:prompt
key:ctrl+f
hold:c
until:tabs:2
wait:0.5
key:ctrl+f
hold:cmd+t
wait:0.5
layout:$tmp/hs.txt
notifications:$tmp/hs-log.txt
quit
STEPS
  [[ $(block "$tmp/hs.txt" 1 | sed -n 's/.*core tabs \[\([^]]*\)\].*/\1/p') == "1, 2" ]] \
    || fail "held second key: not one new tab: $(cat "$tmp/hs.txt")"
  local key
  for key in c cmd+t; do
    [[ $(grep -c "^key $key press: held\$" "$tmp/hs-log.txt") == 1 && $(grep -c "^key $key repeat: held\$" "$tmp/hs-log.txt") == 3 ]] \
      || fail "held second key: the press and repeats of $key did not stop at the window: $(cat "$tmp/hs-log.txt")"
  done
  echo "checks: the repeats of a held second key stop before the menu bar ok"
}

# Settings > Keys shows the prefix (⌃F) with the hint about Delete, and not the problem of the
# hotkey; Delete gives `prefix = ""`, Ctrl+F reaches the shell again, and Send Prefix Key in the
# Edit menu (no key equivalent: it has only a key sequence) is disabled then. A shortcut on the
# prefix key, or an unbind of it, is a problem whose fix "Turn the Prefix Off" writes
# `prefix = ""`.
kp1() {
  "$ui_tool" labels Keys > "$tmp/kp-labels.txt"
  dumped > "$tmp/kp-dump.txt"
}
check keys prefix-settings
check_prefix_settings() {
  printf '[hotkey]\nshortcut = "ctrl+§"\n' > "$KUKKA_CONFIG"
  rm -rf "$KUKKA_STATE_DIR"
  drive kp1
  "$here/smoke.sh" - <<STEPS
until:prompt
menu:$tmp/kp-menu.txt
settings:keys
wait:0.5
mark:$tmp/ui-ready
waitfile:$tmp/ui-done
record:backspace
wait:0.5
settings:close
type:cat -v
enter
wait:0.3
ctrl:f
type:P
enter
until:text:^FP
menu:$tmp/kp-menu-off.txt
quit
STEPS
  finish_drive
  grep -q 'AXButton | ⌃F$' "$tmp/kp-labels.txt" || fail "prefix settings: the recorder does not show ⌃F: $(cat "$tmp/kp-labels.txt")"
  grep -q 'Delete in the recorder turns the prefix' "$tmp/kp-dump.txt" || fail "prefix settings: no hint about Delete: $(cat "$tmp/kp-dump.txt")"
  ! grep -q 'not a key that macOS can register' "$tmp/kp-dump.txt" || fail "prefix settings: the hotkey problem shows under the prefix"
  grep -qx '  Send Prefix Key' "$tmp/kp-menu.txt" || fail "prefix settings: Send Prefix Key is not on, or has a key: $(grep -i prefix "$tmp/kp-menu.txt")"
  grep -qx '  Send Prefix Key (disabled)' "$tmp/kp-menu-off.txt" || fail "prefix settings: Send Prefix Key is on with no prefix: $(grep -i prefix "$tmp/kp-menu-off.txt")"
  grep -qx 'prefix = ""' "$KUKKA_CONFIG" || fail "prefix settings: Delete did not write prefix = \"\": $(cat "$KUKKA_CONFIG")"
  local entry
  for entry in find unbind; do
    printf '[keybindings]\n"ctrl+f" = "%s"\n' "$entry" > "$KUKKA_CONFIG"
    "$here/smoke.sh" - <<STEPS
until:prompt
problem:$tmp/kp-problem.txt
bannerfix
wait:1
problem:$tmp/kp-fixed.txt
quit
STEPS
    grep -q '^problem: .*prefix' "$tmp/kp-problem.txt" && grep -qx 'fix: Turn the Prefix Off' "$tmp/kp-problem.txt" \
      || fail "prefix settings: no problem with its fix for \"ctrl+f\" = \"$entry\": $(cat "$tmp/kp-problem.txt")"
    grep -qx 'prefix = ""' "$KUKKA_CONFIG" && grep -q '^problem: nil' "$tmp/kp-fixed.txt" \
      || fail "prefix settings: the fix did not turn the prefix off for $entry: $(cat "$KUKKA_CONFIG" "$tmp/kp-fixed.txt")"
  done
  echo "checks: the prefix in Settings > Keys, its problems and Send Prefix Key ok"
}

# The Keyboard Shortcuts page: Add Sequence records two keys (the first row: New Window) and the
# row shows them; Escape as the second key cancels; a sequence of a listed action asks first;
# one of an action that the page does not list (Select Space 1, until the app shows spaces) does
# not; Remove takes the sequence away.
ksq1() {
  dumped > "$tmp/ksq-dump.txt"
  "$ui_tool" labels "Keyboard Shortcuts" > "$tmp/ksq-labels.txt"
  "$ui_tool" axpress "Keyboard Shortcuts" "Remove ⌃G, T" > /dev/null
  cp "$KUKKA_CONFIG" "$tmp/ksq-removed.toml"
}
check keys sequence-editor
check_sequence_editor() {
  : > "$KUKKA_CONFIG"
  rm -rf "$KUKKA_STATE_DIR"
  drive ksq1
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:shortcuts
wait:1
recordsequence:ctrl+g escape
wait:1
recordsequence:ctrl+g t
wait:1.5
type:cp '$KUKKA_CONFIG' '$tmp/ksq-added.toml'
enter
recordsequence:ctrl+f c
until:sheet:Move
alert:$tmp/ksq-alert.txt
alertpress:Cancel
until:nosheet
recordsequence:ctrl+f 1
wait:1.5
type:cp '$KUKKA_CONFIG' '$tmp/ksq-space.toml'
enter
wait:0.5
mark:$tmp/ui-ready
waitfile:$tmp/ui-done
quit
STEPS
  finish_drive
  grep -qx '"ctrl+g t" = "new_window"' "$tmp/ksq-added.toml" || fail "sequence editor: ctrl+g t was not added: $(cat "$tmp/ksq-added.toml")"
  ! grep -q escape "$tmp/ksq-added.toml" || fail "sequence editor: escape was recorded: $(cat "$tmp/ksq-added.toml")"
  grep -q 'Move ⌃F, C to “New Window”' "$tmp/ksq-alert.txt" && grep -q 'New Tab' "$tmp/ksq-alert.txt" \
    || fail "sequence editor: no question about the sequence of New Tab: $(cat "$tmp/ksq-alert.txt")"
  ! grep -qE '^"(ctrl\+f c|prefix\+c)" = "new_window"' "$tmp/ksq-space.toml" || fail "sequence editor: Cancel added ctrl+f c: $(cat "$tmp/ksq-space.toml")"
  grep -qE '^"(ctrl\+f 1|prefix\+1)" = "new_window"$' "$tmp/ksq-space.toml" \
    || fail "sequence editor: a sequence of an action not on the page asked, or was not added: $(cat "$tmp/ksq-space.toml")"
  grep -q '⌃G, T' "$tmp/ksq-dump.txt" || fail "sequence editor: the row does not show ⌃G, T: $(cat "$tmp/ksq-dump.txt")"
  grep -q 'AXButton | Add Key Sequence to New Window' "$tmp/ksq-labels.txt" || fail "sequence editor: no Add Sequence: $(cat "$tmp/ksq-labels.txt")"
  ! grep -q '"ctrl+g t"' "$tmp/ksq-removed.toml" && grep -qE '"(ctrl\+f 1|prefix\+1)"' "$tmp/ksq-removed.toml" \
    || fail "sequence editor: Remove: $(cat "$tmp/ksq-removed.toml")"
  echo "checks: key sequences on the Keyboard Shortcuts page ok"
}
