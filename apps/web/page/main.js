// pytty in a browser: the state of the server's window, and everything around the panes.

import { $, ask, closeMenu, dialog, el, icon, iconButton, menu, onDialogClosed, toast } from "./dom.js";
import { connect, connected, get, send } from "./link.js";
import * as panes from "./panes.js";
import { focusInput, startInput } from "./input.js";
import { keepDraft, paintTitle, showHand, startHand } from "./hand.js";
import { showScroll } from "./scroll.js";
import { update } from "./keep.js";
import { copy, copyNext, paste, readClipboard } from "./clipboard.js";
import { agentOf, readAgain, readNews, reads, setOnReadingToggle, showReading, toggleReading } from "./reading.js";

/** The state of the server's window. */
export const S = {};
/** A phone: one pane, and touch in place of a mouse and a keyboard. */
const phone = matchMedia("(pointer: coarse) and (max-width: 760px), (pointer: coarse) and (max-height: 500px)");
export const isHand = () => phone.matches;

/** Paste stays here, and Copy starts here: after a way to the server the browser would not give the
 * clipboard. */
export function run(id, pane = S.focus) {
  if (id === "paste") return paste(pane);
  if (id.startsWith("copy")) copyNext();
  send("do", { id, pane });
}
export const go = (pane) => { send("go", { pane }); closeDrawer(); focusInput(); };

/** What the next visit can start with, before the server says anything. */
function keep(key, value) {
  try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* A private window has no room. */ }
}
function lastVisit(key) {
  try { return JSON.parse(localStorage.getItem(key)); } catch { return null; }
}

const light = matchMedia("(prefers-color-scheme: light)");
const lookKey = () => (light.matches ? "look-light" : "look-dark");

let sentView = "";
function sendView() {
  const area = $("area");
  if (!panes.ready || !S.look || !area.clientWidth) return;
  const screen = `${innerWidth}x${visualViewport.height}`;
  let size = { width: area.clientWidth, height: area.clientHeight };
  if (S.layout) {
    keep("view", { screen, size });
  } else {
    // The bars are not there yet: the terminals would get one size now and another one soon.
    const last = lastVisit("view");
    if (last?.screen !== screen) return;
    ({ size } = last);
  }
  const { cell, scale } = panes.view();
  const view = { ...size, cell, scale, one: isHand(), dark: !light.matches };
  if (!connected() || JSON.stringify(view) === sentView) return;
  sentView = JSON.stringify(view);
  send("view", view);
}

// Menus

async function actionItems(ids, pane = S.focus) {
  const all = await get("actions", { pane });
  return ids.map((id) => {
    if (typeof id !== "string" || id === "-") return id;
    const action = all[id];
    if (!action) return null;
    const toggles = /^(toggle_(zoom|sidebar|timestamps|composer)|pin_pane|copy_mode)$/.test(id);
    return {
      title: action.title, on: action.on, keys: isHand() ? null : action.keys,
      checked: toggles ? action.checked : undefined, run: () => { run(id, pane); focusInput(); },
    };
  });
}

/** Changes between the terminal of an agent and its conversation. */
function readButton() {
  const pane = focusedPane();
  if (!agentOf(pane)) return [];
  const now = reads(pane);
  return [iconButton("chat", now ? "Show the Terminal" : "Show the Conversation", () => toggleReading(), now ? ".on" : "")];
}

const newAgent = () => { send("new_agent", { pane: S.focus }); closeDrawer(); focusInput(); };

async function mainMenu(event) {
  const place = event.currentTarget.getBoundingClientRect();
  const agent = S.new_agent ? { title: "New Agent", run: newAgent } : null;
  const items = isHand()
    ? ["new_tab", agent, "new_space", "-", "find", "command_palette", "show_activity", "-",
      "increase_font_size", "decrease_font_size", "-", "undo_close", "close_tab", "-", "preferences"]
    : ["new_tab", agent, "new_space", "-", "split:right", "split:down", "toggle_zoom", "zoom_pane_group", "pin_pane", "-",
      "find", "show_activity", "command_palette", "toggle_fullscreen", "toggle_sidebar", "toggle_agents_sort", "-",
      "preferences", "show_shortcuts_overlay"];
  menu(await actionItems(items), place.right, place.bottom + 4, true);
}

