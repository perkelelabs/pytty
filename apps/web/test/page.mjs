// The page in a browser: a phone, and a computer at the same time.
import playwright from "playwright";

const name = process.argv[2] ?? "chromium";
const url = "http://127.0.0.1:9090/";
let failed = 0;
const browser = await playwright[name].launch(name === "chromium"
  ? { args: ["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"] } : {});

for (let tries = 0; ; tries += 1) {
  try { await fetch(url); break; } catch (error) {
    if (tries > 600) throw error;
    await new Promise((done) => { setTimeout(done, 200); });
  }
}

async function open(options) {
  const context = await browser.newContext(options);
  // A module of the page: its folder has a hash in the name.
  await context.addInitScript(() => { window.use = (name) => import(new URL(name, document.querySelector("script[type=module]").src)); });
  const page = await context.newPage();
  page.on("pageerror", (error) => { console.log(`FAIL page error: ${error.message}`); failed += 1; });
  page.on("console", (line) => { if (line.type() === "error") console.log("console:", line.text()); });
  await page.goto(url);
  await page.waitForFunction(async () => {
    const { S } = await use("main.js");
    return S.layout?.panes.length > 0;
  });
  await page.waitForTimeout(1200);
  return page;
}

/** The state of the server on the page. */
const state = async (page, read) => {
  const S = await page.evaluate(async () => JSON.parse(JSON.stringify((await use("main.js")).S)));
  return new Function("S", `return ${read}`)(S);
};

async function check(what, test) {
  const start = Date.now();
  let error;
  while (Date.now() - start < 8000) {
    try {
      if (await test()) { console.log(`ok   ${what}`); return true; }
      error = null;
    } catch (caught) { error = caught; }
    await new Promise((done) => { setTimeout(done, 100); });
  }
  console.log(`FAIL ${what}${error ? `: ${error.message}` : ""}`);
  failed += 1;
  return false;
}

const shots = {};
async function shot(page, title) {
  await page.waitForTimeout(500);
  await page.screenshot({ path: `/out/${title}.png` });
  shots[title] = true;
}

/** The text of the screen, by the way of the user: Select All and Copy. */
async function text(page) {
  return page.evaluate(async () => {
    const { get } = await use("link.js");
    const { S } = await use("main.js");
    return get("text", { pane: S.focus });
  });
}

const phoneOptions = {
  viewport: { width: 402, height: 874 }, deviceScaleFactor: 3, hasTouch: true, isMobile: true, colorScheme: "dark",
};

async function type(page, line) {
  await page.locator("#text").fill(line);
  await page.locator("#hand .send").tap();
}

async function swipe(page, dx) {
  await page.evaluate(async (dx) => {
    const strip = document.querySelector("#panes");
    const box = strip.querySelector("canvas");
    const wait = (time) => new Promise((done) => { setTimeout(done, time); });
    const event = (type, x) => box.dispatchEvent(new PointerEvent(type, {
      pointerId: 5, pointerType: "touch", isPrimary: true, bubbles: true, clientX: x, clientY: 300,
    }));
    strip.setPointerCapture = () => {};
    const from = dx < 0 ? 340 : 60;
    event("pointerdown", from);
    for (let i = 1; i <= 10; i += 1) { event("pointermove", from + (dx * i) / 10); await wait(12); }
    event("pointerup", from + dx);
  }, dx);
}

const phone = await open(phoneOptions);
await check("the page has the look of a phone", () => phone.evaluate(() => document.body.classList.contains("hand")));
await type(phone, "echo from-the-$((40+2))-phone");
await check("a command runs", async () => (await text(phone)).includes("from-the-42-phone"));
await shot(phone, "phone-shell-dark");

