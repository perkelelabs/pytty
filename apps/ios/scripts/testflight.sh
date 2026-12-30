#!/usr/bin/env bash
# Builds, archives, and uploads the remote/Tailnet-only PyTTYStore iOS target for TestFlight.
#   testflight.sh check     unsigned device build + App Store compliance checks
#   testflight.sh archive   signed Release archive -> build/PyTTYStore.xcarchive
#   testflight.sh upload    archive + export with destination=upload to App Store Connect
set -euo pipefail

mode=${1:-check}
case $mode in
  check | archive | upload) ;;
  *) echo "usage: $0 check|archive|upload" >&2; exit 2 ;;
esac

ios=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$ios/../.." && pwd)
sdk=iphoneos
target=aarch64-apple-ios
configuration=Release
build_number=${BUILD_NUMBER:-$(date -u +%y%m%d%H%M)}

export IPHONEOS_DEPLOYMENT_TARGET=26.0 CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target/ios}
# shellcheck source=scripts/ci/lib.sh
source "$repo/scripts/ci/lib.sh"
export PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE-$(git_describe)}"

verify_bundle() {
  local app=$1
  local plist=$app/Info.plist
  echo "verifying $app"
  [[ -f $app/PrivacyInfo.xcprivacy ]] || { echo "FAIL: PrivacyInfo.xcprivacy missing" >&2; exit 1; }
  [[ ! -e $app/host.img ]] || { echo "FAIL: host.img must not be bundled in PyTTYStore" >&2; exit 1; }
  [[ ! -e $app/guest ]] || { echo "FAIL: guest/ must not be bundled in PyTTYStore" >&2; exit 1; }
  if [[ -d $app/Frameworks ]]; then
    if find "$app/Frameworks" -maxdepth 1 -iname '*qemu*' -o -iname '*utm*' -o -iname '*hypervisor*' | grep -q .; then
      echo "FAIL: QEMU/UTM framework found in $app/Frameworks" >&2
      exit 1
    fi
  fi
  if /usr/libexec/PlistBuddy -c "Print :UIBackgroundModes" "$plist" >/dev/null 2>&1; then
    echo "FAIL: UIBackgroundModes must not be present in PyTTYStore" >&2
    exit 1
  fi
  if /usr/libexec/PlistBuddy -c "Print :LSApplicationQueriesSchemes" "$plist" >/dev/null 2>&1; then
    echo "FAIL: LSApplicationQueriesSchemes must not be present in PyTTYStore" >&2
    exit 1
  fi
  local enc
  enc=$(/usr/libexec/PlistBuddy -c "Print :ITSAppUsesNonExemptEncryption" "$plist" 2>/dev/null || echo "")
  [[ $enc == false ]] || { echo "FAIL: ITSAppUsesNonExemptEncryption must be false (got '$enc')" >&2; exit 1; }
  echo "OK: bundle checks passed"
}

"$ios/scripts/build-tailnet.sh" "$sdk"
cargo build --manifest-path "$repo/Cargo.toml" -p pytty-ffi --release --target "$target"
cbindgen --quiet --config "$repo/crates/pytty-ffi/cbindgen.toml" --crate pytty-ffi \
  --output "$repo/crates/pytty-ffi/include/pytty.h" "$repo/crates/pytty-ffi"
# Xcode refuses its compiled module when the header in it is a new file.
rm -rf "$ios/build/PyTTYCore.xcframework" \
  "$ios"/build/StoreDerivedData/Build/Intermediates.noindex/SwiftExplicitPrecompiledModules
xcodebuild -create-xcframework -library "$CARGO_TARGET_DIR/$target/release/libpytty_ffi.a" \
  -headers "$repo/crates/pytty-ffi/include" -output "$ios/build/PyTTYCore.xcframework" >/dev/null

cd "$ios"
xcodegen generate --quiet

