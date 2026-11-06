#!/usr/bin/env bash
# Builds the release Kukka.app (scripts/bundle.sh release) and packs it into a compressed
# disk image with an /Applications link to drag it onto, plus the third-party licences.
# Only Apple's tools (hdiutil, codesign, notarytool, stapler).
#   apps/macos/scripts/dmg.sh [--no-build]
# Output: target/macos/dmg/Kukka-<version>.dmg
#
# Signing and notarization (off until a Developer ID is set up):
#   KUKKA_SIGN_IDENTITY="Developer ID Application: ..."  signs the app (bundle.sh) and the
#                                                        disk image; ad hoc without it
#   KUKKA_NOTARY_PROFILE=<keychain profile>              then submits the image to Apple's
#       notary service (`xcrun notarytool store-credentials <profile>` once beforehand),
#       waits, and staples the ticket. Needs KUKKA_SIGN_IDENTITY.
set -euo pipefail
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
[[ ${1:-} == --no-build ]] || "$pkg/scripts/bundle.sh" release >/dev/null
app=${KUKKA_APP_DIR:-$repo/target/macos/app}/release/Kukka.app
[[ -d $app ]] || { echo "dmg: no $app; run without --no-build" >&2; exit 1; }

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml" | head -1)
out=$repo/target/macos/dmg
dmg=$out/Kukka-$version.dmg
mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

ditto "$app" "$stage/Kukka.app"
ln -s /Applications "$stage/Applications"
cp "$repo/docs/licenses.md" "$stage/Licenses.md"
hdiutil create -volname Kukka -srcfolder "$stage" -fs HFS+ -format UDZO -imagekey zlib-level=9 \
  -ov "$dmg" >/dev/null

if [[ -n ${KUKKA_SIGN_IDENTITY:-} ]]; then
  codesign --force --timestamp --sign "$KUKKA_SIGN_IDENTITY" "$dmg"
fi
if [[ -n ${KUKKA_NOTARY_PROFILE:-} ]]; then
  [[ -n ${KUKKA_SIGN_IDENTITY:-} ]] || { echo "dmg: notarizing needs KUKKA_SIGN_IDENTITY" >&2; exit 1; }
  xcrun notarytool submit "$dmg" --keychain-profile "$KUKKA_NOTARY_PROFILE" --wait
  xcrun stapler staple "$dmg"
fi
hdiutil verify -quiet "$dmg"
echo "$dmg"
