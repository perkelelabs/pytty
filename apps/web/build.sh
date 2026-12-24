#!/usr/bin/env bash
# Builds the web version in the container of scripts/linux.sh: the program and its page, as
# bin/pytty-web and share/pytty-web in $CARGO_TARGET_DIR/web.
set -euo pipefail
cd "$(dirname "$0")/../.."
target=${CARGO_TARGET_DIR:-$PWD/target}
wasm=wasm32-unknown-unknown
[ -d "$(rustc --print sysroot)/lib/rustlib/$wasm" ] || rustup target add "$wasm"
# The tool must have the version of the crate.
version=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p}' Cargo.lock)
tool=$target/tools/bin/wasm-bindgen
if [ "$("$tool" --version 2>/dev/null)" != "wasm-bindgen $version" ]; then
  cargo install --locked --root "$target/tools" wasm-bindgen-cli --version "$version"
fi
cargo build --release --target "$wasm" -p pytty-web-client
cargo build --release -p pytty-web

out=$target/web
page=$out/share/pytty-web
rm -rf "$out"
mkdir -p "$out/bin" "$page/fonts"
cp "$target/release/pytty-web" "$out/bin/"
cp -r apps/web/page/. "$page/"
cp docs/licenses.md "$page/"
"$tool" --target web --no-typescript --out-dir "$page/client" \
  "$target/$wasm/release/pytty_web_client.wasm"
cp /usr/share/fonts/adwaita-mono-fonts/*.ttf /usr/share/fonts/adwaita-sans-fonts/AdwaitaSans-Regular.ttf \
  "$page/fonts/"
find "$page" -type f \( -name '*.wasm' -o -name '*.js' -o -name '*.css' -o -name '*.ttf' \) \
  -exec gzip -9 -k {} +
ls -la "$out/bin" "$page"
