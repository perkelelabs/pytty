# The height and the width of the hotkey window

Status: accepted. ADR 0022 moves the height and the width to contract 3 of a new D-Bus
interface. ADR 0025 changes the defaults to 80 % both ways at each position but
`fullscreen`.

The hotkey window had one size, a percentage of the screen, so at the top of a wide screen
it was as wide as the screen. Its height and its width are now two options that each take
a share of the screen or a number of rows or columns, because a user with screens of
different sizes wants the same line length on each screen.

## Decision

- `hotkey.height` and `hotkey.width` each take one value of two kinds: a percentage text
  (`"40%"`, a share of the work area of the screen) or a whole number (rows for the height,
  columns for the width). The schema has an option kind for it (`PercentOrCount`), and each
  settings window shows a number and a unit.
- Neither dimension is ever more than the work area. A window that is smaller than the work
  area along its edge is at the centre of that edge.
- When an option is not set, its default follows `position`: 40 % high and as wide as the
  screen at the top and bottom, the reverse at the left and right, 40 % both ways in the
  centre. A config that sets neither option gives the frames of the old size of 40 %.
- The number is the size of the whole window. The timestamp column takes 10 of the columns.
  On Linux the tab bar, which shows with two tabs or more, and the config problem banner
  take rows from the terminal while they show; the window does not grow. A part of the
  window that always shows (the padding, the frame and the empty area of the top bars of
  the window, the tab strip of Windows) is added to the rows and columns.
- pytty turns rows and columns into pixels with the font of the hotkey window (the font of
  `hotkey.profile` at the window's zoom) at the scale of the target screen
  (`hotkey_frame::hotkey_lengths`). The GNOME Shell extension gets the result, a share or
  logical pixels, in contract 2 of its D-Bus interface; it needs no font.

## Considered Options

- Two keys for each dimension (`height_percent`, `height_rows`) or a unit key: more keys for
  one value, and a file can set both. Rejected for one key that takes either kind.
- A width in columns only: the user also wants a share and, at the left and right, a height
  in rows.
- One default for all positions (40 % high, 100 % wide): wrong at the left and right.
- Count the tab bar outside the rows: the window would change its size when a second tab
  opens, and a window at the bottom edge would move.
- Turn rows into pixels in the GNOME Shell extension: the extension would need the font
  metrics of pytty; the core does it once for all frontends.
- Read the old `size` as a height or width: decision of the user, less code.

## Consequences

- With timestamps on, `tput cols` in the hotkey window is the width less 10; with two tabs
  on Linux, `tput lines` is the height less the rows of the tab bar.
- A config file with `size` gives the problem of an unknown key in the banner. pytty skips
  the key and applies the rest of the file, so `height` and `width`, or their defaults,
  give the size (ADR 0004).
- An installed GNOME Shell extension of contract 1 does not place the window until the user
  selects Update and logs in again; until then GNOME places it and pytty sets its size.
- The size follows the font and the scale of the screen: a change of the zoom or of the
  profile of the hotkey window, or another screen, changes its size in pixels.
