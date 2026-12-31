# Checks of the agents list in the sidebar (ADR 0031, ADR 0034; issue 51, part 5). Sourced by
# checks.sh (group agents: `apps/macos/scripts/vm.sh checks agents`). An agent pane is a link
# named claude to sleep (ADR 0034: on macOS the name that started a program counts), or a
# program that reports its state (OSC 7501) or a status (OSC 21337). Each pane sets its title
# (OSC 0), so the headings are known.
# shellcheck shell=bash

# The folders of the spaces and the link named claude.
agents_files() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp/ag" "$tmp"/ag-*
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
  printf '[hotkey]\nanimation_ms = 0\n[sidebar]\nagents_scope = "all"\n' > "$PYTTY_CONFIG"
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
agentclick:2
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
agentclick:8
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
  grep -qx 'agents none' "$tmp/ag-none.txt" || fail "agents: no \"no agents\": $(cat "$tmp/ag-none.txt")"
  grep -qx 'heading | alpha | alpha' "$tmp/ag-claude.txt" || fail "agents: missing heading row for alpha: $(cat "$tmp/ag-claude.txt")"
  grep -qx 'agent | 1 alpha | claude | Unknown | current | - | claude, 1 alpha: claude-a | 1 alpha: claude-a / claude | sym:· | title:claude-a' \
    "$tmp/ag-claude.txt" || fail "agents: the row of claude: $(cat "$tmp/ag-claude.txt")"
  grep -qx 'agents none' "$tmp/ag-ended.txt" || fail "agents: the row of claude stayed after it ended: $(cat "$tmp/ag-ended.txt")"
  [[ $(grep '^heading |' "$tmp/ag-rows.txt") == "$(printf '%s\n' \
    'heading | Window 1 · alpha | Window 1 · alpha' \
    'heading | Window 1 · beta | Window 1 · beta' \
    'heading | Window 2 · gamma | Window 2 · gamma')" ]] \
    || fail "agents: the heading rows of two spaces and two windows: $(cat "$tmp/ag-rows.txt")"
  [[ $(rows rows) == "$(printf '%s\n' '1 alpha|claude|Unknown' \
    '1 beta|codex|Needs you' '1 gamma|pi · Waiting|Working')" ]] \
    || fail "agents: the rows of two spaces and two windows: $(cat "$tmp/ag-rows.txt")"
  grep -qx 'agent | 1 beta | codex | Needs you | - | - | codex, Needs you, Window 1 · beta · 1 beta: codex-b | Window 1 · beta · 1 beta: codex-b / codex / Needs you | sym:× | bold | title:codex-b' \
    "$tmp/ag-rows.txt" || fail "agents: the label, symbol, bold and tool tip of codex: $(cat "$tmp/ag-rows.txt")"
  grep -q '^agent | 1 gamma | pi · Waiting | Working | current | - | ' \
    "$tmp/ag-rows.txt" || fail "agents: the focused agent in window 2 is not current: $(cat "$tmp/ag-rows.txt")"
  # Where each click and each Next Agent went: window 1 (spaces 1 alpha and 2 beta), window 2.
  state 2 | grep -q '^window 1: .* focus pane1 ' && state 2 | grep -q ' shown 1 sidebar true' \
    || fail "agents: the click on claude did not show its space: $(state 2)"
  state 3 | grep -q '^window 1: .* focus pane2 ' && state 3 | grep -q ' shown 2 sidebar true' \
    || fail "agents: Next Agent did not go to codex: $(state 3)"
  state 4 | grep -q '^window 2: .* focus pane3 ' || fail "agents: Next Agent did not go to pi in window 2: $(state 4)"
  state 5 | grep -q '^window 1: .* focus pane2 ' || fail "agents: Previous Agent did not go back to codex: $(state 5)"
  grep -qx 'heading | Hotkey Window | Hotkey Window' "$tmp/ag-hotkey.txt" \
    || fail "agents: missing Hotkey Window heading: $(cat "$tmp/ag-hotkey.txt")"
  tail -1 "$tmp/ag-hotkey.txt" | grep -q '^agent | 1 ~ | claude | Unknown | - | - | .*title:claude-h$' \
    || fail "agents: no row of the hotkey panel: $(cat "$tmp/ag-hotkey.txt")"
  grep 'HotkeyPanel' "$tmp/ag-hotkey-hidden.txt" | grep -q 'visible false' \
    && grep 'HotkeyPanel' "$tmp/ag-hotkey-shown.txt" | grep -q 'visible true' \
    || fail "agents: the click did not show the hotkey panel: $(cat "$tmp/ag-hotkey-hidden.txt" "$tmp/ag-hotkey-shown.txt")"
  ! grep -q '^heading |' "$tmp/ag-priority.txt" || fail "agents: Priority should have no heading rows: $(cat "$tmp/ag-priority.txt")"
  grep -qx 'tier-divider' "$tmp/ag-priority.txt" || fail "agents: Priority missing tier-divider between attention and non-attention rows: $(cat "$tmp/ag-priority.txt")"
  grep '^agent |' "$tmp/ag-priority.txt" | head -1 | grep -q '^agent | beta 1 | codex | Needs you | .* | sym:× | bold | title:codex-b$' \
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
  printf '[sidebar]\nagents_scope = "all"\n' > "$PYTTY_CONFIG"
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
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS || { status=$?; kill "$driver" 2>/dev/null; exit "$status"; }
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
  # Navigation mode: Tab selects the first agent row (skipping heading rows), k the last one
  # (it wraps), which the short window scrolls into view.
  grep -q '^agent | 1 alpha | [^|]* | [^|]* | current | selected | claude, Window 1 · alpha · 1 alpha: claude-a ' "$tmp/ag-nav1.txt" \
    || fail "agents keyboard: Tab did not select the first agent row: $(cat "$tmp/ag-nav1.txt")"
  grep -q '^agent | 1 gamma | [^|]* | [^|]* | - | selected | pi, Working, Window 2 · 1 gamma: pi-c ' "$tmp/ag-nav2.txt" \
    || fail "agents keyboard: the last agent row is not selected and in view: $(cat "$tmp/ag-nav2.txt")"
  echo "checks: agents list with the keyboard and the mouse ok"
}

