#!/usr/bin/env bash
# Windows in a local VM: Windows 11 ARM64 (official ISO, unattended install) in QEMU with HVF,
# headless (docs/building.md, Local VMs). Builds natively in the guest with the toolchain CI
# uses (Rust aarch64-pc-windows-msvc, MSVC Build Tools, Zig 0.16.0 x86_64 under emulation) and
# runs CI's scripts.
#
#   apps/windows/scripts/vm.sh create <iso>       one-time: install, then provision
#   apps/windows/scripts/vm.sh provision          (re)install the build tools (provision.ps1)
#   apps/windows/scripts/vm.sh build [cargo args] cargo build -p kukka-windows
#   apps/windows/scripts/vm.sh test [cargo args]  workspace tests, then the render goldens
#   apps/windows/scripts/vm.sh selftest           debug build + ConPTY + self-test.ps1
#   apps/windows/scripts/vm.sh install-test       release build + package.ps1 + test-install.ps1
#   apps/windows/scripts/vm.sh run <pwsh command> any command in the synced tree
#   apps/windows/scripts/vm.sh up | stop          boot / shut down the VM
#
# Results (logs, screenshots, golden diffs) -> build/windows/vm/<time>-<command>/. The tree is
# copied to C:\kukka; cargo's target dir (C:\kukka-target) and caches stay in the guest. The
# self-tests run in admin's desktop session (apps/windows/vm/run-interactive.ps1), as on CI's
# runners. Nothing opens on the host: QEMU runs with -display none; VNC on 127.0.0.1:5959 only
# (KUKKA_WIN_VNC=0 turns it off). Env: KUKKA_VM_TIMEOUT (seconds), KUKKA_VM_STOP=1.
set -euo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd -P)
source "$root/scripts/vm/lib.sh"
VM=kukka-win-vm
dir=$HOME/VMs/$VM
port=${KUKKA_WIN_SSH_PORT:-22022}
target=aarch64-pc-windows-msvc
cmd=${1:-}
shift || true

usage() { sed -n '2,20p' "$0" >&2; exit 2; }
running() { [[ -f $dir/qemu.pid ]] && kill -0 "$(cat "$dir/qemu.pid")" 2>/dev/null; }
monitor() { printf '%s\n' "$1" | nc -U "$dir/monitor.sock" >/dev/null 2>&1 || true; }

# boot [extra qemu args]: 6 cores, 8 GB, NVMe system disk (inbox driver), virtio-net (driver
# from virtio-win), USB keyboard and tablet, SSH on 127.0.0.1:$port. Display: ramfb (800x600,
# what Windows Setup can drive) until first-logon.ps1 has installed the virtio GPU driver,
# then virtio-gpu at 1920x1080.
boot() {
  running && return
  local display=(-device 'virtio-gpu-pci,xres=1920,yres=1080')
  [[ -f $dir/installed ]] || display=(-device ramfb)
  local vnc=(-vnc 127.0.0.1:59)
  [[ ${KUKKA_WIN_VNC:-1} == 0 ]] && vnc=()
  echo "vm: booting $VM (headless; SSH 127.0.0.1:$port${vnc:+, VNC 127.0.0.1:5959})"
  rm -f "$dir/monitor.sock"
  qemu-system-aarch64 -name "$VM" -machine virt,highmem=on,gic-version=3 -accel hvf -cpu host -smp 6 -m 8192 \
    -drive if=pflash,format=raw,readonly=on,file=/opt/homebrew/share/qemu/edk2-aarch64-code.fd \
    -drive if=pflash,format=raw,file="$dir/efivars.fd" \
    "${display[@]}" -device qemu-xhci -device usb-kbd -device usb-tablet \
    -drive if=none,id=sys,file="$dir/disk.qcow2",format=qcow2,discard=unmap,detect-zeroes=unmap \
    -device nvme,drive=sys,serial=kukka-sys,bootindex=1 \
    -netdev user,id=net0,hostfwd=tcp:127.0.0.1:"$port"-:22 -device virtio-net-pci,netdev=net0 \
    -display none ${vnc[@]+"${vnc[@]}"} -monitor unix:"$dir/monitor.sock",server,nowait \
    -daemonize -pidfile "$dir/qemu.pid" "$@" 2>>"$dir/qemu.log" \
    || { tail -5 "$dir/qemu.log" >&2; echo "vm: QEMU did not start" >&2; exit 1; }
}
shutdown_vm() {
  running || return 0
  ssh_vm 'Stop-Computer -Force' >/dev/null 2>&1 || monitor system_powerdown
  local i
  for i in $(seq 120); do running || return 0; sleep 1; done
  monitor quit
}

