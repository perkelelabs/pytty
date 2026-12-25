# Web page

Each pytty can show itself as a web page: on a computer the page looks and works like the Linux app,
and on a phone it has a view for touch. The page is a part of pytty (ADR 0039, ADR 0041): it shows the
terminals, spaces, machines and settings of the pytty that serves it, at the same time as its windows.

## Turn it on

**Settings > Web Page**, or in `config.toml`:

```toml
[web]
enabled = true
port = 9090
link_ports = "9001-9008"   # for links to servers (below); optional
agent = "claude"           # the command of the New Agent button; optional
```

A change works at once. The page answers only on this computer (`127.0.0.1`), and `tailscale serve`
brings it to your other devices, with HTTPS:

```sh
tailscale serve --bg --https=443 http://127.0.0.1:9090
for port in $(seq 9001 9008); do tailscale serve --bg --https=$port http://127.0.0.1:$port; done
```

**The page is a shell on the computer.** Only one Tailscale login gets in: `owner` of `[cluster]`, or
the login of this device ([cluster.md](cluster.md)). Never put the page behind Tailscale Funnel or
another public address: the login header can be trusted only from `tailscale serve`.

When the page cannot start, for example because another program has the port, pytty says so and tries
again each 5 seconds.

## On a server

`pytty-headless` is pytty without a window, for a computer without a screen. It has the same config,
the same state directory and the same scripting commands as the apps, and shows its terminals only on
the page and to your other pyttys ([cluster.md](cluster.md)). It is a program of its own, because the
apps need the libraries of a desktop.

```sh
just web build    # -> build/headless/{bin,libexec,share} and pytty.service
just web run      # for this computer only, without a login: http://127.0.0.1:8790
```

The build is for Ubuntu 26.04 and newer systems, and needs the package `fontconfig`. Keep the folders
together, for example in `/usr/local/lib/pytty`, and copy `pytty.service` to
`~/.config/systemd/user/`:

```sh
systemctl --user enable --now pytty
loginctl enable-linger    # it runs also when you are not logged in
```

| Option | |
|---|---|
| `--port <port>` | The port of the page, in the place of `port` |
| `--page <folder>` | The files of the page, in the place of `../share/pytty/web` next to the program |
| `--anyone` | No login: for tests on this computer. Who opens the page has your shell |

Each option turns on the page. Any other command controls the pytty that runs, as `pytty` does
([scripting.md](scripting.md)): `pytty-headless list`. Do not run it and an app with one state directory
at the same time: the second one does not start.

## Several browsers and windows

Each browser has its own space, tab, focus and zoom, over the spaces and tabs that all windows and
browsers share. When a phone sleeps or loads the page again, it comes back to its pane.

A terminal has one size: that of the window or browser where you used it last. In another one it
shows smaller when it does not fit.

## Phone

Add the page to the home screen: it then opens without the bars of the browser.

- Swipe left or right: the next pane. All panes of all spaces of the machine are in one row.
- The button at the top left or the title: machines, spaces and agents. It has a colour when an agent
  waits for you.
- `+`: a new agent (`agent` of `[web]`) on the machine that shows; the box with a plus: a new terminal.
- The field at the bottom sends its text and Enter. Each pane keeps its own text that is not sent.
- With an agent, the keys are: the previous and the next message of yours, Esc, arrows, Enter,
  Ctrl+Enter, Shift+Tab, Tab, Ctrl+C, Ctrl+O and paste. With a shell, those of a shell.
- A tap opens a link. A long press selects a word, and then a drag selects more; Copy is above.

## Files and photos

The button left of the text field on the phone sends photos and files to the machine of the pane. In a desktop
browser, drop them on a pane, or paste a picture. The page then types their paths in the pane, as the
apps do for a dropped file, so an agent can read them. Nothing is sent to the program before you press
Enter.

A file can have 100 MB. The files are in `web-files` in the state directory of pytty, or on another
machine in that of `tyttyy`, and are removed after 30 days.

## Chat

The button with a speech balloon at the top shows the conversation of Claude Code,
Codex or Antigravity CLI as a chat: your messages, the answers, and the tools in rows that open. The
same button goes back to the terminal. The text field at the bottom of a phone
works as before. On a computer the chat has its own: Enter sends, Shift+Enter makes a new line and
Escape stops the agent. The plus button, a pasted picture and a file that you drop on the chat go with
the next message, as paths.

While the agent works, the chat shows its own words for that (`Transmuting…`) from its screen. A
message that the agent has not read yet has the mark "Queued": Claude Code writes in its file what
waits, and for the other agents these are the messages that you sent from the chat.

Above the text field are the limits of the account (5 hours, 7 days) and the time until they reset.
Those of Codex are in its file. Claude Code and Antigravity CLI have them only on the screen, when
their status line shows them as `5h 12% ↻3h31m` or `5h 12% resets in 3h31m`. In a terminal that is
too narrow for that, the chat has the last ones that it saw since the page was opened, or none.

pytty reads the conversation from the file that the agent writes, so nothing in the agent
changes. A long conversation starts at its last part. A question of the agent, such as one about a
permission, is only on its screen: the chat then shows a button to the terminal. Other agents have
no chat. An agent on another machine has one when the `tyttyy` there is version 1.3 or newer.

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

## Links to servers on a machine

An agent often prints a link to a server that it started, such as `http://127.0.0.1:8094/`. On another
computer or a phone that address is the wrong machine. With `link_ports`, the page opens
`https://<name>:9001/` instead, and pytty passes everything on that port to port 8094 of the machine of
the pane, also WebSockets, for you only. The last 8 addresses (of `9001-9008`) work at the same
time; a new one takes the port that was not used for the longest time.

## Keys that a browser keeps

A browser does not give a page Ctrl+T, Ctrl+N and Ctrl+W. In a window of its own (install the page as
an app) or in full screen in Chrome it gives them. Ctrl+Shift+V, Shift+Insert and Super+V paste, and
in an agent also Ctrl+V.

## Tests

`just web test` opens the page of a real pytty in a browser in Docker, as a phone and as a computer,
does what a user does, and keeps screenshots in `build/web-test/`. `just web test webkit` takes the
engine of Safari. `PYTTY_TEST_TYTTYY=<a static tyttyy>` adds other machines, one of them offline.