xcargs=()
[[ -n ${PYTTY_TEAM_ID:-} ]] && xcargs+=("DEVELOPMENT_TEAM=$PYTTY_TEAM_ID")
[[ -n ${PYTTY_BUNDLE_ID:-} ]] && xcargs+=("PYTTY_BUNDLE_ID=$PYTTY_BUNDLE_ID")
auth=()
if [[ -n ${ASC_KEY_PATH:-} && -n ${ASC_KEY_ID:-} && -n ${ASC_ISSUER_ID:-} ]]; then
  auth+=(-authenticationKeyPath "$ASC_KEY_PATH" -authenticationKeyID "$ASC_KEY_ID" -authenticationKeyIssuerID "$ASC_ISSUER_ID")
fi

if [[ $mode == check ]]; then
  xcodebuild -project PyTTY.xcodeproj -scheme PyTTYStore -configuration "$configuration" -sdk "$sdk" \
    -derivedDataPath build/StoreDerivedData SYMROOT="$ios/build/StoreProducts" \
    CURRENT_PROJECT_VERSION="$build_number" CODE_SIGNING_ALLOWED=NO -quiet \
    ${xcargs[@]+"${xcargs[@]}"} build
  app="$ios/build/StoreProducts/$configuration-$sdk/PyTTY.app"
  verify_bundle "$app"
  echo "$app"
  exit 0
fi

# Over ssh the login keychain is locked. With a profile the archive gets the signature of the
# distribution certificate, from a keychain of its own (docs/ios.md).
provisioning=(-allowProvisioningUpdates ${auth[@]+"${auth[@]}"})
signing=("${provisioning[@]}")
export_signing="	<key>signingStyle</key><string>automatic</string>"
if [[ -n ${PYTTY_APP_PROFILE:-} ]]; then
  : "${PYTTY_BUNDLE_ID:?PYTTY_APP_PROFILE needs PYTTY_BUNDLE_ID}"
  signing=(CODE_SIGN_STYLE=Manual "CODE_SIGN_IDENTITY=Apple Distribution" "PROVISIONING_PROFILE_SPECIFIER=$PYTTY_APP_PROFILE")
  if [[ -n ${PYTTY_KEYCHAIN:-} ]]; then
    security unlock-keychain -p "$(cat "${PYTTY_KEYCHAIN_PASSWORD_FILE:?}")" "$PYTTY_KEYCHAIN"
    signing+=("OTHER_CODE_SIGN_FLAGS=--keychain $PYTTY_KEYCHAIN")
  fi
  export_signing="	<key>signingStyle</key><string>manual</string>
	<key>signingCertificate</key><string>Apple Distribution</string>
	<key>provisioningProfiles</key><dict><key>$PYTTY_BUNDLE_ID</key><string>$PYTTY_APP_PROFILE</string></dict>"
fi

archive_path="$ios/build/PyTTYStore.xcarchive"
rm -rf "$archive_path"
xcodebuild -project PyTTY.xcodeproj -scheme PyTTYStore -configuration "$configuration" -sdk "$sdk" \
  -derivedDataPath build/StoreDerivedData -archivePath "$archive_path" \
  CURRENT_PROJECT_VERSION="$build_number" "${signing[@]}" ${xcargs[@]+"${xcargs[@]}"} archive
app="$archive_path/Products/Applications/PyTTY.app"
verify_bundle "$app"
actual_build=$(/usr/libexec/PlistBuddy -c "Print :CFBundleVersion" "$app/Info.plist")
[[ $actual_build == "$build_number" ]] || { echo "FAIL: CFBundleVersion $actual_build != $build_number" >&2; exit 1; }
echo "archived $archive_path (build $actual_build)"

if [[ $mode == upload ]]; then
  export_plist="$ios/build/ExportOptions.plist"
  team_entry=""
  if [[ -n ${PYTTY_TEAM_ID:-} ]]; then
    team_entry="	<key>teamID</key><string>$PYTTY_TEAM_ID</string>"
  fi
  cat >"$export_plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>method</key><string>app-store-connect</string>
	<key>destination</key><string>upload</string>
$export_signing
	<key>manageAppVersionAndBuildNumber</key><false/>
$team_entry
</dict>
</plist>
EOF
  xcodebuild -exportArchive -archivePath "$archive_path" -exportOptionsPlist "$export_plist" \
    "${provisioning[@]}"
  echo "uploaded build $actual_build to App Store Connect"
fi
