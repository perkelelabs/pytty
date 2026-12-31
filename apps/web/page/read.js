// The conversation of an agent, to read in the place of its terminal. This file knows nothing of
// the rest of the page: `host` does what is outside, so `read.html` has the same view for the
// web view of an app. The messages are those of crates/pytty-read.

import { el, icon } from "./dom.js";
import { Box } from "./box.js";
import { codeBlock, markdown, shortPath } from "./markdown.js";

const NOTES = {
  unknown: "It is not certain which conversation this terminal has. This is the text of the terminal.",
  old: "The log of the agent cannot be read there: tyttyy 1.5 or newer is needed. This is the text of the terminal.",
  text: "This is the text of the terminal.",
  none: "The agent has ended. This is the text of the terminal.",
  offline: "The computer of this terminal does not answer. This is the last text of it.",
};
/** A message that the log never got, such as one that a command took. */
const PENDING_TIME = 45000;
/** Send Now can be pressed again when the agent did not take the message by then. */
const HURRY_TIME = 8000;
/** The time shows again after a pause of this length. */
const PAUSE = 5 * 60000;

const plain = (text) => text.replace(/\s+/g, " ").trim();
/** An app has a language of its own, and the clock of the phone. */
let locale = [];
export const setLocale = (name) => { locale = name; };
const time = (date) => date.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
const day = (date) => date.toLocaleDateString(locale, { weekday: "long", day: "numeric", month: "long" });

/**
 * `host` has: `send(type, message)`, `link(url)` (the address that opens it, or null),
 * `path(path, event)`, `copy(text)`, `terminal()`, `write()` (gives the field for a message the
 * focus), `stop()` (interrupts the running agent), and `name`, the name of the agent.
 */
export class View {
  constructor(host) {
    this.host = host;
    this.list = el("div.items");
    this.streaming = el("div.agent.streaming", { hidden: true, ariaLive: "off" });
    this.waiting = el("div.waiting");
    this.thinking = el("div.thinking", { hidden: true, role: "status", ariaLive: "polite" });
    this.live = el("div.live", { role: "status" });
    this.note = el("div.note-top", { hidden: true });
    this.older = el("div.older", { hidden: true }, "Loading older messages…");
    this.box = new Box(host, () => this.settle());
    this.content = el("div.content", {}, this.older, this.note, this.list, this.streaming, this.waiting, this.thinking, this.live, this.box.questions);
    this.scroller = el("div.scroller", { tabIndex: -1 }, this.content);
    this.prevBtn = el("button.jump", { ariaLabel: "Previous Message of Mine", title: "Previous Message of Mine", onclick: () => this.jump(-1) }, icon("go-up"));
    this.nextBtn = el("button.jump", { hidden: true, ariaLabel: "Next Message of Mine", title: "Next Message of Mine", onclick: () => this.jump(1) }, icon("go-down"));
    this.jumps = el("div.jumps", { hidden: true }, this.prevBtn, this.nextBtn);
    this.end = el("button.newest", { hidden: true, ariaLabel: "To the Newest", title: "To the Newest", onclick: () => this.toEnd(true) },
      icon("go-bottom"), el("span"));
    this.nav = el("div.nav", {}, this.jumps, this.end);
    this.stage = el("div.stage", {}, this.scroller, this.nav);
    this.status = el("div.status", { hidden: true });
    this.element = el("section.read", { ariaLabel: "Conversation" }, this.box.bar, this.stage, this.status);
    // At the newest: what is new keeps the view there.
    this.sticks = true;
    this.lastScrollTop = 0;
    this.state = null;
    this.work = null;
    this.limits = [];
    /** The machine of the agent does not answer. */
    this.away = false;
    this.clear();
    this.scroller.addEventListener("scroll", () => this.scrolled(), { passive: true });
    this.sizes = new ResizeObserver(() => this.settle());
    this.sizes.observe(this.scroller);
    this.sizes.observe(this.content);
  }

