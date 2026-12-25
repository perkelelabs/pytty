// Files from the browser to the computer: from the phone, dropped on a pane, or pasted.

import { attach } from "./chat.js";
import { el, toast } from "./dom.js";
import { connected, send } from "./link.js";
import * as panes from "./panes.js";
import { S } from "./main.js";

const MAX_SIZE = 100 * 1024 * 1024;

async function upload(file) {
  if (file.size > MAX_SIZE) throw new Error("it is larger than 100 MB");
  const answer = await fetch(`/upload?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file });
  if (!answer.ok) throw new Error(`the server says ${answer.status}`);
  return answer.text();
}

/** A small picture of an image file, so the user sees that it is the right one. `null` for others. */
export function preview(file) {
  if (!file.type.startsWith("image/")) return null;
  const picture = el("img.preview", { alt: "", src: URL.createObjectURL(file) });
  // Not every browser can show each format of a phone. The name is there without it.
  picture.onerror = () => picture.remove();
  return picture;
}

/** Sends the files to the computer. The answer has those that arrived: `{ name, path, file }`. */
export async function uploadFiles(files) {
  // The files go to the computer of the server, and its paths mean nothing on another machine.
  const machine = S.machines.find((each) => each.active);
  if (machine && machine.link !== "here") {
    toast(`Files cannot go to ${machine.name} yet`);
    return [];
  }
  const busy = toast(files.length === 1 ? `Sending ${files[0].name}…` : `Sending ${files.length} files…`);
  const sent = [];
  for (const file of files) {
    try {
      sent.push({ name: file.name, path: await upload(file), file });
    } catch (error) {
      toast(`${file.name} was not sent: ${error.message}`);
    }
  }
  busy.remove();
  return sent;
}

/** Sends the files and types their paths in the pane that has the focus now. */
export async function sendFiles(files, pane = S.focus) {
  const sent = await uploadFiles(files);
  const paths = sent.map((file) => file.path);
  // A phone ends the connection while its picker or camera covers the page.
  for (let tries = 0; paths.length && !connected() && tries < 100; tries += 1) {
    await new Promise((resolve) => { setTimeout(resolve, 200); });
  }
  if (!paths.length) return;
  if (!connected()) { toast("No connection: send the files again"); return; }
  send("files", { pane, paths });
  // The terminal shows only the path.
  const pictures = sent.map((each) => preview(each.file)).filter(Boolean);
  if (!pictures.length) return;
  const box = toast(pictures.length === 1 ? sent.find((each) => each.file.type.startsWith("image/")).name : `${pictures.length} pictures`);
  box.classList.add("pictures");
  box.prepend(...pictures);
  for (const picture of pictures) picture.onload = () => URL.revokeObjectURL(picture.src);
  toast(paths.length === 1 ? "The file is in the prompt" : `${paths.length} files are in the prompt`);
}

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
    if (files.length && event.target.closest?.("#chat-box")) { attach(files); return; }
    const at = event.target.closest?.("#panes") ? panes.at(event) : null;
    if (files.length && at) sendFiles(files, at.pane);
  });
}
