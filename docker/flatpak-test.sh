#!/usr/bin/env bash
# Runs inside pytty-linux:dev, privileged: installs build/linux/packages/pytty.flatpak and
# runs it headless. The script checks that the shell runs on the host (here: the container),
# not in the sandbox, and that quitting names the running `sleep` (the foreground process
# can only be read on the host): pytty-host-agent at work. package-flatpak-host-shell.png
# shows the host shell, package-flatpak.png the quit confirmation. The output of the app and
# of its headless session goes to build/linux/package-flatpak.log, because in a container it
# has many normal portal, D-Bus and input method messages. The script shows the end of the
# log only when the test fails. Last, Relaunch to Update with a bundle B.
set -euo pipefail

flatpak install -y --noninteractive --reinstall --bundle /src/build/linux/packages/pytty.flatpak >/dev/null
# The build-info of the deployment names the version of the app. A running pytty reads it
# on the host through the link `active`, because the sandbox sees only its own deployment.
info=$(flatpak info --show-location com.perkelelabs.PyTTY)/../active/files/share/pytty/build-info
cat "$info"
grep -qx "version = \"$(flatpak run com.perkelelabs.PyTTY --version 2>/dev/null | cut -d' ' -f2)\"" "$info" \
    || { echo "flatpak: $info does not name the version of pytty" >&2; exit 1; }
export PYTTY_FLATPAK=1
# One session bus for all launches, as in a desktop session: its Flatpak session helper runs
# what the app starts on the host (the host agent, the pty daemon) and outlives each launch.
PYTTY_SHELL_BUS=$(dbus-daemon --session --fork --print-address)
export PYTTY_SHELL_BUS
export PYTTY_DEBUG_SCRIPT=$'type test -e /.flatpak-info && echo "shell in the SANDBOX" || echo "shell on the HOST: $(. /etc/os-release; echo $PRETTY_NAME)"\\n\nexpect shell \nexpect-windows 1\nshot host-shell\ntype sleep 600\\n\ndo quit'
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
link=/opt/pytty-link
mkdir -p ~/.config/pytty "$link"
printf '[links]\neditor = "%s/editor {path}"\n' "$link" >~/.config/pytty/config.toml
printf '#!/bin/sh\necho "$1" >%s/opened\n' "$link" >"$link/editor"
chmod +x "$link/editor"
touch "$link/note.txt"
export PYTTY_DEBUG_SCRIPT=$'type clear && echo '"$link"$'/note.txt $((1+2))\\n\nexpect note.txt 3\nhover 3 0\nexec sleep 1.5\nctrl-click 3 0\nexec sleep 1\ntype clear && echo '"$link"$' is a folder $((2+3))\\n\nexpect folder 5\nhover 3 0\nexec sleep 1.5\nctrl-click 3 0\nexec sleep 1'
DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" \
    python3 -I /src/apps/linux/screenshots/file-manager.py "$link/shown" 2>>"/src/$log" &
file_manager=$!
run package-flatpak-link.png
kill "$file_manager"
[[ $(cat "$link/opened" 2>/dev/null) == "$link/note.txt" ]] \
    || fail "Ctrl-click on a path of the host did not start the editor on the host"
grep -q "^ShowFolders file://$link " "$link/shown" \
    || fail "Ctrl-click on a folder of the host did not call the file manager of the host"
rm ~/.config/pytty/config.toml

# Programs outlive the app (`[restore] processes`): the daemon is the host agent's --ptyd
# mode on the host. The first launch leaves a program waiting for input and quits
# (`keep-programs`); the daemon must still run. The second launch must show the same
# program, which answers into a file on the host. That run ends the programs, and the
# daemon must be gone afterwards. The daemon starts detached, so no sandbox stays after a
# quit. (No systemd here: scopes and logout are not exercised.)
marker=/tmp/pytty-flatpak-reattach
rm -f "$marker"
daemon() { pgrep -f 'pytty-host-agent --ptyd' >/dev/null; }
export PYTTY_DEBUG_SCRIPT=$'keep-programs\ntype sh -c \'echo waiting; read word; echo "got-$word" | tee '"$marker"$'\'\\n\nexpect waiting'
run package-flatpak-keep.png
daemon || fail "no pty daemon on the host after the app quit"
# The daemon started detached: no `flatpak-spawn` waits for it, so the sandbox of the first
# launch ended with the app. `flatpak ps` lists an instance for some seconds after its
# processes are gone.
pgrep -af 'pytty-host-agent --ptyd' | grep -q -- --detach \
    && fail "the pty daemon still has --detach: the agent did not start it again"
pgrep -f 'flatpak-spawn.*--ptyd' >/dev/null && fail "flatpak-spawn waits for the pty daemon"
for _ in $(seq 100); do flatpak ps --columns=application | grep -q com.perkelelabs.PyTTY || break; sleep 0.1; done
flatpak ps --columns=application | grep -q com.perkelelabs.PyTTY \
    && fail "the sandbox of the first launch outlived the app"
daemon || fail "the pty daemon ended with the sandbox"
export PYTTY_DEBUG_SCRIPT=$'expect-windows 1\nexpect waiting\ntype again\\n\nexpect got-again'
run package-flatpak-reattach.png
[[ $(cat "$marker" 2>/dev/null) == got-again ]] \
    || fail "the program of the first launch did not answer in the second"
