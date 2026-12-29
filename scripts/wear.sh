#!/usr/bin/env bash
# Builds and tests the watch app (apps/wear, docs/wear.md) in containers.
#
#   scripts/wear.sh build           -> build/wear/pytty-wear.apk (debug)
#   scripts/wear.sh test [read|speech]
#                                   runs it in an emulator with the pytty of build/headless
#                                   (`just web build`); screenshots -> build/wear/test/. It needs
#                                   /dev/kvm. `read` has a false agent and needs PYTTY_TEST_TYTTYY,
#                                   a static tyttyy.
#   scripts/wear.sh shell           a shell in the build container
#
# PYTTY_WEAR_ABIS chooses the processors (default: all; `x86_64` is enough for the emulator).
# PYTTY_WEAR_CPUS limits the processors of the computer that the containers use.
set -euo pipefail

# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/ci/lib.sh"
IMAGE=pytty-wear:dev
command -v docker >/dev/null || docker() { podman "$@"; }

SECURITY_OPT=()
[[ -f /sys/fs/selinux/enforce ]] && SECURITY_OPT=(--security-opt label=disable)
LIMIT=()
[[ -z "${PYTTY_WEAR_CPUS:-}" ]] || LIMIT=(--cpus "$PYTTY_WEAR_CPUS")

image() {
    docker image inspect "$IMAGE" >/dev/null 2>&1 ||
        docker build -t "$IMAGE" -f "$ROOT/docker/wear.Dockerfile" "$ROOT/docker"
}

run() {
    docker run --rm --init ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} ${LIMIT[@]+"${LIMIT[@]}"} \
        -v "$ROOT:/src" -v pytty-wear-target:/target -v pytty-wear-gradle:/gradle \
        -v pytty-cargo-registry:/usr/local/cargo/registry -v pytty-wear-android:/root/.android \
        -e PYTTY_WEAR_ABIS "$@"
}

case "${1:-}" in
    build)
        image
        run "$IMAGE" apps/wear/build.sh build/wear ;;
    shell)
        image
        run -it "$IMAGE" bash ;;
    test)
        image
        test=${2:-page}
        [[ -e /dev/kvm ]] || die "the emulator needs /dev/kvm"
        [[ $test != read || -n "${PYTTY_TEST_TYTTYY:-}" ]] || die "read needs PYTTY_TEST_TYTTYY"
        tyttyy=()
        sound=()
        [[ $test != speech ]] || sound=(-v "${PYTTY_WEAR_SOUND:?a folder with sound.pcm and words.txt}:/sound:ro"
            -e PYTTY_WEAR_SOUND=/sound -e PYTTY_WEAR_LANGUAGE="${PYTTY_WEAR_LANGUAGE:-fi-FI}")
        [[ -z "${PYTTY_TEST_TYTTYY:-}" ]] || tyttyy=(-v "$PYTTY_TEST_TYTTYY:/usr/local/bin/tyttyy:ro")
        server=pytty-wear-test-$$
        trap 'docker rm -f "$server" >/dev/null 2>&1 || true' EXIT
        docker run -d --init --name "$server" -e "PYTTY_TEST=$test" --hostname box \
            ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} ${tyttyy[@]+"${tyttyy[@]}"} \
            -v "$ROOT/build/headless:/pytty:ro" -v "$ROOT/apps/web/test:/test:ro" \
            docker.io/library/ubuntu:26.04 bash /test/server.sh >/dev/null
        status=0
        run --network "container:$server" --device /dev/kvm --shm-size 2g ${sound[@]+"${sound[@]}"} "$IMAGE" \
            python3 apps/wear/test/run.py "$test" || status=$?
        [[ $status == 0 ]] || docker logs "$server" 2>&1 | tail -30
        exit "$status" ;;
    *) usage ;;
esac
