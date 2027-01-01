// The conversations of agents in a browser: a phone, and a computer (agents.py has the agents).
import playwright from "playwright";

const name = process.argv[2] ?? "webkit";
const url = "http://127.0.0.1:9090/";
let failed = 0;
let phone = null;
const browser = await playwright[name].launch(name === "chromium"
  ? { args: ["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"] } : {});
for (let tries = 0; ; tries += 1) {
  try { await fetch(url); break; } catch (error) {
    if (tries > 1200) throw error;
    await new Promise((done) => { setTimeout(done, 200); });
  }
}

async function open(options) {
  const context = await browser.newContext(options);
  // The folder of the page has a name with a hash.
  await context.addInitScript(() => { window.use = (name) => import(new URL(name, document.querySelector("script[type=module]").src)); });
  const page = await context.newPage();
  page.setDefaultTimeout(15000);
  page.on("pageerror", (error) => { console.log(`FAIL page error: ${error.message}`); failed += 1; });
  page.on("console", (line) => { if (["error", "warning"].includes(line.type())) console.log("console:", line.text()); });
  await page.goto(url);
  await page.waitForFunction(async () => (await use("./main.js")).S.layout?.panes.length > 0);
  await page.waitForTimeout(1000);
  return page;
}
const state = async (page, read) => {
  const S = await page.evaluate(async () => JSON.parse(JSON.stringify((await use("./main.js")).S)));
  return new Function("S", `return ${read}`)(S);
};
async function check(what, test, time = 10000) {
  const start = Date.now();
  let error;
  while (Date.now() - start < time) {
    try {
      if (await test()) { console.log(`ok   ${what} (${Date.now() - start} ms)`); return true; }
      error = null;
    } catch (caught) { error = caught; }
    await new Promise((done) => { setTimeout(done, 100); });
  }
  console.log(`FAIL ${what}${error ? `: ${error.message}` : ""}`);
  failed += 1;
  await phone?.screenshot({ path: `/out/failed-${failed}.png` });
  return false;
}
async function shot(page, title) {
  await page.waitForTimeout(500);
  await page.screenshot({ path: `/out/${title}.png` });
}
const text = (page) => page.evaluate(async () => (await use("./link.js")).get("text", { pane: (await use("./main.js")).S.focus }));
const run = (page, id) => page.evaluate(async (id) => (await use("./main.js")).run(id), id);
async function type(page, line) {
  await page.locator("#text").fill(line);
  await page.locator("#hand .send").tap();
}
/** The view of the pane in the middle. */
const view = async (page) => page.locator(`.pane[data-pane="${await state(page, "S.focus")}"] .read`);
const items = async (page) => (await view(page)).locator(".items").innerText();
const place = async (page) => (await view(page)).locator(".scroller").evaluate((s) => ({ top: s.scrollTop, end: s.scrollHeight - s.scrollTop - s.clientHeight, height: s.scrollHeight }));


phone = await open({ viewport: { width: 402, height: 874 }, deviceScaleFactor: 3, hasTouch: true, isMobile: true, colorScheme: "dark" });
await check("the other machine is there", () => state(phone, "S.machines.some((m) => m.name === 'main' && m.link === 'connected')"));
await phone.evaluate(async () => { (await use("./main.js")).openDrawer(); });
await phone.locator(".machines .row", { hasText: "main" }).tap();
await check("the phone goes there", () => state(phone, "S.machines.find((m) => m.active).name === 'main'"));
await phone.evaluate(async () => { (await use("./main.js")).closeDrawer(); });

await check("what I sent stays while the machine is away", () => phone.evaluate(async () => {
  const { View } = await use("./read.js");
  const view = new View({ name: "Claude", send() {}, terminal() {} });
  const now = Date.now;
  const seen = [];
  const see = () => { view.drawWaiting(); seen.push(view.waiting.textContent); };
  try {
    view.message({ t: "read", state: "log", fresh: true, items: [], more: false });
    view.sent("on the train");
    see();
    view.message({ t: "read_link", away: true });
    Date.now = () => now() + 10 * 60000;
    see();
    view.message({ t: "read_link", away: false });
    see();
    view.message({ t: "read", state: "log", fresh: false, items: [{ is: "me", text: "on the train" }], more: false });
    see();
  } finally { Date.now = now; view.close(); }
  return JSON.stringify(seen) === JSON.stringify(
    ["on the trainSent", "on the trainWaits for the connection", "on the trainSent", ""]);
}));

