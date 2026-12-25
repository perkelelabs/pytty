#!/usr/bin/env bash
# Makes AdwaitaMono-First.ttf again from AdwaitaMono-Regular.ttf: what most first pictures of a
# terminal need (Latin, punctuation, arrows, lines and blocks). Needs `pip install fonttools`.
#   apps/web/fonts/subset.sh <AdwaitaMono-Regular.ttf>
set -euo pipefail
pyftsubset "$1" --output-file="$(dirname "$0")/AdwaitaMono-First.ttf" --layout-features='*' --notdef-outline \
    --name-IDs='*' --unicodes=U+0020-017F,U+2000-206F,U+20AC,U+2122,U+2190-21FF,U+2200-22FF,U+2300-23FF,U+2500-25FF,U+2600-26FF,U+2700-27BF
