# The core has no async runtime

Status: accepted.

Each frontend has its own event loop (AppKit, Win32, GLib), and Swift reaches the core
only through a C ABI, which cannot carry futures. The core API is synchronous. Each
session does its PTY I/O on its own blocking threads (reader, writer, waiter), and the
core calls the `wakeup` callback of the frontend when there is something to draw. A
blocked `read` wakes directly into the parser, a flood in one pane cannot delay another
pane, and there is no fourth event loop to connect to the three native ones.

## Considered Options

- tokio, async-std or smol in the core: the futures stop at the C ABI, so the frontends
  get callbacks anyway. PTY bytes go through a shared poll and a task queue, so a
  flood in one pane can delay the others. On Windows the ConPTY pipes are synchronous
  pipes: a reactor needs named pipes with overlapped I/O. The runtime also goes into
  the static host agent and the xcframework.
- An own reactor (epoll, kqueue, IOCP) with one I/O thread: three backends to write and
  test, for a saving of two threads for each pane. A blocked thread costs a stack
  reservation and no processor time.
- Alacritty, WezTerm, Ghostty and Windows Terminal each read the PTY on a thread of the
  terminal, not on a shared runtime.

## Consequences

- A session has three threads, and more only while output floods in or a search runs.
  50 panes are about 150 threads.
- No core function is `async`. A frontend can use the futures of its platform (GLib,
  Swift concurrency) around the core, not inside it.
- A new core feature that waits (a timer, a socket) gets a thread or uses a thread that
  exists. It does not get an executor.
