#!/usr/bin/env bash
# Linux build/test/screenshot inside Docker (fedora:44, GTK 4.22, libadwaita 1.9).
#
#   scripts/linux.sh build [cargo args]       cargo build -p pytty-linux -p pytty-ptyd
#   scripts/linux.sh test [cargo args]        cargo test --workspace (Linux) + desktop file check
#   scripts/linux.sh screenshot [name] [script] [light|dark]
#                                             headless run -> build/linux/<name>*.png
#                                             (COMPOSITOR=weston, sway, x11, mutter or gnome;
#                                             mutter and gnome run in the image
#                                             pytty-linux-gnome:dev)
#                                             presets: apps/linux/screenshots/*.steps (tour ...)
#   scripts/linux.sh test-as-user [cargo args] tests as a user that is not root (default: the
#                                             restore tests of pytty-core)
#   scripts/linux.sh cargo <args>             any cargo command
#   scripts/linux.sh web                      the files of the web page (docs/web.md) -> build/web/
#   scripts/linux.sh headless                 pytty without a window (docs/web.md) -> build/headless/
#   scripts/linux.sh shell                    interactive shell in the container
#   scripts/linux.sh package [rpm|deb|flatpak] .rpm (Fedora 44), .deb (Ubuntu 26.04), .flatpak
#                                             into build/linux/packages, install-tested
#   scripts/linux.sh flatpak-sources          regenerate the Flatpak's offline cargo/zig sources
#   scripts/linux.sh bench                    release build, performance phases (docs/performance.md)
#                                             -> build/linux/bench/<time>/results.txt
#
# The repo is bind-mounted at /src; cargo registry, target dir, zig cache and the built
# libghostty-vt (third_party/libghostty-vt-sys, shared by every target volume) live in named
# volumes (pytty-*) so rebuilds are incremental and nothing lands in the macOS bind mount.
# PYTTY_GTK_LIBS=<dir> runs the app of `screenshot` with the GTK, Pango and GLib libraries
# in <dir>, for example those of the Flatpak runtime (`just linux gtk-libs`).
# SSL_CERT_FILE=<PEM file> adds certificates, for example the CA of a TLS-inspecting
# proxy, to the trust store of the images and the package-test containers (docs/building.md).
set -euo pipefail

# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/ci/lib.sh"
IMAGE=pytty-linux:dev

# Builds docker/<Dockerfile> as <tag> (cached when unchanged). PYTTY_LINUX_PREBUILT=1 uses the
# images as they are: CI pulls them from GHCR instead (scripts/ci/linux.sh image).
build_image() {
    [[ -n "${PYTTY_LINUX_PREBUILT:-}" ]] || docker_build "$1" "$2"
}
image() {
    build_image linux.Dockerfile "$IMAGE"
    # Mutter and GNOME Shell bring GNOME's schemas, so they are in an image of their own.
    if [[ "${COMPOSITOR:-}" == mutter || "${COMPOSITOR:-}" == gnome ]]; then
        # Also with PYTTY_LINUX_PREBUILT: it is on top of the local tag, and no registry has it.
        docker_build linux-gnome.Dockerfile pytty-linux-gnome:dev
        IMAGE=pytty-linux-gnome:dev
    fi
}

# Image and target volume for `run`; the deb packaging run switches both. Every worktree
# mounts at /src, so two worktrees that build at the same time need a volume each:
# PYTTY_TARGET_VOLUME names it.
TARGET_VOLUME="${PYTTY_TARGET_VOLUME:-pytty-target}"
DEB_VOLUME="$TARGET_VOLUME-deb"
# The Flatpak build state and the Flatpak installation of `package flatpak`, for the same
# reason: PYTTY_FLATPAK_VOLUME and PYTTY_FLATPAK_SYSTEM_VOLUME name them.
FLATPAK_VOLUME="${PYTTY_FLATPAK_VOLUME:-pytty-flatpak}"
FLATPAK_SYSTEM_VOLUME="${PYTTY_FLATPAK_SYSTEM_VOLUME:-pytty-flatpak-system}"

# udmabuf + dma-heap let lavapipe export dmabufs (GdkDmabufTexture path). Present in the
# colima VM; set PYTTY_NO_DMABUF=1 on hosts without them.
DEVICES=()
[[ -z "${PYTTY_GTK_LIBS:-}" ]] || DEVICES=(-v "$PYTTY_GTK_LIBS:/gtk-libs:ro" -e PYTTY_GTK_LIBS=/gtk-libs)
[[ -n "${PYTTY_NO_DMABUF:-}" ]] || DEVICES+=(--device /dev/udmabuf --device /dev/dma_heap/system)
# PYTTY_GPU=1 gives the container the GPU of the host (its render node) instead of lavapipe.
[[ -z "${PYTTY_GPU:-}" ]] || DEVICES+=(--device /dev/dri)

