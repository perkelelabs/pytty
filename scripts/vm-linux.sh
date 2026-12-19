#!/usr/bin/env bash
# Linux in a local VM: Fedora 44 Workstation (GNOME on Wayland, arm64) in Tart, headless
# (docs/building.md, Local VMs). What Docker cannot give: a real gnome-shell session with its
# portals (GlobalShortcuts, notifications) and a real GTK desktop.
#
#   scripts/vm-linux.sh create                 one-time: pytty-linux-vm from Fedora's cloud image
#   scripts/vm-linux.sh build [cargo args]     cargo build -p pytty-linux in the guest
#   scripts/vm-linux.sh test [cargo args]      cargo test --workspace + desktop file check
#   scripts/vm-linux.sh smoke [name|file|-] [light|dark]
#                                              runs pytty-linux in the GNOME session with
#                                              PYTTY_DEBUG_SCRIPT (preset
#                                              apps/linux/screenshots/<name>.steps, a steps file,
#                                              or stdin); PNGs -> build/linux/vm/<time>-<name>/
#   scripts/vm-linux.sh run <command>          any command in the synced tree (session env set)
#
# The tree is rsynced to ~/pytty in the guest; cargo's registry and target dir stay in the guest
# (~/.cargo, ~/pytty-target), so builds are incremental. Env: PYTTY_LINUX_VM (default
# pytty-linux-vm), PYTTY_VM_TIMEOUT (seconds), PYTTY_VM_STOP=1 shuts the VM down afterwards.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
source "$root/scripts/vm/lib.sh"
VM=${PYTTY_LINUX_VM:-pytty-linux-vm}
cmd=${1:-}
shift || true

usage() { sed -n '2,15p' "$0" >&2; exit 2; }

# One-time setup: Fedora 44 Cloud Base (official image, pinned by SHA-256), grown to 40 GB,
# cloud-init (scripts/vm/linux-user-data.yaml: admin/admin, password SSH), then
# scripts/vm/linux-provision.sh (Workstation, gdm auto-login, build dependencies, Zig, Rust).
create() {
  local image=Fedora-Cloud-Base-Generic-44-1.7.aarch64.qcow2
  local sha=55c60a3b80d3616a08705afd0459e75fe9f03c54aba7a46e4002a41a72fa0d5b
  local dir=$HOME/VMs/downloads vmdir=$HOME/.tart/vms/$VM seed
  "$TART" list --quiet --source local | grep -qx "$VM" && { echo "vm: $VM exists" >&2; exit 1; }
  mkdir -p "$dir"
  [[ -f $dir/$image ]] || curl -fL -A "$VM_UA" -o "$dir/$image" \
    "https://dl.fedoraproject.org/pub/fedora/linux/releases/44/Cloud/aarch64/images/$image"
  [[ $(shasum -a 256 "$dir/$image" | cut -d' ' -f1) == "$sha" ]] || { echo "vm: $image checksum mismatch" >&2; exit 1; }
  "$TART" create --linux --disk-size 40 "$VM"
  qemu-img convert -O raw "$dir/$image" "$vmdir/disk.img"
  qemu-img resize -f raw "$vmdir/disk.img" 40G
  "$TART" set "$VM" --cpu 6 --memory 8192 --display 1920x1080
  seed=$(mktemp -d)
  cp "$root/scripts/vm/linux-user-data.yaml" "$seed/user-data"
  printf 'instance-id: %s-1\nlocal-hostname: %s\n' "$VM" "$VM" >"$seed/meta-data"
  mkdir -p "$HOME/VMs/$VM"
  hdiutil makehybrid -quiet -iso -joliet -default-volume-name cidata -o "$HOME/VMs/$VM/seed.iso" "$seed"
  rm -rf "$seed"
  tart_boot "$VM" "$HOME/VMs/$VM/run.log" --disk "$HOME/VMs/$VM/seed.iso:ro"
  vm_ssh_connect admin admin "$(tart_ip "$VM")"
  rsync_vm "$root/scripts/vm/linux-provision.sh" "admin@$VM_HOST:provision.sh"
  ssh_vm './provision.sh 2>&1 | tail -20'
  # The graphical session (gdm auto-login) starts on the next boot, without the seed disk.
  "$TART" stop "$VM"
}

[[ $cmd == create ]] && { vm_limit 7200; vm_lock "$VM"; create; exit; }
case $cmd in build | test | smoke | run) ;; *) usage ;; esac
"$TART" list --quiet --source local 2>/dev/null | grep -qx "$VM" \
  || { echo "vm: VM '$VM' not found: scripts/vm-linux.sh create" >&2; exit 1; }
