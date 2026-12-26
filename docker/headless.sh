#!/usr/bin/env bash
# Runs inside pytty-linux-deb:dev: builds pytty without a window (apps/headless) into
# /src/build/headless, next to its page.
set -euo pipefail
out=/src/build/headless
cargo build --release -p pytty-headless -p pytty-ptyd
mkdir -p "$out/bin" "$out/libexec"
install -s -m 755 "$CARGO_TARGET_DIR/release/pytty-headless" "$out/bin/"
install -s -m 755 "$CARGO_TARGET_DIR/release/pytty-ptyd" "$out/libexec/"
install -s -m 755 "$(scripts/tyttyy.sh)" "$out/libexec/"
install -m 644 apps/headless/pytty.service LICENSE docs/licenses.md "$out/"