  clear() {
    this.list.replaceChildren();
    /** The tools that are drawn, and the results whose tool is not. */
    this.tools = new Map();
    this.results = new Map();
    this.pending = [];
    this.queue = [];
    this.hurried = false;
    clearTimeout(this.hurryTimer);
    this.last = {};
    this.more = false;
    this.asks = false;
    this.unseen = 0;
    this.lastScrollTop = 0;
    this.thinkingKey = "";
    clearTimeout(this.streamHoldTimer);
    this.streamHoldTimer = null;
    this.streamText = null;
    this.streamKey = "";
    this.drawStream();
    this.drawWaiting();
    this.drawThinking();
    this.updateNav();
  }

  close() { this.sizes.disconnect(); this.element.remove(); clearTimeout(this.timer); clearTimeout(this.hurryTimer); clearTimeout(this.streamHoldTimer); }

  message(message) {
    this[{ read: "news", read_older: "olderNews", read_status: "statusNews", read_text: "textNews", read_link: "linkNews", read_box: "boxNews", read_box_done: "boxDone" }[message.t]]?.(message);
  }

  boxNews({ box }) {
    if (this.box.draw(box)) this.toEnd(false);
  }

  boxDone({ problem }) { this.box.done(problem); }

  /** What I sent stays while its machine is away, and its time begins when that is back. */
  linkNews({ away }) {
    this.away = away;
    if (!away) this.pending.forEach((each) => { each.since = Date.now(); });
    this.drawWaiting();
  }

  // What is new

  news({ state, fresh, items, more }) {
    const { pending } = this;
    if (fresh) {
      this.clear();
      this.sticks = true;
      this.more = more;
      this.pending = pending;
    }
    this.state = state;
    this.note.hidden = !NOTES[state];
    if (NOTES[state]) {
      this.note.replaceChildren(
        el("span", {}, NOTES[state]),
        el("button.note-action", { onclick: () => this.host.terminal() }, "Show the Terminal"),
      );
      this.host.send("read_screen");
    } else {
      this.note.replaceChildren();
    }
    const part = document.createDocumentFragment();
    const own = this.draw(items, part, this.last);
    // The steps of an answer go on in the group that is there.
    const group = this.list.lastElementChild;
    if (group?.matches(".steps") && part.firstElementChild?.matches(".steps")) {
      group.append(...part.firstElementChild.querySelectorAll(":scope > .step"));
      part.firstElementChild.remove();
      count(group);
    }
    this.list.append(part);
    if (own.length) {
      const texts = own.map(plain);
      this.pending = this.pending.filter((each) => !texts.includes(plain(each.text)));
    }
    if (fresh || items.some((item) => item.is === "agent" || item.is === "me")) {
      clearTimeout(this.streamHoldTimer);
      this.streamHoldTimer = null;
      this.streamText = null;
      this.drawStream();
    }
    this.drawWaiting();
    this.drawThinking();
    this.drawEmpty();
    if (!fresh && !this.sticks) {
      this.unseen += items.filter((item) => item.is === "agent" || item.is === "me").length;
      this.showEnd();
    }
    this.settle();
    this.updateNav();
    this.wantOlder();
  }

  drawEmpty() {
    this.list.dataset.empty = this.state === "empty" || (this.state === "log" && !this.list.childElementCount && !this.more)
      ? "Nothing is said yet" : "";
  }

  olderNews({ items, more, failed }) {
    this.asks = false;
    this.more = more;
    this.older.hidden = true;
    if (failed) { this.retry = Date.now() + 2000; return; }
    const part = document.createDocumentFragment();
    this.draw(items, part, {}, true);
    const { scroller } = this;
    const before = scroller.scrollHeight - scroller.scrollTop;
    this.list.prepend(part);
    // Safari does not keep the place by itself; the others would do it twice.
    scroller.scrollTop = scroller.scrollHeight - before;
    this.lastScrollTop = scroller.scrollTop;
    this.drawEmpty();
    this.updateNav();
    if (this.jumpsPending) { this.jumpsPending = false; this.jump(-1); }
    this.wantOlder();
  }

  textNews({ text }) {
    const box = el("div.screen", {}, text);
    this.list.replaceChildren(box);
    this.updateNav();
    this.settle();
  }

  // Items

