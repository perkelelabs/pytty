# The find panel is an overlay of the pane that it searches

Status: accepted.

The find field was a bar above the terminal, so each open and close changed the height of
the grid: the program got a size change and full-screen programs drew again. The find
panel is a small panel over the top right corner of the pane that it searches and never
changes the size of the terminal grid; the core scrolls the selected match clear of the
panel, and the panel becomes translucent where the scrollback cannot move the match.

## Decision

- The panel is a child of the container of the pane, not a bar of the window. It has a
  fixed width, never more than the pane less a margin. In a narrow pane it drops controls.
- It covers the top right corner of the pane, also the timestamp column. It does not move
  to the left of the column.
- The frontend gives the session the area that the panel covers, in device pixels
  (`Session::set_search_cover`). Find next and previous scroll a match that has a cell
  under the panel to the first row below the panel where the scrollback permits.
  `Session::search_match_covered` tells the frontend to make the panel translucent where
  it does not.

## Considered Options

- A bar above the terminal (the old design): it hides nothing, but each open and close
  resizes the grid, sends a size change to the program and reflows the primary screen.
- A bar that keeps its space while it is closed: no resize, but the terminal loses that
  space all the time.
- One panel at the top right corner of the window: with splits it covers a pane that it
  does not search.
- The rule in each frontend: the frontends would differ, and the core has the grid
  geometry and the viewport.

## Consequences

- The panel hides the top right cells of its pane (about three rows). On a first screen
  without scrollback, and on the alternate screen, a selected match there stays under the
  translucent panel.
- A new control in the panel must fit the narrow layouts. Do not make the panel a bar
  again to get space for it.
- macOS does not give the area of the panel to the session yet, and the C ABI has no
  function for it. The find bar of macOS is over the top right corner of the pane and does
  not change the grid size, but a selected match can stay under it.
