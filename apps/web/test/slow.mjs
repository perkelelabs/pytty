// How long the page needs on a mobile network: `run.sh <browser> slow`. It stands in for
// `tailscale serve` (HTTP/2 with TLS) and lets each byte come late: 80 ms for a round trip and
// 1.5 MB in a second for all connections together.
import { execFileSync } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { readFileSync } from "node:fs";
import http from "node:http";
import http2 from "node:http2";
import net from "node:net";
import * as playwright from "playwright";

const TRIP = Number(process.env.TRIP ?? 80);
const RATE = Number(process.env.RATE ?? 1.5e6) / 1000;
const name = process.argv[2] ?? "chromium";
const sent = [];
/** The other name of the folder of the page, once there is a new version. */
let newer = "";
const other = (text) => text.replaceAll(/page-[0-9a-f]{16}/g, newer);
let folder = "";

execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "/tmp/key.pem", "-out", "/tmp/cert.pem",
  "-days", "2", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"], { stdio: "ignore" });
const secure = http2.createSecureServer({ key: readFileSync("/tmp/key.pem"), cert: readFileSync("/tmp/cert.pem"), allowHTTP1: true }, (request, answer) => {
  const headers = Object.fromEntries(Object.entries(request.headers).filter(([key]) => !key.startsWith(":")));
  headers.host = request.headers[":authority"] ?? request.headers.host;
  const renames = newer && ["/", "/files.json"].includes(request.url);
  if (renames) { delete headers["accept-encoding"]; delete headers["if-none-match"]; }
  const path = newer ? request.url.replace(newer, folder) : request.url;
  const ask = http.request({ port: 9090, path, method: request.method, headers }, (from) => {
    const { connection, ...rest } = from.headers;
    let size = 0;
    from.on("data", (data) => { size += data.length; });
    from.on("end", () => sent.push([request.url, size]));
    if (renames) {
      delete rest["content-length"];
      delete rest.etag;
      answer.writeHead(from.statusCode, rest);
      from.setEncoding("utf8");
      from.toArray().then((parts) => answer.end(other(parts.join(""))));
      return;
    }
    answer.writeHead(from.statusCode, rest);
    from.pipe(answer);
  });
  ask.on("error", () => answer.destroy());
  request.pipe(ask);
});
secure.on("upgrade", (request, socket) => {
  const back = net.connect(9090, "127.0.0.1");
  back.write(`GET ${request.url} HTTP/1.1\r\n${Object.entries(request.headers).map(([key, value]) => `${key}: ${value}`).join("\r\n")}\r\n\r\n`);
  back.pipe(socket).pipe(back);
  for (const each of [back, socket]) each.on("error", () => { back.destroy(); socket.destroy(); });
});
secure.listen(9444, "127.0.0.1");

/** Gives each piece on at its time, and in order: timers of close times can change places. */
function late(give) {
  const queue = [];
  let timer = null;
  const next = () => {
    while (queue.length && queue[0].at <= performance.now()) give(queue.shift().data);
    timer = queue.length ? setTimeout(next, Math.max(0, queue[0].at - performance.now())) : null;
  };
  return (at, data) => { queue.push({ at, data }); if (!timer) next(); };
}

let free = 0;
net.createServer((near) => {
  near.setNoDelay(true);
  const far = net.connect(9444, "127.0.0.1");
  far.setNoDelay(true);
  // The handshake of TCP is one round trip too.
  const start = performance.now() + TRIP;
  const up = late((data) => far.write(data));
  const down = late((data) => (data ? near.write(data) : near.destroy()));
  near.on("data", (data) => up(Math.max(start, performance.now()) + TRIP / 2, data));
  far.on("data", (data) => {
    // Pieces, so that small answers get between the parts of a large one.
    for (let at = 0; at < data.length; at += 16384) {
      const part = data.subarray(at, at + 16384);
      free = Math.max(free, performance.now()) + part.length / RATE;
      down(free + TRIP / 2, part);
    }
    if (free - performance.now() > 60) { far.pause(); setTimeout(() => far.resume(), 30); }
  });
  far.on("close", () => down(Math.max(free, performance.now()) + TRIP / 2, null));
  near.on("close", () => far.destroy());
  for (const each of [near, far]) each.on("error", () => { near.destroy(); far.destroy(); });
}).listen(9443, "127.0.0.1");