  /** Draws `items` in `box`. `last` is what was before them. The answer has my texts. */
  draw(items, box, last, old = false) {
    const own = [];
    let group = null;
    const add = (element) => { group = null; box.append(element); };
    const step = (element) => {
      if (!group) { group = steps(); box.append(group); }
      group.append(element);
    };
    for (const item of items) {
      const date = item.at ? new Date(item.at) : null;
      const known = date && !Number.isNaN(date.getTime());
      if (known && (item.is === "me" || item.is === "agent")) {
        if (last.day !== date.toDateString()) add(el("div.day", {}, day(date)));
        last.day = date.toDateString();
      }
      switch (item.is) {
        case "me":
          own.push(item.text);
          // The agent has read it, also when its log took something else out of the queue: notices
          // that waited when Claude Code ended stay in the log without an end.
          if (!old) this.queue = this.queue.filter((each) => plain(each.text) !== plain(item.text));
          add(this.mine(item.text, known ? time(date) : "", item.pictures));
          if (known) last.time = date;
          break;
        case "agent": {
          const shows = known && (!last.time || date - last.time > PAUSE);
          if (known) last.time = date;
          add(this.agentMessage(item.text, shows ? time(date) : ""));
          break;
        }
        case "thought":
          step(this.fold("Thought", firstLine(item.text), () => [el("div.thought", {}, markdown(item.text, this.host))], "thinks"));
          break;
        case "tool": step(this.tool(item)); break;
        case "result": this.result(item); break;
        case "note": add(el(`div.note${item.error ? ".error" : ""}`, {}, item.text)); break;
        case "queue": if (!old) this.changeQueue(item); break;
        case "limits": if (!old) { this.limits = item.limits; this.drawStatus(); } break;
        default:
      }
    }
    box.querySelectorAll(".steps").forEach(count);
    return own;
  }

  agentMessage(text, when) {
    const button = el("button.copy-msg", { ariaLabel: "Copy Message", title: "Copy Message", onclick: () => {
      this.host.copy(text);
      button.textContent = "Copied";
      setTimeout(() => { button.textContent = "Copy"; }, 1500);
    } }, "Copy");
    return el("div.agent", {}, when ? el("time", {}, when) : null, markdown(text, this.host), el("div.agent-actions", {}, button));
  }

  mine(text, when, pictures) {
    const long = text.length > 1200 || text.split("\n").length > 14;
    const words = el(`div.words${long ? ".long" : ""}`, {}, text);
    return el("div.me", {}, words,
      long ? el("button.all", { onclick: (event) => { words.classList.remove("long"); event.currentTarget.remove(); } }, "Show All") : null,
      when || pictures ? el("time", {}, [pictures ? `${pictures} ${pictures === 1 ? "picture" : "pictures"}` : "", when].filter(Boolean).join(" · ")) : null);
  }

  /** One line; what is inside is made when it opens. */
  fold(name, about, inside, kind = "") {
    const box = el(`details.step${kind ? `.${kind}` : ""}`, {}, el("summary", {}, el("b", {}, name), el("span", {}, about), icon("pan-down")));
    box.addEventListener("toggle", () => {
      if (!box.open) return;
      while (box.childElementCount > 1) box.lastElementChild.remove();
      box.append(...inside());
    });
    return box;
  }

  tool(item) {
    const known = { item, result: this.results.get(item.id) };
    this.results.delete(item.id);
    const about = /^(~|\.{0,2})\/\S+$/.test(item.about) ? shortPath(item.about) : item.about;
    known.box = this.fold(item.name, about, () => [
      item.text ? codeBlock(item.text, "input", this.host) : null,
      known.result?.text ? codeBlock(known.result.text, "result", this.host) : el("p.none", {}, known.result ? "No output" : "No result yet"),
    ].filter(Boolean));
    if (item.id) this.tools.set(item.id, known);
    this.mark(known);
    return known.box;
  }

  result(item) {
    const known = this.tools.get(item.id);
    if (!known) { this.results.set(item.id, item); return; }
    known.result = item;
    this.mark(known);
    if (known.box.open) known.box.dispatchEvent(new Event("toggle"));
  }

