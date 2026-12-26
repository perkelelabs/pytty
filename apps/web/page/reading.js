// Which panes show the conversation of their agent (read.js) and which their terminal.

import { $, el, icon, menu, toast } from "./dom.js";
import { copy, eventContents } from "./clipboard.js";
import { chooseFiles, sendFiles } from "./files.js";
import { press } from "./input.js";
import { connected, send } from "./link.js";
import * as panes from "./panes.js";
import { focusedPane, go, isHand, S } from "./main.js";

/** The agents that crates/pytty-read knows. */
const AGENTS = { claude: "Claude", codex: "Codex", agy: "Antigravity", antigravity: "Antigravity" };
/** By pane: `{ view, live }`. The one of a pane that does not show stays for its next time. */
const open = new Map();
const KEPT = 6;
/** The code of the view, which only a page with an agent loads. */
let code = null;
let loading = null;
let onToggle = null;

export const setOnReadingToggle = (fn) => { onToggle = fn; };

export const agentOf = (pane) => AGENTS[pane?.agent];

/** The same after a restart of the server. A number of a pane is only for a while. */
const keyOf = (pane) => `read:${pane.machine ?? ""}/${pane.session ?? `pane-${S.server}-${pane.id}`}`;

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
    if (pane || !S.row.some((place) => place.pane === id)) { each.view.close(); open.delete(id); }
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

/** The field for a message on a computer; a phone has its own below the panes. */
function field(pane, { view, agent }) {
  const area = el("textarea", { rows: 1, placeholder: `Message to ${AGENTS[agent]}`, ariaLabel: `Message to ${AGENTS[agent]}` });
  const resize = () => { area.style.height = "auto"; area.style.height = `${Math.min(200, area.scrollHeight + 2)}px`; };
  const submit = (now = false) => {
    if (!area.value) {
      if (now) send("read_send_now", { pane });
      return;
    }
    if (!connected()) { toast("No connection: send the message again"); return; }
    send("compose", { pane, text: area.value, submit: true, now });
    view.sent(area.value);
    area.value = "";
    resize();
  };
  area.oninput = resize;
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
    sendFiles(files, pane);
  });
  const attach = el("button.attach", { ariaLabel: "Send Files", title: "Send Files", onclick: () => chooseFiles((files) => sendFiles(files, pane)) }, icon("list-add"));
  const sendBtn = el("button.send", { ariaLabel: "Send", title: "Send", onclick: () => submit(false) }, icon("go-up"));
  return el("div.write", {}, el("div.write-box", {}, attach, area, sendBtn));
}
