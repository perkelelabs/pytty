#!/usr/bin/env bash
# Builds what the app has of the Linux into apps/ios/build/guest. Needs Docker on an arm64 host.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$here/../build/guest
rm -rf "$out"
docker build --platform linux/arm64 --output "type=local,dest=$out" "$here"