  mark({ box, result }) {
    box.classList.toggle("runs", !result);
    box.classList.toggle("error", !!result?.error);
  }

  // Messages that the agent has not read yet

  /** The user sent `text` just now. */
  sent(text) {
    // The commands of an agent do not go to its log as they are written, nor do answers.
    if (this.state === null || this.live.childElementCount || /^\s*[/!]/.test(text) || !text.trim()) return;
    this.pending.push({ text, since: Date.now(), waits: !!this.work });
    this.drawWaiting();
    this.drawThinking();
    this.toEnd(false);
  }

  /** The user wants the waiting messages sent now. It shows at once: the agent answers later. */
  sendNow() {
    if (this.hurried) return;
    this.hurry();
    this.host.send("read_send_now");
  }

  /** The app sends them itself, from a key. */
  hurry() {
    this.hurried = true;
    clearTimeout(this.hurryTimer);
    this.hurryTimer = setTimeout(() => { this.hurried = false; this.drawWaiting(); }, HURRY_TIME);
    this.drawWaiting();
  }

  changeQueue({ does, text, hidden }) {
    if (does === "enqueue") {
      this.queue.push({ text, hidden });
      this.pending = this.pending.filter((each) => plain(each.text) !== plain(text));
    } else if (does === "popAll") this.queue = [];
    else {
      const at = text ? this.queue.findIndex((each) => plain(each.text) === plain(text)) : 0;
      if (at >= 0) this.queue.splice(at, 1);
    }
  }

  drawWaiting() {
    this.pending = this.pending.filter((each) => this.away || Date.now() - each.since < PENDING_TIME);
    clearTimeout(this.timer);
    if (this.pending.length && !this.away) this.timer = setTimeout(() => this.drawWaiting(), PENDING_TIME);
    // An agent that does nothing has read all; an old log can end with some in the queue.
    const queue = this.work ? this.queue.filter((each) => !each.hidden) : [];
    // An agent that did nothing took the message at once: only its log is late.
    const waits = !!this.work && (queue.length > 0 || this.pending.some((one) => one.waits));
    // The agent took them.
    if (!waits) this.hurried = false;
    const hurries = this.hurried && !this.away;
    const each = [
      ...queue.map(({ text }) => [text, hurries ? "Sending…" : "Waits"]),
      ...this.pending.map(({ text }) => [text, this.away ? "Waits for the connection" : hurries ? "Sending…" : "Sent"]),
    ];
    const key = JSON.stringify([each, waits, hurries]);
    if (key === this.waitingKey) return;
    this.waitingKey = key;
    const rows = each.map(([text, state]) => this.mine(text, state));
    if (waits) {
      rows.push(el("button.send-now", {
        title: "Send Now (Ctrl+Enter)",
        disabled: hurries,
        onclick: () => this.sendNow(),
      }, ...(hurries ? [el("span.typing-dots", { ariaHidden: "true" }, el("i"), el("i"), el("i")), "Sending…"] : ["Send Now"])));
    }
    this.waiting.replaceChildren(...rows);
    this.drawThinking();
  }

  /** Shows the live in-progress assistant reply extracted from the terminal screen. */
  drawStream() {
    const shows = this.showsLog() && !!this.streamText && !this.live.childElementCount;
    const key = shows ? this.streamText : "";
    if (key === this.streamKey) return;
    this.streamKey = key;
    if (!shows) {
      this.streaming.hidden = true;
      this.streaming.replaceChildren();
      return;
    }
    this.streaming.replaceChildren(
      ...markdown(this.streamText, this.host),
      el("div.stream-footer", {}, el("span.typing-dots", { ariaHidden: "true" }, el("i"), el("i"), el("i"))),
    );
    this.streaming.hidden = false;
    this.settle();
  }

