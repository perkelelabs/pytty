// A phone: swipes between the panes, keys for agents and shells, and a field for text.

import { $, el, icon } from "./dom.js";
import { chooseFiles, sendFiles } from "./files.js";
import { send } from "./link.js";
import * as panes from "./panes.js";
import { closeDrawer, focusedPane, isHand, placeText, run, S } from "./main.js";
import { eventContents, paste } from "./clipboard.js";
import { erase, press, typed } from "./input.js";
import { readJump, readSent } from "./reading.js";

/** Control and Alt of the row, for the next key. */
let latched = 0;

function latch(mods) {
  latched = mods;
  for (const button of document.querySelectorAll("#keys [data-mod]")) {
    button.ariaPressed = String(!!(mods & button.dataset.mod));
    button.classList.toggle("on", !!(mods & button.dataset.mod));
  }
}

/** A key with the modifiers that wait for it. */
function tap(code, mods = 0, text = null) {
  const all = mods | latched;
  latch(0);
  press(code, all, text);
}

/** A character of the row goes to the text that the user writes, or to the terminal. */
function type(text) {
  const field = $("text");
  if (!draft()) { typed(text); return; }
  field.setRangeText(text, field.selectionStart, field.selectionEnd, "end");
  changed({ target: field });
}

// The same row as in the iPhone app (KeyBar.swift): change both. The first ones show without a
// scroll. [text, name, what it does, class, modifier]
const KEYS = [
  ["←", "Left", () => tap("ArrowLeft")],
  ["↓", "Down", () => tap("ArrowDown")],
  ["↑", "Up", () => tap("ArrowUp")],
  ["→", "Right", () => tap("ArrowRight")],
  ["↵", "Enter", () => tap("Enter")],
  ["/", "/", () => type("/")],
  ["⌃C", "Control C", () => tap("KeyC", 2, "c")],
  ["ctrl", "Control", () => latch(latched ^ 2), "", 2],
  ["▲ me", "Previous message of mine", () => readJump(-1) || run("scroll_to_prompt:-1"), "message"],
  ["▼", "Next message of mine, or the end", () => readJump(1) || run("scroll_to_prompt:1"), "message"],
  ["esc", "Escape", () => tap("Escape")],
  ["tab", "Tab", () => tap("Tab")],
  ["⇧tab", "Shift Tab", () => tap("Tab", 1)],
  ["alt", "Option", () => latch(latched ^ 4), "", 4],
  ...["|", "~", "-", "_", "`"].map((text) => [text, text, () => type(text)]),
  ["⌫", "Backspace", () => tap("Backspace")],
];
const PASTE = ["Paste", "Paste", () => paste()];

const drafts = new Map();
let draftOf = null;

/** A button of the key row: the field for text keeps the focus, so the keyboard stays. */
function key([text, name, act, extra, mod]) {
  const button = el(`button${extra ? `.${extra}` : ""}`, { ariaLabel: name, tabIndex: -1 }, text);
  if (mod) { button.dataset.mod = mod; button.ariaPressed = "false"; }
  const repeats = /^[↑↓←→⌫]$/.test(text);
  let repeat = 0;
  let repeated = false;
  // No preventDefault here: WebKit then sends no click.
  button.addEventListener("pointerdown", () => {
    repeated = false;
    if (repeats) repeat = setTimeout(() => { repeated = true; act(); repeat = setInterval(act, 70); }, 400);
  });
  const stop = () => { clearTimeout(repeat); clearInterval(repeat); };
  ["pointerup", "pointercancel", "pointerleave"].forEach((name) => button.addEventListener(name, stop));
  button.addEventListener("mousedown", (event) => event.preventDefault());
  button.addEventListener("click", () => { if (!repeated) act(); });
  return button;
}

