#!/usr/bin/env bash
# Runs inside kukka-linux:dev, privileged: installs build/linux/packages/kukka.flatpak and
# runs it headless. The script checks that the shell runs on the host (here: the container),
# not in the sandbox: that is kukka-host-agent at work.
set -euo pipefail

flatpak install -y --noninteractive --bundle /src/build/linux/packages/kukka.flatpak >/dev/null
export KUKKA_FLATPAK=1
export KUKKA_DEBUG_SCRIPT=$'type test -e /.flatpak-info && echo "shell in the SANDBOX" || echo "shell on the HOST: $(. /etc/os-release; echo $PRETTY_NAME)"\\n\nexpect shell \nexpect-windows 1'
/src/docker/screenshot.sh /src/build/linux/package-flatpak.png