await type(phone, "for i in $(seq 1 3000); do echo \"line $i of a long output with some words\"; done");
await check("long output arrives", async () => (await text(phone)).includes("line 3000 of"));
await shot(phone, "phone-long-output");
await phone.evaluate(async () => {
  const { send } = await use("link.js");
  const { S } = await use("main.js");
  send("scroll", { pane: S.focus, lines: -200 });
});
await check("it scrolls back", async () => (await text(phone)).includes("line 2800 of"));
await shot(phone, "phone-scrolled-back");
const thumb = await phone.locator(".thumb").boundingBox();
await phone.evaluate(async (y) => {
  const thumb = document.querySelector(".thumb");
  thumb.setPointerCapture = () => {};
  const event = (type, clientY) => thumb.dispatchEvent(new PointerEvent(type, { pointerId: 6, bubbles: true, clientY }));
  event("pointerdown", y);
  event("pointermove", 0);
  event("pointerup", 0);
}, thumb.y + 10);
await check("the thumb goes to the start", async () => (await text(phone)).includes("line 1 of"));
await phone.getByRole("button", { name: "To the End" }).tap();
await check("a button goes to the end", async () => (await text(phone)).includes("line 3000 of") && await phone.locator(".thumb").count() === 0);
await type(phone, "clear; sleep 100");
await phone.waitForTimeout(500);
await phone.getByRole("button", { name: "Control C" }).tap();
await type(phone, "echo key-row-$?");
await check("the key row sends Control C", async () => (await text(phone)).includes("key-row-130"));

// Paste. The clipboard is a stand-in: WebKit gives a test no permission for the real one, and
// apps/web/test/safari has the one of iOS.
const clipboard = (page, items) => page.evaluate((items) => {
  const read = () => {
    // As Safari: only in the call of the tap itself.
    if (!items || !window.event?.isTrusted) return Promise.reject(new DOMException("no", "NotAllowedError"));
    return Promise.resolve(items.map((item) => ({
      types: Object.keys(item),
      getType: async (type) => new Blob([type.startsWith("image/") ? Uint8Array.from(atob(item[type]), (c) => c.charCodeAt(0)) : item[type]], { type }),
    })));
  };
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { read, writeText: async () => {} } });
}, items);
const pasteKey = (page) => page.locator("#keys").getByRole("button", { name: "Paste" }).tap();
const dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
async function pastes(page, where) {
  await clipboard(page, [{ "text/plain": `echo one-line-${where}` }]);
  await pasteKey(page);
  await check(`paste: one line, ${where}`, async () => (await text(page)).includes(`echo one-line-${where}`));
  await page.getByRole("button", { name: "Enter" }).tap();
  await clipboard(page, [{ "text/plain": `echo two-${where}\necho lines-${where}\n` }]);
  await pasteKey(page);
  await check(`paste: several lines wait in the shell, ${where}`, async () => (await text(page)).includes(`echo lines-${where}`));
  await page.getByRole("button", { name: "Control C" }).tap();
  // A program that does not know a paste gets the question first.
  await type(page, "clear; cat");
  await page.waitForTimeout(700);
  await pasteKey(page);
  await page.locator("dialog").getByRole("button", { name: "Paste" }).tap();
  await check(`paste: several lines, ${where}`, async () => (await text(page)).includes(`echo lines-${where}`));
  await page.getByRole("button", { name: "Control C" }).tap();
  await clipboard(page, [{ "text/uri-list": `https://example.com/${where}` }]);
  await pasteKey(page);
  await check(`paste: a link, ${where}`, async () => (await text(page)).includes(`https://example.com/${where}`));
  await page.getByRole("button", { name: "Control C" }).tap();
  await clipboard(page, [{ "image/png": dot }]);
  await pasteKey(page);
  await check(`paste: an image, ${where}`, async () => /image[^ ]*\.png/.test((await text(page)).replaceAll("\n", "")));
  await page.getByRole("button", { name: "Control C" }).tap();
}
await pastes(phone, "here");
await clipboard(phone, null);
await pasteKey(phone);
await check("a refused paste says what to do", async () => (await phone.locator(".toast").last().textContent()).includes("small Paste"));
await shot(phone, "phone-paste-refused");
await clipboard(phone, []);
await pasteKey(phone);
await check("an empty clipboard says so", async () => (await phone.locator(".toast").last().textContent()).includes("no text and no image"));
await clipboard(phone, [{ "text/plain": "echo by-long-press" }]);
await phone.evaluate(async () => {
  const strip = document.querySelector("#panes");
  strip.setPointerCapture = () => {};
  const event = (type) => strip.querySelector("canvas").dispatchEvent(new PointerEvent(type, {
    pointerId: 7, pointerType: "touch", isPrimary: true, bubbles: true, clientX: 200, clientY: 700,
  }));
  event("pointerdown");
  await new Promise((done) => { setTimeout(done, 700); });
  event("pointerup");
});
await phone.locator(".bubble").getByRole("button", { name: "Paste" }).waitFor();
await shot(phone, "phone-long-press");
await phone.locator(".bubble").getByRole("button", { name: "Paste" }).tap();
await check("a long press offers Paste", async () => (await text(phone)).includes("echo by-long-press"));
await check("and the buttons go", async () => await phone.locator(".bubble").count() === 0);
await phone.locator("#text").evaluate((field, dot) => {
  const data = new DataTransfer();
  data.items.add(new File([Uint8Array.from(atob(dot), (c) => c.charCodeAt(0))], "shot.png", { type: "image/png" }));
  const event = new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data });
  // WebKit takes no data in the constructor.
  if (!event.clipboardData?.files.length) Object.defineProperty(event, "clipboardData", { value: data });
  field.dispatchEvent(event);
}, dot);
await check("the paste of the keyboard sends an image", async () => (await text(phone)).replaceAll("\n", "").includes("shot.png"));
await phone.getByRole("button", { name: "Control C" }).tap();

