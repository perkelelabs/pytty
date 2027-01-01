// Which panes show the conversation of their agent (read.js) and which their terminal.

import { $, dialog, el, icon, iconButton, menu, toast } from "./dom.js";
import { copy, eventContents } from "./clipboard.js";
import { chooseFiles, preview, setOnDropReading, showPicture, uploadFiles } from "./files.js";
import { press } from "./input.js";
import { connected, send } from "./link.js";
import * as panes from "./panes.js";
import { focusedPane, go, isHand, S } from "./main.js";

/** The agents that crates/pytty-read knows. */
const AGENTS = { claude: "Claude", codex: "Codex", agy: "Antigravity", antigravity: "Antigravity" };
/** Their lists in `[agent_commands]` of the config. */
const COMMANDS = { claude: "claude", codex: "codex", agy: "antigravity", antigravity: "antigravity" };
/** By pane: `{ view, live }`. The one of a pane that does not show stays for its next time. */
const open = new Map();
const KEPT = 6;
/** The code of the view, which only a page with an agent loads. */
let code = null;
let loading = null;
let onToggle = null;
/** Staged attachments per pane for conversation mode: `{ name, path, file, pic }[]`. */
const staged = new Map();
const uploading = new Map();
/** By pane: the text in the field of a computer that is not sent, also while the terminal shows. */
const drafts = new Map();

export const setOnReadingToggle = (fn) => { onToggle = fn; };

const quoted = (path) => (/[^\w./:@+-]/.test(path) ? `'${path.replaceAll("'", "'\\''")}'` : path);

function drawAttachmentsFor(pane) {
  if (isHand()) {
    if (pane === S.focus) {
      const hand = $("hand-files");
      if (hand) renderAttachments(hand, pane);
    }
  } else {
    const desk = open.get(pane)?.view.element.querySelector(".write .attachments");
    if (desk) renderAttachments(desk, pane);
  }
}

function clearAttachments(pane) {
  const list = staged.get(pane);
  if (!list) return;
  for (const item of list) item.pic?.revoke();
  staged.delete(pane);
}

/** Uploads files and stages them as removable chips above the conversation composer. */
export async function attachReading(files, pane = S.focus) {
  // Capture previews synchronously before awaiting uploadFiles() so WebKit keeps the blob data.
  const previews = new Map(files.map((file) => [file, preview(file)]));
  uploading.set(pane, (uploading.get(pane) ?? 0) + 1);
  try {
    const sent = await uploadFiles(files, pane);
    const kept = new Set(sent.map((each) => each.file));
    for (const [file, pic] of previews) { if (!kept.has(file)) pic?.revoke(); }
    if (!sent.length) return;
    const list = staged.get(pane) ?? [];
    for (const { name, path, file } of sent) list.push({ name, path, file, pic: previews.get(file) ?? null });
    staged.set(pane, list);
    drawAttachmentsFor(pane);
  } finally {
    const left = (uploading.get(pane) ?? 1) - 1;
    if (left > 0) uploading.set(pane, left); else uploading.delete(pane);
  }
}

/** Returns staged attachment paths for `pane` and clears them; `{ busy: true }` while uploading. */
export function takeAttachments(pane) {
  if (uploading.get(pane)) {
    toast("The files are not there yet");
    return { busy: true, paths: "" };
  }
  const list = staged.get(pane);
  if (!list?.length) return { busy: false, paths: "" };
  const paths = list.map((item) => quoted(item.path)).join(" ");
  clearAttachments(pane);
  drawAttachmentsFor(pane);
  return { busy: false, paths };
}

/** Renders the staged attachment chips of `pane` into `container`. */
export function renderAttachments(container, pane) {
  const list = staged.get(pane) ?? [];
  container.replaceChildren(...list.map((item) => {
    const thumb = item.pic ? el("button.look", {
      title: "Show the Picture", ariaLabel: `Show ${item.name}`,
      onclick: () => showPicture(item.name, item.pic.url),
    }, item.pic.img()) : null;
    const remove = iconButton("window-close", `Remove ${item.name}`, () => {
      const current = staged.get(pane);
      const at = current?.indexOf(item) ?? -1;
      if (at >= 0) {
        item.pic?.revoke();
        current.splice(at, 1);
        if (!current.length) staged.delete(pane);
        drawAttachmentsFor(pane);
      }
    });
    return el(`span.attachment${thumb ? ".has-pic" : ""}`, { title: item.path }, thumb, el("span.name", {}, item.name), remove);
  }));
}

setOnDropReading(attachReading);

export const agentOf = (pane) => AGENTS[pane?.agent];

