#!/usr/bin/env bash
# Builds the iPhone app on a Mac.
#   build.sh sim     for the simulator -> build/Products/Debug-iphonesimulator/PyTTY.app
#   build.sh device  signed, for a phone -> build/Products/Release-iphoneos/PyTTY.app
#   build.sh check   the same without a signature, to see that it builds
set -euo pipefail
ios=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$ios/../.." && pwd)
case ${1:-} in
  sim) sdk=iphonesimulator target=aarch64-apple-ios-sim configuration=Debug ;;
  device | check) sdk=iphoneos target=aarch64-apple-ios configuration=Release ;;
  *) echo "usage: $0 sim|device|check" >&2; exit 2 ;;
esac
export IPHONEOS_DEPLOYMENT_TARGET=26.0 CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target/ios}
# shellcheck source=scripts/ci/lib.sh
source "$repo/scripts/ci/lib.sh"
export PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE-$(git_describe)}"

signing=()
[[ $1 == check ]] && signing=(CODE_SIGNING_ALLOWED=NO)

[[ -f $ios/build/guest/vmlinuz ]] || { echo "no Linux yet: just ios guest <folder of tyttyy>" >&2; exit 1; }
"$ios/scripts/fetch-qemu.sh"
"$ios/scripts/build-tailnet.sh" "$sdk"
cargo build --manifest-path "$repo/Cargo.toml" -p pytty-ffi --release --target "$target"
cbindgen --quiet --config "$repo/crates/pytty-ffi/cbindgen.toml" --crate pytty-ffi \
  --output "$repo/crates/pytty-ffi/include/pytty.h" "$repo/crates/pytty-ffi"
# Xcode refuses its compiled module when the header in it is a new file.
rm -rf "$ios/build/PyTTYCore.xcframework" \
  "$ios"/build/DerivedData/Build/Intermediates.noindex/SwiftExplicitPrecompiledModules
xcodebuild -create-xcframework -library "$CARGO_TARGET_DIR/$target/release/libpytty_ffi.a" \
  -headers "$repo/crates/pytty-ffi/include" -output "$ios/build/PyTTYCore.xcframework" >/dev/null
cd "$ios"
xcodegen generate --quiet
xcodebuild -project PyTTY.xcodeproj -scheme PyTTY -configuration "$configuration" -sdk "$sdk" \
  -derivedDataPath build/DerivedData SYMROOT="$ios/build/Products" -allowProvisioningUpdates -quiet \
  ${signing[@]+"${signing[@]}"} build
echo "$ios/build/Products/$configuration-$sdk/PyTTY.app"
