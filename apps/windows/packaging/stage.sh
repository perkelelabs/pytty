#!/usr/bin/env bash
# Puts the files of the Windows package into the new folder <stage>. This is the only list of
# these files: package.ps1 (Windows) and package.sh (WSL) pack what is here, and add only the
# uninstaller. See docs/windows.md#packaging.
#   apps/windows/packaging/stage.sh <triple> <stage>
# It needs the release build, `fetch-conpty.sh <triple> release` and `build.sh <target>/web`
# in CARGO_TARGET_DIR (default: target/windows). This host must be able to run the build:
# build-info.sh asks pytty-console.exe for its version.
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/../../../scripts/ci/lib.sh"
(($# == 2)) || usage

target_dir=${CARGO_TARGET_DIR:-$ROOT/target/windows}
stage=$2
# Git Bash: C:\... paths, which its tools do not all accept.
if command -v cygpath >/dev/null; then
  target_dir=$(cygpath -u "$target_dir")
  stage=$(cygpath -u "$stage")
fi
build=$target_dir/$1/release
# The same as the build, which asks git without it (crates/pytty-version).
export PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE-$(git_describe)}"

[[ ! -e $stage ]] || die "$stage is there already. Remove it and run this again"
mkdir -p "$stage/bin"
cp "$build/pytty.exe" "$build/conpty.dll" "$build/OpenConsole.exe" "$stage/"
# The console CLI. pytty.exe has no console, so shells do not wait for it.
cp "$build/pytty-console.exe" "$stage/bin/pytty.exe"
cp -R "$target_dir/web" "$stage/web"
cp "$ROOT/LICENSE" "$stage/LICENSE.txt"
cp "$ROOT/docs/licenses.md" "$stage/"
"$ROOT/scripts/build-info.sh" "$build/pytty-console.exe" "$stage/build-info"
