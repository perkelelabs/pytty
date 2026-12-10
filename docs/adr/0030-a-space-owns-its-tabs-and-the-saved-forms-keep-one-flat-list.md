# A space owns its tabs, and the session file and `kukka list --json` keep one flat list of tabs

Status: accepted.

A window gets a level above its tabs: the space. In the core each space owns its tabs
(`WindowLayout { spaces, active_space, pinned }`, `Space { id, name, tabs, active }`), so
that a space can move to another window as one value. The two forms that programs outside
this build read, `session.toml` and the JSON of `kukka list`, keep one flat list of tabs
for each window and get the spaces as added keys. An older kukka that reads a nested form
of the session file reads it as "no session" and writes its own file over it.

## Decision

- The level is called "space". "Workspace" has two meanings already: the core type
  `Workspace` (all windows of the app) and the workspace of the desktop (ADR 0026).
- `SpaceId` is unique in the app, not in the window. As `TabId` and `PaneId`, it is new at
  each start: a script finds a space by its name or its number.
- The pinned pane stays in the window: it shows in each tab of each space. It becomes a tab
  only when the last tab of the last space closes.
- A space with no tabs closes. A window has one space or more.
- `Workspace::snapshot(window)` gives the tabs of the active space, as before. A frontend
  that does not show spaces needs no change. `Workspace::spaces(window)` gives all spaces.
- An index of a tab is for the tabs of the active space. The core names a tab of another
  space with a `TabPlace` (space, tab). The functions of `WindowLayout` take the two forms
  (`TabRef`).
- `session.toml`: `tabs` stays one flat list and `active_tab` stays the index of the tab on
  screen. The added keys have defaults: `spaces` (name, active tab) and `active_space` and
  `sidebar` in the window, `space` (an index of `spaces`) in each tab. `version` stays 1.
- `kukka list --json`: `tabs` of a window stays one flat list. `active` of a tab stays
  "the tab on screen", one for each window. The added fields are `spaces` in the window and
  `space` and `active_in_space` in each tab.

## Considered Options

- One list of tabs in the window, with a space id in each tab. Rejected: each space
  operation must then filter the list, and a move of a space to another window moves many
  values.
- Spaces that hold their tabs in the session file (`[[windows.spaces.tabs]]`). Rejected: an
  older kukka cannot parse a window with no `tabs` key. It then starts with no session and
  writes its own file over the file with the spaces.
- A new `version` of the session file. Rejected: an older kukka does not restore a file of
  another version, and its quit still writes its own file over it.

## Consequences

- An older kukka that reads a file with spaces opens all tabs of a window in one list and
  keeps the programs. It loses the spaces at its next save.
- A file from before this change has no `spaces` key: each window loads as one space.
- A frontend that does not show spaces restores all tabs of a window into one space
  (`Workspace::set_shows_spaces`), as an older kukka does. The tabs of a space that is not
  on screen would have no tab button there.
- A reader of `kukka list --json` that does not know spaces sees all tabs of a window and
  one active tab, as before.
- In a window with two or more spaces, `tabs[active_tab]` of the session file is the tab on
  screen, and `spaces[n].active_tab` is an index among the tabs of that space.
