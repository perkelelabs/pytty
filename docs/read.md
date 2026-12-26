# The conversation of an agent

A frontend can show what a coding agent says as text to read, next to its terminal. The parts:

| Part | Does |
|---|---|
| `tyttyy` 1.5 | Finds the log of the agent in a session, on the machine of the session, and reads it |
| `crates/pytty-read` | Makes messages for the page from the log and from the screen of the terminal |
| `apps/web/page/read.js`, `read.css`, `markdown.js` | Draws them |
| `apps/web/page/reading.js` | Decides in the web page which panes show it |
| `apps/web/page/read.html` | The same view alone, for the web view of an app |

## The log

`tyttyy` starts from the process in the foreground of the session. Claude Code has a file with its process id
that names the conversation, also after `/clear` and `/resume`. Antigravity keeps a lock file open with the id
of the conversation. Codex has neither: a `resume <id>` in its arguments, the `thread-id` in its status line or
the only new log for its directory tell it. For the last one pytty also looks whether the last messages of the
log are on the screen. When it is not certain, the view shows the text of the terminal and says so.

The end of the log comes first, at least 60 items when there are so many. A log that shrinks, is written again
or gives way to another file starts the view again.

## `pytty-read`

`Reader::open(pane, agent, source, send)` follows the log until the reader is dropped, and gives each message to
`send`, on its own threads. `Session` is the `Source` for a session of `tyttyy`. The frontend calls:

- `screen(text, all, columns, blocked)` after each change of the terminal. `all` is the text with the
  scrollback, only needed while `wants_text()`. The answer can be a key for the terminal.
- `older()` when the page asks for older messages.
- `answer(texts, to)` for a button. The mark of the terminal moves one step for each `screen` call, and Enter
  goes out only when the mark is on the answer and the question is still the same.

Messages to the page, each with `pane`:

| `t` | Has |
|---|---|
| `read` | `state` (`log`, `empty`, `unknown`, `old`, `none`, `offline`), `fresh` (all that was there goes), `items`, `more` |
| `read_older` | `items`, `more`, `failed` |
| `read_status` | `work`, `limits`, `question`, `tail` (the last rows, when nothing else explains the screen), `waits` |
| `read_text` | The text of the terminal, for the states without a log |

From the page: `read` (`open`), `read_screen`, `read_older`, `read_answer` (`choices`, `to`), `read_send_now`.

## In an app

`read.html` calls the handler `read` of the web view (`webkit.messageHandlers.read`) with JSON text: `ready`,
`read_screen`, `read_older`, `read_answer`, `read_send_now`, `open_link`, `open_path`, `copy`, `terminal` (show the terminal),
`write` (give the field for a message the focus) and `stop` (interrupt the running agent). The app calls `pyttyRead.open(name, locale)` and `pyttyRead.textSize(percent)`, then
`pyttyRead.message(message)` and `pyttyRead.sent(text)` for a message of its own field.

What an agent writes becomes text nodes and elements that `markdown.js` makes, never HTML, and only `http` and
`https` addresses become links.

The C API has the reader for an app: `pytty_app_read_open` with a callback for the messages, `pytty_app_read_screen` after
each change of the terminal, `pytty_app_read_message` for `read_screen`, `read_older` and `read_answer` of the page, and
`pytty_app_read_close`. `pytty_app_read_agent` has the name of the agent of a pane, and `pytty_app_pane_session` a key to
remember the choice of the user. A message of the app goes out with `pytty_app_send_composer`. [The iPhone app](ios.md)
uses it.