// Backspace: in the empty field it is for the terminal, else for the draft.
await clipboard(phone, [{ "text/plain": "echo abcdef" }]);
await pasteKey(phone);
await check("the line to delete is there", async () => /echo abcdef\s*$/.test(await text(phone)));
await phone.locator("#text").focus();
for (let i = 0; i < 3; i += 1) await phone.keyboard.press("Backspace");
await check("Backspace in the empty field deletes in the terminal", async () => /echo abc\s*$/.test(await text(phone)));
await phone.keyboard.type("xyz");
for (let i = 0; i < 5; i += 1) await phone.keyboard.press("Backspace");
await phone.waitForTimeout(800);
await check("a draft goes first, and the terminal stays", async () => /echo abc\s*$/.test(await text(phone)));
await phone.keyboard.press("Backspace");
await check("the next Backspace is for the terminal", async () => /echo ab\s*$/.test(await text(phone)));
const erase = await phone.locator("#keys").getByRole("button", { name: "Backspace" }).boundingBox();
await phone.evaluate(async ({ x, y }) => {
  const button = document.elementFromPoint(x, y);
  button.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 8, bubbles: true }));
  await new Promise((done) => { setTimeout(done, 1500); });
  button.dispatchEvent(new PointerEvent("pointerup", { pointerId: 8, bubbles: true }));
}, { x: erase.x + 5, y: erase.y + 5 });
await check("the Backspace of the key row repeats", async () => /\$\s*$/.test(await text(phone)));
// A program with the whole screen gets the keys at once.
await type(phone, "printf '\\033[?1049h'; read -rsn1 key; printf '\\033[?1049l'; echo key-is-$key");
await check("a full screen", async () => await state(phone, "S.layout.panes.find((p) => p.id === S.focus).full"));
await phone.locator("#text").focus();
await phone.keyboard.type("q");
await check("the key goes to the program at once", async () => (await text(phone)).includes("key-is-q"));
await check("and the field is empty", async () => await phone.locator("#hint").isVisible());
await type(phone, "echo ääkköset-€");
await check("no other characters come with a line", async () => (await text(phone)).includes("\nääkköset-€"));

