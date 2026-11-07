#!/usr/bin/env bash
# Runs a GUI test script inside the headless Tart macOS VM `kukka-vm`, so no test window ever
# appears on the user's screen (docs/macos.md, "GUI runs in the VM").
#   apps/macos/scripts/vm.sh smoke steps.txt     or     ... | apps/macos/scripts/vm.sh smoke -
#   apps/macos/scripts/vm.sh checks
#   apps/macos/scripts/vm.sh bench   [bench.sh args]      (BENCH_PHASES etc. are passed on)
#   apps/macos/scripts/vm.sh latency [samples]
# Builds Kukka.app on the host (bundle.sh debug for smoke/checks, bench for bench/latency;
# --no-build first reuses the existing bundle, KUKKA_APP=<path> ships another build), boots
# the VM if needed, syncs the bundle and the scripts to the same path in the guest, runs the
# script in the guest's logged-in GUI session and copies the results back to
# target/macos/vm/<time>/. Files a smoke script writes (snapshot:, ax:, layout: ... paths)
# are also copied to the same paths on the host, so a VM run is a drop-in for a host run.
# Env: KUKKA_VM (default kukka-vm), KUKKA_VM_TIMEOUT (seconds), KUKKA_VM_DISPLAY (guest display
# mode in points at 2x, 60 Hz; default 1504x940), KUKKA_VM_STOP=1 shuts the VM down afterwards.
# Numbers from the VM are relative only (paravirtualized GPU, Metal reports no presented times).
set -euo pipefail
pkg=$(cd "$(dirname "$0")/.." && pwd -P) # physical: the guest mirrors this path
repo=$(cd "$pkg/../.." && pwd)

usage() { echo "usage: $0 [--no-build] smoke|checks|bench|latency [args]" >&2; exit 2; }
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

VM=${KUKKA_VM:-kukka-vm}
out=$repo/target/macos/vm/$(date +%Y%m%d-%H%M%S)-$mode
mkdir -p "$out"

# The step script is read now: stdin is gone once the run is in the background of ssh.
if [[ $mode == smoke ]]; then
  [[ $# -ge 1 ]] || usage
  cat "$1" >"$out/steps.txt"
  shift
fi

# One run per VM: others queue here (a crashed run's lock is taken over).
LOCK=/tmp/kukka-vm-$VM.lock
until mkdir "$LOCK" 2>/dev/null; do
  holder=$(cat "$LOCK/pid" 2>/dev/null || true)
  if [[ -n $holder ]] && ! kill -0 "$holder" 2>/dev/null; then rm -rf "$LOCK"; continue; fi
  # No pid after a few seconds: the holder died between mkdir and writing it.
  if [[ -z $holder ]] && (( $(date +%s) - $(stat -f %m "$LOCK" 2>/dev/null || date +%s) > 5 )); then rm -rf "$LOCK"; continue; fi
  sleep 1
done
echo $$ >"$LOCK/pid"
trap 'rm -rf "$LOCK"' EXIT
trap 'exit 143' TERM INT # Ctrl-C still runs the EXIT cleanup (the lock)

# Hard wall-clock limit for the whole run: nothing here may block for hours. The guest's
# script gets a shorter limit of its own, so normally it fails first, with its output.
case $mode in
  smoke | checks) default_limit=900 ;;
  latency) default_limit=1800 ;;
  bench) default_limit=5400 ;;
esac
LIMIT=${KUKKA_VM_TIMEOUT:-$default_limit}
T0=$(date +%s)
left() { local l=$((LIMIT - ($(date +%s) - T0))); ((l > 10)) || l=10; echo "$l"; }
# Runs a command with what is left of LIMIT; SIGALRM ends it on time.
limited() { perl -e 'alarm shift; exec @ARGV or die' "$(left)" "$@"; }

TART=${TART:-$(command -v tart || echo "$HOME/.local/bin/tart")}
command -v sshpass >/dev/null || { echo "vm: sshpass missing: brew install cirruslabs/cli/sshpass" >&2; exit 1; }
"$TART" list --quiet --source local 2>/dev/null | grep -qx "$VM" \
  || { echo "vm: VM '$VM' not found, see docs/macos.md (GUI runs in the VM) for the one-time setup" >&2; exit 1; }