# Settings > Sidebar: Agents of, Order of agents, Agent programs (Add Program) and Show the
# selection while navigating write the config; a program added there makes an agent pane.
agents_settings() {
  dumped > "$tmp/ag-settings.txt"
  ui pick 1 'This window'  # after Show
  ui pick 2 'Priority'
  ui press 8 # Add Program, after the stepper of Width and the six Remove buttons
  ui type 7 aider  # after Width and the six programs
  ui toggle 0
}
check agents agents-settings
check_agents_settings() {
  : > "$PYTTY_CONFIG"
  agents_files
  drive agents_settings
  settings_run sidebar
  [[ $(cfg agents_scope) == 'agents_scope = "window"' ]] || fail "agents settings: Agents of: $(cat "$PYTTY_CONFIG")"
  [[ $(cfg agents_sort) == 'agents_sort = "priority"' ]] || fail "agents settings: Order of agents: $(cat "$PYTTY_CONFIG")"
  [[ $(cfg agent_programs) == 'agent_programs = ["claude", "codex", "agy", "antigravity", "pi", "opencode", "aider"]' ]] \
    || fail "agents settings: Add Program: $(cat "$PYTTY_CONFIG")"
  [[ $(cfg navigation_follows) == 'navigation_follows = true' ]] || fail "agents settings: the switch: $(cat "$PYTTY_CONFIG")"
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
  : > "$PYTTY_CONFIG"
  echo "checks: agents settings ok"
}

# Herdr sidebar look (issue 54): terminal background + window opacity, monospace font from
# [font], live reload on light/dark colour scheme change, state symbols and bold attention.
check agents sidebar-look
check_sidebar_look() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/sl-*
  printf '[theme]\nappearance = "dark"\ndark = "pytty-dark"\nlight = "solarized-light"\n[font]\nsize = 14\n[sidebar]\nagents_scope = "all"\n' > "$PYTTY_CONFIG"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:toggle_sidebar
wait:0.3
sidebarinfo:$tmp/sl-dark.txt
setconfig:theme.appearance="light"
setconfig:window.opacity=0.85
setconfig:font.family="Menlo"
wait:0.5
sidebarinfo:$tmp/sl-light.txt
quit
STEPS
  grep -q '^bg #15191f alpha 1.00$' "$tmp/sl-dark.txt" || fail "sidebar-look: dark bg: $(cat "$tmp/sl-dark.txt")"
  grep -q '^dividers h #dcdcdc@0.20 v #3d4045@1.00$' "$tmp/sl-dark.txt" || fail "sidebar-look: dark dividers: $(cat "$tmp/sl-dark.txt")"
  grep -qE '^font (SF Mono|Menlo) 14.0$' "$tmp/sl-dark.txt" || fail "sidebar-look: default monospace font: $(cat "$tmp/sl-dark.txt")"
  grep -q '^bg #fdf6e3 alpha 0.85$' "$tmp/sl-light.txt" || fail "sidebar-look: light solarized bg/opacity: $(cat "$tmp/sl-light.txt")"
  grep -q '^dividers h #657b83@0.20 v #dfddd0@0.85$' "$tmp/sl-light.txt" || fail "sidebar-look: light dividers: $(cat "$tmp/sl-light.txt")"
  grep -q '^font Menlo 14.0$' "$tmp/sl-light.txt" || fail "sidebar-look: reloaded Menlo font: $(cat "$tmp/sl-light.txt")"
  echo "checks: sidebar look (colours, opacity, font reload) ok"
}

# Horizontal divider between spaces and agents (issue 54): default 5-row gap, shorter gap in a
# short window, drag + core limits + double-click reset, persistence across toggle/restore,
# new window starts at default, space drag over agents heading ignores scrolled-out rows.
check agents sidebar-divider
check_sidebar_divider() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/sd-*
  printf '[sidebar]\nagents_scope = "all"\n' > "$PYTTY_CONFIG"
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_space
wait:0.4
until:prompt
sidebarinfo:$tmp/sd-default.txt
resize:740x140
wait:0.3
sidebarinfo:$tmp/sd-short.txt
resize:740x480
wait:0.3
sidebardivider:280
wait:0.3
sidebarinfo:$tmp/sd-dragged.txt
core:toggle_sidebar
wait:0.2
core:toggle_sidebar
wait:0.3
sidebarinfo:$tmp/sd-reopened.txt
core:new_window
until:windows:2
until:prompt
core:toggle_sidebar
wait:0.3
sidebarinfo:$tmp/sd-newwin.txt
core:close_window
wait:0.3
sidebardivider:reset
wait:0.3
sidebarinfo:$tmp/sd-reset.txt
sidebardivider:260
wait:0.2
quit:keep
STEPS
  "$here/smoke.sh" - <<STEPS