export async function paneMenu(event, pane) {
  const { clientX, clientY } = event;
  menu(await actionItems(["copy", "copy_last_command", "paste", "select_all", "-", "split:right", "split:down", "toggle_zoom",
    "zoom_pane_group", "pin_pane", "-", "scroll_to_prompt:-1", "-", "clear_scrollback", "reset_terminal", "-", "close_pane"], pane),
  clientX, clientY);
}

async function tabMenu(event, tab) {
  event.preventDefault();
  const { clientX, clientY } = event;
  const rename = {
    title: "Rename Tab…",
    run: async () => {
      const name = await ask({ title: "Rename Tab", text: "An empty name follows the program.", value: tab.name ?? "", confirm: "Rename" });
      if (name !== null) send("name_tab", { tab: tab.id, name });
    },
  };
  const spaces = S.spaces.filter((space) => !space.active)
    .map((space) => ({ title: space.name, run: () => send("tab_to_space", { tab: tab.id, space: space.id }) }));
  const machines = S.machines.filter((machine) => !machine.active)
    .map((machine) => ({ title: machine.name, run: () => send("tab_to_machine", { tab: tab.id, name: machine.id }) }));
  menu([rename, "-", ...await actionItems(["move_tab:-1", "move_tab:1", "move_tab_to_first", "move_tab_to_last"], tab.pane), "-",
    ...(spaces.length ? [{ label: "Move to Space" }, ...spaces, "-"] : []),
    ...(machines.length ? [{ label: "Move to Machine" }, ...machines, "-"] : []),
    ...await actionItems(["close_tab", "undo_close"], tab.pane)], clientX, clientY);
}

export async function renameSpace(id) {
  const space = S.spaces.find((space) => space.id === id);
  if (!space) return;
  const name = await ask({ title: "Rename Space", text: "An empty name follows the directory.", value: space.name, confirm: "Rename" });
  if (name !== null) send("name_space", { space: id, name });
}

function spaceMenu(event, space, index) {
  event.preventDefault();
  menu([
    { title: "Rename Space…", run: () => renameSpace(space.id) }, "-",
    { title: "Move Up", on: index > 0, run: () => send("move_space", { space: space.id, index: index - 1 }) },
    { title: "Move Down", on: index < S.spaces.length - 1, run: () => send("move_space", { space: space.id, index: index + 1 }) }, "-",
    { title: "Close Space", run: () => send("close_space", { space: space.id }) },
  ], event.clientX, event.clientY);
}

// Dragging of tabs, agents and spaces

let dragged = null;

function dragSource(element, what) {
  element.draggable = !isHand();
  element.ondragstart = (event) => {
    dragged = what;
    event.dataTransfer.effectAllowed = "move";
    event.dataTransfer.setData("text/plain", "");
  };
  element.ondragend = () => { dragged = null; };
}

function dropTarget(element, takes, drop) {
  element.ondragover = (event) => {
    if (!dragged || !takes(dragged)) return;
    event.preventDefault();
    element.classList.add("drop");
  };
  element.ondragleave = () => element.classList.remove("drop");
  element.ondrop = (event) => {
    event.preventDefault();
    element.classList.remove("drop");
    drop(dragged);
    dragged = null;
  };
}

// The top row

const marks = {
  blocked: ["dialog-question", "Waiting for you"], error: ["dialog-error", "Failed"],
  done: ["object-select", "Done"], working: ["content-loading", "Working"],
};

