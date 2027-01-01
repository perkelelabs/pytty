#!/usr/bin/env bash
# Runs inside pytty-linux:dev (rpm) or pytty-linux-deb:dev (deb): validates the desktop
# metadata, renders the hicolor icons, builds a stripped release binary and packages it into
# /src/build/linux/packages. Usage: package.sh rpm|deb
set -euo pipefail

kind="$1"
data=apps/linux/data
out=/src/build/linux/packages
mkdir -p "$out"

for n in 16 24 32 48 64 128 256 512; do
    mkdir -p "$data/icons/hicolor/${n}x${n}/apps"
    rsvg-convert -w "$n" -h "$n" "$data/icons/hicolor/scalable/apps/com.perkelelabs.PyTTY.svg" \
        -o "$data/icons/hicolor/${n}x${n}/apps/com.perkelelabs.PyTTY.png"
done
desktop-file-validate "$data/com.perkelelabs.PyTTY.desktop"
appstreamcli validate --no-net --explain "$data/com.perkelelabs.PyTTY.metainfo.xml"

cargo build --release -p pytty-linux -p pytty-ptyd
# tyttyy keeps the programs of the panes. pytty-ptyd stays for those that an older pytty started
# in it: they move to tyttyy at the next launch.
install -m 755 "$(scripts/tyttyy.sh)" "$CARGO_TARGET_DIR/release/tyttyy"
strip -s "$CARGO_TARGET_DIR/release/pytty-linux" "$CARGO_TARGET_DIR/release/pytty-ptyd" \
    "$CARGO_TARGET_DIR/release/tyttyy"
# /usr/share/pytty/build-info: a running pytty reads it to find a newer installed build.
scripts/build-info.sh "$CARGO_TARGET_DIR/release/pytty-linux" "$CARGO_TARGET_DIR/release/build-info"
# The web page of `scripts/linux.sh web`.
rm -rf "$CARGO_TARGET_DIR/release/web"
cp -r build/web "$CARGO_TARGET_DIR/release/web"

case "$kind" in
    rpm)
        rm -f "$out"/pytty-*.rpm
        cargo generate-rpm -p apps/linux -o "$out/"
        ;;
    deb)
        rm -f "$out"/pytty_*.deb
        cargo deb -p pytty-linux --no-build --no-strip -o "$out/"
        ;;
    *) echo "usage: package.sh rpm|deb" >&2; exit 2 ;;
esac
