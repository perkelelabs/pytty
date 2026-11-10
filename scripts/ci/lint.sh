#!/usr/bin/env bash
# Checks that need no particular platform: the lint workflow runs them on every push and pull
# request, and they run the same locally before a push (docs/ci.md#lint).
#   scripts/ci/lint.sh [workflows|fmt|generated|clippy]...    no argument: all four
#     workflows  actionlint on .github/ (shellcheck on its run: blocks), shellcheck on scripts/ci
#     fmt        cargo fmt --check
#     generated  generated files are current: docs/config.md and the user guide's shortcut
#                table (kukka-core tests), crates/kukka-ffi/include/kukka.h (cbindgen)
#     clippy     clippy for this host, warnings are errors; on Linux without kukka-linux (it
#                needs GTK 4.22: the Linux workflow lints it in the Fedora image)
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/lib.sh"
cd "$ROOT"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/target/lint}

ACTIONLINT_VERSION=1.7.12

# actionlint from PATH, else the release binary (checksums from its release page).
actionlint_bin() {
  if command -v actionlint >/dev/null; then command -v actionlint; return; fi
  local platform sha
  case $(uname -s)-$(uname -m) in
    Linux-x86_64) platform=linux_amd64 sha=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 ;;
    Linux-aarch64) platform=linux_arm64 sha=325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6 ;;
    Darwin-arm64) platform=darwin_arm64 sha=aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f ;;
    *) die "no actionlint for $(uname -s) $(uname -m): install it (brew install actionlint)" ;;
  esac
  local dir=$CI_TOOLS/actionlint-$ACTIONLINT_VERSION
  if [[ ! -x $dir/actionlint ]]; then
    download "https://github.com/rhysd/actionlint/releases/download/v$ACTIONLINT_VERSION/actionlint_${ACTIONLINT_VERSION}_$platform.tar.gz" \
      "$sha" "$dir.tar.gz"
    mkdir -p "$dir"
    tar -xzf "$dir.tar.gz" -C "$dir" actionlint
  fi
  echo "$dir/actionlint"
}

workflows() {
  local actionlint
  actionlint=$(actionlint_bin)
  "$actionlint" -color
  shellcheck -x scripts/ci/*.sh
}

fmt() { cargo fmt --all --check; }

generated() {
  cargo test --locked -p kukka-core --lib -- config_reference_is_current user_guide_shortcuts_are_current
  local header=crates/kukka-ffi/include/kukka.h cbindgen fresh
  cbindgen=$(cbindgen_bin)
  fresh=$(mktemp)
  "$cbindgen" --quiet --config crates/kukka-ffi/cbindgen.toml --crate kukka-ffi --output "$fresh" crates/kukka-ffi
  diff -u "$header" "$fresh" || die "$header is stale: apps/macos/scripts/build-core.sh regenerates it (cbindgen $CBINDGEN_VERSION)"
  rm -f "$fresh"
}

clippy() {
  local exclude=()
  [[ $(uname -s) != Linux ]] || exclude=(--exclude kukka-linux)
  cargo clippy --locked --workspace ${exclude[@]+"${exclude[@]}"} --all-targets -- -D warnings
}

if (($# != 1)); then
  # Each check in its own process (errexit does not apply inside `f || ...`), all of them
  # even when one fails.
  checks=("$@") failed=()
  ((${#checks[@]})) || checks=(workflows fmt generated clippy)
  for check in "${checks[@]}"; do
    "$0" "$check" || failed+=("$check")
  done
  ((${#failed[@]} == 0)) || die "lint failed: ${failed[*]}"
  exit 0
fi
case $1 in
  workflows | fmt | generated | clippy) group "$1"; "$1"; endgroup ;;
  *) usage ;;
esac
