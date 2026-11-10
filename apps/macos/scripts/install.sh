#!/usr/bin/env bash
# Builds Kukka.app for this machine (bundle.sh local: release speed, native arch,
# incremental) and puts it in /Applications. A running Kukka keeps running the old build
# until it is restarted.
#   apps/macos/scripts/install.sh [--no-build]
set -euo pipefail
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
app=${KUKKA_APP_DIR:-$repo/target/macos/app}/local/Kukka.app
dest=${KUKKA_INSTALL_DIR:-/Applications}/Kukka.app

[[ ${1:-} == --no-build ]] || "$pkg/scripts/bundle.sh" local
# Copy next to the destination, then swap: never a half-copied app in /Applications.
tmp="$dest.new.$$"
rm -rf "$tmp"
ditto "$app" "$tmp"
if [[ -e $dest ]]; then mv "$dest" "$dest.old.$$"; fi
mv "$tmp" "$dest"
rm -rf "$dest.old.$$"
echo "installed $dest ($(defaults read "$dest/Contents/Info" CFBundleVersion 2>/dev/null || echo ?))"
