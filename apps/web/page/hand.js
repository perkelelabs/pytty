// A phone: swipes between the panes, keys for agents and shells, and a field for text.

import { $, el, icon } from "./dom.js";
import { chooseFiles } from "./files.js";
import { chatJump, chatSent } from "./chat.js";
import { send } from "./link.js";
import * as panes from "./panes.js";
import { closeDrawer, focusedPane, isHand, paste, run, S } from "./main.js";
import { press } from "./input.js";

// [text, name, what it does]
const AGENT_KEYS = [
  ["▲ me", "Previous message of mine", () => chatJump(-1) || run("scroll_to_prompt:-1"), "message"],
  ["▼", "Next message of mine, or the end", () => chatJump(1) || run("scroll_to_prompt:1"), "message"],
  ["Esc", "Escape", () => press("Escape")],
  ["↑", "Up", () => press("ArrowUp")],
  ["↓", "Down", () => press("ArrowDown")],
  ["↵", "Enter", () => press("Enter")],
  ["⌃↵", "Control Enter", () => press("Enter", 2)],
  ["⇧Tab", "Shift Tab", () => press("Tab", 1)],
  ["Tab", "Tab", () => press("Tab")],
  ["←", "Left", () => press("ArrowLeft")],
  ["→", "Right", () => press("ArrowRight")],
  ["⌃C", "Control C", () => press("KeyC", 2, "c")],
  ["⌃O", "Control O", () => press("KeyO", 2, "o")],
  ["Paste", "Paste", () => paste()],
];
const SHELL_KEYS = [
  ["Esc", "Escape", () => press("Escape")],
  ["Tab", "Tab", () => press("Tab")],
  ["↑", "Up", () => press("ArrowUp")],
  ["↓", "Down", () => press("ArrowDown")],
  ["←", "Left", () => press("ArrowLeft")],
  ["→", "Right", () => press("ArrowRight")],
  ["↵", "Enter", () => press("Enter")],
  ["⌃C", "Control C", () => press("KeyC", 2, "c")],
  ["⌃D", "Control D", () => press("KeyD", 2, "d")],
  ["⌃R", "Control R", () => press("KeyR", 2, "r")],
  ["⌃Z", "Control Z", () => press("KeyZ", 2, "z")],
  ["Paste", "Paste", () => paste()],
];

let shown = null;
const drafts = new Map();
let draftOf = null;

/** A button of the key row: the field for text keeps the focus, so the keyboard stays. */
function key([text, name, act, extra]) {
  const button = el(`button${extra ? `.${extra}` : ""}`, { ariaLabel: name, tabIndex: -1 }, text);
  let repeat = 0;
  button.addEventListener("pointerdown", (event) => {
    event.preventDefault();
    if (/^[↑↓←→]$/.test(text)) {
      act();
      repeat = setTimeout(() => { repeat = setInterval(act, 70); }, 400);
    }
  });
  const stop = () => { clearTimeout(repeat); clearInterval(repeat); };
  ["pointerup", "pointercancel", "pointerleave"].forEach((name) => button.addEventListener(name, stop));
  button.addEventListener("mousedown", (event) => event.preventDefault());
  button.addEventListener("click", () => { if (!/^[↑↓←→]$/.test(text)) act(); });
  return button;
}

export function showHand() {
  if (!isHand()) return;
  const agent = !!focusedPane()?.agent;
  if (shown !== agent) {
    shown = agent;
    $("keys").replaceChildren(...(agent ? AGENT_KEYS : SHELL_KEYS).map(key));
    $("keys").scrollLeft = 0;
  }
  const field = $("text");
  if (draftOf !== S.focus) {
    // Each pane has its own text that is not sent yet.
    if (draftOf !== null) drafts.set(draftOf, field.value);
    field.value = drafts.get(S.focus) ?? "";
    draftOf = S.focus;
    grow();
  }
  field.placeholder = agent ? `Message to ${focusedPane().agent}` : "Command";
  bubble();
  settle();
}

function grow() {
  const field = $("text");
  field.style.height = "auto";
  field.style.height = `${Math.min(132, field.scrollHeight)}px`;
}