# On Fedora SELinux hosts, allow containers to read /src and cache volumes without relabeling.
SECURITY_OPT=()
[[ -f /sys/fs/selinux/enforce ]] && SECURITY_OPT=(--security-opt label=disable)

run() {
    local tty=()
    [[ -t 0 && -t 1 ]] && tty=(-it)
    # No core dumps: a crash would write a multi-hundred-MB `core` into the bind-mounted repo.
    # XDG_CURRENT_DESKTOP comes from PYTTY_DESKTOP (GNOME: the app sees a GNOME session),
    # never from the host's desktop.
    # A fixed host name: the machines list of the sidebar shows it.
    docker run --rm --hostname pytty-test --ulimit core=0 ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} ${tty[@]+"${tty[@]}"} ${DEVICES[@]+"${DEVICES[@]}"} \
        -v "$ROOT":/src \
        -v pytty-cargo-registry:/usr/local/cargo/registry \
        -v pytty-cargo-git:/usr/local/cargo/git \
        -v "$TARGET_VOLUME":/target \
        -v pytty-zig-cache:/root/.cache/zig \
        -v pytty-ghostty-cache:/root/.cache/pytty \
        -e CARGO_TERM_COLOR=always -e CARGO_INCREMENTAL -e PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE:-}" \
        -e PYTTY_DEBUG_SCRIPT -e PYTTY_DEBUG_SCRIPT2 -e PYTTY_RELAUNCHES -e PYTTY_MONITORS -e PYTTY_GNOME_EXTENSION -e PYTTY_GNOME_EXTENSION_FROM -e PYTTY_GNOME_EXTENSION_VERSION -e PYTTY_LOG -e PYTTY_RENDER -e PYTTY_GPU -e PYTTY_BLESS -e PYTTY_TYTTYY -e PYTTY_UPDATE_GOLDENS -e ADW_DEBUG_COLOR_SCHEME -e GTK_A11Y -e COMPOSITOR -e BENCH_PHASES -e BENCH_KEEPER -e PYTTY_SCALE -e PYTTY_LAYOUT -e G_MESSAGES_DEBUG -e GSK_RENDERER -e GDK_DEBUG -e WAYLAND_DEBUG -e MALLOC_ARENA_MAX -e LP_NUM_THREADS \
        -e XDG_CURRENT_DESKTOP="${PYTTY_DESKTOP:-}" \
        -w /src "$IMAGE" "$@"
}

