#!/usr/bin/env bash
# Runs inside kukka-linux:dev (rpm) or kukka-linux-deb:dev (deb): validates the desktop
# metadata, renders the hicolor icons, builds a stripped release binary and packages it into
# /src/build/linux/packages. Usage: package.sh rpm|deb
set -euo pipefail

kind="$1"
data=apps/linux/data
out=/src/build/linux/packages
mkdir -p "$out"

for n in 16 24 32 48 64 128 256 512; do
    mkdir -p "$data/icons/hicolor/${n}x${n}/apps"
    rsvg-convert -w "$n" -h "$n" "$data/icons/hicolor/scalable/apps/dev.kukka.Kukka.svg" \
        -o "$data/icons/hicolor/${n}x${n}/apps/dev.kukka.Kukka.png"
done
desktop-file-validate "$data/dev.kukka.Kukka.desktop"
appstreamcli validate --no-net --explain "$data/dev.kukka.Kukka.metainfo.xml"

cargo build --release -p kukka-linux -p kukka-ptyd
strip -s "$CARGO_TARGET_DIR/release/kukka-linux" "$CARGO_TARGET_DIR/release/kukka-ptyd"
# /usr/share/kukka/build-info: a running kukka reads it to find a newer installed build.
scripts/build-info.sh "$CARGO_TARGET_DIR/release/kukka-linux" "$CARGO_TARGET_DIR/release/build-info"

case "$kind" in
    rpm) cargo generate-rpm -p apps/linux -o "$out/" ;;
    deb) cargo deb -p kukka-linux --no-build --no-strip -o "$out/" ;;
    *) echo "usage: package.sh rpm|deb" >&2; exit 2 ;;
esac