/** One choice for all agents (`[web] one_view`), or one for each: the same after a restart of the server.
 * A number of a pane is only for a while. */
const keyOf = (pane) => (S.one_view ? "read" : `read:${pane.machine ?? ""}/${pane.session ?? `pane-${S.server}-${pane.id}`}`);

export function reads(pane) {
  if (!agentOf(pane) || pane.strip) return false;
  const chosen = localStorage.getItem(keyOf(pane));
  return chosen ? chosen === "1" : isHand();
}

/** The keys of a computer and of the key row go where the user looks. */
export const readsNow = () => reads(focusedPane());

export function toggleReading() {
  const pane = focusedPane();
  if (!agentOf(pane)) return;
  try {
    localStorage.setItem(keyOf(pane), reads(pane) ? "0" : "1");
  } catch { /* No room or not allowed: the choice does not stay. */ }
  showReading();
  onToggle?.();
}

function load() {
  loading ??= new Promise((done, fail) => {
    const style = el("link", { rel: "stylesheet", href: new URL("read.css", import.meta.url).href, onload: done, onerror: fail });
    document.head.append(style);
  }).then(() => import("./read.js")).then((module) => { code = module; showReading(); }).catch((error) => {
    loading = null;
    console.warn("read.js:", error);
    toast("The conversation did not load", { title: "Try Again", run: showReading });
  });
}

/** After a change of the panes, of their agents or of the focus. */
export function showReading() {
  if (!S.layout) return;
  const wanted = S.layout.panes.filter(reads);
  document.body.classList.toggle("reading", wanted.some((pane) => pane.id === S.focus));
  if (wanted.length && !code) { load(); return; }
  for (const [id, each] of open) {
    if (wanted.some((pane) => pane.id === id)) continue;
    each.view.element.remove();
    stop(id, each);
    const pane = S.layout.panes.find((one) => one.id === id);
    if (pane || !S.row.some((place) => place.pane === id)) {
      if (!pane) { clearAttachments(id); drafts.delete(id); }
      each.view.close();
      open.delete(id);
    }
  }
  for (const pane of wanted) {
    const box = $("panes").querySelector(`.pane[data-pane="${pane.id}"]`);
    if (!box) continue;
    let each = open.get(pane.id);
    if (each && each.agent !== pane.agent) { stop(pane.id, each); each.view.close(); each = null; }
    if (!each) each = { view: new code.View(host(pane.id, agentOf(pane))), agent: pane.agent, live: false };
    // The last one that showed is the last one to go.
    open.delete(pane.id);
    open.set(pane.id, each);
    const { element } = each.view;
    if (element.parentElement !== box) { box.append(element); each.view.settle(); }
    element.style.top = S.layout.bars ? "25px" : "";
    if (!isHand() !== !!element.querySelector(".write")) {
      element.querySelector(".write")?.remove();
      if (!isHand()) element.append(field(pane.id, each));
    }
    // A phone shows its neighbours only for the time of a swipe.
    const live = !isHand() || pane.id === S.focus;
    if (live && !each.live) { each.live = true; send("read", { pane: pane.id, open: true }); }
    else if (!live) stop(pane.id, each);
  }
  for (const [id, each] of open) {
    if (open.size <= KEPT) break;
    if (each.live || each.view.element.isConnected) continue;
    each.view.close();
    open.delete(id);
  }
}

function stop(id, each) {
  if (each.live) send("read", { pane: id, open: false });
  each.live = false;
}

/** The connection is new: the server knows nothing of what shows here. */
export function readAgain() {
  for (const each of open.values()) each.live = false;
  showReading();
}

export function readNews(message) {
  const each = open.get(message.pane);
  if (each?.live) each.view.message(message);
}

/** The user sent `text` to `pane`. */
export function readSent(pane, text) { open.get(pane)?.view.sent(text); }

/** Gives the field of a computer the focus. `false`: the terminal shows. */
export function focusReading() {
  if (isHand() || !readsNow()) return false;
  open.get(S.focus)?.view.element.querySelector(".write textarea")?.focus({ preventScroll: true });
  return true;
}

function host(pane, name) {
  return {
    name,
    send: (type, message = {}) => send(type, { pane, ...message }),
    link: (url) => panes.address(url, pane),
    path: (path, event) => menu([{ label: path }, { title: "Copy Path", run: () => copy(path) },
      { title: "Add to the Message", run: () => insert(path) }], event.clientX, event.clientY),
    copy,
    terminal: toggleReading,
    write,
    stop: () => press("Escape", 0, null, pane),
  };
}