await check("Send Now answers the finger at once", () => phone.evaluate(async () => {
  const { View } = await use("./read.js");
  const asked = [];
  const view = new View({ name: "Claude", send: (t) => asked.push(t), terminal() {} });
  const button = () => view.waiting.querySelector(".send-now");
  const status = (work) => view.message({ t: "read_status", work, limits: [], question: null });
  try {
    view.message({ t: "read", state: "log", fresh: true, items: [], more: false });
    status({ text: "Working" });
    view.sent("and the beans");
    const before = [button().textContent, button().disabled];
    button().click();
    const after = [button().textContent, button().disabled, view.waiting.textContent.includes("and the beansSending…")];
    button().click();
    status(null);
    view.message({ t: "read", state: "log", fresh: false, items: [{ is: "me", text: "and the beans" }], more: false });
    return JSON.stringify([before, after, asked, !button(), view.hurried])
      === JSON.stringify([["Send Now", false], ["Sending…", true, true], ["read_send_now"], true, false]);
  } finally { view.close(); }
}));

let first = true;
for (const agent of ["claude", "agy", "codex"]) {
  if (!first) await run(phone, "new_tab");
  first = false;
  await phone.waitForTimeout(1200);
  await type(phone, agent);
  await check(`${agent}: the conversation shows first`, async () => (await items(phone)).includes("tomatoes need two litres"), 15000);
  await check(`${agent}: terminal key row is hidden`, async () => await phone.locator("#keys").isHidden());
  await check(`${agent}: agent messages have a Copy button`, async () => await (await view(phone)).locator(".agent").first().getByRole("button", { name: "Copy Message" }).isVisible());
  await check(`${agent}: it opens at the newest`, async () => (await place(phone)).end < 3);
  await shot(phone, `${agent}-dark`);
  await check(`${agent}: Markdown`, async () => (await view(phone)).evaluate((v) => !!v.querySelector("table td") && !!v.querySelector("pre code") && !!v.querySelector("ol ul") && !!v.querySelector("h3")));
  await check(`${agent}: no HTML of the agent`, async () => (await items(phone)).includes("<img src=x") && await phone.evaluate(() => !window.pwned && !document.querySelector(".read img")));
  await type(phone, "How much for the beans?");
  await check(`${agent}: my message shows`, async () => (await (await view(phone)).locator(".me").last().innerText()).includes("How much for the beans?"));
  await check(`${agent}: the answer`, async () => (await items(phone)).includes("You said: How much for the beans?"));
  await check(`${agent}: my message is there once`, async () => await (await view(phone)).locator(".me", { hasText: "for the beans" }).count() === 1);
  if (agent === "claude") {
    await type(phone, "late");
    await check("a message that is not in the log yet", async () => {
      const read = await view(phone);
      return await read.locator(".waiting .me", { hasText: "late" }).isVisible() && await read.locator(".status b").isVisible();
    });
    await shot(phone, "claude-late");
    await check("it does not wait, so there is no Send Now", async () => await (await view(phone)).locator(".send-now").count() === 0, 50);
    await check("the answer to the late one", async () => (await items(phone)).includes("You said: late"));
  }
  await type(phone, "work");
  await check(`${agent}: what it does now`, async () => (await view(phone)).locator(".status b").isVisible());
  await check(`${agent}: Stop button shows while working`, async () => await (await view(phone)).locator(".status").getByRole("button", { name: "Stop" }).isVisible());
  await phone.waitForTimeout(1500);
  await check(`${agent}: a message that the agent reads does not wait`, async () => await (await view(phone)).locator(".waiting .me").count() === 0);
  await shot(phone, `${agent}-work`);
  await check(`${agent}: it follows`, async () => (await items(phone)).includes("You said: work") && (await place(phone)).end < 3, 20000);
  await type(phone, "ask");
  const choices = async () => (await view(phone)).locator(".choice");
  await check(`${agent}: a question has buttons`, async () => await (await choices()).count() === 3);
  await shot(phone, `${agent}-asks`);
  await (await choices()).nth(1).tap();
  await check(`${agent}: the choice arrives`, async () => (await items(phone)).includes("You chose: Yes, and do not ask again for water in /garden"));
  await check(`${agent}: the question goes`, async () => await (await choices()).count() === 0);
  if (agent === "claude") {
    await type(phone, "menu");
    await check("menu: its rows are buttons", async () => (await (await choices()).allInnerTexts()).join("|").replace(/\s+/g, " ") === "Small (recommended) For a pot|Large For the garden|More models");
    await shot(phone, "menu");
    await (await choices()).nth(2).tap();
    await check("menu: a part opens", async () => await (await choices()).count() === 4);
    await (await choices()).nth(3).tap();
    await check("menu: the choice arrives", async () => (await items(phone)).includes("Your model: Old"));
    // The menu would take what comes before it is gone.
    await check("menu: it goes", async () => await (await choices()).count() === 0);
    await phone.waitForTimeout(500);
    await type(phone, "menu");
    await (await view(phone)).locator(".asks").getByRole("button", { name: "Cancel" }).tap();
    await check("menu: Cancel ends it", async () => (await items(phone)).includes("Your model: as before") && await (await choices()).count() === 0);
  }
  await type(phone, "strange");
  // The place for a message of Codex has no lines around it: only pytty can say that it waits.
  if (agent !== "codex") await check(`${agent}: an unknown screen shows as it is`, async () => (await (await view(phone)).locator(".tail").innerText()).includes("Press y to go on"));
  if (agent === "claude") {
    await phone.getByRole("button", { name: "Commands" }).tap();
    await phone.getByRole("menuitem", { name: "/clear" }).tap();
    await check("claude: a command does not answer a question", async () => (await phone.locator(".toast").last().innerText()).includes("Answer Claude first")
      && (await items(phone)).includes("You chose:"));
  }
  await shot(phone, `${agent}-strange`);
  await type(phone, "y");
  await phone.waitForTimeout(2500);

  // Up, and back.
  const before = await (await view(phone)).locator(".me").count();
  await (await view(phone)).getByRole("button", { name: "Previous Message of Mine" }).tap();
  await check(`${agent}: a jump to my message`, async () => {
    const box = await (await view(phone)).locator(".me").evaluateAll((all) => all.map((me) => Math.round(me.getBoundingClientRect().top - me.closest(".scroller").getBoundingClientRect().top)));
    return box.some((top) => Math.abs(top - 8) <= 1);
  });
  await check(`${agent}: Next Message button shows when scrolled up`, async () => await (await view(phone)).getByRole("button", { name: "Next Message of Mine" }).isVisible());
  const at = await place(phone);
  await phone.evaluate(async () => (await use("./link.js")).send("compose", { pane: (await use("./main.js")).S.focus, text: "from elsewhere", submit: true }));
  await check(`${agent}: a message from elsewhere arrives`, async () => (await items(phone)).includes("You said: from elsewhere"));
  await check(`${agent}: the place stays`, async () => Math.abs((await place(phone)).top - at.top) < 2);
  await shot(phone, `${agent}-up`);
  await (await view(phone)).getByRole("button", { name: "Next Message of Mine" }).tap();
  await check(`${agent}: Next Message goes back down`, async () => (await place(phone)).top >= at.top);
  await (await view(phone)).getByRole("button", { name: "To the Newest" }).tap();
  await check(`${agent}: a button to the newest`, async () => (await place(phone)).end < 3);
  console.log(`     ${agent}: ${before} messages of mine`);
  await phone.emulateMedia({ colorScheme: "light" });
  await shot(phone, `${agent}-light`);
  await phone.emulateMedia({ colorScheme: "dark" });
  await phone.locator("#text").fill("not sent yet");
  await phone.getByRole("button", { name: "Commands" }).tap();
  const own = { claude: "/remote-control", codex: "/status", agy: "/usage" }[agent];
  await check(`${agent}: its own commands`, async () => (await phone.locator(".menu").innerText()).includes(own));
  await shot(phone, `${agent}-commands`);
  await phone.getByRole("menuitem", { name: "/clear" }).tap();
  await check(`${agent}: a command leaves the text in the field`, async () => (await phone.locator("#text").inputValue()).includes("not sent yet"));
  await phone.locator("#text").fill("");
  await check(`${agent}: /clear begins an empty one`, async () => !(await items(phone)).includes("tomatoes"));
  await type(phone, "after the clear");
  await check(`${agent}: and it goes on`, async () => (await items(phone)).includes("You said: after the clear"));
}

