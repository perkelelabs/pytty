# Recipes for the watch app (`just wear <recipe>`). The builds and the emulator run in containers
# (scripts/wear.sh, docs/wear.md).

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build the app -> build/wear/pytty-wear.apk
build:
    scripts/wear.sh build

# Use the app in an emulator with the pytty of `just web build` (`page`, `read` or `speech`; needs /dev/kvm)
test *args:
    scripts/wear.sh test "$@"

# Open a shell in the build container
shell:
    scripts/wear.sh shell