const first = await state(phone, "S.focus");
await phone.getByRole("button", { name: "New Terminal" }).tap();
await check("a new terminal has the focus", async () => await state(phone, "S.focus") !== first);
const second = await state(phone, "S.focus");
await type(phone, "echo the second");
await check("the second terminal works", async () => (await text(phone)).includes("the second"));
await pastes(phone, "next-tab");
await swipe(phone, 260);
await check("a swipe goes to the first terminal", async () => await state(phone, "S.focus") === first);
await shot(phone, "phone-after-swipe");
await swipe(phone, -260);
await check("a swipe goes back", async () => await state(phone, "S.focus") === second);
// The finger moves the row; what it does is seen before it leaves.
const drag = (page, points, done = true) => page.evaluate(async ({ points, done }) => {
  const strip = document.querySelector("#panes");
  strip.setPointerCapture = () => {};
  const event = (type, x) => strip.querySelector("canvas").dispatchEvent(new PointerEvent(type, {
    pointerId: 9, pointerType: "touch", isPrimary: true, bubbles: true, clientX: x, clientY: 300,
  }));
  const [first, ...rest] = points;
  if (first !== null) event("pointerdown", first);
  for (const x of rest) { event("pointermove", x); await new Promise((next) => { setTimeout(next, 30); }); }
  if (done) event("pointerup", points.at(-1));
}, { points, done });
const offset = (page) => page.evaluate(() => new DOMMatrix(getComputedStyle(document.querySelector("#panes")).transform).e);
await phone.waitForTimeout(600);
await check("the row rests", async () => await offset(phone) === 0);
await drag(phone, [60, 80, 100, 140, 180, 220, 260, 280], false);
await check("the row follows the finger", async () => Math.abs(await offset(phone) - 200) < 3);
await check("the pane beside it has its text", async () => phone.evaluate((pane) => {
  const box = document.querySelector(`.pane[data-pane="${pane}"]`).getBoundingClientRect();
  return box.right > 150 && box.left < 0 && document.querySelector(`.pane[data-pane="${pane}"] canvas`).style.visibility === "";
}, first));
await shot(phone, "phone-half-swipe");
await drag(phone, [null, 200, 150, 130], false);
await phone.waitForTimeout(120);
await phone.evaluate(() => document.querySelector("#panes canvas").dispatchEvent(new PointerEvent("pointerup", {
  pointerId: 9, pointerType: "touch", isPrimary: true, bubbles: true, clientX: 130, clientY: 300 })));
await check("a short slow one goes back", async () => await offset(phone) === 0);
await check("and changes nothing", async () => await state(phone, "S.focus") === second);
await drag(phone, [340, 300, 240, 160, 80], false);
await check("at the end of the row it resists", async () => { const x = await offset(phone); return x < -20 && x > -110; });
await phone.evaluate(() => document.querySelector("#panes canvas").dispatchEvent(new PointerEvent("pointerup", {
  pointerId: 9, pointerType: "touch", isPrimary: true, bubbles: true, clientX: 80, clientY: 300 })));
await check("and comes back", async () => await offset(phone) === 0);
await phone.getByRole("button", { name: "New Terminal" }).tap();
await check("a third terminal", async () => await state(phone, "S.row.length") === 3);
const third = await state(phone, "S.focus");
await phone.waitForTimeout(600);
await swipe(phone, 260);
await swipe(phone, 260);
await check("two quick swipes go two panes", async () => await state(phone, "S.focus") === first && await offset(phone) === 0);
await swipe(phone, -260);
await swipe(phone, -260);
await check("and two back", async () => await state(phone, "S.focus") === third && await offset(phone) === 0);
await phone.evaluate(async () => { (await use("main.js")).run("close_tab"); });
await phone.waitForTimeout(500);
if (await phone.locator("dialog").count()) await phone.locator("dialog button").last().tap();
await check("the third is closed", async () => await state(phone, "S.row.length") === 2);
await phone.evaluate(async (pane) => { (await use("main.js")).go(pane); }, second);
await check("back at the second", async () => await state(phone, "S.focus") === second);

// A computer at the same time: its own tab and its own size.
const desk = await open({ viewport: { width: 1280, height: 800 }, colorScheme: "dark" });
await check("the desktop shows a terminal", async () => await state(desk, "S.tabs.length") >= 2);
await desk.evaluate(async (pane) => { (await use("main.js")).go(pane); }, first);
await check("the desktop goes to the first terminal", async () => await state(desk, "S.focus") === first);
await desk.waitForTimeout(500);
await check("the phone stays at the second", async () => await state(phone, "S.focus") === second);
await desk.locator("#panes").click();
await desk.keyboard.type("echo typed on the desktop\n");
await check("the desktop types", async () => (await text(desk)).includes("typed on the desktop"));
await shot(desk, "desktop-dark");
await desk.getByRole("button", { name: "Main Menu" }).click();
await shot(desk, "desktop-menu");
await desk.keyboard.press("Escape");