// An agent in a box.
await run(phone, "new_tab");
await phone.waitForTimeout(1200);
await type(phone, "claude --box");
const inBox = async (what) => (await view(phone)).locator(what);
await check("box: it asks for access", async () => (await (await inBox(".doors .asks")).innerText()).includes("Connect to seeds.example.org:443"), 15000);
await check("box: what it sees", async () => (await (await inBox(".box summary")).innerText()).includes("sees only garden and 1 more right"));
await shot(phone, "box-asks");
await (await inBox(".doors .choice")).first().tap();
await check("box: the question goes", async () => await (await inBox(".doors .asks")).count() === 0);
await (await inBox(".box summary")).tap();
await check("box: the right is there", async () => /seeds\.example\.org:443\s*Until it ends/.test(await (await inBox(".box .rights")).innerText()));
await (await inBox(".box input[type=text]")).fill("no address");
await (await inBox(".box form button")).tap();
await check("box: it says what is wrong", async () => (await (await inBox(".box .wrong")).innerText()).includes("this is no address"));
await shot(phone, "box-wrong");
await (await inBox(".box input[type=text]")).fill("*.example.net");
await (await inBox(".box label input")).tap();
await (await inBox(".box form button")).tap();
await check("box: I give a right", async () => /\*\.example\.net\s*Always/.test(await (await inBox(".box .rights")).innerText()) && !await (await inBox(".box .wrong")).isVisible());
await phone.emulateMedia({ colorScheme: "light" });
await shot(phone, "box-light");
await phone.emulateMedia({ colorScheme: "dark" });
await (await inBox(".box .stop")).tap();
await (await inBox(".box .stop")).tap();
await check("box: it ends", async () => await (await view(phone)).count() === 0 || !await (await inBox(".box")).isVisible());
// With the shell in front the tab closes without a question.
await phone.waitForTimeout(2500);
await run(phone, "close_tab");
await phone.waitForTimeout(800);

