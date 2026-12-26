#!/usr/bin/env bash
# Makes the disk that the app downloads from the root filesystem of a koppi: <name>.qcow2 and
# <name>.json, which must be in one folder of an HTTP server. Needs docker or podman, any processor.
#   koppi image export koppi-arm64.tar.zst --arch arm64
#   system-image.sh koppi-arm64.tar.zst [<folder>]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tar=${1:?usage: system-image.sh <file.tar.zst> [<folder>]}
mkdir -p "${2:-.}"
out=$(cd "${2:-.}" && pwd)
file=$(basename "$tar")
name=${file%%.tar*}
folder=$(cd "$(dirname "$tar")" && pwd)
version=$(sed -n 's/.*"recipe": *"\([^"]*\)".*/\1/p' "$tar.json" 2>/dev/null || true)
docker=docker
command -v docker >/dev/null || docker=podman
"$docker" run --rm --security-opt label=disable -v "$folder:/in:ro" -v "$out:/out" -v "$here/system.sh:/system.sh:ro" \
    docker.io/library/debian:trixie-slim sh /system.sh "$file" "$name" "${version:-$(date -u +%Y%m%d%H%M)}"
ls -lh "$out/$name.qcow2" "$out/$name.json"