  /** Shows an in-stream typing indicator below the last message while the agent is responding. */
  drawThinking() {
    const shows = this.showsLog() && (!!this.work || this.pending.length > 0) && !this.live.childElementCount && !this.streamText;
    const text = this.work ? this.work.text : "Thinking…";
    const about = this.work?.about || "";
    const key = shows ? JSON.stringify([text, about]) : "";
    if (key === this.thinkingKey) return;
    const wasHidden = this.thinking.hidden;
    this.thinkingKey = key;
    if (!shows) {
      this.thinking.hidden = true;
      this.thinking.replaceChildren();
      return;
    }
    this.thinking.replaceChildren(...[
      el("span.typing-dots", { ariaHidden: "true" }, el("i"), el("i"), el("i")),
      el("b", {}, text),
      about ? el("span.about", {}, about) : null,
    ].filter(Boolean));
    this.thinking.hidden = false;
    if (wasHidden) this.settle();
  }

  // What the terminal shows

  statusNews({ work, limits, question, tail, waits, stream }) {
    this.work = work;
    this.waits = waits;
    if (limits.length) this.limits = limits;
    clearTimeout(this.streamHoldTimer);
    this.streamHoldTimer = null;
    this.streamText = typeof stream === "string" && stream.trim() ? stream : null;
    if (this.streamText && !work) {
      this.streamHoldTimer = setTimeout(() => {
        this.streamHoldTimer = null;
        this.streamText = null;
        this.drawStream();
        this.drawThinking();
      }, 1800);
    }
    this.drawStatus();
    this.drawWaiting();
    const key = JSON.stringify([question?.text, question?.choices, tail, waits]);
    if (key !== this.liveKey) {
      this.liveKey = key;
      this.live.replaceChildren(...(question ? this.question(question) : tail && this.showsLog() ? [
        el("div.asks", {}, el("b", {}, waits ? `${this.host.name} waits for you` : "The terminal shows now"),
          el("pre.tail.pans", {}, tail), el("button.pill", { onclick: () => this.host.terminal() }, "Show the Terminal")),
      ] : []));
      if (question) this.toEnd(false); else this.settle();
    }
    this.drawStream();
    this.drawThinking();
  }

  /** The agent shows something that takes the next Enter as its answer. */
  get isAsking() { return !!this.waits || this.live.childElementCount > 0; }

  showsLog() { return this.state === "log" || this.state === "empty"; }

  question({ text, choices, cancels }) {
    const buttons = choices.map((choice, to) => el("button.choice", {
      onclick: () => {
        // The same question can come again: then the server sends another status before it.
        buttons.forEach((button) => { button.disabled = true; });
        setTimeout(() => buttons.forEach((button) => { button.disabled = false; }), 4000);
        buttons[to].classList.add("taken");
        this.host.send("read_answer", { choices: choices.map((each) => each.text), to });
        if (choice.writes) this.host.write();
      },
    }, el("b", {}, choice.text), choice.about ? el("small", {}, choice.about) : null));
    return [el("div.asks", {}, el("b", {}, `${this.host.name} asks`), text ? el("div.words.pans", {}, text) : null, buttons,
      cancels && this.host.stop ? el("button.pill", { onclick: () => this.host.stop() }, "Cancel") : null)];
  }

  drawStatus() {
    const { work, limits } = this;
    const key = JSON.stringify([work, limits]);
    if (key === this.statusKey) return;
    this.statusKey = key;
    const full = limits.filter((limit) => limit.used >= 70);
    const limitNodes = full.length ? el("span.limits", {}, full.map((limit) => {
      const reset = resetText(limit.reset);
      return el("span.limit", {}, `${limit.name} ${Math.round(limit.used)}%`,
        reset ? el("small", { title: `Resets in ${reset}` }, `↻ ${reset}`) : null);
    })) : null;
    const stop = work && this.host.stop ? el("button.stop", {
      ariaLabel: "Stop", title: "Stop", onclick: (event) => {
        const button = event.currentTarget;
        button.disabled = true;
        button.textContent = "Stopping…";
        setTimeout(() => { button.disabled = false; button.textContent = "Stop"; }, 1500);
        this.host.stop();
      },
    }, "Stop") : null;
    this.status.replaceChildren(...[
      work ? el("span.dot") : null,
      work ? el("b", {}, work.text) : null,
      work?.about ? el("span.about", {}, work.about) : null,
      limitNodes,
      stop,
    ].filter(Boolean));
    this.status.hidden = !work && !full.length;
  }

  // Scrolling

