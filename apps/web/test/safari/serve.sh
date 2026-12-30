#!/usr/bin/env bash
# On a machine with docker: the server of run.sh, for a browser that is elsewhere.
#   serve.sh start|stop [port]    http://127.0.0.1:<port> (18474) of this machine
# The page takes only connections of its own machine here, so a relay stands in the container.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
name=pytty-web-safari
port=${2:-18474}
for each in "$name-relay" "$name"; do docker rm -f "$each" >/dev/null 2>&1 || true; done
[[ ${1:-start} == start ]] || exit 0
security=()
[[ -f /sys/fs/selinux/enforce ]] && security=(--security-opt label=disable)
tyttyy=()
[[ -z "${PYTTY_TEST_TYTTYY:-}" ]] || tyttyy=(-v "$PYTTY_TEST_TYTTYY:/usr/local/bin/tyttyy:ro")
docker run -d --init --name "$name" --hostname box -e PYTTY_TEST_EXTRA="vim less" -p "127.0.0.1:$port:9190" \
    ${security[@]+"${security[@]}"} ${tyttyy[@]+"${tyttyy[@]}"} \
    -v "$PWD/build/headless:/pytty:ro" -v "$PWD/apps/web/test:/test:ro" \
    docker.io/library/ubuntu:26.04 bash /test/server.sh >/dev/null
docker run -d --init --name "$name-relay" --network "container:$name" mcr.microsoft.com/playwright:v1.63.0-noble node -e '
const net = require("net");
net.createServer((a) => {
  const b = net.connect(9090, "127.0.0.1");
  a.once("data", (data) => require("fs").appendFileSync("/tmp/requests", `${new Date().toISOString().slice(14, 23)} ${data.toString().split(" HTTP")[0]}\n`));
  a.pipe(b).pipe(a);
  for (const each of [a, b]) each.on("error", () => { a.destroy(); b.destroy(); });
}).listen(9190, "0.0.0.0");' >/dev/null
for _ in $(seq 300); do curl -sf "http://127.0.0.1:$port/" >/dev/null && exit; sleep 0.5; done
docker logs "$name" 2>&1 | tail -20
exit 1