function drawTop() {
  const top = $("top");
  if (isHand()) return drawHandTop(top);
  const tabs = el("div#tabs", { role: "tablist" });
  tabs.id = "tabs";
  for (const tab of S.tabs) {
    const mark = tab.state && marks[tab.state];
    const symbol = mark && icon(mark[0], `.mark.${tab.state}`);
    if (symbol) symbol.title = mark[1];
    const urgent = !tab.active && ["blocked", "error", "done"].includes(tab.state);
    const close = iconButton("window-close", "Close Tab", (event) => { event.stopPropagation(); run("close_tab", tab.pane); }, ".close");
    const element = el(`div.tab${tab.active ? ".active" : ""}${urgent ? ".urgent" : ""}`, {
      role: "tab", ariaSelected: String(tab.active), title: tab.title,
      onpointerdown: (event) => { if (event.button === 0 && !event.target.closest(".close")) { send("tab", { tab: tab.id }); } },
      onclick: () => focusInput(),
      onauxclick: (event) => { if (event.button === 1) run("close_tab", tab.pane); },
      oncontextmenu: (event) => tabMenu(event, tab),
    }, symbol, el("span.title", {}, tab.title), close);
    dragSource(element, { tab: tab.id });
    dropTarget(element, (d) => d.tab && d.tab !== tab.id, (d) => send("move_tab", { tab: d.tab, target: tab.id }));
    tabs.append(element);
  }
  const old = $("tabs")?.scrollLeft ?? 0;
  top.replaceChildren(
    iconButton("sidebar-show", S.sidebar.shown ? "Hide Spaces" : "Show Spaces", () => run("toggle_sidebar"), S.sidebar.shown ? ".on" : ""),
    iconButton("folder-new", "New Space", () => { run("new_space"); focusInput(); }),
    iconButton("tab-new", "New Tab", () => { run("new_tab"); focusInput(); }),
    ...readButton(),
    ...(S.new_agent ? [iconButton("list-add", "New Agent", newAgent)] : []),
    tabs,
    el("button.flat", { title: "Activity", ariaLabel: "Activity", tabIndex: -1, onclick: () => palette("activity") },
      el("span", { id: "count" }, String(S.tabs.length))),
    iconButton("open-menu", "Main Menu", mainMenu),
  );
  tabs.scrollLeft = old;
  const active = tabs.querySelector(".active");
  if (active && S.scrolledTo !== S.focus) { active.scrollIntoView({ block: "nearest", inline: "nearest" }); S.scrolledTo = S.focus; }
}

/** The two lines of the title of a phone, for a place in the row of the panes. */
export function placeText(at) {
  const place = S.row[at];
  const machine = S.machines.find((machine) => machine.active)?.name;
  return [place?.title ?? "pytty",
    [machine, place?.space, S.row.length > 1 ? `${at + 1}/${S.row.length}` : null].filter(Boolean).join(" · ")];
}

function drawHandTop(top) {
  const [title, about] = placeText(S.row.findIndex((place) => place.pane === S.focus));
  const waits = S.agents.some((agent) => agent.urgent && agent.pane !== S.focus);
  const lists = iconButton("sidebar-show", "Machines, spaces and agents", openDrawer, waits ? ".on" : "");
  top.replaceChildren(lists,
    el("div", { id: "place", onclick: openDrawer }, el("b", {}, title), el("small", {}, about)),
    ...readButton(),
    ...(S.new_agent ? [iconButton("list-add", "New Agent", newAgent)] : []),
    iconButton("tab-new", "New Terminal", () => run("new_tab")),
    iconButton("open-menu", "Main Menu", mainMenu));
  paintTitle();
}

// The sidebar

export function openDrawer() { $("sidebar").classList.add("open"); $("shade").hidden = false; document.activeElement?.blur(); }
export function closeDrawer() { $("sidebar").classList.remove("open"); $("shade").hidden = true; }

function symbol(state) {
  const about = state && S.look.states[state];
  const element = el("span.symbol", { title: about?.title ?? "" }, about?.symbol ?? "");
  if (about) element.style.color = about.color;
  return element;
}

const heading = (text, button) => el("div.heading", {}, text, button);

