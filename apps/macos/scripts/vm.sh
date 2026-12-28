#!/usr/bin/env bash
# Runs a GUI test script inside the headless Tart macOS VM `pytty-vm`, so no test window ever
# appears on the user's screen (docs/macos.md, "GUI runs in the VM").
#   apps/macos/scripts/vm.sh smoke steps.txt     or     ... | apps/macos/scripts/vm.sh smoke -
#   apps/macos/scripts/vm.sh checks  [name|group ...]     (all without; --list names them, no VM)
#   apps/macos/scripts/vm.sh bench   [bench.sh args]      (BENCH_PHASES etc. are passed on)
#   apps/macos/scripts/vm.sh latency [samples]
#   apps/macos/scripts/vm.sh paths steps.txt   (the output files of a step script; no VM)
# Builds PyTTY.app on the host (bundle.sh debug for smoke/checks, bench for bench/latency;
# --no-build first reuses the existing bundle, PYTTY_APP=<path> ships another build, and
# PYTTY_OLDER_APP=<path> a second one for the check older-build), boots
# the VM if needed, syncs the bundle and the scripts to the same path in the guest, runs the
# script in the guest's logged-in GUI session and copies the results back to
# target/macos/vm/<time>/. Files a smoke script writes (snapshot:, ax:, layout: ... paths)
# are also copied to the same paths on the host, so a VM run is a drop-in for a host run.
# Env: PYTTY_VM (default pytty-vm), PYTTY_VM_TIMEOUT (seconds), PYTTY_VM_DISPLAY (guest display
# mode in points at 2x, 60 Hz; default 1504x940), PYTTY_VM_STOP=1 shuts the VM down afterwards.
# Numbers from the VM are relative only (paravirtualized GPU, Metal reports no presented times).
set -euo pipefail
pkg=$(cd "$(dirname "$0")/.." && pwd -P) # physical: the guest mirrors this path
repo=$(cd "$pkg/../.." && pwd)

usage() { echo "usage: $0 [--no-build] smoke|checks|bench|latency [args] | paths steps.txt" >&2; exit 2; }

