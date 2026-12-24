// Files from the browser to the computer: from the phone, dropped on a pane, or pasted.

import { el, toast } from "./dom.js";
import { send } from "./link.js";
import * as panes from "./panes.js";
import { S } from "./main.js";

const MAX_SIZE = 100 * 1024 * 1024;

async function upload(file) {
  if (file.size > MAX_SIZE) throw new Error("it is larger than 100 MB");
  const answer = await fetch(`/upload?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file });
  if (!answer.ok) throw new Error(`the server says ${answer.status}`);
  return answer.text();
}

/** Sends the files and types their paths in the pane that has the focus now. */
export async function sendFiles(files, pane = S.focus) {
  // The files go to the computer of the server, and its paths mean nothing on another machine.
  const machine = S.machines.find((each) => each.active);
  if (machine && machine.link !== "here") {
    toast(`Files cannot go to ${machine.name} yet`);
    return;
  }
  const busy = toast(files.length === 1 ? `Sending ${files[0].name}…` : `Sending ${files.length} files…`);
  const paths = [];
  for (const file of files) {
    try {
      paths.push(await upload(file));
    } catch (error) {
      toast(`${file.name} was not sent: ${error.message}`);
    }
  }
  busy.remove();
  if (paths.length) send("files", { pane, paths });
}

export function chooseFiles() {
  const pane = S.focus;
  const input = el("input", { type: "file", multiple: true });
  input.onchange = () => { if (input.files.length) sendFiles([...input.files], pane); };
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
    if (files.length && at) sendFiles(files, at.pane);
  });
}
