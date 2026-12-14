# Checks of the agents list in the sidebar (ADR 0031, ADR 0034; issue 51, part 5). Sourced by
# checks.sh (group agents: `apps/macos/scripts/vm.sh checks agents`). An agent pane is a link
# named claude to sleep (ADR 0034: on macOS the name that started a program counts), or a
# program that reports its state (OSC 7501) or a status (OSC 21337). Each pane sets its title
# (OSC 0), so the headings are known.
# shellcheck shell=bash

# The folders of the spaces and the link named claude.
agents_files() {
  rm -rf "$KUKKA_STATE_DIR" "$tmp/ag" "$tmp"/ag-*
  mkdir -p "$tmp/ag/alpha" "$tmp/ag/beta" "$tmp/ag/gamma"
  ln -s /bin/sleep "$tmp/ag/claude"
}

# The steps that make the agent panes: claude-a in space alpha and codex-b (waits for the
# user) in space beta of window 1, pi-c (working, with a label) in window 2, which shows its
# sidebar with Show Sidebar. $1: the step that presses Return (enter, or appkey:enter in a
# keyboard run), $2: the step that types.
agents_steps() {
  local enter=$1 type=$2
  cat <<STEPS
${type}cd $tmp/ag/alpha; clear; echo ag-\$((6*7))
$enter
until:text:ag-42
${type}printf '\033]0;claude-a\007'; $tmp/ag/claude 600
$enter
core:new_space
wait:0.5
until:prompt
${type}cd $tmp/ag/beta; clear; echo ag-\$((6*7))
$enter
until:text:ag-42
${type}printf '\033]0;codex-b\007\033]7501;state=blocked:app=codex\033\\\\'; sleep 600
$enter
until:agents:2
core:new_window
until:windows:2
until:prompt
core:toggle_sidebar
${type}cd $tmp/ag/gamma; clear; echo ag-\$((6*7))
$enter
until:text:ag-42
${type}printf '\033]0;pi-c\007\033]21337;status=Waiting\a\033]7501;state=working:app=pi\033\\\\'; sleep 600
$enter
until:agents:3
STEPS
}