# The guest's PATH from the registry (sshd keeps the one it started with), cargo's target dir.
envsetup='$env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User"); $env:CARGO_TARGET_DIR = "C:\kukka-target"; $env:CARGO_TERM_COLOR = "always"; $env:RUST_BACKTRACE = "1"; $ErrorActionPreference = "Stop"; $PSNativeCommandUseErrorActionPreference = $true; Set-Location C:\kukka'
guest() { ssh_vm "$envsetup; $1"; }
# Runs a command in admin's desktop session (session 1), where windows are drawn.
interactive() { guest "C:\kukka\apps\windows\vm\run-interactive.ps1 -Command '${1//\'/\'\'}' -TimeoutSec ${2:-600}"; }

create() {
  local iso=${1:?usage: vm.sh create <Windows 11 ARM64 ISO>} virtio=$HOME/VMs/downloads/virtio-win.iso cfg
  [[ -f $dir/disk.qcow2 ]] && { echo "vm: $dir/disk.qcow2 exists" >&2; exit 1; }
  [[ -f $virtio ]] || curl -fL -A "$VM_UA" -o "$virtio" \
    https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/stable-virtio/virtio-win.iso
  mkdir -p "$dir"
  qemu-img create -q -f qcow2 "$dir/disk.qcow2" 64G
  cp /opt/homebrew/share/qemu/edk2-arm-vars.fd "$dir/efivars.fd"
  # The config disk: autounattend.xml (Windows Setup looks for it on every drive), the
  # first-logon script and its helpers.
  cfg=$(mktemp -d)
  cp "$root/apps/windows/vm/autounattend.xml" "$root/apps/windows/vm/"*.ps1 "$cfg/"
  hdiutil makehybrid -quiet -iso -joliet -default-volume-name KUKKACFG -o "$dir/config.iso" "$cfg"
  rm -rf "$cfg"
  boot -drive if=none,id=inst,media=cdrom,readonly=on,file="$iso" -device usb-storage,drive=inst,bootindex=0 \
    -drive if=none,id=virtio,media=cdrom,readonly=on,file="$virtio" -device usb-storage,drive=virtio \
    -drive if=none,id=cfg,media=cdrom,readonly=on,file="$dir/config.iso" -device usb-storage,drive=cfg
  # "Press any key to boot from CD or DVD" shows for 5 s after the firmware hands over (about
  # 3 s in). Not longer: Enter must not reach Setup's own window, where Cancel has the focus.
  local i
  for i in $(seq 8); do monitor 'sendkey ret'; sleep 1; done
  echo "vm: installing Windows (unattended, about 20-40 min); watch: vnc://127.0.0.1:5959"
  # sshd answers once first-logon.ps1 has installed it; the forwarded port itself is always open.
  until ssh-keyscan -T 5 -p "$port" 127.0.0.1 2>/dev/null | grep -q ssh; do
    (($(vm_left) > 10)) || { echo "vm: no SSH after the install, see vnc://127.0.0.1:5959" >&2; exit 1; }
    sleep 15
  done
  vm_ssh_connect admin admin 127.0.0.1 "$port"
  until ssh_vm 'Test-Path C:\kukka-vm\ready' 2>/dev/null | grep -q True; do sleep 10; done
  # Without the install media from now on, with the virtio GPU.
  shutdown_vm
  touch "$dir/installed"
  boot
  vm_ssh_connect admin admin 127.0.0.1 "$port"
  provision
}

provision() {
  ssh_vm 'New-Item -ItemType Directory -Force C:\kukka-vm | Out-Null'
  scp_vm "$root/apps/windows/vm/provision.ps1" "$root/apps/windows/vm/run-interactive.ps1" "admin@127.0.0.1:C:/kukka-vm/"
  ssh_vm 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\kukka-vm\provision.ps1'
}

