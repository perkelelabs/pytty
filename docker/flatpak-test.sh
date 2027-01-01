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
deploy=$(flatpak info --show-location com.perkelelabs.PyTTY)
info=$deploy/../active/files/share/pytty/build-info
cat "$info"
grep -qx "version = \"$(flatpak run com.perkelelabs.PyTTY --version 2>/dev/null | cut -d' ' -f2)\"" "$info" \
    || { echo "flatpak: $info does not name the version of pytty" >&2; exit 1; }
# The bundled tyttyy runs on the host and must be statically linked with musl (no host libc).
bundled_tyttyy=$deploy/files/libexec/tyttyy
test -x "$bundled_tyttyy" || { echo "flatpak: missing bundled $bundled_tyttyy" >&2; exit 1; }
if ldd "$bundled_tyttyy" 2>&1 | grep -q '=>'; then
    echo "flatpak: $bundled_tyttyy is not statically linked:" >&2
    ldd "$bundled_tyttyy" >&2 || true
    exit 1
fi
export PYTTY_FLATPAK=1
# One session bus for all launches, as in a desktop session: its Flatpak session helper runs
# what the app starts on the host (the host agent, tyttyy) and outlives each launch.
PYTTY_SHELL_BUS=$(dbus-daemon --session --fork --print-address)
export PYTTY_SHELL_BUS
# `pytty doctor` inside the sandbox reports the bundled host tyttyy path and protocol.
doctor_out=$(DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" flatpak run com.perkelelabs.PyTTY doctor 2>/dev/null || true)
grep -q "^ok   tyttyy .*$bundled_tyttyy, version " <<< "$doctor_out" \
    || { echo "flatpak: doctor did not report bundled tyttyy ($bundled_tyttyy):" >&2; echo "$doctor_out" >&2; exit 1; }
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

# Programs outlive the app (`[restore] processes`) in the bundled static musl tyttyy on the
# host. The first launch leaves a program waiting for input and quits (`keep-programs`); its
# holder must run from the deployment's libexec/tyttyy and no pytty-host-agent --ptyd starts.
# The sandbox of the first launch must end with the app while the holder stays alive. The
# second launch reattaches and answers into a file on the host.
marker=/tmp/pytty-flatpak-reattach
keep_holder=/tmp/pytty-flatpak-keep-holder
rm -f "$marker" "$keep_holder"
ptyd_running() { pgrep -f '[p]ytty-host-agent --ptyd' >/dev/null; }
export PYTTY_DEBUG_SCRIPT=$'keep-programs\ntype echo $PPID > '"$keep_holder"$'; sh -c \'echo waiting; read word; echo "got-$word" | tee '"$marker"$'\'\\n\nexpect waiting'
run package-flatpak-keep.png
keep_pid=$(cat "$keep_holder" 2>/dev/null || true)
if [[ -z "$keep_pid" ]] || ! kill -0 "$keep_pid" 2>/dev/null; then
    fail "no bundled tyttyy holder on the host after the app quit ($keep_pid)"
fi
[[ "$(readlink "/proc/$keep_pid/exe" 2>/dev/null || true)" == "$bundled_tyttyy" ]] \
    || fail "holder $keep_pid runs $(readlink "/proc/$keep_pid/exe" 2>/dev/null || true), not $bundled_tyttyy"
ptyd_running && fail "pytty-host-agent --ptyd started even though bundled tyttyy is present"
# `flatpak ps` lists an instance for some seconds after its processes are gone.
for _ in $(seq 100); do flatpak ps --columns=application | grep -q com.perkelelabs.PyTTY || break; sleep 0.1; done
flatpak ps --columns=application | grep -q com.perkelelabs.PyTTY \
    && fail "the sandbox of the first launch outlived the app"
kill -0 "$keep_pid" 2>/dev/null || fail "the bundled tyttyy holder $keep_pid ended with the sandbox"
export PYTTY_DEBUG_SCRIPT=$'expect-windows 1\nexpect waiting\ntype again\\n\nexpect got-again'
run package-flatpak-reattach.png
[[ $(cat "$marker" 2>/dev/null) == got-again ]] \
    || fail "the program of the first launch did not answer in the second"
ptyd_running && fail "pytty-host-agent --ptyd started during reattach"

# Relaunch to Update and deployment removal: build bundle B (v99.0.0) and bundle C (v99.0.1)
# from deployment A, each with a modified tyttyy binary so ostree gives each commit its own
# inode. Launch A starts a shell waiting on `read` inside A's tyttyy holder. Installing B
# triggers Relaunch to Update: the new sandbox runs commit B, tyttyy serve runs from B, and
# A's holder keeps its PID and shell. Then installing C causes Flatpak to remove deployment A
# from disk while A's holder is still running; launch C must still reattach and interact with
# that running shell, and no deployment may remain in .removed.
app=com.perkelelabs.PyTTY
commit_a=$(flatpak info --show-commit $app)
deploy_a=$(flatpak info --show-location $app)
b=/tmp/pytty-b
c=/tmp/pytty-c
rm -rf "$b" /tmp/pytty-b-repo "$c" /tmp/pytty-c-repo /tmp/pytty-b.flatpak /tmp/pytty-c.flatpak
cp -a "$deploy_a" "$b"
sed -i 's/^version = .*/version = "99.0.0"/' "$b/files/share/pytty/build-info"
printf '\0' >> "$b/files/libexec/tyttyy"
flatpak build-export /tmp/pytty-b-repo "$b" stable >/dev/null
flatpak build-bundle /tmp/pytty-b-repo /tmp/pytty-b.flatpak $app stable
cp -a "$deploy_a" "$c"
sed -i 's/^version = .*/version = "99.0.1"/' "$c/files/share/pytty/build-info"
printf '\0\0' >> "$c/files/libexec/tyttyy"
flatpak build-export /tmp/pytty-c-repo "$c" stable >/dev/null
flatpak build-bundle /tmp/pytty-c-repo /tmp/pytty-c.flatpak $app stable

dir=/src/build/linux/flatpak-restart
rm -rf "$dir"
mkdir -p "$dir"
after_prune=/tmp/pytty-flatpak-after-prune
restart_holder=/tmp/pytty-flatpak-restart-holder
rm -f "$after_prune" "$restart_holder"
flatpak override --filesystem=/src/build/linux --env=PYTTY_LOG=info $app
PYTTY_SHELL_BUS=unix:path=$(mktemp -u /tmp/pytty-bus.XXXXXX)
dbus-daemon --session --nofork --address="$PYTTY_SHELL_BUS" 2>>"/src/$log" &
bus=$!
for _ in $(seq 50); do [[ -S ${PYTTY_SHELL_BUS#unix:path=} ]] && break; sleep 0.1; done
host() { echo "exec flatpak-spawn --host sh -c '$1' > $dir/$2"; }
PYTTY_DEBUG_SCRIPT=$(cat <<STEPS
keep-programs
type clear; echo \$PPID > $restart_holder; sh -c 'echo "marker-\$((40+2))"; read word; echo "after-prune-\$word" | tee $after_prune'\\n
expect marker-42
$(host "h=\$(cat $restart_holder); echo \"\$h \$(readlink /proc/\$h/exe)\"" holder-before)
exec touch $dir/ready
exec while [ ! -e $dir/installed ]; do sleep 0.2; done
exec test -e /app/.updated && echo "package-flatpak-restart-check updated: ok" >&2 || echo "package-flatpak-restart-check updated: FAIL" >&2
check-update
notice shown New version v99.0.0 is installed.
notice-click Relaunch to Update
restarted
keep-programs
expect-windows 1
check-text marker marker-42
notice no-notice hidden
exec sed -n "s/^app-commit=//p" /.flatpak-info > $dir/commit
$(host "h=\$(cat $restart_holder); kill -0 \"\$h\" && echo \"\$h\"" holder-after)
$(host 'for p in $(pgrep -f "/libexec/[t]yttyy serve"); do echo "$p $(readlink /proc/$p/exe)"; done' serve-after)
$(host 'pgrep -f "[p]ytty-host-agent --ptyd" || true' ptyd-after)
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
grep -a -- '-check ' "/src/$log" | grep -a package-flatpak-restart
grep -aq -- '-check .*: FAIL' "/src/$log" && fail "a check of Relaunch to Update failed"
grep -aq -- 'package-flatpak-restart-restarted-check marker: ok' "/src/$log" \
    || fail "the new instance did not show the program of the first one"
[[ $commit_b != "$commit_a" ]] || fail "bundle B did not install a new commit"
[[ $(cat "$dir/commit") == "$commit_b" ]] \
    || fail "the new instance runs commit $(cat "$dir/commit"), not $commit_b of B"
grep -q " $deploy_a/files/libexec/tyttyy$" "$dir/holder-before" \
    || fail "the holder did not start from deployment A ($deploy_a): $(cat "$dir/holder-before")"
holder_pid=$(awk '{print $1}' "$dir/holder-before")
[[ -n "$holder_pid" && "$holder_pid" == "$(cat "$dir/holder-after")" ]] \
    || fail "the tyttyy holder did not stay: $(cat "$dir/holder-before") / $(cat "$dir/holder-after")"
grep -q "/$commit_b/files/libexec/tyttyy$" "$dir/serve-after" \
    || fail "tyttyy serve does not run commit B ($commit_b): $(cat "$dir/serve-after")"
[[ ! -s $dir/ptyd-after ]] || fail "pytty-host-agent --ptyd started during Relaunch to Update"

# Wait for B's sandbox to exit, then install bundle C so Flatpak removes deployment A (and
# its .removed copy) from disk while A's tyttyy holder is still running.
for _ in $(seq 100); do flatpak ps --columns=application | grep -q com.perkelelabs.PyTTY || break; sleep 0.1; done
flatpak install -y --noninteractive --bundle /tmp/pytty-c.flatpak >>"/src/$log" 2>&1
[[ ! -e "$deploy_a" ]] || fail "deployment A ($deploy_a) was not removed after installing bundle C"
removed=$(find /var/lib/flatpak -maxdepth 7 -path '*/.removed/*' -prune -print)
[[ -z $removed ]] || fail "deployments stay in .removed while holder runs: $removed"
kill -0 "$holder_pid" 2>/dev/null || fail "tyttyy holder $holder_pid died when deployment A was removed"
exe_after_prune=$(readlink "/proc/$holder_pid/exe" 2>/dev/null || true)
[[ "$exe_after_prune" == *" (deleted)" ]] \
    || fail "expected holder $holder_pid exe to be deleted after deployment removal, got: $exe_after_prune"

# Launch C: reattach to A's surviving holder, feed it input, and verify it responds after A's
# deployment is gone from disk.
export PYTTY_DEBUG_SCRIPT=$'expect-windows 1\nexpect marker-42\ntype survived\\n\nexpect after-prune-survived'
run package-flatpak-after-prune.png
[[ $(cat "$after_prune" 2>/dev/null) == after-prune-survived ]] \
    || fail "the holder from removed deployment A did not answer in deployment C"

kill "$bus"
flatpak override --reset $app
# Reinstall the built bundle and verify no deployments stay in .removed.
flatpak install -y --noninteractive --bundle /src/build/linux/packages/pytty.flatpak >>"/src/$log" 2>&1
removed=$(find /var/lib/flatpak -maxdepth 7 -path '*/.removed/*' -prune -print)
[[ -z $removed ]] || fail "deployments stay in .removed: $removed"
echo "Flatpak install test passed (bundled static musl tyttyy, Relaunch to Update, holder survives deployment removal), log: $log"
