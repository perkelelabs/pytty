// Files from the browser to the computer: from the phone, dropped on a pane, or pasted.

import { dialog, el, toast } from "./dom.js";
import { sendLater } from "./link.js";
import * as panes from "./panes.js";
import { S } from "./main.js";

const MAX_SIZE = 100 * 1024 * 1024;

async function upload(file, machine) {
  if (file.size > MAX_SIZE) throw new Error("it is larger than 100 MB");
  const answer = await fetch(`/upload?name=${encodeURIComponent(file.name)}&machine=${encodeURIComponent(machine ?? "")}`, { method: "POST", body: file });
  if (!answer.ok) throw new Error(await answer.text() || `the server says ${answer.status}`);
  return answer.text();
}

/** Opens a full-size preview dialog for `src` (a blob URL kept alive by the caller). */
export function showPicture(name, src) {
  const shown = dialog("picture", el("img", { alt: name, src }), el("p", {}, name));
  shown.addEventListener("click", () => shown.close());
}

const IMAGE_NAME = /\.(png|jpe?g|gif|webp|avif|heic|heif|bmp|svg)$/i;
const isImage = (file) => file.type?.startsWith("image/") || (!file.type && IMAGE_NAME.test(file.name));

/** A small picture of an image file, so the user sees that it is the right one. `null` for others. */
export function preview(file, { autoRevoke = false } = {}) {
  if (!isImage(file)) return null;
  const url = URL.createObjectURL(file);
  let revoked = false;
  const revoke = () => {
    if (!revoked) {
      revoked = true;
      URL.revokeObjectURL(url);
    }
  };
  const img = () => {
    const picture = el("img.preview", { alt: "", src: url });
    // Not every browser can show each format of a phone. The name is there without it.
    picture.onerror = () => { revoke(); picture.remove(); };
    if (autoRevoke) picture.onclick = () => showPicture(file.name, url);
    return picture;
  };
  if (autoRevoke) setTimeout(revoke, 6000);
  return { element: img(), img, url, revoke };
}

/** Sends the files to the machine of `pane`. The answer has those that arrived: `{ name, path, file }`. */
export async function uploadFiles(files, pane = S.focus) {
  const machine = panes.machine(pane);
  const busy = toast(files.length === 1 ? `Sending ${files[0].name}…` : `Sending ${files.length} files…`);
  const sent = [];
  for (const file of files) {
    try {
      sent.push({ name: file.name, path: await upload(file, machine), file });
    } catch (error) {
      toast(`${file.name} was not sent: ${error.message}`);
    }
  }
  busy.remove();
  return sent;
}

/** Sends the files and types their paths in the pane that has the focus now. */
export async function sendFiles(files, pane = S.focus) {
  // Capture blob URLs synchronously before awaiting fetch(), because WebKit can detach
  // a pasted File from its ClipboardEvent backing store across async boundaries.
  const previews = new Map(files.map((file) => [file, preview(file, { autoRevoke: true })]));
  const sent = await uploadFiles(files, pane);
  const kept = new Set(sent.map((each) => each.file));
  for (const [file, pic] of previews) { if (!kept.has(file)) pic?.revoke(); }
  const paths = sent.map((file) => file.path);
  if (!paths.length) return;
  if (!await sendLater("files", { pane, paths })) {
    for (const pic of previews.values()) pic?.revoke();
    toast("No connection: send the files again");
    return;
  }
  const pictures = sent.map((each) => previews.get(each.file)?.element).filter(Boolean);
  if (pictures.length) {
    const first = sent.find((each) => isImage(each.file));
    const label = pictures.length === 1 ? `${first.name} in prompt` : `${pictures.length} pictures in prompt`;
    const box = toast(label);
    box.classList.add("pictures");
    box.prepend(...pictures);
  } else {
    toast(paths.length === 1 ? "The file is in the prompt" : `${paths.length} files are in the prompt`);
  }
}

let onDropReading = null;
export const setOnDropReading = (fn) => { onDropReading = fn; };

/** `take` gets the files that the user picks. */
export function chooseFiles(take = sendFiles) {
  const pane = S.focus;
  // In the page, because Safari can forget an input that is not and then tells nothing.
  document.querySelector("#files")?.remove();
  const input = el("input", { id: "files", type: "file", multiple: true, hidden: true });
  input.onchange = () => {
    if (input.files.length) take([...input.files], pane);
    input.remove();
  };
  document.body.append(input);
  input.click();
}

export function startDrop() {
  const hasFiles = (event) => event.dataTransfer?.types.includes("Files");
  // Also outside of the panes: else the browser leaves the page and shows the file.
  addEventListener("dragover", (event) => { if (hasFiles(event)) event.preventDefault(); });
  addEventListener("drop", (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    const files = [...event.dataTransfer.files];
    const at = event.target.closest?.("#panes") ? panes.at(event) : null;
    if (!files.length || !at) return;
    if (event.target.closest?.(".read") && onDropReading) onDropReading(files, at.pane);
    else sendFiles(files, at.pane);
  });
}