for _ in $(seq 50); do daemon || break; sleep 0.1; done
if daemon; then fail "the pty daemon outlived its last program"; fi

# Relaunch to Update (docs/linux.md "Relaunch to Update"). Bundle B is the deployment of A
# with another version in build-info, as a new commit. The first launch keeps a program and
# waits while B is installed: /app/.updated, then the notice with the version of B. Its
# "Relaunch to Update" calls the Spawn of the portal and ends. The new sandbox has the
# commit of B, shows the same program, and the daemon runs the file of B (ADR 0023). The new
# instance has only the permissions of the app (the override), and its output goes to the
# bus, so this bus writes to the log.
app=com.perkelelabs.PyTTY
commit_a=$(flatpak info --show-commit $app)
b=/tmp/pytty-b
rm -rf "$b" /tmp/pytty-b-repo
cp -a "$(flatpak info --show-location $app)" "$b"
sed -i 's/^version = .*/version = "99.0.0"/' "$b/files/share/pytty/build-info"
# ostree keeps a file of the same content as one file (one inode): one more byte at the end
# makes the agent of B another file, so the daemon must replace itself with it.
printf '\0' >> "$b/files/libexec/pytty-host-agent"
flatpak build-export /tmp/pytty-b-repo "$b" stable >/dev/null
flatpak build-bundle /tmp/pytty-b-repo /tmp/pytty-b.flatpak $app stable
dir=/src/build/linux/flatpak-restart
rm -rf "$dir"
mkdir -p "$dir"
flatpak override --filesystem=/src/build/linux --env=PYTTY_LOG=info $app
PYTTY_SHELL_BUS=unix:path=$(mktemp -u /tmp/pytty-bus.XXXXXX)
dbus-daemon --session --nofork --address="$PYTTY_SHELL_BUS" 2>>"/src/$log" &
bus=$!
for _ in $(seq 50); do [[ -S ${PYTTY_SHELL_BUS#unix:path=} ]] && break; sleep 0.1; done
host() { echo "exec flatpak-spawn --host sh -c '$1' > $dir/$2"; }
PYTTY_DEBUG_SCRIPT=$(cat <<STEPS
keep-programs
type clear; echo "marker-\$((40+2))"; sleep 600\\n
expect marker-42
$(host 'pgrep -f "^sleep 600"' sleep-before)
$(host 'pgrep -f "[p]ytty-host-agent --ptyd"' daemon-before)
exec touch $dir/ready
exec while [ ! -e $dir/installed ]; do sleep 0.2; done
exec test -e /app/.updated && echo "package-flatpak-restart-check updated: ok" >&2 || echo "package-flatpak-restart-check updated: FAIL" >&2
check-update
notice shown New version v99.0.0 is installed.
notice-click Relaunch to Update
restarted
expect-windows 1
check-text marker marker-42
notice no-notice hidden
exec sed -n "s/^app-commit=//p" /.flatpak-info > $dir/commit
$(host 'pgrep -f "^sleep 600"' sleep-after)
$(host 'd=$(pgrep -f "[p]ytty-host-agent --ptyd"); echo "$d $(readlink /proc/$d/exe)"' daemon)
STEPS
)
export PYTTY_DEBUG_SCRIPT
(
    for _ in $(seq 600); do [[ -e $dir/ready ]] && break; sleep 0.1; done
    flatpak install -y --noninteractive --bundle /tmp/pytty-b.flatpak >>"/src/$log" 2>&1
    touch "$dir/installed"
) &
run package-flatpak-restart.png
commit_b=$(flatpak info --show-commit $app)
kill "$bus"
flatpak override --reset $app
pkill -f 'sleep 600' || true
grep -a -- '-check ' "/src/$log" | grep -a package-flatpak-restart
grep -aq -- '-check .*: FAIL' "/src/$log" && fail "a check of Relaunch to Update failed"
grep -aq -- 'package-flatpak-restart-restarted-check marker: ok' "/src/$log" \
    || fail "the new instance did not show the program of the first one"
[[ $commit_b != "$commit_a" ]] || fail "bundle B did not install a new commit"
[[ $(cat "$dir/commit") == "$commit_b" ]] \
    || fail "the new instance runs commit $(cat "$dir/commit"), not $commit_b of B"
grep -q "^$(cat "$dir/daemon-before") .*/$commit_b/" "$dir/daemon" \
    || fail "the daemon (pid $(cat "$dir/daemon-before")) does not run the file of B: $(cat "$dir/daemon")"
[[ -s $dir/sleep-before && $(cat "$dir/sleep-before") == $(cat "$dir/sleep-after") ]] \
    || fail "the program did not stay: $(cat "$dir/sleep-before") / $(cat "$dir/sleep-after")"
# One more install removes the deployment of A, which no instance uses now.
flatpak install -y --noninteractive --bundle /src/build/linux/packages/pytty.flatpak >>"/src/$log" 2>&1
removed=$(find /var/lib/flatpak -maxdepth 7 -path '*/.removed/*' -prune -print)
[[ -z $removed ]] || fail "deployments stay in .removed: $removed"
echo "Flatpak install test passed (programs outlive the app, Relaunch to Update), log: $log"
