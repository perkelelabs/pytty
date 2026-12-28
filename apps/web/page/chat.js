// The conversation of an agent as a chat, over its pane.

import { $, dialog, el, icon, iconButton, toast } from "./dom.js";
import { chooseFiles, preview, uploadFiles } from "./files.js";
import { focusInput, press } from "./input.js";
import { connected, send } from "./link.js";
import { focusedPane, isHand, S } from "./main.js";

/** The user wants the chat for panes that can have it. */
let wanted = false;
/** The pane whose conversation the server sends. */
let open = null;
/** The conversation, in a box with the text field that a computer has below it. */
let view = null;
let box = null;
/** What the agent does, in its own words: `{ text, about }`. */
let work = null;
/** Whether the terminal screen shows an approval or question prompt. */
let screenBlocked = false;
/** The messages that the agent has not read yet: `{ text, hidden }`. */
let queue = [];
/** How much of its limits each agent has used, by its name: `{ name, used, reset }`. */
const limits = new Map();
/** By pane. */
const drafts = new Map();
const UNKNOWN = "Codex does not show which conversation this is. "
  + "Add thread-id to its status line: /statusline in Codex.";
/** The tools that wait for their result, by id. */
const tools = new Map();
const ASK_TOOLS = new Set(["ask_question", "AskUserQuestion", "request_user_input"]);

/** The agents whose conversations the server can read, with their names. */
const AGENTS = { claude: "Claude", codex: "Codex", agy: "Antigravity", antigravity: "Antigravity" };
const agentName = () => AGENTS[focusedPane()?.agent];

/** Only those of its own computer. */
function hasChat() {
  const machine = S.machines.find((each) => each.active);
  return !!agentName() && (!machine || machine.link === "here");
}

export function chatButton() {
  if (!hasChat()) return null;
  return iconButton("chat", wanted ? "Show the Terminal" : "Show as a Chat", toggle, wanted ? ".on" : "");
}

function toggle() {
  wanted = !wanted;
  showChat();
  focusInput();
}

/** After a change of the focus, of the agent or of the connection. */
export function showChat(again = false) {
  const pane = wanted && hasChat() ? S.focus : null;
  if (pane !== open || (again && pane !== null)) {
    if (open !== null || pane !== null) send("chat", { pane: pane ?? open, open: pane !== null });
    open = pane;
    box?.remove();
    box = null;
    view = null;
    tools.clear();
    work = null;
    screenBlocked = false;
    queue = [];
    if (pane !== null) {
      view = el("div", { id: "chat", role: "log", ariaLabel: "Conversation" },
        el("div.messages"), el("div.queue"), el("div.state"));
      box = el("div", { id: "chat-box" }, view, el("div.limits"), field(pane));
      $("area").append(box);
      showFiles();
      showLimits();
    }
    // The keys go to what shows now, but a field with the focus elsewhere on the page keeps it.
    if ([document.body, $("input")].includes(document.activeElement)) focusInput();
  }
  if (box) place();
  $("top").querySelector(".icon[style*='chat']")?.parentElement.classList.toggle("on", wanted);
  if (view) state();
}

/** Over the terminal of its pane: other panes of a split stay in view. */
function place() {
  const canvas = $("panes").querySelector(`.pane[data-pane="${open}"] canvas`);
  const pane = S.layout.panes.find((each) => each.id === open);
  if (isHand() || !canvas || !pane) { box.removeAttribute("style"); return; }
  const area = $("area").getBoundingClientRect();
  const at = canvas.getBoundingClientRect();
  // The panes can be smaller than the area, with the size of another browser. The chat has no such
  // size, so at the edge of the panes it goes on to the edge of the area.
  const [x, y, width, height] = pane.rect;
  const [right, bottom] = S.layout.size ?? [area.width, area.height];
  Object.assign(box.style, {
    left: `${at.left - area.left}px`, top: `${at.top - area.top}px`,
    right: x + width > right - 2 ? "0" : `${area.right - at.right}px`,
    bottom: y + height > bottom - 2 ? "0" : `${area.bottom - at.bottom}px`,
  });
}

/** What the user wrote for a pane and did not send yet, with its files. */
function draft(pane) {
  if (!drafts.has(pane)) drafts.set(pane, { text: "", files: [], sending: 0 });
  return drafts.get(pane);
}

