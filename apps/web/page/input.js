// The keyboard and the mouse of a computer, and text from an input method.

import { $, menuKey } from "./dom.js";
import { sendFiles, startDrop } from "./files.js";
import { eventContents } from "./clipboard.js";
import { send } from "./link.js";
import * as panes from "./panes.js";
import { focusedPane, isHand, paneMenu, run, S } from "./main.js";
import { focusReading } from "./reading.js";

const input = $("input");

export function focusInput() {
  if (isHand() || document.querySelector("dialog[open]") || focusReading()) return;
  input.focus({ preventScroll: true });
}

const modifiers = (event) =>
  (event.shiftKey ? 1 : 0) | (event.ctrlKey ? 2 : 0) | (event.altKey ? 4 : 0) | (event.metaKey ? 8 : 0);

/** What a key types without modifiers: the browser does not say it, so the page learns it. */
const plain = new Map();
navigator.keyboard?.getLayoutMap?.().then((map) => map.forEach((key, code) => plain.set(code, key))).catch(() => {});

function plainKey(event) {
  const { code, key } = event;
  if (key.length <= 2 && !event.shiftKey && !event.altKey && !event.getModifierState("AltGraph")) plain.set(code, key);
  if (plain.has(code)) return plain.get(code);
  if (/^Key[A-Z]$/.test(code)) return key.length === 1 && /\p{L}/u.test(key) ? key.toLowerCase() : code[3].toLowerCase();
  if (/^Digit\d$/.test(code)) return code[5];
  return [...key].length === 1 ? key : "";
}

export function keyMessage(event, action) {
  let mods = modifiers(event);
  let consumed = 0;
  const text = [...event.key].length === 1 ? event.key : null;
  const alone = plainKey(event);
  if (event.getModifierState?.("AltGraph")) {
    // AltGr types "@"; it is not the Ctrl+Alt that some systems make of it.
    mods &= ~6;
  } else if (text && event.shiftKey && text !== alone) {
    consumed = 1;
  }
  if (event.getModifierState?.("CapsLock")) mods |= 16;
  if (event.getModifierState?.("NumLock")) mods |= 32;
  return { pane: S.focus, action, code: event.code, mods, consumed, text, plain: alone };
}

/** The chords that the browser must keep: with them it gives the page the text of the clipboard. */
function pastes(event) {
  if (event.altKey) return false;
  if (event.code === "Insert") return event.shiftKey && !event.ctrlKey;
  if (event.code !== "KeyV") return false;
  // One key for text and images. An agent has no use for a plain Ctrl+V: it would look for an image
  // in the clipboard of its own machine, and the image of the user is on this computer.
  return event.metaKey || (event.ctrlKey && (event.shiftKey || !!focusedPane()?.agent));
}

function onKeyDown(event) {
  if (menuKey(event)) { event.preventDefault(); return; }
  if (event.isComposing || ["Dead", "Process", "Compose"].includes(event.key) || pastes(event) || byField(event)) return;
  if (event.metaKey && event.code === "KeyC") { run("copy"); event.preventDefault(); return; }
  event.preventDefault();
  send("key", keyMessage(event, event.repeat ? "repeat" : "press"));
}

export function typed(text) {
  if (!text) return;
  if (/[\r\n]/.test(text)) send("paste", { pane: S.focus, text });
  else send("key", { pane: S.focus, action: "press", code: "Unidentified", mods: 0, consumed: 0, text, plain: "" });
}

export const press = (code, mods = 0, text = null, pane = S.focus) => {
  for (const action of ["press", "release"]) send("key", { pane, action, code, mods, consumed: 0, text, plain: text ?? "" });
};

/** What a deletion of the keyboard of a phone is in a terminal: held, it goes over to words. */
export function erase(type) {
  if (type.startsWith("deleteWord")) press("KeyW", 2, "w");
  else if (/^delete(Soft|Hard)Line/.test(type)) press("KeyU", 2, "u");
  else if (type.startsWith("deleteContent")) press("Backspace");
}

// iOS repeats a held Backspace only while there is text before the caret and the page does not
// stop its keydown. So the field has a text that no deletion takes away.
const touch = matchMedia("(pointer: coarse)");
const FILLER = "aaaa ".repeat(20).trimEnd();
const byField = (event) => touch.matches && event.key === "Backspace" && !modifiers(event);

function refill() {
  input.value = touch.matches ? FILLER : "";
  input.setSelectionRange(input.value.length, input.value.length);
}

