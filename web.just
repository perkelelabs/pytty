# Recipes for the web version (`just web <recipe>`). The builds run in Docker (scripts/linux.sh).

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build the server and its page -> build/web/{bin,share}
build:
    scripts/linux.sh web

# Build it and run it for this computer only (http://127.0.0.1:8790), without a login
run *args: build
    build/web/bin/pytty-web --anyone "$@"