// Chromium keeps no files of a server whose certificate it does not trust.
const key = createHash("sha256").update(new X509Certificate(readFileSync("/tmp/cert.pem")).publicKey.export({ type: "spki", format: "der" })).digest("base64");
// A profile on the disk: WebKit forgets the files of a private window with its last page.
const context = await playwright[name].launchPersistentContext("/tmp/profile", {
  viewport: { width: 402, height: 874 }, deviceScaleFactor: 3, hasTouch: true, isMobile: true, ignoreHTTPSErrors: name !== "chromium",
  args: name === "chromium" ? [`--ignore-certificate-errors-spki-list=${key}`] : [],
});
// The times count from the start of the visit, so also what comes before the first byte.
await context.addInitScript(() => {
  window.times = {};
  const look = () => {
    const now = Math.round(performance.now());
    if (document.querySelector("#top")?.childElementCount) times.bar ??= now;
    const canvas = document.querySelector("#panes canvas");
    if (canvas && canvas.style.visibility === "") times.terminal ??= now;
    if (!times.terminal) requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
  window.steps = [];
  const step = (what) => steps.push(`  ${Math.round(performance.now())} ${what}`);
  const Real = WebSocket;
  window.WebSocket = class extends Real {
    constructor(...given) {
      super(...given);
      step("connects");
      this.addEventListener("open", () => step("connected"));
      this.addEventListener("message", ({ data }) => step(`gets ${typeof data === "string" ? `${data.slice(0, 40)} ${data.length}` : `a frame ${data.byteLength}`}`));
    }
    send(data) { step(`sends ${data.slice(0, 60)}`); super.send(data); }
  };
  const compile = WebAssembly.instantiateStreaming;
  WebAssembly.instantiateStreaming = async (...given) => { step("compiles"); const made = await compile(...given); step("compiled"); return made; };
});
for (let tries = 0; tries < 300; tries += 1) {
  if (await new Promise((done) => { http.get("http://127.0.0.1:9090/", (a) => { a.resume(); done(true); }).on("error", () => done(false)); })) break;
  await new Promise((done) => { setTimeout(done, 200); });
}
async function visit(what) {
  sent.length = 0;
  const page = await context.newPage();
  page.on("console", (line) => { if (line.type() === "error") console.log("console:", line.text()); });
  page.on("pageerror", (error) => console.log("error:", error.message));
  await page.goto("https://localhost:9443/", { waitUntil: "commit" });
  await page.waitForFunction(() => window.times?.terminal, null, { timeout: 15000 }).catch(async () => {
    console.log(`FAIL no terminal: ${JSON.stringify(await page.evaluate(() => [times, document.body.innerText]))}\n${sent.join("\n")}`);
    process.exit(1);
  });
  const times = await page.evaluate(() => times);
  const early = sent.reduce((sum, [, size]) => sum + size, 0);
  // All files are in the browser, and the server is quiet.
  while (!await page.evaluate(async () => !!await (await caches.open("page")).match("/"))) await page.waitForTimeout(200);
  await page.waitForTimeout(500);
  const all = sent.reduce((sum, [, size]) => sum + size, 0);
  console.log(`${name}, ${what}: bar ${times.bar} ms, terminal ${times.terminal} ms, ${sent.length} answers, ${Math.round(early / 1000)} kB until then, ${Math.round(all / 1000)} kB in all`);
  if (process.env.LIST) console.log((await page.evaluate(() => steps)).slice(0, 30).join("\n"));
  if (process.env.LIST) console.log(sent.map(([url, size]) => `  ${size} ${url}`).join("\n"));
  await page.close();
  return times;
}
const first = await visit("first visit");
const later = [await visit("second visit"), await visit("third visit")];

// A new version of the page comes by itself, at the visit after it.
const page = await context.newPage();
await page.goto("https://localhost:9443/");
const script = () => document.querySelector("script[type=module]").src;
[folder] = (await page.evaluate(script)).match(/page-[0-9a-f]{16}/);
await page.close();
newer = "page-ffffffffffffffff";
const after = await context.newPage();
await after.goto("https://localhost:9443/");
const before = (await after.evaluate(script)).includes(folder);
const renewed = await after.waitForFunction((name) => document.querySelector("script[type=module]").src.includes(name)
  && [...document.querySelectorAll("#panes canvas")].some((canvas) => canvas.style.visibility === ""), newer, { timeout: 15000 }).then(() => true, () => false);
// Another tab can load the last version at that moment.
const kept = await after.evaluate(async (name) => (await (await caches.open("page")).keys()).some((each) => each.url.includes(name)), folder);
if (!kept) console.log("FAIL the files of the last version are away at once");
console.log(before && renewed ? "ok the page renews itself" : `FAIL a new version: ${before} ${renewed}`);
await context.close();
const most = [Number(process.env.FIRST ?? 2000), Number(process.env.LATER ?? 700)];
const ok = before && renewed && kept && first.terminal < most[0] && later.every((times) => times.terminal < most[1]);
console.log(ok ? "fast enough" : `FAIL too slow: at most ${most[0]} ms and later ${most[1]} ms`);
process.exit(ok ? 0 : 1);
