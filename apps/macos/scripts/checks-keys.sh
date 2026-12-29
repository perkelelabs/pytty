# Checks of the key sequences and the prefix key (ADR 0029, ADR 0033; issue 51, part 2), of
# Last Focused Pane (part 3), with the default prefix ctrl+f, and of navigation mode (ADR 0032,
# part 6). Sourced by checks.sh (groups keys and navigation:
# `apps/macos/scripts/vm.sh checks keys navigation`). The keyboard checks are keyboard runs
# (PYTTY_SMOKE_KEYBOARD, only in the VM; smoke.sh activates the app): their keys go through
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
# types ^F; 1 selects the space on screen; Escape and a key with no sequence (shift+c, shift+a
# with no agent) end the wait and send nothing; Cmd+T while the wait is on goes to the core
# (not to the menu bar), which ends the wait and opens no tab (ADR 0029). The window shows the
# first key, also with one tab, and VoiceOver hears it in words.
check keys key-sequences-keyboard
check_key_sequences_keyboard() {
  keyboard_vm key-sequences-keyboard || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/ks.txt"
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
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
appkey:shift+c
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
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/ks.txt" "$tmp/kh-ready" "$tmp/kh-done"
  local app=${PYTTY_APP:-$(cd "$here/../../.." && pwd)/target/macos/app/debug/PyTTY.app}
  # The driver: another app becomes active, then PyTTY again (Cmd+Tab and back).
  (
    until [[ -e $tmp/kh-ready ]]; do sleep 0.1; done
    open -a Finder
    sleep 1
    open -a "$app"
    touch "$tmp/kh-done"
  ) &
  local driver=$! status
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || { status=$?; kill "$driver" 2>/dev/null; exit "$status"; }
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
  printf '[hotkey]\nanimation_ms = 0\n' > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/kl-*.txt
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
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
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
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/ks.txt" "$tmp"/ki-*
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
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || status=$?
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
  pkill -P "$driver" 2>/dev/null || true
  kill "$driver" 2>/dev/null || true
  wait "$driver" 2>/dev/null || true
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
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR"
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

# Settings > Keyboard Shortcuts shows the prefix (⌃F) with the hint about Delete, and not the problem of the
# hotkey; Delete gives `prefix = ""`, Ctrl+F reaches the shell again, and Send Prefix Key in the
# Edit menu (no key equivalent: it has only a key sequence) is disabled then. A shortcut on the
# prefix key, or an unbind of it, is a problem whose fix "Turn the Prefix Off" writes
# `prefix = ""`.
kp1() {
  "$ui_tool" labels "Keyboard Shortcuts" > "$tmp/kp-labels.txt"
  dumped > "$tmp/kp-dump.txt"
}
check keys prefix-settings
check_prefix_settings() {
  printf '[hotkey]\nshortcut = "ctrl+§"\n' > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR"
  drive kp1
  "$here/smoke.sh" - <<STEPS
until:prompt
menu:$tmp/kp-menu.txt
settings:shortcuts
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
  grep -qx 'prefix = ""' "$PYTTY_CONFIG" || fail "prefix settings: Delete did not write prefix = \"\": $(cat "$PYTTY_CONFIG")"
  local entry
  for entry in find unbind; do
    printf '[keybindings]\n"ctrl+f" = "%s"\n' "$entry" > "$PYTTY_CONFIG"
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
    grep -qx 'prefix = ""' "$PYTTY_CONFIG" && grep -q '^problem: nil' "$tmp/kp-fixed.txt" \
      || fail "prefix settings: the fix did not turn the prefix off for $entry: $(cat "$PYTTY_CONFIG" "$tmp/kp-fixed.txt")"
  done
  echo "checks: the prefix in Settings > Keys, its problems and Send Prefix Key ok"
}

# The Keyboard Shortcuts page: Add Sequence records two keys (the first row: New Window) and the
# row shows them; Escape as the second key cancels; a sequence of a listed action asks first;
# one that no action has (ctrl+f y) does not; Remove takes the sequence away.
ksq1() {
  dumped > "$tmp/ksq-dump.txt"
  "$ui_tool" labels "Keyboard Shortcuts" > "$tmp/ksq-labels.txt"
  "$ui_tool" axpress "Keyboard Shortcuts" "Remove ⌃G, T" > /dev/null
  cp "$PYTTY_CONFIG" "$tmp/ksq-removed.toml"
}
check keys sequence-editor
check_sequence_editor() {
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR"
  drive ksq1
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:shortcuts
wait:1
recordsequence:ctrl+g escape
wait:1
recordsequence:ctrl+g t
wait:1.5
type:cp '$PYTTY_CONFIG' '$tmp/ksq-added.toml'
enter
recordsequence:ctrl+f c
until:sheet:Move
alert:$tmp/ksq-alert.txt
alertpress:Cancel
until:nosheet
recordsequence:ctrl+f y
wait:1.5
type:cp '$PYTTY_CONFIG' '$tmp/ksq-space.toml'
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
  grep -qE '^"(ctrl\+f y|prefix\+y)" = "new_window"$' "$tmp/ksq-space.toml" \
    || fail "sequence editor: a sequence that no action has asked, or was not added: $(cat "$tmp/ksq-space.toml")"
  grep -q '⌃G, T' "$tmp/ksq-dump.txt" || fail "sequence editor: the row does not show ⌃G, T: $(cat "$tmp/ksq-dump.txt")"
  grep -q 'AXButton | Add Key Sequence to New Window' "$tmp/ksq-labels.txt" || fail "sequence editor: no Add Sequence: $(cat "$tmp/ksq-labels.txt")"
  ! grep -q '"ctrl+g t"' "$tmp/ksq-removed.toml" && grep -qE '"(ctrl\+f y|prefix\+y)"' "$tmp/ksq-removed.toml" \
    || fail "sequence editor: Remove: $(cat "$tmp/ksq-removed.toml")"
  echo "checks: key sequences on the Keyboard Shortcuts page ok"
}

# --- Navigation mode (ADR 0032; issue 51, part 6): group navigation ----------------------------

# The lines that `cat -v` (or `cat`) printed in an ax: dump after the line of the command, blank
# ones too (a stray Enter), up to the last line with text; each line ends with `|`.
cat_lines() {
  sed -n '/^value:/,$p' "$1" | awk 'f { sub(/ +$/, ""); a[++n] = $0; if (NF) last = n } /% cat( -v)? *$/ { f = 1 }
    END { for (i = 1; i <= last; i++) printf "%s|", a[i] }'
}
# The rows of navigation mode that VoiceOver was told, in a notifications: log: `S<n>` for the
# start of the mode on Space n, `<n>` for a move to Space n, `A` for a move to an agent row.
nv_announced() {
  sed -n 's/^sidebar announces Navigate the sidebar: Space \([0-9]\), .*\. Enter goes there, Escape goes back$/S\1/p
    s/^sidebar announces Space \([0-9]\), .*/\1/p
    s/^sidebar announces .*/A/p' "$1" | tr '\n' ' '
}
# The number of the selected row of a sidebar: dump, `-` for none.
nv_selected() { awk -F' [|] ' '$5 == "selected" { print NR; f = 1 } END { if (!f) print "-" }' "$1"; }
# The id of the space on screen and whether the sidebar shows, in layout block $2 of file $1.
nv_space() { block "$1" "$2" | sed -n 's/.* shown \([0-9]*\) sidebar \([a-z]*\)\/.*/\1 \2/p'; }

# The keys of the mode with the keyboard: prefix+w starts it with one space too (the sidebar shows,
# and hides at the end); in a list of one row j stays; other keys, text with no key, and Tab and
# Shift+Tab with no agents do nothing; Esc and Ctrl+[ end it. With three spaces Up, Down, k and j
# move, a new press wraps at the ends and a held key stops there; Enter and a digit go to that
# space; a shortcut (⌃1) and a key sequence run and end the mode; it also ends at a click in a
# pane, when another app becomes active, and at a click on a row (end_sidebar_navigation). A held
# Enter, digit, Esc and prefix+w do not reach the program after they end the mode. The mode takes
# the keyboard from the find field. VoiceOver gets each new row (the log of debug builds).
check navigation navigation-keyboard
check_navigation_keyboard() {
  keyboard_vm navigation-keyboard || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/nv.txt" "$tmp/nv-ready" "$tmp/nv-done"
  local app=${PYTTY_APP:-$(cd "$here/../../.." && pwd)/target/macos/app/debug/PyTTY.app}
  # The driver: another app becomes active, then PyTTY again.
  (
    until [[ -e $tmp/nv-ready ]]; do sleep 0.1; done
    open -a Finder
    sleep 1
    open -a "$app"
    touch "$tmp/nv-done"
  ) &
  local driver=$! status
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || { status=$?; kill "$driver" 2>/dev/null; exit "$status"; }
until:prompt
until:key:TerminalWindow
apptype:cat -v
appkey:enter
wait:0.3
appkey:ctrl+f
appkey:w
layout:$tmp/nv.txt
sidebar:$tmp/nv-one.txt
appkey:j
appkey:x
commit:Q
appkey:tab
appkey:shift+tab
sidebar:$tmp/nv-one-keys.txt
appkey:escape
layout:$tmp/nv.txt
appkey:ctrl+f
appkey:w
layout:$tmp/nv.txt
appkey:ctrl+[
layout:$tmp/nv.txt
apptype:N1
appkey:enter
until:text:N1
core:new_space
until:prompt
apptype:cat -v
appkey:enter
core:new_space
until:prompt
apptype:cat -v
appkey:enter
core:select_space:1
wait:0.5
appkey:ctrl+f
appkey:w
appkey:j
appkey:down
appkey:j
appkey:k
appkey:up
sidebar:$tmp/nv-moves.txt
appdown:k
apprepeat:k
apprepeat:k
appup:k
sidebar:$tmp/nv-held-up.txt
appdown:j
apprepeat:j
apprepeat:j
appup:j
sidebar:$tmp/nv-held-down.txt
appkey:k
appdown:enter
apprepeat:enter
apprepeat:enter
appup:enter
wait:0.3
layout:$tmp/nv.txt
sidebar:$tmp/nv-enter.txt
apptype:N2
appkey:enter
until:text:N2
appkey:ctrl+f
appkey:w
appdown:3
apprepeat:3
appup:3
wait:0.3
layout:$tmp/nv.txt
apptype:N3
appkey:enter
until:text:N3
appkey:ctrl+f
appkey:w
appdown:escape
apprepeat:escape
appup:escape
sidebar:$tmp/nv-esc.txt
appkey:ctrl+f
appkey:w
appkey:ctrl+f
appdown:w
apprepeat:w
appup:w
sidebar:$tmp/nv-shortcut.txt
apptype:N3B
appkey:enter
until:text:N3B
appkey:ctrl+f
appkey:w
appkey:ctrl+1
wait:0.3
layout:$tmp/nv.txt
sidebar:$tmp/nv-chord.txt
apptype:S1
appkey:enter
until:text:S1
appkey:ctrl+f
appkey:w
appkey:ctrl+f
appkey:v
wait:0.5
until:prompt
layout:$tmp/nv.txt
sidebar:$tmp/nv-sequence.txt
appkey:ctrl+f
appkey:x
wait:0.5
appkey:ctrl+f
appkey:w
click:1:0.5,0.5
sidebar:$tmp/nv-click.txt
apptype:C1
appkey:enter
until:text:C1
appkey:ctrl+f
appkey:w
mark:$tmp/nv-ready
waitfile:$tmp/nv-done
until:key:TerminalWindow
wait:0.3
sidebar:$tmp/nv-focus.txt
apptype:F1
appkey:enter
until:text:F1
ax:$tmp/nv-pane1.txt
appkey:ctrl+f
appkey:w
sidebarclick:2
wait:0.3
layout:$tmp/nv.txt
sidebar:$tmp/nv-row.txt
apptype:E2
appkey:enter
until:text:E2
ax:$tmp/nv-pane2.txt
find:zz
findclick
wait:0.3
core:navigate_sidebar
focus:$tmp/nv-find.txt
appkey:j
sidebar:$tmp/nv-find-rows.txt
appkey:escape
core:select_space:3
wait:0.5
ax:$tmp/nv-pane3.txt
notifications:$tmp/nv-log.txt
quit
STEPS
  wait "$driver" || true
  local log=$tmp/nv-log.txt space1 space2 space3
  read -r space1 _ <<<"$(nv_space "$tmp/nv.txt" 1)"
  [[ $(nv_space "$tmp/nv.txt" 1) == "$space1 true" && $(nv_selected "$tmp/nv-one.txt") == 1 ]] \
    || fail "navigation: prefix+w did not start the mode with one space: $(block "$tmp/nv.txt" 1) $(cat "$tmp/nv-one.txt" "$log")"
  [[ $(nv_selected "$tmp/nv-one-keys.txt") == 1 ]] || fail "navigation: j, x, text or Tab moved the selection of one row: $(cat "$tmp/nv-one-keys.txt")"
  [[ $(nv_space "$tmp/nv.txt" 2) == "$space1 false" ]] || fail "navigation: Esc did not end the mode and hide the sidebar: $(block "$tmp/nv.txt" 2)"
  [[ $(nv_space "$tmp/nv.txt" 3) == "$space1 true" && $(nv_space "$tmp/nv.txt" 4) == "$space1 false" ]] \
    || fail "navigation: ctrl+[ did not end the mode: $(block "$tmp/nv.txt" 3) $(block "$tmp/nv.txt" 4)"
  [[ $(nv_selected "$tmp/nv-moves.txt") == 2 ]] || fail "navigation: j, Down, k and Up (with the wraps) did not end on row 2: $(cat "$tmp/nv-moves.txt")"
  [[ $(nv_selected "$tmp/nv-held-up.txt") == 1 ]] || fail "navigation: a held k did not stop at the first row: $(cat "$tmp/nv-held-up.txt")"
  [[ $(nv_selected "$tmp/nv-held-down.txt") == 3 ]] || fail "navigation: a held j did not stop at the last row: $(cat "$tmp/nv-held-down.txt")"
  read -r space2 _ <<<"$(nv_space "$tmp/nv.txt" 5)"
  read -r space3 _ <<<"$(nv_space "$tmp/nv.txt" 6)"
  [[ $(nv_selected "$tmp/nv-enter.txt") == - && $space2 != "$space1" ]] || fail "navigation: Enter did not go to space 2 and end the mode: $(block "$tmp/nv.txt" 5) $(cat "$tmp/nv-enter.txt")"
  [[ $space3 != "$space2" && $space3 != "$space1" ]] || fail "navigation: 3 did not go to space 3: $(block "$tmp/nv.txt" 6)"
  [[ $(nv_selected "$tmp/nv-esc.txt") == - ]] || fail "navigation: a held Esc did not end the mode: $(cat "$tmp/nv-esc.txt")"
  [[ $(nv_selected "$tmp/nv-shortcut.txt") == - ]] || fail "navigation: prefix+w did not end the mode: $(cat "$tmp/nv-shortcut.txt")"
  [[ $(nv_space "$tmp/nv.txt" 7) == "$space1 true" && $(nv_selected "$tmp/nv-chord.txt") == - ]] \
    || fail "navigation: ⌃1 did not run and end the mode: $(block "$tmp/nv.txt" 7) $(cat "$tmp/nv-chord.txt")"
  [[ $(block "$tmp/nv.txt" 8 | grep -c '^  pane') == 2 && $(nv_selected "$tmp/nv-sequence.txt") == - ]] \
    || fail "navigation: prefix+v did not split and end the mode: $(block "$tmp/nv.txt" 8) $(cat "$tmp/nv-sequence.txt")"
  [[ $(nv_selected "$tmp/nv-click.txt") == - ]] || fail "navigation: a click in the pane did not end the mode: $(cat "$tmp/nv-click.txt")"
  [[ $(nv_selected "$tmp/nv-focus.txt") == - ]] || fail "navigation: another app did not end the mode: $(cat "$tmp/nv-focus.txt")"
  [[ $(nv_space "$tmp/nv.txt" 9) == "$space2 true" && $(nv_selected "$tmp/nv-row.txt") == - ]] \
    || fail "navigation: a click on row 2 did not end the mode and show space 2: $(block "$tmp/nv.txt" 9) $(cat "$tmp/nv-row.txt")"
  grep -qx 'responder pane pane2' "$tmp/nv-find.txt" && [[ $(nv_selected "$tmp/nv-find-rows.txt") == 3 ]] \
    || fail "navigation: the mode did not take the keyboard from the find field: $(cat "$tmp/nv-find.txt" "$tmp/nv-find-rows.txt")"
  local want got
  for want in "1:N1|N1|S1|S1|C1|C1|F1|F1|" "2:N2|N2|E2|E2|" "3:N3|N3|N3B|N3B|"; do
    got=$(cat_lines "$tmp/nv-pane${want%%:*}.txt")
    [[ $got == "${want#*:}" ]] || fail "navigation: cat -v in pane${want%%:*} got '$got', not '${want#*:}'"
  done
  want="S1 S1 S1 2 3 1 3 2 1 2 3 2 S2 S3 S3 S3 S1 S1 S1 S1 S2 3 "
  [[ $(nv_announced "$log") == "$want" ]] || fail "navigation: VoiceOver got '$(nv_announced "$log")', not '$want': $(grep announces "$log")"
  echo "checks: the keys of navigation mode with the keyboard ok"
}

# With an input method that composes (Japanese, Romaji), typed through the window server: j, k
# and the digits go to the mode, not to the input method, and nothing reaches the program; after
# the mode the input method composes again.
check navigation navigation-input-method
check_navigation_input_method() {
  keyboard_vm navigation-input-method || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/nv.txt" "$tmp"/ni-*
  local before status=0
  before=$(defaults read com.apple.HIToolbox AppleCurrentKeyboardLayoutInputSourceID 2>/dev/null || echo com.apple.keylayout.ABC)
  (
    keys() {
      until [[ -e $tmp/ni-ready$1 ]]; do sleep 0.1; done
      "$ui_tool" keys "${@:2}" >> "$tmp/ni-driver.txt" 2>&1
      touch "$tmp/ni-done$1"
    }
    keys 1 ctrl+f w j k j
    keys 2 k 2
    keys 3 k a return return
  ) &
  local driver=$!
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || status=$?
until:prompt
until:key:TerminalWindow
apptype:cat
appkey:enter
core:new_space
until:prompt
apptype:cat
appkey:enter
core:select_space:1
wait:0.5
inputsource:com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese
wait:1
mark:$tmp/ni-ready1
waitfile:$tmp/ni-done1
wait:0.3
sidebar:$tmp/ni-rows.txt
mark:$tmp/ni-ready2
waitfile:$tmp/ni-done2
wait:0.3
layout:$tmp/nv.txt
sidebar:$tmp/ni-end.txt
mark:$tmp/ni-ready3
waitfile:$tmp/ni-done3
until:text:か
ax:$tmp/ni-pane2.txt
core:select_space:1
wait:0.5
ax:$tmp/ni-pane1.txt
notifications:$tmp/ni-log.txt
inputsource:
quit
STEPS
  pkill -P "$driver" 2>/dev/null || true
  kill "$driver" 2>/dev/null || true
  wait "$driver" 2>/dev/null || true
  # Back to the layout of before, also after a failure: the next runs type through it.
  "$here/smoke.sh" - <<STEPS
until:prompt
inputsource:$before
quit
STEPS
  ((status == 0)) || exit "$status"
  [[ $(grep -c '^ok$' "$tmp/ni-driver.txt") == 3 ]] || fail "navigation, input method: ui-ax did not type: $(cat "$tmp/ni-driver.txt")"
  [[ $(nv_selected "$tmp/ni-rows.txt") == 2 ]] || fail "navigation, input method: j and k did not move: $(cat "$tmp/ni-rows.txt" "$tmp/ni-log.txt")"
  [[ $(nv_selected "$tmp/ni-end.txt") == - ]] && block "$tmp/nv.txt" 1 | grep -q 'core tabs \[2\]' \
    || fail "navigation, input method: 2 did not go to space 2: $(block "$tmp/nv.txt" 1) $(cat "$tmp/ni-end.txt")"
  [[ $(nv_announced "$tmp/ni-log.txt") == "S1 2 1 2 1 " ]] || fail "navigation, input method: VoiceOver got '$(nv_announced "$tmp/ni-log.txt")'"
  [[ $(cat_lines "$tmp/ni-pane1.txt") == "" && $(cat_lines "$tmp/ni-pane2.txt") == "か|か|" ]] \
    || fail "navigation, input method: cat got '$(cat_lines "$tmp/ni-pane1.txt")' and '$(cat_lines "$tmp/ni-pane2.txt")'"
  echo "checks: navigation mode with an input method that composes ok"
}

# A space change can change the key window: from a space of one tab to one of three tabs whose
# last tab shows, the window on screen takes the first tab, and the last tab gets a new window,
# which becomes key. The focus reports of that do not end a key sequence that waits after it, nor
# navigation mode with navigation_follows (each move shows its space), nor a wait in the mode; Esc
# shows the start space and pane again.
check navigation navigation-key-window
check_navigation_key_window() {
  keyboard_vm navigation-key-window || return 0
  printf '[sidebar]\nnavigation_follows = true\n' > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/nv.txt" "$tmp"/nk-*
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
core:new_space
until:prompt
core:new_tab
until:tabs:2
until:prompt
core:new_tab
until:tabs:3
until:prompt
apptype:cat -v
appkey:enter
wait:0.3
layout:$tmp/nv.txt
appkey:ctrl+f
appkey:1
wait:0.3
appkey:ctrl+f
appkey:2
wait:0.3
focus:$tmp/nk-focus1.txt
appkey:ctrl+f
texts:$tmp/nk-wait1.txt
appkey:p
wait:0.3
layout:$tmp/nv.txt
appkey:ctrl+f
appkey:n
wait:0.3
appkey:ctrl+f
appkey:w
appkey:j
wait:0.3
layout:$tmp/nv.txt
sidebar:$tmp/nk-rows1.txt
appkey:k
wait:0.3
layout:$tmp/nv.txt
focus:$tmp/nk-focus2.txt
sidebar:$tmp/nk-rows2.txt
appkey:ctrl+f
texts:$tmp/nk-wait2.txt
appkey:escape
sidebar:$tmp/nk-rows3.txt
appkey:j
wait:0.3
appkey:escape
wait:0.3
layout:$tmp/nv.txt
focus:$tmp/nk-focus3.txt
sidebar:$tmp/nk-rows4.txt
apptype:B4
appkey:enter
until:text:B4
ax:$tmp/nk-pane4.txt
notifications:$tmp/nk-log.txt
quit
STEPS
  local log=$tmp/nk-log.txt space1 space2
  read -r space2 _ <<<"$(nv_space "$tmp/nv.txt" 1)"
  read -r space1 _ <<<"$(nv_space "$tmp/nv.txt" 3)"
  block "$tmp/nv.txt" 1 | grep -q 'core tabs \[2, 3, 4\] .* active 2 .* focus pane4' || fail "key window: setup: $(block "$tmp/nv.txt" 1)"
  grep -qx 'tab window of 4 to tab 1' "$log" && grep -qx 'tab window of 1 to tab 2' "$log" \
    || fail "key window: the window on screen did not take the first tab: $(cat "$log")"
  grep -qx 'responder pane pane4' "$tmp/nk-focus1.txt" && grep -qx 'key TerminalWindow' "$tmp/nk-focus1.txt" \
    || fail "key window: the new window of tab 4 did not get the keyboard: $(cat "$tmp/nk-focus1.txt")"
  grep -qx 'text "⌃F …"' "$tmp/nk-wait1.txt" || fail "key window: no wait after the space change: $(cat "$tmp/nk-wait1.txt")"
  block "$tmp/nv.txt" 2 | grep -q 'active 1 .* focus pane3' || fail "key window: prefix+p did not run: $(block "$tmp/nv.txt" 2)"
  [[ $space1 != "$space2" && $(nv_selected "$tmp/nk-rows1.txt") == 1 ]] \
    || fail "key window: j did not show space 1 in the mode: $(block "$tmp/nv.txt" 3) $(cat "$tmp/nk-rows1.txt")"
  [[ $(nv_space "$tmp/nv.txt" 4) == "$space2 true" && $(nv_selected "$tmp/nk-rows2.txt") == 2 ]] \
    && grep -qx 'responder pane pane4' "$tmp/nk-focus2.txt" \
    || fail "key window: k did not show space 2 in the mode: $(block "$tmp/nv.txt" 4) $(cat "$tmp/nk-rows2.txt" "$tmp/nk-focus2.txt")"
  grep -qx 'text "⌃F …"' "$tmp/nk-wait2.txt" && [[ $(nv_selected "$tmp/nk-rows3.txt") == 2 ]] \
    || fail "key window: a wait in the mode: $(cat "$tmp/nk-wait2.txt" "$tmp/nk-rows3.txt")"
  block "$tmp/nv.txt" 5 | grep -q 'active 2 .* focus pane4 responder pane4' && [[ $(nv_space "$tmp/nv.txt" 5) == "$space2 true" ]] \
    && grep -qx 'responder pane pane4' "$tmp/nk-focus3.txt" && [[ $(nv_selected "$tmp/nk-rows4.txt") == - ]] \
    || fail "key window: Esc did not show the start space and pane: $(block "$tmp/nv.txt" 5) $(cat "$tmp/nk-focus3.txt" "$tmp/nk-rows4.txt")"
  [[ $(nv_announced "$log") == "S2 1 2 1 " ]] || fail "key window: VoiceOver got '$(nv_announced "$log")': $(cat "$log")"
  [[ $(cat_lines "$tmp/nk-pane4.txt") == "B4|B4|" ]] || fail "key window: cat -v got '$(cat_lines "$tmp/nk-pane4.txt")'"
  echo "checks: navigation mode and key sequences over a change of the key window ok"
}

# Tab and Shift+Tab go between the spaces list and the agents list (a link named claude, from
# checks-agents.sh): from the space on screen to the first agent row and back, and VoiceOver
# gets the accessible label of the agent row from the core, and not again when the title of
# the selected agent changes; Enter on it shows its space with the focus in its pane.
check navigation navigation-agents
check_navigation_agents() {
  keyboard_vm navigation-agents || return 0
  printf '[sidebar]\nagents_scope = "all"\n' > "$PYTTY_CONFIG"
  agents_files
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
apptype:cd $tmp/ag/alpha; clear; printf '\033]0;claude-a\007'; (until [ -e $tmp/na-title ]; do sleep 0.1; done; printf '\033]0;claude-b\007') & $tmp/ag/claude 600
appkey:enter
core:new_space
wait:0.5
until:prompt
until:agents:1
appkey:ctrl+f
appkey:w
appkey:tab
sidebar:$tmp/na-rows1.txt
mark:$tmp/na-title
wait:1
sidebar:$tmp/na-rows5.txt
appkey:tab
sidebar:$tmp/na-rows2.txt
appkey:shift+tab
sidebar:$tmp/na-rows3.txt
appkey:shift+tab
sidebar:$tmp/na-rows4.txt
appkey:tab
appkey:enter
wait:0.5
layout:$tmp/na-layout.txt
focus:$tmp/na-focus.txt
notifications:$tmp/na-log.txt
quit
STEPS
  local log=$tmp/na-log.txt
  grep -q '^agent | 1 .* | claude | [^|]* | - | selected | claude, .*claude-a .*title:claude-a' "$tmp/na-rows1.txt" \
    || fail "navigation, agents: Tab did not select the agent row: $(cat "$tmp/na-rows1.txt")"
  [[ $(nv_selected "$tmp/na-rows2.txt") == 2 && $(nv_selected "$tmp/na-rows4.txt") == 2 ]] \
    || fail "navigation, agents: Tab and Shift+Tab did not go back to space 2: $(cat "$tmp/na-rows2.txt" "$tmp/na-rows4.txt")"
  grep -q '^agent | .* | - | selected | ' "$tmp/na-rows3.txt" || fail "navigation, agents: Shift+Tab did not select the agent row: $(cat "$tmp/na-rows3.txt")"
  [[ $(nv_announced "$log") == "S2 A 2 A 2 A " ]] || fail "navigation, agents: VoiceOver got '$(nv_announced "$log")': $(grep announces "$log")"
  grep -q '^agent | 1 .* | claude | [^|]* | - | selected | claude, .*claude-b .*title:claude-b' "$tmp/na-rows5.txt" \
    || fail "navigation, agents: the title of the selected agent did not change: $(cat "$tmp/na-rows5.txt")"
  grep -qxF "sidebar announces $(sed -n 's/^agent | [^|]* | [^|]* | [^|]* | [^|]* | selected | \([^|]*\) | .*/\1/p' "$tmp/na-rows1.txt")" "$log" \
    || fail "navigation, agents: the announcement is not the label of the row: $(grep announces "$log")"
  block "$tmp/na-layout.txt" 1 | grep -q 'focus pane1 responder pane1' && grep -qx 'responder pane pane1' "$tmp/na-focus.txt" \
    || fail "navigation, agents: Enter did not go to the pane of claude: $(block "$tmp/na-layout.txt" 1) $(cat "$tmp/na-focus.txt")"
  echo "checks: Tab between the spaces and the agents in navigation mode ok"
}

# A full-screen program in a window with one space gets one resize to the right size when the
# mode starts (the sidebar takes its width) and one when it ends. The program counts SIGWINCH,
# and two resizes close together can come as one signal: the check then misses a wrong size
# before the right one. Neither the app nor the core logs a resize of the PTY to count instead.
check navigation navigation-resize
check_navigation_resize() {
  keyboard_vm navigation-resize || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/nv.txt"
  winch_script
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
apptype:perl $tmp/winch.pl
appkey:enter
until:text:SIZE
layout:$tmp/nv.txt
appkey:ctrl+f
appkey:w
wait:0.5
layout:$tmp/nv.txt
appkey:escape
wait:0.5
layout:$tmp/nv.txt
ax:$tmp/nr-ax.txt
quit
STEPS
  grid() { grid_size "$tmp/nv.txt" "$1" pane1; }
  local sizes
  sizes=$(winch_sizes "$tmp/nr-ax.txt")
  [[ $sizes == "SIZE $(grid 1),WINCH $(grid 2),WINCH $(grid 3)," && $(grid 1) == "$(grid 3)" && $(grid 1) != "$(grid 2)" ]] \
    || fail "navigation resize: the program got '$sizes', the grids were '$(grid 1)', '$(grid 2)', '$(grid 3)': $(cat "$tmp/nr-ax.txt")"
  echo "checks: one resize at the start and the end of navigation mode ok"
}
# VoiceOver in the guest (keyboard runs are only in the VM): `on` mutes the sound (the VM plays
# on the speakers of the host) and starts it with no welcome window; `off` quits it, keeps it from
# starting again at the next login, and removes what `on` set. The guest stays muted. Between the
# two, checks.sh calls `off` when it exits (`__on_exit`: a failure, Ctrl-C, the time limit of
# vm.sh), and vm.sh clears the defaults before each run.
voiceover() {
  local n=0
  if [[ $1 == on ]]; then
    __voiceover=1
    osascript -e 'set volume output muted true'
    defaults write com.apple.VoiceOverTraining doNotShowSplashScreen -bool true
    /System/Library/CoreServices/VoiceOver.app/Contents/MacOS/VoiceOverStarter > /dev/null 2>&1
    until pgrep -qx VoiceOver || ((++n > 50)); do sleep 0.2; done
  else
    killall VoiceOver 2> /dev/null || true
    until ! pgrep -qx VoiceOver || ((++n > 50)); do sleep 0.2; done
    defaults write com.apple.universalaccess voiceOverOnOffKey -bool false
    defaults delete com.apple.VoiceOverTraining doNotShowSplashScreen 2> /dev/null || true
    __voiceover=
  fi
}

# With VoiceOver on, the mode posts its announcements (the app's log; what VoiceOver then says is
# not read: its AppleScript needs an Automation grant that the image does not have) and works as
# without it: the keys go through the window server (ui-ax), so VoiceOver could take j, k and the
# digits before the app. VoiceOver drops the keys of its first seconds (the keys of the mode and
# text alike; seen in the VM; 3 s were not always enough), so the driver types text until some of
# it is on screen. Later keys can reach the app late and
# together, and the app announces the row that is selected when it draws: so each key waits for
# what the key before it did. VoiceOver is off again after the run, also after a failure of the
# app.
check navigation navigation-voiceover
check_navigation_voiceover() {
  keyboard_vm navigation-voiceover || return 0
  : > "$PYTTY_CONFIG"
  rm -rf "$PYTTY_STATE_DIR" "$tmp/nv.txt" "$tmp"/nvo-*
  local status=0
  voiceover on
  pgrep -qx VoiceOver || { voiceover off; fail "voiceover: VoiceOver did not start"; }
  (
    keys() {
      until [[ -e $tmp/nvo-ready$1 ]]; do sleep 0.1; done
      "$ui_tool" keys "${@:2}" >> "$tmp/nvo-driver.txt" 2>&1
      touch "$tmp/nvo-done$1"
    }
    until [[ -e $tmp/nvo-listen ]]; do sleep 0.1; done
    until [[ -e $tmp/nvo-heard ]]; do "$ui_tool" keys q q > /dev/null 2>&1; sleep 0.5; done
    keys 1 ctrl+f w
    keys 2 j
    keys 3 k
    keys 4 2
  ) &
  local driver=$!
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || status=$?
until:prompt
until:key:TerminalWindow
core:new_space
until:prompt
core:select_space:1
until:log:tab window of 2 to tab 1
mark:$tmp/nvo-listen
until:text:qq
mark:$tmp/nvo-heard
mark:$tmp/nvo-ready1
waitfile:$tmp/nvo-done1
until:log:sidebar announces Navigate the sidebar
mark:$tmp/nvo-ready2
waitfile:$tmp/nvo-done2
until:log:sidebar announces Space 2,
mark:$tmp/nvo-ready3
waitfile:$tmp/nvo-done3
until:log:sidebar announces Space 1,
sidebar:$tmp/nvo-rows.txt
mark:$tmp/nvo-ready4
waitfile:$tmp/nvo-done4
until:logs:2:tab window of 1 to tab 2
layout:$tmp/nv.txt
focus:$tmp/nvo-focus.txt
ax:$tmp/nvo-ax.txt
notifications:$tmp/nvo-log.txt
quit
STEPS
  pkill -P "$driver" 2>/dev/null || true
  kill "$driver" 2>/dev/null || true
  wait "$driver" 2>/dev/null || true
  voiceover off
  ((status == 0)) || exit "$status"
  ! pgrep -qx VoiceOver || fail "voiceover: VoiceOver is still on"
  [[ $(grep -c '^ok$' "$tmp/nvo-driver.txt") == 4 ]] || fail "voiceover: ui-ax did not type: $(cat "$tmp/nvo-driver.txt")"
  [[ $(nv_selected "$tmp/nvo-rows.txt") == 1 ]] && block "$tmp/nv.txt" 1 | grep -q 'core tabs \[2\]' \
    || fail "voiceover: the mode did not move and go to space 2: $(cat "$tmp/nvo-rows.txt") $(block "$tmp/nv.txt" 1) $(cat "$tmp/nvo-driver.txt" "$tmp/nvo-focus.txt" "$tmp/nvo-ax.txt" "$tmp/nvo-log.txt")"
  [[ $(nv_announced "$tmp/nvo-log.txt") == "S1 2 1 " ]] \
    || fail "voiceover: the announcements were '$(nv_announced "$tmp/nvo-log.txt")': $(cat "$tmp/nvo-log.txt")"
  echo "checks: navigation mode with VoiceOver on ok"
}
