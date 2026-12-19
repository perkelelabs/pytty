# Checks of the config problems (issue 10, Part A step 3, B1 and B4): the banner of the
# terminal windows and of the hotkey panel, its buttons and the confirmation, the Problems
# page of the Settings, and Reset of a skipped value. Sourced by checks.sh, which runs them
# after the checks of round 2 (group problems: `apps/macos/scripts/vm.sh checks problems`).
# The hotkey shortcut is set in each file: the panel opens only with a shortcut (issue 11).
# The waits after a change of the file, a fix or a Reset are for the app to reload the file.
# shellcheck shell=bash

# --- Part A step 3: three problems, the banner everywhere, a clean file ---------------------
check problems banner-three-problems
check_banner_three_problems() {
  cat > "$PYTTY_CONFIG" <<'TOML'
opactiy = 0.9

[hotkey]
shortcut = "ctrl+grave"
size = 40

[window]
columns = "wide"

[terminal]
timestamps = true
TOML
  (
    until [[ -e $tmp/a3-ready ]]; do sleep 0.2; done
    printf '[hotkey]\nshortcut = "ctrl+grave"\n\n[terminal]\ntimestamps = true\n' > "$PYTTY_CONFIG"
    touch "$tmp/a3-go"
  ) &
  rm -f "$tmp/a3-ready" "$tmp/a3-go"
  "$here/smoke.sh" - <<STEPS
until:prompt
problem:$tmp/a3-banner.txt
hotkey
until:windows:2
problem:$tmp/a3-panel.txt
mark:$tmp/a3-ready
waitfile:$tmp/a3-go
wait:2.5
problem:$tmp/a3-clean.txt
quit
STEPS
  wait
  grep -q '^problem: .*opactiy' "$tmp/a3-banner.txt" || fail "A3: the banner does not name the first problem: $(cat "$tmp/a3-banner.txt")"
  grep -q '(and 2 more)' "$tmp/a3-banner.txt" || fail "A3: the banner does not count the others: $(cat "$tmp/a3-banner.txt")"
  grep -q '^more: Show Problems' "$tmp/a3-banner.txt" || fail "A3: no Show Problems button: $(cat "$tmp/a3-banner.txt")"
  grep -q '^fix: Remove' "$tmp/a3-banner.txt" || fail "A3: no fix button: $(cat "$tmp/a3-banner.txt")"
  grep -q '^panel banners: \[true\]' "$tmp/a3-panel.txt" || fail "B1: no banner in the hotkey panel: $(cat "$tmp/a3-panel.txt")"
  grep -q '^problem: nil' "$tmp/a3-clean.txt" || fail "A3: the banner stayed after the file was corrected: $(cat "$tmp/a3-clean.txt")"
  grep -q '^panel banners: \[false\]' "$tmp/a3-clean.txt" || fail "B1: the banner of the hotkey panel stayed: $(cat "$tmp/a3-clean.txt")"
  echo "checks: three config problems in the banner, the hotkey panel too ok (A3, B1.1)"
}

# --- B4.6: Remove in the banner, the next problem, a section that asks, a syntax error ------
check problems banner-fixes
check_banner_fixes() {
  cat > "$PYTTY_CONFIG" <<'TOML'
[hotkey]
shortcut = "ctrl+grave"
# the old size
size = 40

[fonts]
a = 1
b = 2

[window]
columns = "wide"
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
problem:$tmp/b4-1.txt
bannerfix
wait:1.5
problem:$tmp/b4-2.txt
bannerfix
wait:1
alert:$tmp/b4-alert.txt
alertpress:Cancel
wait:0.5
problem:$tmp/b4-3.txt
bannerfix
wait:1
alertpress:Remove
wait:1.5
problem:$tmp/b4-4.txt
quit
STEPS
  grep -q '^problem: .*size. in \[hotkey\].* (and 2 more)' "$tmp/b4-1.txt" || fail "B4: first banner: $(cat "$tmp/b4-1.txt")"
  grep -qx 'fix: Remove' "$tmp/b4-1.txt" || fail "B4: no Remove button: $(cat "$tmp/b4-1.txt")"
  grep -qx 'more: Show Problems' "$tmp/b4-1.txt" || fail "B4: no Show Problems button: $(cat "$tmp/b4-1.txt")"
  grep -q '^problem: .*unknown section \[fonts\].* (and 1 more)' "$tmp/b4-2.txt" || fail "B4: the banner after Remove: $(cat "$tmp/b4-2.txt")"
  grep -qx 'alert: shown' "$tmp/b4-alert.txt" || fail "B4: no confirmation before removing [fonts]: $(cat "$tmp/b4-alert.txt")"
  grep -q 'Remove \[fonts\]? | .*a = 1, b = 2' "$tmp/b4-alert.txt" || fail "B4: the confirmation does not name the two settings: $(cat "$tmp/b4-alert.txt")"
  grep -qx 'buttons: Cancel | Remove' "$tmp/b4-alert.txt" || fail "B4: buttons of the confirmation: $(cat "$tmp/b4-alert.txt")"
  grep -q 'unknown section \[fonts\]' "$tmp/b4-3.txt" || fail "B4: Cancel removed the section: $(cat "$tmp/b4-3.txt")"
  grep -q 'unknown section' "$tmp/b4-4.txt" && fail "B4: the section stayed after Remove: $(cat "$tmp/b4-4.txt")"
  grep -q '^problem: .*columns' "$tmp/b4-4.txt" || fail "B4: the banner after the section went: $(cat "$tmp/b4-4.txt")"
  grep -qx 'more: Open Configuration' "$tmp/b4-4.txt" || fail "B4: the only problem has no Open Configuration: $(cat "$tmp/b4-4.txt")"
  grep -qx '# the old size' "$PYTTY_CONFIG" || fail "B4: the comment above size went: $(cat "$PYTTY_CONFIG")"
  grep -q 'size = 40\|\[fonts\]' "$PYTTY_CONFIG" && fail "B4: entries stayed: $(cat "$PYTTY_CONFIG")"
  echo "checks: banner fixes, confirmation, Cancel, the next problem ok (B4.2, B4.3, B4.6)"
}

