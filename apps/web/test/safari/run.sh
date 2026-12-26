#!/usr/bin/env bash
# On a Mac with Xcode and xcodegen: the page in the real Safari of an iOS simulator, with real
# touches and the keyboard of iOS. No window opens.
#   run.sh [test]    screenshots and notes -> /tmp/pytty-safari
# serve.sh gives the server; its port must be on 127.0.0.1 of the Mac, as with `ssh -L`: a page
# without https gets the clipboard only there.
set -euo pipefail
cd "$(dirname "$0")"
export PATH=$PATH:/opt/homebrew/bin
device=${PYTTY_SIMULATOR:-pytty-web}
export TEST_RUNNER_PYTTY_URL=${PYTTY_URL:-http://127.0.0.1:18474/}
rm -rf /tmp/pytty-safari
mkdir -p /tmp/pytty-safari
xcrun simctl list devices | grep -q " $device (" || xcrun simctl create "$device" "${PYTTY_SIMULATOR_TYPE:-iPhone 17}" >/dev/null
xcodegen generate --quiet
status=0
xcodebuild -project Safari.xcodeproj -scheme Safari -destination "platform=iOS Simulator,name=$device" \
    -derivedDataPath build ${1:+-only-testing:SafariTests/PageTests/$1} test > build.log 2>&1 || status=$?
cat /tmp/pytty-safari/notes.txt 2>/dev/null || true
grep -E '(swift:.*error|^error|Test Case|\*\* TEST)' build.log || true
exit $status
