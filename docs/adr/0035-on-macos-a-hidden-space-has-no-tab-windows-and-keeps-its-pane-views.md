# On macOS a hidden space has no tab windows and keeps its pane views

Status: accepted.

On macOS each tab is an `NSWindow` in a native tab group, so a space change could swap two
sets of windows. Instead, a space that does not show has no tab windows: at a space change
the tab windows of the space that hid take the tabs of the space that shows (the window on
screen always), and the pane views (`TerminalView`, its Metal surface) of all spaces stay
in `TerminalWindows`. With as many tabs as before, the native tab bar does not change at
all.

## Decision

- `WindowGroup` reads all spaces (`kukka_app_spaces`) at each layout and when
  `kukka_app_agent_panes_revision` changes; `hiddenPanes` are the panes of the spaces that
  do not show. `collectGarbage` keeps their views, and closes only the tab windows that no
  snapshot shows.
- At a space change, the free tab windows of the window (their tab is in no snapshot), in
  native order, take the tabs of the new space that have no window
  (`adoptTabWindows` in `KukkaModel`). The selected window is always one of them. A tab
  with no window left gets a new one; the windows that are left over close.
- A tab of a hidden space that never showed (a restore, `kukka new-tab --space`, tmux) gets
  its window and its views when its space shows.
- A question about a pane of a hidden space (close, clipboard, download, a program that did
  not start) goes to the window on screen (`questionWindow(for:)`) and names the place of
  the pane (`kukka_app_pane_place`).

## Considered Options

- Take the tab windows of the old space out of the tab group and keep them hidden: a
  hidden `NSWindow` can come back as a removed tab of a full-screen group, Merge All
  Windows takes it, a sheet can open on a window that does not show, both sets of tabs are
  in the bar during the change (with one tab in each space the bar shows and hides, and the
  panes get two resizes), and the key window changes, which reports a focus change to the
  core.
- New views at each change: on Linux (debug build) this gave 2 blank frames and 34 to 38 ms
  until all panes drew; kept views gave no blank frame and 11 to 16 ms.

## Consequences

- A tab window is a host, not the tab: its `tabID` changes at a space change, as it does in
  the hotkey panel. Code that keeps a tab window must look it up by tab id after a layout.
- The pane view of a hidden pane is in no window: a question about it, a find bar or a
  menu at it needs the window of its space.
- A pane of a hidden space keeps the size it had until its space shows; its program then
  gets one resize. A tab that never showed (a restore, `kukka new-tab --space`) runs at the
  core's default size until then. On Linux, where the views of all spaces are in the window,
  all spaces resize with the window.
