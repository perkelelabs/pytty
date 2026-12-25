// The clipboard of the browser. Safari gives it only to a call that a tap itself makes, before
// anything else is awaited, and then shows a small "Paste" of its own that the user taps too.

import { ask, toast } from "./dom.js";
import { sendFiles } from "./files.js";
import { sendLater } from "./link.js";
import { isHand, S } from "./main.js";

export async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    // A browser lets a page write only soon after a click or a key.
    toast("The program copied text", { title: "Copy", run: () => navigator.clipboard.writeText(text) });
  }
}

/** The text of a link that has no other text, as from the share menu of a phone. */
const linkText = (list) => list.split(/\r?\n/).filter((line) => line && !line.startsWith("#")).join("\n");

/** What `items` hold: `{ text }`, or `{ files }` when there is no text. */
async function contents(items) {
  const read = async (type) => {
    const item = items.find((each) => each.types.includes(type));
    return item ? (await item.getType(type)).text() : "";
  };
  const text = await read("text/plain") || linkText(await read("text/uri-list"));
  if (text) return { text };
  const files = [];
  for (const item of items) {
    const type = item.types.find((each) => each.startsWith("image/"));
    if (type) files.push(new File([await item.getType(type)], `image.${type.slice(6).replace(/\W.*/, "")}`, { type }));
  }
  return { files };
}

/** The same of a paste event, which the menu of the browser and its keys make. */
export function eventContents(data) {
  return { text: data.getData("text/plain") || linkText(data.getData("text/uri-list")), files: [...data.files] };
}

function readAll() {
  const { clipboard } = navigator;
  // Not in Firefox before 127.
  return clipboard.read ? clipboard.read().then(contents) : clipboard.readText().then((text) => ({ text }));
}

/** From a tap or a key: the clipboard must be asked in the same call. */
export async function paste(pane = S.focus) {
  if (!navigator.clipboard) {
    toast("The browser gives the clipboard only to a page with https");
    return;
  }
  let found;
  try {
    found = await readAll();
  } catch (error) {
    console.info("clipboard:", error);
    const text = isHand() ? "Nothing was pasted. Tap Paste, then the small Paste of the browser."
      : "Nothing was pasted. Try Ctrl+Shift+V.";
    toast(text, { title: "Paste", run: () => paste(pane) });
    return;
  }
  if (found.text) sendLater("paste", { pane, text: found.text });
  else if (found.files?.length) sendFiles(found.files, pane);
  else toast("The clipboard has no text and no image");
}

/** A program asks for the text of the clipboard. */
export async function readClipboard({ pane, confirm }) {
  const read = () => navigator.clipboard.readText().catch(() => null);
  let text = confirm ? null : await read();
  if (text === null) {
    text = await ask({
      title: "Let the Program Read the Clipboard?", text: "The program in this terminal asks for its text.",
      confirm: "Allow", act: read,
    });
  }
  sendLater("answer", { pane, text });
}
