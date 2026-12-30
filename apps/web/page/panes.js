// The panes: canvases that pytty's own renderer draws, their title bars, dividers and links.

import init, { add_font, Font, Pane, Screen, take_missing_text } from "../client/pytty_web_client.js";
import { $, el, icon, iconButton } from "./dom.js";
import { send } from "./link.js";

/** The contents of each pane, also of those that do not show now. */
const contents = new Map();
/** The canvases, by pane. */
const slots = new Map();
/** Canvases without a pane: a browser has room for few WebGL contexts, so they are used again. */
const spare = [];
const dirty = new Set();
let look = null;
let font = null;
let fontKey = "";
let cell = [8, 17];
let scale = 1;
let owed = 0;
let blinkOn = true;
let blinkTimer = 0;
export let layout = { panes: [], dividers: [] };

/** The sidebar and the title bars use the font of the terminal too. */
const FACES = { "AdwaitaMono-First": "400", "AdwaitaMono-Regular": "400", "AdwaitaMono-Bold": "700" };

function add(name, data) {
  add_font(name, new Uint8Array(data));
  if (FACES[name]) document.fonts.add(new FontFace("Adwaita Mono", data, { weight: FACES[name] }));
}

async function load(name, request) {
  const answer = await request;
  if (!answer.ok) return false;
  add(name, await answer.arrayBuffer());
  return true;
}

/** A font file of the page. */
const own = (name) => fetch(new URL(`../fonts/${name}.ttf`, import.meta.url));

/** The renderer and the most used characters of the regular font are there. */
export let ready = false;
/** What came from the server before that. */
let waiting = [];

export async function start() {
  // index.html asked for them first, before this script was there.
  const [wasm, first] = globalThis.early;
  await init({ module_or_path: wasm });
  add("AdwaitaMono-First", await (await first).arrayBuffer());
  ready = true;
  waiting.splice(0).forEach(frame);
}

let rest = "away";
let restCame;
/** The whole font is there, or it takes long. */
export const styled = new Promise((resolve) => { restCame = resolve; setTimeout(resolve, 10000); });
/** After the first picture, which has the other styles made from the regular one. */
async function loadRest() {
  rest = "comes";
  await Promise.all(["Regular", "Bold", "Italic", "BoldItalic"].map((style) =>
    load(`AdwaitaMono-${style}`, own(`AdwaitaMono-${style}`)).catch(() => false)));
  rest = "there";
  restCame();
  refont();
}

function refont() {
  for (const slot of [...slots.values(), ...spare]) slot.screen?.set_font(font);
  redraw();
}

const asked = new Set();
/** The families of the config that the page does not have come from the server. */
async function loadFamilies(families) {
  const wanted = families.filter((name) => name && !asked.has(name) && name !== "Adwaita Mono");
  wanted.forEach((name) => asked.add(name));
  const styles = ["Regular", "Bold", "Italic", "Bold Italic"];
  const found = await Promise.all(wanted.flatMap((name) => styles.map((style) =>
    load(`${name} ${style}`, fetch(`font?family=${encodeURIComponent(name)}&style=${encodeURIComponent(style)}`)))));
  if (found.some(Boolean)) { fontKey = ""; useLook(look); measured(); }
}

let measured = () => {};
export function onMeasured(run) { measured = run; }

export function useLook(now) {
  look = now;
  if (!ready) return false;
  const f = look.font;
  const key = JSON.stringify([f, look.padding, devicePixelRatio]);
  if (key === fontKey) return false;
  fontKey = key;
  scale = devicePixelRatio;
  const families = f.families.length ? f.families : ["Adwaita Mono"];
  font = new Font(families, f.size, f.weight, f.bold, f.features, f.line, f.cell, f.sprites);
  cell = [...font.cell_size(scale)];
  for (const slot of [...slots.values(), ...spare]) {
    slot.screen?.set_font(font);
    slot.size = "";
  }
  redraw();
  loadFamilies([...f.families, ...f.others]);
  return true;
}

export const view = () => ({ cell, scale });
export const cellSize = () => cell.map((v) => v / scale);

function redraw() {
  for (const pane of slots.keys()) dirty.add(pane);
  schedule();
}

/** Nerd Font icons: the page has a font for them. */
const ICONS = /[\ue000-\uf8ff\u{f0000}-\u{10ffff}]/u;

