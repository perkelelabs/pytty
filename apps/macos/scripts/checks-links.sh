# Checks of what opens a link ([[links.open]], group links: `apps/macos/scripts/vm.sh checks
# links`): what a Cmd-click asks of the app, and the Open Links page of the Settings. Sourced by
# checks.sh, which runs them last. The page is driven like the pages of checks-editors.sh, whose
# helpers (save, save_enabled, after) these checks use.
# shellcheck shell=bash

# --- Cmd-click: a folder, an app, a file of a rule, a program that does not start ------------
# Each line of the pane is a path: the steps click the first row of the screen (the view is
# flipped, and the padding is 6 points).
check links link-events
check_link_events() {
  local dir
  dir=$(mktemp -d /tmp/kukka-links-XXXXXX) # short: a path must fit in one row
  mkdir "$dir/folder" "$dir/Some.app"
  ln -s Some.app "$dir/link"
  touch "$dir/a.sel" "$dir/a.bad" "$dir/a.txt"
  cat > "$KUKKA_CONFIG" <<'TOML'
[[links.open]]
kind = "file"
pattern = "*.sel"
open = "file_manager"

[[links.open]]
kind = "file"
pattern = "*.bad"
program = "/no/such/viewer {path}"
TOML
  {
    echo "until:prompt"
    for name in folder Some.app link a.sel a.bad a.txt; do
      # The arithmetic: the text is on the screen only when the command ran.
      echo "type:clear; echo $dir/$name; echo $name-\$((40+2))"
      echo "enter"
      echo "until:text:$name-42"
      echo "cmdclick:40,12"
      case $name in
        a.bad) echo "until:log:Cannot start" ;;
        *) echo "until:log:$dir/$name" ;;
      esac
    done
    echo "notifications:$tmp/links-log.txt"
    echo "quit"
  } | "$here/smoke.sh" -
  rm -rf "$dir"
  local line
  for line in "open in Finder $dir/folder" "select in Finder $dir/Some.app" "select in Finder $dir/link" \
    "select in Finder $dir/a.sel" "open file://$dir/a.txt"; do
    grep -qxF "$line" "$tmp/links-log.txt" || fail "links: no \"$line\": $(cat "$tmp/links-log.txt")"
  done
  grep -q '^Cannot start /no/such/viewer: .' "$tmp/links-log.txt" \
    || fail "links: no message for a program that does not start: $(cat "$tmp/links-log.txt")"
  echo "checks: links to a folder, an app, files, and a program that does not start ok"
}

# --- Open Links: programs of the list, another kind, a missing program, a chosen app ----------
# The pop-ups of the form: 0 the kind, 1 "Open with", 2 the program. The fields: 0 the name,
# 1 the pattern, 2 the command.
o1() {
  ui press 0  # Add Rule
  ui items 2 > "$tmp/o-web.txt"
  ui pick 2 Safari
  ui set 1 'https://github.com/acme-*'
  save
  cp "$KUKKA_CONFIG" "$tmp/o-safari.toml"
  ui press 2  # Edit
  ui set 1 '*.md'
  ui pick 0 'Other file'
  ui items 2 > "$tmp/o-file.txt"
  if save_enabled; then echo on; else echo off; fi > "$tmp/o-kind.txt"
  ui pick 2 less
  save
  cp "$KUKKA_CONFIG" "$tmp/o-less.toml"
  ui press 4  # Add Rule (one row above)
  ui pick 2 'Custom Command'
  ui set 2 'nosuch {url}'
  texts > "$tmp/o-missing.txt"
  if save_enabled; then echo on; else echo off; fi > "$tmp/o-missing-save.txt"
  ui pick 1 'Program in a new window'
  ui press "$(after AXButton 'Program: starts a program')"  # Choose… (openpanel:)
  texts > "$tmp/o-app.txt"
  save
  cp "$KUKKA_CONFIG" "$tmp/o-app.toml"
  ui press 3; ui press 1  # Remove the first rule, confirmed
  cp "$KUKKA_CONFIG" "$tmp/o-removed.toml"
}
check links open-links
check_open_links() {
  printf '# my config\n' > "$KUKKA_CONFIG"
  drive o1
  "$here/smoke.sh" - <<STEPS
until:prompt
settings:open-links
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
  grep -qxF 'program = "open -a /System/Applications/TextEdit.app"' "$tmp/o-app.toml" \
    && [[ $(grep -c '^open = "window"' "$tmp/o-app.toml") == 1 ]] || fail "open links: a chosen app: $(cat "$tmp/o-app.toml")"
  ! grep -q less "$tmp/o-removed.toml" && grep -q TextEdit "$tmp/o-removed.toml" || fail "open links: remove: $(cat "$tmp/o-removed.toml")"
  echo "checks: open links add, kind, missing program, chosen app, remove ok"
}
