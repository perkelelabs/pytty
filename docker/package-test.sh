#!/usr/bin/env bash
# Installs a built package into a clean distro container (fedora:44 or ubuntu:26.04), runs the
# installed /usr/bin/kukka headless and saves a screenshot. The test adds what a desktop
# already has (compositor, D-Bus session, fonts, software Vulkan). Then Relaunch to Update with
# the installed package (preset restart-update). Usage: package-test.sh rpm|deb
set -euo pipefail

kind="$1"
pkgs=/src/build/linux/packages
case "$kind" in
    rpm) package="$(ls -t $pkgs/kukka-*.rpm | head -1)" ;;
    deb) package="$(ls -t $pkgs/kukka_*.deb | head -1)" ;;
esac
case "$kind" in
    rpm)
        dnf -y -q install "$package" procps-ng \
            weston dbus-daemon mesa-vulkan-drivers adwaita-mono-fonts adwaita-sans-fonts >/dev/null
        rpm -q --requires kukka | grep -E "gtk|adwaita|layer" | sed 's/^/requires: /'
        ;;
    deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq >/dev/null
        apt-get install -y -qq "$package" procps \
            weston dbus-daemon dbus-bin mesa-vulkan-drivers fonts-dejavu-core >/dev/null
        dpkg-query -W -f='depends: ${Depends}\n' kukka
        ;;
esac
command -v kukka
# The build-info of the package names the version of the installed binary.
info=/usr/share/kukka/build-info
cat "$info"
grep -qx "version = \"$(kukka --version | cut -d' ' -f2)\"" "$info" \
    || { echo "$info does not name the version of kukka" >&2; exit 1; }
grep -qx 'build = "[0-9a-f]\{8\}"' "$info" || { echo "$info has no build key" >&2; exit 1; }
KUKKA_APP=/usr/bin/kukka KUKKA_DEBUG_SCRIPT=$'type echo installed from the '"$kind"$' package\\n\nexpect from the' \
    /src/docker/screenshot.sh "/src/build/linux/package-$kind.png"

# Relaunch to Update: the package manager installs the package again over the running kukka
# (each file gets a new inode, as in an update), and its build-info then names another
# version (docker/install-build.sh). The checks of the preset must all pass.
log=/tmp/restart-update.log
KUKKA_APP=/usr/bin/kukka KUKKA_PACKAGE_FILE="$package" \
    KUKKA_DEBUG_SCRIPT="$(cat /src/apps/linux/screenshots/restart-update.steps)" \
    /src/docker/screenshot.sh "/src/build/linux/package-$kind-restart.png" 2>&1 | tee "$log" \
    | grep -a -- '-check '
if grep -aq -- '-check .*: FAIL' "$log" || ! grep -aq -- '-restarted-check daemon: ok' "$log"; then
    echo "Relaunch to Update with the $kind package failed" >&2
    exit 1
fi