function drawSidebar() {
  const bar = $("sidebar");
  bar.hidden = !isHand() && !S.sidebar.shown;
  $("sidebar-grip").hidden = bar.hidden;
  bar.style.width = isHand() ? "" : `${S.sidebar.width}px`;
  $("sidebar-grip").style.left = `${S.sidebar.width}px`;
  if (bar.hidden) return;
  const scrolled = Object.fromEntries([...bar.querySelectorAll(".list")].map((list) => [list.dataset.list, list.scrollTop]));
  const parts = [];
  if (S.cluster_problem) parts.push(el("div.problem", { role: "status" }, `Tabs are not shared: ${S.cluster_problem}`));
  if (S.machines.length) {
    const rows = S.machines.map((machine) => {
      const there = machine.link === "here" || machine.link === "connected";
      const row = el(`div.row${machine.active ? ".active" : ""}`, {
        title: machine.error ? `${machine.name}\n${machine.error}` : machine.name, onclick: () => { send("machine", { name: machine.id }); focusInput(); },
      }, symbol(machine.state), el(`span.name${there ? "" : ".dim"}`, {}, machine.name),
      el("span.about", {}, { offline: "offline", refused: "refused", connecting: "..." }[machine.link] ?? ""));
      dropTarget(row, (d) => d.tab && !machine.active, (d) => send("tab_to_machine", { tab: d.tab, name: machine.id }));
      return row;
    });
    parts.push(heading("machines"), el("div.list.machines", { "data-list": "machines" }, rows), el("div.rule"));
  }
  const spaces = S.spaces.map((space, index) => {
    const row = el(`div.row${space.active ? ".active" : ""}`, {
      title: space.name, onclick: () => { send("space", { space: space.id }); if (!isHand()) focusInput(); },
      ondblclick: () => renameSpace(space.id), oncontextmenu: (event) => spaceMenu(event, space, index),
    }, symbol(space.state), el("span.name", {}, el("span.dim", {}, `${space.number} `), space.name));
    dragSource(row, { space: space.id });
    dropTarget(row, (d) => (d.tab && !space.active) || (d.space && d.space !== space.id), (d) =>
      (d.tab ? send("tab_to_space", { tab: d.tab, space: space.id }) : send("move_space", { space: d.space, index })));
    return row;
  });
  // The rows of a phone are higher, and its divider does not move.
  const share = isHand() ? 400 : S.sidebar.split;
  const part = (grow, ...children) => {
    const box = el("div.part", {}, ...children);
    box.style.flex = `${grow} 1 0`;
    return box;
  };
  parts.push(part(share, heading("spaces", isHand()
    ? el("button", { onclick: () => { run("new_space"); closeDrawer(); } }, "+ new")
    : el("button", { title: "New Space", ariaLabel: "New Space", tabIndex: -1, onclick: () => { run("new_space"); focusInput(); } }, "+")),
    el("div.list.spaces", { "data-list": "spaces" }, spaces)), el("div.rule.split"));
  const priority = S.sort === "priority";
  let tierAt = -1;
  if (priority) {
    let lastUrgent = -1;
    for (let i = S.agents.length - 1; i >= 0; i--) {
      if (S.agents[i].heading === undefined && S.agents[i].urgent) { lastUrgent = i; break; }
    }
    if (lastUrgent >= 0 && lastUrgent + 1 < S.agents.length
        && S.agents[lastUrgent + 1].heading === undefined && !S.agents[lastUrgent + 1].urgent) {
      tierAt = lastUrgent + 1;
    }
  }
  const agents = [];
  S.agents.forEach((agent, index) => {
    if (agent.heading !== undefined) {
      agents.push(el("div.row.none", { onclick: () => agent.space && send("space", { space: agent.space }) }, agent.heading));
      return;
    }
    if (index === tierAt) agents.push(el("div.tier"));
    const state = S.look.states[agent.state].title;
    let texts;
    if (!priority) {
      texts = [el("div.name", {}, agent.name, el("span.soft", {}, ` · ${agent.about}`)), agent.title ? el("div.two", {}, agent.title) : null];
    } else if (agent.title) {
      texts = [el("div.name.two", {}, agent.title), el("div.about", {}, `${agent.name} · ${agent.about}`)];
    } else {
      texts = [el("div.line", {}, el("span.name", {}, agent.name), el("span.about", {}, agent.about))];
    }
    const row = el(`div.row${agent.pane === S.focus ? ".active" : ""}${agent.urgent ? ".urgent" : ""}`, {
      title: `${agent.place}\n${agent.program}\n${state}`, onclick: () => go(agent.pane),
    }, symbol(agent.state), el("div.texts", {}, texts));
    if (agent.tab) dragSource(row, { tab: agent.tab });
    agents.push(row);
  });
  if (!agents.length) agents.push(el("div.row.none", {}, "no agents"));
  parts.push(part(1000 - share, heading("agents", el("button", { ariaLabel: "Order of agents", onclick: () => run("toggle_agents_sort") }, S.sort)),
    el(`div.list.agents${priority ? ".priority" : ""}`, { "data-list": "agents" }, agents)));
  bar.replaceChildren(...parts);
  bar.querySelectorAll(".list").forEach((list) => { list.scrollTop = scrolled[list.dataset.list] ?? 0; });
}

