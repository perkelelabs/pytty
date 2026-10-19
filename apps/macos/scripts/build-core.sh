#!/usr/bin/env bash
# Builds crates/kukka-ffi into apps/macos/Frameworks/KukkaCore.xcframework and regenerates
# crates/kukka-ffi/include/kukka.h with cbindgen.
#   build-core.sh            debug, native arch only (fast iteration)
#   build-core.sh release    release, universal arm64 + x86_64
#   build-core.sh bench      release, native arch only (benchmarks)
# The static library bundles every Rust dependency plus the Zig-built libghostty-vt.
set -euo pipefail

config=${1:-debug}
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
ffi=$repo/crates/kukka-ffi
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target/macos}
export MACOSX_DEPLOYMENT_TARGET=14.0

case $config in
  debug) profile=debug; flags=(); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  release) profile=release; flags=(--release); targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  bench) profile=release; flags=(--release); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  *) echo "usage: $0 [debug|release|bench]" >&2; exit 2 ;;
esac

libs=()
for target in "${targets[@]}"; do
  cargo build --manifest-path "$repo/Cargo.toml" -p kukka-ffi --target "$target" ${flags[@]+"${flags[@]}"}
  libs+=("$CARGO_TARGET_DIR/$target/$profile/libkukka_ffi.a")
done

cbindgen --quiet --config "$ffi/cbindgen.toml" --crate kukka-ffi --output "$ffi/include/kukka.h" "$ffi"

stage=$CARGO_TARGET_DIR/xcframework/$config
xcf=$pkg/Frameworks/KukkaCore.xcframework
mkdir -p "$stage" "$pkg/Frameworks"
lipo -create "${libs[@]}" -output "$stage/libkukka.a"
rm -rf "$xcf"
xcodebuild -create-xcframework -library "$stage/libkukka.a" -headers "$ffi/include" -output "$xcf" >/dev/null
echo "$xcf"
