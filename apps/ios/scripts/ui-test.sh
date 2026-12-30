#!/usr/bin/env bash
# Runs the tests with touches (docs/ios.md) on the build of `build.sh sim`, without a window.
#   ui-test.sh [test ...]    a test of UseTests, or <class>/<test>
set -euo pipefail
cd "$(dirname "$0")/.."
simulator=${PYTTY_UI_SIMULATOR:-pytty-ui}
shots=${PYTTY_UI_SHOTS:-$PWD/build/ui-shots}
rm -rf "$shots"
mkdir -p "$shots"
for name in PYTTY_UI_BUNDLE PYTTY_UI_MACHINE PYTTY_UI_SLEEP PYTTY_TAILNET_SERVER; do
  [[ -z ${!name:-} ]] || export "TEST_RUNNER_$name=${!name}"
done
export TEST_RUNNER_PYTTY_UI_SHOTS=$shots
only=()
for test in "$@"; do
  [[ $test == */* ]] || test=UseTests/$test
  only+=("-only-testing:UITests/$test")
done

xcrun simctl boot "$simulator" 2>/dev/null || true
xcrun simctl bootstatus "$simulator" >/dev/null
xcrun simctl ui "$simulator" appearance "${PYTTY_UI_APPEARANCE:-light}"
xcodegen generate --quiet

# XCTest waits while a finger is down, so the pictures in the middle of a drag come from here.
while sleep 0.5; do
  if [[ $(tail -2 "$shots/notes.txt" 2>/dev/null) == *drag* ]]; then
    xcrun simctl io "$simulator" screenshot "$shots/drag-$(date +%s)-$RANDOM.png" >/dev/null 2>&1 || true
  fi
done &
trap 'kill %1' EXIT

result=0
xcodebuild -project PyTTY.xcodeproj -scheme UITests -configuration Debug \
  -destination "platform=iOS Simulator,name=$simulator" -derivedDataPath build/DerivedData \
  SYMROOT="$PWD/build/Products" ${only[@]+"${only[@]}"} test >"$shots/xcodebuild.txt" 2>&1 || result=$?
grep -E '\.swift:[0-9]+: error|^Test Case .*(passed|failed)|^\*\* TEST' "$shots/xcodebuild.txt" | sort -u || true
echo "pictures: $shots"
exit "$result"