# Build first (while the VM boots): the host has the toolchains, the guest needs none.
app=${KUKKA_APP:-$repo/target/macos/app/$config/Kukka.app}
if [[ -z ${KUKKA_APP:-} && $build == 1 ]]; then
  "$pkg/scripts/bundle.sh" "$config" >"$out/build.log" 2>&1 &
  build_pid=$!
fi
# The guest's display mode setter (scripts/vm-display.swift), rebuilt when its source changes.
display_tool=$repo/target/macos/vm/vm-display
if [[ ! -x $display_tool || $pkg/scripts/vm-display.swift -nt $display_tool ]]; then
  swiftc -O -target arm64-apple-macos14 "$pkg/scripts/vm-display.swift" -o "$display_tool"
fi
if ! "$TART" list --format json | python3 -I -c "import sys,json; sys.exit(0 if any(v['Name']=='$VM' and v['State']=='running' for v in json.load(sys.stdin)) else 1)"; then
  echo "vm: booting $VM (headless)"
  # --no-graphics: no window on the host. --vnc only prints the guest's own Screen Sharing
  # address (with --no-graphics it opens nothing on the host).
  nohup "$TART" run --no-graphics --vnc "$VM" >"$repo/target/macos/vm/$VM-run.log" 2>&1 &
fi
if [[ -n ${build_pid:-} ]]; then
  wait "$build_pid" || { tail -30 "$out/build.log" >&2; echo "vm: build failed, log $out/build.log" >&2; exit 1; }
fi
[[ -x $app/Contents/MacOS/Kukka ]] || { echo "vm: no app at $app" >&2; exit 1; }

# The DHCP leases file can lose the VM (other VM tools rewrite it); ARP still finds it.
IP=$("$TART" ip --wait 120 "$VM" 2>/dev/null || "$TART" ip --resolver arp --wait 60 "$VM")
SSH_OPTS=(-o PubkeyAuthentication=no -o PreferredAuthentications=password -o StrictHostKeyChecking=no
  -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=2
  -o ServerAliveInterval=15 -o ServerAliveCountMax=4 # a dead VM connection fails in a minute
  -o ControlMaster=auto -o "ControlPath=/tmp/kukka-vm-%C") # shares the run's master connection
# A loaded guest now and then rejects the password login ("Permission denied": sshpass 5,
# ssh 255, rsync 12) before running anything; a quick failure like that is retried.
retry() {
  local try status start
  for try in 1 2 3 4; do
    start=$(date +%s)
    status=0
    "$@" || status=$?
    [[ $status == 5 || $status == 12 || $status == 255 ]] && (($(date +%s) - start < 10)) && ((try < 4)) || return $status
  done
}
ssh_vm() { retry limited sshpass -p admin ssh "${SSH_OPTS[@]}" "admin@$IP" "$@"; }
# Prefix of a guest command that runs it in the logged-in Aqua session of admin (uid 501, the
# user the image logs in automatically): the session's window server, pasteboard and
# System Events, as for an app started from the Dock. sudo needs no password in the image.
gui="sudo -n launchctl asuser 501 sudo -n -u admin env HOME=/Users/admin USER=admin LOGNAME=admin SHELL=/bin/zsh PATH=/usr/bin:/bin:/usr/sbin:/sbin"
rsync_vm() { retry limited sshpass -p admin rsync -a -e "ssh ${SSH_OPTS[*]}" "$@"; }
# One login per run: a background master connection that every ssh and rsync then shares
# (fewer password logins to be rejected, and faster). Its own fds are closed, or it would
# hold the output pipe open; it is shut down on exit.
for _ in $(seq 120); do
  limited sshpass -p admin ssh "${SSH_OPTS[@]}" -o ControlMaster=yes -fN "admin@$IP" </dev/null >/dev/null 2>&1 && break
  sleep 1
done
trap 'ssh "${SSH_OPTS[@]}" -O exit "admin@$IP" >/dev/null 2>&1; rm -rf "$LOCK"' EXIT

