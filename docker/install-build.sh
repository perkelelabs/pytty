#!/usr/bin/env bash
# For the presets of Relaunch to Update (restart-update, update-notice, restart-places,
# restart-extension): installs a "newer build" of the kukka that runs in the container, as a
# package does. The app and the daemon of the build tree get new files with the same content
# by a rename (another inode, as rpm and dpkg give), and build-info names VERSION
# (docs/building.md "Version"). The running kukka then finds a newer installed build
# (`check-update` in a preset finds it at once).
#   install-build.sh VERSION [DESCRIBE]   VERSION `same`: the version of the running build
#   install-build.sh --remove             removes build-info again
set -euo pipefail

dir="${CARGO_TARGET_DIR:-/src/target}/debug"
info="$dir/../share/kukka/build-info"
if [[ "$1" == --remove ]]; then
    rm -f "$info"
    exit 0
fi
version="$1"
[[ "$version" != same ]] || version="$("$dir/kukka-linux" --version | cut -d' ' -f2)"
for file in kukka-linux kukka-ptyd; do
    cp -p "$dir/$file" "$dir/$file.new"
    mv "$dir/$file.new" "$dir/$file"
done
mkdir -p "$(dirname "$info")"
printf 'version = "%s"\ndescribe = "%s"\nbuild = "%s"\n' "$version" "${2:-}" \
    "$(od -An -N4 -tx4 /dev/urandom | tr -d ' ')" > "$info.new"
mv "$info.new" "$info"
