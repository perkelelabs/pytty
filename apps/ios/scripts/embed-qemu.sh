#!/usr/bin/env bash
# Build phase of the app: copies the QEMU frameworks into it and signs them.
set -euo pipefail
target=$TARGET_BUILD_DIR/$FRAMEWORKS_FOLDER_PATH
mkdir -p "$target"
rsync -a "$SRCROOT/build/qemu/$PLATFORM_NAME/" "$target/"
for framework in "$target"/*.framework; do
  codesign --force --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" --timestamp=none "$framework"
done
