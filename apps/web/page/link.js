// The connection to the server.

let socket = null;
let wait = 250;
let number = 0;
const waiting = new Map();
let handlers = {};

export function connect(given) {
  handlers = given;
  open();
  addEventListener("online", again);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) again();
    else if (matchMedia("(pointer: coarse)").matches) rest();
  });
}

/** A phone stops a page that it does not show, so the page says goodbye: a session that another
 * computer shows too gets the size back that it has there. */
function rest() {
  const now = socket;
  socket = null;
  now?.close();
}

function again() {
  wait = 250;
  if (!socket || socket.readyState > 1) open();
}

function open() {
  const now = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws${handlers.place()}`);
  socket = now;
  now.binaryType = "arraybuffer";
  now.onopen = () => { wait = 250; handlers.open(); };
  now.onmessage = ({ data }) => {
    if (typeof data !== "string") return handlers.frame(data);
    const message = JSON.parse(data);
    if (message.t === "reply") {
      waiting.get(message.n)?.(message.value);
      waiting.delete(message.n);
    } else {
      handlers.message(message);
    }
  };
  now.onclose = () => {
    if (socket !== now) return;
    waiting.clear();
    handlers.lost();
    setTimeout(() => { if (socket === now) open(); }, wait);
    wait = Math.min(wait * 2, 5000);
  };
}

export const connected = () => socket?.readyState === 1;

export function send(t, message = {}) {
  if (socket?.readyState === 1) socket.send(JSON.stringify({ t, ...message }));
}

/** For what the user did while the connection was away: a phone ends it when it shows
 * something else over the page. `false` when it does not come back. */
export async function sendLater(t, message) {
  for (let tries = 0; !connected() && tries < 100; tries += 1) {
    await new Promise((resolve) => { setTimeout(resolve, 200); });
  }
  send(t, message);
  return connected();
}

/** Asks the server; the answer comes as a promise. */
export function get(t, message = {}) {
  number += 1;
  const n = number;
  return new Promise((resolve) => {
    waiting.set(n, resolve);
    send(t, { ...message, n });
  });
}