# A syntax error: no fix button, only Open Configuration. It stays first when a later warning
# arrives (a command that ends at once) (B1.4).
check problems syntax-error
check_syntax_error() {
  printf '[terminal]\ncommand = ["/bin/sh", "echo toinen"]\n' > "$PYTTY_CONFIG"
  (
    until [[ -e $tmp/se-ready ]]; do sleep 0.2; done
    printf '[terminal]\ncommand = ["/bin/sh", "echo toinen"]\n[hotkey\n' > "$PYTTY_CONFIG"
    touch "$tmp/se-go"
  ) &
  rm -f "$tmp/se-ready" "$tmp/se-go"
  # wait:2.5 after the new tab: until its command ended at once (a warning after the error).
  "$here/smoke.sh" - <<STEPS
until:text:This pane runs your login shell instead.
problem:$tmp/se-1.txt
mark:$tmp/se-ready
waitfile:$tmp/se-go
wait:2.5
problem:$tmp/se-2.txt
menuitem:Shell>New Tab
wait:2.5
problem:$tmp/se-3.txt
quit
STEPS
  wait
  grep -q 'ended right after it started' "$tmp/se-1.txt" || fail "B1: no warning for the command: $(cat "$tmp/se-1.txt")"
  for f in se-2 se-3; do
    grep -q '^problem: .*config.toml:3' "$tmp/$f.txt" || fail "B1: the syntax error is not first ($f): $(cat "$tmp/$f.txt")"
    grep -qx 'fix: ' "$tmp/$f.txt" || fail "B4: a syntax error has a fix button ($f): $(cat "$tmp/$f.txt")"
    grep -qx 'more: Open Configuration' "$tmp/$f.txt" || fail "B4: a syntax error has no Open Configuration ($f): $(cat "$tmp/$f.txt")"
  done
  echo "checks: a syntax error stays first and has no fix button ok (B1.4, B4.6)"
}

# B1.3: Reset of a skipped value removes it from the file (`set` with an empty value is what
# the Reset button calls). B4.4: the Problems page, first, with the count; its fix button.
check problems problems-page
check_problems_page() {
  cat > "$PYTTY_CONFIG" <<'TOML'
[window]
columns = "wide"
rows = 30
opacity = "high"
TOML
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:window
wait:1
options:$tmp/pp-options.txt
problems:$tmp/pp-rows.txt
setconfig:window.columns=
wait:1.5
options:$tmp/pp-reset.txt
problems:$tmp/pp-rows-reset.txt
problemfix:0
wait:1.5
problems:$tmp/pp-rows-fixed.txt
options:$tmp/pp-fixed.txt
settings:close
quit
STEPS
  head -1 "$tmp/pp-options.txt" | grep -q '^tabs: Problems (2), ' || fail "B4.4: the Problems page is not first with the count: $(head -1 "$tmp/pp-options.txt")"
  [[ $(wc -l < "$tmp/pp-rows.txt") -eq 2 ]] || fail "B4.4: rows of the Problems page: $(cat "$tmp/pp-rows.txt")"
  grep -q '| Reset to the Default' "$tmp/pp-rows.txt" || fail "B4.4: no fix label in a row: $(cat "$tmp/pp-rows.txt")"
  grep -q 'columns' "$PYTTY_CONFIG" && fail "B1.3: Reset left columns in the file: $(cat "$PYTTY_CONFIG")"
  [[ $(wc -l < "$tmp/pp-rows-reset.txt") -eq 1 ]] || fail "B1.3: the Problems page after Reset: $(cat "$tmp/pp-rows-reset.txt")"
  head -1 "$tmp/pp-reset.txt" | grep -q '^tabs: Problems (1), ' || fail "B4.4: the count after Reset: $(head -1 "$tmp/pp-reset.txt")"
  [[ ! -s $tmp/pp-rows-fixed.txt ]] || fail "B4.4: a problem stayed after its fix: $(cat "$tmp/pp-rows-fixed.txt")"
  head -1 "$tmp/pp-fixed.txt" | grep -q '^tabs: Problems' && fail "B4.4: the Problems page stayed with no problems: $(head -1 "$tmp/pp-fixed.txt")"
  grep -q 'opacity' "$PYTTY_CONFIG" && fail "B4.4: the fix left opacity: $(cat "$PYTTY_CONFIG")"
  echo "checks: Reset of a skipped value, the Problems page with its count and fix ok (B1.3, B4.4)"
}