/** The files go with the next message. */
export async function attach(files, pane = open) {
  const mine = draft(pane);
  mine.sending += 1;
  try {
    const sent = await uploadFiles(files);
    mine.files.push(...sent.map(({ name, path, file }) => ({ name, path, picture: preview(file) })));
  } finally {
    mine.sending -= 1;
  }
  if (pane === open) showFiles();
}

const forget = ({ picture }) => { if (picture) URL.revokeObjectURL(picture.src); };

function showPicture({ name, picture }) {
  const shown = dialog("picture", el("img", { alt: name, src: picture.src }), el("p", {}, name));
  shown.addEventListener("click", () => shown.close());
}

function showFiles() {
  const { files } = draft(open);
  box.querySelector(".files").replaceChildren(...files.map((file) =>
    el("span.file", { title: file.path },
      file.picture ? el("button.look", { title: "Show the Picture", ariaLabel: `Show ${file.name}`, onclick: () => showPicture(file) }, file.picture) : null,
      el("span.name", {}, file.name),
      iconButton("window-close", `Remove ${file.name}`, () => {
        files.splice(files.indexOf(file), 1);
        forget(file);
        showFiles();
        focusInput();
      }))));
}

/** A path with a space or a quote stays one word for the agent. */
const quoted = (path) => (/^[\w./@%+=:,-]+$/.test(path) ? path : `'${path.replaceAll("'", "'\\''")}'`);

/** The text field for a computer; a phone has its own below the panes. */
function field(pane) {
  const mine = draft(pane);
  const grow = () => {
    text.style.height = "auto";
    text.style.height = `${Math.min(200, text.scrollHeight)}px`;
  };
  const submit = (now = false) => {
    if (mine.sending) { toast("The files are not there yet"); return; }
    const paths = mine.files.map((file) => quoted(file.path)).join(" ");
    const whole = [paths, text.value].filter((part) => part.trim()).join("\n");
    if (!whole) { if (now) sendNow(); return; }
    if (!connected()) { toast("No connection: send the message again"); return; }
    send("compose", { pane, text: whole, submit: true, now });
    chatSent(whole);
    text.value = "";
    mine.text = "";
    mine.files.forEach(forget);
    mine.files.length = 0;
    showFiles();
    grow();
  };
  const name = `Message to ${agentName()}`;
  const text = el("textarea.entry", {
    rows: 1, placeholder: name, ariaLabel: name, value: mine.text,
    oninput: () => { mine.text = text.value; grow(); },
    onpaste: (event) => {
      const files = [...event.clipboardData.files];
      if (!files.length || event.clipboardData.getData("text/plain")) return;
      event.preventDefault();
      attach(files, pane);
    },
    onkeydown: (event) => {
      if (event.isComposing) return;
      if (event.key === "Enter" && !event.shiftKey) { event.preventDefault(); submit(event.ctrlKey || event.metaKey); }
      // Stops the agent, as in the terminal.
      if (event.key === "Escape") { event.preventDefault(); press("Escape"); }
    },
  });
  requestAnimationFrame(grow);
  return el("div.write", {}, el("div.files"),
    el("button.attach", { title: "Attach Files", ariaLabel: "Attach Files", onclick: () => chooseFiles((files) => { attach(files, pane); text.focus(); }) }, icon("list-add")),
    text,
    el("button.send", { title: "Send", ariaLabel: "Send", onclick: () => { submit(); text.focus(); } }, icon("go-up")));
}

/** Gives the text field of a computer the focus. `false` without a chat. */
export function focusChat() {
  if (!box) return false;
  box.querySelector("textarea").focus({ preventScroll: true });
  return true;
}

/** What the agent does now. Its questions are on its screen, not in the conversation. */
function state() {
  const now = focusedPane()?.state;
  const line = view.querySelector(".state");
  showQueue();
  const pendingAsk = [...tools.values()].some((box) => ASK_TOOLS.has(box.dataset.name));
  const pendingStalled = tools.size > 0 && now === "working" && !work;
  const blocked = now === "blocked" || screenBlocked || pendingAsk || pendingStalled;
  const all = JSON.stringify([now, blocked, work]);
  if (line.dataset.now === all) return;
  const stays = atEnd() || !line.dataset.now?.startsWith(`["${now}"`);
  line.dataset.now = all;
  if (blocked) {
    line.replaceChildren(el("button.pill.suggested", { onclick: toggle }, `${agentName() ?? "The agent"} asks something: show the terminal`));
  } else {
    line.replaceChildren(...(now === "working" ?
      [el("span.mark.working", {}, work?.text ?? "Working…"), work?.about ? el("small", {}, work.about) : null].filter(Boolean) : []));
  }
  if (blocked || now === "working") follow(stays);
}

