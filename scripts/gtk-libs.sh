#!/usr/bin/env bash
# Copies GTK 4 and the Pango and GLib libraries that it needs from an installed Flatpak
# runtime to build/gtk-libs. With KUKKA_GTK_LIBS=$PWD/build/gtk-libs the screenshot
# harness (scripts/linux.sh, scripts/gnome46.sh) runs kukka, built for the GTK of the image,
# with the GTK of the Flatpak: the Flatpak can have a newer GTK than the image.
#   scripts/gtk-libs.sh [runtime]   default org.gnome.Platform//51
set -euo pipefail

runtime="${1:-org.gnome.Platform//51}"
root="$(cd "$(dirname "$0")/.." && pwd)"
location="$(flatpak info --show-location "$runtime")"
out="$root/build/gtk-libs"
rm -rf "$out"
mkdir -p "$out"
for lib in libgtk-4.so.1 libpango-1.0.so.0 libpangocairo-1.0.so.0 libpangoft2-1.0.so.0 \
    libglib-2.0.so.0 libgobject-2.0.so.0 libgio-2.0.so.0 libgmodule-2.0.so.0; do
    cp -L "$location/files/lib/x86_64-linux-gnu/$lib" "$out/"
done
echo "$runtime: $(basename "$(readlink -f "$location/files/lib/x86_64-linux-gnu/libgtk-4.so.1")") in $out"
