# shellcheck shell=bash
# Sourced by the scripts in scripts/ci (docs/ci.md), scripts/linux.sh and build-core.sh; not run
# on its own.

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)

# True on GitHub Actions.
on_ci() { [[ ${GITHUB_ACTIONS:-} == true ]]; }

# Foldable log sections on GitHub Actions, headings elsewhere.
group() { if on_ci; then echo "::group::$*"; else echo "== $*"; fi; }
endgroup() { if on_ci; then echo "::endgroup::"; fi; }

# An error (an annotation on GitHub Actions) on stderr, then exit 1. Stderr, so it shows even
# from inside $(...).
die() {
  if on_ci; then echo "::error::$*" >&2; else echo "error: $*" >&2; fi
  exit 1
}

# Sets a variable for this script and, on GitHub Actions, for the job's later steps.
export_env() {
  export "$1=$2"
  if on_ci; then echo "$1=$2" >>"$GITHUB_ENV"; fi
}

# The script's header comment (its usage), then exit 2.
usage() {
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0" >&2
  exit 2
}

# The workspace version ([workspace.package] in Cargo.toml), which every package carries.
workspace_version() { sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1; }

# What git says about the source tree, for KUKKA_GIT_DESCRIBE: crates/kukka-version makes the
# version that kukka shows from it. The same command as in its build script, which cannot ask
# git in a container. Empty outside a git checkout.
git_describe() {
  git -C "$ROOT" --git-dir=.git describe --tags --always --long --dirty --abbrev=10 \
    --match "v$(workspace_version)" 2>/dev/null || true
}

# Downloaded tools (outside the cached target dirs, which rust-cache prunes).
KUKKA_UA='kukka-dev (https://github.com/matti/kukka)'
CI_TOOLS=$ROOT/target/ci-tools

# download <url> <sha256> <file>: fetched once, checked against the pinned hash.
download() {
  [[ -f $3 ]] && return
  mkdir -p "$(dirname "$3")"
  curl -fsSL --retry 3 -A "$KUKKA_UA" -o "$3.part" "$1"
  echo "$2  $3.part" | shasum -a 256 -c --status || { rm -f "$3.part"; die "$1: checksum mismatch"; }
  mv "$3.part" "$3"
}

# The cbindgen that generated crates/kukka-ffi/include/kukka.h; build-core.sh runs it.
CBINDGEN_VERSION=0.29.4

# Prints the path of cbindgen $CBINDGEN_VERSION: the one on PATH, else the release binary on
# Linux x86_64 (sha256 of the 0.29.4 asset), else `cargo install` (~/.cargo/bin, which
# rust-cache keeps).
cbindgen_bin() {
  if [[ $(cbindgen --version 2>/dev/null) == "cbindgen $CBINDGEN_VERSION" ]]; then
    command -v cbindgen
  elif [[ $(uname -s)-$(uname -m) == Linux-x86_64 ]]; then
    local bin=$CI_TOOLS/cbindgen-$CBINDGEN_VERSION
    download "https://github.com/mozilla/cbindgen/releases/download/$CBINDGEN_VERSION/cbindgen-ubuntu22.04" \
      27ac237e2ad3ffaffc8ecce0c03e3caa1d1b09e691906c3cb0967367ff6d783d "$bin"
    chmod +x "$bin"
    echo "$bin"
  else
    cargo install --quiet --locked "cbindgen@$CBINDGEN_VERSION" >&2
    command -v cbindgen
  fi
}
