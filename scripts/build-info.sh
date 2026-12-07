#!/usr/bin/env bash
# Writes the build-info file of a package (docs/building.md#version): the version that the
# kukka binary prints, the `git describe` output that the build got (KUKKA_GIT_DESCRIBE) and a
# random text that no other package has. A running kukka reads the file of the installed
# build to find out if a newer build is installed.
#   build-info.sh KUKKA_BINARY OUT
# The macOS bundle runs the CLI (Contents/Resources/bin/kukka), the Linux packages the app.
set -euo pipefail

binary="$1"
out="$2"
version="$("$binary" --version | cut -d' ' -f2)"
build="$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')"
mkdir -p "$(dirname "$out")"
# The values are the version rule's output and git's, so they need no TOML escapes.
printf 'version = "%s"\ndescribe = "%s"\nbuild = "%s"\n' \
    "$version" "${KUKKA_GIT_DESCRIBE:-}" "$build" > "$out"
