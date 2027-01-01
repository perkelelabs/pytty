#!/usr/bin/env bash
# Builds the tyttyy that the Linux packages bring, at one commit, and prints where it is. Runs
# in the build containers (docker/package.sh, docker/headless.sh, scripts/linux.sh bench). The
# program stays in the target volume: the next run with the same commit builds nothing.
#   scripts/tyttyy.sh          build it -> $CARGO_TARGET_DIR/tyttyy/bin/tyttyy
#   scripts/tyttyy.sh commit   print the commit
#   scripts/tyttyy.sh repo     print the repository URL
set -euo pipefail

# The one pin (docs/building.md "Linux packages"). The major version of its protocol must be that
# of `pytty_pty::tyttyy`.
repo=https://github.com/perkelelabs/tyttyy
commit=ae1c4d9468fc5c6593f11fb7c1d792133478873d

case "${1:-build}" in
    commit) echo "$commit" ;;
    repo) echo "$repo" ;;
    build)
        root="${CARGO_TARGET_DIR:?}/tyttyy"
        # Its own target directory: its Cargo.lock is another one than that of pytty.
        CARGO_TARGET_DIR="$root/target" cargo install --git "$repo" --rev "$commit" --locked \
            --root "$root" tyttyy >&2
        echo "$root/bin/tyttyy"
        ;;
    *) sed -n '2,7p' "$0" >&2; exit 2 ;;
esac