# Everything runs from main(), called on the last line together with `exit`: bash then parses
# the whole file before running anything, so editing this script while it runs (a long cargo
# build) cannot make bash read half-edited lines ("t: command not found").
main() {
cmd="${1:-build}"
shift || true
image
case "$cmd" in
    # With the pty daemon, which the app finds next to itself (`[restore] processes`).
    build) run cargo build -p pytty-linux -p pytty-ptyd "$@" ;;
    test) run bash -c 'cargo test --workspace "$@" && desktop-file-validate apps/linux/data/*.desktop' _ "$@" ;;
    cargo) run cargo "$@" ;;
    web) run apps/web/build.sh build/web ;;
    headless)
        run apps/web/build.sh build/headless/share/pytty/web
        # On the oldest system that it is for, so that its libraries are there.
        build_image linux-deb.Dockerfile pytty-linux-deb:dev
        IMAGE=pytty-linux-deb:dev TARGET_VOLUME="$DEB_VOLUME" run docker/headless.sh
        ;;
    test-as-user)
        # Tests run as a non-root user: built as root, run as a user of their own; only
        # test executables, never a binary that they need. By default the restore tests
        # of pytty-core.
        [[ $# -gt 0 ]] || set -- -p pytty-core --test restore
        run bash -c 'set -euo pipefail
            id pytty-test >/dev/null 2>&1 || useradd -m pytty-test
            cargo test --no-run --message-format=json "$@" \
                | sed -n "/\"profile\":{[^}]*\"test\":true/s/.*\"executable\":\"\([^\"]*\)\".*/\1/p" \
                | while read -r test; do
                    runuser -u pytty-test -- env HOME=/home/pytty-test "$test" --show-output </dev/null
                done' _ "$@" ;;
    shell) run bash ;;
    flatpak-sources) run docker/flatpak-sources.sh ;;
    package)
        # Native packages into build/linux/packages, then install each into a clean
        # container and screenshot the installed app (PYTTY_NO_PACKAGE_TEST=1 skips that).
        # PYTTY_NO_FLATPAK_LINT=1 skips the flatpak-builder-lint runs of the Flatpak build.
        # Only a package needs a version: other runs show `dev`, and a commit builds nothing again.
        export PYTTY_GIT_DESCRIBE="${PYTTY_GIT_DESCRIBE-$(git_describe)}"
        for kind in ${1:-rpm deb}; do
            case "$kind" in
                rpm)
                    run apps/web/build.sh build/web
                    run docker/package.sh rpm
                    ;;
                deb)
                    build_image linux-deb.Dockerfile pytty-linux-deb:dev
                    # The page too: the CI has only this image when it makes the .deb.
                    IMAGE=pytty-linux-deb:dev TARGET_VOLUME="$DEB_VOLUME" run apps/web/build.sh build/web
                    IMAGE=pytty-linux-deb:dev TARGET_VOLUME="$DEB_VOLUME" run docker/package.sh deb
                    ;;
                flatpak)
                    # Offline sources follow Cargo.lock, which changes often: refresh first.
                    run docker/flatpak-sources.sh
                    docker run --rm --ulimit core=0 --privileged ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} -v "$ROOT":/src -v "$FLATPAK_VOLUME":/flatpak \
                        -v "$FLATPAK_SYSTEM_VOLUME":/var/lib/flatpak -e PYTTY_GIT_DESCRIBE -e PYTTY_NO_FLATPAK_LINT \
                        -w /src "$IMAGE" docker/flatpak-build.sh
                    if [[ -z "${PYTTY_NO_PACKAGE_TEST:-}" ]]; then
                        docker run --rm --ulimit core=0 --privileged ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} ${DEVICES[@]+"${DEVICES[@]}"} \
                            -v "$ROOT":/src -v "$FLATPAK_SYSTEM_VOLUME":/var/lib/flatpak \
                            -w /src "$IMAGE" docker/flatpak-test.sh
                    fi
                    continue
                    ;;
                *) echo "package: rpm, deb or flatpak" >&2; exit 2 ;;
            esac
            if [[ -z "${PYTTY_NO_PACKAGE_TEST:-}" ]]; then
                local base=docker.io/library/fedora:44
                [[ "$kind" == deb ]] && base=docker.io/library/ubuntu:26.04
                base="$(base_image "$base")"
                docker run --rm --ulimit core=0 ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} ${DEVICES[@]+"${DEVICES[@]}"} \
                    -v "$ROOT":/src -w /src "$base" bash docker/package-test.sh "$kind"
            fi
        done
        (shopt -s nullglob; cd "$ROOT" && ls build/linux/packages/ build/linux/package-*.png)
        ;;
    screenshot)
        name="${1:-window}"
        # Presets (apps/linux/screenshots/<name>.steps) keep the standard checks reproducible;
        # an explicit script (steps separated by newlines) overrides. Steps: ui/debug.rs.
        preset="$ROOT/apps/linux/screenshots/$name.steps"
        if [[ -n "${2:-}" ]]; then
            export PYTTY_DEBUG_SCRIPT="$2"
        elif [[ -f "$preset" ]]; then
            PYTTY_DEBUG_SCRIPT="$(cat "$preset")"
            export PYTTY_DEBUG_SCRIPT
        else
            export PYTTY_DEBUG_SCRIPT=""
        fi
        # `<name>.steps2`: a second launch in the same container (session restore). Its line
        # `# relaunches: <n>` runs it n times (PYTTY_RELAUNCHES wins).
        if [[ -f "${preset}2" ]]; then
            PYTTY_DEBUG_SCRIPT2="$(cat "${preset}2")"
            export PYTTY_DEBUG_SCRIPT2
            relaunches="$(sed -n 's/^# relaunches: *\([0-9]*\)$/\1/p' "${preset}2")"
            export PYTTY_RELAUNCHES="${PYTTY_RELAUNCHES:-${relaunches:-1}}"
        fi
        case "${3:-dark}" in
            light) export ADW_DEBUG_COLOR_SCHEME=prefer-light ;;
            *) export ADW_DEBUG_COLOR_SCHEME=prefer-dark ;;
        esac
        mkdir -p "$ROOT/build/linux"
        rm -f "$ROOT/build/linux/$name.png" "$ROOT/build/linux/$name"-*.png
        run bash -c "cargo build -p pytty-linux -p pytty-ptyd && docker/screenshot.sh /src/build/linux/$name.png"
        (shopt -s nullglob; cd "$ROOT" && ls build/linux/"$name".png build/linux/"$name"-*.png)
        ;;
    bench)
        # BENCH_PHASES=AD runs a subset; the 100 MB input is generated once into the target volume.
        out="build/linux/bench/$(date +%Y%m%d-%H%M%S)"
        run bash -c "cargo build --release -p pytty-linux -p pytty-ptyd && docker/bench.sh /src/$out"
        ;;
    *)
        sed -n '2,19p' "$0"
        exit 2
        ;;
esac
}

main "$@"; exit