# The tree as tar (git's file list: tracked and untracked, not ignored), unpacked into a fresh
# C:\kukka; tar keeps the mtimes, so cargo only rebuilds what changed.
sync_tree() {
  echo "vm: syncing to $VM"
  (cd "$root" && git ls-files -co --exclude-standard -z | xargs -0 tar -cf "$out/tree.tar" --no-mac-metadata 2>/dev/null)
  scp_vm "$out/tree.tar" "admin@127.0.0.1:C:/kukka-vm/tree.tar"
  rm -f "$out/tree.tar"
  ssh_vm 'if (Test-Path C:\kukka) { Remove-Item -Recurse -Force C:\kukka }; New-Item -ItemType Directory C:\kukka | Out-Null; tar -xf C:\kukka-vm\tree.tar -C C:\kukka'
}

# fetch <guest dir> : copies a guest folder's files to $out.
fetch() { scp_vm -r "admin@127.0.0.1:$1/*" "$out/" 2>/dev/null || true; }

case $cmd in
  create | provision | build | test | selftest | install-test | run | up | stop) ;;
  *) usage ;;
esac
vm_lock "$VM"
vm_limit "${KUKKA_VM_TIMEOUT:-$([[ $cmd == create ]] && echo 10800 || echo 3600)}"
[[ $cmd == create ]] && { create "$@"; exit; }
[[ -f $dir/disk.qcow2 ]] || { echo "vm: no $VM: apps/windows/scripts/vm.sh create <iso>" >&2; exit 1; }
if [[ $cmd == stop ]]; then
  running && vm_ssh_connect admin admin 127.0.0.1 "$port"
  shutdown_vm
  exit
fi
boot
vm_ssh_connect admin admin 127.0.0.1 "$port"
[[ $cmd == up ]] && exit
[[ $cmd == provision ]] && { provision; exit; }

out=$root/build/windows/vm/$(date +%Y%m%d-%H%M%S)-$cmd
mkdir -p "$out"
sync_tree
start=$(date +%s)
status=0
{
  case $cmd in
    build) guest "cargo build -p kukka-windows --target $target $(qargs "$@")" ;;
    run) guest "$*" ;;
    test)
      # As CI: everything but the render goldens, then the goldens (even after a failure).
      t=0
      guest "cargo test --workspace --exclude kukka-ffi --target $target $(qargs "$@") -- --skip golden_images" || t=$?
      guest "cargo test -p kukka-render --target $target --test golden" || t=$?
      fetch "C:/kukka-target/$target/tmp/golden/windows"
      exit $t
      ;;
    selftest)
      guest "cargo build -p kukka-windows --target $target; bash apps/windows/scripts/fetch-conpty.sh $target debug; Remove-Item -Recurse -Force -ErrorAction SilentlyContinue C:\kukka-vm\out; New-Item -ItemType Directory C:\kukka-vm\out | Out-Null"
      t=0
      interactive "\$exe = 'C:\kukka-target\\$target\debug\kukka.exe'; apps/windows/scripts/self-test.ps1 -Exe \$exe -Cli \$exe -Out C:\kukka-vm\out" 600 || t=$?
      fetch C:/kukka-vm/out
      exit $t
      ;;
    install-test)
      guest "cargo build --release -p kukka-windows --target $target; bash apps/windows/scripts/fetch-conpty.sh $target release; Remove-Item -Recurse -Force -ErrorAction SilentlyContinue C:\kukka-vm\dist, C:\kukka-vm\out; apps/windows/packaging/package.ps1 -Target $target -OutDir C:\kukka-vm\dist"
      t=0
      interactive "apps/windows/packaging/test-install.ps1 -Setup (Get-Item C:\kukka-vm\dist\kukka-setup-*.exe).FullName -Out C:\kukka-vm\out" 900 || t=$?
      fetch C:/kukka-vm/out
      fetch C:/kukka-vm/dist
      exit $t
      ;;
  esac
} 2>&1 | tee "$out/run.log" || status=${PIPESTATUS[0]}
{ echo "kukka-windows $cmd in $VM (QEMU, Windows 11 ARM64), $(date '+%Y-%m-%d %H:%M')"; vm_host_note; } >"$out/vm.txt"
echo "vm: $cmd $([[ $status == 0 ]] && echo PASSED || echo "FAILED ($status)") in $(($(date +%s) - start))s; results $out"
[[ ${KUKKA_VM_STOP:-0} != 1 ]] || shutdown_vm
exit "$status"