// The same terminal on both: it has the size of the one that was used last.
await phone.evaluate(async (pane) => { (await use("main.js")).go(pane); }, first);
await type(phone, "echo small");
await check("the phone gives the terminal its size", async () => (await state(phone, "S.layout.panes.find((p) => p.id === S.focus).grid[0]")) < 60);
await desk.locator("#panes").click();
await desk.keyboard.type("echo large\n");
await check("the desktop gives it another one", async () => (await state(desk, "S.layout.panes.find((p) => p.id === S.focus).grid[0]")) > 80);
await shot(phone, "phone-terminal-of-the-desktop");

// Splits on the desktop.
await desk.evaluate(async () => { (await use("main.js")).run("split:right"); });
await check("the split has two panes", async () => await state(desk, "S.layout.panes.length") === 2);
await desk.keyboard.type("echo right side\n");
await shot(desk, "desktop-split");

// The + of the spaces heading on the desktop.
await desk.locator("#sidebar").getByRole("button", { name: "New Space" }).click();
await check("the + of the sidebar makes a space", async () => await state(desk, "S.spaces.length") === 2);
await shot(desk, "desktop-new-space");
await desk.evaluate(async () => { (await use("main.js")).run("close_space"); });
await check("the space closes again", async () => await state(desk, "S.spaces.length") === 1);

// Spaces and the drawer.
await phone.getByRole("button", { name: "Machines, spaces and agents" }).tap();
await shot(phone, "phone-drawer");
await phone.getByRole("button", { name: "+ new" }).tap();
await check("a new space", async () => await state(phone, "S.spaces.length") === 2);
await phone.evaluate(async () => { (await use("main.js")).closeDrawer(); });

// An agent.
await phone.getByRole("button", { name: "New Agent" }).tap();
await check("the agent runs", async () => await state(phone, "S.layout.panes.find((p) => p.id === S.focus)?.agent") === "claude");
await check("conversation mode hides the terminal key row", async () => await phone.locator("#keys").isHidden());
await check("conversation mode prompts for a message", async () => (await phone.locator("#hint").textContent()) === "Message to Claude");
await phone.locator("#top").getByRole("button", { name: "Show the Terminal" }).tap();
await check("terminal mode shows the terminal key row", async () => await phone.locator("#keys").isVisible());
await check("terminal mode has terminal keys only", async () =>
  await phone.locator("#keys").getByRole("button", { name: "Control C" }).isVisible()
  && await phone.locator("#keys").getByRole("button", { name: "Tab" }).isVisible()
  && await phone.getByRole("button", { name: /Previous [Mm]essage/ }).count() === 0);
