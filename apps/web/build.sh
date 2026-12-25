#!/usr/bin/env bash
# Builds the files of the web page into a folder: apps/web/build.sh <folder>
# It needs cargo with the target wasm32-unknown-unknown. PYTTY_WASM_SYSROOT names a folder with
# that standard library for a compiler that has none, and PYTTY_FONTS one with the Adwaita fonts
# (else those of the system, else a download).
set -euo pipefail
mkdir -p "$1"
out=$(cd "$1" && pwd)
cd "$(dirname "$0")/../.."
target=${CARGO_TARGET_DIR:-$PWD/target}
wasm=wasm32-unknown-unknown
if [ -n "${PYTTY_WASM_SYSROOT:-}" ]; then
  export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="--sysroot=$PYTTY_WASM_SYSROOT"
elif [ ! -d "$(rustc --print sysroot)/lib/rustlib/$wasm" ]; then
  rustup target add "$wasm"
fi
cargo build --release --target "$wasm" -p pytty-web-client
cargo build --release -p pytty-web-bindgen

find "$out" -mindepth 1 -delete
mkdir "$out/fonts"
cp -r apps/web/page/. "$out/"
cp docs/licenses.md "$out/"
"$target/release/pytty-web-bindgen" "$target/$wasm/release/pytty_web_client.wasm" "$out/client"
fonts=${PYTTY_FONTS:-/usr/share/fonts}
if [ -z "$(find "$fonts" -name AdwaitaMono-Regular.ttf 2>/dev/null)" ]; then
  # macOS and Windows do not have them.
  name=adwaita-fonts-51.0
  fonts=$target/$name
  if [ ! -d "$fonts" ]; then
    curl -fsSL -o "$target/$name.tar.xz" "https://download.gnome.org/sources/adwaita-fonts/51/$name.tar.xz"
    echo "fa104ae2c1b96580d322f563ffe8b2dfca5296b0eca4971efd2d8011405123d2  $target/$name.tar.xz" |
      { sha256sum -c - 2>/dev/null || shasum -a 256 -c -; } >/dev/null
    tar -xJf "$target/$name.tar.xz" -C "$target"
  fi
fi
for font in AdwaitaMono-{Regular,Bold,Italic,BoldItalic} AdwaitaSans-Regular; do
  file=$(find "$fonts" -name "$font.ttf" | head -1)
  [ -n "$file" ] || { echo "the font $font.ttf is not there" >&2; exit 1; }
  cp "$file" "$out/fonts/"
done
find "$out" -type f \( -name '*.wasm' -o -name '*.js' -o -name '*.css' -o -name '*.ttf' \) \
  -exec gzip -9 -k {} +
