#!/usr/bin/env bash
# Installs a built package into a clean distro container (fedora:44 or ubuntu:26.04), runs the
# installed /usr/bin/pytty headless and saves a screenshot. The test adds what a desktop
# already has (compositor, D-Bus session, fonts, software Vulkan). Then Relaunch to Update with
# the installed package (preset restart-update). Usage: package-test.sh rpm|deb
set -euo pipefail

kind="$1"
pkgs=/src/build/linux/packages
case "$kind" in
    rpm) package="$(ls -t $pkgs/pytty-*.rpm | head -1)" ;;
    deb) package="$(ls -t $pkgs/pytty_*.deb | head -1)" ;;
esac
case "$kind" in
    rpm)
        dnf -y -q install "$package" procps-ng \
            weston dbus-daemon mesa-vulkan-drivers adwaita-sans-fonts >/dev/null
        rpm -q --requires pytty | grep -E "gtk|adwaita|layer" | sed 's/^/requires: /'
        rpm -q --requires pytty | grep -qx "adwaita-mono-fonts" \
            || { echo "rpm package does not require adwaita-mono-fonts" >&2; exit 1; }
        ;;
    deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq >/dev/null
        apt-get install -y -qq "$package" procps curl \
            weston dbus-daemon dbus-bin mesa-vulkan-drivers >/dev/null
        dpkg-query -W -f='depends: ${Depends}\n' pytty
        dpkg-query -W -f='${Depends}\n' pytty | grep -q "fonts-dejavu-core" \
            || { echo "deb package does not depend on fonts-dejavu-core" >&2; exit 1; }
        ;;
esac
command -v pytty
# The build-info of the package names the version of the installed binary.
info=/usr/share/pytty/build-info
cat "$info"
grep -qx "version = \"$(pytty --version | cut -d' ' -f2)\"" "$info" \
    || { echo "$info does not name the version of pytty" >&2; exit 1; }
grep -qx 'build = "[0-9a-f]\{8\}"' "$info" || { echo "$info has no build key" >&2; exit 1; }
# The package has the files of the web page (docs/web.md), and the app serves them.
page='mkdir -p ~/.config/pytty; printf "[web]\\nenabled = true\\n" > ~/.config/pytty/config.toml'
answers='for _ in $(seq 40); do curl -s -o /tmp/page http://127.0.0.1:9090/ && break; sleep 0.1; done'
PYTTY_APP=/usr/bin/pytty PYTTY_DEBUG_SCRIPT="exec $page
do reload_config
exec $answers
type echo installed from the $kind package\\n
expect from the" /src/docker/screenshot.sh "/src/build/linux/package-$kind.png"
test -s /usr/share/pytty/web/index.html
# Nobody gets in without tailscale, but the server answers only when it found its files.
grep -q "not your pytty" /tmp/page || { echo "the app does not serve the web page" >&2; exit 1; }
rm ~/.config/pytty/config.toml

# What keeps the programs. Each case has a state directory of its own. $1: the case, $2 and $3: the
# steps of the first and the second launch. Every check of the steps must pass.
two_launches() {
    local log="/tmp/$1.log" state
    state="$(mktemp -d)"
    PYTTY_APP=/usr/bin/pytty XDG_STATE_HOME="$state" PYTTY_DEBUG_SCRIPT="$2" PYTTY_DEBUG_SCRIPT2="$3" \
        /src/docker/screenshot.sh "/src/build/linux/package-$kind-$1.png" 2>&1 | tee "$log" \
        | grep -a -- '-check '
    if grep -aq -- '-check .*: FAIL' "$log" || ! grep -aq -- '-relaunch-check last: ok' "$log"; then
        echo "$1 with the $kind package failed" >&2
        tail -40 "$log" >&2
        exit 1
    fi
}
first="keep-programs
$(grep -v '^#' /src/apps/linux/screenshots/processes.steps | grep -v '^keep-programs')"
second="$(grep -v '^#' /src/apps/linux/screenshots/processes.steps2)"
# A step of a script: check "$1" is ok when the command "$2" succeeds.
check() { echo "exec if $2; then echo \"package-relaunch-check $1: ok\"; else echo \"package-relaunch-check $1: FAIL\"; fi >&2"; }
# A holder stays for a while after its program ended, so only those of this state directory count.
holder="pgrep -f \"^/usr/libexec/tyttyy __holder .*--state-dir \$XDG_STATE_HOME/\" > /dev/null"
ptyd="pgrep -x pytty-ptyd > /dev/null"

# The program of a pane outlives the app in the tyttyy of the package, and answers after the
# next launch. No pty daemon starts.
rm -f /tmp/before-launch
two_launches keep "$first
$(check first-in-tyttyy "$holder && ! $ptyd")" "$(check still-in-tyttyy "$holder && ! $ptyd")
$second
$(check last true)"

# The update from a pytty without tyttyy: the program started in the pty daemon. The next launch
# finds the tyttyy of the package and moves the running program into it.
mv /usr/libexec/tyttyy /tmp/tyttyy-away
echo 'mv /tmp/tyttyy-away /usr/libexec/tyttyy' > /tmp/before-launch
two_launches migrate "$first
$(check first-in-ptyd "$ptyd && ! $holder")" "expect inner=
$(check moved-to-tyttyy "$holder")
$second
$(check last true)"
rm /tmp/before-launch

# Relaunch to Update: the package manager installs the package again over the running pytty
# (each file gets a new inode, as in an update), and its build-info then names another
# version (docker/install-build.sh). The checks of the preset must all pass.
log=/tmp/restart-update.log
PYTTY_APP=/usr/bin/pytty PYTTY_PACKAGE_FILE="$package" XDG_STATE_HOME="$(mktemp -d)" \
    PYTTY_DEBUG_SCRIPT="$(cat /src/apps/linux/screenshots/restart-update.steps)" \
    /src/docker/screenshot.sh "/src/build/linux/package-$kind-restart.png" 2>&1 | tee "$log" \
    | grep -a -- '-check '
if grep -aq -- '-check .*: FAIL' "$log" || ! grep -aq -- '-restarted-check daemon: ok (tyttyy' "$log"; then
    echo "Relaunch to Update with the $kind package failed" >&2
    exit 1
fi
