#!/usr/bin/env bash
# Installs a built package into a clean distro container (fedora:44 or ubuntu:26.04), runs the
# installed /usr/bin/kukka headless and saves a screenshot. The test adds what a desktop
# already has (compositor, D-Bus session, fonts, software Vulkan). Usage: package-test.sh rpm|deb
set -euo pipefail

kind="$1"
pkgs=/src/build/linux/packages
case "$kind" in
    rpm)
        dnf -y -q install "$(ls -t $pkgs/kukka-*.rpm | head -1)" \
            weston dbus-daemon mesa-vulkan-drivers adwaita-mono-fonts adwaita-sans-fonts >/dev/null
        rpm -q --requires kukka | grep -E "gtk|adwaita|layer" | sed 's/^/requires: /'
        ;;
    deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq >/dev/null
        apt-get install -y -qq "$(ls -t $pkgs/kukka_*.deb | head -1)" \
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
