// Where the view is in a long output, and the way back to its end.

import { $, el, icon } from "./dom.js";
import { send } from "./link.js";
import { focusInput } from "./input.js";
import { run, S } from "./main.js";

const thumb = el("div.thumb", { ariaHidden: "true" }, el("i"));
const end = el("button.osd.to-end", {
  title: "To the End", ariaLabel: "To the End", tabIndex: -1,
  onmousedown: (event) => event.preventDefault(),
  onclick: () => { run("scroll_to_bottom"); focusInput(); },
}, icon("go-bottom"));

/** The room for the thumb: a finger needs more than a thumb of its real size. */
function track() {
  const height = $("area").clientHeight;
  const [, total, visible] = S.scroll;
  const size = Math.max(48, (height * visible) / total);
  return { size, room: height - size, rows: total - visible };
}

function place() {
  const { size, room, rows } = track();
  thumb.style.height = `${size}px`;
  thumb.style.top = `${(room * S.scroll[0]) / rows}px`;
}

let held = false;
thumb.onpointerdown = (event) => {
  event.preventDefault();
  event.stopPropagation();
  held = true;
  thumb.setPointerCapture(event.pointerId);
  const pane = S.focus;
  const from = event.clientY - thumb.offsetTop;
  thumb.onpointermove = (move) => {
    if (!S.scroll) return;
    const { room, rows } = track();
    const top = Math.max(0, Math.min(room, move.clientY - from));
    thumb.style.top = `${top}px`;
    send("scroll_to", { pane, row: Math.round((top / room) * rows) });
  };
  thumb.onpointerup = thumb.onpointercancel = () => {
    held = false;
    thumb.onpointermove = null;
    showScroll();
  };
};

export function showScroll() {
  if (!S.scroll) {
    end.remove();
    if (!held) thumb.remove();
    return;
  }
  if (!thumb.isConnected) $("area").append(thumb);
  if (!end.isConnected) $("area").append(end);
  if (!held) place();
}