export function showHand() {
  if (!isHand()) return;
  const agent = !!focusedPane()?.agent;
  if (draftOf !== S.focus) {
    // Each pane has its own text that is not sent yet.
    if (draftOf !== null) drafts.set(draftOf, draft());
    setDraft(drafts.get(S.focus) ?? kept() ?? "");
    draftOf = S.focus;
  }
  const field = $("text");
  // A command is no sentence.
  field.setAttribute("autocapitalize", agent ? "sentences" : "none");
  field.setAttribute("autocorrect", agent ? "on" : "off");
  field.spellcheck = agent;
  $("hint").textContent = agent ? `Message to ${focusedPane().agent}` : direct() ? "Keys for the program" : "Command";
  bubble();
  settle();
}

// The text of the field has characters without a width in front. With them iOS repeats a held
// Backspace also in an empty field, where it deletes in the terminal.
const FILLER = "\u200b".repeat(24);
const filled = (value) => /^\u200b*/.exec(value)[0].length;
const draft = () => $("text").value.replaceAll("\u200b", "");
let erased = -Infinity;

/** The page loads again: the text that is not sent stays. */
export function keepDraft() {
  if (isHand()) sessionStorage.setItem("draft", draft());
}

function kept() {
  const text = sessionStorage.getItem("draft");
  sessionStorage.removeItem("draft");
  return text;
}

function setDraft(text, caret = text.length) {
  const field = $("text");
  field.value = FILLER + text;
  // Only in a field with the focus: elsewhere Safari would take the focus for it.
  if (document.activeElement === field) field.setSelectionRange(FILLER.length + caret, FILLER.length + caret);
  grow();
}

function changed(event) {
  const field = event.target;
  if (event.inputType?.startsWith("delete")) erased = event.timeStamp;
  else if (direct() && !event.isComposing) {
    // From an input method, the dictation or the menu of the field.
    typed(draft());
    setDraft("");
    return;
  }
  if (!event.isComposing && filled(field.value) < FILLER.length) {
    const before = field.value.slice(0, field.selectionStart).replaceAll("\u200b", "");
    setDraft(draft(), before.length);
  } else grow();
}

/** A program with the whole screen, as vim or less, gets each character at once and as a key: a line
 * that is sent as a whole comes as a paste, which vim writes into the text. */
function direct() {
  const pane = focusedPane();
  return !!pane?.full && !pane.agent;
}

/** A character after Control or Alt of the row is a key for the terminal. */
function latchedKey(event) {
  if (!latched || event.inputType !== "insertText" || event.isComposing || [...(event.data ?? "")].length !== 1) return;
  event.preventDefault();
  const text = event.data.toLowerCase();
  const code = /[a-z]/.test(text) ? `Key${text.toUpperCase()}` : /\d/.test(text) ? `Digit${text}` : text === " " ? "Space" : "Unidentified";
  tap(code, 0, text);
}

function typesAtOnce(event) {
  if (event.defaultPrevented) return;
  if (!direct() || event.isComposing || draft()) return;
  if (event.inputType === "insertText" && event.data) typed(event.data);
  else if (/^insert(LineBreak|Paragraph)$/.test(event.inputType)) tap("Enter");
  else return;
  event.preventDefault();
}

/** A deletion at the start of the field is for the terminal when the field is empty. */
function deletes(event) {
  const field = event.target;
  const { selectionStart: at, selectionEnd: end } = field;
  if (!/^delete.*Backward$/.test(event.inputType) || event.isComposing || at !== end || at > filled(field.value)) return;
  event.preventDefault();
  // The key that is still held after it took the last of the draft does not go on in the terminal.
  if (draft() || event.timeStamp - erased < 700) erased = event.timeStamp;
  else erase(event.inputType);
}

/** The caret does not go between the characters that nobody sees. */
function keepCaret() {
  const field = $("text");
  const start = filled(field.value);
  if (document.activeElement !== field || field.selectionStart !== field.selectionEnd || field.selectionStart >= start) return;
  field.setSelectionRange(start, start);
}

function grow() {
  const field = $("text");
  $("hint").hidden = !!draft();
  field.style.height = "auto";
  field.style.height = `${Math.min(132, field.scrollHeight)}px`;
}

function submit() {
  const text = draft();
  if (text) {
    send("compose", { pane: S.focus, text, submit: true });
    readSent(S.focus, text);
  } else tap("Enter");
  setDraft("");
}