$("sidebar-grip").onpointerdown = (event) => {
  const grip = event.currentTarget;
  grip.setPointerCapture(event.pointerId);
  grip.onpointermove = (move) => send("sidebar", { width: Math.max(140, Math.min(960, Math.round(move.clientX), innerWidth - 241)) });
  grip.onpointerup = () => { grip.onpointermove = null; };
};
// The divider between the spaces and the agents. The sidebar holds the pointer, because each
// change of the state draws the divider again.
$("sidebar").addEventListener("pointerdown", (event) => {
  const rule = event.target.closest(".rule.split");
  if (event.button !== 0 || !rule) return;
  event.preventDefault();
  const bar = event.currentTarget;
  const start = event.clientY;
  const grab = start - rule.getBoundingClientRect().top;
  let dragged = false;
  bar.setPointerCapture(event.pointerId);
  bar.onpointermove = (move) => {
    dragged ||= Math.abs(move.clientY - start) >= 4;
    if (!dragged) return;
    const top = bar.querySelector(".part").getBoundingClientRect().top;
    const share = ((move.clientY - grab - top) * 1000) / (bar.getBoundingClientRect().bottom - top - 1);
    send("sidebar", { split: Math.max(0, Math.round(share)) });
  };
  bar.onpointerup = bar.onpointercancel = () => { bar.onpointermove = null; };
});
$("sidebar").addEventListener("dblclick", (event) => {
  // The target is the sidebar, which held the pointer.
  if (document.elementFromPoint(event.clientX, event.clientY)?.closest(".rule.split")) send("sidebar", { split: null });
});
$("shade").onclick = closeDrawer;

// Dialogs

function marked(title, matched) {
  const hits = new Set(matched);
  return [...title].map((c, i) => (hits.has(i) ? el("b", {}, c) : c));
}

/** The command palette, or the list of the activity. */
export function palette(kind) {
  const field = el("input.entry", { type: "search", ariaLabel: "Search", placeholder: kind === "palette" ? "Search commands, tabs, profiles and colour schemes" : "Search activity" });
  const list = el("ul", { role: "listbox" });
  const box = dialog("palette", field, list);
  let items = [];
  let at = 0;
  let asked = 0;
  const select = (index) => {
    at = Math.max(0, Math.min(items.length - 1, index));
    [...list.children].forEach((row, i) => row.classList.toggle("on", i === at));
    list.children[at]?.scrollIntoView({ block: "nearest" });
  };
  const choose = (item) => {
    if (!item?.on) return;
    box.close();
    send("run", { id: item.id });
  };
  const search = async () => {
    asked += 1;
    const now = asked;
    const found = await get(kind, { query: field.value });
    if (now !== asked) return;
    items = found;
    list.replaceChildren(...items.map((item, index) => el(`li${item.on ? "" : ".off"}`, {
      role: "option", onpointermove: () => { if (at !== index) select(index); }, onclick: () => choose(item),
    }, el("div", {}, el("span", {}, marked(item.title, item.matched)), el("small", {}, item.about)),
    item.keys && !isHand() ? el("kbd", {}, item.keys) : null)));
    if (!items.length) list.append(el("li.off", {}, kind === "palette" ? "No results" : "Nothing waits for you"));
    select(0);
  };
  field.oninput = search;
  field.onkeydown = (event) => {
    const step = { ArrowDown: 1, ArrowUp: -1, PageDown: 8, PageUp: -8 }[event.key];
    if (step) select(at + step);
    else if (event.key === "Enter") choose(items[at]);
    else return;
    event.preventDefault();
  };
  search();
}

async function shortcuts() {
  const groups = await get("overlay");
  const box = dialog("wide.shortcuts", el("header", {}, el("span.flat"), el("h2", {}, "Keyboard Shortcuts"),
    iconButton("window-close", "Close", () => box.close())),
  el("section", {}, groups.map((group) => el("div.group", {}, el("h3", {}, group.title),
    group.items.map((item) => el("div.item", {}, item.title, el("span", {}, [...item.chords, ...item.sequences].slice(0, 2)
      .flatMap((keys) => [el("kbd", {}, keys), " "]))))))));
}

