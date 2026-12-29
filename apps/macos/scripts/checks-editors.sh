# Checks of the editors of the Settings (issue 13): the Triggers and Link Rules pages (add,
# change with the core's problem text, move, remove after the question), the Keyboard Shortcuts
# page (a second and a third shortcut, removal of one) and the environment rows. Sourced by
# checks.sh, which runs them after the checks of the config problems (group editors:
# `apps/macos/scripts/vm.sh checks editors`). The controls are SwiftUI views that only the
# accessibility tree reaches (ui-ax.swift): the buttons of a page are counted in the order of
# the window, a row of a list has four (Move Up, Move Down, Edit, Remove) and "Add" follows the
# rows; in a sheet "Save" is the last button and "Cancel" the one before it.
# shellcheck shell=bash

# The index of the last button of the sheet: Save (Cancel is the one before).
last_button() { dumped | grep '^AXButton' | tail -1 | cut -d'|' -f2 | tr -d ' '; }
save() { ui press "$(last_button)"; }
# Whether Save is on.
save_enabled() { dumped | grep '^AXButton' | tail -1 | grep -q 'enabled true'; }
# Whether text $1 is in file $3 before text $2.
before() {
  local a b
  a=$(grep -n -F -- "$1" "$3" | head -1 | cut -d: -f1)
  b=$(grep -n -F -- "$2" "$3" | head -1 | cut -d: -f1)
  [[ -n $a && -n $b && $a -lt $b ]]
}

# --- Triggers: add, a problem, move, change, remove ----------------------------------------
t1() {
  ui press 0  # Add Trigger
  ui set 0 '('
  texts > "$tmp/t-problem.txt"
  if save_enabled; then echo on; else echo off; fi > "$tmp/t-save-on-problem.txt"
  ui set 0 'error: (.*)'
  if save_enabled; then echo on; else echo off; fi > "$tmp/t-save-ok.txt"
  save
  cp "$PYTTY_CONFIG" "$tmp/t-added.toml"
  ui press 4  # Add Trigger (one row above)
  ui set 0 'warn'; save
  cp "$PYTTY_CONFIG" "$tmp/t-two.toml"
  ui press 4  # Move Up of the second row
  cp "$PYTTY_CONFIG" "$tmp/t-moved.toml"
  ui press 2  # Edit the first row (warn)
  ui set 0 'warn2'; save
  cp "$PYTTY_CONFIG" "$tmp/t-changed.toml"
  ui press 3  # Remove the first row: the question
  texts > "$tmp/t-question.txt"
  axs > "$tmp/t-question-buttons.txt"
  ui press 0  # Cancel (the buttons of an alert are in screen order)
  cp "$PYTTY_CONFIG" "$tmp/t-cancelled.toml"
  ui press 3
  ui press 1  # Remove
  cp "$PYTTY_CONFIG" "$tmp/t-removed.toml"
}
check editors triggers
check_triggers() {
  printf '# my config\nfont_size = 14\n' > "$PYTTY_CONFIG"
  drive t1
  settings_run triggers
  grep -qi 'invalid regex' "$tmp/t-problem.txt" || fail "triggers: no problem text for a broken regex: $(cat "$tmp/t-problem.txt")"
  [[ $(cat "$tmp/t-save-on-problem.txt") == off ]] || fail "triggers: Save is on while the regex is broken"
  [[ $(cat "$tmp/t-save-ok.txt") == on ]] || fail "triggers: Save is off for a good trigger"
  grep -qx '\[\[triggers\]\]' "$tmp/t-added.toml" && grep -qF 'regex = "error: (.*)"' "$tmp/t-added.toml" \
    || fail "triggers: Add Trigger: $(cat "$tmp/t-added.toml")"
  grep -qx '# my config' "$tmp/t-added.toml" || fail "triggers: the comment of the file is gone: $(cat "$tmp/t-added.toml")"
  grep -qF 'regex = "warn"' "$tmp/t-two.toml" || fail "triggers: the second trigger: $(cat "$tmp/t-two.toml")"
  before 'regex = "error' 'regex = "warn"' "$tmp/t-two.toml" || fail "triggers: the order before the move"
  before 'regex = "warn"' 'regex = "error' "$tmp/t-moved.toml" || fail "triggers: Move Up: $(cat "$tmp/t-moved.toml")"
  grep -qF 'regex = "warn2"' "$tmp/t-changed.toml" && ! grep -qF 'regex = "warn"' "$tmp/t-changed.toml" \
    && grep -qF 'regex = "error' "$tmp/t-changed.toml" || fail "triggers: change: $(cat "$tmp/t-changed.toml")"
  grep -q 'Remove this trigger' "$tmp/t-question.txt" || fail "triggers: no question before Remove: $(cat "$tmp/t-question.txt")"
  grep -qF 'regex = "warn2"' "$tmp/t-cancelled.toml" || fail "triggers: Cancel of the question removed the trigger"
  ! grep -qF 'warn2' "$tmp/t-removed.toml" && grep -qF 'regex = "error' "$tmp/t-removed.toml" || fail "triggers: Remove: $(cat "$tmp/t-removed.toml")"
  echo "checks: triggers add, problem, move, change, remove ok (issue 13)"
}