until:prompt
wait:0.3
sidebarinfo:$tmp/sd-restored.txt
core:new_space
wait:0.3
core:new_space
wait:0.3
core:new_space
wait:0.3
core:new_space
wait:0.3
core:new_space
wait:0.3
sidebardivider:70
wait:0.3
sidebar:$tmp/sd-before-drag.txt
sidebardragtoagents:1
wait:0.3
sidebar:$tmp/sd-after-drag.txt
quit
STEPS
  div_y() { sed -n 's/^divider y \([0-9]*\) share \([0-9]*\) .*/\1 \2/p' "$1"; }
  read -r def_y def_s < <(div_y "$tmp/sd-default.txt")
  read -r short_y short_s < <(div_y "$tmp/sd-short.txt")
  read -r drag_y drag_s < <(div_y "$tmp/sd-dragged.txt")
  read -r reopen_y reopen_s < <(div_y "$tmp/sd-reopened.txt")
  read -r new_y new_s < <(div_y "$tmp/sd-newwin.txt")
  read -r reset_y reset_s < <(div_y "$tmp/sd-reset.txt")
  read -r rest_y rest_s < <(div_y "$tmp/sd-restored.txt")
  ((def_s == 0 && def_y > 120)) || fail "sidebar-divider: default gap unexpected: $(cat "$tmp/sd-default.txt")"
  ((short_s == 0 && short_y < def_y)) || fail "sidebar-divider: short window did not shrink gap: def=$def_y short=$short_y"
  ((drag_s >= 100 && drag_s <= 900 && drag_y > def_y + 40)) || fail "sidebar-divider: drag did not move divider: $(cat "$tmp/sd-dragged.txt")"
  ((reopen_s == drag_s)) || fail "sidebar-divider: toggle sidebar lost share: $drag_s vs $reopen_s"
  ((new_s == 0)) || fail "sidebar-divider: new window did not start at 0: $(cat "$tmp/sd-newwin.txt")"
  ((reset_s == 0 && reset_y == def_y)) || fail "sidebar-divider: double-click did not reset: $(cat "$tmp/sd-reset.txt")"
  ((rest_s >= 100 && rest_s <= 900)) || fail "sidebar-divider: restore lost share: $(cat "$tmp/sd-restored.txt")"
  diff -u "$tmp/sd-before-drag.txt" "$tmp/sd-after-drag.txt" \
    || fail "sidebar-divider: dragging space over agents heading moved a space"
  echo "checks: sidebar divider (gap, drag, reset, restore, drop guard) ok"
}

# The tab bar stays for a space with one tab while another space has two, so that the sidebar
# and the panes do not move at a space change. It goes when no space has two tabs, and the
# choice that AppKit saves for Show Tab Bar does not change.
check agents steady-tab-bar
check_steady_tab_bar() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/stb-*
  : > "$PYTTY_CONFIG"
  local saved
  saved=$(defaults read com.perkelelabs.PyTTY 2> /dev/null | grep NSWindowTabbingShoudShowTabBarKey || true)
  "$here/smoke.sh" - <<STEPS
until:prompt
core:new_space
wait:0.4
until:prompt
windowinfo:$tmp/stb-single.txt
core:new_tab
until:tabs:2
until:prompt
wait:0.6
windowinfo:$tmp/stb-two.txt
core:select_space:1
wait:0.8
windowinfo:$tmp/stb-one-of-two.txt
core:select_space:2
wait:0.8
windowinfo:$tmp/stb-back.txt
core:close_tab
until:tabs:1
wait:0.8
windowinfo:$tmp/stb-closed.txt
core:select_space:1
wait:0.8
windowinfo:$tmp/stb-end.txt
quit
STEPS
  bar() { sed -n 's/^  tabbar \(.*\)$/\1/p' "$tmp/stb-$1.txt" | head -1; }
  [[ $(bar single) == "false "* ]] || fail "steady-tab-bar: a bar with one tab in each space: $(bar single)"
  [[ $(bar two) == "true "* ]] || fail "steady-tab-bar: no bar with two tabs: $(bar two)"
  [[ $(bar one-of-two) == "$(bar two)" ]] || fail "steady-tab-bar: the space with one tab: $(bar one-of-two), with two: $(bar two)"
  [[ $(bar back) == "$(bar two)" ]] || fail "steady-tab-bar: back in the space with two tabs: $(bar back), before: $(bar two)"
  [[ $(bar closed) == "$(bar single)" ]] || fail "steady-tab-bar: the second tab closed: $(bar closed), first: $(bar single)"
  [[ $(bar end) == "$(bar single)" ]] || fail "steady-tab-bar: the other space at the end: $(bar end), first: $(bar single)"
  [[ $(defaults read com.perkelelabs.PyTTY 2> /dev/null | grep NSWindowTabbingShoudShowTabBarKey || true) == "$saved" ]] \
    || fail "steady-tab-bar: the saved choice of Show Tab Bar changed"
  echo "checks: steady tab bar ok"
}

# The tab of an agent row moves to a space with a drag of the row and with its menu, also when
# the tab is in a space that does not show; a drop on its own space moves nothing.
check agents agents-move
check_agents_move() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/am*
  printf '[hotkey]\nanimation_ms = 0\n[sidebar]\nagents_scope = "all"\nagents_sort = "priority"\n' > "$PYTTY_CONFIG"
  agents_files
  "$here/smoke.sh" - <<STEPS
