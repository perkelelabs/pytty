#!/usr/bin/python3
"""A false coding agent: it writes its log and draws its screen like the one whose name it has
(claude, codex or agy). `--mb 50` starts with a log of that size. `--hidden`: Codex does not tell its conversation.
`--box`: it is in a box that asks for access."""
import json
import os
import select
import shutil
import socket
import sys
import termios
import textwrap
import threading
import time
import tty
import uuid

NAME = os.path.basename(sys.argv[0])
HOME = os.path.expanduser("~")
ANSWER = """## Watering

The tomatoes need **two litres** each morning. I changed `src/garden/plan.rs` and the
notes in /home/gardener/projects/garden/docs/watering-of-the-tomatoes.md, see also
[the guide](https://example.com/guide?plant=tomato&litres=2) and http://127.0.0.1:9090/plan.

1. Check the soil
2. Water the *roots*, not the leaves
   - slowly
   - in the shade
3. Write it down

| Plant | Litres | When | What to look at before you water it |
|---|---:|---|---|
| Tomato | 2 | Morning | The soil, two centimetres deep |
| Bean | 1.5 | Evening | The leaves |

```rust
fn litres(plant: &str) -> f32 { if plant == "tomato" { 2.0 } else { 1.5 } } // a long line of code
```

> The peas can wait until <b>Sunday</b>.

- [x] tomatoes
- [ ] beans <img src=x onerror="window.pwned = 1">
"""


def now(shift=0):
    return time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(time.time() + shift))


class Log:
    def __init__(self):
        self.new()

    def new(self):
        """A new conversation, as after /clear."""
        stamp = f"{int(time.time() * 1000):012x}"
        tail = uuid.uuid4().hex
        self.id = f"{stamp[:8]}-{stamp[8:]}-7{tail[1:4]}-8{tail[5:8]}-{tail[8:20]}"
        self.step = 0
        if NAME == "claude":
            os.makedirs(f"{HOME}/.claude/sessions", exist_ok=True)
            os.makedirs(f"{HOME}/.claude/projects/-work", exist_ok=True)
            self.path = f"{HOME}/.claude/projects/-work/{self.id}.jsonl"
            self.status("idle")
        elif NAME == "codex":
            folder = time.strftime(f"{HOME}/.codex/sessions/%Y/%m/%d")
            os.makedirs(folder, exist_ok=True)
            self.path = f"{folder}/rollout-2026-01-01T00-00-00-{self.id}.jsonl"
            self.write([{"type": "session_meta", "payload": {"originator": "codex-tui", "cwd": os.getcwd()}}])
        else:
            data = f"{HOME}/.gemini/antigravity-cli"
            os.makedirs(f"{data}/presence", exist_ok=True)
            os.makedirs(f"{data}/brain/{self.id}/.system_generated/logs")
            self.path = f"{data}/brain/{self.id}/.system_generated/logs/transcript_full.jsonl"
            self.lock = open(f"{data}/presence/{self.id}.lock", "w")

    def status(self, status):
        if NAME == "claude":
            with open(f"{HOME}/.claude/sessions/{os.getpid()}.json", "w") as file:
                json.dump({"sessionId": self.id, "status": status}, file)

    def write(self, entries):
        with open(self.path, "a") as file:
            file.write("".join(json.dumps(entry) + "\n" for entry in entries))

    def entry(self, kind, shift=0, **of):
        at = now(shift)
        if NAME == "claude":
            made = {
                "me": lambda: {"type": "user", "message": {"content": of["text"]}, "origin": {"kind": "human"}},
                "agent": lambda: {"type": "assistant", "message": {"content": [{"type": "text", "text": of["text"]}]}},
                "thought": lambda: {"type": "assistant", "message": {"content": [{"type": "thinking", "thinking": of["text"]}]}},
                "tool": lambda: {"type": "assistant", "message": {"content": [{"type": "tool_use", "id": of["id"], "name": "Bash", "input": {"command": of["text"], "description": of["about"]}}]}},
                "result": lambda: {"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": of["id"], "content": of["text"], "is_error": of.get("error", False)}]}},
            }[kind]()
            return [{**made, "timestamp": at, "uuid": str(uuid.uuid4()), "sessionId": self.id}]
        if NAME == "codex":
            item = {
                "me": lambda: {"type": "UserMessage", "content": [{"type": "text", "text": of["text"]}]},
                "agent": lambda: {"type": "AgentMessage", "content": [{"type": "Text", "text": of["text"]}]},
                "thought": lambda: {"type": "Reasoning", "summary_text": [of["text"]]},
                "tool": lambda: None,
                "result": lambda: {"type": "CommandExecution", "id": of["id"], "command": ["sh", "-lc", of.get("about", "cat notes/tomatoes.md")], "aggregated_output": of["text"], "exit_code": int(of.get("error", False))},
            }[kind]()
            return [{"timestamp": at, "type": "event_msg", "payload": {"type": "item_completed", "item": item}}] if item else []
        self.step += 1
        of_agy = {
            "me": lambda: {"type": "USER_INPUT", "content": f"<USER_REQUEST>\n{of['text']}\n</USER_REQUEST>"},
            "agent": lambda: {"type": "PLANNER_RESPONSE", "content": of["text"]},
            "thought": lambda: {"type": "PLANNER_RESPONSE", "thinking": of["text"]},
            "tool": lambda: {"type": "PLANNER_RESPONSE", "tool_calls": [{"name": "run_command", "args": {"CommandLine": json.dumps(of["text"]), "toolSummary": json.dumps(of["about"])}}]},
            "result": lambda: {"type": "GENERIC", "content": of["text"]},
        }[kind]()
        return [{**of_agy, "step_index": self.step, "created_at": at}]

    def turn(self, number, shift=0):
        tool = f"t{number}-{uuid.uuid4().hex[:6]}"
        return [
            *self.entry("me", shift, text=f"Question {number}: how often must I water the tomatoes?"),
            *self.entry("thought", shift, text="The user has a **garden**."),
            *self.entry("tool", shift, id=tool, text="cat notes/tomatoes.md", about="Read the notes of the garden"),
            *self.entry("result", shift, id=tool, text=f"note {number}\n" + "dry soil " * 400),
            *self.entry("agent", shift, text=ANSWER),
        ]


