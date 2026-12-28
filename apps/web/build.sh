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
cargo build --profile web --target "$wasm" -p pytty-web-client
cargo build --release -p pytty-web-bindgen

find "$out" -mindepth 1 -delete
# The page asks for the files at the top each time; those of the folders get names with a hash.
mkdir "$out/fonts" "$out/page"
cp -r apps/web/page/. "$out/page/"
for file in index.html sw.js manifest.json icon.svg icon-180.png icon-512.png; do
  mv "$out/page/$file" "$out/"
done
cp docs/licenses.md "$out/"
cp apps/web/fonts/AdwaitaMono-First.ttf "$out/fonts/"
cp crates/pytty-text/fonts/SymbolsNerdFont-Regular.ttf "$out/fonts/"
"$target/release/pytty-web-bindgen" "$target/$wasm/web/pytty_web_client.wasm" "$out/client"
fonts=${PYTTY_FONTS:-/usr/share/fonts}
if [ -z "$(find "$fonts" -name AdwaitaMono-Regular.ttf 2>/dev/null)" ]; then
  # macOS and Windows do not have them.
  name=adwaita-fonts-51.0
  fonts=$target/$name
  # The cache of CI can bring the directory back without its files.
  if [ -z "$(find "$fonts" -name AdwaitaMono-Regular.ttf 2>/dev/null)" ]; then
    curl -fsSL --retry 5 -o "$target/$name.tar.xz" "https://download.gnome.org/sources/adwaita-fonts/51/$name.tar.xz"
    echo "fa104ae2c1b96580d322f563ffe8b2dfca5296b0eca4971efd2d8011405123d2  $target/$name.tar.xz" |
      { sha256sum -c - 2>/dev/null || shasum -a 256 -c -; } >/dev/null
    # For the tar of Windows, `D:` in a path is another computer.
    (cd "$target" && tar -xJf "$name.tar.xz")
  fi
fi
for font in AdwaitaMono-{Regular,Bold,Italic,BoldItalic}; do
  file=$(find "$fonts" -name "$font.ttf" | head -1)
  [ -n "$file" ] || { echo "the font $font.ttf is not there" >&2; exit 1; }
  cp "$file" "$out/fonts/"
done
"$target/release/pytty-web-bindgen" pack "$out"
find "$out" -type f \( -name '*.wasm' -o -name '*.js' -o -name '*.css' -o -name '*.ttf' \) \
  -exec gzip -9 -k {} +
