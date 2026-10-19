#!/usr/bin/env bash
# Linux build/test/screenshot inside Docker (fedora:44, GTK 4.22, libadwaita 1.9).
#
#   scripts/linux.sh build [cargo args]       cargo build -p kukka-linux
#   scripts/linux.sh test [cargo args]        cargo test --workspace (Linux) + desktop file check
#   scripts/linux.sh screenshot [name] [actions] [light|dark]
#                                             headless weston run -> build/linux/<name>.png
#                                             presets: window splits overview prefs shortcuts about
#   scripts/linux.sh cargo <args>             any cargo command
#   scripts/linux.sh shell                    interactive shell in the container
#
# The repo is bind-mounted at /src; cargo registry, target dir and zig cache live in named
# volumes (kukka-*) so rebuilds are incremental and nothing lands in the macOS bind mount.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE=kukka-linux:dev

image() {
    docker build -q -f "$ROOT/docker/linux.Dockerfile" -t "$IMAGE" "$ROOT/docker" >/dev/null
}

run() {
    local tty=() devices=()
    [[ -t 0 && -t 1 ]] && tty=(-it)
    # udmabuf + dma-heap let lavapipe export dmabufs (GdkDmabufTexture path). Present in the
    # colima VM; set KUKKA_NO_DMABUF=1 on hosts without them.
    [[ -z "${KUKKA_NO_DMABUF:-}" ]] && devices=(--device /dev/udmabuf --device /dev/dma_heap/system)
    docker run --rm ${tty[@]+"${tty[@]}"} ${devices[@]+"${devices[@]}"} \
        -v "$ROOT":/src \
        -v kukka-cargo-registry:/usr/local/cargo/registry \
        -v kukka-cargo-git:/usr/local/cargo/git \
        -v kukka-target:/target \
        -v kukka-zig-cache:/root/.cache/zig \
        -e CARGO_TERM_COLOR=always \
        -e KUKKA_DEBUG_ACTIONS -e ADW_DEBUG_COLOR_SCHEME \
        -w /src "$IMAGE" "$@"
}

cmd="${1:-build}"
shift || true
image
case "$cmd" in
    build) run cargo build -p kukka-linux "$@" ;;
    test) run bash -c 'cargo test --workspace "$@" && desktop-file-validate apps/linux/data/*.desktop' _ "$@" ;;
    cargo) run cargo "$@" ;;
    shell) run bash ;;
    screenshot)
        name="${1:-window}"
        # Presets keep the standard checks reproducible; an explicit action list overrides.
        case "$name" in
            splits) preset="win.new-tab;win.split-right;win.split-down;win.focus-pane('left')" ;;
            overview) preset="win.new-tab;win.split-right;win.new-tab;win.tab-overview" ;;
            prefs) preset="app.preferences" ;;
            shortcuts) preset="app.shortcuts" ;;
            about) preset="app.about" ;;
            *) preset="" ;;
        esac
        export KUKKA_DEBUG_ACTIONS="${2:-$preset}"
        case "${3:-dark}" in
            light) export ADW_DEBUG_COLOR_SCHEME=prefer-light ;;
            *) export ADW_DEBUG_COLOR_SCHEME=prefer-dark ;;
        esac
        mkdir -p "$ROOT/build/linux"
        run bash -c "cargo build -p kukka-linux && docker/screenshot.sh /src/build/linux/$name.png"
        echo "build/linux/$name.png"
        ;;
    *)
        sed -n '2,13p' "$0"
        exit 2
        ;;
esac
