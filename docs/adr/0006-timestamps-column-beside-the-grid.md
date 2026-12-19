# Timestamps are in a column beside the grid

Status: accepted.

A timestamp must never cover a character, and each line must keep its time. While a pane
shows timestamps, the core takes 10 columns from the grid of the pane and the renderer
draws the times there. The window does not grow, because a toggle in one pane would then
change the size of the other panes of the window.

## Decision

- `Session::size()` is the grid that the program has. `Session::pane_size()` is the size
  that the frontend gave. They differ while the column shows.
- A toggle of the timestamps sends a size change to the program.
- No column on the alternate screen, in a pane narrower than 20 columns and in a pane of
  tmux control mode.

## Considered Options

- Draw the time over the grid where the row has free cells: a long line has no time, and
  the time jumps between rows.
- A translucent box over the text: the text under it is hard to read.
- Make the window wider by the column (iTerm2): the other panes of the window change.
- Report a smaller view to tmux, so that tmux panes get times: tmux decides one layout
  for all its panes.

## Consequences

- A display option changes the size that the program sees. Full-screen programs draw
  again at a toggle.
- `pytty_frame::TIMESTAMP_COLUMNS` and `Frame::timestamps` are part of the contract
  between the core and the renderer.