/** Text that no font of the page has: the server finds a font on its computer. */
async function loadMissing() {
  // The rest of the font can have it.
  if (rest !== "there") return;
  const texts = take_missing_text().filter((text) => !asked.has(text));
  if (!texts.length) return;
  texts.forEach((text) => asked.add(text));
  const others = texts.filter((text) => !ICONS.test(text));
  const found = await Promise.all(others.slice(0, 40).map((text) =>
    load(`missing ${text.codePointAt(0).toString(16)}`, fetch(`font?char=${encodeURIComponent([...text][0])}`))));
  if (others.length < texts.length && !asked.has("icons")) {
    asked.add("icons");
    found.push(await load("SymbolsNerdFont-Regular", own("SymbolsNerdFont-Regular")));
  }
  if (found.some(Boolean)) refont();
}

export function frame(data) {
  if (!ready) { waiting.push(data); return; }
  const id = Number(new DataView(data).getBigUint64(0, true));
  let pane = contents.get(id);
  if (!pane) contents.set(id, pane = new Pane());
  if (!pane.update(new Uint8Array(data, 8))) console.error("a broken frame of pane", id);
  owed += 1;
  dirty.add(id);
  blinkOn = true;
  schedule();
}

/** WebKit can show the picture before the last one until the next draw: an empty terminal after a
 * change of its size. So a pane that gets nothing new is drawn once more. */
const LATE = /AppleWebKit/.test(navigator.userAgent) && !/Chrom/.test(navigator.userAgent);
const repeated = new Set();
let scheduled = false;
function schedule() {
  if (scheduled) return;
  scheduled = true;
  requestAnimationFrame(() => { scheduled = false; draw(); });
}

function draw() {
  if (!font) return;
  const repeats = new Set([...repeated].filter((id) => !dirty.has(id)));
  repeated.clear();
  if (LATE) dirty.forEach((id) => repeated.add(id));
  for (const id of [...dirty, ...repeats]) {
    const slot = slots.get(id);
    const pane = contents.get(id);
    if (!slot || !pane || slot.strip) continue;
    const { canvas } = slot;
    const size = `${slot.width}x${slot.height}`;
    try {
      if (!slot.screen) {
        [canvas.width, canvas.height] = [slot.width, slot.height];
        slot.screen = new Screen(canvas, font, scale, Array(4).fill(look.padding));
      } else if (slot.size !== size) {
        [canvas.width, canvas.height] = [slot.width, slot.height];
        slot.screen.resize(slot.width, slot.height, scale);
      }
      slot.size = size;
      pane.show_cursor(blinkOn || !slot.blinks);
      slot.screen.draw(pane);
      canvas.style.visibility = "";
    } catch (error) {
      console.error("draw", error);
    }
  }
  dirty.clear();
  if (repeated.size) schedule();
  // The server sends no more frames than the browser draws.
  for (; owed > 0; owed -= 1) send("ack");
  loadMissing();
  if (slots.size && rest === "away") loadRest();
}

function blink() {
  const blinking = [...slots.entries()].filter(([, slot]) => slot.blinks && slot.focused);
  if (!blinking.length || !document.hasFocus()) { blinkOn = true; return; }
  blinkOn = !blinkOn;
  blinking.forEach(([id]) => dirty.add(id));
  schedule();
}
clearInterval(blinkTimer);
blinkTimer = setInterval(blink, 600);

/** The pane is closed. Only the server says so: it sends the rows that changed since its last frame,
 * also for a pane that did not show for a while, such as one of another machine. */
export function gone(id) {
  contents.get(id)?.free();
  contents.delete(id);
}

export function forget() {
  for (const pane of contents.values()) pane.free();
  contents.clear();
  waiting = [];
  owed = 0;
}

function newSlot() {
  const canvas = el("canvas");
  const veil = el("div.veil", { hidden: true });
  const links = el("div");
  const box = el("div.pane", {}, canvas, links, veil);
  return { box, canvas, veil, links, bar: null, screen: null, size: "" };
}

/** The first picture takes long, because the browser makes the shaders for it. So it is an empty
 * one, drawn while the page waits for the server. */
export function warm() {
  if (!font || slots.size || spare.length) return;
  const slot = newSlot();
  const nothing = new Pane();
  try {
    [slot.canvas.width, slot.canvas.height] = [64, 64];
    slot.screen = new Screen(slot.canvas, font, scale, Array(4).fill(look.padding));
    slot.screen.draw(nothing);
    spare.push(slot);
  } catch (error) {
    console.error("draw", error);
  }
  nothing.free();
}

