#!/usr/bin/env bash
# Builds crates/pytty-ffi into apps/macos/Frameworks/PyTTYCore.xcframework, regenerates
# crates/pytty-ffi/include/pytty.h with cbindgen, and builds the `pytty` CLI (crates/pytty-cli)
# and the pty daemon (crates/pytty-ptyd) into target/macos/xcframework/<config>/ for bundle.sh.
#   build-core.sh            debug, native arch only (fast iteration)
#   build-core.sh release    release, universal arm64 + x86_64
#   build-core.sh bench      release, native arch only (benchmarks)
# The static library bundles every Rust dependency plus the Zig-built libghostty-vt.
set -euo pipefail

config=${1:-debug}
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
ffi=$repo/crates/pytty-ffi
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target/macos}
export MACOSX_DEPLOYMENT_TARGET=14.0
# shellcheck source=scripts/ci/lib.sh
source "$repo/scripts/ci/lib.sh"
# Without it, pytty-version asks git and builds again after each edit of a tracked file.
export PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE-$(git_describe)}"

case $config in
  debug) profile=debug; flags=(); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  release) profile=release; flags=(--release); targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  bench) profile=release; flags=(--release); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  local) profile=local; flags=(--profile local); targets=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  *) echo "usage: $0 [debug|release|bench|local]" >&2; exit 2 ;;
esac

libs=() clis=() ptyds=()
for target in "${targets[@]}"; do
  cargo build --manifest-path "$repo/Cargo.toml" -p pytty-ffi -p pytty-cli -p pytty-ptyd --target "$target" ${flags[@]+"${flags[@]}"}
  libs+=("$CARGO_TARGET_DIR/$target/$profile/libpytty_ffi.a")
  clis+=("$CARGO_TARGET_DIR/$target/$profile/pytty-cli")
  ptyds+=("$CARGO_TARGET_DIR/$target/$profile/pytty-ptyd")
done

# The files of the web page (docs/web.md), for bundle.sh.
"$repo/apps/web/build.sh" "$CARGO_TARGET_DIR/web"

generate_ffi_header cbindgen "$ffi/include/pytty.h"

stage=$CARGO_TARGET_DIR/xcframework/$config
xcf=$pkg/Frameworks/PyTTYCore.xcframework
mkdir -p "$stage" "$pkg/Frameworks"
lipo -create "${libs[@]}" -output "$stage/libpytty.a"
lipo -create "${clis[@]}" -output "$stage/pytty"
lipo -create "${ptyds[@]}" -output "$stage/pytty-ptyd"
rm -rf "$xcf"
xcodebuild -create-xcframework -library "$stage/libpytty.a" -headers "$ffi/include" -output "$xcf" >/dev/null
echo "$xcf"
