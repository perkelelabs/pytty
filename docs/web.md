# Web version

`pytty-web` is pytty in a browser. It runs on the computer that has the terminals and shows them on
a desktop, where it looks and works like the Linux app, and on a phone, where it has a view for touch.
ADR 0039 has the reasons for the design. The computer has Linux or macOS; the browser can be anywhere.

## Build and run

```sh
just web build    # -> build/web/bin/pytty-web and build/web/share/pytty-web (the page)
just web run      # for this computer only: http://127.0.0.1:8790
```

| Option | |
|---|---|
| `--owner <login>` | Only this Tailscale login gets in. The page needs `tailscale serve` in front of it |
| `--anyone` | No login: for tests on this computer. Who opens the page has your shell |
| `--port <port>` | Default 8790, always on 127.0.0.1 |
| `--agent <command>` | The command of the New Agent button. It runs on the machine that shows, which must have it. A shell stays in the tab when it ends |
| `--links <first>-<last>` | Ports for links to servers on the computer (below) |
| `--page <folder>` | The page, default `../share/pytty-web` next to the program |

On the tailnet:

```sh
pytty-web --owner you@example.com --agent claude --links 9001-9008
tailscale serve --bg --https=443 http://127.0.0.1:8790
for port in $(seq 9001 9008); do tailscale serve --bg --https=$port http://127.0.0.1:$port; done
```

**The page is a shell on the computer.** Never put it behind Tailscale Funnel or another public
address: the login header can be trusted only from `tailscale serve`.

The settings, spaces and tabs are those of pytty on that computer (`config.toml` and the state
directory). Do not run the Linux app and `pytty-web` with one state directory at the same time.

## Sessions of other programs

While a browser is connected, each running `tyttyy` session of the computer gets a tab: those that a
pytty on another computer opened there (`[[hosts]]`), and those of `tyttyy spawn`. The tab is in the
space with the name of its directory. A session has one size: that of the program that the user used
last. When the last browser goes, the sessions of others get back the size that they had.

For the other direction, a tab in pytty for each terminal that starts here, turn on
[Show terminals opened elsewhere](user-guide.md#terminals-opened-elsewhere) there.

## Phone

Add the page to the home screen: it then opens without the bars of the browser.

- Swipe left or right: the next pane. All panes of all spaces of the machine are in one row.
- The button at the top left or the title: machines, spaces and agents. It has a colour when an agent
  waits for you.
- `+`: a new agent (`--agent`); the box with a plus: a new terminal.
- The field at the bottom sends its text and Enter. Each pane keeps its own text that is not sent.
- With an agent, the keys are: the previous and the next message of yours, Esc, arrows, Enter,
  Ctrl+Enter, Shift+Tab, Tab, Ctrl+C, Ctrl+O and paste. With a shell, those of a shell.
- A tap opens a link. A long press selects a word, and then a drag selects more; Copy is above.

## Files and photos

The button left of the text field on the phone sends photos and files to the computer. In a desktop
browser, drop them on a pane, or paste a picture. The page then types their paths in the pane, as the
apps do for a dropped file, so an agent can read them, and shows a picture for a moment. Nothing is sent to the program before you press
Enter.

A file can have 100 MB. The files are in `web-files` in the state directory, and pytty removes each
after 30 days. This works only for panes of the computer that `pytty-web` runs on, not for those of
another machine.

## Chat

The button with a speech balloon at the top shows the conversation of Claude Code,
Codex or Antigravity CLI as a chat: your messages, the answers, and the tools in rows that open. The
same button goes back to the terminal. The text field at the bottom of a phone
works as before. On a computer the chat has its own: Enter sends, Shift+Enter makes a new line and
Escape stops the agent. The plus button, a pasted picture and a file that you drop on the chat go with
the next message, as paths. A picture shows small above the text field, and a click shows it large.

While the agent works, the chat shows its own words for that (`Transmuting…`) from its screen. A
message that the agent has not read yet has the mark "Queued": Claude Code writes in its file what
waits, and for the other agents these are the messages that you sent from the chat.

"Send Now" below such a message, or Ctrl+Enter (Cmd+Enter) in the text field, makes the agent read it
at once. `pytty-web` presses the keys that the agent names on its screen for that: Ctrl+Enter or
Ctrl+X Ctrl+S in Claude Code, Alt+M in Antigravity CLI, Escape in Codex. Codex often reads a message
without them.

Above the text field are the limits of the account (5 hours, 7 days) and the time until they reset.
Those of Codex are in its file. Claude Code and Antigravity CLI have them only on the screen, when
their status line shows them as `5h 12% ↻3h31m` or `5h 12% resets in 3h31m`. In a terminal that is
too narrow for that, the chat has the last ones that it saw since the page was opened, or none.

`pytty-web` reads the conversation from the file that the agent writes, so nothing in the agent
changes. A long conversation starts at its last part. A question of the agent, such as one about a
permission, is only on its screen: the chat then shows a button to the terminal. Other agents, and
agents on another machine, have no chat.

| Agent | Files | How the chat finds the conversation of a pane |
|---|---|---|
| Claude Code | `~/.claude`, or `CLAUDE_CONFIG_DIR` | The file of the session with the PID of the program |
| Codex | `~/.codex`, or `CODEX_HOME` | The id in the status line of Codex |
| Antigravity CLI | `~/.gemini/antigravity-cli` | The lock file that the program has open (Linux and macOS) |

**Codex needs a setting**: add `thread-id` to its status line, with `/statusline` or in
`~/.codex/config.toml`. One process writes the conversations of all its windows, so nothing else tells
which of them a pane shows.

```toml
[tui]
status_line = ["thread-id", "model-with-reasoning", "current-dir"]
```

## Your own messages

`scroll_to_prompt:-1` and `:1` (Ctrl+Shift+Z and Ctrl+Shift+X, or the blue keys on the phone) go to
your previous and next message in the conversation of an agent. All frontends have this
([core-api.md](core-api.md)).

## Links to servers on the computer

An agent often prints a link to a server that it started, such as `http://127.0.0.1:8094/`. On another
computer or a phone that address is the wrong machine. With `--links`, the page opens
`https://<name>:9001/` instead, and the server passes everything on that port to port 8094 of the
computer, also WebSockets, for the owner only. The last 8 addresses (of `9001-9008`) work at the same
time; a new one takes the port that was not used for the longest time.

## Keys that a browser keeps

A browser does not give a page Ctrl+T, Ctrl+N and Ctrl+W. In a window of its own (install the page as
an app) or in full screen in Chrome it gives them. Ctrl+Shift+V, Shift+Insert and Super+V paste, and
in an agent also Ctrl+V.