# The rows of the agents list: one space hides the sidebar until Show Sidebar; then
# "No agents", the row of claude (no state icon) that goes when claude ends; with two spaces
# the headings name the space, with two windows the window too; the state, the subtitle with
# the OSC 21337 label, the accessible label and the tool tip. A click on a row of a hidden
# space of another window shows that space and brings the window to the front; Next Agent and
# Previous Agent of the Window menu, with no terminal window key, go through the list across
# the windows; a row of the hotkey panel, whose
# click shows the hidden panel. Order of agents and Agents of change the rows.
check agents agents-list
check_agents_list() {
  printf '[hotkey]\nanimation_ms = 0\n' > "$KUKKA_CONFIG"
  agents_files
  "$here/smoke.sh" - <<STEPS
until:prompt
type:cd $tmp/ag/alpha; clear; echo ag-\$((6*7))
enter
until:text:ag-42
layout:$tmp/ag-layout.txt
core:toggle_sidebar
wait:0.4
sidebar:$tmp/ag-none.txt
type:printf '\033]0;claude-a\007'; $tmp/ag/claude 600
enter
until:agents:1
sidebar:$tmp/ag-claude.txt
ctrl:c
until:agents:0
sidebar:$tmp/ag-ended.txt
$(agents_steps enter type:)
sidebar:$tmp/ag-rows.txt
agentclick:1
until:log:activate window 1
wait:0.3
layout:$tmp/ag-layout.txt
menuitem:Window>Next Agent
wait:0.5
layout:$tmp/ag-layout.txt
menuitem:Window>Next Agent
until:log:activate window 2
wait:0.3
layout:$tmp/ag-layout.txt
menuitem:Window>Previous Agent
until:logs:2:activate window 1
wait:0.3
layout:$tmp/ag-layout.txt
hotkey
wait:0.5
target:hotkey
until:prompt
type:printf '\033]0;claude-h\007'; $tmp/ag/claude 600
enter
hotkey:hide
wait:0.5
target:default
until:agents:4
sidebar:$tmp/ag-hotkey.txt
windows:$tmp/ag-hotkey-hidden.txt
agentclick:4
until:log:show hotkey window
wait:0.5
windows:$tmp/ag-hotkey-shown.txt
hotkey:hide
wait:0.5
setconfig:sidebar.agents_sort="priority"
wait:0.5
sidebar:$tmp/ag-priority.txt
setconfig:sidebar.agents_scope="window"
until:agents:2
sidebar:$tmp/ag-window.txt
notifications:$tmp/ag-log.txt
quit
STEPS
  state() { block "$tmp/ag-layout.txt" "$1"; }
  rows() { grep '^agent |' "$tmp/ag-$1.txt" | cut -d'|' -f2-4 | sed 's/ *| */|/g; s/^ //; s/ $//'; }
  state 1 | grep -q ' sidebar false/' || fail "agents: one space showed the sidebar: $(state 1)"
  grep -qx 'agents none' "$tmp/ag-none.txt" || fail "agents: no \"No agents\": $(cat "$tmp/ag-none.txt")"
  grep -qx 'agent | 1 alpha: claude-a | claude | Unknown | current | - | claude, 1 alpha: claude-a | 1 alpha: claude-a / claude' \
    "$tmp/ag-claude.txt" || fail "agents: the row of claude: $(cat "$tmp/ag-claude.txt")"
  grep -qx 'agents none' "$tmp/ag-ended.txt" || fail "agents: the row of claude stayed after it ended: $(cat "$tmp/ag-ended.txt")"
  [[ $(rows rows) == "$(printf '%s\n' 'Window 1 · alpha · 1 alpha: claude-a|claude|Unknown' \
    'Window 1 · beta · 1 beta: codex-b|codex|Needs you' 'Window 2 · 1 gamma: pi-c|pi · Waiting|Working')" ]] \
    || fail "agents: the rows of two spaces and two windows: $(cat "$tmp/ag-rows.txt")"
  grep -q '^agent | Window 1 · beta · 1 beta: codex-b | codex | Needs you | - | - | codex, Needs you, Window 1 · beta · 1 beta: codex-b | Window 1 · beta · 1 beta: codex-b / codex / Needs you$' \
    "$tmp/ag-rows.txt" || fail "agents: the label and the tool tip of codex: $(cat "$tmp/ag-rows.txt")"
  grep -q '^agent | Window 2 · 1 gamma: pi-c | pi · Waiting | Working | current | - | ' \
    "$tmp/ag-rows.txt" || fail "agents: the focused agent in window 2 is not current: $(cat "$tmp/ag-rows.txt")"
  # Where each click and each Next Agent went: window 1 (spaces 1 alpha and 2 beta), window 2.
  state 2 | grep -q '^window 1: .* focus pane1 ' && state 2 | grep -q ' shown 1 sidebar true' \
    || fail "agents: the click on claude did not show its space: $(state 2)"
  state 3 | grep -q '^window 1: .* focus pane2 ' && state 3 | grep -q ' shown 2 sidebar true' \
    || fail "agents: Next Agent did not go to codex: $(state 3)"
  state 4 | grep -q '^window 2: .* focus pane3 ' || fail "agents: Next Agent did not go to pi in window 2: $(state 4)"
  state 5 | grep -q '^window 1: .* focus pane2 ' || fail "agents: Previous Agent did not go back to codex: $(state 5)"
  tail -1 "$tmp/ag-hotkey.txt" | grep -q '^agent | [^|]*1 ~: claude-h | claude | Unknown | - | - | ' \
    || fail "agents: no row of the hotkey panel: $(cat "$tmp/ag-hotkey.txt")"
  grep 'HotkeyPanel' "$tmp/ag-hotkey-hidden.txt" | grep -q 'visible false' \
    && grep 'HotkeyPanel' "$tmp/ag-hotkey-shown.txt" | grep -q 'visible true' \
    || fail "agents: the click did not show the hotkey panel: $(cat "$tmp/ag-hotkey-hidden.txt" "$tmp/ag-hotkey-shown.txt")"
  rows priority | head -1 | grep -q '^Window 1 · beta · 1 beta: codex-b|codex|Needs you$' \
    || fail "agents: Priority did not put codex first: $(cat "$tmp/ag-priority.txt")"
  ! grep -q 'Window' "$tmp/ag-window.txt" || fail "agents: This window named the windows: $(cat "$tmp/ag-window.txt")"
  echo "checks: agents list ok"
}