# --- Link Rules: add, change, remove -------------------------------------------------------
l1() {
  ui press 2  # Add Link Rule (after Add of the editor and Add Rule of Open Links)
  ui set 0 jira; ui set 1 '\b[A-Z]+-\d+\b'; ui set 2 'https://jira.example.com/browse/$0'
  save
  cp "$PYTTY_CONFIG" "$tmp/l-added.toml"
  ui press 4  # Edit
  ui set 0 jira2; save
  cp "$PYTTY_CONFIG" "$tmp/l-changed.toml"
  ui press 5; ui press 1  # Remove, confirmed
  cp "$PYTTY_CONFIG" "$tmp/l-removed.toml"
}
check editors link-rules
check_link_rules() {
  : > "$PYTTY_CONFIG"
  drive l1
  settings_run links
  grep -qx '\[\[links.rules\]\]' "$tmp/l-added.toml" && grep -qF 'name = "jira"' "$tmp/l-added.toml" \
    && grep -qF 'url = "https://jira.example.com/browse/$0"' "$tmp/l-added.toml" || fail "link rules: add: $(cat "$tmp/l-added.toml")"
  grep -qF 'name = "jira2"' "$tmp/l-changed.toml" || fail "link rules: change: $(cat "$tmp/l-changed.toml")"
  ! grep -q 'jira' "$tmp/l-removed.toml" || fail "link rules: remove: $(cat "$tmp/l-removed.toml")"
  echo "checks: link rules add, change, remove ok (issue 13)"
}

# --- Keyboard Shortcuts: a second and a third shortcut, removal of one ---------------------
s1() {
  cp "$PYTTY_CONFIG" "$tmp/s-three.toml"
  "$ui_tool" axpress "Keyboard Shortcuts" "Remove ⌥C" > /dev/null  # the last one added
  cp "$PYTTY_CONFIG" "$tmp/s-removed.toml"
}
check editors shortcuts
check_shortcuts() {
  : > "$PYTTY_CONFIG"
  drive s1
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:shortcuts
wait:1
recordshortcut:alt+a
wait:1.5
recordshortcut:alt+b
wait:1.5
recordshortcut:alt+c
wait:1.5
mark:$tmp/ui-ready
waitfile:$tmp/ui-done
quit
STEPS
  finish_drive
  for chord in a b c; do
    grep -qx "\"alt+$chord\" = \"new_window\"" "$tmp/s-three.toml" || fail "shortcuts: alt+$chord is not a shortcut of the action: $(cat "$tmp/s-three.toml")"
  done
  grep -q '"alt+c"' "$tmp/s-removed.toml" && fail "shortcuts: Remove left the shown shortcut: $(cat "$tmp/s-removed.toml")"
  grep -q '"alt+a"' "$tmp/s-removed.toml" && grep -q '"alt+b"' "$tmp/s-removed.toml" \
    || fail "shortcuts: Remove took the other shortcuts too: $(cat "$tmp/s-removed.toml")"
  echo "checks: a second and a third shortcut, removal of one ok (issue 13)"
}

