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
# The build-info of the deployment names the version of the app. A running kukka reads it
# on the host through the link `active`, because the sandbox sees only its own deployment.
info=$(flatpak info --show-location dev.kukka.Kukka)/../active/files/share/kukka/build-info
cat "$info"
grep -qx "version = \"$(flatpak run dev.kukka.Kukka --version 2>/dev/null | cut -d' ' -f2)\"" "$info" \
    || { echo "flatpak: $info does not name the version of kukka" >&2; exit 1; }
export KUKKA_FLATPAK=1
# One session bus for all launches, as in a desktop session: its Flatpak session helper runs
# what the app starts on the host (the host agent, the pty daemon) and outlives each launch.
KUKKA_SHELL_BUS=$(dbus-daemon --session --fork --print-address)
export KUKKA_SHELL_BUS
export KUKKA_DEBUG_SCRIPT=$'type test -e /.flatpak-info && echo "shell in the SANDBOX" || echo "shell on the HOST: $(. /etc/os-release; echo $PRETTY_NAME)"\\n\nexpect shell \nexpect-windows 1\nshot host-shell\ntype sleep 600\\n\ndo quit'
log=build/linux/package-flatpak.log
: >"/src/$log"
# One headless run of the app, its output appended to the log; on failure the end of it.
run() {
    local status=0
    /src/docker/screenshot.sh "/src/build/linux/$1" >>"/src/$log" 2>&1 || status=$?
    if ((status != 0)); then
        echo "Flatpak install test failed ($1, exit status $status), last lines of $log:" >&2
        tail -n 60 "/src/$log" >&2
        exit "$status"
    fi
}
fail() {
    echo "flatpak: $*; last lines of $log:" >&2
    tail -n 60 "/src/$log" >&2
    exit 1
}
run package-flatpak.png

# Links: the sandbox has neither the path nor the editor. The host agent finds the path, and a
# Ctrl-click starts the editor on the host. A folder goes to the file manager of the host (a fake
# one), which the sandbox sees with --talk-name. (The first lookup can come before the agent is
# ready. That answer counts for a second, so the script hovers, waits and then clicks.)
link=/opt/kukka-link
mkdir -p ~/.config/kukka "$link"
printf '[links]\neditor = "%s/editor {path}"\n' "$link" >~/.config/kukka/config.toml
printf '#!/bin/sh\necho "$1" >%s/opened\n' "$link" >"$link/editor"
chmod +x "$link/editor"
touch "$link/note.txt"
export KUKKA_DEBUG_SCRIPT=$'type clear && echo '"$link"$'/note.txt $((1+2))\\n\nexpect note.txt 3\nhover 3 0\nexec sleep 1.5\nctrl-click 3 0\nexec sleep 1\ntype clear && echo '"$link"$' is a folder $((2+3))\\n\nexpect folder 5\nhover 3 0\nexec sleep 1.5\nctrl-click 3 0\nexec sleep 1'
DBUS_SESSION_BUS_ADDRESS="$KUKKA_SHELL_BUS" \
    python3 -I /src/apps/linux/screenshots/file-manager.py "$link/shown" 2>>"/src/$log" &
file_manager=$!
run package-flatpak-link.png
kill "$file_manager"
[[ $(cat "$link/opened" 2>/dev/null) == "$link/note.txt" ]] \
    || fail "Ctrl-click on a path of the host did not start the editor on the host"
grep -q "^ShowFolders file://$link " "$link/shown" \
    || fail "Ctrl-click on a folder of the host did not call the file manager of the host"
rm ~/.config/kukka/config.toml

# Programs outlive the app (`[restore] processes`): the daemon is the host agent's --ptyd
# mode on the host. The first launch leaves a program waiting for input and quits
# (`keep-programs`); the daemon must still run. The second launch must show the same
# program, which answers into a file on the host. That run ends the programs, and the
# daemon must be gone afterwards. The daemon starts detached, so no sandbox stays after a
# quit. (No systemd here: scopes and logout are not exercised.)
marker=/tmp/kukka-flatpak-reattach
rm -f "$marker"
daemon() { pgrep -f 'kukka-host-agent --ptyd' >/dev/null; }
export KUKKA_DEBUG_SCRIPT=$'keep-programs\ntype sh -c \'echo waiting; read word; echo "got-$word" | tee '"$marker"$'\'\\n\nexpect waiting'
run package-flatpak-keep.png
daemon || fail "no pty daemon on the host after the app quit"
# The daemon started detached: no `flatpak-spawn` waits for it, so the sandbox of the first
# launch ended with the app. `flatpak ps` lists an instance for some seconds after its
# processes are gone.
pgrep -af 'kukka-host-agent --ptyd' | grep -q -- --detach \
    && fail "the pty daemon still has --detach: the agent did not start it again"
pgrep -f 'flatpak-spawn.*--ptyd' >/dev/null && fail "flatpak-spawn waits for the pty daemon"
for _ in $(seq 100); do flatpak ps --columns=application | grep -q dev.kukka.Kukka || break; sleep 0.1; done
flatpak ps --columns=application | grep -q dev.kukka.Kukka \
    && fail "the sandbox of the first launch outlived the app"
daemon || fail "the pty daemon ended with the sandbox"
export KUKKA_DEBUG_SCRIPT=$'expect-windows 1\nexpect waiting\ntype again\\n\nexpect got-again'
run package-flatpak-reattach.png
[[ $(cat "$marker" 2>/dev/null) == got-again ]] \
    || fail "the program of the first launch did not answer in the second"
for _ in $(seq 50); do daemon || break; sleep 0.1; done
if daemon; then fail "the pty daemon outlived its last program"; fi
echo "Flatpak install test passed (programs outlive the app), log: $log"