vm_lock "$VM"
vm_limit "${PYTTY_VM_TIMEOUT:-3600}"

# A smoke script is read now, before stdin is handed to ssh.
if [[ $cmd == smoke ]]; then
  name=${1:-window}
  preset=$root/apps/linux/screenshots/$name.steps
  if [[ $name == - ]]; then name=stdin; steps=$(cat)
  elif [[ -f $preset ]]; then steps=$(cat "$preset")
  elif [[ -f $name ]]; then steps=$(cat "$name"); name=$(basename "$name" .steps)
  else echo "vm: no preset or file '$name'" >&2; exit 2
  fi
  scheme=${2:-dark}
fi

tart_boot "$VM" "$HOME/VMs/$VM/run.log"
vm_ssh_connect admin admin "$(tart_ip "$VM")"

# The tree without build output; cargo's own state stays in the guest.
echo "vm: syncing to $VM ($VM_HOST)"
rsync_vm --delete --exclude /target --exclude /build --exclude .git --exclude .DS_Store \
  --exclude /apps/macos/.build "$root/" "admin@$VM_HOST:pytty/"

# The guest's environment: cargo, the target dir, and the GNOME session (its Wayland display
# and D-Bus, from the user manager that gnome-session filled in).
envsetup='source ~/.cargo/env; export CARGO_TARGET_DIR=~/pytty-target CARGO_TERM_COLOR=always
eval "$(systemctl --user show-environment | grep -E "^(WAYLAND_DISPLAY|DISPLAY|XAUTHORITY|XDG_CURRENT_DESKTOP|XDG_SESSION_TYPE|XDG_SESSION_DESKTOP|DBUS_SESSION_BUS_ADDRESS)=" | sed "s/^/export /")"
cd ~/pytty'
guest() { ssh_vm "$envsetup
$1"; }

start=$(date +%s)
status=0
case $cmd in
  build) guest "cargo build -p pytty-linux -p pytty-ptyd $(qargs "$@")" || status=$? ;;
  test) guest "cargo test --workspace $(qargs "$@") && desktop-file-validate apps/linux/data/*.desktop" || status=$? ;;
  run) guest "$*" || status=$? ;;
  smoke)
    out=$root/build/linux/vm/$(date +%Y%m%d-%H%M%S)-$name
    mkdir -p "$out"
    printf '%s\n' "$steps" >"$out/steps.txt"
    rsync_vm "$out/steps.txt" "admin@$VM_HOST:/tmp/pytty-vm-steps.txt"
    adw=prefer-dark
    [[ $scheme == light ]] && adw=prefer-light
    # The desktop entry gives the portals and the shell an app id (com.perkelelabs.PyTTY); the
    # scope name app-<id>-<n> is how xdg-desktop-portal identifies a host app.
    guest "cargo build -p pytty-linux -p pytty-ptyd 2>&1 | tail -3
      mkdir -p ~/.local/share/applications ~/.local/bin && ln -sf \$CARGO_TARGET_DIR/debug/pytty-linux ~/.local/bin/pytty
      sed \"s|^Exec=pytty|Exec=\$HOME/.local/bin/pytty|\" apps/linux/data/com.perkelelabs.PyTTY.desktop > ~/.local/share/applications/com.perkelelabs.PyTTY.desktop
      rm -rf /tmp/pytty-vm-shots && mkdir -p /tmp/pytty-vm-shots
      PYTTY_DEBUG_SCRIPT=\"\$(cat /tmp/pytty-vm-steps.txt)\" PYTTY_SCREENSHOT=/tmp/pytty-vm-shots/$name.png \
        ADW_DEBUG_COLOR_SCHEME=$adw timeout 120 systemd-run --user --scope --quiet --unit=app-com.perkelelabs.PyTTY-vm\$\$ \
        \$CARGO_TARGET_DIR/debug/pytty-linux" 2>&1 | tee "$out/run.log" || status=${PIPESTATUS[0]}
    rsync_vm "admin@$VM_HOST:/tmp/pytty-vm-shots/" "$out/" || true
    { echo "pytty-linux smoke $name in $VM, $(date '+%Y-%m-%d %H:%M')"; vm_host_note; } >"$out/vm.txt"
    ls "$out"/*.png 2>/dev/null || { echo "vm: no screenshots" >&2; [[ $status != 0 ]] || status=1; }
    ;;
esac
echo "vm: $cmd $([[ $status == 0 ]] && echo PASSED || echo "FAILED ($status)") in $(($(date +%s) - start))s"
[[ ${PYTTY_VM_STOP:-0} != 1 ]] || "$TART" stop "$VM" >/dev/null
exit "$status"
