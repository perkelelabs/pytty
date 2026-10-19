#!/usr/bin/env bash
# Runs inside kukka-linux:dev, privileged: installs build/linux/packages/kukka.flatpak and
# runs it headless. The script checks that the shell runs on the host (here: the container),
# not in the sandbox, and that quitting names the running `sleep` (the foreground process
# can only be read on the host): kukka-host-agent at work. package-flatpak-host-shell.png
# shows the host shell, package-flatpak.png the quit confirmation.
set -euo pipefail

flatpak install -y --noninteractive --reinstall --bundle /src/build/linux/packages/kukka.flatpak >/dev/null
export KUKKA_FLATPAK=1
export KUKKA_DEBUG_SCRIPT=$'type test -e /.flatpak-info && echo "shell in the SANDBOX" || echo "shell on the HOST: $(. /etc/os-release; echo $PRETTY_NAME)"\\n\nexpect shell \nexpect-windows 1\nshot host-shell\ntype sleep 600\\n\ndo quit'
/src/docker/screenshot.sh /src/build/linux/package-flatpak.png