# --- Environment: add, a second variable, remove (Terminal and a profile) -----------------
# The index of the nth ($3, default the first) control of role $1 after the text $2 on the page.
after() {
  dumped | awk -F' [|] ' -v role="$1" -v label="$2" -v nth="${3:-1}" \
    '$1=="text" && index($2, label) {on=1} on && $1==role {n++; if (n==nth) {print $2; exit}}'
}
env_rows() {
  ui press "$(after AXButton Environment)"  # Add Variable
  ui type "$(after AXTextField Environment)" 'EDITOR=vim'
  cp "$PYTTY_CONFIG" "$tmp/e-one.toml"
  ui press "$(after AXButton Environment 2)"  # Add Variable (after the Remove of the first)
  ui type "$(after AXTextField Environment 2)" 'PAGER=less is more'
  cp "$PYTTY_CONFIG" "$tmp/e-two.toml"
  ui type "$(after AXTextField Environment)" 'NOEQUALS'
  cp "$PYTTY_CONFIG" "$tmp/e-bad.toml"
  ui type "$(after AXTextField Environment)" 'EDITOR=vim'
  ui press "$(after AXButton Environment)"  # Remove the first variable
  cp "$PYTTY_CONFIG" "$tmp/e-removed.toml"
  ui press "$(after AXButton Environment)"  # and the other one
  cp "$PYTTY_CONFIG" "$tmp/e-none.toml"
}
check editors env-terminal
check_env_terminal() {
  : > "$PYTTY_CONFIG"
  drive env_rows
  settings_run terminal
  grep -qF 'env = { EDITOR = "vim" }' "$tmp/e-one.toml" || fail "environment: one variable: $(cat "$tmp/e-one.toml")"
  grep -qF 'PAGER = "less is more"' "$tmp/e-two.toml" && grep -qF 'EDITOR = "vim"' "$tmp/e-two.toml" || fail "environment: two variables: $(cat "$tmp/e-two.toml")"
  grep -qF 'NOEQUALS' "$tmp/e-bad.toml" && fail "environment: a row without = was written: $(cat "$tmp/e-bad.toml")"
  grep -qF 'EDITOR' "$tmp/e-removed.toml" && fail "environment: Remove left the variable: $(cat "$tmp/e-removed.toml")"
  grep -qF 'PAGER' "$tmp/e-removed.toml" || fail "environment: Remove took the other variable: $(cat "$tmp/e-removed.toml")"
  grep -q '^env' "$tmp/e-none.toml" && fail "environment: no variable left the key: $(cat "$tmp/e-none.toml")"
  echo "checks: environment variables of the terminal ok (issue 13)"
}

check editors env-profile
check_env_profile() {
  printf '[profiles.office]\n' > "$PYTTY_CONFIG"
  drive env_rows
  settings_run profiles
  grep -qF 'env = { EDITOR = "vim" }' "$tmp/e-one.toml" && grep -q '^\[profiles.office\]' "$tmp/e-one.toml" || fail "environment of a profile: $(cat "$tmp/e-one.toml")"
  grep -q '^env' "$tmp/e-none.toml" && fail "environment of a profile: no variable left the key: $(cat "$tmp/e-none.toml")"
  echo "checks: environment variables of a profile ok (issue 13)"
}

# --- Automatic switching rules of a profile: add, a second rule, remove ------------------
rules() {
  ui press "$(after AXButton 'A terminal switches')"  # Add Rule
  ui type "$(after AXTextField 'A terminal switches' 1)" 'prod-*'  # Host
  ui type "$(after AXTextField 'A terminal switches' 4)" 'ssh'  # Program
  cp "$PYTTY_CONFIG" "$tmp/r-one.toml"
  ui press "$(after AXButton 'A terminal switches' 2)"  # Add Rule (after the Remove of the first)
  ui type "$(after AXTextField 'A terminal switches' 6)" 'root'  # User of the second
  cp "$PYTTY_CONFIG" "$tmp/r-two.toml"
  ui press "$(after AXButton 'A terminal switches')"  # Remove Rule 1
  cp "$PYTTY_CONFIG" "$tmp/r-removed.toml"
}
check editors profile-rules
check_profile_rules() {
  printf '[profiles.office]\n' > "$PYTTY_CONFIG"
  drive rules
  settings_run profiles
  grep -qF 'host = "prod-*"' "$tmp/r-one.toml" && grep -qF 'command = "ssh"' "$tmp/r-one.toml" \
    || fail "profile rules: one rule: $(cat "$tmp/r-one.toml")"
  grep -qF 'user = "root"' "$tmp/r-two.toml" && grep -qF 'host = "prod-*"' "$tmp/r-two.toml" \
    || fail "profile rules: two rules: $(cat "$tmp/r-two.toml")"
  grep -qF 'prod-' "$tmp/r-removed.toml" && fail "profile rules: Remove left the rule: $(cat "$tmp/r-removed.toml")"
  grep -qF 'user = "root"' "$tmp/r-removed.toml" || fail "profile rules: Remove took the other rule: $(cat "$tmp/r-removed.toml")"
  echo "checks: automatic switching rules of a profile ok (issue 13)"
}
