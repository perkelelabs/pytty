# Sourced by the GUI test scripts (smoke.sh, checks.sh, bench.sh, latency.sh): they run in the
# Tart VM (scripts/vm.sh), never on the user's screen. A host run needs PYTTY_ALLOW_HOST_GUI=1,
# set only with the user's OK. kern.hv_vmm_present is 1 inside a virtual machine.
if [[ $(sysctl -n kern.hv_vmm_present 2>/dev/null) != 1 && -z ${PYTTY_ALLOW_HOST_GUI:-} ]]; then
  echo "$(basename "$0"): refusing to open test windows on this screen; run it in the VM:" \
    "apps/macos/scripts/vm.sh $(basename "$0" .sh) ... (PYTTY_ALLOW_HOST_GUI=1 only with the user's OK)" >&2
  exit 2
fi
