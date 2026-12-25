// Keeps the files of the page in the browser, for sw.js.

const own = new URL(import.meta.url).pathname;
const folder = (path) => path.split("/")[1];

/** Gets the files of the version that the server has. `true` when this page is another version. */
export async function update() {
  if (!globalThis.caches || !navigator.serviceWorker) return false;
  await navigator.serviceWorker.register("sw.js", { updateViaCache: "none" });
  const answer = await fetch("files.json", { cache: "no-cache" });
  if (!answer.ok) return false;
  const files = await answer.json();
  const cache = await caches.open("page");
  const old = new Map((await cache.keys()).map((request) => [new URL(request.url).pathname, request]));
  // One by one, so that the next visit goes on where this one ended.
  const missing = files.filter((file) => !old.has(file));
  await Promise.all(missing.map((file) => cache.add(file)));
  // After its files: it names them.
  if (missing.length || !old.has("/")) {
    await cache.add("/");
    // The files of the last version stay until a later visit: another tab can load them now.
    return !files.includes(own);
  }
  const folders = new Set(["", ...files.map(folder)]);
  for (const [path, request] of old) if (!folders.has(folder(path))) await cache.delete(request);
  return !files.includes(own);
}
