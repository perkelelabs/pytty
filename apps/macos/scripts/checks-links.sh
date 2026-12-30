# Checks of what opens a link ([[links.open]], group links: `apps/macos/scripts/vm.sh checks
# links`): what a Cmd-click asks of the app, and the Open Links page of the Settings. Sourced by
# checks.sh, which runs them last. The page is driven like the pages of checks-editors.sh, whose
# helpers (save, save_enabled, after) these checks use.
# shellcheck shell=bash

# --- Cmd-click: a folder, an app, a file of a rule, programs that do not start --------------
# Each line of the pane is a path or an address: the steps click the first row of the screen
# (the view is flipped, and the padding is 6 points). A program that does not start gives a sheet
# on the window, which takes no click until it is closed. late.sh ends with an error after 1 s,
# the first run with 3, the next with 4: two clicks 0.3 s apart (each step that changes something
# lets it settle 0.3 s) give two failures while no sheet is shown, and the second sheet waits for
# the first.
check links link-events
check_link_events() {
  local dir
  dir=$(mktemp -d /tmp/pytty-links-XXXXXX) # short: a path must fit in one row
  mkdir "$dir/folder" "$dir/Some.app"
  ln -s Some.app "$dir/link"
  touch "$dir/a.sel" "$dir/a.def" "$dir/a.bad" "$dir/a.txt"
  # shellcheck disable=SC2016 # $0 is for late.sh
  printf '#!/bin/sh\nsleep 1\n[ -e "$0.ran" ] && exit 4\ntouch "$0.ran"\nexit 3\n' > "$dir/late.sh"
  chmod +x "$dir/late.sh"
  cat > "$PYTTY_CONFIG" <<TOML
[links]
editor = "nosuch"

[[links.open]]
kind = "file"
pattern = "*.sel"
open = "file_manager"

[[links.open]]
kind = "file"
pattern = "*.def"
open = "system"

[[links.open]]
kind = "file"
pattern = "*.bad"
program = "/no/such/viewer {path}"

[[links.open]]
kind = "web"
pattern = "https://nosuch.example/*"
program = 'open -a "No Such App" {url}'

[[links.open]]
kind = "web"
pattern = "https://late.example/*"
program = "$dir/late.sh {url}"
TOML
  # One link on the screen, Cmd-clicked.
  show_and_click() {
    # The arithmetic: the text is on the screen only when the command ran.
    echo "type:clear; echo $1; echo $2-\$((40+2))"
    echo "enter"
    echo "until:text:$2-42"
    echo "cmdclick:40,12"
  }
  {
    echo "until:prompt"
    local name
    for name in folder Some.app link a.sel a.def; do
      show_and_click "$dir/$name" "${name//[^a-z]/}"
      echo "until:log:$dir/$name"
    done
    # A rule's program, links.editor, open -a: a sheet each, closed before the next click.
    local n=0 link program
    for name in "$dir/a.bad=/no/such/viewer" "$dir/a.txt=nosuch" "https://nosuch.example/x=open"; do
      link=${name%%=*} program=${name#*=} n=$((n + 1))
      show_and_click "$link" "fail$n"
      echo "until:sheet:Cannot start $program:"
      echo "alert:$tmp/links-sheet$n.txt"
      echo "alertpress:OK"
      echo "until:nosheet"
    done
    show_and_click https://late.example/x late
    echo "cmdclick:40,12"
    echo "until:sheet:exit status 3"
    echo "alert:$tmp/links-late1.txt"
    echo "alertpress:OK"
    echo "until:sheet:exit status 4"
    echo "alert:$tmp/links-late2.txt"
    echo "alertpress:OK"
    echo "notifications:$tmp/links-log.txt"
    echo "quit"
  } | "$here/smoke.sh" -
  rm -rf "$dir"
  local line
  for line in "open in Finder $dir/folder" "select in Finder $dir/Some.app" "select in Finder $dir/link" \
    "select in Finder $dir/a.sel" "open file://$dir/a.def"; do
    grep -qxF "$line" "$tmp/links-log.txt" || fail "links: no \"$line\": $(cat "$tmp/links-log.txt")"
  done
  ! grep -q "^open file://$dir/a.txt" "$tmp/links-log.txt" || fail "links: a text file went to the default app, not to links.editor"
  # The texts of the sheets (the until: steps waited for each).
  cat "$tmp"/links-sheet[123].txt "$tmp/links-late1.txt" "$tmp/links-late2.txt" | sed -n 's/^texts: /checks: sheet: /p'
  echo "checks: links to a folder, an app, files, three programs that do not start, two sheets in a row ok"
}

# --- Open Links: programs of the list, another kind, a missing program, a chosen app ----------
# The pop-ups of the form: 0 the kind, 1 "Open with", 2 the program. The fields: 0 the name,
# 1 the pattern, 2 the command.
o1() {
  ui press 1  # Add Rule (after Add of the editor)
  ui items 2 > "$tmp/o-web.txt"
  ui pick 2 Safari
  ui set 1 'https://github.com/acme-*'
  save
  cp "$PYTTY_CONFIG" "$tmp/o-safari.toml"
  ui press 3  # Edit
  ui set 1 '*.md'
  ui pick 0 'Other file'
  ui items 2 > "$tmp/o-file.txt"
  if save_enabled; then echo on; else echo off; fi > "$tmp/o-kind.txt"
  ui pick 2 less
  save
  cp "$PYTTY_CONFIG" "$tmp/o-less.toml"
  ui press 5  # Add Rule (one row above)
  ui pick 2 'Custom Command'
  ui set 2 'nosuch {url}'
  texts > "$tmp/o-missing.txt"
  if save_enabled; then echo on; else echo off; fi > "$tmp/o-missing-save.txt"
  ui set 1 'https://example.com/*'
  ui pick 0 Image  # a typed command stays with another kind of link
  axs > "$tmp/o-typed.txt"
  ui pick 0 'Web address'
  ui pick 1 'Program in a new window'
  ui press "$(after AXButton 'Program: starts a program')"  # Choose… (openpanel:)
  texts > "$tmp/o-app.txt"
  save
  cp "$PYTTY_CONFIG" "$tmp/o-app.toml"
  ui press 4; ui press 1  # Remove the first rule, confirmed
  cp "$PYTTY_CONFIG" "$tmp/o-removed.toml"
}
check links open-links
check_open_links() {
  printf '# my config\n' > "$PYTTY_CONFIG"
  drive o1
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:links
openpanel:/System/Applications/TextEdit.app
mark:$tmp/ui-ready
waitfile:$tmp/ui-done
quit
STEPS
  finish_drive
  grep -q '^Select a Program, Safari, .*Custom Command$' "$tmp/o-web.txt" || fail "open links: programs for web: $(cat "$tmp/o-web.txt")"
  grep -qxF 'program = "open -a /Applications/Safari.app {url}"' "$tmp/o-safari.toml" \
    && grep -qx 'open = "program"' "$tmp/o-safari.toml" && grep -qx '# my config' "$tmp/o-safari.toml" \
    || fail "open links: Safari: $(cat "$tmp/o-safari.toml")"
  grep -q 'less, Custom Command$' "$tmp/o-file.txt" && ! grep -q Safari "$tmp/o-file.txt" \
    || fail "open links: programs for files: $(cat "$tmp/o-file.txt")"
  [[ $(cat "$tmp/o-kind.txt") == off ]] || fail "open links: Save is on with the program of another kind"
  grep -qxF 'program = "less -+F {path}"' "$tmp/o-less.toml" && grep -qx 'open = "window"' "$tmp/o-less.toml" \
    || fail "open links: less: $(cat "$tmp/o-less.toml")"
  grep -q 'Cannot find the program .*nosuch' "$tmp/o-missing.txt" || fail "open links: no problem text for a missing program: $(cat "$tmp/o-missing.txt")"
  [[ $(cat "$tmp/o-missing-save.txt") == off ]] || fail "open links: Save is on for a missing program"
  grep -q '^AXTextField | 2 | nosuch {url} ' "$tmp/o-typed.txt" || fail "open links: another kind took the typed command: $(cat "$tmp/o-typed.txt")"
  grep -qxF 'program = "open -a /System/Applications/TextEdit.app"' "$tmp/o-app.toml" \
    && [[ $(grep -c '^open = "window"' "$tmp/o-app.toml") == 1 ]] || fail "open links: a chosen app: $(cat "$tmp/o-app.toml")"
  # The sheet keeps what was typed before "Choose…".
  grep -qxF 'pattern = "https://example.com/*"' "$tmp/o-app.toml" || fail "open links: Choose lost the pattern: $(cat "$tmp/o-app.toml")"
  ! grep -q less "$tmp/o-removed.toml" && grep -q TextEdit "$tmp/o-removed.toml" || fail "open links: remove: $(cat "$tmp/o-removed.toml")"
  echo "checks: open links add, kind, missing program, chosen app, remove ok"
}
