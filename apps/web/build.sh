#!/usr/bin/env bash
# Builds the files of the web page into a folder: apps/web/build.sh <folder>
# It needs cargo with the target wasm32-unknown-unknown. PYTTY_WASM_SYSROOT names a folder with
# that standard library for a compiler that has none, and PYTTY_FONTS one with the Adwaita fonts.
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
for font in AdwaitaMono-{Regular,Bold,Italic,BoldItalic} AdwaitaSans-Regular; do
  file=$(find "${PYTTY_FONTS:-/usr/share/fonts}" -name "$font.ttf" | head -1)
  [ -n "$file" ] || { echo "the font $font.ttf is not there" >&2; exit 1; }
  cp "$file" "$out/fonts/"
done
find "$out" -type f \( -name '*.wasm' -o -name '*.js' -o -name '*.css' -o -name '*.ttf' \) \
  -exec gzip -9 -k {} +