# The guest mirrors the repo at the same path, so the scripts and absolute step paths work
# unchanged. Only what the GUI scripts need goes in: the bundle, the scripts, the fixtures.
guest_app=$repo/target/macos/app/$config/Kukka.app
echo "vm: syncing $(basename "$(dirname "$app")")/Kukka.app to $VM ($IP)"
ssh_vm "mkdir -p '$guest_app' '$repo/apps/macos' '$repo/crates/kukka-core/tests' '$repo/target/macos/vm'"
rsync_vm --delete "$app/" "admin@$IP:$guest_app/"
rsync_vm "$display_tool" "admin@$IP:$display_tool"
rsync_vm --delete "$pkg/scripts" "admin@$IP:$repo/apps/macos/"
rsync_vm --delete "$repo/crates/kukka-core/tests/fixtures" "admin@$IP:$repo/crates/kukka-core/tests/"

# Notification banners and windows restored at login (Terminal, System Settings), and system
# dialogs (UserNotificationCenter, e.g. a screen-capture consent), must not sit over the test
# windows.
ssh_vm "$gui osascript $(printf %q "$repo/apps/macos/scripts/vm-clear-notifications.applescript")" >/dev/null 2>&1 || true
ssh_vm "$gui"' bash -c '"'"'defaults write com.apple.Terminal NSQuitAlwaysKeepsWindows -bool false
  defaults write NSGlobalDomain NSQuitAlwaysKeepsWindows -bool false
  for app in Terminal "System Settings" Photos; do osascript -e "tell application \"$app\" to if it is running then close every window"; done
  killall Terminal "System Settings" Photos UserNotificationCenter 2>/dev/null
  pkill -x Kukka'"'" >/dev/null 2>&1 || true # a timed-out earlier run can leave its app behind
# A fixed display mode, so runs are comparable (render cost scales with the pixels).
display=$(ssh_vm "$gui $(printf %q "$display_tool") ${KUKKA_VM_DISPLAY:-1504x940}")

# Absolute paths a smoke script names (snapshot:/tmp/a.png, latency:20:/x/y.txt ...): stale
# copies are removed first, the new ones come back afterwards.
paths=()
if [[ $mode == smoke ]]; then
  while IFS= read -r p; do paths+=("$p"); done < <(tr ':' '\n' <"$out/steps.txt" | grep -E '^/[^ ;]+$' | sort -u)
  rsync_vm "$out/steps.txt" "admin@$IP:/tmp/kukka-vm-steps.txt"
  ((${#paths[@]} == 0)) || ssh_vm "rm -f $(printf '%q ' "${paths[@]}")"
  args=(/tmp/kukka-vm-steps.txt)
else
  args=("$@")
  # Earlier runs' result directories (the bench's generated input data stays).
  [[ $mode == checks ]] || ssh_vm "mkdir -p '$repo/target/macos/$mode' && find '$repo/target/macos/$mode' -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} +"
fi

# Environment the scripts read is passed through (BENCH_PHASES, KUKKA_SHARED_RENDER_THREAD ...).
envs=()
while IFS='=' read -r name _; do
  [[ $name == BENCH_* || ($name == KUKKA_* && $name != KUKKA_APP && $name != KUKKA_VM*) ]] && envs+=("$name=${!name}")
done < <(env)
envs+=("KUKKA_APP=$guest_app")

# The app's windows open in the guest's session, on the guest's display only.
remote="cd $(printf %q "$repo") && $gui $(printf '%q ' "${envs[@]}")"
remote+=" perl -e 'alarm shift; exec @ARGV or die' $(($(left) - 60))"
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
{ echo "Kukka $mode in $VM, $(date '+%Y-%m-%d %H:%M'), guest macOS $(ssh_vm 'sw_vers -productVersion' || echo '?'),"
  echo "host load average $(sysctl -n vm.loadavg), running VMs: $("$TART" list --format json | python3 -I -c "import sys,json; print(', '.join(v['Name'] for v in json.load(sys.stdin) if v['State']=='running') or 'none')")"
  echo "guest display $display (KUKKA_VM_DISPLAY), Apple Paravirtual GPU"
  echo "VM numbers are relative only (paravirtualized GPU; Metal reports no presented times, so nothing is \"on screen\")."
} >"$out/vm.txt"
echo "vm: $mode $([[ $status == 0 ]] && echo PASSED || echo "FAILED ($status)") in $(($(date +%s) - start))s; results $out"
[[ ${KUKKA_VM_STOP:-0} != 1 ]] || "$TART" stop "$VM" >/dev/null
exit "$status"