export function chatStatus({ pane, work: now, limits: used, blocked = false }) {
  if (!view || pane !== open) return;
  work = now;
  screenBlocked = !!blocked;
  // A narrow terminal can have no room for them: then the last ones stay.
  if (used.length) { limits.set(agentName(), used); showLimits(); }
  state();
}

// Messages that wait

/** The agent stops what it does and reads the messages that wait. */
function sendNow() {
  if (["working", "blocked"].includes(focusedPane()?.state)) send("send_now", { pane: open });
}

const plain = (text) => text.replace(/\s+/g, " ").trim();

/** Only a file of Claude tells what waits. For another agent it is what went from here. */
export function chatSent(text) {
  if (!view || agentName() === "Claude" || focusedPane()?.state !== "working") return;
  queue.push({ text });
  showQueue();
  follow(true);
}

function changeQueue({ does, text, hidden }) {
  if (does === "enqueue") { queue.push({ text, hidden }); return; }
  if (does === "popAll") { queue = []; return; }
  const at = text ? queue.findIndex((each) => plain(each.text) === plain(text)) : 0;
  if (at >= 0) queue.splice(at, 1);
}

function showQueue() {
  const list = view.querySelector(".queue");
  // An agent that waits for the user has read all; an old file can end with some in the queue.
  const waits = ["working", "blocked"].includes(focusedPane()?.state) ? queue.filter((each) => !each.hidden) : [];
  const key = JSON.stringify(waits);
  if (list.dataset.key === key) return;
  list.dataset.key = key;
  list.replaceChildren(...waits.map((each) => el("div.me", {}, each.text, el("small", {}, "Queued"))));
  if (waits.length) list.append(el("button.pill", { title: "Send Now (Ctrl+Enter)", onclick: () => { sendNow(); focusInput(); } }, "Send Now"));
}

// Limits of the account

/** `3h31m` from now to a time in seconds since 1970. */
function until(time) {
  const minutes = Math.max(0, Math.round((time - Date.now() / 1000) / 60));
  const [days, hours] = [Math.floor(minutes / 1440), Math.floor((minutes % 1440) / 60)];
  if (days) return `${days}d${hours}h`;
  return hours ? `${hours}h${minutes % 60}m` : `${minutes}m`;
}

function showLimits() {
  const used = limits.get(agentName()) ?? [];
  box.querySelector(".limits").replaceChildren(...used.map((each) => {
    const percent = Math.round(each.used);
    const reset = typeof each.reset === "number" ? until(each.reset) : each.reset;
    const bar = el("i");
    bar.style.setProperty("--used", `${Math.min(100, percent)}%`);
    return el(`span.limit${percent >= 80 ? ".high" : ""}`, {}, el("b", {}, each.name), bar, `${percent}%`,
      reset ? el("small", { title: `Resets in ${reset}` }, `↻ ${reset}`) : null);
  }));
}

const atEnd = () => view.scrollHeight - view.scrollTop - view.clientHeight < 80;
const follow = (yes) => { if (yes) view.scrollTop = view.scrollHeight; };

/** Goes to the previous or the next message of the user, or the end. `false` without a chat. */
export function chatJump(step) {
  if (!view) return false;
  const top = view.getBoundingClientRect().top;
  const mine = [...view.querySelectorAll(".me")].map((each) => each.getBoundingClientRect().top - top - 12);
  const to = step < 0 ? mine.findLast((y) => y < -4) : mine.find((y) => y > 4);
  if (to !== undefined) view.scrollTop += to;
  else if (step > 0) follow(true);
  return true;
}

export function chatItems({ pane, new: fresh, items, unknown }) {
  if (!view || pane !== open) return;
  const stays = fresh || atEnd() || items.some((item) => item.is === "me");
  const list = view.querySelector(".messages");
  if (fresh) {
    tools.clear();
    queue = [];
    list.replaceChildren(...(items.length ? [] : [el("p.none", {}, unknown ? UNKNOWN : "No messages yet")]));
  } else if (items.length) {
    list.querySelector(".none")?.remove();
  }
  for (const item of items) {
    if (item.is === "queue") { changeQueue(item); continue; }
    if (item.is === "limits") { limits.set(agentName(), item.limits); showLimits(); continue; }
    if (item.is === "me" && agentName() !== "Claude") changeQueue({ text: item.text });
    const element = draw(item);
    if (element) list.append(element);
  }
  showQueue();
  state();
  follow(stays);
}