function settings() {
  const content = el("section");
  const search = el("input.entry", { type: "search", placeholder: "Search settings", ariaLabel: "Search settings" });
  const box = dialog("wide.settings", el("header", {}, search, el("h2", {}, "Settings"),
    iconButton("window-close", "Close", () => box.close())), content);
  const set = (key, value) => { send("option", { key, value }); };
  const control = ({ key, kind, value, default: usual, title }) => {
    const about = { ariaLabel: title };
    const written = (text) => (text === "" ? null : text);
    if (kind.type === "switch") return el("input", { ...about, type: "checkbox", checked: value === true, onchange: (e) => set(key, e.target.checked) });
    if (kind.type === "choice") {
      const choices = kind.choices.some((choice) => choice.value === value) ? kind.choices : [{ value: "", title: "Default" }, ...kind.choices];
      const select = el("select", { ...about, onchange: (e) => set(key, written(e.target.value)) },
        choices.map((choice) => el("option", { value: choice.value }, choice.title)));
      select.value = value ?? "";
      return select;
    }
    const placeholder = usual === null || usual === undefined ? "Default" : String(usual);
    if (kind.type === "number") {
      return el("input.entry", { ...about, type: "number", min: kind.min, max: kind.max, step: kind.step, value: value ?? "", placeholder,
        onchange: (e) => set(key, e.target.value === "" ? null : Number(e.target.value)) });
    }
    if (kind.type === "list") {
      return el("input.entry", { ...about, value: (value ?? []).join(", "), placeholder: "a, b",
        onchange: (e) => set(key, e.target.value.split(",").map((part) => part.trim()).filter(Boolean)) });
    }
    return el("input.entry", { ...about, value: value ?? "", placeholder, onchange: (e) => set(key, written(e.target.value)) });
  };
  const fill = async () => {
    const query = search.value;
    const options = await get("options", { query });
    if (query !== search.value) return;
    const sections = Map.groupBy(options, (option) => option.section);
    content.replaceChildren(...[...sections].flatMap(([name, list]) => [el("h3", {}, name || "General"),
      el("div.card", {}, list.map((option) => el("div.option", {}, el("div", {}, option.title, option.help ? el("small", {}, option.help) : null), control(option))))]));
  };
  search.oninput = fill;
  fill();
}

export function find(pane) {
  document.querySelector(".find")?.remove();
  const field = el("input.entry", { ariaLabel: "Find", placeholder: "Find" });
  const count = el("output");
  const toggle = (text, title) => el("button.flat", { title, ariaLabel: title, onclick: (event) => { event.currentTarget.classList.toggle("on"); search(); } }, text);
  const regex = toggle(".*", "Regular Expression");
  const letters = toggle("Aa", "Match Case");
  const close = () => { send("find", { pane, query: "" }); box.remove(); focusInput(); };
  const search = () => send("find", { pane, query: field.value, regex: regex.classList.contains("on"), case: letters.classList.contains("on") });
  const box = el("div.find", { "data-pane": pane }, field, count, regex, letters,
    iconButton("go-up", "Previous Match", () => run("find_previous", pane)), iconButton("go-down", "Next Match", () => run("find_next", pane)),
    iconButton("window-close", "Close", close));
  box.onkeydown = (event) => {
    if (event.key === "Escape") close();
    else if (event.key === "Enter") run(event.shiftKey ? "find_next" : "find_previous", pane);
    else return;
    event.preventDefault();
  };
  field.oninput = search;
  $("area").append(box);
  field.focus();
}

function found({ status }) {
  const count = document.querySelector(".find output");
  if (!count) return;
  if (status.error) count.textContent = "bad pattern";
  else if (!status.total) count.textContent = status.complete ? "no match" : "…";
  else count.textContent = `${(status.selected ?? 0) + 1} of ${status.total}${status.complete ? "" : "+"}`;
}

// Messages of the server

