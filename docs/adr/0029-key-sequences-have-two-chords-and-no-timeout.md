# Key sequences have two chords and no timeout

Status: accepted.

A shortcut in `[keybindings]` can be a key sequence of two chords, `"ctrl+g t"`, or a
sequence of the prefix key, `"prefix+t"`, as in tmux and herdr. The core keeps the state
of a sequence that waits for its second key, so the three frontends behave the same. The
wait has no time limit, and a chord that starts a sequence is never a shortcut alone.

## Decision

- A sequence has exactly two chords. `prefix` is a symbol for the chord of `[keys] prefix`:
  a change of the prefix moves all the sequences of the prefix. With no prefix (empty),
  these sequences are off.
- A chord that starts a sequence is not a shortcut at the same time. A default shortcut on
  it gives way to the sequence with no report. An entry of the config file on it wins: the
  sequences that start with it are off, and the config problem names them (ADR 0004). An
  entry on the prefix chord turns the prefix off; its problem has the fix "Turn the Prefix
  Off", which writes `prefix = ""`.
- `Workspace::key` keeps the waiting sequence. While it waits:
  - The press and the repeat of a modifier key do not end the wait, and do not go to the
    program. So `prefix+shift+n` works. The release of a key that went down before the
    wait goes to the program, so the program gets each press and release in pairs.
  - A repeat never completes a sequence, so a held prefix is not `prefix+prefix`.
  - Esc (with any modifier) ends the wait and does nothing. Escape is never the second
    key of a sequence: the config reports such an entry as a problem.
  - The second press completes the sequence or, with no action for it, ends the wait and
    does nothing. The repeats and the release of the two keys do not go to the program.
    An action that repeats (`Action::repeats`) runs again on each repeat, until the
    release or the press of another key.
  - Text with no key (an input method commit) ends the wait and goes to the program.
  - A mouse press, a paste, a change of the focused pane, a window that loses the focus, a
    config reload and an action from another path (menu, palette, IPC) end the wait.
- `send_prefix` types the key of the last press of the prefix in the program, for a
  program that has its own use of that key.

## Considered Options

- A timeout, as in tmux `escape-time` or Vim `timeoutlen`. Rejected: the user cannot see
  the remaining time, and a slow press then goes to the program as a different key. Esc
  ends the wait, and each frontend must show that a sequence waits.
- A chord that is a shortcut and also starts a sequence (the shortcut runs after a
  timeout). Rejected: it needs the timeout, and the shortcut becomes slow.
- Sequences of any length. Rejected: two chords cover the prefix tables of tmux and herdr,
  and each more chord makes the conflict rules and the settings editors more difficult.
- The wait in each frontend. Rejected: three copies of the rules above, and an input
  method on each platform that must not see the second key.

## Consequences

- A frontend sends each key press to `Workspace::key` before its input method while
  `Workspace::prefix_pending` is true (`Workspace::key_is_bound` includes it), and calls
  `Workspace::end_key_sequence` before it sends committed text past `Workspace::key`.
- The `KeyChord` APIs stay as they were. Sequences have their own items next to them
  (`KeySequence`, `ShortcutInfo::sequences`, `Workspace::add_sequence`,
  `Workspace::chord_use`). A native menu shows only chords.
