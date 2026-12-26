// The connection to the server.

let socket = null;
let wait = 250;
let number = 0;
let next = 0;
const waiting = new Map();
let handlers = {};

// A phone that changes its network gets no end of its connection: only silence.
const QUIET = 10000;
const PATIENCE = 8000;
const TICK = 1000;
const life = { heard: 0, sent: 0, asked: 0, tick: 0 };

export function connect(given) {
  handlers = given;
  open();
  addEventListener("online", again);
  setInterval(check, TICK);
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
  clearTimeout(next);
  now?.close();
}

function again() {
  wait = 250;
  if (!socket || socket.readyState > 1) open();
}

/** Asks for a sign of life after silence, or when nothing came after what was sent. */
function check() {
  const now = performance.now();
  // The page itself was stopped: that says nothing about the connection.
  if (now - life.tick > 5 * TICK) Object.assign(life, { heard: now, sent: 0, asked: life.asked && now });
  life.tick = now;
  if (!socket || socket.readyState > 1) return;
  if (life.asked) {
    if (now - life.asked > PATIENCE) drop();
  } else if (connected() && (now - life.heard > QUIET || (life.sent > life.heard && now - life.sent > TICK))) {
    life.asked = now;
    socket.send('{"t":"ping"}');
  }
}

/** Ends a connection that is dead: its own end can take minutes. */
function drop() {
  const old = socket;
  old.onmessage = null;
  ended(old);
  old.close();
}

function ended(old) {
  if (socket !== old) return;
  socket = null;
  waiting.clear();
  handlers.lost();
  clearTimeout(next);
  next = setTimeout(() => { if (!socket) open(); }, wait);
  wait = Math.min(wait * 2, 5000);
}

function open() {
  clearTimeout(next);
  const now = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws${handlers.place()}`);
  socket = now;
  // A connection that does not open has no answer either.
  life.asked = performance.now();
  now.binaryType = "arraybuffer";
  now.onopen = () => { wait = 250; heard(); handlers.open(); };
  now.onmessage = ({ data }) => {
    if (socket === now) heard();
    if (typeof data !== "string") return handlers.frame(data);
    const message = JSON.parse(data);
    if (message.t === "pong") return;
    if (message.t === "reply") {
      waiting.get(message.n)?.(message.value);
      waiting.delete(message.n);
    } else {
      handlers.message(message);
    }
  };
  now.onclose = () => ended(now);
}

function heard() {
  Object.assign(life, { heard: performance.now(), asked: 0 });
}

export const connected = () => socket?.readyState === 1;

export function send(t, message = {}) {
  if (socket?.readyState !== 1) return;
  socket.send(JSON.stringify({ t, ...message }));
  life.sent = performance.now();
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