function startKeyboard() {
  refill();
  touch.addEventListener("change", refill);
  input.addEventListener("focus", refill);
  input.addEventListener("keydown", onKeyDown);
  input.addEventListener("keyup", (event) => {
    if (!event.isComposing && !byField(event)) send("key", keyMessage(event, "release"));
  });
  // What no key event has: an input method, a dead key, the keyboard of a phone.
  input.addEventListener("beforeinput", (event) => {
    if (event.isComposing || event.inputType === "insertCompositionText") return;
    event.preventDefault();
    const { inputType: type, data } = event;
    if (type === "insertText" || type === "insertReplacementText") typed(data ?? event.dataTransfer?.getData("text/plain"));
    else if (type === "insertLineBreak" || type === "insertParagraph") press("Enter");
    else erase(type);
  });
  input.addEventListener("compositionstart", () => {
    const place = panes.cursorPlace(S.focus);
    if (place) Object.assign(input.style, { left: `${place.x}px`, top: `${place.y}px`, height: `${place.height}px` });
  });
  input.addEventListener("compositionupdate", (event) => send("preedit", { pane: S.focus, text: event.data }));
  input.addEventListener("compositionend", (event) => {
    send("preedit", { pane: S.focus, text: "" });
    typed(event.data);
    refill();
  });
  input.addEventListener("paste", (event) => {
    event.preventDefault();
    const { text, files } = eventContents(event.clipboardData);
    if (!text && files.length) sendFiles(files);
    else if (text) send("paste", { pane: S.focus, text });
    else press("KeyV", 2, "v");
  });
}

function startMouse() {
  const area = $("panes");
  let held = null;
  const mouse = (event, action, button, pane) => {
    const at = panes.at(event, pane);
    if (at) send("mouse", { pane: at.pane, action, button, mods: modifiers(event), x: at.x, y: at.y });
    return at;
  };
  area.addEventListener("pointerdown", (event) => {
    if (event.pointerType === "touch" || event.target.closest(".bar, .divider, a, .read")) return;
    const at = panes.at(event);
    if (!at) return;
    event.preventDefault();
    focusInput();
    if (event.button === 0 && event.ctrlKey && document.body.classList.contains("on-link")) {
      send("link", { pane: at.pane, col: at.col, row: at.row });
      return;
    }
    const takes = S.layout.panes.find((pane) => pane.id === at.pane)?.mouse && !event.shiftKey;
    if (event.button === 2 && !takes) return;
    held = { pane: at.pane, button: event.button };
    area.setPointerCapture(event.pointerId);
    mouse(event, "press", event.button, at.pane);
  });
  let last = "";
  area.addEventListener("pointermove", (event) => {
    if (event.pointerType === "touch" || (!held && event.target.closest(".read"))) return;
    const at = panes.at(event, held?.pane);
    if (!at) return;
    const cell = `${at.pane} ${at.col} ${at.row} ${event.ctrlKey}`;
    if (held) mouse(event, "motion", held.button, held.pane);
    else if (cell !== last) {
      if (S.layout.panes.find((pane) => pane.id === at.pane)?.mouse) mouse(event, "motion", null, at.pane);
      send("hover", event.ctrlKey ? { pane: at.pane, col: at.col, row: at.row } : { pane: at.pane });
    }
    last = cell;
  });
  const release = (event) => {
    if (!held) return;
    mouse(event, "release", held.button, held.pane);
    held = null;
  };
  area.addEventListener("pointerup", release);
  area.addEventListener("pointercancel", release);
  area.addEventListener("contextmenu", (event) => {
    if (event.target.closest(".bar, a, .read")) return;
    event.preventDefault();
    const at = panes.at(event);
    if (!at || isHand()) return;
    const takes = S.layout.panes.find((pane) => pane.id === at.pane)?.mouse && !event.shiftKey;
    if (!takes) paneMenu(event, at.pane);
  });
  area.addEventListener("wheel", (event) => {
    if (event.target.closest(".read")) return;
    const at = panes.at(event);
    event.preventDefault();
    if (!at) return;
    if (event.ctrlKey) {
      send("do", { id: event.deltaY < 0 ? "increase_font_size" : "decrease_font_size", pane: at.pane });
      return;
    }
    // One notch of a wheel is three lines, as in the native apps; a touchpad gives pixels.
    const lines = event.deltaMode === 0 && Math.abs(event.deltaY) < 50
      ? event.deltaY / panes.cellSize()[1] : Math.sign(event.deltaY) * 3;
    if (lines) send("scroll", { pane: at.pane, lines });
  }, { passive: false });
}

export function startInput() {
  startKeyboard();
  startMouse();
  startDrop();
  // A key while nothing has the focus is for the terminal.
  addEventListener("keydown", (event) => {
    if (document.activeElement !== document.body || isHand()) return;
    focusInput();
    if (document.activeElement !== input) return;
    onKeyDown(event);
  });
}