function submit() {
  const field = $("text");
  if (field.value) {
    send("compose", { pane: S.focus, text: field.value, submit: true });
    chatSent(field.value);
  } else press("Enter");
  field.value = "";
  grow();
}

/** The button over a selection. */
function bubble() {
  document.querySelector(".bubble")?.remove();
  if (!focusedPane()?.selected) return;
  const act = (id) => () => { run(id); document.querySelector(".bubble")?.remove(); };
  const box = el("div.bubble.osd", {}, el("button", { onclick: act("copy") }, "Copy"), el("button", { onclick: act("select_all") }, "Select All"));
  box.style.left = "50%";
  box.style.top = "10px";
  $("area").append(box);
}

// Touch

const strip = $("panes");
let target = null;

function slide(x, animated, then) {
  strip.style.transition = animated ? "transform .2s ease-out" : "none";
  strip.style.transform = x ? `translateX(${x}px)` : "";
  if (then) setTimeout(then, animated ? 210 : 0);
}

/** The server shows the pane that a swipe went to: it is in the middle now. */
function settle() {
  if (target !== null && S.focus === target) {
    target = null;
    slide(0, false);
  }
}

function near(step) {
  const at = S.row.findIndex((place) => place.pane === S.focus);
  return at < 0 ? undefined : S.row[at + step];
}

function startTouch() {
  let touch = null;
  strip.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "touch" || !event.isPrimary || !isHand()) return;
    if (event.target.closest(".bar")) return;
    const at = panes.at(event);
    if (!at || target !== null) return;
    send("scroll", { pane: at.pane, lines: 0 });
    touch = { id: event.pointerId, x: event.clientX, y: event.clientY, at, way: null, last: event.clientY, time: event.timeStamp, speed: 0, left: 0 };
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
      strip.setPointerCapture(event.pointerId);
    }
    if (touch.way === "swipe") {
      // At the end of the row the pane follows the finger only a little.
      slide(near(dx < 0 ? 1 : -1) ? dx : dx / 4, false);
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
    if (!touch || event.pointerId !== touch.id) return;
    const { way, at, press: timer, x, speed, time } = touch;
    clearTimeout(timer);
    const dx = event.clientX - x;
    touch = null;
    if (way === "swipe") {
      const width = strip.clientWidth;
      const next = near(dx < 0 ? 1 : -1);
      const far = Math.abs(dx) > width / 4 || (Math.abs(dx) > 40 && event.type === "pointerup" && Math.abs(event.movementX) > 6);
      if (!next || !far || event.type === "pointercancel") { slide(0, true); return; }
      target = next.pane;
      slide(dx < 0 ? -width : width, true);
      // The new place of the panes and the end of the slide come together.
      setTimeout(() => send("go", { pane: next.pane }), 190);
      setTimeout(() => { if (target === next.pane) { target = null; slide(0, false); } }, 1500);
    } else if (way === "scroll") {
      if (event.timeStamp - time < 80 && Math.abs(speed) > 8) send("glide", { pane: at.pane, speed });
    } else if (way === "select") {
      const to = panes.at(event, at.pane) ?? at;
      send("mouse", { pane: at.pane, action: "release", button: 0, mods: 1, x: to.x, y: to.y });
    } else if (event.type === "pointerup" && !event.target.closest("a")) {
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
  const field = el("textarea.entry", { id: "text", rows: 1, enterKeyHint: "enter", ariaLabel: "Text for the terminal", oninput: grow });
  // The return key of an attached keyboard sends, that of the phone makes a new line.
  field.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) { event.preventDefault(); submit(); }
  });
  const button = el("button.send", { ariaLabel: "Send", onclick: submit }, icon("go-up"));
  button.addEventListener("mousedown", (event) => event.preventDefault());
  const attach = el("button.attach", { ariaLabel: "Send Files", onclick: () => chooseFiles() }, icon("list-add"));
  $("hand").append(el("div", { id: "keys" }), el("div", { id: "write" }, attach, field, button));
  startTouch();
}