# With the keyboard (a keyboard run: the windows become key): Next Agent from the Window menu
# and Previous Agent with its chord (⌥⇧↑) go to the other window and give it the keyboard; a
# click of the mouse through the window server on a row of window 2 goes to its pane in
# window 1, and VoiceOver's press of a row (AXPress) to a pane of a hidden space. VoiceOver
# names the rows by their accessible labels. Navigation mode draws its selection on an agent
# row and scrolls it into view in a short window.
check agents agents-keyboard
check_agents_keyboard() {
  keyboard_vm agents-keyboard || return 0
  : > "$KUKKA_CONFIG"
  agents_files
  (
    until [[ -e $tmp/ag-ready1 ]]; do sleep 0.1; done
    "$ui_tool" labels "gamma: pi-c" > "$tmp/ag-labels.txt" 2>&1
    "$ui_tool" click "gamma: pi-c" "codex, Needs you, Window 1 · beta · 1 beta: codex-b" > "$tmp/ag-driver.txt" 2>&1
    touch "$tmp/ag-done1"
    until [[ -e $tmp/ag-ready2 ]]; do sleep 0.1; done
    "$ui_tool" axpress "beta: codex-b" "claude, Window 1 · alpha · 1 alpha: claude-a" >> "$tmp/ag-driver.txt" 2>&1
    touch "$tmp/ag-done2"
  ) &
  local driver=$! status
  KUKKA_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || { status=$?; kill "$driver" 2>/dev/null; exit "$status"; }
until:prompt
until:key:TerminalWindow
$(agents_steps appkey:enter apptype:)
until:key:TerminalWindow
menuitem:Window>Next Agent
wait:0.5
focus:$tmp/ag-focus1.txt
appkey:alt+shift+up
wait:0.5
focus:$tmp/ag-focus2.txt
mark:$tmp/ag-ready1
waitfile:$tmp/ag-done1
wait:0.5
focus:$tmp/ag-focus3.txt
mark:$tmp/ag-ready2
waitfile:$tmp/ag-done2
wait:0.5
focus:$tmp/ag-focus4.txt
layout:$tmp/ag-layout.txt
setframe:100,100,520,230
wait:0.5
core:navigate_sidebar
wait:0.3
appkey:tab
wait:0.3
sidebar:$tmp/ag-nav1.txt
appkey:k
wait:0.3
sidebar:$tmp/ag-nav2.txt
appkey:escape
notifications:$tmp/ag-log.txt
quit
STEPS
  wait "$driver" || true
  local want=(- pane1 pane3 pane2 pane1) i
  for i in 1 2 3 4; do
    grep -qx 'key TerminalWindow' "$tmp/ag-focus$i.txt" && grep -qx "responder pane ${want[i]}" "$tmp/ag-focus$i.txt" \
      || fail "agents keyboard: step $i: not ${want[i]}: $(cat "$tmp/ag-focus$i.txt") (driver: $(cat "$tmp/ag-driver.txt" 2>/dev/null); log: $(cat "$tmp/ag-log.txt"))"
  done
  grep -qx 'AXButton | pi, Working, Window 2 · 1 gamma: pi-c' "$tmp/ag-labels.txt" \
    || fail "agents keyboard: VoiceOver does not name the row of pi: $(cat "$tmp/ag-labels.txt")"
  block "$tmp/ag-layout.txt" 1 | grep -q '^window 1: .* focus pane1 responder pane1' \
    && block "$tmp/ag-layout.txt" 1 | grep -q ' shown 1 sidebar true' \
    || fail "agents keyboard: the press did not show the space of claude: $(cat "$tmp/ag-layout.txt")"
  # Navigation mode: Tab selects the first agent row, k the last one (it wraps), which the
  # short window scrolls into view.
  grep -q '^agent | Window 1 · alpha · 1 alpha: claude-a | [^|]* | [^|]* | current | selected |' "$tmp/ag-nav1.txt" \
    || fail "agents keyboard: Tab did not select the first agent row: $(cat "$tmp/ag-nav1.txt")"
  grep -q '^agent | Window 2 · 1 gamma: pi-c | [^|]* | [^|]* | - | selected |' "$tmp/ag-nav2.txt" \
    || fail "agents keyboard: the last agent row is not selected and in view: $(cat "$tmp/ag-nav2.txt")"
  echo "checks: agents list with the keyboard and the mouse ok"
}

# Settings > Sidebar: Agents of, Order of agents, Agent programs (Add Program) and Show the
# selection while navigating write the config; a program added there makes an agent pane.
agents_settings() {
  dumped > "$tmp/ag-settings.txt"
  ui pick 0 'This window'
  ui pick 1 'Priority'
  ui press 6 # Add Program, after the six Remove buttons
  ui type 6 aider
  ui toggle 0
}
check agents agents-settings
check_agents_settings() {
  : > "$KUKKA_CONFIG"
  agents_files
  drive agents_settings
  settings_run sidebar
  [[ $(cfg agents_scope) == 'agents_scope = "window"' ]] || fail "agents settings: Agents of: $(cat "$KUKKA_CONFIG")"
  [[ $(cfg agents_sort) == 'agents_sort = "priority"' ]] || fail "agents settings: Order of agents: $(cat "$KUKKA_CONFIG")"
  [[ $(cfg agent_programs) == 'agent_programs = ["claude", "codex", "agy", "antigravity", "pi", "opencode", "aider"]' ]] \
    || fail "agents settings: Add Program: $(cat "$KUKKA_CONFIG")"
  [[ $(cfg navigation_follows) == 'navigation_follows = true' ]] || fail "agents settings: the switch: $(cat "$KUKKA_CONFIG")"
  ln -s /bin/sleep "$tmp/ag/aider"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:toggle_sidebar
type:$tmp/ag/aider 600
enter
until:agents:1
sidebar:$tmp/ag-aider.txt
quit
STEPS
  grep -q '^agent | .* | aider | Unknown | current | - | ' "$tmp/ag-aider.txt" || fail "agents settings: aider is no agent: $(cat "$tmp/ag-aider.txt")"
  : > "$KUKKA_CONFIG"
  echo "checks: agents settings ok"
}
