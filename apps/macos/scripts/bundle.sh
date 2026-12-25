#!/usr/bin/env bash
# Builds PyTTY.app.
#   apps/macos/scripts/bundle.sh            debug, native arch (fast iteration)
#   apps/macos/scripts/bundle.sh release    release, universal arm64 + x86_64
#   apps/macos/scripts/bundle.sh local      release speed for this machine: native arch,
#                                           incremental (cargo profile `local`); install.sh
#   apps/macos/scripts/bundle.sh bench      release optimizations, native arch, with the
#                                           PYTTY_DEBUG_SCRIPT automation and without the
#                                           hardened runtime so `sample` can attach
# Output: target/macos/app/<config>/PyTTY.app (override with PYTTY_APP_DIR).
# Signing: ad-hoc unless PYTTY_SIGN_IDENTITY names a Developer ID identity.
set -euo pipefail

config=${1:-debug}
pkg=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$pkg/../.." && pwd)
# shellcheck source=scripts/ci/lib.sh
source "$repo/scripts/ci/lib.sh"
export PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE-$(git_describe)}"
out=${PYTTY_APP_DIR:-$repo/target/macos/app}/$config
app=$out/PyTTY.app

# The Rust core first: Package.swift links Frameworks/PyTTYCore.xcframework.
# PYTTY_SKIP_CORE=1 reuses the existing one (e.g. while the core is mid-change).
if [[ -z ${PYTTY_SKIP_CORE:-} ]]; then
  "$pkg/scripts/build-core.sh" "$config"
fi

case $config in
  debug) build=(swift build --package-path "$pkg") ;;
  release) build=(swift build --package-path "$pkg" -c release --arch arm64 --arch x86_64) ;;
  bench) build=(swift build --package-path "$pkg" -c release --scratch-path "$pkg/.build/bench"
                -Xswiftc -DPYTTY_AUTOMATION) ;;
  local) build=(swift build --package-path "$pkg" -c release --scratch-path "$pkg/.build/local") ;;
  *) echo "usage: $0 [debug|release|bench|local]" >&2; exit 2 ;;
esac
# CI (scripts/ci/macos.sh build) fails on a warning of the Swift build (issue 25).
[[ -z ${PYTTY_SWIFT_WARNINGS_AS_ERRORS:-} ]] || build+=(-Xswiftc -warnings-as-errors)
bin=$("${build[@]}" --show-bin-path)
# SwiftPM does not relink when only the xcframework's library changed: drop a stale binary.
lib=$(find "$pkg/Frameworks/PyTTYCore.xcframework" -name libpytty.a | head -1)
if [[ -f $bin/PyTTY && $lib -nt $bin/PyTTY ]]; then rm -f "$bin/PyTTY"; fi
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
cp "$bin/PyTTY" "$app/Contents/MacOS/PyTTY"
cp "$icon" "$app/Contents/Resources/AppIcon.icns"
# Third-party licences (bundled fonts and crates) ship with every package.
cp "$repo/docs/licenses.md" "$app/Contents/Resources/licenses.md"
# The scripting CLI (docs/scripting.md), built by build-core.sh.
cli=${CARGO_TARGET_DIR:-$repo/target/macos}/xcframework/$config/pytty
if [[ -f $cli ]]; then
  mkdir -p "$app/Contents/Resources/bin"
  cp "$cli" "$app/Contents/Resources/bin/pytty"
fi
# The web page (docs/web.md): pytty-web finds it here.
web=${CARGO_TARGET_DIR:-$repo/target/macos}/web
if [[ -d $web ]]; then cp -R "$web" "$app/Contents/Resources/web"; fi
# The exec helper that gives each terminal's program its controlling terminal (pytty-pty,
# helper/ctty_exec.c); the app tells pytty-pty where it is. Universal like the app in release.
mkdir -p "$app/Contents/Helpers"
arches=(-arch "$(uname -m)")
[[ $config == release ]] && arches=(-arch arm64 -arch x86_64)
clang -O2 "${arches[@]}" -mmacosx-version-min=14.0 -o "$app/Contents/Helpers/pytty-ctty-exec" \
  "$repo/crates/pytty-pty/helper/ctty_exec.c"
# The daemon that owns the terminals and outlives the app (`[restore] processes`), built by
# build-core.sh; the core finds it here (Workspace::find_process_daemon).
ptyd=${CARGO_TARGET_DIR:-$repo/target/macos}/xcframework/$config/pytty-ptyd
if [[ -f $ptyd ]]; then cp "$ptyd" "$app/Contents/Helpers/pytty-ptyd"; fi
sed -e "s/@VERSION@/$version/" -e "s/@BUILD@/$build_number/" "$pkg/Resources/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# Ad hoc unless PYTTY_SIGN_IDENTITY names a certificate (a Developer ID for distribution);
# notarization (scripts/dmg.sh) needs the hardened runtime and a secure timestamp.
sign=(codesign --force --sign "${PYTTY_SIGN_IDENTITY:--}")
[[ $config == bench ]] || sign+=(--options runtime)
if [[ -n ${PYTTY_SIGN_IDENTITY:-} ]]; then sign+=(--timestamp); else sign+=(--timestamp=none); fi
# Nested code is signed first, then the app around it.
"${sign[@]}" --identifier com.perkelelabs.pytty.ctty-exec "$app/Contents/Helpers/pytty-ctty-exec"
if [[ -f $app/Contents/Helpers/pytty-ptyd ]]; then
  "${sign[@]}" --identifier com.perkelelabs.pytty.ptyd "$app/Contents/Helpers/pytty-ptyd"
fi
if [[ -f $app/Contents/Resources/bin/pytty ]]; then
  "${sign[@]}" "$app/Contents/Resources/bin/pytty"
  "$repo/scripts/build-info.sh" "$app/Contents/Resources/bin/pytty" \
    "$app/Contents/Resources/build-info"
fi
"${sign[@]}" --entitlements "$pkg/Resources/PyTTY.entitlements" "$app"

echo "$app"