let moving = null;
const messages = {
  state({ state }) {
    if (S.server && state.server && state.server !== S.server) {
      // pytty started again, perhaps as another version with another page.
      renew();
      return;
    }
    Object.assign(S, state);
    draw(state);
  },
  toast({ text, stays, space }) {
    moving?.remove();
    moving = null;
    const box = toast(text, space ? { title: "Show", run: () => send("space", { space }) } : null);
    if (stays) moving = box;
  },
  async alert({ title, text }) { await ask({ title, text, cancel: null, confirm: "Close" }); },
  gone: ({ pane }) => panes.gone(pane),
  copy: ({ text }) => copy(text),
  paste: ({ pane }) => paste(pane),
  read_clipboard: readClipboard,
  async ask_paste({ pane, text }) {
    const lines = text.trimEnd().split("\n").length;
    if (await ask({ title: "Paste This Text?", text: `${lines} lines can run as commands:\n\n${text.slice(0, 400)}`, confirm: "Paste" })) {
      send("paste", { pane, text, sure: true });
    }
  },
  async ask_close({ id, heading, body, confirm }) {
    send("confirm", { id, yes: !!await ask({ title: heading, text: body, confirm, danger: true }) });
  },
  async ask_move({ tab, name, question }) {
    if (await ask({ title: "Move the Tab?", text: question, confirm: "Move" })) send("tab_to_machine", { tab, name, sure: true });
  },
  ui({ ui, space }) {
    if (ui === "palette" || ui === "activity") palette(ui);
    else if (ui === "shortcuts") shortcuts();
    else if (ui === "rename_space") renameSpace(space);
    else settings();
  },
  read: readNews,
  read_older: readNews,
  read_status: readNews,
  read_text: readNews,
  read_link: readNews,
  read_box: readNews,
  read_box_done: readNews,
  show_find: ({ pane }) => find(pane),
  found,
  composer() { document.querySelector("#write textarea")?.focus(); },
  hover({ link }) { document.body.classList.toggle("on-link", link); },
  open: ({ url, pane }) => { window.open(panes.address(url, pane), "_blank", "noopener"); },
  fullscreen() {
    if (document.fullscreenElement) { document.exitFullscreen(); return; }
    document.documentElement.requestFullscreen?.().then(() => navigator.keyboard?.lock?.()).catch(() => {});
  },
  notify({ pane, title, body }) {
    if (!document.hidden && document.hasFocus() && pane === S.focus) return;
    if (globalThis.Notification?.permission !== "granted") return;
    const note = new Notification(title, { body, tag: String(pane) });
    note.onclick = () => { window.focus(); go(pane); note.close(); };
  },
};

function colours() {
  const { look } = S;
  const root = document.documentElement.style;
  // The bars go with the colours of the terminal, which can follow another screen than this one.
  const [r, g, b] = [1, 3, 5].map((at) => parseInt(look.background.slice(at, at + 2), 16));
  root.colorScheme = 0.3 * r + 0.59 * g + 0.11 * b < 128 ? "dark" : "light";
  root.setProperty("--term-bg", look.background);
  root.setProperty("--term-text", look.foreground);
  root.setProperty("--term-dim", look.dim);
  root.setProperty("--row", look.selected);
  root.setProperty("--row-text", look.selected_foreground);
  root.setProperty("--term-font", `"${(look.sidebar_font ?? "Adwaita Mono").replace(/["\\]/g, "")}"`);
  root.setProperty("--term-size", `${(look.sidebar_size * 96) / 72}px`);
}

function draw(changes) {
  if (!S.look || !S.layout) return;
  if (changes.look) {
    keep(lookKey(), S.look);
    colours();
    panes.useLook(S.look);
  }
  const has = (...keys) => keys.some((key) => key in changes);
  if (has("tabs", "row", "sidebar", "focus", "machines", "agents", "new_agent", "layout")) drawTop();
  if (has("machines", "spaces", "agents", "sort", "sidebar", "focus", "look")) drawSidebar();
  if (has("layout", "focus", "row", "look", "one_view")) {
    panes.arrange({ ...S.layout, order: S.row.map((place) => place.pane) }, S.focus, {
      go, run, barMenu: async (pane, event) => {
        const { clientX, clientY } = event;
        menu(await actionItems(["toggle_zoom", "zoom_pane_group", "pin_pane", "-", "close_pane"], pane), clientX, clientY);
      },
    });
    showHand();
    showReading();
  }
  // At the end: the bars above take room from the terminals.
  sendView();
  if (has("focus", "server")) {
    sessionStorage.setItem("server", S.server);
    sessionStorage.setItem("pane", S.focus);
  }
  if (has("scroll")) showScroll();
  if (has("sequence")) {
    $("sequence").hidden = !S.sequence;
    $("sequence").textContent = `${S.sequence} …`;
  }
  const title = S.tabs.find((tab) => tab.active)?.title ?? "pytty";
  const waiting = S.agents.filter((agent) => agent.urgent && agent.pane !== S.focus).length;
  document.title = waiting ? `(${waiting}) ${title}` : title;
  if (waiting) navigator.setAppBadge?.(waiting).catch(() => {}); else navigator.clearAppBadge?.().catch(() => {});
}