// The terminal and back, remembered for this pane, or for all agents (`[web] one_view`).
const chosen = await state(phone, "S.focus");
await phone.getByRole("button", { name: "Show the Terminal" }).tap();
await check("one tap shows the terminal", async () => await (await view(phone)).count() === 0);
await check("terminal mode shows terminal keys without agent jumps", async () =>
  await phone.locator("#keys").isVisible()
  && await phone.locator("#keys").getByRole("button", { name: "Tab" }).isVisible()
  && await phone.locator("#keys").getByRole("button", { name: "Control C" }).isVisible()
  && await phone.locator("#keys").getByRole("button", { name: /Previous [Mm]essage/ }).count() === 0);
await shot(phone, "terminal");
await phone.reload();
await phone.waitForTimeout(2500);
await check("the choice stays", async () => await phone.getByRole("button", { name: "Show the Conversation" }).isVisible() && await (await view(phone)).count() === 0);
await phone.evaluate(async () => { const { go, S } = await use("./main.js"); go(S.agents.find((agent) => agent.pane && agent.pane !== S.focus).pane); });
await phone.waitForTimeout(700);
await check("another agent keeps its own view", async () => await phone.getByRole("button", { name: "Show the Terminal" }).isVisible());
const oneView = (value) => phone.evaluate(async (value) => { (await use("./link.js")).send("option", { key: "web.one_view", value }); }, value);
await oneView(true);
await check("the setting comes to the page", async () => state(phone, "S.one_view"));
await phone.evaluate(async (pane) => { (await use("./main.js")).go(pane); }, chosen);
await check("with one view the choice for one agent does not count", async () => await phone.getByRole("button", { name: "Show the Terminal" }).isVisible());
await phone.getByRole("button", { name: "Show the Terminal" }).tap();
await phone.evaluate(async () => { const { go, S } = await use("./main.js"); go(S.agents.find((agent) => agent.pane && agent.pane !== S.focus).pane); });
await phone.waitForTimeout(700);
await check("one choice is for all agents", async () => await phone.getByRole("button", { name: "Show the Conversation" }).isVisible() && await (await view(phone)).count() === 0);
await oneView(null);
await check("without it each agent has its own again", async () => await phone.getByRole("button", { name: "Show the Terminal" }).isVisible());
await phone.evaluate(async (pane) => { (await use("./main.js")).go(pane); }, chosen);
await phone.waitForTimeout(700);
await phone.getByRole("button", { name: "Show the Conversation" }).tap();
await check("and back", async () => (await items(phone)).includes("after the clear"));

