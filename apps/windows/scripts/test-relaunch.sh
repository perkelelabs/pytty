#!/usr/bin/env bash
# Runs test-relaunch.ps1 from WSL on the package of package.sh: it opens windows of pytty on the
# screen, with settings and state of their own (docs/windows.md#relaunch-to-update). Installs
# nothing. The log and the pictures go to target/windows/relaunch-test.
#   apps/windows/scripts/test-relaunch.sh [triple]    default: x86_64-pc-windows-msvc
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/../../../scripts/ci/lib.sh"
# shellcheck source=apps/windows/scripts/wsl.sh
source "$ROOT/apps/windows/scripts/wsl.sh"
(($# <= 1)) || usage
triple=${1:-x86_64-pc-windows-msvc}
stage=$ROOT/target/windows/stage/pytty-$(workspace_version)-$(package_arch "$triple")
out=$ROOT/target/windows/relaunch-test

require_windows
[[ -f $stage/pytty-setup.exe ]] || die "$stage is not there: run 'just windows package $triple'"

# Windows runs the programs and the script from its own disk.
temp=$(wslpath -u "$(windows_env TEMP)")
dir=$(mktemp -d "$temp/pytty-relaunch.XXXXXXXX")
trap 'rm -rf "$dir"' EXIT
cp -R "$stage" "$dir/package"
cp "$ROOT/apps/windows/scripts/test-relaunch.ps1" "$dir"
cd "$temp"
code=0
powershell.exe -NoProfile -File "$(wslpath -w "$dir/test-relaunch.ps1")" \
  -Package "$(wslpath -w "$dir/package")" -Out "$(wslpath -w "$dir")\\out" </dev/null || code=$?
rm -rf "$out"
[[ ! -d $dir/out ]] || cp -R "$dir/out" "$out"
echo "the log and the pictures: $out"
exit "$code"