def draw(rows, foot):
    size = shutil.get_terminal_size()
    out = []
    for row in rows + foot:
        out += [row[at:at + size.columns] for at in range(0, max(1, len(row)), size.columns)]
    print("\x1b[2J\x1b[H" + "\r\n".join(out[-size.lines:]), end="", flush=True)


def key(wait=None):
    if not select.select([0], [], [], wait)[0]:
        return None
    data = os.read(0, 4096).decode(errors="replace")
    return data


SAID = "● Each morning, two litres for each plant."


class Box:
    """The control socket of a box: it asks for one address, and takes answers."""

    def __init__(self, path):
        self.state = {"project": "garden", "repo": "me/garden", "wrong": None,
                      "questions": [{"number": 1, "kind": "net", "what": "seeds.example.org:443"}],
                      "rights": [{"right": "pass", "what": "garden/*", "always": True}]}
        self.server = socket.create_server(path, family=socket.AF_UNIX)
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            client = self.server.accept()[0]
            threading.Thread(target=self.answer, args=(client,), daemon=True).start()

    def answer(self, client):
        request = json.loads(client.makefile().readline())
        reply = {"done": True}
        right = None
        if request["do"] == "state":
            until = time.time() + request["wait"] / 1000
            while json.dumps(self.state) == request["known"] and time.time() < until:
                time.sleep(0.1)
            reply = {**self.state, "is": json.dumps(self.state)}
        elif request["do"] == "answer":
            asked = self.state["questions"].pop()
            if request["yes"]:
                right = {"right": asked["kind"], "what": asked["what"], "always": request["always"]}
        elif request["do"] == "give":
            if " " in request["what"]:
                reply = {"error": "this is no address, such as example.org"}
            else:
                right = {name: request[name] for name in ("right", "what", "always")}
        elif request["do"] == "kill":
            os.kill(os.getpid(), 9)
        if right:
            self.state = {**self.state, "rights": [*self.state["rights"], right]}
        client.sendall((json.dumps(reply) + "\n").encode())
        client.close()