until:prompt
core:toggle_sidebar
core:new_tab
until:tabs:2
until:prompt
type:printf '\033]0;codex-b\007\033]7501;state=blocked:app=codex\033\\\\'; sleep 600
enter
until:agents:1
wait:0.3
agentmenu:1:$tmp/am-one.txt
core:new_space
wait:0.5
until:prompt
agentmenu:1:$tmp/am-two.txt
layout:$tmp/am.txt
agentdrag:1:1
wait:0.5
layout:$tmp/am.txt
agenthold:1:1
agentdraginfo:$tmp/am-own.txt
snapshot:$tmp/am-own.png
agenthold:1:2
agentdraginfo:$tmp/am-hold.txt
snapshot:$tmp/am-hold.png
agentdrop:1:2
agentdraginfo:$tmp/am-dropped.txt
wait:0.6
layout:$tmp/am.txt
agentpick:1:Move to Space > 1
agentmenu:1:$tmp/am-back.txt
wait:0.6
layout:$tmp/am.txt
quit
STEPS
  am() { block "$tmp/am.txt" "$1" | grep '^  spaces '; }
  grep -qx 'Move to Space > Needs 2 or more spaces (disabled)' "$tmp/am-one.txt" \
    || fail "agents-move: the menu with one space: $(cat "$tmp/am-one.txt")"
  grep -q '^Move to Space > 2 ' "$tmp/am-two.txt" && [[ $(wc -l < "$tmp/am-two.txt") -eq 1 ]] \
    || fail "agents-move: the menu with two spaces: $(cat "$tmp/am-two.txt")"
  am 1 | grep -q ':\[1, 2\] .*:\[3\] shown' || fail "agents-move: the start: $(am 1)"
  [[ $(am 2) == "$(am 1)" ]] || fail "agents-move: a drop on its own space moved the tab: $(am 2)"
  grep -qx 'image true dimmed \[1\] target \[\] takes \[2\] refuses \[1\]' "$tmp/am-own.txt" \
    || fail "agents-move: the drag does not show the spaces that take the tab: $(cat "$tmp/am-own.txt")"
  grep -qx 'image true dimmed \[1\] target \[2\] takes \[\] refuses \[1\]' "$tmp/am-hold.txt" \
    || fail "agents-move: the drag does not show: $(cat "$tmp/am-hold.txt")"
  grep -qx 'image false dimmed \[\] target \[\] takes \[\] refuses \[\]' "$tmp/am-dropped.txt" \
    || fail "agents-move: the drag still shows after the drop: $(cat "$tmp/am-dropped.txt")"
  am 3 | grep -q ':\[1\] .*:\[3, 2\] shown' || fail "agents-move: the drag did not move the tab: $(am 3)"
  am 4 | grep -q ':\[1, 2\] .*:\[3\] shown' || fail "agents-move: the menu did not move the tab: $(am 4) ($(cat "$tmp/am-back.txt"))"
  echo "checks: an agent row moves its tab to a space ok"
}

# Sort label, View menu item, heading click and Show Spaces button (issue 54).
check agents sidebar-sort-and-button
check_sidebar_sort_and_button() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/ss-*
  printf '[hotkey]\nanimation_ms = 0\n[sidebar]\nagents_scope = "all"\n' > "$PYTTY_CONFIG"
  agents_files
  "$here/smoke.sh" - <<STEPS
