# The hotkey window is 80 % of the screen by default

Status: accepted. Changes ADR 0001 for the defaults of the height and the width.

ADR 0001 gave the hotkey window a default size that followed `position`: a band of 40 %
along the top or bottom edge, the reverse at the left and right, 40 % both ways in the
centre. When `[hotkey]` sets neither `height` nor `width`, the window is now 80 % of the
work area in both directions at each position, and `fullscreen` still fills the screen.
Decision of the user (2026-12-07).

## Consequences

- At the top and bottom the window is not as wide as the screen: it is at the centre of
  its edge. At the left and right it is at the centre of its edge too.
- ADR 0001 rejected "one default for all positions (40 % high, 100 % wide)" because that
  band is wrong at the left and right. A size of 80 % both ways is not a band, so one
  default fits each edge.
- On GNOME the window opens on the screen with the pointer, with the size for the target
  screen. On a smaller screen that size can cover more than 80 % of the work area, and
  Mutter maximizes the window. The GNOME Shell extension (version 4) undoes the maximize
  and gives the window its frame, as it does for the terminal windows (ADR 0022); the
  window stays invisible until then, with no open animation. The extension of version 3
  does not do this: the user selects Update in the preferences and logs in again.
- A config that sets neither option gets a larger window after the update. For the old
  band, set `height = "40%"` and `width = "100%"` (at the left and right the reverse).