/** The pane of the last long press. */
let held = null;
let bubbleKey = "";

/** The buttons over a selection or after a long press. It stays the same element while nothing
 * changes: else a tap on it during output would be lost. */
function bubble() {
  const selected = !!focusedPane()?.selected;
  const key = selected || held === S.focus ? `${S.focus} ${selected}` : "";
  if (key === bubbleKey) return;
  bubbleKey = key;
  document.querySelector(".bubble")?.remove();
  if (!key) return;
  const button = (title, id) => {
    const each = el("button", { onclick: () => { run(id); hold(null); } }, title);
    each.addEventListener("mousedown", (event) => event.preventDefault());
    return each;
  };
  $("area").append(el("div.bubble.osd", {}, selected ? button("Copy", "copy") : null, button("Paste", "paste"), button("Select All", "select_all")));
}

function hold(pane) {
  held = pane;
  bubble();
}

// Touch

const strip = $("panes");

/** The row of the panes under the finger. `base` is the pane in the middle at offset 0: the one
 * that the server shows. After a swipe it is still the old one until the server answers, so the
 * next swipe need not wait: `aim` is how many panes the row goes to from `base`. */
const row = { base: null, x: 0, speed: 0, aim: 0, frame: 0, wait: 0, moved: null };
const indexOf = (pane) => S.row.findIndex((place) => place.pane === pane);

function paint() {
  strip.style.transform = row.x ? `translate3d(${row.x}px, 0, 0)` : "";
  paintTitle();
}

/** The title goes along: half way it is the one of the next pane. */
export function paintTitle() {
  const box = $("place");
  const base = indexOf(row.base);
  if (!box || base < 0) return;
  const way = -row.x / (strip.clientWidth || 1);
  const step = Math.max(-base, Math.min(S.row.length - 1 - base, Math.round(way)));
  const off = Math.max(-0.5, Math.min(0.5, way - step));
  const [title, about] = placeText(base + step);
  if (box.firstChild.textContent !== title) box.firstChild.textContent = title;
  if (box.lastChild.textContent !== about) box.lastChild.textContent = about;
  box.style.transform = off ? `translate3d(${-off * 90}px, 0, 0)` : "";
  box.style.opacity = off ? 1 - Math.abs(off) * 1.7 : "";
}

/** Goes on from where the finger left the row, with its speed (pixels in a millisecond). */
function glide(speed) {
  cancelAnimationFrame(row.frame);
  row.speed = speed;
  let last = performance.now();
  const step = (now) => {
    // A spring that does not swing over. Small steps stay stable after a late frame.
    let time = Math.min(64, Math.max(0, now - last));
    last = now;
    const goal = -row.aim * strip.clientWidth;
    for (; time > 0; time -= 4) {
      const part = Math.min(4, time);
      row.speed += (-0.00036 * (row.x - goal) - 0.038 * row.speed) * part;
      row.x += row.speed * part;
    }
    if (Math.abs(row.x - goal) < 0.5 && Math.abs(row.speed) < 0.02) row.x = goal;
    else row.frame = requestAnimationFrame(step);
    paint();
  };
  row.frame = requestAnimationFrame(step);
}

/** The server shows another pane now. The one of a swipe stays where it is on the screen. */
function settle() {
  if (row.base === S.focus) return;
  const step = indexOf(S.focus) - indexOf(row.base);
  const known = row.aim && indexOf(row.base) >= 0 && Math.sign(step) === Math.sign(row.aim) && Math.abs(step) <= Math.abs(row.aim);
  row.base = S.focus;
  if (known) {
    row.aim -= step;
    row.x += step * strip.clientWidth;
    row.moved?.(step * strip.clientWidth);
  } else {
    cancelAnimationFrame(row.frame);
    Object.assign(row, { x: 0, aim: 0, speed: 0 });
  }
  if (!row.aim) clearTimeout(row.wait);
  paint();
}

/** The pane that the row goes to, plus `step`. */
const near = (step) => S.row[indexOf(row.base) + row.aim + step];