until:prompt
sidebarinfo:$tmp/ss-hidden.txt
showspaces
wait:0.3
sidebarinfo:$tmp/ss-shown.txt
showspaces
wait:0.3
sidebarinfo:$tmp/ss-hidden2.txt
core:new_space
wait:0.4
until:prompt
sidebarinfo:$tmp/ss-two.txt
core:toggle_sidebar
wait:0.3
sidebarinfo:$tmp/ss-off.txt
core:new_space
wait:0.4
until:prompt
sidebarinfo:$tmp/ss-after-new.txt
sidebarnewspace
wait:0.4
until:prompt
sidebar:$tmp/ss-plus.txt
type:printf '\033]0;claude-a\007'; $tmp/ag/claude 600
enter
until:agents:1
sidebar:$tmp/ss-grouped.txt
menu:$tmp/ss-menu-grouped.txt
sidebarsort
wait:0.3
sidebarinfo:$tmp/ss-priority-info.txt
sidebar:$tmp/ss-priority.txt
menu:$tmp/ss-menu-priority.txt
palette:Sort Agents by Priority
wait:0.3
paletterun
wait:0.3
sidebarinfo:$tmp/ss-palette.txt
agentclick:1
wait:0.3
hotkey
wait:0.4
target:hotkey
until:prompt
sidebarinfo:$tmp/ss-hotkey.txt
hotkey:hide
target:default
quit
STEPS
  grep -qx 'showSpaces shown pressed false axLabel Show Spaces toolTip Show Spaces' "$tmp/ss-hidden.txt" \
    || fail "sidebar-button: initial hidden state: $(cat "$tmp/ss-hidden.txt")"
  grep -qx 'showSpaces shown pressed true axLabel Show Spaces toolTip Hide Spaces' "$tmp/ss-shown.txt" \
    || fail "sidebar-button: click did not show/press: $(cat "$tmp/ss-shown.txt")"
  grep -qx 'showSpaces shown pressed false axLabel Show Spaces toolTip Show Spaces' "$tmp/ss-hidden2.txt" \
    || fail "sidebar-button: second click did not hide/release: $(cat "$tmp/ss-hidden2.txt")"
  grep -qx 'showSpaces shown pressed true axLabel Show Spaces toolTip Hide Spaces' "$tmp/ss-two.txt" \
    || fail "sidebar-button: two spaces did not press button: $(cat "$tmp/ss-two.txt")"
  grep -qx 'showSpaces shown pressed false axLabel Show Spaces toolTip Show Spaces' "$tmp/ss-off.txt" \
    || fail "sidebar-button: toggle_sidebar off did not release button: $(cat "$tmp/ss-off.txt")"
  grep -qx 'showSpaces shown pressed true axLabel Show Spaces toolTip Hide Spaces' "$tmp/ss-after-new.txt" \
    || fail "sidebar-button: New Space did not reopen hidden sidebar: $(cat "$tmp/ss-after-new.txt")"
  grep -qx 'newSpace axLabel New Space toolTip New Space' "$tmp/ss-after-new.txt" \
    || fail "sidebar-button: the + of the spaces heading: $(cat "$tmp/ss-after-new.txt")"
  [[ $(grep -cE '^[0-9]+ \| ' "$tmp/ss-plus.txt") -eq 4 ]] \
    || fail "sidebar-button: the + of the spaces heading made no space: $(cat "$tmp/ss-plus.txt")"
  grep -qx 'showSpaces none' "$tmp/ss-hotkey.txt" \
    || fail "sidebar-button: hotkey panel has Show Spaces button: $(cat "$tmp/ss-hotkey.txt")"
  grep -qx 'sort grouped axLabel Order of agents axValue grouped toolTip Order of agents: grouped' "$tmp/ss-after-new.txt" \
    || fail "sidebar-sort: initial sort label/ax: $(cat "$tmp/ss-after-new.txt")"
  grep -q '^heading |' "$tmp/ss-grouped.txt" || fail "sidebar-sort: grouped missing heading: $(cat "$tmp/ss-grouped.txt")"
  grep -qx 'sort priority axLabel Order of agents axValue priority toolTip Order of agents: priority' "$tmp/ss-priority-info.txt" \
    || fail "sidebar-sort: click did not switch to priority: $(cat "$tmp/ss-priority-info.txt")"
  ! grep -q '^heading |' "$tmp/ss-priority.txt" || fail "sidebar-sort: priority still has heading: $(cat "$tmp/ss-priority.txt")"
  awk '/^View$/,/^Window$/' "$tmp/ss-menu-grouped.txt" | grep -A 1 'Show Sidebar' | grep -q 'Sort Agents by Priority$' \
    || fail "sidebar-sort: View menu missing Sort Agents by Priority after Show Sidebar: $(awk '/^View$/,/^Window$/' "$tmp/ss-menu-grouped.txt")"
  awk '/^View$/,/^Window$/' "$tmp/ss-menu-priority.txt" | grep -q 'Sort Agents by Priority (on)' \
    || fail "sidebar-sort: View menu item not checked in priority order: $(awk '/^View$/,/^Window$/' "$tmp/ss-menu-priority.txt")"
  grep -qx 'sort grouped axLabel Order of agents axValue grouped toolTip Order of agents: grouped' "$tmp/ss-palette.txt" \
    || fail "sidebar-sort: palette did not toggle back to grouped: $(cat "$tmp/ss-palette.txt")"
  echo "checks: sidebar sort label, View menu and Show Spaces button ok"
}

# Seen rule and `pytty report` on macOS (issue 54, keyboard run so the focused pane is in view).
check agents sidebar-seen-and-report
check_sidebar_seen_and_report() {
  keyboard_vm sidebar-seen-and-report || return 0
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/sr-*
  printf '[sidebar]\nagents_scope = "all"\nagent_programs = ["sleep"]\n' > "$PYTTY_CONFIG"
  local cli="$PYTTY_APP/Contents/Resources/bin/pytty"
  PYTTY_SMOKE_KEYBOARD=1 "$here/smoke.sh" - <<STEPS
until:prompt
until:key:TerminalWindow
core:toggle_sidebar
apptype:sleep 2; printf '\033]7501;state=done\033\\\\'; sleep 600
appkey:enter
core:new_tab
until:panes:2
wait:2.5
sidebar:$tmp/sr-done-bg.txt
core:previous_tab
wait:0.4
sidebar:$tmp/sr-done-seen.txt
appkey:ctrl+c
wait:0.4
apptype:printf '\033]7501;state=done\033\\\\'; sleep 600
appkey:enter
wait:0.6
sidebar:$tmp/sr-done-inview.txt
appkey:ctrl+c
wait:0.4
apptype:sleep 1.5; printf '\033]7501;state=error\033\\\\'; sleep 600
appkey:enter
core:next_tab
wait:2
sidebar:$tmp/sr-err-bg.txt
core:previous_tab
wait:0.4
sidebar:$tmp/sr-err-inview.txt
apptype:x
wait:0.4
sidebar:$tmp/sr-err-typed.txt
appkey:ctrl+c
wait:0.4
apptype:$cli report --state working; while [ ! -e $tmp/sr-do-clear ]; do sleep 0.1; done; $cli report --state clear; read x
appkey:enter
wait:0.6
sidebar:$tmp/sr-rep-working.txt
mark:$tmp/sr-do-clear
wait:0.6
sidebar:$tmp/sr-rep-clear.txt
appkey:ctrl+c
wait:0.4
apptype:sleep 1.5; $cli report --state done; sleep 600
appkey:enter
core:next_tab
wait:2
sidebar:$tmp/sr-rep-done.txt
core:previous_tab
wait:0.4
sidebar:$tmp/sr-rep-seen.txt
quit
STEPS
  grep -q 'Finished | .* | sym:✓ | bold' "$tmp/sr-done-bg.txt" \
    || fail "seen: background done did not show ✓ bold: $(cat "$tmp/sr-done-bg.txt")"
  grep -q 'Idle | current | .* | sym:○' "$tmp/sr-done-seen.txt" && ! grep -q 'sym:✓' "$tmp/sr-done-seen.txt" \
    || fail "seen: bringing done pane into view did not turn it to ○: $(cat "$tmp/sr-done-seen.txt")"
  grep -q 'Finished | current | .* | sym:✓ | bold' "$tmp/sr-done-inview.txt" \
    || fail "seen: done while in view did not stay ✓ bold: $(cat "$tmp/sr-done-inview.txt")"
  grep -q 'Failed | .* | sym:! | bold' "$tmp/sr-err-bg.txt" \
    || fail "seen: background error did not show ! bold: $(cat "$tmp/sr-err-bg.txt")"
  grep -q 'Failed | current | .* | sym:! | bold' "$tmp/sr-err-inview.txt" \
    || fail "seen: error did not stay after coming into view: $(cat "$tmp/sr-err-inview.txt")"
  ! grep -q 'sym:!' "$tmp/sr-err-typed.txt" \
    || fail "seen: typing did not end error: $(cat "$tmp/sr-err-typed.txt")"
  grep -q 'Working | current | .* | sym:●' "$tmp/sr-rep-working.txt" \
    || fail "report: --state working did not show ●: $(cat "$tmp/sr-rep-working.txt")"
  grep -qx 'agents none' "$tmp/sr-rep-clear.txt" \
    || fail "report: --state clear did not clear agent row: $(cat "$tmp/sr-rep-clear.txt")"
  grep -q 'Finished | .* | sym:✓ | bold' "$tmp/sr-rep-done.txt" \
    || fail "report: background --state done did not show ✓ bold: $(cat "$tmp/sr-rep-done.txt")"
  grep -q 'Idle | current | .* | sym:○' "$tmp/sr-rep-seen.txt" && ! grep -q 'sym:✓' "$tmp/sr-rep-seen.txt" \
    || fail "report: viewing done pane did not turn ✓ to ○: $(cat "$tmp/sr-rep-seen.txt")"
  echo "checks: seen rule and pytty report ok"
}