function draw(item) {
  if (item.is === "me") return el("div.me", {}, item.text);
  if (item.is === "agent") return el("div.agent", {}, markdown(item.text));
  if (item.is === "thought") return fold("thought", [el("b", {}, "Thought")], item.text);
  if (item.is === "tool") {
    const box = fold("tool.pending", [el("b", {}, item.name), el("span", {}, item.about)], item.text);
    box.dataset.name = item.name;
    tools.set(item.id, box);
    return box;
  }
  const tool = tools.get(item.id);
  tools.delete(item.id);
  if (!tool) return null;
  tool.classList.remove("pending");
  tool.classList.toggle("failed", item.error);
  if (item.text) tool.append(el("pre", {}, item.text));
  return null;
}

const fold = (kind, title, text) =>
  el(`details.${kind}`, {}, el("summary", {}, icon("go-next"), ...title), el("pre", {}, text));

// Markdown, as much as agents use. It makes elements and never HTML from text: a conversation can
// have text from anywhere.

const INLINE = /(`+)(.+?)\1|\*\*(.+?)\*\*|\*([^\s*](?:[^*]*[^\s*])?)\*|\[([^\]]+)\]\((?:(https?:\/\/[^\s)]+)|((?:file:\/)?\/[^)\n]+))\)|(https?:\/\/[^\s<>`"')\]]+[^\s<>`"')\].,;:!?])/;

function inline(text) {
  const parts = [];
  for (let rest = text; rest;) {
    const found = INLINE.exec(rest);
    if (!found) { parts.push(rest); break; }
    if (found.index) parts.push(rest.slice(0, found.index));
    const [all, , code, bold, slanted, name, address, file, bare] = found;
    if (code !== undefined) parts.push(el("code", {}, code));
    else if (bold !== undefined) parts.push(el("b", {}, inline(bold)));
    else if (slanted !== undefined) parts.push(el("i", {}, inline(slanted)));
    // The file is on the computer of the agent, so the browser cannot open it.
    else if (file !== undefined) parts.push(el("code", { title: file }, name.replaceAll("`", "")));
    else parts.push(el("a", { href: address ?? bare, target: "_blank", rel: "noopener noreferrer" }, name ?? bare));
    rest = rest.slice(found.index + all.length);
  }
  return parts;
}

const cells = (line) => line.trim().replace(/^\||\|$/g, "").split("|").map((cell) => inline(cell.trim()));

function markdown(text) {
  const out = [];
  const lines = text.split("\n");
  let list = null;
  let paragraph = null;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const fence = /^\s*(`{3,}|~{3,})/.exec(line);
    const item = /^(\s*)(?:[-*+]|(\d+)[.)])\s+(.*)$/.exec(line);
    const heading = /^#{1,6}\s+(.*)$/.exec(line);
    if (!item) list = null;
    if (fence || item || heading || !line.trim()) paragraph = null;
    if (fence) {
      const code = [];
      for (i += 1; i < lines.length && !lines[i].trim().startsWith(fence[1]); i += 1) code.push(lines[i]);
      out.push(el("pre", {}, code.join("\n")));
    } else if (heading) {
      out.push(el("h3", {}, inline(heading[1])));
    } else if (item) {
      const kind = item[2] ? "ol" : "ul";
      if (list?.localName !== kind) { list = el(kind, item[2] ? { start: Number(item[2]) } : {}); out.push(list); }
      const row = el("li", {}, inline(item[3]));
      row.style.marginLeft = `${Math.min(4, Math.floor(item[1].length / 2))}em`;
      list.append(row);
    } else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      out.push(el("hr"));
      paragraph = null;
    } else if (line.includes("|") && /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(lines[i + 1] ?? "")) {
      const table = el("table", {}, el("tr", {}, cells(line).map((cell) => el("th", {}, cell))));
      for (i += 2; i < lines.length && lines[i].includes("|"); i += 1) {
        table.append(el("tr", {}, cells(lines[i]).map((cell) => el("td", {}, cell))));
      }
      i -= 1;
      paragraph = null;
      out.push(el("div.wide", {}, table));
    } else if (line.trim()) {
      if (paragraph) paragraph.append("\n", ...inline(line));
      else { paragraph = el("p", {}, inline(line)); out.push(paragraph); }
    }
  }
  return out;
}
