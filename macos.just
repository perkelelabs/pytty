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

# Measure the bench build in the Tart VM, all phases of docs/performance.md -> target/macos/vm/
[macos]
bench *args:
    apps/macos/scripts/vm.sh bench "$@"

# Run only vtebench, phase V of `bench`, in the Tart VM -> target/macos/vm/
[macos]
bench-vtebench *args:
    BENCH_PHASES=V apps/macos/scripts/vm.sh bench "$@"

# Build the release disk image -> dist/
[macos]
dmg:
    scripts/ci/macos.sh dmg

# Install for daily use (/Applications)
[macos]
install:
    apps/macos/scripts/install.sh