  scrolled() {
    const { scrollTop, scrollHeight, clientHeight } = this.scroller;
    const gap = scrollHeight - scrollTop - clientHeight;
    // Keep auto-scroll stuck through layout changes (new items or the status bar appearing);
    // only unstick when the user actually scrolls upward past the bottom threshold.
    if (gap < 40) this.sticks = true;
    else if (scrollTop < this.lastScrollTop) this.sticks = false;
    this.lastScrollTop = scrollTop;
    if (this.sticks) this.unseen = 0;
    this.updateNav();
    this.wantOlder();
  }

  updateNav() {
    const hasPrompts = this.showsLog() && (this.list.querySelector(":scope > .me") !== null || this.more);
    this.jumps.hidden = !hasPrompts;
    this.nextBtn.hidden = this.sticks;
    this.showEnd();
  }

  showEnd() {
    this.end.hidden = this.sticks;
    this.end.lastChild.textContent = this.unseen ? `${this.unseen} new` : "";
  }

  /** After a change of a size: the newest stays in view. */
  settle() {
    if (this.sticks) {
      this.scroller.scrollTop = this.scroller.scrollHeight;
      this.lastScrollTop = this.scroller.scrollTop;
    }
  }

  toEnd(smooth) {
    if (smooth && this.scroller.scrollHeight - this.scroller.scrollTop < this.scroller.clientHeight * 4) {
      this.scroller.scrollTo({ top: this.scroller.scrollHeight, behavior: "smooth" });
      return;
    }
    this.sticks = true;
    this.settle();
    this.scrolled();
  }

  wantOlder() {
    const { scroller } = this;
    if (!this.more || this.asks || !scroller.clientHeight || Date.now() < (this.retry ?? 0)) return;
    if (!this.jumpsPending && scroller.scrollTop > scroller.clientHeight * 2) return;
    this.asks = true;
    this.older.hidden = false;
    this.host.send("read_older");
  }

  /** To my message before this place, or after it; after the last one is the end. */
  jump(way) {
    const top = this.scroller.getBoundingClientRect().top;
    const places = [...this.list.querySelectorAll(":scope > .me")].map((me) => [me, me.getBoundingClientRect().top - top - 8]);
    const found = way < 0 ? places.findLast(([, y]) => y < -4) : places.find(([, y]) => y > 4);
    if (found) {
      this.sticks = false;
      this.scroller.scrollTop += found[1];
      this.lastScrollTop = this.scroller.scrollTop;
      this.scrolled();
      const [target] = found;
      target.classList.remove("flash");
      void target.offsetWidth;
      target.classList.add("flash");
      setTimeout(() => target.classList.remove("flash"), 700);
    } else if (way > 0) this.toEnd(false);
    else if (this.more) { this.jumpsPending = true; this.wantOlder(); } else this.scroller.scrollTop = 0;
  }
}

const firstLine = (text) => text.replace(/[*#`]/g, "").trim().split("\n")[0];

/** Formats a limit reset value (string duration or Unix seconds) for compact display. */
function resetText(reset) {
  if (typeof reset === "string") return reset.trim();
  if (typeof reset === "number" && Number.isFinite(reset)) {
    const mins = Math.max(0, Math.round((reset * 1000 - Date.now()) / 60000));
    if (mins <= 0) return "";
    if (mins >= 1440) return `${Math.floor(mins / 1440)}d${Math.floor((mins % 1440) / 60)}h`;
    if (mins >= 60) return `${Math.floor(mins / 60)}h${mins % 60}m`;
    return `${mins}m`;
  }
  return "";
}

/** What the agent did between two texts: the last steps show, the others after a tap. */
const SHOWN = 3;
function steps() {
  return el("div.steps", {}, el("button.more", { hidden: true, onclick: (event) => {
    event.currentTarget.parentElement.classList.add("all");
  } }));
}

function count(group) {
  const hidden = group.childElementCount - 1 - SHOWN;
  const button = group.firstElementChild;
  // One hidden step would take the same room as the button.
  group.classList.toggle("folds", hidden > 1);
  button.hidden = hidden <= 1;
  button.textContent = `${hidden} earlier steps`;
}
