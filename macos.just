# Recipes for the macOS app (`just macos <recipe>`). They need a Mac with Xcode.

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build the debug Kukka.app
[macos]
build:
    apps/macos/scripts/bundle.sh

# Run the cargo tests and the swift tests
[macos]
test:
    scripts/ci/macos.sh test

# Compare the renderer against the macOS golden images
[macos]
goldens:
    scripts/ci/macos.sh goldens

# Build the release disk image -> dist/
[macos]
dmg:
    scripts/ci/macos.sh dmg

# Install for daily use (/Applications)
[macos]
install:
    apps/macos/scripts/install.sh
