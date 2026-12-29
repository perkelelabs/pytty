#!/usr/bin/env bash
# Builds and tests the app for Garmin watches (apps/garmin, docs/garmin.md) in containers.
#
#   scripts/garmin.sh build <address> [watch]
#                              -> build/garmin/pytty-<watch>.prg, for the pytty at this address
#   scripts/garmin.sh test [watch]
#                              uses the app in the simulator with the pytty of build/headless
#                              (`just web build`) and a false agent; screenshots ->
#                              build/garmin/test/. It needs PYTTY_TEST_TYTTYY, a static tyttyy.
#   scripts/garmin.sh show [watch]
#                              the same without the test: http://127.0.0.1:6081/vnc.html
#   scripts/garmin.sh stop     ends what `show` or `test` started
#
# The key that signs the app is in ~/.local/share/pytty-garmin. A watch takes an update only with
# the same key.
set -euo pipefail

# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/ci/lib.sh"
IMAGE=pytty-garmin:dev
NAME=pytty-garmin
KEY="${XDG_DATA_HOME:-$HOME/.local/share}/pytty-garmin"
OUT="$ROOT/build/garmin"
command -v docker >/dev/null || docker() { podman "$@"; }

SECURITY_OPT=()
[[ -f /sys/fs/selinux/enforce ]] && SECURITY_OPT=(--security-opt label=disable)

run() {
    docker image inspect "$IMAGE" >/dev/null 2>&1 ||
        docker build -t "$IMAGE" -f "$ROOT/docker/garmin.Dockerfile" "$ROOT/docker"
    mkdir -p "$KEY" "$OUT/test"
    docker run --init ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} -v "$ROOT/apps/garmin:/app:ro" \
        -v "$KEY:/key" -v "$OUT:/out" "$@"
}

build() {
    run --rm "$IMAGE" bash /app/build.sh "$1" "$2" /out "${@:3}"
}

stop() {
    docker rm -f "$NAME-simulator" "$NAME-server" >/dev/null 2>&1 || true
}

show() {
    local watch=$1
    [[ -x "$ROOT/build/headless/bin/pytty-headless" ]] || die "run \`just web build\` first"
    [[ -n "${PYTTY_TEST_TYTTYY:-}" ]] || die "PYTTY_TEST_TYTTYY must name a static tyttyy"
    build "$watch" http://127.0.0.1:9090
    stop
    docker run -d --init --name "$NAME-server" ${SECURITY_OPT[@]+"${SECURITY_OPT[@]}"} \
        -p 127.0.0.1:6081:6080 -e PYTTY_TEST=read -v "$ROOT/build/headless:/pytty:ro" \
        -v "$ROOT/apps/web/test:/test:ro" -v "$PYTTY_TEST_TYTTYY:/usr/local/bin/tyttyy:ro" \
        ubuntu:26.04 bash /test/server.sh >/dev/null
    run -d --name "$NAME-simulator" --network "container:$NAME-server" "$IMAGE" \
        bash /app/test/screen.sh "$watch" >/dev/null
}

case "${1:-}" in
    build)
        [[ "${2:-}" == http* ]] || die "give the address of your pytty: https://<computer>.<tailnet>.ts.net"
        build "${3:-fenix847mm}" "$2" -r
        ;;
    test)
        show "${2:-fenix847mm}"
        trap stop EXIT
        docker exec "$NAME-simulator" bash /app/test/test.sh
        ;;
    show)
        show "${2:-fenix847mm}"
        echo "http://127.0.0.1:6081/vnc.html?autoconnect=1&resize=scale"
        ;;
    stop) stop ;;
    *) die "usage: scripts/garmin.sh build <address> [watch] | test [watch] | show [watch] | stop" ;;
esac