/** The end of a swipe: far or fast enough it goes on, else back. */
function letGo(speed, cancelled) {
  const width = strip.clientWidth;
  const moved = row.x + row.aim * width;
  const way = Math.abs(speed) > 0.3 ? -Math.sign(speed) : Math.abs(moved) > width * 0.4 ? -Math.sign(moved) : 0;
  // A flick back to the start does not go to the pane on the other side.
  const step = cancelled || way * moved > 0 ? 0 : way;
  const next = step ? near(step) : null;
  if (next) {
    row.aim += step;
    send("go", { pane: next.pane });
    clearTimeout(row.wait);
    // No answer: the pane is gone, or the connection.
    row.wait = setTimeout(() => { row.aim = 0; glide(0); }, 4000);
  }
  glide(next || !step ? speed : 0);
}

const standalone = matchMedia("(display-mode: standalone), (display-mode: fullscreen)");

/** A table or code that is wider than the page goes to the side itself. */
function pans(target) {
  const box = target.closest(".pans");
  return !!box && box.scrollWidth > box.clientWidth + 1;
}

function startTouch() {
  let touch = null;
  strip.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "touch" || !event.isPrimary || !isHand()) return;
    if (event.target.closest(".bar")) return;
    // Safari gives a long press to the nearest link, also from the line above it.
    strip.classList.toggle("apart", !event.target.closest("a"));
    // In a conversation only the way to the side is of this page: it scrolls and selects itself.
    const reading = !!event.target.closest(".read");
    if (reading && pans(event.target)) return;
    const at = panes.at(event);
    if (!at) return;
    if (!reading) send("scroll", { pane: at.pane, lines: 0 });
    hold(null);
    touch = { id: event.pointerId, x: event.clientX, y: event.clientY, at, way: null, start: event.clientX, last: event.clientY, time: event.timeStamp, speed: 0, left: 0, reading };
    if (reading) return;
    touch.press = setTimeout(() => {
      if (!touch || touch.way) return;
      // Shift: the selection is for the user, also in a program that takes the mouse.
      touch.way = "select";
      navigator.vibrate?.(10);
      for (const action of ["press", "release", "press"]) {
        send("mouse", { pane: at.pane, action, button: 0, mods: 1, x: at.x, y: at.y });
      }
    }, 450);
  });
  strip.addEventListener("pointermove", (event) => {
    if (!touch || event.pointerId !== touch.id) return;
    const [dx, dy] = [event.clientX - touch.x, event.clientY - touch.y];
    if (!touch.way && Math.hypot(dx, dy) > 9) {
      clearTimeout(touch.press);
      touch.way = Math.abs(dx) > Math.abs(dy) * 1.2 ? "swipe" : "scroll";
      // The edges are for the gestures of the browser: back and forward.
      if (touch.reading && (touch.way === "scroll" || !getSelection().isCollapsed)) { touch = null; return; }
      if (touch.way === "swipe" && Math.min(touch.start, innerWidth - touch.start) < 16 && !standalone.matches) touch.way = "none";
      strip.setPointerCapture(event.pointerId);
      // A program that scrolls itself wants to know where.
      if (touch.way === "scroll") send("mouse", { pane: touch.at.pane, action: "motion", button: null, mods: 0, x: touch.at.x, y: touch.at.y });
      if (touch.way === "swipe") {
        cancelAnimationFrame(row.frame);
        // From here, not from the first touch: no jump at the start.
        touch.x = event.clientX;
        touch.from = row.x;
        row.moved = (width) => { if (touch) touch.from += width; };
        touch.ways = [];
      }
    }
    if (touch.way === "swipe") {
      touch.ways.push([event.timeStamp, event.clientX]);
      const x = touch.from + event.clientX - touch.x;
      // One pane at a time, and at the end of the row it follows the finger less and less.
      const width = strip.clientWidth;
      const over = x + row.aim * width;
      const room = near(over < 0 ? 1 : -1) ? width : 0;
      const past = Math.max(0, Math.abs(over) - room);
      row.x = x - Math.sign(over) * (past - (past * 0.35) / (1 + past / 300));
      paint();
    } else if (touch.way === "scroll") {
      const line = panes.cellSize()[1];
      touch.left += (touch.last - event.clientY) / line;
      const time = Math.max(1, event.timeStamp - touch.time);
      touch.speed = touch.speed * 0.6 + (((touch.last - event.clientY) / line) * 1000 / time) * 0.4;
      [touch.last, touch.time] = [event.clientY, event.timeStamp];
      if (Math.abs(touch.left) >= 0.05) { send("scroll", { pane: touch.at.pane, lines: touch.left }); touch.left = 0; }
    } else if (touch.way === "select") {
      const at = panes.at(event, touch.at.pane);
      if (at) send("mouse", { pane: at.pane, action: "motion", button: 0, mods: 1, x: at.x, y: at.y });
    }
  });
  const end = (event) => {
    strip.classList.remove("apart");
    if (!touch || event.pointerId !== touch.id) return;
    const { way, at, press: timer, speed, time, ways, reading } = touch;
    clearTimeout(timer);
    touch = null;
    if (way === "swipe") {
      // The speed of the last moment: a finger that rested before it left has none.
      const last = ways.filter(([then]) => event.timeStamp - then < 100);
      const [then, there] = last[0] ?? [];
      letGo(last.length > 1 ? (event.clientX - there) / Math.max(8, event.timeStamp - then) : 0, event.type === "pointercancel");
    } else if (way === "scroll") {
      if (event.timeStamp - time < 80 && Math.abs(speed) > 8) send("glide", { pane: at.pane, speed });
    } else if (way === "select") {
      const to = panes.at(event, at.pane) ?? at;
      send("mouse", { pane: at.pane, action: "release", button: 0, mods: 1, x: to.x, y: to.y });
      hold(at.pane);
    } else if (event.type === "pointerup" && !reading && !event.target.closest("a")) {
      for (const action of ["press", "release"]) send("mouse", { pane: at.pane, action, button: 0, mods: 0, x: at.x, y: at.y });
    }
  };
  strip.addEventListener("pointerup", end);
  strip.addEventListener("pointercancel", end);
  // The drawer closes with a swipe to the left.
  let from = 0;
  $("sidebar").addEventListener("touchstart", (event) => { from = event.touches[0].clientX; }, { passive: true });
  $("sidebar").addEventListener("touchend", (event) => {
    if (from - event.changedTouches[0].clientX > 70) closeDrawer();
  }, { passive: true });
}