await check("terminal mode uses the command hint", async () => (await phone.locator("#hint").textContent()) === "Command");
await check("Ctrl+V with an agent is the paste of the browser", async () => phone.evaluate(() => {
  const event = new KeyboardEvent("keydown", { key: "v", code: "KeyV", ctrlKey: true, bubbles: true, cancelable: true });
  document.querySelector("#input").dispatchEvent(event);
  return !event.defaultPrevented;
}));
await shot(phone, "phone-agent");
await type(phone, "Thank you, and the beans?");
await check("the agent answers", async () => (await text(phone)).includes("60. Water"));
await type(phone, "And the peas?");
await phone.waitForTimeout(800);
await check("it answers again", async () => (await text(phone)).includes("60. Water"));
await shot(phone, "phone-agent-answer");
// The field is the same for an agent with the whole screen: nothing goes to the program before Send.
await type(phone, "whole screen");
await check("the agent has the whole screen", async () => await state(phone, "S.layout.panes.find((p) => p.id === S.focus).full"));
await phone.locator("#text").focus();
await phone.keyboard.type("not sent yet");
await check("a message waits in the field", async () => (await phone.locator("#text").inputValue()).replaceAll("\u200b", "") === "not sent yet");
await check("and is not in the program", async () => !(await text(phone)).includes("not sent yet"));
await phone.locator("#text").fill("");
// The keyboard of a phone puts the text back after Send.
const fieldText = async () => (await phone.locator("#text").inputValue()).replaceAll("\u200b", "");
const putBack = (line, tells) => phone.locator("#text").evaluate((field, [line, tells]) => {
  field.value += line;
  if (tells) field.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertReplacementText", data: line }));
}, [line, tells]);
for (const tells of [true, false]) {
  // Another text each time: the same one at once would count as put back.
  const line = `Only one time, ${tells}`;
  await type(phone, line);
  await putBack(line, tells);
  await check(`a sent message does not stay in the field (${tells ? "with" : "without"} an event)`, async () => await fieldText() === "");
}
await type(phone, "yes");
await phone.locator("#text").focus();
await phone.keyboard.type("yes");
await phone.waitForTimeout(1200);
await check("the same word can be typed again", async () => await fieldText() === "yes");
await phone.locator("#text").fill("");
// Without tyttyy there is no log of the agent: its text shows then.
await phone.getByRole("button", { name: "Show the Conversation" }).tap();
await check("the text of a terminal without a log", async () => (await phone.locator(".read .screen").textContent()).includes("60. Water"));
await check("the fallback banner offers Show the Terminal", async () => await phone.locator(".read .note-action").isVisible());
await phone.locator(".read .note-action").tap();
await phone.emulateMedia({ colorScheme: "light" });
await type(phone, "In light colours?");
await shot(phone, "phone-agent-light");
await phone.getByRole("button", { name: "Main Menu" }).tap();
await shot(phone, "phone-menu-light");
await phone.keyboard.press("Escape");
await phone.evaluate(() => document.querySelector(".menu, #menu")?.remove?.());

// The keyboard of the phone takes the lower part of the page.
await phone.setViewportSize({ width: 402, height: 500 });
await phone.locator("#text").fill("a line that is so long that it needs more than one row on the phone, and one more");
await shot(phone, "phone-keyboard");
await phone.locator("#text").fill("");
await phone.setViewportSize({ width: 402, height: 874 });
await phone.setViewportSize({ width: 874, height: 402 });
await shot(phone, "phone-landscape");
await phone.setViewportSize({ width: 402, height: 874 });