def main():
    if "--box" in sys.argv:
        if "TYTTYY_CONTROL" not in os.environ:
            os.environ["TYTTYY_CONTROL"] = f"/tmp/box-{os.getpid()}"
            os.execv(sys.argv[0], sys.argv)
        Box(os.environ["TYTTYY_CONTROL"])
    log = Log()
    size = float(sys.argv[sys.argv.index("--mb") + 1]) if "--mb" in sys.argv else 0.02
    made = number = 0
    while made < size * 1e6:
        number += 1
        entries = log.turn(number, -3600 * 30 + number)
        made += sum(len(json.dumps(entry)) for entry in entries)
        log.write(entries)
    rows = ["Tomatoes", "", SAID, ""]
    text = ""
    sign = "›" if NAME == "codex" else "❯" if NAME == "claude" else ">"
    print(f"\x1b]0;{NAME} in the garden\x07", end="")
    while True:
        status = {"claude": "5h 12% resets in 3h31m", "agy": "gemini:5h ▉▉ 81% ↻1h02m",
                  "codex": "gpt-6 high" if "--hidden" in sys.argv else f"gpt-6 high · {log.id}"}[NAME]
        draw(rows, ["─" * 30, f"{sign} {text}", "─" * 30, status])
        data = key()
        for char in data:
            if char not in "\r\n":
                text += char
        if not data.endswith(("\r", "\n")):
            if data == "\x03":
                return
            continue
        said, text = text, ""
        rows += [f"{sign} {said}", ""]
        if said == "/clear":
            log.new()
            rows = ["A new conversation", ""]
            continue
        if said == "late":
            # It works before its log has the message.
            log.status("busy")
            for second in range(10):
                draw(rows, [f"✽ Watering… ({second}s · ↓ 1.2k tokens)", "", f"{sign} ", status])
                key(0.25)
        if NAME == "claude" and said == "work":
            # A notice from before a restart, which never goes, and a message that waited.
            wait = {"type": "queue-operation", "timestamp": now(), "sessionId": log.id}
            log.write([{**wait, "operation": "enqueue", "content": "<task-notification>lost</task-notification>"},
                       {**wait, "operation": "enqueue", "content": said}, {**wait, "operation": "dequeue"}])
        log.write(log.entry("me", text=said))
        if said == "ask":
            chosen = ask(log, rows, sign)
            log.write(log.entry("agent", text=f"You chose: {chosen}"))
            continue
        if said == "menu":
            log.write(log.entry("agent", text=f"Your model: {menu(rows)}"))
            continue
        if said == "strange":
            draw(rows, ["Something that no page knows", "Press y to go on"])
            log.status("waiting")
            while "y" not in key():
                pass
        log.status("busy")
        for number in range(5 if said == "work" else 1):
            tool = uuid.uuid4().hex
            log.write(log.entry("tool", id=tool, text=f"step {number}\nsleep 1", about=f"Step {number} of the work"))
            for second in range(4 if said == "work" else 1):
                line = {"claude": f"✽ Watering… ({number}s · ↓ 1.2k tokens)", "codex": f"• Working ({number}s • esc to interrupt)",
                        "agy": f"⣾ Running command... {number}s"}[NAME]
                draw(rows, [line, "", f"{sign} ", status])
                key(0.25)
            log.write(log.entry("result", id=tool, text=f"done {number}", error=number == 3))
        log.write(log.entry("agent", text=f"You said: {said}\n\n{ANSWER}"))
        log.status("idle")
        rows += [f"● You said: {said}", ""]


def ask(log, rows, sign):
    choices = ["Yes", "Yes, and do not ask again for water in /garden", "No"]
    at = 0
    log.status("waiting")
    while True:
        # The agents break their rows themselves, and go on below the text.
        width = shutil.get_terminal_size().columns - 1
        lines = [line for i, choice in enumerate(choices) for line in textwrap.wrap(
            f" {sign if i == at else ' '} {i + 1}. {choice}", width, subsequent_indent="      ", drop_whitespace=True)]
        draw(rows, ["─" * 30, " Bash command", "", "   water --plant tomato --litres 2", "", " Do you want to proceed?", *lines, "", " Esc to cancel"])
        data = key()
        # The keys can come together.
        for part in data.replace("\x1bO", "\x1b[").split("\x1b["):
            if part.startswith("B"):
                at = min(at + 1, len(choices) - 1)
            if part.startswith("A"):
                at = max(at - 1, 0)
            if part.endswith("\r"):
                log.status("idle")
                return choices[at]


def menu(rows):
    """As `/model` of Claude Code: a second column, a part that opens, and Esc."""
    first, more = [("Small (recommended)", "For a pot"), ("Large", "For the garden")], [("Old", "For the shed")]
    at, opened = 0, False
    while True:
        lines = [*first, ("▾" if opened else "▸", "More models"), *(more if opened else [])]
        shown, number = [], 0
        for i, (name, about) in enumerate(lines):
            mark = "❯" if i == at else " "
            if about == "More models":
                shown.append(f"  {mark} {name}   {about}")
            else:
                number += 1
                shown.append(f"  {mark} {number}.  {name:21}{about}")
        draw(rows, ["▔" * 30, "  Select model", "", *shown, "", "  enter to save · esc to cancel"])
        data = key()
        if data == "\x1b":
            return "as before"
        for part in data.replace("\x1bO", "\x1b[").split("\x1b["):
            if part.startswith("B"):
                at = min(at + 1, len(lines) - 1)
            if part.startswith("A"):
                at = max(at - 1, 0)
            if part.endswith("\r"):
                if lines[at][1] != "More models":
                    return lines[at][0]
                opened = not opened


before = termios.tcgetattr(0)
tty.setraw(0)
try:
    main()
finally:
    termios.tcsetattr(0, termios.TCSADRAIN, before)
    print()