export function startHand() {
  const field = el("textarea.entry", { id: "text", rows: 1, enterKeyHint: "enter", ariaLabel: "Text for the terminal", oninput: changed });
  // The return key of an attached keyboard sends, that of the phone makes a new line.
  field.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) { event.preventDefault(); submit(); }
  });
  field.addEventListener("beforeinput", latchedKey);
  field.addEventListener("beforeinput", deletes);
  field.addEventListener("beforeinput", typesAtOnce);
  field.addEventListener("compositionend", () => setTimeout(() => changed({ target: field })));
  document.addEventListener("selectionchange", keepCaret);
  for (const type of ["copy", "cut"]) {
    field.addEventListener(type, (event) => {
      const text = field.value.slice(field.selectionStart, field.selectionEnd).replaceAll("\u200b", "");
      event.preventDefault();
      event.clipboardData.setData("text/plain", text);
      if (type === "cut") { field.setRangeText(""); changed({ target: field }); }
    });
  }
  // Text goes into the field; an image would go nowhere.
  field.addEventListener("paste", (event) => {
    const { text, files } = eventContents(event.clipboardData);
    if (text || !files.length) return;
    event.preventDefault();
    sendFiles(files);
  });
  const button = el("button.send", { ariaLabel: "Send", onclick: submit }, icon("go-up"));
  button.addEventListener("mousedown", (event) => event.preventDefault());
  const attach = el("button.attach", { ariaLabel: "Send Files", onclick: () => chooseFiles() }, icon("list-add"));
  $("hand").append(el("div", { id: "keys" }, el("div.scroll", {}, ...KEYS.map(key)), key(PASTE)), el("div", { id: "write" }, attach, el("div.field", {}, field, el("span", { id: "hint" })), button));
  startTouch();
}
