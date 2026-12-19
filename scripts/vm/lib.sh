# shellcheck shell=bash
# Shared by the local VM scripts (apps/macos/scripts/vm.sh, scripts/vm-linux.sh,
# apps/windows/scripts/vm.sh; docs/building.md, Local VMs): a per-VM lock, a wall-clock limit,
# and SSH/rsync over one shared, password-authenticated connection. Sourced, not run.
# The callers use `set -euo pipefail` and bash 3.2 (macOS /bin/bash).

# shellcheck disable=SC2034 # used by the callers
VM_UA='pytty-dev (https://github.com/perkelelabs/pytty)'
TART=${TART:-$(command -v tart || echo "$HOME/.local/bin/tart")}

# Commands run on exit, in order (the lock, the SSH master connection ...).
VM_CLEANUP=()
vm_on_exit() { VM_CLEANUP+=("$1"); }
vm_cleanup() {
  local c
  for c in ${VM_CLEANUP[@]+"${VM_CLEANUP[@]}"}; do eval "$c" || true; done
}
trap vm_cleanup EXIT
trap 'exit 143' TERM INT # Ctrl-C still runs the cleanup

# One run per VM: others queue here (a crashed run's lock is taken over).
vm_lock() {
  VM_LOCK=/tmp/pytty-vm-$1.lock
  local holder
  until mkdir "$VM_LOCK" 2>/dev/null; do
    holder=$(cat "$VM_LOCK/pid" 2>/dev/null || true)
    if [[ -n $holder ]] && ! kill -0 "$holder" 2>/dev/null; then rm -rf "$VM_LOCK"; continue; fi
    # No pid after a few seconds: the holder died between mkdir and writing it.
    if [[ -z $holder ]] && (($(date +%s) - $(stat -f %m "$VM_LOCK" 2>/dev/null || date +%s) > 5)); then rm -rf "$VM_LOCK"; continue; fi
    sleep 1
  done
  echo $$ >"$VM_LOCK/pid"
  vm_on_exit 'rm -rf "$VM_LOCK"'
}

# Hard wall-clock limit for the whole run (seconds): nothing may block for hours.
vm_limit() { VM_LIMIT=$1; VM_T0=$(date +%s); }
vm_left() { local l=$((VM_LIMIT - ($(date +%s) - VM_T0))); ((l > 10)) || l=10; echo "$l"; }
# Runs a command with what is left of the limit; SIGALRM ends it on time.
limited() { perl -e 'alarm shift; exec @ARGV or die' "$(vm_left)" "$@"; }

# A loaded host or guest now and then rejects the password login ("Permission denied":
# sshpass 5, ssh 255, rsync 12) before running anything; a quick failure like that is retried.
retry() {
  local try status start
  for try in 1 2 3 4; do
    start=$(date +%s)
    status=0
    "$@" || status=$?
    [[ $status == 5 || $status == 12 || $status == 255 ]] && (($(date +%s) - start < 10)) && ((try < 4)) || return $status
  done
}

# vm_ssh_connect <user> <password> <host> [port]: waits for SSH, then opens one background
# master connection that ssh_vm, scp_vm and rsync_vm share (fewer password logins to be
# rejected, and faster). Its fds are closed, or it would hold an output pipe open; it is shut
# down on exit.
vm_ssh_connect() {
  VM_USER=$1 VM_PASS=$2 VM_HOST=$3 VM_PORT=${4:-22}
  SSH_OPTS=(-o PubkeyAuthentication=no -o 'PreferredAuthentications=password,keyboard-interactive'
    -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=3
    -o ServerAliveInterval=15 -o ServerAliveCountMax=4 # a dead VM connection fails in a minute
    -o ControlMaster=auto -o "ControlPath=/tmp/pytty-vm-%C")
  local i
  for i in $(seq 150); do
    limited sshpass -p "$VM_PASS" ssh "${SSH_OPTS[@]}" -p "$VM_PORT" -o ControlMaster=yes -fN "$VM_USER@$VM_HOST" </dev/null >/dev/null 2>&1 && break
    ((i < 150)) || { echo "vm: no SSH to $VM_USER@$VM_HOST" >&2; return 1; }
    sleep 2
  done
  vm_on_exit 'ssh "${SSH_OPTS[@]}" -p "$VM_PORT" -O exit "$VM_USER@$VM_HOST" >/dev/null 2>&1'
}
ssh_vm() { retry limited sshpass -p "$VM_PASS" ssh "${SSH_OPTS[@]}" -p "$VM_PORT" "$VM_USER@$VM_HOST" "$@"; }
rsync_vm() { retry limited sshpass -p "$VM_PASS" rsync -a -e "ssh ${SSH_OPTS[*]} -p $VM_PORT" "$@"; }
# scp (Windows guests have no rsync): remote paths as "$VM_USER@$VM_HOST:C:/dir/file".
scp_vm() { retry limited sshpass -p "$VM_PASS" scp "${SSH_OPTS[@]}" -P "$VM_PORT" "$@"; }

# Tart: whether a VM is running, booting one headless, its IP.
tart_running() {
  "$TART" list --format json | python3 -I -c "import sys,json; sys.exit(0 if any(v['Name']=='$1' and v['State']=='running' for v in json.load(sys.stdin)) else 1)"
}
# tart_boot <vm> <log> [tart run args]: --no-graphics, so no window ever opens on the host.
tart_boot() {
  local vm=$1 log=$2
  shift 2
  tart_running "$vm" && return
  echo "vm: booting $vm (headless)"
  mkdir -p "$(dirname "$log")"
  nohup "$TART" run --no-graphics "$@" "$vm" >"$log" 2>&1 &
}
# The DHCP leases file can lose the VM (other VM tools rewrite it); ARP still finds it.
tart_ip() { "$TART" ip --wait 120 "$1" 2>/dev/null || "$TART" ip --resolver arp --wait 60 "$1"; }

# Host state next to VM numbers: they only mean something on a quiet host.
vm_host_note() {
  echo "host load average $(sysctl -n vm.loadavg), running VMs: $("$TART" list --format json | python3 -I -c "import sys,json; print(', '.join(v['Name'] for v in json.load(sys.stdin) if v['State']=='running') or 'none')")$(pgrep -qf 'qemu-system.*pytty-win-vm' && echo ', pytty-win-vm (QEMU)')"
}

# The arguments quoted for a remote shell; nothing at all for none (printf would give '').
qargs() { (($# == 0)) || printf '%q ' "$@"; }
