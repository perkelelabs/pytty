#!/usr/bin/env bash
# Builds the Linux of the app into apps/ios/build/guest. Needs Docker on an arm64 host.
#   build.sh <folder with the sources of tyttyy>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tyttyy=${1:?usage: build.sh <folder with the sources of tyttyy>}
mkdir -p "$here/../build/guest"
context=$(mktemp -d)
trap 'rm -rf "$context"' EXIT
cp "$here"/{Dockerfile,init,ports,ts,initramfs-init,initramfs.sh,profile.sh,disks.sh} "$context/"
rsync -a --exclude target --exclude .git "$tyttyy/" "$context/tyttyy/"
docker build --platform linux/arm64 --output "type=local,dest=$here/../build/guest" "$context"
ls -lh "$here/../build/guest"
