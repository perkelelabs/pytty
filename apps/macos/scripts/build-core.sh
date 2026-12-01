#!/usr/bin/env bash
# Builds crates/kukka-ffi into apps/macos/Frameworks/KukkaCore.xcframework, regenerates
# crates/kukka-ffi/include/kukka.h with cbindgen, and builds the `kukka` CLI (crates/kukka-cli)
# and the pty daemon (crates/kukka-ptyd) into target/macos/xcframework/<config>/ for bundle.sh.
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
# shellcheck source=scripts/ci/lib.sh
source "$repo/scripts/ci/lib.sh"
# Without it, kukka-version asks git and builds again after each edit of a tracked file.
export KUKKA_GIT_DESCRIBE="${KUKKA_GIT_DESCRIBE-$(git_describe)}"

case $config in
  debug) profile=debug; flags=(); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  release) profile=release; flags=(--release); targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  bench) profile=release; flags=(--release); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  local) profile=local; flags=(--profile local); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  *) echo "usage: $0 [debug|release|bench|local]" >&2; exit 2 ;;
esac

libs=() clis=() ptyds=()
for target in "${targets[@]}"; do
  cargo build --manifest-path "$repo/Cargo.toml" -p kukka-ffi -p kukka-cli -p kukka-ptyd --target "$target" ${flags[@]+"${flags[@]}"}
  libs+=("$CARGO_TARGET_DIR/$target/$profile/libkukka_ffi.a")
  clis+=("$CARGO_TARGET_DIR/$target/$profile/kukka-cli")
  ptyds+=("$CARGO_TARGET_DIR/$target/$profile/kukka-ptyd")
done

cbindgen --quiet --config "$ffi/cbindgen.toml" --crate kukka-ffi --output "$ffi/include/kukka.h" "$ffi"

stage=$CARGO_TARGET_DIR/xcframework/$config
xcf=$pkg/Frameworks/KukkaCore.xcframework
mkdir -p "$stage" "$pkg/Frameworks"
lipo -create "${libs[@]}" -output "$stage/libkukka.a"
lipo -create "${clis[@]}" -output "$stage/kukka"
lipo -create "${ptyds[@]}" -output "$stage/kukka-ptyd"
rm -rf "$xcf"
xcodebuild -create-xcframework -library "$stage/libkukka.a" -headers "$ffi/include" -output "$xcf" >/dev/null
echo "$xcf"
