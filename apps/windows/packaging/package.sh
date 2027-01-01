#!/usr/bin/env bash
# Builds the Windows installer in WSL: dist/pytty-setup-<version>-<arch>.exe, with the same
# files as the one that package.ps1 makes on Windows. It makes no zip and signs nothing.
#   apps/windows/packaging/package.sh [triple]    default: x86_64-pc-windows-msvc
# It works only in WSL, because stage.sh runs the built pytty-console.exe.
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/../../../scripts/ci/lib.sh"
# shellcheck source=apps/windows/scripts/wsl.sh
source "$ROOT/apps/windows/scripts/wsl.sh"
(($# <= 1)) || usage
triple=${1:-x86_64-pc-windows-msvc}
arch=$(package_arch "$triple")

require_windows
# Windows on ARM also runs x64 programs, but not the other way around.
[[ $(uname -m)-$arch != x86_64-arm64 ]] ||
  die "an x64 computer cannot run the arm64 pytty, which the package needs for its version." \
    "Run this command in WSL on an arm64 computer, or use 'just windows package' for x64"
require_tools "$triple"

cd "$ROOT"
# Each step has its own default: target/windows, but target for the web page, whose programs
# are of this host.
unset CARGO_TARGET_DIR
# One value for the build and for build-info.
export PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE-$(git_describe)}"

# step <name> <command>...: runs the command and prints its time.
# A failure stops here, before an installer starts.
step() {
  local name=$1 start=$SECONDS
  shift
  echo "== $name"
  "$@" || die "the step '$name' failed, and nothing was installed. Correct the error above" \
    "(a download needs the network) and run the same command again"
  echo "== $name: $((SECONDS - start)) s"
}

setup() { CARGO_TARGET_DIR=target/windows cargo xwin build --locked --release -p pytty-setup --target "$triple"; }

name=pytty-$(workspace_version)-$arch
stage=$ROOT/target/windows/stage/$name
installer=dist/pytty-setup-$(workspace_version)-$arch.exe
built=target/windows/$triple/release/pytty-setup.exe

step "app" just windows build "$triple"
step "ConPTY" apps/windows/scripts/fetch-conpty.sh "$triple" release
step "web page" apps/web/build.sh target/windows/web
rm -rf "$stage"
step "stage" apps/windows/packaging/stage.sh "$triple" "$stage"
# Without a payload, pytty-setup is the uninstaller.
unset PYTTY_SETUP_STAGE
step "uninstaller" setup
cp "$built" "$stage/pytty-setup.exe"
export PYTTY_SETUP_STAGE=$stage
step "installer" setup
mkdir -p dist
cp "$built" "$installer"
echo "$installer: $(sed -n 's/^version = "\(.*\)"/\1/p' "$stage/build-info")"