// Swipes over a conversation.
const swipe = (dx) => phone.evaluate(async (dx) => {
  const strip = document.querySelector("#panes");
  strip.setPointerCapture = () => {};
  const from = dx < 0 ? 340 : 60;
  const target = document.elementFromPoint(from, 160);
  const event = (type, x) => target.dispatchEvent(new PointerEvent(type, { pointerId: 5, pointerType: "touch", isPrimary: true, bubbles: true, clientX: x, clientY: 160 }));
  event("pointerdown", from);
  for (let i = 1; i <= 10; i += 1) { event("pointermove", from + (dx * i) / 10); await new Promise((done) => { setTimeout(done, 12); }); }
  event("pointerup", from + dx);
}, dx);
const codex = await state(phone, "S.focus");
// Without a way to know its conversation there is the text of the terminal.
await run(phone, "new_tab");
await phone.waitForTimeout(1200);
await type(phone, "codex --hidden");
await check("an unknown conversation shows its terminal", async () => (await items(phone)).includes("two litres for each plant") && await (await view(phone)).locator(".note-top").isVisible(), 15000);
await shot(phone, "unknown");
await swipe(260);
await check("a swipe goes back", async () => await state(phone, "S.focus") === codex);
await phone.waitForTimeout(700);
await swipe(260);
await check("a swipe over it goes to the next pane", async () => await state(phone, "S.focus") !== codex);
await check("which has its conversation", async () => (await items(phone)).includes("after the clear"));

// A long one.
await run(phone, "new_tab");
await phone.waitForTimeout(1200);
await type(phone, "claude --mb 50");
await check("50 MB: the end shows", async () => /Question \d+/.test(await items(phone)), 60000);
await phone.reload();
const start = Date.now();
await phone.waitForFunction(() => document.querySelector(".read .agent"));
console.log(`     50 MB: ${Date.now() - start} ms from the load of the page`);
await check("50 MB: at the newest", async () => (await place(phone)).end < 3);
for (let i = 0; i < 4; i += 1) {
  const { height } = await place(phone);
  await (await view(phone)).locator(".scroller").evaluate((s) => { s.scrollTop = 300; });
  await check(`50 MB: older ones, ${i + 1}`, async () => (await place(phone)).height > height);
}
await check("50 MB: the place stays when they come", async () => (await place(phone)).top > 1000);
await shot(phone, "long");

// Tools open.
await (await view(phone)).locator(".scroller").evaluate((s) => { s.scrollTop = s.scrollHeight; });
await phone.waitForTimeout(600);
const step = (await view(phone)).locator("details.step:not(.thinks)").last();
await step.locator("summary").tap();
await check("a step opens with its result", async () => (await step.innerText()).includes("dry soil"));
await step.scrollIntoViewIfNeeded();
await shot(phone, "step");
await (await view(phone)).locator(".path").last().tap();
await check("a path has a menu", async () => (await phone.locator(".menu").innerText()).includes("/home/gardener/projects/garden"));
await shot(phone, "path");
await phone.mouse.click(5, 300);