# The absolute paths of the files a step script's steps write (or, waitfile:, wait for), by
# each step's syntax in DebugAutomation.swift; never the free text of type:, clip: ...
output_paths() {
  local line verb arg p
  while IFS= read -r line || [[ -n $line ]]; do
    line=${line#"${line%%[![:space:]]*}"} # the app ignores leading indentation
    [[ $line == *:* ]] || continue
    verb=${line%%:*} arg=${line#*:}
    case $verb in
      snapshot | layout | frames | screens | findbar | windows | texts | searches | notifications | ax | stats | problem | alert | problems \
        | menu | windowinfo | options | pbdump | launch | mark | waitfile | chooser | paletterows | settingsrows | pathrows \
        | focus | sidebar | sidebarinfo | agentdraginfo) p=$arg ;;
      sidebarmenu | agentmenu) p=${arg#*:} ;; # sidebarmenu:<n>:<path>
      mem) p=${arg%% *} ;;              # mem:<path> <label>
      latency) p=${arg#*:} ;;           # latency:<n>:<path>
      scroll) p=${arg#*:*:} ;;          # scroll:<points>:<count>:<path>
      newpane | switch) p=${arg##*:} ;; # newpane:<action, may have colons>:<path>
      *) continue ;;
    esac
    [[ $p != /* ]] || printf '%s\n' "$p"
  done | sort -u
}
if [[ ${1:-} == paths ]]; then
  [[ $# == 2 ]] || usage
  output_paths <"$2"
  exit
fi
# The names of the checks need no VM.
if [[ ${1:-} == checks && ${2:-} == --list ]]; then
  shift
  exec "$pkg/scripts/checks.sh" "$@"
fi

build=1
if [[ ${1:-} == --no-build ]]; then build=0; shift; fi
mode=${1:-}; shift || true
case $mode in
  smoke | checks) config=debug ;;
  bench | latency) config=bench ;;
  *) usage ;;
esac
# bench.sh/latency.sh take --no-build themselves; the guest never builds anyway.
if [[ ${1:-} == --no-build ]]; then build=0; shift; fi

VM=${PYTTY_VM:-pytty-vm}
out=$repo/target/macos/vm/$(date +%Y%m%d-%H%M%S)-$mode
mkdir -p "$out"

# The step script is read now: stdin is gone once the run is in the background of ssh.
if [[ $mode == smoke ]]; then
  [[ $# -ge 1 ]] || usage
  cat "$1" >"$out/steps.txt"
  shift
fi

# Lock, wall-clock limit, SSH helpers (ssh_vm, rsync_vm, limited) shared with the other VMs.
source "$repo/scripts/vm/lib.sh"
vm_lock "$VM"
# The guest's script gets a shorter limit of its own, so normally it fails first, with output.
case $mode in
  smoke) default_limit=900 ;;
  checks | latency) default_limit=1800 ;;
  bench) default_limit=5400 ;;
esac
vm_limit "${PYTTY_VM_TIMEOUT:-$default_limit}"

command -v sshpass >/dev/null || { echo "vm: sshpass missing: brew install cirruslabs/cli/sshpass" >&2; exit 1; }
"$TART" list --quiet --source local 2>/dev/null | grep -qx "$VM" \
  || { echo "vm: VM '$VM' not found, see docs/macos.md (GUI runs in the VM) for the one-time setup" >&2; exit 1; }

# Build first (while the VM boots): the host has the toolchains, the guest needs none.
app=${PYTTY_APP:-$repo/target/macos/app/$config/PyTTY.app}
if [[ -z ${PYTTY_APP:-} && $build == 1 ]]; then
  "$pkg/scripts/bundle.sh" "$config" >"$out/build.log" 2>&1 &
  build_pid=$!
fi
# The guest's tools, rebuilt when their source changes: the display mode setter
# (scripts/vm-display.swift) and the Settings driver of the checks (scripts/ui-ax.swift).
for tool in vm-display ui-ax; do
  if [[ ! -x $repo/target/macos/vm/$tool || $pkg/scripts/$tool.swift -nt $repo/target/macos/vm/$tool ]]; then
    swiftc -O -target arm64-apple-macos14 "$pkg/scripts/$tool.swift" -o "$repo/target/macos/vm/$tool"
  fi
done
# Phase V of the bench (a default phase) runs vtebench. Its build needs git and cargo, which
# the guest does not have: build it here, and copy it to the guest below.
if [[ $mode == bench && ${BENCH_PHASES:-V} == *V* ]]; then
  vtebench=$repo/target/macos/vtebench
  "$repo/scripts/vtebench.sh" build "$vtebench"
fi
display_tool=$repo/target/macos/vm/vm-display
# --vnc only prints the guest's own Screen Sharing address (with --no-graphics it opens
# nothing on the host). --no-audio: no beep of a test on the speakers of the host, and without
# it the first beep after a boot could stop the app under test for minutes.
tart_boot "$VM" "$repo/target/macos/vm/$VM-run.log" --vnc --no-audio
if [[ -n ${build_pid:-} ]]; then
  wait "$build_pid" || { tail -30 "$out/build.log" >&2; echo "vm: build failed, log $out/build.log" >&2; exit 1; }
fi
[[ -x $app/Contents/MacOS/PyTTY ]] || { echo "vm: no app at $app" >&2; exit 1; }

IP=$(tart_ip "$VM")
vm_ssh_connect admin admin "$IP"
# Prefix of a guest command that runs it in the logged-in Aqua session of admin (uid 501, the
# user the image logs in automatically): the session's window server, pasteboard and
# System Events, as for an app started from the Dock. sudo needs no password in the image.
gui="sudo -n launchctl asuser 501 sudo -n -u admin env HOME=/Users/admin USER=admin LOGNAME=admin SHELL=/bin/zsh PATH=/usr/bin:/bin:/usr/sbin:/sbin"

# The guest mirrors the repo at the same path, so the scripts and absolute step paths work
# unchanged. Only what the GUI scripts need goes in: the bundle, the scripts, the fixtures.
guest_app=$repo/target/macos/app/$config/PyTTY.app
echo "vm: syncing $(basename "$(dirname "$app")")/PyTTY.app to $VM ($IP)"
# The repo's path is the host user's (/Users/<name>/...), which admin cannot create.
ssh_vm "[ -w '$repo' ] || { sudo -n mkdir -p '$repo' && sudo -n chown admin '$repo'; }"
ssh_vm "mkdir -p '$guest_app' '$repo/apps/macos' '$repo/crates/pytty-core/tests' '$repo/target/macos/vm'"
rsync_vm --delete "$app/" "admin@$IP:$guest_app/"
# A second build for the check older-build (PYTTY_OLDER_APP), at the same path in the guest.
if [[ -n ${PYTTY_OLDER_APP:-} ]]; then
  ssh_vm "mkdir -p '$PYTTY_OLDER_APP'"
  rsync_vm --delete "$PYTTY_OLDER_APP/" "admin@$IP:$PYTTY_OLDER_APP/"
fi
rsync_vm "$display_tool" "$repo/target/macos/vm/ui-ax" "admin@$IP:$repo/target/macos/vm/"
rsync_vm --delete "$pkg/scripts" "admin@$IP:$repo/apps/macos/"
rsync_vm --delete "$repo/crates/pytty-core/tests/fixtures" "admin@$IP:$repo/crates/pytty-core/tests/"
# The built vtebench without its source, and the script that makes its table.
if [[ -n ${vtebench:-} ]]; then
  ssh_vm "mkdir -p '$repo/scripts' '$vtebench'"
  rsync_vm "$repo/scripts/vtebench.sh" "admin@$IP:$repo/scripts/"
  rsync_vm --delete --exclude /src --exclude /target "$vtebench/" "admin@$IP:$vtebench/"
fi

# Notification banners and windows restored at login (Terminal, System Settings), and system
# dialogs (UserNotificationCenter, e.g. a screen-capture consent), must not sit over the test
# windows; VoiceOver, which a check turns on, must not stay on (or start at the next login)
# after a run that did not end.
ssh_vm "$gui osascript $(printf %q "$repo/apps/macos/scripts/vm-clear-notifications.applescript")" >/dev/null 2>&1 || true
ssh_vm "$gui"' bash -c '"'"'defaults write com.apple.Terminal NSQuitAlwaysKeepsWindows -bool false
  defaults write NSGlobalDomain NSQuitAlwaysKeepsWindows -bool false
  for app in Terminal "System Settings" Photos; do osascript -e "tell application \"$app\" to if it is running then close every window"; done
  killall Terminal "System Settings" Photos UserNotificationCenter VoiceOver 2>/dev/null
  defaults write com.apple.universalaccess voiceOverOnOffKey -bool false
  defaults delete com.apple.VoiceOverTraining doNotShowSplashScreen 2>/dev/null
  pkill -x PyTTY'"'" >/dev/null 2>&1 || true # a timed-out earlier run can leave its app behind
# A fixed display mode, so runs are comparable (render cost scales with the pixels).
display=$(ssh_vm "$gui $(printf %q "$display_tool") ${PYTTY_VM_DISPLAY:-1504x940}")

# The files the smoke script writes (snapshot:/tmp/a.png, latency:20:/x/y.txt ...): stale
# copies are removed first and their directories made (the app writes into them, it does not
# create them), the new ones come back afterwards.
paths=()
if [[ $mode == smoke ]]; then
  while IFS= read -r p; do paths+=("$p"); done < <(output_paths <"$out/steps.txt")
  rsync_vm "$out/steps.txt" "admin@$IP:/tmp/pytty-vm-steps.txt"
  if ((${#paths[@]} > 0)); then
    dirs=()
    for p in "${paths[@]}"; do dirs+=("$(dirname "$p")"); done
    ssh_vm "rm -f $(printf '%q ' "${paths[@]}") && mkdir -p $(printf '%q ' "${dirs[@]}")"
  fi
  args=(/tmp/pytty-vm-steps.txt)
else
  args=("$@")
  # Earlier runs' result directories (the bench's generated input data stays).
  [[ $mode == checks ]] || ssh_vm "mkdir -p '$repo/target/macos/$mode' && find '$repo/target/macos/$mode' -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} +"
fi

# Environment the scripts read is passed through (BENCH_PHASES, PYTTY_SHARED_RENDER_THREAD ...),
# but not what a PyTTY pane on the host sets for its shell (PYTTY_SOCKET, PYTTY_PANE ...).
envs=()
while IFS='=' read -r name _; do
  case $name in
    PYTTY_APP | PYTTY_VM* | PYTTY_SOCKET | PYTTY_PANE | PYTTY_SHELL_INTEGRATION*) ;;
    BENCH_* | PYTTY_*) envs+=("$name=${!name}") ;;
  esac
done < <(env)
envs+=("PYTTY_APP=$guest_app")

# The app's windows open in the guest's session, on the guest's display only.
remote="cd $(printf %q "$repo") && $gui $(printf '%q ' "${envs[@]}")"
remote+=" perl -e 'alarm shift; exec @ARGV or die' $(($(vm_left) - 60))"
remote+=" apps/macos/scripts/$mode.sh"
((${#args[@]} == 0)) || remote+=" $(printf '%q ' "${args[@]}")"
echo "vm: running $mode.sh in $VM (display $display; to watch: open vnc://$IP, admin/admin, not during bench or latency)"
start=$(date +%s)
status=0
ssh_vm "$remote" 2>&1 | tee "$out/run.log" || status=${PIPESTATUS[0]}

# Results back.
if [[ $mode == smoke ]] && ((${#paths[@]})); then
  ssh_vm "for p in $(printf '%q ' "${paths[@]}"); do [ -f \"\$p\" ] && echo \"\$p\"; done" >"$out/files.txt" || true
  if [[ -s $out/files.txt ]]; then
    rsync_vm --files-from="$out/files.txt" "admin@$IP:/" "$out/files/"
    while IFS= read -r p; do
      [[ -d $p ]] || { mkdir -p "$(dirname "$p")" && cp "$out/files$p" "$p"; } || echo "vm: could not copy $p" >&2
    done <"$out/files.txt"
  fi
elif [[ $mode == bench || $mode == latency ]]; then
  # The input data (100 MB) and the app's state stay in the guest.
  rsync_vm --exclude ansi-100mb.txt --exclude 'state*' "admin@$IP:$repo/target/macos/$mode/" "$out/$mode/" || true
fi
{ echo "PyTTY $mode in $VM, $(date '+%Y-%m-%d %H:%M'), guest macOS $(ssh_vm 'sw_vers -productVersion' || echo '?'),"
  vm_host_note
  echo "guest display $display (PYTTY_VM_DISPLAY), Apple Paravirtual GPU"
  echo "VM numbers are relative only (paravirtualized GPU; Metal reports no presented times, so nothing is \"on screen\")."
} >"$out/vm.txt"
echo "vm: $mode $([[ $status == 0 ]] && echo PASSED || echo "FAILED ($status)") in $(($(date +%s) - start))s; results $out"
[[ ${PYTTY_VM_STOP:-0} != 1 ]] || "$TART" stop "$VM" >/dev/null
exit "$status"
