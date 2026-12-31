// The koppi of an agent: a container that sees only its project, and asks the user for more (the
// messages `read_box` of docs/read.md). Part of the view of a conversation.

import { el, icon } from "./dom.js";

/** What a right gives, for a text such as "Connect to example.org". */
const RIGHTS = {
  net: { does: "Connect to", name: "Network", hint: "example.org or *.example.org" },
  repo: { does: "Read and push the GitHub repository", name: "GitHub Repository", hint: "owner/name" },
  pass: { does: "Read the password", name: "Password", hint: "shop/database" },
  token: { does: "Use an access token of", name: "Access Token", hint: "provider/account" },
  see: { does: "Read the project", name: "See a Project", hint: "folder below ~/dev", always: true },
  change: { does: "Change the project", name: "Change a Project", hint: "folder below ~/dev", always: true },
};
const does = (kind) => RIGHTS[kind]?.does ?? kind;

export class Box {
  /** `host` is that of the view. `changed()` comes when a size changes. */
  constructor(host, changed) {
    this.host = host;
    this.changed = changed;
    this.questions = el("div.doors", { role: "status" });
    this.name = el("span");
    this.list = el("div.rights");
    this.problem = el("p.wrong", { hidden: true, role: "alert" });
    this.kind = el("select", { ariaLabel: "What to Allow", onchange: () => this.pick() },
      Object.entries(RIGHTS).map(([value, { name }]) => el("option", { value }, name)));
    this.what = el("input", { type: "text", ariaLabel: "Which One", autocapitalize: "off", autocomplete: "off", spellcheck: false });
    this.always = el("input", { type: "checkbox" });
    this.next = el("p.next", { hidden: true }, "It works from the next start of the agent.");
    this.stop = el("button.pill.stop", { type: "button", onclick: () => this.end() }, "End the Koppi");
    const form = el("form", { onsubmit: (event) => { event.preventDefault(); this.give(); } },
      this.kind, this.what, el("label", {}, this.always, "Always for this project"), this.next, el("button.pill", { type: "submit" }, "Allow"));
    this.bar = el("details.box", { hidden: true, ontoggle: () => this.changed() },
      el("summary", {}, el("b", {}, "Koppi"), this.name, icon("pan-down")),
      el("div.inside", {}, this.list, form, this.stop));
    this.pick();
  }

  /** Draws the state; null: there is no box. Tells if there is a new question. */
  draw(box) {
    this.bar.hidden = !box;
    if (!box) this.bar.open = false;
    const { project = "", questions = [], rights = [], wrong = null } = box ?? {};
    const more = rights.length ? ` and ${rights.length} more ${rights.length === 1 ? "right" : "rights"}` : "";
    this.name.textContent = `${this.host.name} sees only ${project}${more}`;
    this.list.replaceChildren(...[
      wrong ? el("p.wrong", {}, `The file of the rights is wrong: ${wrong}`) : null,
      ...rights.map(({ right, what, always }) => el("div", {}, el("span", {}, `${does(right)} `, el("b", {}, what)),
        el("small", {}, always ? "Always" : "Until it ends"))),
    ].filter(Boolean));
    const now = new Map(questions.map((question) => [`${question.number} ${question.kind} ${question.what}`, question]));
    // A number can come again for another question, so the card is for the whole question.
    // The cards that stay keep their buttons as they are: a tap can be on its way.
    for (const card of [...this.questions.querySelectorAll(".asks")]) if (!now.delete(card.dataset.question)) card.remove();
    for (const question of now.values()) this.questions.append(this.card(question));
    if (!this.questions.querySelector(".asks")) this.done(null);
    this.changed();
    return now.size > 0;
  }

  card({ number, kind, what, does: words = does(kind), shows = what, why = null, command = false, lasts = "This time", stays = true }) {
    const choice = (title, about, yes, always) => el("button.choice", {
      onclick: (event) => {
        card.querySelectorAll("button").forEach((button) => { button.disabled = true; });
        event.currentTarget.classList.add("taken");
        this.send({ do: "answer", number, yes, always });
      },
    }, el("b", {}, title), about ? el("small", {}, about) : null);
    const card = el("div.asks", {}, el("b", {}, `${this.host.name} asks for access`),
      el("div.words", {}, `${words} `, command ? null : el("b.what", {}, shows)),
      why ? el("div.words", {}, `Its reason: ${why}`) : null,
      command ? el("pre.command", { tabIndex: 0 }, shows) : null,
      choice("Allow", lasts, true, false),
      stays ? choice("Always Allow", "Each agent in this project", true, true) : null,
      choice("Do Not Allow", "", false, false));
    card.dataset.question = `${number} ${kind} ${what}`;
    return card;
  }

  pick() {
    const { hint, always = false } = RIGHTS[this.kind.value];
    this.what.placeholder = hint;
    this.always.checked = always;
    this.always.disabled = always;
    this.next.hidden = !always;
  }

  give() {
    const what = this.what.value.trim();
    if (!what) { this.what.focus(); return; }
    this.gives = true;
    this.send({ do: "give", right: this.kind.value, what, always: this.always.checked });
  }

  /** Two taps: the work of the agent stops at once. */
  end() {
    if (this.stop.classList.contains("sure")) { this.send({ do: "kill" }); return; }
    this.stop.classList.add("sure");
    this.stop.textContent = "End It Now?";
    setTimeout(() => { this.stop.classList.remove("sure"); this.stop.textContent = "End the Koppi"; }, 4000);
  }

  send(message) {
    this.done(null, true);
    this.host.send("read_box", message);
  }

  /** The answer of the box to the last message. */
  done(problem, sent = false) {
    if (!sent && !problem && this.gives) this.what.value = "";
    if (!sent) this.gives = false;
    this.problem.hidden = !problem;
    this.problem.textContent = problem ? `That did not work: ${problem}` : "";
    if (!problem) return;
    this.questions.querySelectorAll("button").forEach((button) => { button.disabled = false; button.classList.remove("taken"); });
    (this.bar.open ? this.stop.parentElement : this.questions).prepend(this.problem);
    this.changed();
  }
}