// Sleep: the connection goes, and the page comes back to its pane.
const before = await state(phone, "S.focus");
await phone.context().setOffline(true);
await phone.evaluate(async () => {
  Object.defineProperty(document, "hidden", { value: true, configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
});
await phone.waitForTimeout(1500);
await phone.context().setOffline(false);
await phone.evaluate(async () => {
  Object.defineProperty(document, "hidden", { value: false, configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
});
await check("after a sleep it is connected", () => phone.evaluate(async () => (await use("link.js")).connected()));
await phone.waitForTimeout(700);
await check("after a sleep it shows the same pane", async () => await state(phone, "S.focus") === before);
await phone.reload();
await phone.waitForTimeout(1500);
await check("a new load shows the same pane", async () => await state(phone, "S.focus") === before);
await shot(phone, "phone-after-sleep");

// Links to a server on the computer.
await check("a link gets a port", async () => {
  const answer = await phone.request.get(`${url}open?url=${encodeURIComponent("http://localhost:9090/x")}`, { maxRedirects: 0 });
  return answer.status() === 302 && /:900[12]\/x$/.test(answer.headers().location);
});
const upload = await phone.evaluate(async () => (await use("files.js")).uploadFiles([new File(["hello"], "note.txt")]));
await check("a file arrives", async () => upload[0]?.path.endsWith("/note.txt"));

// Other machines.
if (await state(phone, "S.machines.length") > 0) {
  await check("the other machine is there", async () => await state(phone, "S.machines.some((m) => m.name === 'main' && m.link === 'connected')"));
  await check("a machine is offline", async () => await state(phone, "S.machines.some((m) => m.name === 'away' && m.link !== 'connected')"));
  const home = await state(phone, "({ pane: S.focus, machine: S.machines.findIndex((m) => m.active) })");
  const picture = () => phone.locator(`.pane[data-pane="${home.pane}"] canvas`).screenshot();
  const before = await picture();
  await phone.evaluate(async () => { (await use("main.js")).openDrawer(); });
  await shot(phone, "phone-machines");
  await phone.locator(".machines .row", { hasText: "main" }).tap();
  await check("the phone goes to the other machine", async () => await state(phone, "S.machines.find((m) => m.active).name") === "main");
  await phone.evaluate(async () => { (await use("main.js")).closeDrawer(); });
  await type(phone, "echo state in $TYTTYY_STATE_DIR");
  await check("a command runs there", async () => (await text(phone)).includes("state in /tmp/main"));
  await pastes(phone, "there");
  await phone.getByRole("button", { name: "New Agent" }).tap();
  await check("an agent starts there", async () => await state(phone, "S.layout.panes.find((p) => p.id === S.focus)?.agent") === "claude");
  await check("it is on that machine", async () => await state(phone, "S.layout.panes.find((p) => p.id === S.focus).machine") === "main");
  // The page is also a server on that machine: the streams of tyttyy reach it (tyttyy 1.3).
  const through = async (machine) => {
    const answer = await phone.request.get(`${url}open?machine=${machine}&url=${encodeURIComponent("http://127.0.0.1:9090/")}`, { maxRedirects: 0 });
    return phone.request.get(answer.headers().location);
  };
  await check("a link opens on that machine", async () => (await (await through("main")).text()).includes("<title>pytty"));
  await check("a link to a machine that is offline says so", async () => (await through("away")).status() === 502);
  const far = await phone.evaluate(async () => {
    const big = new File([new Uint8Array(3000000)], "big.bin");
    return (await use("files.js")).uploadFiles([new File(["hello"], "far.txt"), big]);
  });
  await check("files arrive on that machine", async () => far.length === 2 && far.every((file) => file.path.startsWith("/tmp/main/")));
  await phone.evaluate(async () => { (await use("main.js")).openDrawer(); });
  await phone.locator(".machines .row", { hasText: "away" }).tap();
  await shot(phone, "phone-machine-offline");
  await phone.evaluate(async () => { (await use("main.js")).openDrawer(); });
  await phone.locator(".machines .row").nth(home.machine).tap();
  await phone.evaluate(async () => { (await use("main.js")).closeDrawer(); });
  await check("the phone comes back", async () => await state(phone, "S.focus") === home.pane);
  await check("the terminal has all its rows again", async () => before.equals(await picture()));
  await shot(phone, "phone-machine-back");
}

await desk.emulateMedia({ colorScheme: "light" });
await desk.locator("#panes").click();
await desk.keyboard.type("echo light\n");
await shot(desk, "desktop-light");

// A network that goes away without an end: nothing comes, and nothing closes.
const line = { silent: false, opened: 0 };
await phone.routeWebSocket(/\/ws/, (page) => {
  line.opened += 1;
  if (line.silent) return;
  const server = page.connectToServer();
  page.onMessage((data) => { if (!line.silent) server.send(data); });
  server.onMessage((data) => { if (!line.silent) page.send(data); });
});
await phone.reload();
const lost = phone.locator("#lost");
await check("the page is there again", async () => line.opened === 1 && await lost.isHidden());
await phone.waitForTimeout(25000);
await check("a quiet connection stays", async () => line.opened === 1 && await lost.isHidden());
line.silent = true;
await phone.evaluate(async () => { (await use("link.js")).send("scroll", { pane: 0, lines: 0 }); });
await phone.waitForTimeout(4000);
await check("a silent connection is lost", () => lost.isVisible());
await shot(phone, "phone-no-network");
line.silent = false;
await phone.waitForTimeout(7000);
await check("and comes back by itself", () => lost.isHidden());
await browser.close();
console.log(failed ? `${failed} checks failed` : "all checks passed");
process.exit(failed ? 1 : 0);
