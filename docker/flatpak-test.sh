#!/usr/bin/env bash
# Runs inside kukka-linux:dev, privileged: installs build/linux/packages/kukka.flatpak and
# runs it headless. The script checks that the shell runs on the host (here: the container),
# not in the sandbox, and that quitting names the running `sleep` (the foreground process
# can only be read on the host): kukka-host-agent at work. package-flatpak-host-shell.png
# shows the host shell, package-flatpak.png the quit confirmation. The output of the app and
# of its headless session goes to build/linux/package-flatpak.log, because in a container it
# has many normal portal, D-Bus and input method messages. The script shows the end of the
# log only when the test fails.
set -euo pipefail

flatpak install -y --noninteractive --reinstall --bundle /src/build/linux/packages/kukka.flatpak >/dev/null
export KUKKA_FLATPAK=1
export KUKKA_DEBUG_SCRIPT=$'type test -e /.flatpak-info && echo "shell in the SANDBOX" || echo "shell on the HOST: $(. /etc/os-release; echo $PRETTY_NAME)"\\n\nexpect shell \nexpect-windows 1\nshot host-shell\ntype sleep 600\\n\ndo quit'
log=build/linux/package-flatpak.log
if /src/docker/screenshot.sh /src/build/linux/package-flatpak.png >"/src/$log" 2>&1; then
    echo "Flatpak install test passed, log: $log"
else
    status=$?
    echo "Flatpak install test failed (exit status $status), last lines of $log:" >&2
    tail -n 60 "/src/$log" >&2
    exit "$status"
fi
