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

# Programs outlive the app (`[restore] processes`): the daemon is the host agent's --ptyd
# mode on the host. The first launch leaves a program waiting for input and quits
# (`keep-programs`); the daemon must still run. The second launch must show the same
# program, which answers into a file on the host. That run ends the programs, and the
# daemon must be gone afterwards. (No systemd here: scopes and logout are not exercised.)
marker=/tmp/kukka-flatpak-reattach
rm -f "$marker"
daemon() { pgrep -f 'kukka-host-agent --ptyd' >/dev/null; }
export KUKKA_DEBUG_SCRIPT=$'keep-programs\ntype sh -c \'echo waiting; read word; echo "got-$word" | tee '"$marker"$'\'\\n\nexpect waiting'
/src/docker/screenshot.sh /src/build/linux/package-flatpak-keep.png
daemon || { echo "flatpak: no pty daemon on the host after the app quit" >&2; exit 1; }
export KUKKA_DEBUG_SCRIPT=$'expect-windows 1\nexpect waiting\ntype again\\n\nexpect got-again'
/src/docker/screenshot.sh /src/build/linux/package-flatpak-reattach.png
[[ $(cat "$marker" 2>/dev/null) == got-again ]] \
    || { echo "flatpak: the program of the first launch did not answer in the second" >&2; exit 1; }
for _ in $(seq 50); do daemon || break; sleep 0.1; done
if daemon; then echo "flatpak: the pty daemon outlived its last program" >&2; exit 1; fi
echo "flatpak: programs outlive the app ok"
