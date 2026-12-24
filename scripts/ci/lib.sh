# shellcheck shell=bash
# Sourced by the scripts in scripts/ci (docs/ci.md), scripts/linux.sh, scripts/gnome46.sh and
# build-core.sh; not run on its own.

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

# What git says about the source tree, for PYTTY_GIT_DESCRIBE: crates/pytty-version makes the
# version that pytty shows from it. The same command as in its build script, which cannot ask
# git in a container. Empty outside a git checkout.
git_describe() {
  git -C "$ROOT" --git-dir=.git describe --tags --always --long --dirty --abbrev=10 \
    --match "v$(workspace_version)" 2>/dev/null || true
}

# Prints the name of <image> with the certificates of PYTTY_EXTRA_CA_CERTS (a PEM file on the
# host, for example the CA of a TLS-inspecting proxy) in its trust store: pytty-base:<name>-<tag>,
# built by docker/extra-ca.Dockerfile. Without the variable, <image> itself. A subshell, so
# that the EXIT trap removes the build context also after an error.
base_image() (
  [[ -n ${PYTTY_EXTRA_CA_CERTS:-} ]] || { echo "$1"; return; }
  [[ -f $PYTTY_EXTRA_CA_CERTS && -r $PYTTY_EXTRA_CA_CERTS ]] ||
    die "PYTTY_EXTRA_CA_CERTS=$PYTTY_EXTRA_CA_CERTS: not a readable file"
  local name=${1##*/} context
  local tag=pytty-base:${name/:/-}
  context=$(mktemp -d)
  trap 'rm -rf "$context"' EXIT
  cp "$PYTTY_EXTRA_CA_CERTS" "$context/extra-ca.pem"
  docker build -q --build-arg "BASE=$1" -f "$ROOT/docker/extra-ca.Dockerfile" -t "$tag" \
    "$context" >/dev/null || die "could not add PYTTY_EXTRA_CA_CERTS to $1"
  echo "$tag"
)

# Builds docker/<Dockerfile> as <tag>, quietly (cached when unchanged). With
# PYTTY_EXTRA_CA_CERTS, the Dockerfile's `ARG BASE=<image>` becomes base_image <image>.
docker_build() {
  local file=$ROOT/docker/$1 base args=()
  base=$(sed -n 's/^ARG BASE=//p' "$file")
  if [[ -n ${PYTTY_EXTRA_CA_CERTS:-} && -n $base ]]; then
    base=$(base_image "$base") || exit
    args=(--build-arg "BASE=$base")
  fi
  docker build -q ${args[@]+"${args[@]}"} -f "$file" -t "$2" "$ROOT/docker" >/dev/null
}

# Downloaded tools (outside the cached target dirs, which rust-cache prunes).
PYTTY_UA='pytty-dev (https://github.com/perkelelabs/pytty)'
CI_TOOLS=$ROOT/target/ci-tools

# download <url> <sha256> <file>: fetched once, checked against the pinned hash.
download() {
  [[ -f $3 ]] && return
  mkdir -p "$(dirname "$3")"
  curl -fsSL --retry 3 -A "$PYTTY_UA" -o "$3.part" "$1"
  echo "$2  $3.part" | shasum -a 256 -c --status || { rm -f "$3.part"; die "$1: checksum mismatch"; }
  mv "$3.part" "$3"
}

# The cbindgen that generated crates/pytty-ffi/include/pytty.h; build-core.sh runs it.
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

# generate_ffi_header <cbindgen> <output>: the C header of pytty-ffi. cbindgen splits "PyTTY"
# into PY_TTY in the enum constants; the Swift sources and the docs use PYTTY_.
generate_ffi_header() {
  local ffi raw
  ffi=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../crates/pytty-ffi" && pwd)
  raw=$(mktemp)
  "$1" --quiet --config "$ffi/cbindgen.toml" --crate pytty-ffi --output "$raw" "$ffi"
  sed 's/PY_TTY_/PYTTY_/g' "$raw" >"$2"
  rm -f "$raw"
}
