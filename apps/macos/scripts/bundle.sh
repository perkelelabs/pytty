#!/usr/bin/env bash
# Builds Kukka.app.
#   apps/macos/scripts/bundle.sh            debug, native arch (fast iteration)
#   apps/macos/scripts/bundle.sh release    release, universal arm64 + x86_64
#   apps/macos/scripts/bundle.sh local      release speed for this machine: native arch,
#                                           incremental (cargo profile `local`); install.sh
#   apps/macos/scripts/bundle.sh bench      release optimizations, native arch, with the
#                                           KUKKA_DEBUG_SCRIPT automation and without the
#                                           hardened runtime so `sample` can attach
# Output: target/macos/app/<config>/Kukka.app (override with KUKKA_APP_DIR).
# Signing: ad-hoc unless KUKKA_SIGN_IDENTITY names a Developer ID identity.
set -euo pipefail

config=${1:-debug}
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
# shellcheck source=scripts/ci/lib.sh
source "$repo/scripts/ci/lib.sh"
export KUKKA_GIT_DESCRIBE="${KUKKA_GIT_DESCRIBE-$(git_describe)}"
out=${KUKKA_APP_DIR:-$repo/target/macos/app}/$config
app=$out/Kukka.app

# The Rust core first: Package.swift links Frameworks/KukkaCore.xcframework.
# KUKKA_SKIP_CORE=1 reuses the existing one (e.g. while the core is mid-change).
if [[ -z ${KUKKA_SKIP_CORE:-} ]]; then
  "$pkg/scripts/build-core.sh" "$config"
fi

case $config in
  debug) build=(swift build --package-path "$pkg") ;;
  release) build=(swift build --package-path "$pkg" -c release --arch arm64 --arch x86_64) ;;
  bench) build=(swift build --package-path "$pkg" -c release --scratch-path "$pkg/.build/bench"
                -Xswiftc -DKUKKA_AUTOMATION) ;;
  local) build=(swift build --package-path "$pkg" -c release --scratch-path "$pkg/.build/local") ;;
  *) echo "usage: $0 [debug|release|bench|local]" >&2; exit 2 ;;
esac
# CI (scripts/ci/macos.sh build) fails on a warning of the Swift build (issue 25).
[[ -z ${KUKKA_SWIFT_WARNINGS_AS_ERRORS:-} ]] || build+=(-Xswiftc -warnings-as-errors)
bin=$("${build[@]}" --show-bin-path)
# SwiftPM does not relink when only the xcframework's library changed: drop a stale binary.
lib=$(find "$pkg/Frameworks/KukkaCore.xcframework" -name libkukka.a | head -1)
if [[ -f $bin/Kukka && $lib -nt $bin/Kukka ]]; then rm -f "$bin/Kukka"; fi
"${build[@]}"

icon=$pkg/Resources/AppIcon.icns
if [[ ! -f $icon ]]; then
  tmp=$(mktemp -d)
  swift "$pkg/scripts/make-icon.swift" "$tmp/AppIcon.iconset"
  iconutil -c icns -o "$icon" "$tmp/AppIcon.iconset"
  rm -rf "$tmp"
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml" | head -1)
build_number=$(git -C "$repo" rev-list --count HEAD 2>/dev/null || echo 0)

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin/Kukka" "$app/Contents/MacOS/Kukka"
cp "$icon" "$app/Contents/Resources/AppIcon.icns"
# Third-party licences (bundled fonts and crates) ship with every package.
cp "$repo/docs/licenses.md" "$app/Contents/Resources/licenses.md"
# The scripting CLI (docs/scripting.md), built by build-core.sh.
cli=${CARGO_TARGET_DIR:-$repo/target/macos}/xcframework/$config/kukka
if [[ -f $cli ]]; then
  mkdir -p "$app/Contents/Resources/bin"
  cp "$cli" "$app/Contents/Resources/bin/kukka"
fi
# The exec helper that gives each terminal's program its controlling terminal (kukka-pty,
# helper/ctty_exec.c); the app tells kukka-pty where it is. Universal like the app in release.
mkdir -p "$app/Contents/Helpers"
arches=(-arch "$(uname -m)")
[[ $config == release ]] && arches=(-arch arm64 -arch x86_64)
clang -O2 "${arches[@]}" -mmacosx-version-min=14.0 -o "$app/Contents/Helpers/kukka-ctty-exec" \
  "$repo/crates/kukka-pty/helper/ctty_exec.c"
# The daemon that owns the terminals and outlives the app (`[restore] processes`), built by
# build-core.sh; the core finds it here (Workspace::find_process_daemon).
ptyd=${CARGO_TARGET_DIR:-$repo/target/macos}/xcframework/$config/kukka-ptyd
if [[ -f $ptyd ]]; then cp "$ptyd" "$app/Contents/Helpers/kukka-ptyd"; fi
sed -e "s/@VERSION@/$version/" -e "s/@BUILD@/$build_number/" "$pkg/Resources/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# Ad hoc unless KUKKA_SIGN_IDENTITY names a certificate (a Developer ID for distribution);
# notarization (scripts/dmg.sh) needs the hardened runtime and a secure timestamp.
sign=(codesign --force --sign "${KUKKA_SIGN_IDENTITY:--}")
[[ $config == bench ]] || sign+=(--options runtime)
if [[ -n ${KUKKA_SIGN_IDENTITY:-} ]]; then sign+=(--timestamp); else sign+=(--timestamp=none); fi
# Nested code is signed first, then the app around it.
"${sign[@]}" --identifier dev.kukka.ctty-exec "$app/Contents/Helpers/kukka-ctty-exec"
if [[ -f $app/Contents/Helpers/kukka-ptyd ]]; then
  "${sign[@]}" --identifier dev.kukka.ptyd "$app/Contents/Helpers/kukka-ptyd"
fi
if [[ -f $app/Contents/Resources/bin/kukka ]]; then
  "${sign[@]}" "$app/Contents/Resources/bin/kukka"
  "$repo/scripts/build-info.sh" "$app/Contents/Resources/bin/kukka" \
    "$app/Contents/Resources/build-info"
fi
"${sign[@]}" --entitlements "$pkg/Resources/Kukka.entitlements" "$app"

echo "$app"
