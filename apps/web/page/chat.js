// The conversation of an agent as a chat, over its pane on a phone.

import { $, el, icon, iconButton } from "./dom.js";
import { send } from "./link.js";
import { focusedPane, isHand, S } from "./main.js";

/** The user wants the chat for panes that can have it. */
let wanted = false;
/** The pane whose conversation the server sends. */
let open = null;
let view = null;
const UNKNOWN = "Codex does not show which conversation this is. "
  + "Add thread-id to its status line: /statusline in Codex.";
/** The tools that wait for their result, by id. */
const tools = new Map();

/** The agents whose conversations the server can read, with their names. */
const AGENTS = { claude: "Claude", codex: "Codex", agy: "Antigravity", antigravity: "Antigravity" };
const agentName = () => AGENTS[focusedPane()?.agent];

/** Only those of its own computer. */
function hasChat() {
  const machine = S.machines.find((each) => each.active);
  return isHand() && !!agentName() && (!machine || machine.link === "here");
}

export function chatButton() {
  if (!hasChat()) return null;
  return iconButton("chat", wanted ? "Show the Terminal" : "Show as a Chat", toggle, wanted ? ".on" : "");
}

function toggle() {
  wanted = !wanted;
  showChat();
}

/** After a change of the focus, of the agent or of the connection. */
export function showChat(again = false) {
  const pane = wanted && hasChat() ? S.focus : null;
  if (pane !== open || (again && pane !== null)) {
    if (open !== null || pane !== null) send("chat", { pane: pane ?? open, open: pane !== null });
    open = pane;
    view?.remove();
    view = null;
    tools.clear();
    if (pane !== null) {
      view = el("div", { id: "chat", role: "log", ariaLabel: "Conversation" },
        el("div.messages"), el("div.state"));
      $("area").append(view);
    }
  }
  $("top").querySelector(".icon[style*='chat']")?.parentElement.classList.toggle("on", wanted);
  if (view) state();
}

/** What the agent does now. Its questions are on its screen, not in the conversation. */
function state() {
  const now = focusedPane()?.state;
  const line = view.querySelector(".state");
  if (line.dataset.now === String(now)) return;
  line.dataset.now = String(now);
  if (now === "blocked") {
    line.replaceChildren(el("button.pill.suggested", { onclick: toggle }, `${agentName() ?? "The agent"} asks something: show the terminal`));
  } else {
    line.replaceChildren(...(now === "working" ? [el("span.mark.working", {}, "Working…")] : []));
  }
  if (now === "blocked" || now === "working") follow(true);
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
    list.replaceChildren(...(items.length ? [] : [el("p.none", {}, unknown ? UNKNOWN : "No messages yet")]));
  } else if (items.length) {
    list.querySelector(".none")?.remove();
  }
  for (const item of items) {
    const element = draw(item);
    if (element) list.append(element);
  }
  follow(stays);
}

function draw(item) {
  if (item.is === "me") return el("div.me", {}, item.text);
  if (item.is === "agent") return el("div.agent", {}, markdown(item.text));
  if (item.is === "thought") return fold("thought", [el("b", {}, "Thought")], item.text);
  if (item.is === "tool") {
    const box = fold("tool", [el("b", {}, item.name), el("span", {}, item.about)], item.text);
    tools.set(item.id, box);
    return box;
  }
  const tool = tools.get(item.id);
  tools.delete(item.id);
  if (!tool) return null;
  tool.classList.toggle("failed", item.error);
  if (item.text) tool.append(el("pre", {}, item.text));
  return null;
}

const fold = (kind, title, text) =>
  el(`details.${kind}`, {}, el("summary", {}, icon("go-next"), ...title), el("pre", {}, text));

// Markdown, as much as agents use. It makes elements and never HTML from text: a conversation can
// have text from anywhere.

const INLINE = /(`+)(.+?)\1|\*\*(.+?)\*\*|\*([^\s*](?:[^*]*[^\s*])?)\*|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s<>`"')\]]+[^\s<>`"')\].,;:!?])/;

function inline(text) {
  const parts = [];
  for (let rest = text; rest;) {
    const found = INLINE.exec(rest);
    if (!found) { parts.push(rest); break; }
    if (found.index) parts.push(rest.slice(0, found.index));
    const [all, , code, bold, slanted, name, address, bare] = found;
    if (code !== undefined) parts.push(el("code", {}, code));
    else if (bold !== undefined) parts.push(el("b", {}, inline(bold)));
    else if (slanted !== undefined) parts.push(el("i", {}, inline(slanted)));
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
