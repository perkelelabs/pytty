// Shows the page from the files that the browser has (keep.js), so that it opens at once, also when
// the network is slow or away. It says nothing about versions, and so does not change with them:
// WebKit can stop for ever between two versions of a service worker.

const isHashed = (path) => /^\/\w+-[0-9a-f]{16}\//.test(path);

/** The first version of this file kept the page in a cache for each version, and showed it from there
 * for ever. Without these caches it only passes on. A failure is what makes its page load again. */
async function endFirstVersion() {
  let shown = false;
  for (const name of await caches.keys()) {
    if (name === "page") continue;
    shown ||= !!await (await caches.open(name)).match("/");
    await caches.delete(name);
  }
  if (shown) throw new Error("the first version of the page ends");
}

async function answer(request, path) {
  const cache = await caches.open("page");
  const kept = await cache.match(path, { ignoreVary: true });
  if (kept) return kept;
  const fresh = await fetch(request);
  if (fresh.ok && isHashed(path)) cache.put(path, fresh.clone());
  return fresh;
}

addEventListener("install", (event) => event.waitUntil(endFirstVersion()));
addEventListener("fetch", (event) => {
  const { request } = event;
  const { pathname, origin } = new URL(request.url);
  if (request.method !== "GET" || origin !== location.origin) return;
  if (isHashed(pathname) || (pathname === "/" && request.mode === "navigate")) event.respondWith(answer(request, pathname));
});
