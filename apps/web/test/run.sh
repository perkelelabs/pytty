#!/usr/bin/env bash
# Checks the web page in a real browser, with the pytty of build/headless (`just web build`):
#   apps/web/test/run.sh [chromium|webkit]    screenshots -> build/web-test/<browser>/
#   apps/web/test/run.sh <browser> read       the conversations of false agents (agents.py); needs PYTTY_TEST_TYTTYY
#   apps/web/test/run.sh <browser> slow       how long a visit takes on a mobile network
# PYTTY_TEST_CLUSTER=1 turns on [cluster], which has no Tailscale there: the page tells why.
# PYTTY_TEST_TYTTYY is a static tyttyy: with it there are other machines too.
set -euo pipefail
cd "$(dirname "$0")/../../.."
browser=${1:-chromium}
test=${2:-page}
out_name=$browser
[[ $test == page ]] || out_name=$browser-$test
version=1.63.0
out=build/web-test/$out_name
rm -rf "$out"
mkdir -p "$out"
security=()
[[ -f /sys/fs/selinux/enforce ]] && security=(--security-opt label=disable)
tyttyy=()
[[ -z "${PYTTY_TEST_TYTTYY:-}" ]] || tyttyy=(-v "$PYTTY_TEST_TYTTYY:/usr/local/bin/tyttyy:ro")
server=pytty-web-test-$$
trap 'docker rm -f "$server" >/dev/null 2>&1 || true' EXIT
docker run -d --init --name "$server" -e PYTTY_TEST_CLUSTER -e "PYTTY_TEST=$test" --hostname box ${security[@]+"${security[@]}"} ${tyttyy[@]+"${tyttyy[@]}"} \
    -v "$PWD/build/headless:/pytty:ro" -v "$PWD/apps/web/test:/test:ro" \
    docker.io/library/ubuntu:26.04 bash /test/server.sh >/dev/null
status=0
docker run --rm --init --ipc host -e LIST --network "container:$server" ${security[@]+"${security[@]}"} \
    -v "$PWD/apps/web/test:/test:ro" -v "$PWD/$out:/out" -v pytty-web-test-npm:/npm \
    "mcr.microsoft.com/playwright:v$version-noble" bash -c "
        set -e
        [ -d /npm/node_modules/playwright ] || npm install --silent --prefix /npm playwright@$version
        cp /test/*.mjs /npm/ && cd /npm && node $test.mjs $browser" || status=$?
[[ $status == 0 ]] || docker logs "$server" 2>&1 | tail -30
exit $status