// A computer: the terminal first.
const desk = await open({ viewport: { width: 1280, height: 800 }, colorScheme: "dark" });
await desk.evaluate(async (pane) => { (await use("./main.js")).go(pane); }, codex);
await check("a computer shows the terminal", async () => await state(desk, "S.focus") === codex && await desk.locator(".read").count() === 0);
await desk.getByRole("button", { name: "Show the Conversation" }).click();
await check("a click shows the conversation", async () => (await items(desk)).includes("after the clear"));
await desk.keyboard.type("typed on the computer\n");
await check("its field sends", async () => (await items(desk)).includes("You said: typed on the computer"));
await shot(desk, "desktop");
await desk.locator(".read .write").getByRole("button", { name: "Commands" }).click();
await check("a computer has the commands too", async () => (await desk.locator(".menu").innerText()).includes("/model"));
await shot(desk, "desktop-commands");
await desk.getByRole("menuitem", { name: "Edit Commands…" }).click();
const lines = desk.locator("dialog.commands textarea");
await check("the commands to edit", async () => (await lines.inputValue()) === "/clear\n/resume\n/model\n/status");
await lines.fill("/status\n\nHow are the peas, and the beans?\n");
await shot(desk, "desktop-commands-edit");
await desk.locator("dialog.commands").getByRole("button", { name: "Save" }).click();
await check("the new list is there", async () => JSON.stringify(await state(desk, "S.agent_commands.codex")) === JSON.stringify(["/status", "How are the peas, and the beans?"]));
await desk.locator(".read .write").getByRole("button", { name: "Commands" }).click();
await desk.getByRole("menuitem", { name: "How are the peas" }).click();
await check("a message as a command", async () => (await items(desk)).includes("You said: How are the peas, and the beans?"));
await desk.locator(".read .write").getByRole("button", { name: "Commands" }).click();
await desk.getByRole("menuitem", { name: "Edit Commands…" }).click();
await desk.locator("dialog.commands").getByRole("button", { name: "Defaults" }).click();
await check("and the defaults again", async () => (await state(desk, "S.agent_commands.codex")).length === 4);
// Paste an image into the desktop composer: inline preview chip, no overlapping toast.
const dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
await desk.locator(".read .write textarea").evaluate((field, dot) => {
  const data = new DataTransfer();
  data.items.add(new File([Uint8Array.from(atob(dot), (c) => c.charCodeAt(0))], "shot.png", { type: "image/png" }));
  const event = new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data });
  if (!event.clipboardData?.files.length) Object.defineProperty(event, "clipboardData", { value: data });
  field.dispatchEvent(event);
}, dot);
await check("desktop composer shows inline image preview chip", async () => {
  const img = desk.locator(".read .attachments .attachment img.preview");
  return await img.isVisible() && await img.evaluate((el) => el.complete && el.naturalWidth > 0);
});
await check("desktop image paste shows no overlapping toast", async () => await desk.locator("#toasts .toast").count() === 0);
await shot(desk, "desktop-attach");
await desk.locator(".read .attachments .attachment .look").click();
await check("clicking attachment thumbnail opens one picture dialog", async () => await desk.locator("dialog.picture[open]").count() === 1);
await desk.locator("dialog.picture[open]").click();
await check("clicking picture dialog closes it", async () => await desk.locator("dialog.picture[open]").count() === 0);
await desk.locator(".read .write textarea").focus();
await desk.keyboard.type("half a message");
await desk.getByRole("button", { name: "Show the Terminal" }).first().click();
await check("the terminal shows in between", async () => await desk.locator(".read .write").count() === 0);
await desk.getByRole("button", { name: "Show the Conversation" }).click();
await check("the text that is not sent stays", async () => (await desk.locator(".read .write textarea").inputValue()) === "half a message");
await check("and the picture with it", async () => await desk.locator(".read .attachments .attachment").count() === 1);
await desk.locator(".read .write textarea").fill("");
await desk.keyboard.type("check this screenshot\n");
await check("sending clears attachment chips and includes the path", async () =>
  await desk.locator(".read .attachments .attachment").count() === 0
  && (await items(desk)).includes("shot.png"));
await browser.close();
console.log(failed ? `${failed} checks failed` : "all checks passed");
process.exit(failed ? 1 : 0);