/** The machine that a pane is on; `null` for the computer of the server. */
export const machine = (pane) => layout.panes.find((each) => each.id === pane)?.machine ?? null;

/** The address that opens a link in `pane`: its 127.0.0.1 is another computer for the browser. */
export function address(url, pane) {
  const local = /^http:\/\/(localhost|[^/:]*\.localhost|127(\.\d+){3}|0\.0\.0\.0|\[::1?\])([:/?#]|$)/i.test(url);
  return local ? `/open?url=${encodeURIComponent(url)}&machine=${encodeURIComponent(machine(pane) ?? "")}` : url;
}

function showLinks(slot, links, pane) {
  const key = JSON.stringify([links, slot.top, look.padding, cell, scale, slot.fit]);
  if (slot.linkKey === key) return;
  slot.linkKey = key;
  const [cw, ch] = cellSize().map((v) => v * slot.fit);
  const pad = look.padding * slot.fit;
  slot.links.replaceChildren(...(links ?? []).flatMap(({ url, cells }) =>
    cells.map(([row, first, last]) => {
      const link = el("a.link", { href: address(url, pane), target: "_blank", rel: "noopener", ariaLabel: url, draggable: false });
      Object.assign(link.style, {
        left: `${pad + first * cw}px`, top: `${slot.top + pad + row * ch}px`,
        width: `${(last - first + 1) * cw}px`, height: `${ch}px`,
      });
      return link;
    })));
}

let again = 0;
/** A terminal has one size, the one of the window that was used last. In another window it can be
 * too large for its place, and then shows smaller. The answer is the size in device pixels, or
 * `null` when it fits. For a moment after a change of this window it is the old size: no jump. */
function misfit(slot, pane, room) {
  const size = pane.grid?.map((cells, i) => Math.ceil(cells * cell[i] + 2 * Math.round(look.padding * scale)));
  if (!ready || !size || pane.strip || size.every((length, i) => length <= room[i])) {
    slot.since = 0;
    return null;
  }
  slot.since ||= performance.now();
  const wait = 300 - (performance.now() - slot.since);
  if (wait <= 0) return size;
  clearTimeout(again);
  again = setTimeout(() => arrange(...arranged), wait + 5);
  return null;
}

let arranged = null;
export function arrange(now, focus, actions) {
  arranged = [now, focus, actions];
  layout = now;
  const box = $("panes");
  const shown = new Set(now.panes.map((pane) => pane.id));
  for (const [id, slot] of slots) {
    if (shown.has(id)) continue;
    slots.delete(id);
    slot.box.remove();
    spare.push(slot);
  }
  const near = now.one ? now.order : null;
  const many = !now.one && now.panes.filter((pane) => !pane.strip).length > 1;
  for (const pane of now.panes) {
    let slot = slots.get(pane.id);
    if (!slot) {
      slot = spare.pop() ?? newSlot();
      slot.screen?.reset();
      // It has the picture of another pane until the first draw.
      slot.canvas.style.visibility = "hidden";
      slot.linkKey = null;
      slots.set(pane.id, slot);
      dirty.add(pane.id);
    }
    slot.box.dataset.pane = pane.id;
    if (!slot.box.isConnected) box.append(slot.box);
    const [x, y, w, h] = pane.rect;
    const place = near ? near.indexOf(pane.id) - near.indexOf(focus) : 0;
    slot.top = now.bars || pane.strip ? 25 : 0;
    Object.assign(slot.box.style, {
      left: `${x + place * w}px`, top: `${y}px`, width: `${w}px`, height: `${h}px`,
    });
    slot.strip = pane.strip;
    slot.box.className = `pane${pane.strip ? ` strip ${pane.strip}` : ""}`;
    slot.canvas.hidden = !!pane.strip;
    slot.canvas.style.top = `${slot.top}px`;
    slot.canvas.style.cursor = pane.pointer ?? "text";
    const room = [Math.round(w * scale), Math.round((h - slot.top) * scale)].map((v) => Math.max(1, v));
    const size = misfit(slot, pane, room) ?? room;
    slot.fit = Math.min(1, room[0] / size[0], room[1] / size[1]);
    slot.canvas.style.width = `${(size[0] / scale) * slot.fit}px`;
    slot.canvas.style.height = `${(size[1] / scale) * slot.fit}px`;
    if (slot.width !== size[0] || slot.height !== size[1]) {
      [slot.width, slot.height] = size;
      dirty.add(pane.id);
    }
    if (slot.blinks !== pane.blinks) dirty.add(pane.id);
    slot.blinks = pane.blinks;
    slot.focused = pane.id === focus;
    slot.veil.hidden = !many || slot.focused || !!pane.strip;
    slot.veil.style.top = `${slot.top}px`;
    slot.veil.style.opacity = look?.inactive ?? 0;
    showLinks(slot, pane.links, pane.id);
    bar(slot, pane, now.bars || !!pane.strip, actions);
  }
  dividers(now.dividers);
  schedule();
}

function bar(slot, pane, shows, actions) {
  const key = shows ? JSON.stringify([pane.title, pane.pinned, pane.strip]) : "";
  if (slot.barKey === key) return;
  slot.barKey = key;
  slot.bar?.remove();
  slot.bar = null;
  if (!shows) return;
  slot.bar = el("div.bar", {
    oncontextmenu: (event) => { event.preventDefault(); actions.barMenu(pane.id, event); },
    onclick: (event) => { if (event.target.closest("button") === null) actions.go(pane.id); },
  }, el("span.title", {}, pane.title),
  iconButton("view-pin", pane.pinned ? "Unpin Pane" : "Pin Pane", () => actions.run("pin_pane", pane.id), pane.pinned ? ".on" : ""),
  iconButton("window-close", "Close Pane", () => actions.run("close_pane", pane.id)));
  slot.box.prepend(slot.bar);
}

let dividerKey = "";
function dividers(list) {
  const key = JSON.stringify(list);
  if (key === dividerKey) return;
  dividerKey = key;
  $("panes").querySelectorAll(".divider").forEach((divider) => { if (!divider.dataset.held) divider.remove(); });
  for (const divider of list) {
    const [x, y, w, h] = divider.rect;
    const held = $("panes").querySelector(`.divider[data-split="${divider.split}"]`);
    const line = held ?? el(`div.divider.${divider.axis}`, { "data-split": divider.split }, divider.drag ? el("i") : null);
    Object.assign(line.style, { left: `${x}px`, top: `${y}px`, width: `${w}px`, height: `${h}px` });
    if (held) continue;
    $("panes").append(line);
    line.addEventListener("pointerdown", (event) => {
      if (!divider.drag) return;
      line.setPointerCapture(event.pointerId);
      line.dataset.held = "1";
      const [left, top, width, height] = divider.whole;
      line.onpointermove = (move) => {
        const area = $("panes").getBoundingClientRect();
        const ratio = divider.axis === "x"
          ? (move.clientX - area.left - left) / width : (move.clientY - area.top - top) / height;
        send("ratio", { split: divider.split, ratio });
      };
      line.onpointerup = () => { line.onpointermove = null; delete line.dataset.held; };
    });
  }
}

/** The pane under a pointer, with the place in device pixels from its terminal's corner. */
export function at(event, id) {
  const box = id ? slots.get(id)?.box : event.target.closest?.(".pane");
  const slot = box && slots.get(Number(box.dataset.pane));
  if (!slot || slot.strip) return null;
  const area = slot.canvas.getBoundingClientRect();
  const factor = slot.width / (area.width || 1);
  const x = (event.clientX - area.left) * factor;
  const y = (event.clientY - area.top) * factor;
  const pad = look.padding * scale;
  return {
    pane: Number(box.dataset.pane), x, y, inside: y >= 0,
    col: Math.max(0, Math.floor((x - pad) / cell[0])), row: Math.max(0, Math.floor((y - pad) / cell[1])),
  };
}

/** Where the cursor of a pane is on the page: a window of an input method opens there. */
export function cursorPlace(id) {
  const slot = slots.get(id);
  const at = contents.get(id)?.cursor();
  if (!slot || !at?.length) return null;
  const area = slot.canvas.getBoundingClientRect();
  const [cw, ch] = cellSize().map((v) => v * slot.fit);
  const pad = look.padding * slot.fit;
  return { x: area.left + pad + at[0] * cw, y: area.top + pad + at[1] * ch, height: ch };
}