export const focusedPane = () => S.layout?.panes.find((pane) => pane.id === S.focus);

function shape() {
  document.body.classList.toggle("hand", isHand());
  $("hand").hidden = !isHand();
  closeDrawer();
  closeMenu();
  if (S.look) { panes.useLook(S.look); draw(S); }
  sendView();
}

/** The largest height of the page, by its width: the one without a keyboard. */
const tallest = {};
function fitKeyboard() {
  // The keyboard of an iPhone covers the page; the part above it is the visual viewport.
  // `innerHeight` can shrink with it, and a field can have the focus without a keyboard.
  const view = visualViewport;
  tallest[innerWidth] = Math.max(tallest[innerWidth] ?? 0, innerHeight, view.height);
  const covered = tallest[innerWidth] - view.height > 120;
  scrollTo(0, 0);
  document.body.classList.toggle("tight", covered && view.height < 260);
  const root = document.documentElement.style;
  if (covered) root.setProperty("--height", `${view.height}px`); else root.removeProperty("--height");
  root.setProperty("--bottom", covered ? "0px" : "env(safe-area-inset-bottom)");
  // The phone can also move the visual viewport down to show the field.
  root.setProperty("--top", covered ? `${view.offsetTop}px` : "0px");
}

/** The phone does not always tell when its keyboard is in place. */
function fitSoon() {
  fitKeyboard();
  for (const time of [100, 350, 700]) setTimeout(fitKeyboard, time);
}

function reload() {
  keepDraft();
  location.reload();
}

/** Loads the page again, with the files that the server has now. */
async function renew() {
  await update().catch(() => {});
  reload();
}

async function start() {
  onDialogClosed(focusInput);
  setOnReadingToggle(() => { drawTop(); showHand(); focusInput(); });
  panes.onMeasured(sendView);
  startInput();
  startHand();
  S.look = lastVisit(lookKey());
  if (S.look) colours();
  shape();
  const drawn = panes.start();
  connect({
    // After a sleep of the phone the page comes back to its pane, also when it was loaded again.
    place() {
      const [server, pane] = [S.server, S.focus].map((now, i) => now ?? sessionStorage.getItem(["server", "pane"][i]));
      return `?${server && pane ? `server=${server}&pane=${pane}` : ""}${light.matches ? "&light=1" : ""}`;
    },
    open() {
      $("lost").hidden = true;
      panes.forget();
      sentView = "";
      sendView();
      readAgain();
      if (document.hasFocus()) send("focus");
    },
    lost() { $("lost").hidden = false; },
    message(message) { messages[message.t]?.(message); },
    frame: panes.frame,
  });
  new ResizeObserver(sendView).observe($("area"));
  phone.addEventListener("change", shape);
  light.addEventListener("change", sendView);
  addEventListener("resize", () => { if (S.look && panes.useLook(S.look)) sendView(); });
  addEventListener("focus", () => { send("focus"); focusInput(); });
  addEventListener("blur", () => send("blur"));
  visualViewport.addEventListener("resize", fitKeyboard);
  visualViewport.addEventListener("scroll", fitKeyboard);
  document.addEventListener("focusin", fitSoon);
  document.addEventListener("focusout", fitSoon);
  $("text").addEventListener("input", fitKeyboard);
  addEventListener("pointerdown", () => {
    if (globalThis.Notification?.permission === "default") Notification.requestPermission();
  }, { once: true });
  await drawn;
  if (S.look) { panes.useLook(S.look); draw(S); sendView(); panes.warm(); }
  // Not at the same time: the browser would load the fonts two times.
  await panes.styled;
  if (await update().catch((error) => console.warn("no copy of the page:", error))) reload();
}

start().catch((error) => {
  $("lost").hidden = false;
  $("lost").textContent = `pytty did not start: ${error.message ?? error}`;
});
