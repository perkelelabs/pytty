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
the login of this device ([cluster.md](cluster.md)). On Linux, a connection of another user of the same
computer is refused too, because that user could write the login header himself. In the Flatpak pytty
cannot tell the other users from `tailscaled`: do not turn the page on there when others have an
account on the computer. Never put the page behind Tailscale Funnel or
another public address: the login header can be trusted only from `tailscale serve`.

List the devices that can open the page, one in each line, in `~/.config/tyttyy/devices`
([The list of devices](cluster.md#the-list-of-devices)):

```
phone
laptop
```

**Without the list nobody gets in.** When a device is refused, the log of pytty has the line to add. A
change works at once, and a device that leaves the list loses its open pages after some seconds. The
Flatpak sees the folder of a first list only after pytty starts again.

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
`~/.config/systemd/user/`. `libexec` has `tyttyy`, which keeps the programs of the terminals:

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

## Sessions of other programs

The terminals of `tyttyy spawn`, and those that a pytty on another computer opened here, get a tab with
[Show terminals opened elsewhere](user-guide.md#terminals-opened-elsewhere) or with
[shared tabs](user-guide.md#the-same-tabs-on-each-computer).

## Phone

Add the page to the home screen: it then opens without the bars of the browser.

- Swipe left or right: the next pane, which moves along with the finger. All panes of all spaces of the machine are in one row.
- The button at the top left or the title: machines, spaces and agents. It has a colour when an agent
  waits for you.
- `+`: a new agent (`agent` of `[web]`) on the machine that shows; the box with a plus: a new terminal.
- The field at the bottom sends its text and Enter. Each pane keeps its own text that is not sent.
- In terminal mode, the keys are the terminal keys: Esc, Tab, Paste, Backspace, arrows, Enter,
  Ctrl+C, Ctrl+D, Ctrl+R and Ctrl+Z. The arrows and Backspace repeat while you hold them.
- In a program with the whole screen, as vim or less, each character goes to the program at once.
- Backspace of the keyboard of the phone deletes in the terminal when the field is empty, also held.
- A tap opens a link. A long press selects a word, and then a drag selects more; Copy, Paste and
  Select All are above.
- Paste takes text, links and images; an image goes as a file. Safari shows a small "Paste" of its own
  after the tap: tap that too. A page without https gets no clipboard.

## The conversation of an agent

In a terminal with Claude Code, Codex or Antigravity the page can show the conversation as text to read, in
the place of the terminal. The agent runs on as before; the speech bubble at the top changes between the two.
A phone shows the conversation first, a computer the terminal, and the choice stays for each terminal. With
**Settings > Web Page > One view for all agents** (`one_view` in `[web]`), there is one choice for all agents in each browser.

- The conversation view has no terminal key row. It opens at the newest message, follows what is new,
  and stays where you are when you scroll up.
- Floating buttons inside the conversation jump to your previous or next message and back to the newest.
  Older messages load when you scroll up.
- Each agent response has a Copy button. When the agent is working, the status bar shows a Stop button
  and any account limit at or above 70% with its reset time (`↻ 3h31m`).
- When a message waits while the agent works, a Send Now button (or Ctrl+Enter / Cmd+Enter) presses
  the keys that the agent names on its screen to read it at once. The
  button and the message say *Sending…* from the tap until the agent takes the message, for 8 s at most.
- What the agent does is one line for each step: tap it for the command and its result.
- When the agent asks something, its answers are buttons. A screen that the page does not know shows below
  the text as it is, so that you see what you answer.
- The `/` button left of the message field has commands, such as `/clear` and `/model`. Each agent has its own list, as long
  as you like: "Edit Commands…" in the menu, or `[agent_commands]` ([config.md](config.md)). A tap sends the command at once,
  and the text in the field stays. While the agent asks something, no command is sent: its Enter would be the answer.
- A tap on a path offers to copy it or to add it to your message.
- On a computer, the composer at the bottom has an attach button and supports pasting images and files.
- The machine of the terminal needs `tyttyy` 1.5. Without it, or when it is not certain which conversation
  the terminal has, the page says so with a button to show the terminal and shows the text of the terminal,
  with its broken lines joined. For Codex, `thread-id` in its status line (`/statusline`) makes it certain.

How it works is in [read.md](read.md).

## Files and photos

The button left of the text field on the phone sends photos and files to the machine of the pane. In a desktop
browser, drop them on a pane, or paste a picture. The page then types their paths in the pane, as the
apps do for a dropped file, so an agent can read them, and shows a preview toast for attached images
that opens full-size when clicked. Nothing is sent to the program before you press Enter.

A file can have 100 MB. The files are in `web-files` in the state directory of pytty, or on another
machine in `pytty/pasted` in the state directory of the user, and are removed after 30 days.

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
an app) or in full screen in Chrome it gives them. Ctrl+Shift+V, Shift+Insert and Super+V paste.
With an agent in the pane, Ctrl+V pastes too, text or an image: the agent cannot see the clipboard of
your computer. In other panes Ctrl+V goes to the program.

## How the page loads

On a mobile network (80 ms for a round trip, 1.5 MB/s) a first visit shows a terminal after about 2 s,
and a later one after about 0.6 s. What keeps it that way:

- `apps/web/build.sh` ends with `pytty-web-bindgen pack`: the folders `client`, `fonts` and `page` get
  a hash of their contents in their name, and a browser keeps their files forever. A file of `page` names
  the others relative to itself (`../fonts/`, `import.meta.url`), and a module can `import()` another one
  later. Each file has a Brotli copy and, for a browser without HTTPS, a gzip copy.
- `index.html` asks for the renderer and `AdwaitaMono-First.ttf` (the most used characters) before any
  module runs, and names all modules that `main.js` imports. Add a new one there.
- The connection starts at the same time, so the tabs show before the renderer is there. The whole
  font comes after the first picture, and Symbols Nerd Font when a text needs it.
- `keep.js` keeps the files of the page in the browser, and `sw.js` shows them. A later visit starts
  from there, with the look and the size of the last one, and only then connects. After the first
  picture the page asks for `files.json`, the list of the files. When the server has another version,
  the page gets its files and loads itself again.
- A phone that changes its network gets no end of its connection. After 10 s of silence, or 1 s after
  something that the user did and nothing answered, `link.js` sends `ping`. Without any message in 8 s
  it shows "Connecting…" and connects again.

## Tests

`just web test` opens the page of a real pytty in a browser in Docker, as a phone and as a computer,
does what a user does, and keeps screenshots in `build/web-test/`. `just web test webkit` takes the
engine of Safari. `PYTTY_TEST_TYTTYY=<a static tyttyy>` adds other machines, one of them offline.
With that, `just web test webkit read` checks the conversations with false agents
(`apps/web/test/agents.py`).

`apps/web/test/safari/run.sh` on a Mac uses the page in the Safari of an iOS simulator, with touches,
the keyboard and the clipboard of iOS; `serve.sh` next to it starts the server on a machine with Docker.
