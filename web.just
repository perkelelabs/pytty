# Recipes for the web page and pytty without a window (`just web <recipe>`). The builds run in
# Docker (scripts/linux.sh).

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build pytty without a window, with its page -> build/headless/{bin,libexec,share}
build:
    scripts/linux.sh headless

# Build only the files of the page -> build/web
page:
    scripts/linux.sh web

# Build it and run it for this computer only (http://127.0.0.1:8790), without a login
run *args: build
    build/headless/bin/pytty-headless --anyone --port 8790 "$@"

# Check the page in a browser in Docker (chromium or webkit); screenshots -> build/web-test/
test *args: build
    apps/web/test/run.sh "$@"
