# The web version runs the core on the server and the renderer in the browser

Status: accepted. ADR 0040 adds an app for iOS, for a Linux on the phone itself. ADR 0041 makes the web version a part of pytty.

The terminals of a computer must be usable from a phone and from any browser, and look and behave as
in the native apps. So `pytty-web` is a frontend with the whole core on the computer of the terminals.
It sends the same `Frame` that the native apps draw, and the browser draws it with `pytty-render` and
`pytty-text` as WebAssembly.

## Decision

- One server has one window. All browsers show it, and the one that the user used last gives the size.
- A message has the rows that changed since the frame that the browser has. The browser confirms each
  drawn frame, and the server has at most three on the way: a slow connection skips frames and never
  falls behind.
- What is around the panes (tabs, sidebar, menus, settings) is plain JavaScript without a framework or
  a build step. The page has the look of the Linux app.
- The server has no login of its own. It listens on 127.0.0.1, and `tailscale serve` in front of it
  says who asks (`--owner`). Each WebSocket must come from the page itself.
- A phone shows one pane at a time. The panes of all spaces of the machine are in one row for swipes.

## Considered Options

- A terminal emulator in the page (xterm.js) and only bytes from the server. Rejected: a second
  terminal with its own faults, and tabs, links, search, agents and settings a second time.
- Pictures or video of a native app. Rejected: blurred text, much traffic and no touch interface.
- The core as WebAssembly too. Rejected: libghostty-vt, the threads and the PTYs belong to the
  computer, and the state would be in each browser.
- An app for iOS. Rejected: the page on the home screen does the same without a store. Links to
  `127.0.0.1` go through the server ([web.md](../web.md#links-to-servers-on-the-computer)).

## Consequences

- `pytty-frame`, `pytty-text` and `pytty-render` must build for `wasm32-unknown-unknown`: no threads
  and no file access there.
- The server and the page are always from one build, so their messages have no version.
