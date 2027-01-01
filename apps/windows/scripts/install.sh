#!/usr/bin/env bash
# Installs the package of package.sh for the current user of the Windows that this WSL runs on,
# with pytty-setup (docs/windows.md#packaging). It can run while pytty runs, also in a pane of
# pytty: it does not close or start pytty, which continues with the old version.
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
"$dir/pytty-setup.exe" --quiet --replace-running --log "$(wslpath -w "$dir")\\setup.log" \
  </dev/null >"$dir/output.txt" 2>&1 || code=$?

# A line of the log starts with the date and the time. The lines of a message after its first
# one do not.
log=$dir/setup.log
stamp='^[0-9-]* [0-9:.]*'
read_log() { [[ ! -s $log ]] || tr -d '\r' <"$log"; }

# What happened and how to correct it, for each exit code in
# apps/windows-installer/src/cli.rs. For 1, setup itself says it, and what is installed now.
if ((code != 0)); then
  again="run 'just windows install' again"
  old="Nothing changed: if pytty was installed before, that version is still there."
  case $code in
    1) reason=$(read_log | sed -n "/$stamp error: /,/$stamp exit code /{/$stamp exit code /d; s/$stamp error: //; p}")
      if [[ -n $reason ]]; then
        reason+="
(To install again, run 'just windows install'.)"
      else
        reason="the install failed, and pytty-setup did not say why.
To correct it: read the log below, then $again. It also repairs an install that
stopped in the middle."
      fi ;;
    2) reason="pytty-setup does not accept the options of install.sh. $old
To correct it: the installer and install.sh are from different versions, so $again." ;;
    3) reason="the install was cancelled. $old
To install pytty, $again." ;;
    4) reason="pytty runs, and pytty-setup cannot replace it while it runs. $old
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
  [[ -s $log ]] || log=$dir/output.txt
  echo "The end of the log of pytty-setup:" >&2
  read_log | sed "/$stamp error: /,/$stamp exit code /{/$stamp exit code /!d}" |
    tail -n 15 | sed 's/^/  /' >&2
  exit "$code"
fi

# An upgrade stays in the folder of the installed copy, so ask the log for it:
# "... installed pytty 0.1.0 into C:\...\pytty (reinstall)", from install.rs.
folder=$(read_log | sed -n 's/^.* installed pytty [^ ]* into \(.*\) ([^()]*)$/\1/p')
[[ -n $folder ]] || die "the log of pytty-setup does not name the install folder, so the" \
  "version is not checked. Run 'pytty --version' in a new Windows shell: it must print '$("$built" --version)'"
want=$("$built" --version)
have=$("$(wslpath -u "$folder")/bin/pytty.exe" --version) ||
  die "pytty is installed in $folder, but its bin\\pytty.exe does not start." \
    "Look for a message of your antivirus program, then run 'just windows install' again"
[[ $have == "$want" ]] || die "$folder has '$have', but the build is '$want'." \
  "Run 'just windows install' again, which builds and installs the two from the same source"
echo "installed $have in $folder"
# A pytty from before "Relaunch to Update" does not show it, and setup cannot know which one runs.
if read_log | grep "$stamp pytty still runs " >/dev/null; then
  echo "pytty still runs, and it continues with the old version. Its windows show 'Relaunch to" \
    "Update' in about a minute. Select it to use the new version with the same windows and tabs."
  echo "A pytty from before this function does not show it: quit it and start it again."
  echo "Each of the two ends the programs in the panes."
fi
