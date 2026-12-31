// Small helpers for elements, menus and dialogs.

/** An element: `el("button.flat", { title: "x", onclick }, child, "text")`. */
export function el(what, attributes = {}, ...children) {
  const [tag, ...classes] = what.split(".");
  const element = document.createElement(tag || "div");
  if (classes.length) element.className = classes.join(" ");
  for (const [name, value] of Object.entries(attributes)) {
    if (value === undefined || value === null || value === false) continue;
    if (name.startsWith("on") || name in element) element[name] = value;
    else element.setAttribute(name, value === true ? "" : value);
  }
  element.append(...children.flat().filter((child) => child !== null && child !== undefined && child !== false));
  return element;
}

export const $ = (id) => document.getElementById(id);

export function icon(name, extra = "") {
  const element = el(`span.icon${extra}`, { ariaHidden: "true" });
  element.style.setProperty("--icon", `url(${new URL(`./icons/${name}.svg`, import.meta.url).pathname})`);
  return element;
}

export function iconButton(name, title, onclick, extra = "") {
  return el(`button.flat${extra}`, { title, ariaLabel: title, onclick, tabIndex: -1 }, icon(name));
}

let openMenu = null;

export function closeMenu() {
  openMenu?.remove();
  openMenu = null;
}

/**
 * A menu at a place of the window. An item is `"-"` (a line), `{ label }` (a heading) or
 * `{ title, keys, on, checked, run }`. With `up` the menu ends at `y`.
 */
export function menu(items, x, y, right = false, up = false) {
  closeMenu();
  const box = el("div.menu", { role: "menu" });
  for (const item of items) {
    if (!item) continue;
    if (item === "-") {
      if (box.lastElementChild && box.lastElementChild.tagName !== "HR") box.append(el("hr"));
    } else if (item.label) {
      box.append(el("div.label", {}, item.label));
    } else {
      const check = typeof item.checked === "boolean" ? el(`span.check${item.checked ? ".on" : ""}`) : null;
      box.append(el("button", {
        role: "menuitem", disabled: item.on === false,
        onclick: () => { closeMenu(); item.run(); },
      }, check, item.title, item.keys ? el("span.keys", {}, item.keys) : null));
    }
  }
  if (box.lastElementChild?.tagName === "HR") box.lastElementChild.remove();
  document.body.append(box);
  const size = box.getBoundingClientRect();
  if (right) x -= size.width;
  if (up) y -= size.height;
  box.style.left = `${Math.max(8, Math.min(x, innerWidth - size.width - 8))}px`;
  box.style.top = `${Math.max(8, Math.min(y, innerHeight - size.height - 8))}px`;
  openMenu = box;
}

/** The keys of an open menu; `true` when the menu took the key. */
export function menuKey(event) {
  if (!openMenu) return false;
  const buttons = [...openMenu.querySelectorAll("button:enabled")];
  const at = buttons.indexOf(document.activeElement);
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (event.key === "Escape") closeMenu();
  else if (step) buttons[(at + step + buttons.length) % buttons.length]?.focus();
  else if (event.key !== "Enter" && event.key !== " ") return !/^(Shift|Control|Alt|Meta)$/.test(event.key);
  else return at >= 0 && (buttons[at].click(), true);
  return true;
}

addEventListener("pointerdown", (event) => {
  if (openMenu && !openMenu.contains(event.target)) {
    closeMenu();
    event.preventDefault();
  }
}, true);

let afterDialog = () => {};
export function onDialogClosed(run) { afterDialog = run; }

export function dialog(kind, ...children) {
  const box = el(`dialog.${kind}`, {}, children);
  box.addEventListener("close", () => { box.remove(); afterDialog(); });
  box.addEventListener("click", (event) => { if (event.target === box && kind !== "alert") box.close(); });
  // A search field takes the first Escape for itself.
  box.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !event.isComposing) { event.preventDefault(); box.close(); }
  });
  document.body.append(box);
  box.showModal();
  return box;
}

/**
 * Asks the user. The answer is `null` for Cancel, else the text of the field, or `true` without a
 * field.
 */
export function ask({ title, text, confirm = "OK", danger = false, value, cancel = "Cancel", act }) {
  return new Promise((resolve) => {
    let answer = null;
    const field = value === undefined ? null : el("input.entry", { value, ariaLabel: title });
    const box = dialog("alert", el("h2", {}, title), text ? el("p", {}, text) : null, field,
      el("div.buttons", {},
        cancel ? el("button.pill", { onclick: () => box.close() }, cancel) : null,
        el(`button.pill.${danger ? "danger" : "suggested"}`, {
          autofocus: !field, onclick: () => { answer = act ? act() : field ? field.value : true; box.close(); },
        }, confirm)));
    field?.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.isComposing) { answer = field.value; box.close(); }
    });
    field?.select();
    box.addEventListener("close", () => resolve(answer));
  });
}

export function toast(text, button) {
  const box = el("div.toast", { role: "status" }, el("span", {}, text));
  if (button) box.append(el("button", { onclick: () => { box.remove(); button.run(); } }, button.title));
  $("toasts").append(box);
  setTimeout(() => box.remove(), 5000);
  return box;
}
