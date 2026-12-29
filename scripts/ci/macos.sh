#!/usr/bin/env bash
# macOS CI steps (docs/ci.md#macos), the same commands a local run uses:
#   scripts/ci/macos.sh build        PyTTYCore.xcframework and the debug PyTTY.app (bundle.sh debug),
#                                    failing on a warning of the Swift build
#   scripts/ci/macos.sh test         cargo tests of the macOS crates (not the render goldens), swift test
#   scripts/ci/macos.sh goldens      render goldens (crates/pytty-render/tests/golden/macos)
#   scripts/ci/macos.sh gui [dir]    smoke run with snapshots into dir (default build/macos), then
#                                    checks.sh. Like every GUI run it refuses the developer's
#                                    screen (host-gui-guard.sh; locally use apps/macos/scripts/vm.sh);
#                                    a GitHub-hosted runner is a disposable VM, where it runs.
#   scripts/ci/macos.sh dmg          release disk image (dmg.sh) -> dist/; signed and notarized
#                                    when the Developer ID secrets are set (docs/ci.md#release)
# Needs Zig 0.16 on PATH; installs the pinned cbindgen when missing.
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/lib.sh"
cd "$ROOT"
scripts=$ROOT/apps/macos/scripts
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/target/macos}
# build-core.sh builds with these; the tests use the same, so they reuse its dependency builds.
export MACOSX_DEPLOYMENT_TARGET=14.0
host=$(rustc -vV | sed -n 's/^host: //p')

step_build() {
  cbindgen_bin >/dev/null
  PYTTY_SWIFT_WARNINGS_AS_ERRORS=1 "$scripts/bundle.sh" debug
}

# The crates the macOS app is built from; pytty-windows, pytty-setup, pytty-linux and the
# Flatpak host agent are tested on their own platforms.
step_test() {
  cargo test --target "$host" --workspace --exclude pytty-windows --exclude pytty-setup \
    --exclude pytty-linux --exclude pytty-host-agent -- --skip golden_images
  swift test --package-path "$ROOT/apps/macos"
}

# Failures leave <case>.actual.png and .diff.png in $CARGO_TARGET_DIR/<host>/tmp/golden/macos.
step_goldens() { cargo test --target "$host" -p pytty-render --test golden; }

step_gui() {
  local out=${1:-$ROOT/build/macos}
  # GitHub's own runners only: a self-hosted runner may be someone's Mac.
  if [[ ${CI:-} == true && ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]; then
    export PYTTY_ALLOW_HOST_GUI=1
    # The checks are for the VM: its shell is zsh (the bash of the runner prints a note about
    # zsh first), and it has tmux.
    sudo chsh -s /bin/zsh "$USER"
    export SHELL=/bin/zsh
    # The default prompt has the name of the runner, about 60 characters: the command line then
    # wraps, and the checks that read it from the screen do not find it.
    echo "PS1='%1~ %# '" >>~/.zshrc
    command -v tmux >/dev/null || brew install --quiet tmux
  fi
  mkdir -p "$out"
  local tmp
  tmp=$(mktemp -d)
  export PYTTY_CONFIG=$tmp/config.toml PYTTY_STATE_DIR=$tmp/state
  : >"$PYTTY_CONFIG"
  group "smoke (snapshots in $out)"
  "$scripts/smoke.sh" - <<STEPS
wait:2
type:printf '\\e[1;31mred\\e[0m \\e[1;32mgreen\\e[0m \\e[4munderline\\e[0m 你好 🙂 ┌─┐\\n'
enter
wait:1
snapshot:$out/shell.png
core:split:right
wait:1
type:seq 1 30
enter
wait:1
snapshot:$out/split.png
findregex:^2[0-9]\$
wait:0.5
snapshot:$out/find.png
palette:split
wait:0.5
snapshot:$out/palette.png
settings:font
wait:0.5
snapshot:$out/settings.png
settings:close
quit
STEPS
  endgroup
  ls -l "$out"
  group checks
  # The runner draws about 6 repaints of sync-repaint each second, and the limit is 20 s.
  PYTTY_SYNC_REPAINTS=${PYTTY_SYNC_REPAINTS:-60} "$scripts/checks.sh"
  endgroup
}

# Developer ID signing and notarization, only when the secrets are there (docs/ci.md#release):
# a temporary default keychain with the certificate and a notarytool profile for dmg.sh.
signing() {
  if [[ -z ${MACOS_CERTIFICATE_P12:-} ]]; then
    echo "signing: no Developer ID secrets, ad hoc signature (not notarized)"
    return
  fi
  local keychain=${RUNNER_TEMP:-$TMPDIR}/pytty-signing.keychain-db password
  password=$(openssl rand -hex 24)
  security create-keychain -p "$password" "$keychain"
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  echo "$MACOS_CERTIFICATE_P12" | base64 --decode >"$keychain.p12"
  security import "$keychain.p12" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
  rm -f "$keychain.p12"
  security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
  security default-keychain -s "$keychain"
  security list-keychains -d user -s "$keychain"
  export PYTTY_SIGN_IDENTITY=$MACOS_SIGN_IDENTITY
  if [[ -n ${MACOS_NOTARY_KEY:-} ]]; then
    echo "$MACOS_NOTARY_KEY" | base64 --decode >"$keychain.p8"
    xcrun notarytool store-credentials pytty-notary --key "$keychain.p8" \
      --key-id "$MACOS_NOTARY_KEY_ID" --issuer "$MACOS_NOTARY_ISSUER"
    rm -f "$keychain.p8"
    export PYTTY_NOTARY_PROFILE=pytty-notary
  fi
}

step_dmg() {
  cbindgen_bin >/dev/null
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  signing
  "$scripts/dmg.sh"
  local dmg mnt
  dmg=$ROOT/target/macos/dmg/PyTTY-$(workspace_version).dmg
  # The third-party notices next to the app and inside it.
  mnt=$(mktemp -d)
  hdiutil attach -nobrowse -readonly -mountpoint "$mnt" "$dmg" >/dev/null
  local ok=true
  [[ -f $mnt/Licenses.md && -f $mnt/PyTTY.app/Contents/Resources/licenses.md ]] || ok=false
  hdiutil detach "$mnt" >/dev/null
  $ok || die "$(basename "$dmg") lacks Licenses.md or the app's licenses.md"
  mkdir -p "$ROOT/dist"
  cp "$dmg" "$ROOT/dist/"
  ls -l "$ROOT/dist"
}

case ${1:-} in
  build | test | goldens | gui | dmg) step=$1; shift; "step_$step" "$@" ;;
  *) usage ;;
esac
