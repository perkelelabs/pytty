#!/usr/bin/env bash
# For the presets of Relaunch to Update (restart-update, update-notice, restart-places,
# restart-extension): installs a "newer build" of the kukka that runs in the container, as a
# package does. The app and the daemon of the build tree get new files with the same content
# by a rename (another inode, as rpm and dpkg give), and build-info names VERSION
# (docs/building.md "Version"). The running kukka then finds a newer installed build
# (`check-update` in a preset finds it at once).
# With KUKKA_PACKAGE_FILE (docker/package-test.sh) the package manager installs that package
# again over the running kukka, and build-info of the package names VERSION.
#   install-build.sh VERSION [DESCRIBE]   VERSION `same`: the version of the running build
#   install-build.sh --remove             removes build-info again (not for a package)
set -euo pipefail

if [[ -n "${KUKKA_PACKAGE_FILE:-}" ]]; then
    [[ "$1" != --remove ]] || exit 0
    case "$KUKKA_PACKAGE_FILE" in
        *.rpm) dnf -y -q reinstall "$KUKKA_PACKAGE_FILE" >/dev/null ;;
        *.deb) DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --reinstall \
            "$KUKKA_PACKAGE_FILE" >/dev/null ;;
    esac
    dir=/usr/bin
    info=/usr/share/kukka/build-info
else
    dir="${CARGO_TARGET_DIR:-/src/target}/debug"
    info="$dir/../share/kukka/build-info"
    if [[ "$1" == --remove ]]; then
        rm -f "$info"
        exit 0
    fi
    for file in kukka-linux kukka-ptyd; do
        cp -p "$dir/$file" "$dir/$file.new"
        mv "$dir/$file.new" "$dir/$file"
    done
fi
version="$1"
if [[ "$version" == same ]]; then
    app="$dir/kukka-linux"
    [[ -x "$app" ]] || app="$dir/kukka"
    version="$("$app" --version | cut -d' ' -f2)"
fi
mkdir -p "$(dirname "$info")"
printf 'version = "%s"\ndescribe = "%s"\nbuild = "%s"\n' "$version" "${2:-}" \
    "$(od -An -N4 -tx4 /dev/urandom | tr -d ' ')" > "$info.new"
mv "$info.new" "$info"
