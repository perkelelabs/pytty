#!/usr/bin/env bash
# Installs the package of package.sh for the current user of the Windows that this WSL runs on,
# with pytty-setup (docs/windows.md#packaging). It does not close or start pytty: it can run in
# a pane of pytty.
#   apps/windows/scripts/install.sh [triple]    default: x86_64-pc-windows-msvc
# The exit code is the one of pytty-setup, or 1.
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/../../../scripts/ci/lib.sh"
# shellcheck source=apps/windows/scripts/wsl.sh
source "$ROOT/apps/windows/scripts/wsl.sh"
(($# <= 1)) || usage
triple=${1:-x86_64-pc-windows-msvc}
setup=$ROOT/dist/pytty-setup-$(workspace_version)-$(package_arch "$triple").exe
built=$ROOT/target/windows/$triple/release/pytty-console.exe

require_windows
[[ -f $setup ]] || die "$setup is not there: run 'just windows package $triple'"

# An antivirus program can have the exe open for a moment after its end.
clean_up() {
  for _ in 1 2 3 4 5; do
    rm -rf "$dir" 2>/dev/null && return
    sleep 1
  done
  echo "warning: cannot remove $dir" >&2
}
temp=$(wslpath -u "$(windows_env TEMP)")
dir=$(mktemp -d "$temp/pytty-install.XXXXXXXX")
trap clean_up EXIT
# A Windows program cannot use each Linux folder as its working directory.
cd "$temp"

cp "$setup" "$dir/pytty-setup.exe"
# WSL waits for a program without a console too, and gives its exit code.
code=0
"$dir/pytty-setup.exe" --quiet --log "$(wslpath -w "$dir")\\setup.log" \
  </dev/null >"$dir/output.txt" 2>&1 || code=$?

# What happened and how to correct it, for each exit code in
# apps/windows-installer/src/cli.rs. Setup changes nothing, or puts everything back: it logs
# "rollback: ..." for what it could not put back.
if ((code != 0)); then
  again="run 'just windows install' again"
  old="Nothing changed: if pytty was installed before, that version is still there."
  case $code in
    1) reason="the install failed. $old
To correct it: read the reason in the log below. If a file or a folder is in use, close the
programs and shells that use the install folder, then $again."
      if grep -q ' rollback: ' "$dir/setup.log" 2>/dev/null; then
        reason="the install failed, and pytty-setup could not put everything back.
To correct it: restart Windows, so that no program uses the files, then $again.
It repairs the install. Your settings are not affected."
      fi ;;
    2) reason="pytty-setup does not accept the options of install.sh. $old
To correct it: the installer and install.sh are from different versions, so $again." ;;
    3) reason="the install was cancelled. $old
To install pytty, $again." ;;
    4) reason="pytty runs, so pytty-setup did not replace it. $old
To correct it: quit pytty (this ends the programs in its panes), then $again.
If this shell is in pytty, use another terminal." ;;
    5) reason="a newer pytty is installed. $old
To correct it: update the checkout and $again. To go back to this older
version, first uninstall pytty in the Windows settings (Apps). Your settings stay." ;;
    6) reason="another pytty-setup runs. $old
To correct it: finish or close the other setup, then $again." ;;
    *) reason="pytty-setup did not start, or it stopped before its end (exit code $code).
To correct it: $again, which also repairs an install that stopped in the middle.
If it fails again, look for a message of your antivirus program about pytty-setup.exe." ;;
  esac
  printf 'error: %s\n' "$reason" >&2
  log=$dir/setup.log
  [[ -s $log ]] || log=$dir/output.txt
  echo "The end of the log of pytty-setup:" >&2
  tail -n 15 "$log" | tr -d '\r' | sed 's/^/  /' >&2
  exit "$code"
fi

# An upgrade stays in the folder of the installed copy, so ask the log for it:
# "... installed pytty 0.1.0 into C:\...\pytty (reinstall)", from install.rs.
folder=$(sed -n 's/\r$//; s/^.* installed pytty [^ ]* into \(.*\) ([^()]*)$/\1/p' "$dir/setup.log")
[[ -n $folder ]] || die "the log of pytty-setup does not name the install folder, so the" \
  "version is not checked. Run 'pytty --version' in a new Windows shell: it must print '$("$built" --version)'"
want=$("$built" --version)
have=$("$(wslpath -u "$folder")/bin/pytty.exe" --version) ||
  die "pytty is installed in $folder, but its bin\\pytty.exe does not start." \
    "Look for a message of your antivirus program, then run 'just windows install' again"
[[ $have == "$want" ]] || die "$folder has '$have', but the build is '$want'." \
  "Run 'just windows install' again, which builds and installs the two from the same source"
echo "installed $have in $folder"