const writes = () => $(isHand() ? "text" : "panes").parentElement.querySelector(isHand() ? "#text" : `.pane[data-pane="${S.focus}"] .write textarea`);
const write = () => writes()?.focus();

function insert(text) {
  const area = writes();
  if (!area) return;
  area.focus();
  area.setRangeText(`${text} `, area.selectionStart, area.selectionEnd, "end");
  area.dispatchEvent(new Event("input", { bubbles: true }));
}

/** The commands of the agent in a menu above the button. The text in the field stays. */
export function commandMenu(button, pane) {
  const key = COMMANDS[pane?.agent];
  if (!key) return;
  const run = (command) => {
    if (!connected()) { toast("No connection: send the command again"); return; }
    if (open.get(pane.id)?.view.isAsking) { toast(`Answer ${agentOf(pane)} first`); return; }
    send("compose", { pane: pane.id, text: command, submit: true });
    readSent(pane.id, command);
  };
  const place = button.getBoundingClientRect();
  const commands = (S.agent_commands?.[key] ?? []).filter((command) => command.trim());
  menu([...commands.map((command) => ({ title: command, run: () => run(command) })), "-",
    { title: "Edit Commands…", run: () => editCommands(key, agentOf(pane), commands) }], place.left, place.top - 6, false, true);
}

function editCommands(key, name, commands) {
  const area = el("textarea.entry", { rows: 7, value: commands.join("\n"), ariaLabel: "Commands, one in each line", autocapitalize: "none", spellcheck: false });
  const save = (value) => {
    if (!connected()) { toast("No connection: the commands are as before"); return; }
    send("option", { key: `agent_commands.${key}`, value });
    box.close();
  };
  const box = dialog("alert.commands", el("h2", {}, `Commands for ${name}`),
    el("p", {}, "One in each line, in the order of the menu. A message works too."), area,
    el("div.buttons", {}, el("button.pill", { onclick: () => box.close() }, "Cancel"),
      el("button.pill", { onclick: () => save(null) }, "Defaults"),
      el("button.pill.suggested", { onclick: () => save(area.value.split("\n").map((line) => line.trim()).filter(Boolean)) }, "Save")));
}

/** The field for a message on a computer; a phone has its own below the panes. */
function field(pane, { view, agent }) {
  const attachments = el("div.attachments");
  const area = el("textarea", { rows: 1, placeholder: `Message to ${AGENTS[agent]}`, ariaLabel: `Message to ${AGENTS[agent]}` });
  area.value = drafts.get(pane) ?? "";
  const resize = () => { area.style.height = "auto"; area.style.height = `${Math.min(200, area.scrollHeight + 2)}px`; };
  const submit = (now = false) => {
    if (!uploading.get(pane) && !staged.get(pane)?.length && !area.value.trim()) {
      if (now && connected()) { view.hurry(); send("read_send_now", { pane }); }
      return;
    }
    if (!connected()) { toast("No connection: send the message again"); return; }
    const { busy, paths } = takeAttachments(pane);
    if (busy) return;
    const whole = [paths, area.value].filter((part) => part.trim()).join("\n");
    if (!whole) return;
    send("compose", { pane, text: whole, submit: true, now });
    view.sent(whole);
    area.value = "";
    drafts.delete(pane);
    resize();
  };
  area.oninput = () => { drafts.set(pane, area.value); resize(); };
  if (area.value) requestAnimationFrame(resize);
  area.onfocus = () => { if (S.focus !== pane) go(pane); };
  area.onkeydown = (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") { event.preventDefault(); press("Escape", 0, null, pane); return; }
    if (event.key !== "Enter" || event.shiftKey) return;
    event.preventDefault();
    submit(event.ctrlKey || event.metaKey);
  };
  area.addEventListener("paste", (event) => {
    const { text, files } = eventContents(event.clipboardData);
    if (text || !files.length) return;
    event.preventDefault();
    attachReading(files, pane);
  });
  renderAttachments(attachments, pane);
  const attach = el("button.attach", { ariaLabel: "Send Files", title: "Send Files", onclick: () => chooseFiles((files) => attachReading(files, pane)) }, icon("list-add"));
  const commands = el("button.attach.commands", { ariaLabel: "Commands", title: "Commands", onclick: () => commandMenu(commands, { id: pane, agent }) }, "/");
  const sendBtn = el("button.send", { ariaLabel: "Send", title: "Send", onclick: () => submit(false) }, icon("go-up"));
  return el("div.write", {}, attachments, el("div.write-box", {}, attach, commands, area, sendBtn));
}