# Option B priority layout, 2-tier divider, grouped padding, dark/light selection contrast,
# narrow sidebar width, and runtime sort switching (issue 63).
check agents agents-priority-layout
check_agents_priority_layout() {
  rm -rf "$PYTTY_STATE_DIR" "$tmp"/ap-*
  agents_files
  ln -s /bin/sleep "$tmp/ag/agy"
  printf '[theme]\nappearance = "dark"\ndark = "pytty-dark"\nlight = "solarized-light"\n[font]\nsize = 14\n[sidebar]\nagents_scope = "all"\nagents_sort = "priority"\n' > "$PYTTY_CONFIG"
  "$here/smoke.sh" - <<STEPS
until:prompt
type:cd $tmp/ag/alpha; clear; echo ag-\$((6*7))
enter
until:text:ag-42
type:printf '\033]0;Fix long task title for priority wrapping check\007\033]7501;state=blocked:app=codex\033\\\\'; sleep 600
enter
core:new_space
wait:0.4
until:prompt
type:cd $tmp/ag/beta; clear; echo ag-\$((6*7))
enter
until:text:ag-42
type:printf '\033]0;Claude Code\007\033]7501;state=error:app=claude\033\\\\'; sleep 600
enter
core:new_space
wait:0.4
until:prompt
type:cd $tmp/ag/gamma; clear; echo ag-\$((6*7))
enter
until:text:ag-42
type:printf '\033]0;Refactor worker pool\007\033]21337;status=Waiting\a\033]7501;state=working:app=pi\033\\\\'; sleep 600
enter
core:new_tab
wait:0.4
until:prompt
type:cd $tmp/ag/gamma; clear; echo ag-\$((6*7))
enter
until:text:ag-42
type:printf '\033]0;agy\007\033]7501;state=idle:app=agy\033\\\\'; sleep 600
enter
until:agents:4
wait:0.3
agentclick:2
wait:0.3
sidebar:$tmp/ap-dark-r2.txt
sidebarinfo:$tmp/ap-dark-r2-info.txt
agentclick:3
wait:0.3
sidebarinfo:$tmp/ap-dark-r3-info.txt
setconfig:theme.appearance="light"
wait:0.5
sidebarinfo:$tmp/ap-light-r3-info.txt
agentclick:2
wait:0.3
sidebarinfo:$tmp/ap-light-r2-info.txt
sidebarwidth:140
wait:0.3
sidebarinfo:$tmp/ap-narrow-info.txt
sidebarwidth:220
wait:0.3
sidebarsort
wait:0.3
sidebar:$tmp/ap-grouped.txt
sidebarinfo:$tmp/ap-grouped-info.txt
sidebarsort
wait:0.3
sidebar:$tmp/ap-priority-back.txt
sidebarinfo:$tmp/ap-priority-back-info.txt
core:new_window
until:windows:2
until:prompt
core:toggle_sidebar
setconfig:sidebar.agents_scope="window"
wait:0.3
type:printf '\033]0;solo task\007\033]7501;state=working:app=pi\033\\\\'; sleep 600
enter
until:agents:1
wait:0.3
sidebar:$tmp/ap-onetier.txt
sidebarinfo:$tmp/ap-onetier-info.txt
quit
STEPS
  python3 - "$tmp" <<'PY' || fail "agents-priority-layout checks failed"
import re, sys

tmp = sys.argv[1]

def read(name):
    with open(f"{tmp}/{name}") as f:
        return f.read()

def parse_info(text):
    info = {"rows": {}}
    for line in text.splitlines():
        if line.startswith("width "):
            m = re.match(r"width (\d+) min (\d+) lineH (\d+) secLineH (\d+)", line)
            info["width"] = int(m.group(1))
            info["min"] = int(m.group(2))
            info["lineH"] = int(m.group(3))
            info["secLineH"] = int(m.group(4))
        elif line.startswith("colors "):
            m = re.match(r"colors fg (#[0-9a-f]+) dim (#[0-9a-f]+) selFg (#[0-9a-f]+) tier (#[0-9a-f]+)@([0-9.]+)", line)
            info["fg"] = m.group(1)
            info["dim"] = m.group(2)
            info["selFg"] = m.group(3)
            info["tierColor"] = m.group(4)
            info["tierAlpha"] = float(m.group(5))
        elif line.startswith("tierDivider "):
            if line == "tierDivider none":
                info["tierDivider"] = None
            else:
                m = re.match(r"tierDivider before (\d+) rect (-?\d+),(-?\d+),(-?\d+),(-?\d+)", line)
                info["tierDivider"] = (int(m.group(1)), tuple(int(m.group(i)) for i in range(2, 6)))
        elif line.startswith("agentRow "):
            m = re.match(
                r"agentRow (\d+) mode (\S+) rect (-?\d+),(-?\d+),(-?\d+),(-?\d+) current (true|false) selected (true|false)"
                r" \| primary (.*?) \| pLines (\d+) pWraps (true|false) pBold (true|false) pPt ([0-9.]+) pFg (\S+) pRect (-?\d+),(-?\d+),(-?\d+),(-?\d+)"
                r" \| program (.*?) \| prPt ([0-9.]+) prFg (\S+) prRect (-?\d+),(-?\d+),(-?\d+),(-?\d+)"
                r" \| secondary (.*?) \| sLines (\d+) sWraps (true|false) sPt ([0-9.]+) sFg (\S+) sRect (-?\d+),(-?\d+),(-?\d+),(-?\d+)"
                r" \| symRect (-?\d+),(-?\d+),(-?\d+),(-?\d+)$",
                line,
            )
            assert m, f"unparsed agentRow: {line}"
            idx = int(m.group(1))
            info["rows"][idx] = {
                "mode": m.group(2),
                "rect": tuple(int(m.group(i)) for i in range(3, 7)),
                "current": m.group(7) == "true",
                "selected": m.group(8) == "true",
                "primary": m.group(9),
                "pLines": int(m.group(10)),
                "pWraps": m.group(11) == "true",
                "pBold": m.group(12) == "true",
                "pPt": float(m.group(13)),
                "pFg": m.group(14),
                "pRect": tuple(int(m.group(i)) for i in range(15, 19)),
                "program": m.group(19),
                "prPt": float(m.group(20)),
                "prFg": m.group(21),
                "prRect": tuple(int(m.group(i)) for i in range(22, 26)),
                "secondary": m.group(26),
                "sLines": int(m.group(27)),
                "sWraps": m.group(28) == "true",
                "sPt": float(m.group(29)),
                "sFg": m.group(30),
                "sRect": tuple(int(m.group(i)) for i in range(31, 35)),
                "symRect": tuple(int(m.group(i)) for i in range(35, 39)),
            }
    return info

# 1. Dark theme, row 2 selected (1-line attention row above divider).
dark_r2_txt = read("ap-dark-r2.txt")
assert "\ntier-divider\n" in dark_r2_txt, f"missing tier-divider:\n{dark_r2_txt}"
dark_r2 = parse_info(read("ap-dark-r2-info.txt"))
r1, r2, r3, r4 = (dark_r2["rows"][i] for i in (1, 2, 3, 4))

# Row 1: priority-2 (Blocked, bold wrapped title on top, dim metadata below).
assert r1["mode"] == "priority-2", r1
assert r1["primary"] == "Fix long task title for priority wrapping check", r1
assert r1["pLines"] == 2 and r1["pWraps"] and r1["pBold"], r1
assert r1["secondary"] == "alpha 1 · codex", r1
assert r1["sLines"] == 1 and not r1["sWraps"], r1
assert abs(r1["sPt"] - 14.0 * 0.92) < 0.2, r1
assert r1["sFg"] == dark_r2["dim"], (r1["sFg"], dark_r2["dim"])
assert r1["program"] == "-", r1
assert r1["symRect"][1] == 4 and r1["pRect"][1] == 4, r1
assert r1["sRect"][1] - (r1["pRect"][1] + r1["pRect"][3]) == 2, r1

# Row 2: priority-1 (Error, redundant "Claude Code" suppressed -> compact 1-line, selected).
assert r2["mode"] == "priority-1" and r2["current"], r2
assert r2["primary"] == "beta 1" and r2["pLines"] == 1 and not r2["pWraps"] and r2["pBold"], r2
assert r2["program"] == "claude" and abs(r2["prPt"] - 14.0 * 0.92) < 0.2, r2
assert r2["prFg"] == dark_r2["selFg"], (r2["prFg"], dark_r2["selFg"])
assert r2["secondary"] == "-", r2
assert r2["rect"][3] == dark_r2["lineH"] + 8, (r2["rect"], dark_r2["lineH"])
# Spacing between row 1 and row 2 is 2 pt.
assert r2["rect"][1] - (r1["rect"][1] + r1["rect"][3]) == 2, (r1["rect"], r2["rect"])

# Tier divider strictly between row 2 and row 3 (outside both row bounds).
td = dark_r2["tierDivider"]
assert td is not None and td[0] == 3, td
td_x, td_y, td_w, td_h = td[1]
assert td_h == 1 and td_x == 6 and td_w == dark_r2["width"] - 12, (td, dark_r2["width"])
assert td_y > r2["rect"][1] + r2["rect"][3], (td, r2["rect"])
assert td_y + td_h < r3["rect"][1], (td, r3["rect"])

# Row 3: priority-2 (Working, non-bold, dim metadata).
assert r3["mode"] == "priority-2" and not r3["pBold"] and not r3["current"], r3
assert r3["primary"] == "Refactor worker pool", r3
assert r3["secondary"] == "gamma 1 · pi · Waiting", r3
assert r3["sFg"] == dark_r2["dim"], (r3["sFg"], dark_r2["dim"])

# Row 4: priority-1 (Idle, redundant "agy" suppressed -> compact 1-line, dim right program).
assert r4["mode"] == "priority-1" and not r4["pBold"] and not r4["current"], r4
assert r4["primary"] == "gamma 2" and r4["program"] == "agy", r4
assert r4["prFg"] == dark_r2["dim"], (r4["prFg"], dark_r2["dim"])
assert r4["rect"][1] - (r3["rect"][1] + r3["rect"][3]) == 2, (r3["rect"], r4["rect"])

# 2. Dark theme, row 3 selected (2-line row below divider -> secondary metadata uses selFg).
dark_r3 = parse_info(read("ap-dark-r3-info.txt"))
assert dark_r3["rows"][3]["current"], dark_r3["rows"][3]
assert dark_r3["rows"][3]["sFg"] == dark_r3["selFg"], (dark_r3["rows"][3]["sFg"], dark_r3["selFg"])
assert dark_r3["rows"][2]["prFg"] == dark_r3["dim"], (dark_r3["rows"][2]["prFg"], dark_r3["dim"])

# 3. Light theme (solarized-light): tier divider colour adapts, selected secondary & program use selFg.
light_r3 = parse_info(read("ap-light-r3-info.txt"))
assert light_r3["tierColor"] != dark_r2["tierColor"], (light_r3["tierColor"], dark_r2["tierColor"])
assert light_r3["tierColor"] == light_r3["fg"], (light_r3["tierColor"], light_r3["fg"])
assert light_r3["rows"][3]["current"] and light_r3["rows"][3]["sFg"] == light_r3["selFg"], light_r3["rows"][3]
light_r2 = parse_info(read("ap-light-r2-info.txt"))
assert light_r2["rows"][2]["current"] and light_r2["rows"][2]["prFg"] == light_r2["selFg"], light_r2["rows"][2]

# 4. Narrow sidebar (SIDEBAR_WIDTH_MIN = 140): compact rows keep both labels inside bounds with 8 pt gap.
narrow = parse_info(read("ap-narrow-info.txt"))
assert narrow["width"] == 140, narrow["width"]
for idx in (2, 4):
    r = narrow["rows"][idx]
    assert r["mode"] == "priority-1", r
    px, _, pw, _ = r["pRect"]
    prx, _, prw, _ = r["prRect"]
    assert pw > 0 and prw > 0, r
    assert px + pw + 8 <= prx, r
    assert prx + prw <= narrow["width"] - 6, r

# 5. Runtime toggle to grouped: no tier divider, heading rows back, wrapping reset, grouped-2 has 2 pt padding, grouped-1 compact.
grouped = parse_info(read("ap-grouped-info.txt"))
assert grouped["tierDivider"] is None, grouped["tierDivider"]
assert "tier-divider" not in read("ap-grouped.txt")
modes = [grouped["rows"][i]["mode"] for i in sorted(grouped["rows"])]
assert "heading" in modes and "grouped-2" in modes and "grouped-1" in modes, modes
for i in sorted(grouped["rows"]):
    r = grouped["rows"][i]
    if r["mode"] == "grouped-1":
        assert r["pLines"] == 1 and not r["pWraps"] and r["program"] == "-" and r["secondary"] == "-", r
        assert r["rect"][3] == grouped["lineH"], (r["rect"], grouped["lineH"])
    elif r["mode"] == "grouped-2":
        assert r["pLines"] == 1 and not r["pWraps"] and r["program"] == "-", r
        assert r["sLines"] == 2 and r["sWraps"], r
        assert r["rect"][3] >= grouped["lineH"] * 2 + 4, (r["rect"], grouped["lineH"])
        assert r["pRect"][1] == 2 and r["symRect"][1] == 2, r
    if i > 1:
        prev = grouped["rows"][i - 1]
        assert r["rect"][1] == prev["rect"][1] + prev["rect"][3], (prev["rect"], r["rect"])

# 6. Runtime toggle back to priority: tier divider and Option B wrapping/program labels restored.
back = parse_info(read("ap-priority-back-info.txt"))
assert back["tierDivider"] is not None and back["tierDivider"][0] == 3, back["tierDivider"]
assert back["rows"][1]["mode"] == "priority-2" and back["rows"][1]["pLines"] == 2 and back["rows"][1]["pWraps"], back["rows"][1]
assert back["rows"][2]["mode"] == "priority-1" and back["rows"][2]["program"] == "claude", back["rows"][2]

# 7. One-tier priority list: no tier divider.
onetier = parse_info(read("ap-onetier-info.txt"))
assert onetier["tierDivider"] is None, onetier["tierDivider"]
assert "tier-divider" not in read("ap-onetier.txt")
PY
  echo "checks: priority layout, tier divider, contrast, narrow width and runtime switch ok"
}
