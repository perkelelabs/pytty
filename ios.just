# Recipes for the iPhone app (`just ios <recipe>`). They need a Mac with Xcode (docs/ios.md).

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build what the app has of the Linux -> apps/ios/build/guest
[macos]
guest:
    apps/ios/guest/build.sh

# Make the system that the app downloads from `koppi image export` (docs/ios.md)
system tar folder=".":
    apps/ios/guest/system-image.sh "$@"

# Build the app for the simulator, signed for a phone (`just ios build device`) or without a signature (`check`)
[macos]
build target="sim":
    apps/ios/scripts/build.sh "$@"

# Test the part in Go that joins the tailnet
[macos]
test:
    apps/ios/scripts/build-tailnet.sh test

# Use the app in the simulator with touches and the keyboard of iOS, with a machine of a test tailnet (docs/ios.md)
[macos]
ui-test *tests:
    apps/ios/scripts/ui-test.sh "$@"

# Install the signed build on a phone (name or identifier from `xcrun devicectl list devices`)
[macos]
install phone: (build "device")
    xcrun devicectl device install app --device "$1" apps/ios/build/Products/Release-iphoneos/PyTTY.app

# Unsigned device build and bundle compliance checks for the remote/Tailnet-only PyTTYStore target
[macos]
store-check:
    apps/ios/scripts/testflight.sh check

# Signed Release archive of the remote/Tailnet-only PyTTYStore target
[macos]
archive:
    apps/ios/scripts/testflight.sh archive

# Archive and upload the remote/Tailnet-only PyTTYStore target to TestFlight / App Store Connect
[macos]
testflight:
    apps/ios/scripts/testflight.sh upload
