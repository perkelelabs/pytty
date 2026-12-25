// Keeps the page in the browser. A later visit shows it at once, also when the network is slow or
// away. A new version of the page is a new version of this file: the browser asks for it at each
// visit, and the page loads itself again when all new files are there (`keepPage` in main.js).

// `pytty-web-bindgen pack` writes the list.
const FILES = [];
const CACHE = FILES.find((file) => file.endsWith("/main.js")) ?? "none";
const folder = (path) => path.split("/")[1];
const isHashed = (path) => /^\/\w+-[0-9a-f]{16}\//.test(path);

async function install() {
  const cache = await caches.open(CACHE);
  const folders = new Set(FILES.map(folder));
  // What the last version has too does not come again.
  for (const name of await caches.keys()) {
    if (name === CACHE) continue;
    const old = await caches.open(name);
    for (const request of await old.keys()) {
      if (folders.has(folder(new URL(request.url).pathname))) await cache.put(request, await old.match(request));
    }
  }
  const there = new Set((await cache.keys()).map((request) => new URL(request.url).pathname));
  await cache.addAll(["/", ...FILES.filter((file) => !there.has(file))]);
  await skipWaiting();
}

async function activate() {
  for (const name of await caches.keys()) if (name !== CACHE) await caches.delete(name);
  await clients.claim();
}

async function answer(request, path) {
  const cache = await caches.open(CACHE);
  const kept = await cache.match(path, { ignoreVary: true });
  if (kept) return kept;
  const fresh = await fetch(request);
  if (fresh.ok && isHashed(path)) cache.put(path, fresh.clone());
  return fresh;
}

addEventListener("install", (event) => event.waitUntil(install()));
addEventListener("activate", (event) => event.waitUntil(activate()));
addEventListener("fetch", (event) => {
  const { pathname, origin } = new URL(event.request.url);
  if (event.request.method !== "GET" || origin !== location.origin) return;
  if (pathname === "/" || isHashed(pathname)) event.respondWith(answer(event.request, pathname));
});
