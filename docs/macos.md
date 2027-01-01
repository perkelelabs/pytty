# macOS frontend

Swift 6 (strict concurrency, default `MainActor` isolation) + AppKit, macOS 14+. Lives in
`apps/macos`, a SwiftPM package that links the Rust core (`crates/pytty-ffi`) as
`PyTTYCore.xcframework`; `scripts/bundle.sh` builds both and assembles `PyTTY.app`.
Build commands are in [building.md](building.md#macos-app).

## Layout

```
apps/macos/
  Package.swift
  Sources/PyTTYModel/     pure Swift, unit tested: the core's layout snapshot as Swift types
                          (PaneNode tree decoded from the flat pre-order array), PaneSide
                          (where a dragged pane drops), Sidebar (the tab windows a space
                          change keeps, the width of the sidebar)
  Sources/PyTTY/
    Core/                 Core: Swift wrapper over pytty.h (notify, events, snapshots, actions)
    App/                  AppDelegate, MainMenu, SecureInput, DebugAutomation
    Window/               TerminalWindows (core events -> AppKit), WindowGroup (one core
                          window), TabWindowController (one core tab = one NSWindow),
                          PaneContainerView + PaneSplitView, PaneView (a pane's terminal
                          under its title bar), CommandPaletteController (also the activity
                          list), InsertPathController (the list at the cursor)
    Terminal/             TerminalView (+Keyboard, +Mouse, +Pasteboard)
    Hotkey/               GlobalHotKey (Carbon), HotkeyWindowController
  Tests/PyTTYModelTests/  swift-testing
  Resources/              Info.plist template, entitlements, AppIcon.icns (generated once)
  scripts/                build-core.sh, bundle.sh, make-icon.swift; GUI runs: vm.sh (the
                          Tart VM, with vm-display.swift, vm-clear-notifications.applescript,
                          host-gui-guard.sh), smoke.sh, checks.sh (Settings driver ui-ax.swift),
                          bench.sh, latency.sh
crates/pytty-ffi/         the C ABI (src/), cbindgen.toml, include/pytty.h + module.modulemap
```

## Launch

`main.swift` creates the `AppDelegate` before `NSApplication.shared`, which alone takes 40 to
75 ms. Its `init` creates the core (config), the scripting socket and the shells of the first
windows (restored session or a new window); none of that touches AppKit, the window server or
the GPU, and the core's events wait in the core until `applicationDidFinishLaunching`
(`TerminalWindows.start`), so no window exists before the activation policy is set. Once
AppKit is set up, `pytty_app_warm_up` starts the GPU device, its pipelines and the configured
font at the main screen's scale on background threads (never earlier: no Metal or
CoreGraphics work races NSApplication's own setup). When the windows appear the renderer has
nothing left to set up and the shell has had that time to start (docs/performance.md,
Launch).

## The core owns behaviour

pytty-core owns windows, tabs, the split tree, focus, zoom, every action, keybindings and
config. The Swift side mirrors it and does platform work only:

- **Events drive the UI.** The core's notify callback (any thread) hops to the main queue.
  `Notify::Workspace` polls `pytty_app_poll_events`; a pane notification marks that pane's
  view for redraw and the poll happens after drawing (session events ride on pane
  notifications). `TerminalWindows` handles each event: `WINDOW_OPENED` creates a
  `WindowGroup`, `LAYOUT_CHANGED` / `TITLE_CHANGED` re-read `pytty_app_snapshot` and apply
  it, `COPY_TO_CLIPBOARD`, `PASTE_REQUESTED`, `FONT_SIZE_CHANGED`, `TOGGLE_FULLSCREEN`,
  `OPEN_CONFIG`, `QUIT` do the platform side.
- **Windows and tabs.** One core window = one native tab group; one core tab = one NSWindow
  (`TabWindowController`). `WindowGroup.apply` reconciles the snapshot: creates tab windows,
  keeps the native tab order equal to the core's (`addTabbedWindow` after the predecessor,
  or before the next tab for a new first tab; `removeWindow` to move), selects the active
  tab, rebuilds the split view and moves focus to the core's focused pane. A closed tab's
  window is still in the native bar while the snapshot is applied, so the order check
  skips windows of tabs no core window shows (otherwise the remaining tabs would be pulled
  out of the bar and re-added: a visible flash; smoke runs log such moves as `retab`/`untab`
  for `notifications:`). Tab windows and pane views live in `TerminalWindows` by core id,
  because tabs move between windows; after each event batch anything no core window shows
  any more is freed (windows first, then pane views, so a closing tab never shows empty). A new window is sized from `pytty_app_initial_grid` (configured
  columns x rows times cell size plus padding) before any renderer exists.
- **Native gestures go back as core calls**: clicking a tab selects it, the tab close button
  and red button perform `close_tab`, the "+" button performs `new_tab`, key/resign forwards
  window focus (focus reports, hollow cursor). Tab drags, "Move Tab to New Window" and
  "Merge All Windows" change the native tab bars behind our back: KVO on every
  `NSWindowTabGroup.windows` (plus window-became-key) schedules a reconcile pass that finds
  the first difference (a tab alone in a new bar, a tab in another window's bar, a reordered
  bar) and calls `pytty_app_move_tab`; the resulting layout change brings everything in line.
- **Splits.** `PaneContainerView` builds nested `PaneSplitView`s from the tab's tree and
  reuses the terminal views; a ratio-only change relayouts without rebuilding. While zoomed
  on a native tab, `ZoomedTabView` lays out the zoom root (a single pane or a split group,
  `ZoomRoot`) normally with draggable dividers inside it, alongside thin collapsed sibling
  strips (`PaneNode.zoomedLayout`) separated by non-draggable hairlines; tmux tabs keep
  tmux's own zoomed cell grid. Divider drags call `pytty_app_set_split_ratio`.
- **Pinned pane** (`pin_pane`, "Show Pane in All Tabs" in the View and pane context menus).
  The FFI snapshot lists the pinned leaves in visual order. `TabLayout.visible(pinned:)`
  identifies their subtree on one side of each tab's outer split. Each native tab window
  reserves a slot at that edge, including while a tab pane is zoomed. `WindowGroup` hosts
  one shared `PaneContainerView` in the selected slot. Splitting a pinned pane adds a live
  terminal and a draggable divider inside that container. Clicking a native tab moves the
  entire container before AppKit reports the new selection to the core. Pane status and
  dimming use the selected tab for every pinned member.
- **Spaces** (ADR 0030, ADR 0035). The snapshot has the tabs of the space on screen;
  `WindowGroup.refreshSpaces` reads all spaces of the window (`pytty_app_spaces`) at each
  layout and when `pytty_app_agent_panes_revision` changes after a batch of events (it
  includes `pytty_app_spaces_revision`). A space that does not show has no tab windows, and
  its pane views stay (`hiddenPanes`, from `pytty_app_panes_of_space`): `collectGarbage`
  keeps them and closes only the tab windows that no snapshot shows. At a space change the
  free tab windows (their tab is in no snapshot and, by `pytty_app_window_of` of one of its
  panes, in no other core window: Merge All Windows takes a tab to another window before
  that window's snapshot comes), in native order, take the tabs of the
  new space that have no window (`adoptTabWindows` in `PyTTYModel`; smoke runs log `tab
  window of <old> to tab <new>`), and the window on screen is always one of them. With as
  many tabs as before the native tab bar does not change: no tab is added or removed, the
  key window stays, and the reconcile pass finds nothing to move. A tab with no window left
  gets a new one after its predecessor; the windows that are left over close, and a sheet
  on one of them gets its "no" first (`closeFromCore`), so a program does not wait for an
  answer that cannot come. When no tab window is free (the only tab of the space on screen
  went to another window by a tab drag or Merge All Windows, and its space closed), the
  window's new tab window goes behind the window that has the keyboard, which keeps it.
  Ordering in a new tab window (or adding/selecting tabs of a non-full-screen window)
  temporarily clears `tabbingMode` (`.disallowed`) and `.fullScreenPrimary` so AppKit neither
  auto-tabs it into a full-screen key window nor promotes it to full screen; `setFullScreen`
  likewise ignores a tab entering full screen while joining another window's full-screen tab
  group.
  A pane of a hidden space keeps its size until its space shows.
  A tab of a
  hidden space that never showed (a restore, `pytty new-tab --space`, tmux) gets its window
  and views when its space shows. The views that come back draw again (`redraw`), because
  what changed while they were hidden never reached the screen. A question about a pane
  of a hidden space (close, OSC 52 read, download, a program that did not start) is a
  sheet on the window on screen (`TerminalWindows.questionWindow(for:)`), and the OSC 52
  question and the Save panel name the place of the pane (`pytty_app_pane_place`, "Tab 1
  of logs"); a notification of such a pane has the place as its title. The bell, the
  progress and the status work by pane id; a tab gets the indicator of now when its space
  shows, and the Dock progress counts all panes (a smoke run logs `dock progress <panes>`
  when the number changes).
- **Sidebar** (`SidebarView.swift`, `SidebarLook.swift`, ADR 0030). One `SidebarView` for
  each `WindowGroup`: the list of its spaces under the bold lowercase heading `spaces`, which
  has a `+` at its right (tooltip and accessibility label `"New Space"`, performs `new_space`),
  and the agents list under `agents`, each in its own `NSScrollView` with its heading fixed above
  it and a 1 pt draggable horizontal divider between them, at the left edge of the tab window
  on screen. Each tab window has the slot (`TabRootView`: a plain `NSView` filled with
  `pytty_app_sidebar_look`'s `background` at `pytty_app_window_opacity`, over the window's
  blur view when translucent, below the tab bar and also in full screen), so a tab change
  does not resize the panes; the tab on screen hosts the view, as it hosts the pinned pane
  (`hostShared`, also at a click on a native tab). The sidebar font comes from
  `pytty_app_sidebar_font_family` at `font_size` points (defaulting to SF Mono, then Menlo,
  never the non-monospace system font; window zoom does not change it). Any `[font] files`
  (`pytty_app_sidebar_font_files`) are registered for the process with
  `CTFontManagerRegisterFontsForURL(..., .process, nil)`; unlike Pango on Linux, CoreText
  resolves a newly registered family immediately at `CONFIG_RELOADED` without a restart. The
  look is reloaded at `CONFIG_RELOADED` and after `pytty_app_set_appearance`. It shows while
  `pytty_app_sidebar_shown` is true (navigation mode, the override of Show Sidebar, `[sidebar] show = "always"`, or two
  spaces or more), read at each layout, at `SIDEBAR_NAVIGATION` and when
  `pytty_app_agent_panes_revision` changes; not in the hotkey panel, which has one space.
  Rows (`SidebarListRow`) are compact (0 pt vertical padding, 6 pt left/right, square
  corners): each space row has a two-cell state symbol (`pytty_program_state_symbol`,
  coloured from `SidebarLook`, kept out of the accessibility tree), a two-cell `dim` number
  1 to 9 (none after the ninth space), the favicon of its project and the name. The names
  start in one column when one of the spaces has a favicon. An SVG favicon does not show: the
  repository gives its content, and `SidebarIcons.swift` reads only the paths of the agent
  icons of the core. The row of an agent has the icon of its program after the state symbol, a
  template image in the colour of `pytty_app_sidebar_agent_icon_color`. The icons are not in the
  accessibility tree. The space on screen uses `selected` as
  its background and `selected_foreground` for its text and number. A row is set only when
  its data changed. Rows never take the keyboard: VoiceOver reads each as a button, "Space 2,
  logs, Working" (no state part without a state, without the symbol), and its press is a
  click. A click ends navigation mode (`pytty_app_end_sidebar_navigation`) and selects the
  space (`pytty_app_select_space`). The right-click menu of a row has Rename Space…, Move Tab
  Here (dimmed when `pytty_app_move_tab_to_space_unavailable` gives a reason: the current
  space or a tmux tab), Move Up, Move Down (dimmed when `pytty_app_move_space_unavailable`
  gives a reason: the first and the last row) and Close Space; Rename and Close perform
  `rename_space` and `close_space` on `pytty_app_space_pane`. A drag of a row (4 pt or more)
  onto another visible space row moves the space to the place of that row
  (`pytty_app_move_space_to`); only rows in the visible part of the spaces scroll view are
  hit-tested (dragging over the `agents` heading never hits a scrolled-out space row), and a
  release beside the rows changes nothing. A native tab dragged from a tab bar onto a visible
  space row (same window or another window) highlights the row when
  `pytty_app_move_tab_to_space_unavailable` allows it and moves the tab there on drop
  (`pytty_app_move_tab_to_space`). A drag of an agent row does the same with the tab of the row:
  a picture of the row follows the pointer and the row dims. The space at the pointer gets
  the accent colour when it takes the tab. The spaces that do not take it dim, and over them the
  pointer is the not-allowed one.
- **Agents list** (ADR 0031): the rows of `pytty_app_agents_list` for the window (or `no
  agents` in `dim`), with a flat borderless sort button (`grouped` or `priority`,
  `pytty_agents_sort_label(pytty_app_agents_sort)`) at the right of the `agents` heading that
  performs `toggle_agents_sort` (truncated with an ellipsis in a narrow sidebar; fixed
  accessibility name `"Order of agents"`, value set to the order label, tooltip `"Order of
  agents: <label>"`). In the grouped order, heading rows (`PYTTY_AGENT_ROW_KIND_HEADING`)
  show their title in `dim` starting at the left edge with no symbol column and no tooltip; a
  click ends navigation mode and activates `pytty_app_space_pane` (the `Pinned` heading does
  nothing). An agent row (`PYTTY_AGENT_ROW_KIND_AGENT`) has the two-cell state symbol (`×`,
  `!`, `✓`, `●`, `○`, `·`) aligned to the top of the first line, a tooltip with the whole
  place, the program name and `state_text`, and VoiceOver reads it as a button with
  `accessible_label` ("codex, Needs you, Window 2 · 1 sh"):
  - In the **grouped** order, line 1 shows `<heading> · <subtitle>` (bold heading when
    `attention`, 55 % alpha non-bold suffix, tail ellipsis); when `title` is non-NULL, it
    wraps to at most two lines below with 2 pt top and bottom padding (single-line rows stay
    compact with 0 pt vertical padding).
  - In the **priority** order, agent rows get 4 pt top and bottom padding and 2 pt vertical
    spacing between rows, and a 1 pt horizontal tier divider (foreground colour at 14 %
    alpha, laid out in `agentsDoc` outside row highlights and navigation frames without
    changing row indices) separates attention rows (`Blocked`, `Error`, `Done`) from other
    rows (`Working`, `Idle`, `Unknown`). When `title` is non-NULL, the wrapped task title
    (up to two lines with end ellipsis, bold when `attention`) sits on top with
    `<heading> · <subtitle>` below as a single ellipsized line in `dim` at 0.92× font size
    with 2 pt top spacing. When `title` is NULL, the row collapses to one line with
    `<heading>` on the left (bold when `attention`) and `<subtitle>` right-aligned in `dim`
    at 0.92× font size with an 8 pt gap (both yield width and ellipsize in narrow sidebars
    down to `SidebarWidth.minimum`).
  The row of the focused pane of
  the window (`pytty_app_focused_pane`) uses the same `selected` background and
  `selected_foreground` text colour (including dimmed metadata and right-aligned program
  labels) as the space on screen. A click (or VoiceOver's press)
  ends navigation mode, then calls `pytty_app_activate_pane`: the space and the tab of the
  pane show, the pane gets the focus, and the core sends `ACTIVATE_WINDOW` for another
  window or the hidden hotkey panel. The right-click menu of an agent row has "Move to Space"
  with the other spaces of this window on the machine of the tab, or one dimmed item with the
  reason; a heading row and a pinned pane, which is in no tab, have no menu. The rows are read only while the sidebar shows, and
  again only when `pytty_app_agent_panes_revision` changed; a row sets each label and its
  tooltip only when they changed (the revision changes at each title change, and Claude Code
  animates its title while it works). The worker of the core finds a new program with no
  event, so `Core.poll` also calls `coreDidHandleEvents` when only the revision changed. Next
  Agent, Previous Agent (⌥⇧↓, ⌥⇧↑) and First Agent by Priority are in the Window menu; with Settings in front they
  start from the frontmost terminal window. Settings > Sidebar has Agents of, Order of
  agents, Agent programs (Add Program) and Show the selection while navigating, made from the
  schema.
- **Machines** (ADR 0037). `AppDelegate` calls `pytty_app_set_shows_machines` after
  `pytty_app_set_shows_spaces`. With a `[[hosts]]` entry, the sidebar has the list `machines`
  (`pytty_app_machines`) above the spaces, at the height of its rows
  (`SidebarSplitLayout.machines`: a short window takes height from it first); the divider shares
  the height below it. A row has the state symbol, the name and, with a dim name, `...` while
  the machine connects or `offline`. A click shows the machine (`pytty_app_select_machine`). The
  spaces list has only the spaces of the machine on screen (`WindowSpaces.ofShownMachine`).
  `MACHINE_UNREACHABLE` shows a sheet, "main does not answer". The Window menu has Previous
  Machine and Next Machine, and the Settings window the page Machines. A tab does not move to
  another machine yet (ADR 0038): the C ABI has no call for it.
- **Navigation mode** (`navigate_sidebar`, ADR 0032) is in the core; the keys of the mode go
  past the input method (see Key sequences). At `SIDEBAR_NAVIGATION` the window reads
  `pytty_app_sidebar_navigation` and `pytty_app_sidebar_shown`, shows or hides the sidebar,
  draws a 2 pt square frame in the accent colour on the selected row, a machine, a space or an agent
  row (heading rows are skipped), and scrolls a newly selected row into view in its scroll
  view. While the mode is on, the terminal of the focused pane gets the keyboard back (from
  the find field), because the core needs each key and its release. VoiceOver does not read
  the selection of a list that has no keyboard focus, so `WindowGroup.announce` posts an
  announcement (`NSAccessibility.post`, `.announcementRequested`, high priority) on the
  window for each newly selected row, and not again when only its label changes: the
  accessible label of the row, at the start "Navigate the sidebar: Space 1, alpha. Enter goes
  there, Escape goes back", as on Linux. Smoke runs log it (`sidebar announces <text>`).
- **Width and divider of the sidebar.** The core keeps the width for each window
  (`pytty_app_sidebar_width`, `[sidebar] width` with default 200 pt for a new window, 140 to 960 pt, saved with the
  session when it differs from `[sidebar] width`). The sidebar shows at most the width that leaves the panes 240 pt next to the 1 pt
  line, and at least 140 pt (wider at large fonts so `no agents` never truncates;
  `SidebarWidth.shown` in `PyTTYModel`), so in a narrow window it shows narrower and the
  saved width comes back when the window is wide again; while it shows, the minimum width of
  the window grows to fit the sidebar plus 241 pt. A narrower window grows to it when the
  sidebar opens, when a new or restored window is narrower, and when it shows again
  (minimized, the app hidden) if the sidebar opened meanwhile (AppKit does it after full
  screen); it grows to the left where its screen ends, and gives the core its new frame
  (`growToMinimumWidth`): a frame set in code sends no move or resize. The vertical grip is a
  `DividerView` over the line (7 pt, the resize pointer, no keyboard focus, no accessibility
  element); a drag gives the pointer's x, at most the widest that shows, to
  `pytty_app_set_sidebar_width` and shows the width of the core. Between the spaces and
  agents lists, a 1 pt horizontal line and a 7 pt `SidebarDividerGrip` (the line plus 6 pt
  below it into the `agents` heading margin, resize-up-down pointer, 4 pt drag threshold, no
  keyboard focus, no accessibility element) adjust `pytty_app_sidebar_split` (100–900/1000 of
  the height; 0 puts the divider at 300, for any number of spaces, and each list keeps its heading and
  2 rows, `SidebarSplitLayout` in `PyTTYModel`). Double-clicking the grip resets the share to 0. When the sidebar opens or
  closes, the panes of each tab of the window get narrower or wider, and their programs get a
  resize.
- **Show Spaces, New Space and New Tab buttons**: one `NSTitlebarAccessoryViewController` at the
  leading end of the title bar of each tab window (right after the window controls; the "+"
  of the tab bar stays at the trailing end with AppKit), holding Show Spaces (`sidebar.left`,
  toggle button pressed while `toggle_sidebar` is checked, fixed accessibility label `"Show
  Spaces"`, tooltip `"Show Spaces"` / `"Hide Spaces"`, performs `toggle_sidebar`), New Space
  (`folder.badge.plus`, tooltip and accessibility label `"New Space"`, performs `new_space`)
  and New Tab (`plus`, tooltip and accessibility label `"New Tab"`, performs `new_tab`). All
  three share `.accessoryBarAction` bezel style and sit vertically centered in the title bar;
  none takes keyboard focus, the hotkey panel has none, and `window.tab_bar_buttons = false`
  removes the accessory from the title bar.
- **Rename Space** (`PYTTY_UI_RENAME_SPACE`, the space in `count`): a sheet with a text
  field that has the name the user gave (the name of now as its placeholder), Rename and
  Cancel; Rename gives the text to `pytty_app_rename_space`, and an empty text follows the
  directory again. The key monitor of the app (`keepHeldKeyFromFields`) keeps the repeats
  of a held second key of a key sequence out of the field.
- **Menus of spaces.** View has Show Sidebar (`toggle_sidebar`, checked as the core says),
  Sort Agents by Priority (`toggle_agents_sort`, checked when the window is in priority
  order) and Navigate Sidebar; the Window menu has New Space, Rename Space…, Close Space,
  Previous Space, Next Space, Move Space Up, Move Space Down, and the submenus Select Space
  and Move Tab to Space (1 to 9), as `MENU_BAR` has them. The core enables them (a space
  action needs two spaces, or is not for the hotkey window). A tab also moves to another space
  with the mouse: drag a native tab onto a space row in the sidebar (same window or another
  window), or right-click a space row and choose Move Tab Here. Close Space with running
  programs asks "Close this space?" (the heading of the core, `PYTTY_CLOSE_ACTION_SPACE`).
- **Keyboard focus** follows the core only. A click, title bar click, drop or closed find
  bar calls `TerminalView.takeFocus` (`core.focus`, then first responder); each layout
  change makes the core's focused pane first responder. When AppKit picks a first
  responder by itself (a window's first key view when it is shown, a view moving between
  tab windows while pinning), `becomeFirstResponder` hands the keyboard back to the core's
  focused pane instead of moving the core's focus.
- **Pane title bars** (`PaneView.swift`; `window.pane_title_bars`, the core decides per tab:
  `PyTTYTabSnapshot.title_bars`). The layout places a `PaneView` per pane: the
  `TerminalView` and, when the tab says so, a 22 pt `PaneTitleBar` above it, inside the
  pane's frame. The terminal view stays exactly the terminal's area, so the grid (the
  session resizes with the view), the find bar, the dimming veil, the badge and the
  accessibility frames need no knowledge of the bar; only a new window's size adds the bar's
  height to `pytty_app_initial_grid` (`pane_title_bars = "always"`). The bar shows the
  pane's own title (kept from `TITLE_CHANGED`, `pytty` when empty) in the small system font
  on a shade of the terminal's background, in the appearance that background calls for
  (light text on a dark theme whatever the system's), dimmed when the pane is not its tab's
  focused one. At the trailing end a pin button (SF Symbol `pin`, `pin.fill` in the accent
  colour on the pinned pane) performs `pin_pane` on that pane; it is hidden when the action
  is disabled (tmux panes). Double-clicking the bar performs `toggle_zoom`; while zoomed,
  collapsed sibling panes hide their `TerminalView` (preserving its frame and PTY size) and
  fill their thin strip with `PaneTitleBar` (rotated bottom-to-top for horizontal splits),
  expanding into zoom on click release. Right click on the bar opens the pane's context
  menu. A tmux tab laid out on tmux's cells shows no bars (its views have exactly tmux's
  sizes).
- **Dragging a pane** by its title bar is an AppKit drag session (`NSDraggingSource`, the
  private pasteboard type `com.perkelelabs.pytty.pane` carrying the pane id, this app only), so it
  works onto panes of other tabs' windows and other pytty windows, and Escape cancels it.
  Every `PaneView` is a dragging destination: it highlights the half the pane would take,
  the side nearest to the pointer relative to the pane's size (`PaneSide.nearest`,
  PyTTYModel, the core's `PaneRect::drop_side` rule), and the drop calls
  `pytty_app_move_pane`. No highlight and no drop on the dragged pane itself, on the pinned
  pane, or on a pane that cannot move (tmux).
- **Menus are core actions.** `MainMenu.swift` only decides placement; each item carries a
  core action id, its title and shortcut come from `pytty_app_actions` (so from the user's
  `[keybindings]`, refreshed on config reload), and validation asks
  `pytty_app_action_state` for the focused pane. Items dispatch `performCoreAction:` through
  the responder chain to the focused `TerminalView`; `AppDelegate` handles `new_window` and
  `quit` when no terminal is open. Key equivalents are not localized per layout
  (`allowsAutomaticKeyEquivalentLocalization = false`): the menu shows the shortcut as
  configured and the core does the layout-aware matching. Pure macOS items stay native:
  Services, Hide, Minimize, Zoom, Show Tab Bar / All Tabs, Secure Keyboard Entry, the
  hotkey window.
- **Profile menus.** The Shell menu has "New Window with Profile" and "New Tab with
  Profile" after New Tab at Start (`ProfileMenu.swift`). Each submenu is its own
  `NSMenuDelegate`: `menuNeedsUpdate` lists the profiles of the config (`Core.profiles()`,
  `pytty_app_profiles`) each time the menu opens, then "Manage Profiles…", alone without a
  profile: it shows the Settings and selects the Profiles tab (`SettingsModel.showProfiles`,
  as "Manage Profiles…" under a profile option). A name longer than 40 characters is cut with "…"; `&` and `_` show as
  they are. An item calls `pytty_app_open_with_profile(app, "new_window" | "new_tab", key
  pane, name)`, the core method of the palette's profile items; with no terminal window it
  opens a window. There is no Dock menu.

## TerminalView

- **Metal layer + renderer.** `makeBackingLayer` returns a `CAMetalLayer` (`framebufferOnly`);
  `layerContentsRedrawPolicy = .never` and `layerContentsPlacement = .topLeft`, so a frame of
  an older size is never stretched to the view (AppKit sets the layer's `contentsGravity` from
  the placement; setting only the gravity does not hold). Once the view is in a window, `pytty_surface_new` creates the pane's renderer on
  that layer (physical pixels + `backingScaleFactor` + the window's font size), which also
  fits the terminal grid to the view. Size and scale changes call `pytty_surface_resize`;
  font size changes (core `FONT_SIZE_CHANGED`, config reload) call
  `pytty_surface_reload_font`. The view is flipped, so positions sent to the core are
  top-left pixels (view points times `backingScaleFactor`; not `convertToBacking`, whose
  backing coordinates are never flipped). Until its first frame the layer shows the pane's
  background colour (`pytty_app_pane_background`; the renderer keeps it the frame's
  afterwards), so a new window or pane appears in the terminal's colour, never the window's
  grey.
- **Hidden windows.** The renderer presents nothing while a window is fully hidden (another
  tab selected, covered by other windows, minimized, or not on screen yet), so what changed
  meanwhile has never reached the screen. When the window shows again
  (`windowDidChangeOcclusionState`) its panes draw once more (`pytty_surface_redraw`). This
  also puts a new window's or tab's first frame on screen: it is usually rendered before the
  window server shows the window.
- **Live resize.** While the window is in live resize the layer switches to
  `presentsWithTransaction` and every size change draws synchronously on the main thread
  (inside the resize transaction), so the grid never lags or stretches against the window
  edge; the end of the resize flushes and returns to the render thread.
- **Render threads + vsync.** Each pane has its own render thread with a run loop
  (`RenderThread`, `PaneRenderer`) on which its `NSView.displayLink(target:selector:)`
  (macOS 14+, follows the view's screen) fires, so heavy output or a slow drawable in one
  pane never delays another, and a busy main thread never delays output. The tick calls
  `pytty_surface_draw`, which does the pane's GPU work (creating the renderer, pending resize
  / font changes, fill + render through the session's `Arc<Session>` handle) and returns
  whether the pane still needs rendering: true while a program holds output with
  synchronized updates (DECSET 2026, used by zsh themes). Otherwise the link pauses until
  output wakes it: the core's notify callback wakes the pane's renderer directly from the
  PTY thread (`NotifyRouter`, coalesced), and the main thread only gets one batched hop for
  events. The renderers share one GPU device; device-level work is serialized inside
  pytty-render (docs/rendering.md, threading contract). Main-thread calls
  (`pytty_surface_resize`, `pytty_surface_reload_font`) only record the change.
  `PYTTY_WAKE_DRAW=1` (an A/B switch for `scripts/latency.sh`) makes a paused pane draw
  as soon as it wakes instead of on the next refresh; the link then runs, so output that
  follows stays vsync-paced.
- **Keyboard.** `keyDown` runs `interpretKeyEvents` so input methods see every key;
  `insertText` during keyDown accumulates committed text, `setMarkedText` holds the preedit.
  One `PyTTYKeyEvent` per committed string goes to `pytty_app_key` (native keycode, mods with
  sides, consumed mods, text, unshifted character); the core maps the keycode, runs
  bindings and encodes. Keys that only committed a composition are not sent;
  `doCommand(by:)` is swallowed (no beeps); ctrl+Return and ctrl+/ are rescued in
  `performKeyEquivalent`. Command shortcuts go to the menu first; whatever it does not claim
  arrives in keyDown, where the core may still bind it (second chords such as cmd+=, next
  to the menu's ⌘+).
  Same approach as Ghostty's `SurfaceView_AppKit.swift`.
- **Key sequences** (ADR 0029, ADR 0033: the default prefix `ctrl+f`). `keyDown` asks
  `pytty_app_key_is_bound` before `interpretKeyEvents`: a shortcut, the first key of a
  sequence, each key while a sequence waits, the repeats of a held second key and each key
  of navigation mode go to `pytty_app_key` at once, with `event.characters` as their text
  (the core gives it to the program where the shortcut cannot run, as in the hotkey
  window). So an input method that composes never gets the second key; its marked text
  stays. Text that an input method commits goes as an event with no key (`keycode`
  0xFFFF): the core ends the wait and gives the text to the program. While
  `pytty_app_prefix_pending`, `performKeyEquivalent` of the terminal windows and the hotkey
  panel (`sendsSequenceKey`) gives the key to the terminal with the keyboard before the
  menu bar, so a menu key equivalent never takes the second key: Ctrl+F, then Cmd+T ends
  the wait and opens no tab, as Ctrl+F, then Ctrl+Shift+T on Linux. Ctrl and a letter go to
  the terminal before the menu bar too (`sendsControlKey`), except a letter that has a core
  action in the menu: macOS puts Fill (fn+ctrl+f) and Center (fn+ctrl+c) in the Window menu,
  and the menu bar can take the key without fn for them. A menu item ends the
  wait in the core (`pytty_app_perform`), and so does a terminal that gives up the keyboard
  (`resignFirstResponder`: a click in the find field). At
  `PYTTY_EVENT_KIND_PREFIX_PENDING` the active tab window of `event.window` shows the first
  key (`⌃F …`, at the top right under the title bar or the tab bar: also with one tab, in
  full screen and in the hotkey panel) and posts a VoiceOver announcement with the keys as
  words ("Control F: press the second key, or Escape to cancel"; `KeyLabel.spoken`); the
  end of the wait hides it in each window. A click on it goes to the pane below. Each
  release goes to `pytty_app_key` from the `keyUp` of the view with the keyboard then, also
  when the action focused another pane or window. A local key monitor of the app (`keepHeldKeyFromFields`) keeps the repeats of
  `pytty_app_held_key` from a text field that the action opened (the palette, Find,
  Settings), and gives the release, or a new press, to `pytty_app_held_key_released`. Send
  Prefix Key is in the Edit menu (disabled with no prefix; Ctrl+F, then F). Settings >
  Keys records the prefix (Delete turns it off: `prefix = ""`); the Keyboard Shortcuts page
  lists the key sequences of each action after its shortcuts, with a remove button, and
  Add Sequence records one (not a first key that the terminal needs, such as a letter or
  Tab: `pytty_shortcut_blocks_typing`, the rule of Linux and Windows; Escape cancels). Its
  questions name only actions that the page lists.
- **Default chords of spaces and agents.** macOS has the direct chords of Linux (ADR 0033):
  ⌃1 to ⌃9 Select Space, ⌥↑ and ⌥↓ Previous and Next Space, ⌃⇧S New Space, ⌃⇧B Show
  Sidebar, and ⌥⇧↑ and ⌥⇧↓ Previous and Next Agent. None of them was a macOS default
  before. The space chords go to pytty because the app shows spaces: `AppDelegate` calls
  `pytty_app_set_shows_spaces` before the restore, so the restore also keeps the spaces,
  their order and the Show Sidebar override (not in the hotkey window, which has one
  space: there they go to the program). ⌃1 to ⌃9 are also Mission Control's "Switch to Desktop
  N" (System Settings > Keyboard > Keyboard Shortcuts > Mission Control) when the user
  turned those on: macOS then takes the key before pytty gets it. ⌥↑ and ⌥↓ do not reach
  the shell (fish and some editors use them); `"unbind"` in `[keybindings]` gives a key
  back.
- **Held shortcuts.** AppKit matches every key repeat of a held shortcut against the menu
  bar again: the action ran once per repeat and the menu title (Window, for cmd+2)
  highlighted each time, blinking for as long as the key was down. The terminal windows
  (`TerminalWindow`, and the hotkey panel) therefore override `performKeyEquivalent`,
  which AppKit calls on the key window before the menu bar: each repeat (`isARepeat`) is
  offered to the core for the window's focused pane (`pytty_app_key_held`) and swallowed
  when the core says the shortcut acts once per press, so the menu never sees it: nothing
  runs again and nothing highlights. Which shortcuts repeat is the core's list
  ([core-api.md](core-api.md#held-shortcuts)); scrolling, moving a divider and the like
  still repeat through the menu. It is done in the window, not in the terminal view, so
  it holds whatever has the keyboard focus: the find bar's field too. Only repeats of
  keys bound to a once-per-press core action are taken, so editing in a text field
  repeats as before (arrow keys, delete). A key whose item of the menu bar is not a core
  action (Undo, Redo, Cut) edits a text field, so in a field its repeats go to the menu
  bar too: cmd+z is the Undo of the field there, though the core binds it to Undo Close.
  Of the editing shortcuts only the core's own `copy`, `paste` and `select_all` stop
  repeating there, as they do in the terminal. Windows that show no terminal (Settings, the palette) are not touched.
- **IME preedit** goes to the core (`pytty_app_set_preedit`, caret as a UTF-8 byte offset)
  and the renderer draws it over the grid in the terminal font; the candidate window is
  placed with `firstRect` from the cursor rectangle (`pytty_surface_metrics`).
- **Links.** While Cmd is held, pointer moves and modifier changes call
  `pytty_app_set_hover`: the core underlines the hyperlink or detected URL / path under the
  pointer and `pytty_app_mouse_shape` turns the cursor into a pointing hand. Cmd-click runs
  `pytty_app_open_link`; the core starts the program of a rule (`[[links.open]]`) and the
  editor, or answers with `OPEN_URL` or `OPEN_FILE` (the default application: `NSWorkspace`) or
  `SHOW_IN_FILE_MANAGER` (Finder). Finder opens a folder and selects a file
  (`activateFileViewerSelecting`). It also selects a package (an app), because to open it would
  start it. `PROGRAM_FAILED` is a sheet on the window of the pane ("Cannot start <program>: <reason>"): a
  program or the editor did not start, or ended with an error in the first 3 s (`open -a` with an
  app that is gone). A second failure waits until the first sheet is closed. Smoke runs only log
  what would open or show; the sheet of a failure shows in them too, and is logged.
- **Mouse.** Press/release/drag/move go to `pytty_app_mouse` (reporting, selection,
  focus-on-click); an `IGNORED` right click shows the context menu (core actions). While
  `pytty_app_selection_autoscrolling` says a selection drag left the pane, a `Timer` in the
  common run loop modes calls `pytty_app_selection_autoscroll_tick` every
  `PYTTY_SELECTION_AUTOSCROLL_INTERVAL_MS` until it returns false (stopped at mouse up and
  teardown too); `checks.sh selection-autoscroll` drags past the bottom in the VM. Scrolling
  goes to `pytty_app_scroll` in lines (trackpad points divided by the cell height, wheel
  lines as they are); the core keeps the fractions and routes it like a wheel (programs
  with mouse reporting, arrow keys on the alternate screen, else the viewport).
- **Clipboard.** Copy and paste are core actions; the core answers with
  `COPY_TO_CLIPBOARD` / `PASTE_REQUESTED`. Pasted, dropped and Services text goes through
  `pytty_app_paste`; `NEEDS_CONFIRMATION` shows a sheet, then `paste_unchecked`. Dropped
  files become paths quoted by the core (`pytty_app_dropped_paths`: POSIX, single quotes,
  the same text as on Linux) plus a trailing space, with a confirmation sheet when the
  core asks for one. For a pane on another machine, the core first copies pasted and dropped
  files there (`pytty_app_send_files`). A pasteboard with an image and no text, such as a
  screenshot, becomes a new file `image.png` on the machine of the pane
  (`pytty_app_send_data`). `FILES_READY` then has the text to paste, and `FILES_FAILED` the
  reason for a warning sheet. Edit > Paste Escaped (`paste_escaped`, cmd+ctrl+v; the core sends
  `PASTE_ESCAPED_REQUESTED`) reads the pasteboard's text as Paste reads text (files that
  Finder copied are their names there, not paths) and gives it to
  `pytty_app_paste_escaped`, which types it as one argument quoted for the shell. Text it
  flags (a newline or another control character, not one line ending at the end) comes
  back quoted and typed nothing: the sheet of dropped files (the core's warning and
  `pytty_text_preview`) asks first, then `paste_unchecked`.
- **Inline images** (imgcat / OSC 1337, kitty graphics, sixel) arrive in the core's frames
  and the renderer draws them; nothing in the frontend. **Downloads** (OSC 1337 File with
  `inline=0`, `it2dl`) arrive as `DOWNLOAD` with the name and bytes: a save panel opens as a
  sheet in ~/Downloads with the program's file name (last path component only); nothing is
  written unless the user saves. Smoke runs only log it.
- **Clipboard reads** (OSC 52 query): `CLIPBOARD_READ` with confirmation shows an
  Allow / Deny sheet naming the place of the pane ("Allow the program in Tab 1 to read the
  clipboard?"; smoke runs log it and deny); the answer (pasteboard text or nothing) goes back
  through `pytty_app_answer_clipboard_read`.
- **Services as requestor**: the selection is offered to services (Look Up, Search with
  Google, ...) and service results are pasted.

## Other native pieces

- **tmux tabs** (`tmux -CC`, core-api.md "tmux integration"). The core turns tmux's windows
  into tabs and its panes into splits; the frontend lays a tmux tab out from
  `pytty_app_tmux_cells` instead of split ratios (`TmuxTabView`, `TmuxGrid` in PyTTYModel,
  unit tested): every view's grid sits on its tmux pane's cells, dividers in the middle of
  tmux's one-cell borders, panes on the right and bottom edges taking the rest of the
  window. The views then have exactly tmux's sizes, so the core never resizes tmux after a
  split (zsh would print its `%` mark). Dividers stay draggable (`set_split_ratio`, which
  tmux turns into `resize-pane`). With padding wider than a cell the ratio layout is used.
- **Broadcast input.** Edit > Broadcast Input lists the core's actions (On, which carries
  the shortcut; All Panes in Tab, Also Other Tabs of Window, Also Pinned Panes, All Panes
  in Window / in All Windows, This Pane, Only From This Pane, Off), checked from
  `pytty_app_action_state`; the renderer stripes receiving panes. Holding the shortcut
  (shift+cmd+I) opens the chooser: the core sends `PYTTY_UI_BROADCAST_CHOOSER` for the pane
  on the first key repeat, `TerminalWindows` builds an `NSMenu` from
  `pytty_app_broadcast_choices` (rows, titles, check marks and enabled state are the
  core's; `TerminalView.broadcastChooser`) and pops it up under the pane's text cursor;
  the pick performs that action on the pane. It opens after the current batch of core
  events (a menu runs its own event loop). Smoke runs keep the menu instead of opening it.
- **Menus for core modes.**
  View > Copy Mode (keyboard selection) and View > Show Timestamps. Menu items for actions
  the core does not know yet are hidden, so the menu can name an action before it lands.
- **Find bar** (`FindBar.swift`, `TerminalView+Find.swift`). cmd+f (core `find` ->
  `SHOW_FIND`) opens a floating bar at the top right of the pane: search field, "Aa" (match
  case; off is smart case) and ".*" (regex) toggles, "3 of 17", previous / next, Done.
  Every edit calls `pytty_app_search` (the core highlights all matches in the frames); an
  invalid regex shows "Invalid" with the message as tooltip and keeps the previous search.
  Return / Shift-Return and the arrows run the core's `find_next` / `find_previous`
  (wraparound, scroll into view, `SEARCH_UPDATED`); Escape and Done close it and clear the
  highlights. New output refreshes the count (`pytty_app_search_status`). cmd+e (Use
  Selection for Find) searches the selection and puts it on the system find pasteboard.
  The bar is an overlay of its pane (ADR 0003): it never changes the grid size. At each
  resize of the pane `FindBarLayout` (`PyTTYModel`, the rule of
  `apps/windows/src/find_layout.rs` in points, with tests) sets its width, never more than
  the pane less 8 pt on each side, and hides controls while the field would get less than
  100 pt: Match Case, Regular Expression, the count, previous / next, Done. The bar gives the
  core the area that it covers, in device pixels (`pytty_app_set_search_cover`; cleared when
  the bar closes), so Find Next / Previous scroll a match clear of it where the scrollback
  permits. While `pytty_app_search_match_covered` is true (a first screen, the alternate
  screen) the bar has `alphaValue` 0.35; it is checked after a search update, a new query,
  each placement and each frame of the pane (`outputDidChange`: every scroll, whatever its
  source, marks the pane dirty).
- **Settings** (`Settings/`). cmd+, opens a native settings window laid out like System
  Settings (`SettingsWindowController.swift`): an `NSSplitViewController` with a full-height
  source-list sidebar (an SF Symbol and the name of each page; arrow keys move through it) and
  the selected page on the right; the window title, in the unified toolbar over the page, is
  the page's name (issue 25: the split controller carries it too, or the window says
  "Untitled"). Every page has a row that shows at the default size: 760 pt wide (a 520 pt page
  beside the sidebar) and as tall as the rows need (26 pt each, one spare for Problems), at
  most the screen's height; minimum 720x420, where the sidebar scrolls. The toolbar tabs of the first version showed 8 of the 22 pages at their 600 pt
  width and hid the rest behind the overflow chevron (check `settings-pages`). A page's controller lives as
  long as the window, so it keeps its state; the window keeps the selected page when it is
  closed and opened again, and `select(section:)` (deep links, `showProfiles`, `showSection`,
  the `settings:<id>` step) selects a row. A search field over the sidebar, as in System
  Settings, shows the results in place of the pages while it has text: the options of
  `pytty_app_search_options` in the core's order (the order of Linux and Windows; see "Search
  of a settings window" in docs/core-api.md), each with its section under the title and the
  matched characters in bold, without a result that no page has a row for
  (`SettingsModel.canReveal`; `links.rules` and `links.open` lead to their pages). After the
  options come the pages whose title has each word of the query that does not start with `!`,
  ignoring case (`SettingsSearch.pageMatches`, the rule of Linux and Windows too): "keyboard"
  gives Keyboard Shortcuts. As on Linux, Link Rules and Open Links (their options are
  results already) and Problems (not always there) give no page row. A click shows the page
  and scrolls to the option (`SettingsModel.reveal`; `reveals` counts the leads, so a second
  click on the same result scrolls there again); the results stay until the field is empty.
  A query of only spaces shows the pages, as on Linux and Windows. Down arrow and Return in
  the field go to the first result, Up on the first result goes back to the field, and Escape
  in the field or the list empties it. A page chosen from outside the sidebar (the Problems
  page, `select(section:)`) and opening the window empty the field too. The field's
  accessibility label is "Search settings", the one of the Keyboard Shortcuts page "Search
  shortcuts". At the default width of the sidebar (190 pt) a long title is cut; hovering
  shows it whole. The shortcuts are searched only on their page. A page per
  config section (General, Font, Window, Terminal, Profiles, Theme, Hotkey Window,
  Notifications, Clipboard, Links, Badge, Background Image, Startup, Session Restore, Shell
  Integration, Images; `colors`, `dark_colors` and `light_colors` have no page: the rule is
  `ConfigOption.isColorOverride`, from `pytty_config_is_color_override_section`), each a grouped SwiftUI form generated from the core's schema
  (`pytty_app_config_options`: key, title, help, kind, range, choices, default, value, note,
  missing). Controls follow the kind: switch, stepper or slider (ranges up to 1), picker
  (choices, colour schemes with palette swatches and live hover preview via `SchemePickerRow`,
  monospaced font families, profiles),
  colour well, shortcut recorder (Escape cancels, Delete clears; when the hotkey cannot be
  registered, the reason shows under it), text field. The Theme page (and the Appearance
  section of the Profiles page) opens with a side-by-side Dark Scheme and Light Scheme sample
  terminal preview (`SchemePreviewView.swift`, backed by `pytty_app_theme_preview` and
  `pytty_app_color_schemes` swatches, marking the active appearance "In Use"). When
  `default_profile` sets its own `dark_theme`, `light_theme` or colour overrides that replace
  the general `[theme]` schemes in terminals using it, `ProfileThemeOverridesSection` warns
  above the Theme options and offers one-click removal ("Use These Schemes") or jumping to
  that profile. A list (`TEXT_LIST`: `terminal.command`,
  the command of a profile, `font.fallback`) gets a field per item (`ListRow.swift`), titled
  by the core (`pytty_list_item_title`: "Path to command", "Argument 1"), with a Remove
  button each and an add button that says what it adds (`pytty_list_add_label`); the items
  come from `pytty_list_items`, and the list is written when a field is submitted or an item is
  removed, as `pytty_list_value` says (trimmed, `[]` when the default has items). An environment option (`terminal.env`, the `env`
  of a profile) has a row per variable (`EnvironmentRow.swift`, `NAME=value`, written when
  a field is submitted or a row removed) through `pytty_table_items` and `pytty_table_literal`;
  a row has its own title ("Variable 1"), because rows with one title are one element in the
  accessibility tree. A colour list or table that no page edits shows only its label (colours
  come from schemes). A
  profile option (`default_profile` on General, `hotkey.profile`) is a picker of the core's
  choices: "None", the profiles of the file, and a name that no profile has as
  "(Missing)", which writes nothing. Below it the core's note (when there is no profile or
  the profile is missing, red for a missing one) and "Manage Profiles…", which selects the
  Profiles page. The Profiles page (`ProfilesView.swift`) is the one place where profiles are
  made: `pytty_profiles_description`, a picker of the profiles (`pytty_app_profiles`, with
  what uses each), "New Profile…", "Rename…" and "Duplicate…" (a sheet that checks the name
  with `pytty_app_check_profile_name` at each key press) and "Delete…" (an alert with
  `pytty_app_profile_delete_text`). Then the fields of the selected profile
  (`pytty_app_profile_options`) by group, each with the row of its kind (`OptionRow`) and
  "Reset" when the profile sets it; an empty text field shows "Not set: <general value>".
  The colours of the three override sections are no rows. The Theme page, and the Profiles page
  for the `colors` of the profile, end with a "Colors Set in config.toml" section
  (`ColorOverridesSection`, from `SettingsModel.colorOverrides` and `profileColorOverrides`):
  the colours that the file sets (value not the default), each with a "Remove" button that
  writes the empty literal through `pytty_app_set_config`. The section is absent when the file
  sets none.
  The command and the environment of a profile have rows; its `when` rules are an
  "Automatic Switching" section (`ProfileRulesSection` in `ProfilesView.swift`: a rule is a
  host, user, directory and program field, written through `pytty_app_set_profile_rules`
  when a field is submitted or a rule removed; a rule with no field is not written; each rule
  has its own field titles, "Rule 1 host").
  The last four pages are Triggers, Link Rules and Open Links (`EntriesView.swift`: rows from
  `pytty_app_entries` with Move Up, Move Down, Edit and Remove; Remove asks with an
  `NSAlert` sheet; a sheet edits an entry with a control per `pytty_entry_fields` field, the
  profile picker says `empty_label`, a field hidden by `only_when` is passed as NULL, the
  problems come from `pytty_app_check_entry` at each change and Save is off while there is
  one; `links.rules` and `links.open` have no row on the Links page, and a problem about them leads
  to their page) and Keyboard Shortcuts (`ShortcutsEditorView.swift`, `pytty_app_shortcuts`; its
  search field lists `pytty_app_search_shortcuts` in its order, so the ids count too and the
  order is that of Linux and Windows: "font size" gives Make Text Bigger, Make Text Smaller
  and Make Text Normal Size; all
  shortcuts of an action, a Remove button each, an "Add Shortcut" recorder that asks before it
  takes a shortcut from another action (`pytty_app_shortcut_owner`), "Revert"). It replaces the
  read-only shortcuts window: `show_shortcuts` opens this page. Every change goes
  through `pytty_app_set_config` (validated, comments kept, applied at once); a rejected
  value shows the core's message under the option. Writing a value that is already in effect
  is skipped, so opening Settings never touches the file. "Open Config File" uses the
  core's `open_config` action (it writes the template if the file is missing; with
  `links.editor` set the core starts the editor).
  `links.editor` has its own row (`EditorRow`): a picker with System Default, the known
  editors that are installed (`pytty_installed_editors`: found in the app's `PATH`, which
  from the Finder is only the system directories, or at their usual place such as
  `/opt/homebrew/bin` or the CLI inside `/Applications/Visual Studio Code.app`) and Custom
  Command; a field with the command and "Choose…" (`NSOpenPanel`, an app bundle of a known
  editor gives its CLI, `pytty_editor_for_program`). A known editor also writes
  `links.editor_in_terminal`. A custom command whose program cannot run is not written:
  the reason (`pytty_editor_problem`) shows under the field. The control is `ProgramPicker`.
  The Program field of a rule of Open Links (`LinkProgramField`) uses it too: "Select a Program",
  the installed programs for the kind of link of the rule (`pytty_installed_link_programs`) and
  Custom Command. "Choose…" takes a program or an app (`pytty_link_program_for_path`): a known one
  gives its command, another app `open -a <app>`, which gets the link at its end. A program of the
  list and an app also set "Open with": the program, or the program in a new window for a program
  of the terminal. When the kind of link changes, the list changes, and a program of the old list
  goes away; a typed command stays (`ProgramChoice` in `PyTTYModel`). Save is off while the
  program of the rule cannot be found. An app is found in `/Applications` and in
  `~/Applications`.
- **Import from iTerm2** (`ITerm2ImportWindowController.swift`). On a launch without a
  config file, when iTerm2's settings exist (`pytty_iterm2_available`), a sheet on the first
  window asks "Import your iTerm2 profiles, triggers and hotkey window?" with a
  summary from `pytty_app_import_iterm2_plan` and "Show details" (the exact config file
  diff and a table of what is not imported and why). Import (default button) writes it
  (`pytty_app_import_iterm2_apply`, the config then reloads by itself); Not Now asks again
  next launch while there is still no config file; Never stops asking (UserDefaults). The
  core's `import_settings` action (app menu, command palette; `SHOW_UI` with
  `PYTTY_UI_IMPORT_SETTINGS`) and Settings open the same view as a window any time. iTerm2's files are only
  read. `PYTTY_ITERM2_DIR` replaces their location: `smoke.sh` points it at
  `crates/pytty-core/tests/fixtures/iterm2`, and a smoke run without it sees no iTerm2
  settings, so tests never read the user's. Smoke runs never offer it on their own.
- **Config problems** (ADR 0004). The core decides the words and the fix of each problem
  (`pytty_app_config_banner`, `pytty_app_config_problems`, `pytty_app_fix_config_problem`);
  Swift copies the strings inside the callbacks (`ConfigBannerInfo`, `ConfigProblemInfo`).
  `TerminalWindows` asks for the banner at the start and after a batch with
  `CONFIG_RELOADED`, `CONFIG_WARNING` or `CONFIG_FAILED` (none: no banner). It shows in every
  terminal window and in the hotkey panel (`ConfigBanner`): the first problem with "(and N
  more)", the fix button (`fix_label`, tooltip `fix_description`, hidden without a label) and
  "Open Configuration" (the only problem) or "Show Problems" (opens the Settings on the
  Problems page). A fix that removes settings that are not faulty (a section, a list item)
  asks first with an `NSAlert` (`ConfigProblemFix`: Cancel is the default button, the accept
  button is destructive). The core writes only when the file still has the same entry; else
  the alert "Could not fix the problem" shows its message. A syntax error has no fix button.
  The Settings window has the page "Problems (N)" first in the sidebar (`ProblemsView`), only while
  problems exist: a row has the title, the line, the fix button and, for a problem about an
  option, a button that leads to its row (the page of the section, scrolled to the row; for
  `profiles.<name>.<field>` the Profiles page of that profile), and "Open Configuration".
  A value that the core skips has an empty value in the schema, so Reset uses
  `pytty_app_config_is_set` (`SettingsModel.isSet`) to show and to remove it.
- **Notifications and attention** (`Attention.swift`), per `[notifications]`. OSC 9 / 777
  notifications post a `UNUserNotificationCenter` notification when `desktop` is on, by
  default only for panes not in view (`only_when_unfocused`). "In view" is the core's
  `pytty_app_pane_in_view` (its window has the keyboard focus, its tab is selected, it is
  the focused pane; ADR 0002); the find field of a pane does not change it. The bell
  follows `bell`: the frontend plays the sound for `sound` and `both`; the flash for
  `visual` and `both` is in the core's frames (`Frame::flash`, drawn by the renderer). A
  bell also bounces the Dock icon of a background app with `bell_attention`. Permission is
  requested on the first post, not at launch. While the app is inactive each notification
  bumps the Dock badge (cleared on activation) and bounces the Dock icon once. Clicking a
  notification focuses its pane, selects its tab and brings the window front (for a pane
  of the hotkey window, the hotkey controller slides the panel in). Long-command
  notifications come from the core as ordinary notifications.
  A notification about a pane has the identifier `pane-notification-<id>`, with the id
  from `pytty_app_register_notification`. The `WITHDRAW_NOTIFICATION` event (the pane got
  the keyboard focus or closed) removes the delivered notification and the pending request
  of that id. A notification that the core withdraws while macOS asks for the permission is
  not posted. `applicationWillTerminate` removes the ids of `pytty_app_take_notifications`
  and waits (at most 2 s) for the answer of a following `getDeliveredNotifications`:
  the removal goes through another process, which one that ends first would not reach. A
  notification of `pytty notify` has a random identifier and stays: it is about no pane.
  A crash leaves its notifications in Notification Center (the ids count from 1 again in
  the next process: a new one with the same id replaces the old one).
- **Progress** (OSC 9;4): each native tab shows its panes' progress (a pinned pane's in the
  active tab only) as the tab's `accessoryView` (a small pie when determinate, a spinner
  when indeterminate, a red warning symbol on error); the Dock tile draws the app icon with
  a progress bar (average of the determinate panes, red on error).
- **Accessibility** (`TerminalView+Accessibility.swift`). Each pane is an `AXTextArea`
  ("terminal") whose value is the visible screen, one line per row (built from the rendered
  core by `pytty_app_accessibility_text`: text, UTF-16 line starts, cursor and the exact
  selection range); line ranges, frames of ranges and hit testing come from
  `AccessibleText` (PyTTYModel). `pytty_app_content_generation` tells whether the text
  changed, so new output posts `valueChanged` (at most four times a second while VoiceOver
  runs) only when it did.
- **Translucent windows.** With `[window] opacity` below 1 the tab window becomes
  non-opaque and the renderer draws the background colour at that opacity; with
  `window.blur` an `NSVisualEffectView` (behind-window blending) under the terminal blurs
  what shows through. Updated on config reload.

- **Secure Keyboard Entry** (app menu) uses Carbon `EnableSecureEventInput`, released while
  the app is inactive so it never leaks to other apps; the choice persists in UserDefaults.
- **Hotkey window**, per `[hotkey]`. `GlobalHotKey` wraps Carbon `RegisterEventHotKey`:
  still the API to use on macOS 26 because it needs no Accessibility / Input Monitoring
  permission (CGEventTap and NSEvent global monitors do; Ghostty uses an event tap and must
  prompt). Since macOS 15 a hotkey needs a modifier besides Shift/Option. `shortcut`
  (empty by default, which turns the hotkey window off) is parsed by `pytty_parse_shortcut` into the
  key's US-layout position and re-registered on every config change. When the shortcut
  has no US-layout key or `RegisterEventHotKey` fails (another app has it, or macOS does
  not allow it), `AppDelegate` logs it and Settings shows the reason under the recorder
  (`SettingsModel.hotkeyProblem`). The window is a
  borderless floating `NSPanel` holding its own core window (active tab only): `position`
  (top, bottom, left, right, center, fullscreen), `screen` (pointer, focused, primary),
  `height` and `width` give its frame ([ADR 0001](adr/0001-hotkey-window-size.md)). The
  frame is `pytty_app_hotkey_frame` (see [core-api.md](core-api.md#hotkey-window)) with
  `work` = `screen.visibleFrame`, `screen` = `screen.frame` and the screen's
  `backingScaleFactor`, flipped to the core's top-left origin with the height of the
  primary screen, and the result flipped back (`HotkeyGeometry.flip`). The frame it slides
  from is the shown frame moved out of its edge (`HotkeyGeometry.hidden`). The controller
  computes both at each show and again while the panel shows: after a config reload, a
  change of the profile, a zoom of the panel (`FONT_SIZE_CHANGED`) and a change of the
  screens (`didChangeScreenParametersNotification`). The panel does not slide from an edge
  that another screen touches (it would show on that screen): it shows there at once, and
  a panel that is visible on another screen jumps to the target screen, it does not
  animate across. Settings shows `height` and `width` as a number and a unit (%, or rows
  or columns): a percentage is written as `"40%"`, a count as an integer; a row that is
  not set shows the default, 80 % (ADR 0025). `animation_ms` the
  slide, `all_workspaces` whether it joins every Space and full-screen apps,
  `hide_on_focus_loss` whether it hides when another window gets focus, returning focus to
  the previous app. It looks at the window that has the keyboard once AppKit chose it:
  the Insert Path list, a child panel that takes the keyboard from it, does not hide it,
  and when the list loses the keyboard to another app the panel hides. The hotkey hides
  the panel also while its list has the keyboard.
- **Appearance.** The system appearance (from `AppleInterfaceStyle`, also while the app's is
  forced) goes to the core, which picks `theme.dark` / `theme.light`; `theme.appearance`
  `dark` or `light` also forces the window chrome (`NSApp.appearance`).
- **Per-pane fonts.** Each pane's renderer uses `pane_font_config` (its profile's font at
  the window's size); `PANE_APPEARANCE_CHANGED` (automatic profile switching) reloads it.
  The pane's badge (`pytty set-badge`, a profile's badge, with iTerm2's `\(session.*)`
  interpolation) is in the core's frames (`Frame::badge`) and drawn by the renderer.
  `ACTIVATE_WINDOW` (jump to a search match in another window, Last Focused Pane) brings
  that window front; for the hotkey window it slides the hidden panel in.
- **Dim inactive panes** (`window.dim_inactive_panes`, the frontend's job by design): a
  veil layer of the pane's own background colour (`PyTTYSurfaceMetrics.background`) at that
  opacity over every pane that is not its tab's focused pane (`WindowLayout.unfocusedPanes`);
  a pane alone on screen (a tab with one pane without a pinned pane next to it) never dims,
  and window focus does not matter. Zoomed split tabs keep collapsed siblings visible, so
  the unfocused ones dim. Recomputed after every event batch, so layout changes and config
  reloads apply at once, without redrawing frames.
- **App UI actions.** `SHOW_UI` (core `WorkspaceEvent::Ui`) opens Settings
  (`preferences`, cmd+,; `open_config` is cmd+alt+,), the Keyboard Shortcuts tab of Settings
  (`show_shortcuts`: every action with all its shortcuts, searchable, editable), the
  multi-column Shortcuts Overlay (`ShortcutsOverlayController.swift`, `show_shortcuts_overlay`,
  `prefix+?`: centred floating panel at 80% of the screen, grouped by menu in 3 to 4 balanced
  columns with vertical scrolling, a `Prefix only` toggle and live search focused by `/`,
  closed by Escape or losing
  focus), Find in All
  Panes, the command palette, the activity list, or toggles the hotkey window. The menu
  shows the core's shortcuts for all of them; nothing is overridden natively.
- **Command palette** (`CommandPaletteController.swift`, `command_palette`, cmd+shift+p): a
  Spotlight-style floating panel near the top of the window. Every keystroke asks
  `pytty_app_palette_items` (the core ranks actions, tabs, profiles and colour schemes and
  returns the matched character positions, drawn bold, plus the shortcut); the arrows move,
  Return runs `pytty_app_run_palette_item`, Escape or losing focus closes it. A disabled
  action (`enabled` false, last in the list) has its title in `disabledControlTextColor`
  and the reason in its subtitle; the arrows can select it, and Return or a click does
  nothing and keeps the panel open.
- **Activity list** (`CommandPaletteController.swift` in its activity mode, `show_activity`,
  no default shortcut; Window > Activity and the command palette): the same panel with the
  rows of `pytty_app_activity_items`, one per pane that needs the user, with the group, the
  place and the directory as subtitle. Return runs `pytty_app_run_palette_item`, which
  goes to the pane; the row "No pane needs you" of an empty list is disabled. After each
  batch of events, `TerminalWindows.coreDidHandleEvents` compares
  `pytty_app_activity_revision` with the number of the last batch; when it changed, an open
  list reads its rows again (`activityChanged`): rows equal to those it shows change
  nothing, and the selected pane stays selected while it is in the list (else the first row).
  `AppDelegate` makes the panel on first use, so that a change of the list does not make it.
  Window > Activity also works when no terminal window is key: `AppDelegate` shows the list,
  as it shows Settings.
- **Insert Path** (`InsertPathController.swift`, `insert_path`, cmd+ctrl+i; Edit > Insert
  Path): on `SHOW_UI` `PYTTY_UI_INSERT_PATH` a small list (420x300 pt) opens under the text
  cursor of the pane (the rectangle of `firstRect`, the one the input method uses; over the
  line when the screen has no room below). `pytty_app_insert_path_start` gives the folder of
  the shell, or the reason why there is none ("Needs a shell on this machine": a host in
  OSC 7, or `ssh` in front). The reason shows in a note of its own, a label in a borderless
  panel the size of its text that takes neither the keyboard nor the mouse (VoiceOver
  announces it, and it is the window's title). The next key in any pane closes it
  (`TerminalView.keyDown`, and `performKeyEquivalent` for a shortcut, which then runs):
  Escape, Return and Space in the note's own pane only close it, any other key goes on to
  its pane. A click in a pane and another first responder of the note's window (KVO of
  `firstResponder`: a split, the find bar) close it too. The list shows
  the folder, a filter field and the rows of `pytty_app_insert_path_items` (folders first,
  an icon each, the matched characters bold), "Loading…" until
  `INSERT_PATH_READY` for the pane, or the text of a folder that cannot be read. Typed text
  filters (each keystroke asks the core again), Up and Down select, Tab or Right completes a
  file name into the filter (keeping the list open, caret at the end) or goes into a folder via
  `pytty_app_insert_path_complete`, Left goes up (the core reads the folder again), Return types the
  path with `pytty_app_insert_path_commit` (relative to the shell's folder, quoted for the
  shell; at the cursor, the word there stays), Escape or a click elsewhere closes it; each
  close calls `pytty_app_insert_path_end`. With Shift, Option, Command or Control these keys
  edit the query instead; Tab with them does nothing (it would move the keyboard out of the
  field). A click on a row selects it and a double click types it; the field keeps the
  keyboard (the click gives it to the field again). VoiceOver's press of a row selects it
  (its current event may be a key: only a mouse event's click count is read). A path that the core flags (a control character)
  asks first in the sheet of dropped files. The list is a borderless `.nonactivatingPanel`,
  a child window of the pane's window (it moves with it): it takes the keyboard while it
  shows and gives it back to the pane on Escape and Return (not after a click elsewhere,
  which took it), and it never activates the app (with the app in the background, an
  action from a script opens nothing; nor does a pane that is not on screen, in a
  background tab, a hidden or minimized window). Its window
  takes the keys of the list before the field (`InsertPathPanel.sendEvent`), except while
  an input method composes in the field (Return then ends the composition). After each
  batch of core events the list or the note closes when its pane closed or went to another
  window (`paneMayHaveMoved`). `INSERT_PATH_READY` for another pane or a closed list is
  ignored. For VoiceOver the list is "Insert Path", the field "Filter files and folders in
  <folder>", a row a button "<name>, Folder" or "<name>". The menu item is
  disabled when the terminal reported another machine; the start decides the rest.
- **Find in All Panes** (`GlobalFindController.swift`, `find_globally`): a panel with a
  search field, regex and case toggles and a list of panes with their matching lines
  (`pytty_app_search_all`, refreshed on `SEARCH_UPDATED` via `pytty_app_search_results`);
  choosing a match calls `pytty_app_reveal_match`, which focuses the pane, selects its tab
  and scrolls to the line (`ACTIVATE_WINDOW` brings another window front). Escape in the
  search field closes the panel and ends every search.
- **Tab status** (`TabIndicator.swift`). `STATUS_CHANGED` carries the pane's `attention()`
  state (working, done, blocked, error, idle, set by OSC 21337 / 7501 and shell
  integration); the tab shows it as a coloured dot or spinner in its `accessoryView`
  (progress takes precedence). Notifications for finished long commands come from the core
  (`NOTIFICATION`), the frontend times nothing itself.
- **Closing with running programs** (`CloseGuard.swift`, `[window] confirm_close`). The
  core decides: `close_pane`, `close_tab`, `close_window` and `quit` on panes that still run
  programs emit `SHOW_UI` / `PYTTY_UI_CONFIRM_CLOSE` instead of closing. The frontend reads
  the request (`pytty_app_close_request`: which action, how many panes, the foreground
  programs' names), shows "Close this pane? vim is still running." with Close / Cancel as a
  sheet on the pane's window, and answers with `pytty_app_confirm_close`. Every close goes
  through the core: shortcuts, menus, the tab close button and the red close button.
  Quitting from anywhere (Dock, logout) runs the core's `quit`; the app terminates on
  `QUIT`, which is never asked again. Smoke runs log the question and close. With
  `[restore] processes` the core asks at quit only about programs that quitting ends, which
  is usually none.
- **Session restore** (`[restore]`, `enabled` defaults to true, `contents` to false). Every
  window move and resize reports its frame (`pytty_app_set_window_frame`), except in full
  screen: full screen is a state (`pytty_app_set_window_state` when the window enters and
  leaves it), and a window saved in full screen comes back full screen over its normal
  frame (`pytty_app_window_state`, `toggleFullScreen`). Quitting calls
  `pytty_app_save_on_quit` and launch calls `pytty_app_restore_on_launch` (the core's
  `save_on_quit` / `restore_on_launch`, which read `[restore]` themselves), which recreates
  windows, tabs, splits, working directories and (with `contents`) scrollback;
  `pytty_app_window_frame` puts each window back where it was. With
  `window_frame = "default"` it gives no frame, and a frame on no connected screen is not
  used: the window then opens as a new one (configured grid, cascaded), full screen if it
  was. The app stays open when its last window closes, so the core keeps no closed window
  on macOS: only the windows open at quit come back. The hotkey panel's core window is
  opened with `pytty_app_open_hotkey_window`, which marks it as never saved and makes it use
  `hotkey.profile` (also for its new tabs and splits; a change of the profile applies at
  once). Smoke runs set
  `XDG_STATE_HOME` to `PYTTY_STATE_DIR` (to test restore across runs) or a temp directory
  before the core starts, so they never read or write the real state.
- **Programs outlive the app** (`[restore] processes`, default on; the model is in
  [architecture](architecture.md#the-pty-daemon)). `build-core.sh` builds `pytty-ptyd`
  (universal in release) and `bundle.sh` signs it into `PyTTY.app/Contents/Helpers/`;
  `pytty_app_new` finds it there (`Workspace::find_process_daemon`) and enables it, so
  panes run in the daemon and Cmd-Q leaves their programs running for the next launch.
  The app passes the daemon its signed controlling terminal helper (`--ctty-helper`).
  Outside a bundle (`swift run`, unit tests) there is no daemon unless `PYTTY_PTYD` names
  one, and programs end with the app. When the daemon is active with `[restore] processes`,
  the app menu shows "Quit PyTTY (Keep Programs)" and "Quit and End Programs"
  (`quit_and_end_programs`); otherwise it shows "Quit PyTTY". The hotkey panel is not
  saved, so Cmd-Q ends its programs (and asks first when one is busy). The daemon runs in
  its own session, so it is not part of the app for Activity Monitor's Quit or `killall
  PyTTY`; replacing `PyTTY.app` while it runs leaves it alone (`install.sh` moves the old
  bundle away before deleting it, and a running executable keeps its file). When a newer
  build of `PyTTY.app` starts and connects before attaching, the daemon replaces itself in
  place (`POSIX_SPAWN_SETEXEC` + `POSIX_SPAWN_CLOEXEC_DEFAULT`, passing `DaemonState` via an
  unlinked `shm_open` + `mmap` object, ADR 0023), keeping its PID, lock, listening socket,
  responsible PID, and running sessions. The daemon's socket, lock and log
  (`ptyd-v1.sock`, `ptyd-v1.lock`, `ptyd.log`) are in the state directory. At logout
  launchd ends the daemon with the session; panes then come back with new shells.
- **Relaunch to Update** ([core API](core-api.md#relaunch-to-update)). `bundle.sh` writes
  `Contents/Resources/build-info` via `scripts/build-info.sh` before signing `PyTTY.app`.
  `AppDelegate` starts `watchInstalledBuild()` on launch and calls `checkInstalledBuild()`
  when the app becomes active. When a newer build is installed, `UpdateBanner` shows as a
  full-width top bar above the sidebar and panes in every terminal window and the hotkey
  panel (single row on wide windows, wrapping to two or three rows on narrower ones, using
  the standard system font and `.regular` controls; `ConfigBanner` and the waiting-sequence
  indicator shift below it) with "Relaunch to Update", "Dismiss", and "Do not show again
  for this version"; "Relaunch to Update" also appears in the app menu next to Quit. On `relaunch_to_update`, after
  `saveOnQuit()` and `shutdown()`, `Relauncher.spawnWaiter()` spawns a detached `/bin/sh`
  waiter via `posix_spawn` with `POSIX_SPAWN_SETSID` (never `fork()`, ADR 0015) that waits
  for this PID to exit and opens `Bundle.main.bundlePath` with `/usr/bin/open -n`. Minimized
  state, window focus order, hotkey panel state (`waitingHotkeyWindow` / `hotkeyWasShown`),
  and macOS Space assignments (`Spaces.swift`, dynamically loading private CGS symbols via
  `dlsym` and degrading gracefully to the active Space if unavailable or deleted) are
  restored across the relaunch.
  **Privacy prompts (TCC)**: the system holds a process responsible for the privacy requests
  of the processes it starts. In the VM (2026-11-29, the app launched through
  LaunchServices) `sudo launchctl procinfo` gives `responsible path =
  .../PyTTY.app/Contents/MacOS/PyTTY` for the daemon, for a shell it started for the first
  app, for that shell after the app quit and started again, and for a shell it started for
  the second app. A prompt itself was not observed: no TCC request showed in the log of the
  VM, so which name a prompt shows and whether the grant of PyTTY applies are unverified.
  If prompts name `pytty-ptyd` or are denied, the daemon needs the app's usage strings or a
  different launch.
- **Scripting** (docs/scripting.md). `pytty_app_start_ipc` starts the `pytty` CLI's socket
  right after the core is created, so every session gets `PYTTY_SOCKET`; requests run in the
  event poll. `pytty toggle-hotkey-window` and `pytty notify` arrive as
  `TOGGLE_HOTKEY_WINDOW` / `APP_NOTIFICATION`. Smoke runs use a private socket in the temp
  directory and never take over the real one. `build-core.sh` builds the CLI
  (`crates/pytty-cli`, universal in release) and `bundle.sh` signs it into
  `PyTTY.app/Contents/Resources/bin/pytty`; "Install Command Line Tool…" in the app menu
  links it to `/usr/local/bin/pytty` (asking for an administrator password when needed, or
  copying the `sudo ln -sf` command).
- **Entitlements.** Not sandboxed. Hardened runtime with camera, microphone, contacts,
  calendars, location, photos and Apple Events entitlements plus usage strings: TCC attributes
  requests from programs run in the terminal to the app, and without these they are denied.
- **Controlling terminal helper.** macOS `posix_spawn` opens the PTY before `setsid`, so
  pytty-pty starts each program through a tiny exec helper that takes the terminal as
  controlling terminal (`TIOCSCTTY`) and then execs it (Ctrl-C and job control depend on
  it). `bundle.sh` builds `crates/pytty-pty/helper/ctty_exec.c` into
  `PyTTY.app/Contents/Helpers/pytty-ctty-exec` (universal in release) and signs it before
  the app. Inside the bundle `pytty_app_new` hands it to `pytty_pty::set_ctty_helper`
  before anything spawns, so the app never writes pytty-pty's fallback copy to
  `$TMPDIR/pytty-<uid>/`; a missing helper is a startup warning. `scripts/checks.sh`
  checks that Ctrl-C interrupts `sleep`.
- **Licenses.** `bundle.sh` copies `docs/licenses.md` to `PyTTY.app/Contents/Resources`;
  "Acknowledgements" in the Help menu opens it.

## Packaging

- `scripts/bundle.sh release` builds the universal app; `scripts/dmg.sh` packs it with
  `hdiutil` into `target/macos/dmg/PyTTY-<version>.dmg` (HFS+, zlib-compressed): the app,
  a link to /Applications and `Licenses.md`. Only Apple's tools.
- Signing is ad hoc (hardened runtime) by default. `PYTTY_SIGN_IDENTITY` (a Developer ID
  Application identity) signs the helper, the pty daemon, the CLI, the app and the disk image with a
  secure timestamp. With `PYTTY_NOTARY_PROFILE` (a `xcrun notarytool store-credentials`
  keychain profile) `dmg.sh` also submits the image to Apple's notary service, waits and
  staples the ticket. Neither is set up yet; choosing the Developer ID is the owner's call.

## Rust bridge (pytty-ffi)

- Hand-written C ABI: `extern "C"` functions, opaque handles (`PyTTYApp` = the core
  `Workspace`, `PyTTYSurface` = one pane's `Renderer` + `Frame`), plain `#[repr(C)]` data,
  C callbacks with a `userdata` pointer. Ids are the core's `u64`s (0 = none). Strings out
  are valid during a callback or owned (`pytty_string_free`). A panic aborts instead of
  unwinding into Swift. `PYTTY_ABI_VERSION` is checked at launch.
- cbindgen 0.29 (`crates/pytty-ffi/cbindgen.toml`) generates `include/pytty.h`; next to it,
  `module.modulemap` declares the Clang module `PyTTYCore`. The crate is macOS only
  (`#![cfg(target_os = "macos")]`): elsewhere it compiles to nothing, so
  `cargo check --workspace` and `cargo xwin check --workspace` work on every platform.
- `scripts/build-core.sh` builds the static library per target with
  `MACOSX_DEPLOYMENT_TARGET=14.0`, combines the slices with `lipo` and wraps the result with
  `xcodebuild -create-xcframework` into `apps/macos/Frameworks/PyTTYCore.xcframework`
  (git-ignored), consumed as a SwiftPM `binaryTarget`. The staticlib bundles every Rust
  dependency, including the Zig-built `libghostty-vt.a` (x86_64 cross-built by Zig with
  `-Dtarget=x86_64-macos-none`).

## Not done yet (needs core API)

- "New PyTTY Window/Tab Here" Services and opening folders need a working-directory
  parameter for new windows and tabs; removed from Info.plist until then.

## Log and stalls

- **One log.** `Log` (`App/Diagnostics.swift`) writes to the unified log, subsystem
  `com.perkelelabs.pytty`, and to stderr. `pytty_log_install` sends what the core, the renderer and
  pytty-ffi log (`log` crate; the category is the Rust module) to the same place; without it
  those entries go nowhere. Read it with
  `log show --predicate 'subsystem == "com.perkelelabs.pytty"' --last 1h` or Console.
  `PYTTY_LOG_DEBUG=1` adds debug entries. Entries are rare: errors, slow draws, stalls.
- **Main thread stalls.** `StallWatchdog` watches the main run loop: a turn longer than
  250 ms is logged when it ends (`main thread was busy for N ms (last: ...)`), and one that
  lasts 2 s is logged while it still goes on (a deadlock never ends), with what the main
  thread was doing if it was named (`Log.timed`: core events, closing a pane). Its thread
  wakes once a second.
- **Render threads.** The renderer logs a wait over 100 ms for a drawable and every frame
  skipped because none came within a second; `pytty_surface_draw` logs a draw over 250 ms.
- **The main thread never waits for a draw.** `pytty_surface_resize`, `_reload_font`,
  `_redraw` and `_metrics` take small locks of their own, not the lock a draw holds (a draw
  may wait a second for a drawable). A closed pane's surface is freed on its render thread
  (`PaneRenderer.detach`), again without waiting. A frame skipped for want of a drawable is
  drawn again on the next refresh, so a resized pane never keeps an older frame.
- **Tests.** `checks.sh` (`close-under-output`) splits and closes panes while a pane
  prints, then reads the app's log and `frames:`. The VM's window server always has a
  drawable free, so the check also runs with `PYTTY_DEBUG_DRAWABLE_DELAY_MS=1300` (debug
  builds: the first drawable of each new size comes that much later, longer than a draw
  waits), which makes the draw after every split and close skip its frame on purpose: the
  idle panes must still end up with frames of their new size and the main thread must not
  wait meanwhile. pytty-ffi's `main_thread_calls_do_not_wait_for_a_draw` holds the draw
  lock and calls what the main thread calls (the debug timeline that `until:` polls too).

## Verifying (debug builds)

**Hard rule: test runs never take the keyboard.** The user works on the same Mac; a test
window that becomes key receives their real keystrokes. With `PYTTY_DEBUG_SCRIPT` set
(debug and automation builds only) `FocusPolicy` makes the app an `.accessory` app before
any window exists, never calls `activate()`, shows windows with `orderFrontRegardless()`
(never `makeKeyAndOrderFront`), and exits with code 3 the moment the app becomes active or
one of its windows becomes key (a non-activating panel made key takes the keyboard with no
activation notification, so `NSApp.isActive` and `NSApp.keyWindow` are also polled every
0.1 s).
Its windows float above the user's apps (an inactive app's windows are otherwise ordered
below the active app's, and a covered window presents no frames) and ignore the mouse, so a
click on a test window that popped up over the user's work goes through to what is behind
it instead of activating the app (`FocusPolicy.shield`). Input comes only from the script
(synthesized events sent to the window), never from real events. `scripts/smoke.sh` also
compares the frontmost app (`lsappinfo front`) before and after the run and fails if it
changed, or with `PYTTY_SMOKE_USER_SWITCHES=1` (the benchmarks, which run for minutes) only
if PyTTY is frontmost, since the user switching between their own apps is not a leak. When
no app is active (`loginwindow` frontmost: a session that just logged in, or the frontmost
app quit and nothing took over, as when `vm.sh` ends the apps restored at login), macOS
makes the first app that shows a window active and that window key, an accessory app too;
`smoke.sh` then activates Finder first and waits for it (this was the intermittent "focus
stolen" of a first VM run). Every
code path that shows a window or activates goes through `FocusPolicy`; never launch test
runs with `open`.

**Keyboard runs** test what only a key window shows (the Insert Path list taking the
keyboard, its field, focus going back): with `PYTTY_SMOKE_KEYBOARD=1` (only the value 1,
for the app and `smoke.sh`) a smoke run in the VM
is an ordinary `.regular` app whose windows become key and which activates
(`FocusPolicy.keyboard`, `takesFocus`), and the focus guard is off. Only inside a virtual
machine, where nobody types: the app checks `kern.hv_vmm_present` itself and ignores the
variable elsewhere, and `smoke.sh` refuses it there, also with `PYTTY_ALLOW_HOST_GUI`. macOS
turns down the activation of an app started in the background (`NSApp.activate()` and
`NSWorkspace.openApplication` on itself did nothing), so `smoke.sh` runs `open -a` on the
bundle once Launch Services lists the app's pid (`lsappinfo find pid=`; earlier, `open`
would start a second app), again while it fails (error -600 right after the check-in; it shows
only the error of the last try), and the script waits with `until:key:<window class>`. Its keys
go through `NSApp.sendEvent` to the key window (`apptype:`, `appkey:`), as the window server
delivers them; `ui-ax click` clicks through the window server; `focus:` writes who has the
keyboard. `smoke.sh` does not compare the frontmost app after a keyboard run.

The agent environment has no Screen Recording permission, so `screencapture` fails. Debug
builds accept `PYTTY_DEBUG_SCRIPT`, one step per line (`DebugAutomation.swift`): `core:<id>`
(perform a core action on the focused pane), `action:<selector>`, `type:<text>`, `enter`,
`escape` (to the visible Find in All Panes panel, else the visible command palette, else the
terminal window), `ctrl:<letter>`, `ime:<text>` / `commit:<text>` (drive NSTextInputClient like an input method),
`drag:x1,y1,x2,y2`, `hover:x,y` / `cmdclick:x,y` (Cmd link hover and click, view points),
`wheel:<lines>`, `click:<pane>:<fx>,<fy>` (a click at that fraction of the pane's terminal,
through the window's hit testing; a negative `fy` lands in its title bar), `bar:pin` (click
the focused pane's pin button),
`bar:hover:<pane>:<fx>,<fy>` / `bar:drop:<pane>:<fx>,<fy>` (drag the focused pane's title bar
over that pane, at a fraction of its size, or drop it there; a real drag session would
follow the real pointer, so these call what the dragging destination calls), `native:tabout|merge|tofront|nexttab` (native tab bar
gestures), `clip:<text>`, `pbdump:<file>`, `resize:<w>x<h>`, `wait:<s>` (only for what is
about time itself), `until:<condition>` (wait for it, checked every 50 ms; after 20 s the
app exits with status 5 and logs the condition and the focused pane's screen: `prompt` the
focused pane drew its first text, `text:<text>` its screen contains the text, `panes:<n>`
n panes that each drew their prompt, `windows:<n>` n core windows with the hotkey panel,
`tabs:<n>` the focused pane's window has n tabs, `log:<text>` / `logs:<n>:<text>` one or n
lines of what `notifications:` writes contain the text, `sheet:<text>` a sheet on a window
has a text that contains it, `nosheet` no window has a sheet, `agents:<n>` the agents list of the focused window has n rows, `palette:<text>` a row of the
palette or the activity list has it in its title or subtitle, `nopalette:<text>` no row has
it, `path:<text>` a row of the Insert Path list has a name that contains it (`path:` any
row), `key:<class>` the app is active and its key window is of that class (a keyboard
run); a script that
starts with `until:` starts at once instead of after 1 s), `snapshot:<png>`
(the app captures its own window and its sheet with ScreenCaptureKit, which gives a process its own
windows without the Screen Recording permission, macOS 14.4 or later; in full screen the whole
screen with AppKit's bar of the title and the tabs, a window of its own; the next step waits
for the file; in a busy VM the capture can show a frame older than the pane's last), `layout:<txt>` (core windows and
tabs next to the native tab order, where a pinned pane's view is, and for each pane on
screen its frame, title bar, pin button, terminal frame, grid, the address of its view and title; the spaces with their tab ids, the space on screen and the sidebar: shown, saved and shown width, the tab that hosts it), `screens:start` / `screens:<txt>` (record the text of every frame each pane presents from then on, then stop and write it: per frame `pane <n> frame <ns>` and a `|<row>` line per row; `checks.sh` requires every frame of a synchronized repaint to be complete), `frames:<txt>` (per pane the view's size and the size of the last frame presented, in device pixels; `checks.sh` closes panes under output and requires them equal, no skipped frame and no blocked main thread), `notifications:<txt>` (what would have been posted, removed (`withdraw <identifier>`) or
opened; smoke runs never post, nor open a URL or file in its default app; the removals also go to stderr as `pytty smoke: withdraw ...`), `reveal:<n>` / `reveal:hotkey` (a click on a notification of pane n, or of the hotkey window's pane), `hotkey:hide` (slide the hotkey panel out), `ax:<txt>` (the
focused pane's accessibility attributes), `searches:<txt>` (every pane with a search and its
match count),
`find:<pattern>` / `findregex:<pattern>`, `findbar:<txt>` (the find bar of the focused pane: its size, opacity, shown controls, and whether the core says the match is under it), `findclick` (a click in its field), `findall:<pattern>` (Find in All Panes),
`palette:<query>` (snapshots capture the palette), `activity:<query>` (the same for the
activity list), `paletterun` (run the selected row of the palette), `paletterows:<txt>` (its
rows: `title | subtitle | shortcut`, `(disabled)`, `* ` before the selected one),
`paletteselect:<row>` (select a row, as the arrows do), `pathquery:<text>` (the query of
the Insert Path list, as typing sets it), `pathkey:<tab|right|left|up|down|enter|escape|space|x>`
with modifiers as in `key:` (`shift+tab`; a key down sent to the list's panel, as AppKit
sends it while the panel is key; the note takes no keys, `type:`, `enter` and `escape`
reach it in the pane), `pathrows:<txt>` (the list: `shown true|false pane <pane>` (`-` when
it is closed), `folder <directory>`, `query <query>`, `size <w>x<h>` of the list's or the
note's panel, `responder <class>` of the list's panel (`_SystemTextFieldFieldEditor`: the
field has it), then
`reason <text>`, `loading`, `failed <text>` or a row per item, `* ` before the selected
one, `/` after a folder, the matched characters in `[brackets]`), `apptype:<text>` and
`appkey:<key>` (as `type:` and `pathkey:`, through `NSApp.sendEvent` to the key window, as
the window server delivers keys: for keyboard runs; Control with a letter types its control
character), `appdown:<key>` / `apprepeat:<key>` / `appup:<key>` (only the press, one key
repeat or the release, each to the window that is key then: a held key),
`inputsource:<id>` (enable and select an input source of the system, such as
`com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese`; `inputsource:` selects the one from
before again; only in a keyboard run), `focus:<txt>` (`active true|false`,
`key <class of the key window>`, `responder pane <id> | <class>`, then `window <id> selected <tab> order <n>` for each window: its selected native tab and its place front to back), `key:<chord>` (a shortcut such as
`cmd+shift+i` or `cmd+2` pressed and released: modifiers `cmd`, `shift`, `alt`, `ctrl` and
a letter or digit; each event is dispatched as `NSApplication.sendEvent` dispatches a key
equivalent: the focused pane's window (`performKeyEquivalent`), then the main menu's own
`performKeyEquivalent` (AppKit matches, validates and sends the item and flashes its menu bar
title), else the window's `keyDown`; the log of `notifications:` gets what the menu reported
(`NSMenu.willSendActionNotification`): `key <chord> press: menu <item>`, `... : menu (no
action)` (a disabled item matched), `... repeat: held` (the window swallowed it before the
menu) or `... : view`, and `menu tracking <title>` for a menu that opened. A smoke run has no
key window, and `NSApp.sendEvent` drops key events without one; no window of an inactive app
becomes key, and a non-activating panel that does makes the app active and takes the
keyboard. So the step calls the three itself and, while the menu runs, aims the items without
a target at the window's responder chain, where AppKit would send them with the window key),
`hold:<chord>` (the same held down: the press and three key repeats), `chooser:<txt>` (the
broadcast chooser a held shortcut asked for, in the format of `menu:`; empty when none),
`chooserrow:<title>` (pick the chooser row whose title contains this), `latency:<n>:<path>`, `wakedraw:<0|1>`,
`launch:<path>`, `newpane:<action>:<path>`, `switch:<action>:<path>`,
`scroll:<points>:<n>:<path>` (timings, docs/performance.md), `settings:<section>` (snapshots then capture the
Settings window; `settings:close`), `setconfig:<key>=<literal>`, `problem:<txt>` (config
banner state: text, the banner in each terminal window and in the hotkey panel, the labels of its two buttons), `bannerfix` / `bannermore` (press them), `alert:<txt>` / `alertpress:<title>` (the sheet that asks before a fix: read it, press a button), `alertfield:<text>` (type into the text field of the sheet, as Rename Space has), `sidebar:<txt>` (the rows of the sidebar of the focused window, then the rows of its agents list, or `agents none`), `sidebarclick:<n>`, `agentclick:<n>` (the same on row n of the agents list), `sidebarmenu:<n>:<txt>` / `sidebarpick:<n>:<title>` (the menu of row n, as a right click gets it: read it, choose an item), `sidebardrag:<from>:<to>` (drag a row onto another; the click and the drag are mouse events to the window, which hit-tests them), `sidebarwidth:<pt>` (drag the grip there), `problems:<txt>` / `problemfix:<n>` (the rows of the Problems page, and the fix button of a row), `settingssearch:<query>` (type into the search field of the Settings sidebar; empty clears it), `settingsrows:<txt>` (the rows the sidebar shows: `page <id> | <title>`, or for a result `option <key> | <title> | <section>`), `settingsrow:<n>` (click row n of the sidebar; on the selected row it leads there again), `settingskey:<escape|up>` (press the key in the list of the sidebar), `window:<title>` (snapshots capture that window), `menu:<txt>` (the main menu and the focused pane's context menu, with enabled and checked states), `target:hotkey` / `target:default` (aim `type:`, `enter` and `ax:` at the hotkey panel, or back), `windowinfo:<file>` (frames, full screen state, whether it is on the macOS Space on screen and the visible frame of the screen of each window, and the frame of the indicator of a key sequence that waits with the content area of its window, on the screen), `texts:<file>` (the title and the text fields of each visible window, such as the About panel), `setframe:x,y,w,h` (set the frame of the focused window, in points, and post a move notification), `fullscreen` (toggle full screen of the focused window), `openprofile:<new_tab|new_window>:<name>` (the profile item of the Shell menu for the focused pane), `menuitem:<Menu>><Item>` (click that menu item by its titles, for example `menuitem:Shell>New Tab with Profile>work`), `import:iterm2` / `import:offer` / `import:details` / `import:skipped` / `import:apply`
(into `PYTTY_CONFIG`), `options:<txt>` (what the Settings window shows: its tabs, the hotkey
problem, the installed editors, the option that a page last led to with the number of leads
(`revealed:`), and the value, choices and note of each option of the selected tab;
`settings:` with no section selects General), `record:<shortcut>` (click the
Settings page's shortcut recorder and press the keys; `record:escape`, `record:backspace`),
`recordshortcut:<shortcut>` (the same with the first Add Shortcut recorder),
`recordsequence:<shortcut> <shortcut>` (the same with the first Add Sequence recorder and
two keys),
`pick:<title>` (choose that item of a Settings pop-up through its open menu),
`appearance:dark` / `appearance:light` (the app's appearance; empty: the system's),
`field:<text>` (type into the tab's first editable field and press Return),
`choose:<path>` (click the button right of that field, the editor's "Choose…", with the
Open panel skipped), `openpanel:<path>` (the next Open panel is skipped and returns the path, for a
"Choose…" that `ui-ax` presses), `hotkey`, `quit` (quits and ends the programs in the panes, as
`quit_and_end_programs` does, so a run leaves no shell and no pty daemon behind) and
`quit:keep` (quits as the user does: with `[restore] processes` the programs keep running
for the next run with the same `PYTTY_STATE_DIR`). After a step that changes something the
next one comes 0.3 s later; after one that only writes down state (`layout:`, `ax:`,
`options:`, `problem:`, `menu:`, `chooser:`, `settingsrows:`, `pathrows:`, `focus:` ...) at once.
`PYTTY_TRACE_EVENTS=1` logs every core event.
`PYTTY_CONFIG=<file>` points the app at a test config
instead of `~/.config/pytty/config.toml` (never edit the user's config in tests). `scripts/smoke.sh`
runs a script file (or stdin) against the debug app, in the VM through `vm.sh`
([GUI runs in the VM](#gui-runs-in-the-vm)):

```sh
apps/macos/scripts/vm.sh smoke - <<'EOF'
until:prompt
type:printf '\e[1;31mred\e[0m 你好 🙂\n'
enter
until:text:red
snapshot:/tmp/pytty.png
quit
EOF
```

`scripts/checks.sh` runs smoke scripts with assertions (a private config and state
directory for the run) and fails on the first broken behaviour, e.g. Ctrl-C (`ctrl:c`) not
interrupting `sleep`. It also checks session restore (the hotkey panel and a closed window do
not come back), the profile choosers, the Profiles tab and the hotkey problem of Settings
(`options:`), the title of the Settings window on each path that selects a tab (`windows:`),
the version of the About panel against `pytty --version`, `status` and `doctor` (`texts:`), the
editor chooser and the shortcut recorder, a `terminal.command` that cannot start, and the
activity list (`activity`: the four ways that open it, its groups, the selected row when
rows move or leave and when the list becomes empty, Return to a pane and to a notification;
`paletterows:`), and the search of the Settings window (`settings-search`: the order of the
core's golden test for "scroll", "quake" and "link", the page rows for "keyboard" and "link",
two clicks on a result, Escape in the list, a query of only spaces, a page chosen from
outside the sidebar, an empty field, and "font size" on the Keyboard Shortcuts page through
`ui-ax`), and Insert Path and Paste Escaped (`insert-path`: the two Edit menu items after
Paste with cmd+ctrl+v and cmd+ctrl+i; in a folder of names with a space, `'`, `$` and a
control character, the list through the shortcut, a query, Tab and Right completing a file
name into the filter (keeping the list open) and going into a folder,
Left up, Return types the quoted path relative to the shell's folder, which `printf` shows
as one argument; Escape closes; a control character in a name or a newline in the
clipboard asks first and Cancel types nothing; Paste Escaped of `it's $5 & more`; with
`ssh` in front (a copy of sed) the note gives the reason in a window named by it and the
size of its text after a list; a click in the pane, a split (another first responder) and
a key in the other pane close it, and that key reaches its pane; Escape, Space and Return
only close it and a letter closes it and reaches sed; a remote folder in OSC 7 disables
the item; `pytty perform insert_path` from a pane in a background tab opens nothing; the
list closes when its pane goes to another window (a drag of its title bar) and when it
closes; `pathrows:`), and the same with the keyboard (`insert-path-keyboard`, a keyboard
run: the list takes the keyboard into its field and filters, Escape and Return give it back
to the pane, Shift+Tab keeps it in the field; `ui-ax labels` reads "Insert Path", the
field's and the rows' names, and `ui-ax axpress` of a row selects it; a click selects a
row and the field keeps the keyboard, a double click types it; the note takes no keyboard and Escape there reaches no program; in
the hotkey panel the list keeps the panel shown and gets the field focused, Escape gives
the keyboard to the panel's pane, the hotkey hides the panel with its list; `open -a
Finder` closes the list and PyTTY stays inactive; skipped outside the VM). Not checked: the place at the cursor
and what VoiceOver says when; `windowinfo:` and `snapshot:` after `window:Insert Path`
show the place in a smoke run. The
check `programs-outlive-app` quits with `quit:keep` while a program waits for input, starts the app again with the same state directory and
requires the same shell pid, the screen as it was and the program still answering; then
that closing a pane ends its program, and that no shell and no pty daemon is left after
the final `quit`. Smoke runs get a pty daemon of their own, because its socket is in their
private state directory.

Checks look at what reaches the screen where they can, not only at state. `sync-repaint`
repaints a whole history under synchronized output in three panes at once (as Claude Code
does: hold, title, clear screen and scrollback, 2000 lines in 1 KiB writes, release; 300
times) and requires every frame each pane presented (`screens:`) to show one repaint
complete; without the hold recorded under the terminal lock it fails in 6 of 6 runs (one to
four partly painted frames per pane each run). `held-shortcuts` holds cmd+2 and requires
that the main menu, dispatching the key equivalents itself, sends no action and opens no
menu after the first press; with the window's check for held shortcuts removed every repeat
sends Select Tab 2 again.

Each check is a function `check_<name>`, registered with `check <group> <name> [<needs>]` in
the order of the full run. `vm.sh checks` runs all of them (77 checks; all passed in 453 s on 2026-12-05, 454 s earlier that day; 76 in 436 s, 75 in 413 s and 74 in 410 s earlier that day, 73 in 398 s on 2026-12-01, earlier that day
the 67 other than `close-under-output`, which failed on `main` too, passed in 360 s, the group
`links` in 30 s; 66 checks in 374 s on 2026-11-30, 633 s the day before: the `editors` and `round2` groups took 2 min together,
7 min while System Events walked the accessibility tree);
`vm.sh checks <name|group>...` runs only those, in the order of the full run and with the check they need
first (`title-bars-always` needs `title-bars`), so fixing one check costs one VM run of
seconds, not the suite: `vm.sh checks --list [<name|group>...]` names them without the VM.
The groups are `main` (`checks.sh`), `round2`, `problems`, `editors`, `links`, `keys`, `navigation` and `agents` (the files below).
Each check prints its time (`checks: [ctrl-c] 4 s`); a failure names the check. The full run
keeps the config file and the state directory from one check to the next (session restore
brings back what the check before left, unless the check removes it); a selection starts
from an empty config and state. A check waits with `until:` for what it needs (the prompt,
the output of a command, a new pane, tab or window, a notification) instead of a fixed
`wait:`, which stays only where time is what is checked (a program that ends after 4 s,
nothing posted within 2.5 s), where an animation runs, and where nothing observable marks
the moment (a config reload, `sleep` started); those carry a comment.

`scripts/checks-problems.sh` (group `problems` of `checks.sh`) checks the config problems:
three problems in the banner of the windows and the hotkey panel,
the fix button and its confirmation, a syntax error, Reset of a skipped value and the
Problems page. Its configs that open the hotkey panel set `[hotkey] shortcut` (the default
is empty, issue 11).

`scripts/checks-editors.sh` (group `editors`) checks the editors of issue 13: a trigger and a link rule added (with the core's problem text
and Save off for a broken regex), moved, changed and removed (the question's Cancel keeps it),
a second and a third shortcut (`recordshortcut:` on the Keyboard Shortcuts tab) and the removal of
one, environment variables on Terminal and on a profile, and the automatic switching rules of a
profile. In a sheet "Save" is the last
button; the buttons of an `NSAlert` are in screen order (Cancel first).

`scripts/checks-keys.sh` (group `keys`) checks the key sequences of the default prefix
`ctrl+f` (issue 51). Four keyboard runs (skipped outside the VM) press each key of the prefix
table and require that `cat -v` in the pane gets none of them; hold keys (`appdown:`,
`apprepeat:`, `appup:`); end the wait with a click, a click in the find field, another app and
a paste; go between two panes, two tabs, two windows and the hidden hotkey panel with Last
Focused Pane, also after a click that activates a window; and repeat some of it with the
Japanese input method (`inputsource:`, set back after the run; its keys come from
`ui-ax keys`). The other checks hold a second key with `hold:` (its repeats stop at the
window, not in the menu bar), check Settings > Keyboard Shortcuts (Key Sequences),
the problem of a shortcut on the prefix, Send Prefix Key in the Edit menu and the sequences on
the Keyboard Shortcuts page (`recordsequence:`).

The check `tmux-spaces` (group `main`, a keyboard run, skipped outside the VM) runs
`tmux -CC` with two spaces: a new tmux window opens in the space of its client while the
other space shows, and gets its tab window when its space shows; the palette gives Move Tab
to Space "Not for a tmux tab"; Close Space detaches the client, and tmux keeps its windows.
It needs tmux in the VM, which the base image does not have: install it once over ssh
(`brew install tmux` as admin, at the address of `tart ip pytty-vm`).

Two more keyboard runs of group `main` check spaces with what a smoke run cannot do.
`spaces-tab-drag` drags a native tab with the mouse (`ui-ax drag`) from a window with two
spaces, where the tab is the only one of the space on screen (Show Tab Bar; the check removes
the default that AppKit keeps for it), to the tab bar of a window with two spaces: the tab
goes into the space on screen there, the space it left closes, its window shows the other
space (two tabs, the second one active and selected) behind the other window, which keeps the
keyboard (`focus:`), and the pane keeps its view (the same address in `layout:`), its text and its program. `spaces-fullscreen`
takes a window with two spaces and two tabs to native full screen (`fullscreen`): the window
fills the screen below the tab bar, the sidebar keeps its width, a full-screen program ends
at the size of full screen, gets one resize per toggle of the sidebar and ends at its first
size out of it (a toggle of full screen gives it two resizes each way: AppKit takes the title
bar and the tab bar away before the frame grows, and brings them back before it shrinks),
and the indicator of a waiting key sequence shows
8 pt from the top right of the content, below the tab bar (`windowinfo:`). AppKit's bar of
the title and the tabs in full screen is a window whose frame covers the top 72 pt; its
title part is clear while the pointer is not at the top edge, so frames do not tell what it
covers: a `snapshot:` in full screen shows it.

The check `older-build` runs only with `PYTTY_OLDER_APP`, the path of a PyTTY.app of
another build, which `vm.sh` copies to the same path in the guest: the current build leaves
two spaces with a program in each (`quit:keep`), then that build starts with the same state
directory, and must show all tabs in one list with the same programs, which still read. For
a build from before the space UI (main at 6707380, before the app set
`pytty_app_set_shows_spaces`): `git worktree add --detach <dir> 6707380`, then
`apps/macos/scripts/bundle.sh` there, and
`PYTTY_OLDER_APP=<dir>/target/macos/app/debug/PyTTY.app apps/macos/scripts/vm.sh checks older-build`.
The pty daemon of the first build serves the second one: their protocol has the same major
version (`ptyd-v<major>.sock`).

`scripts/checks-agents.sh` (group `agents`) checks the agents list (issue 51, part 5) with a
link named `claude` to `sleep` (ADR 0034) and programs that report with OSC 7501 and
OSC 21337: "No agents", a row that goes when its
program ends, the headings with two spaces and two windows, the state, subtitle, label and
tool tip, a click that shows a hidden space of another window and the hidden hotkey panel,
Next and Previous Agent of the Window menu across windows with no terminal window key
(as with Settings in front), Order of agents and Agents of. A keyboard run uses
Next Agent of the Window menu and ⌥⇧↑, a click through the window server and VoiceOver's
press on rows (`ui-ax click`, `axpress`); a settings run uses Settings > Sidebar, and a
program added there with Add Program makes an agent pane.

The group `navigation` of `checks-keys.sh` checks navigation mode (issue 51, part 6) in keyboard
runs. `navigation-keyboard`: prefix+w starts the mode also with one space (the sidebar
shows, and hides at the end); there `j`, other keys, text with no key, Tab and Shift+Tab do
nothing; Esc and Ctrl+[ end it; with three spaces Up, Down, `k` and `j` move, a new press
wraps at the ends and a held key stops; Enter and a digit go to their space; ⌃1 and
prefix+v run and end the mode, and so do a click in a pane, another app and a click on a
row; a held Enter, digit, Esc and prefix+w reach no program (`cat -v` in each space); the
mode takes the keyboard from the find field; the log has each announcement.
`navigation-input-method`: `j`, `k` and a digit through the window server go to the mode, not
to the Japanese input method. `navigation-key-window`: with `navigation_follows`, a space
change that makes a new tab window key (one tab, then three tabs with the last on screen)
ends neither a key sequence that waits after it nor the mode, nor a wait in the mode, and
Esc shows the start space and pane again. `navigation-agents`: Tab and Shift+Tab go from
the space on screen to the agent row (a link named `claude`) and back, VoiceOver gets the
`accessible_label` of the agent row, not again when the title of the agent changes, and Enter
on it goes to the pane of the agent. `navigation-resize`: a full-screen program (a Perl script
that prints `stty size` at each SIGWINCH) gets one resize of the size of the grid at the
start and one at the end, in a window with one space (two resizes close together can come as
one signal; nothing logs a resize of the PTY to count instead). `navigation-voiceover`: with
VoiceOver on in the guest, `j`, `k` and a digit through the window server go to the mode, and
it posts its announcements (the log of the app); the keys wait 3 s, because VoiceOver drops
the keys of its first seconds. It changes the guest: it mutes the sound first (`set volume output muted true`; the
VM plays on the speakers of the host, and the guest stays muted), sets
`com.apple.VoiceOverTraining doNotShowSplashScreen` while VoiceOver runs, and at the end,
also after a failure of the app and when `checks.sh` exits early (Ctrl-C, the time limit),
quits VoiceOver, sets `com.apple.universalaccess voiceOverOnOffKey` to false (else VoiceOver
starts again at the next login) and removes the default again; before each run `vm.sh` quits
a VoiceOver that a run left on and does the same to the two defaults. What VoiceOver
says is not checked: its AppleScript (`content of last phrase`) needs an Automation grant
that the image does not have, and with the grant (tried on 2026-12-11) it gave no phrase
(a time-out, or error -1728).

`scripts/checks-links.sh` (group `links`) checks what opens a link: Cmd-click on a folder (Finder
opens it), an app and a link to an app (Finder selects them, the app does not start), a file of a
"File manager" rule, a file of a "System Default" rule, three programs that do not start (a
rule's program that is missing, `links.editor = "nosuch"`, `open -a "No Such App"`) with their
sheets, and two failures that come while no sheet is shown, whose sheets show one after the other. On Open Links (Links page): add, another kind of link (the list changes, a
program of the old list goes, a typed command stays), a program that is missing, an app that the
user chose (the sheet keeps its values), remove.

`scripts/checks-round2.sh` (group `round2`) checks the settings round 2: the list rows, the Profiles tab with its sheets and Reset, "Manage
Profiles…", the profile menus and items, the window size with timestamps, a command that
ends at once, `close_on_exit`, quit and restore, the palette's profile items and the frame of
the hotkey window. The Settings controls are SwiftUI views that no debug step reaches (their
buttons have no names in the accessibility tree), so `scripts/ui-ax.swift` (a command line
tool that `vm.sh` builds on the host and copies to the guest, like `vm-display.swift`; a host
run of `checks.sh` builds it itself) presses and types in them through the accessibility API
(`dump`, `press`, `type`, `set`, `toggle`, `items`, `pick`, counted by place among the controls
of one role, without the sidebar's rows and its search field; `pages` lists each sidebar row or toolbar item and
whether it lies inside the window and the visible part of its scroll view, for `settings-pages`
(no hit test: the windows of smoke runs ignore the mouse); it finds the window by its
accessibility identifier `pytty-settings`); AXPress and AXConfirm do not take the keyboard focus.
`labels <window title>` lists the role and the name (AXDescription, else AXTitle) of each
element of another window that has one, as VoiceOver names it, `axpress <window title>
<name>` presses it as VoiceOver's VO-Space does, and `click <window title> <name> [2]`
clicks (or double-clicks) its middle through the window server, for keyboard runs
(`insert-path-keyboard`); `drag <window title> <name> <window title> <name>` drags with the
mouse through the window server from the middle of the first element (not a window) to the
middle of the second, down out of the first one's bar first (a native tab into another
window's tab bar, `spaces-tab-drag`); `keys <chord>...` presses keys through the window server, so that an
input method gets them as from a keyboard (it does not get the app's own events of `appkey:`;
`key-sequences-input-method`); `click`, `drag` and `keys` refuse to run outside a virtual machine. It fetches a page's tree in
one pass (each element's attributes in one request, a page in about 0.2 s, where System Events
took 2 to 9 s), waits (30 s at most) for the Settings window and for its tree to hold still,
and returns from an action once the window shows its effect: the tree changed and held still
again (an action that shows nothing is waited for 2 s and noted on stderr). The Settings write
the config file while they handle the action, so a check reads it right after, with no fixed
sleep. On the Keyboard Shortcuts page it reads only the visible rows of the list, because the list
has a row for each action and a read of all rows took 6 to 14 s on a runner of the CI: a check that
needs another row types in the Search field of the page first. When the wait for the window to hold
still takes more than 1 s, stderr has the number and the time of the reads, the number of elements
and, for this page, if the read used `visible rows` or `all children` of the list. The wait after an
action is not noted this way. `checks.sh` keeps a page's dump until the next action (`dumped`, `texts`, `axs`). The places
are indexes, so a control added to or removed from a Settings page moves the indexes of the
controls after it: correct the `ui` calls of `checks-round2.sh`, `checks-problems.sh`,
`checks-editors.sh` and `checks-links.sh` for that page in the same change. The app waits for
the driver with `mark:` and `waitfile:`. Not scriptable without focus or a display: a window
in full screen outside a keyboard run (the transition activates the app), the slide of the hotkey panel (the VM
does not animate it), a move or resize by the user (the delegate calls are only
simulated with `setframe:`), and a click on a row of the command palette or the activity
list: the panel of a smoke run is not key, so a click sent to it (`NSWindow.sendEvent`, or
`mouseDown` of the row's view) does not reach the row's `onTapGesture` (tested on
2026-12-05); those clicks are tested by hand in a run that is not a smoke run. The VM has one screen, so the hotkey panel next to another
screen is by hand on real hardware (`HotkeyGeometryTests` has the logic): with a second
screen above or beside the primary one (System Settings > Displays > Arrange), set
`hotkey.screen = "primary"`, `animation_ms = 400` and `shortcut = "ctrl+grave"`; at
`position = "top"` the panel must show at once, not slide in from the screen above (check
the other edges that touch the other screen: `left`, `right`, `bottom`), and from an edge
that no screen touches it slides. Then set `hotkey.screen = "pointer"` and
`hide_on_focus_loss = false`: show the panel with the pointer on one screen, click
another app so that the panel is visible but not key, move the pointer to the other
screen and press the shortcut: the panel must jump to that screen, not fly across.

No window is ever key in a smoke run: cursors draw hollow and menu items validate as
disabled.

## GUI runs in the VM

Test windows never appear on the user's screen: every GUI run (`smoke.sh`, `checks.sh`,
`bench.sh`, `latency.sh`) happens in `pytty-vm`, a headless [Tart](https://tart.run) macOS
VM (`tart run --no-graphics --vnc --no-audio`: no window and no sound on the host). The scripts refuse to run on the host (`host-gui-guard.sh`:
`sysctl kern.hv_vmm_present` is 1 only in a VM) unless `PYTTY_ALLOW_HOST_GUI=1`, which is
set only with the user's OK.

```sh
apps/macos/scripts/vm.sh smoke steps.txt     # or: ... | apps/macos/scripts/vm.sh smoke -
apps/macos/scripts/vm.sh checks
apps/macos/scripts/vm.sh bench               # BENCH_PHASES=N ..., any PYTTY_* env is passed on
just macos bench                             # the same
just macos bench-vtebench                    # only phase V (vtebench)
apps/macos/scripts/vm.sh latency [samples]
apps/macos/scripts/vm.sh --no-build checks   # reuse the last bundle
apps/macos/scripts/vm.sh paths steps.txt     # the files a smoke run copies back (no VM)
PYTTY_APP=/path/PyTTY.app apps/macos/scripts/vm.sh bench   # another build, for before/after
```

`vm.sh` builds PyTTY.app on the host (`bundle.sh debug` for smoke and checks, `bench` for
bench and latency; the guest has no Rust, Zig or Xcode), boots the VM if it is not running,
and syncs the bundle, `apps/macos/scripts` and the core's test fixtures to the same path in
the guest, so the scripts and absolute paths in step scripts work unchanged. For a bench
with phase V, it also builds vtebench on the host with `scripts/vtebench.sh build` into
`target/macos/vtebench` (git and cargo; the first run needs the network; the guest has
neither), and copies the binary, its workloads and `scripts/vtebench.sh` to the same path in
the guest. It runs the
script over ssh in the Aqua session of `admin` (uid 501), the user the image logs in
automatically: `sudo launchctl asuser 501 sudo -u admin env HOME=... <script>`, so the app
gets that session's window server, pasteboard and System Events, as when started from the
Dock, and its windows open on the VM's own display only. Output
goes to `target/macos/vm/<time>-<mode>/` (`run.log`, `vm.txt`, the bench or latency result
directory, and every file the steps of a smoke script write, such as `snapshot:` and `ax:`
paths, under `files/`). Those smoke files are also copied to their own paths on the host, so a
VM smoke run is a drop-in for a host one. Only the absolute paths of steps that write a file
(or that `waitfile:` waits for) count, never text in `type:` and the like: stale copies of
those are removed in the guest first. `vm.sh paths steps.txt` lists them without a VM. A
per-VM lock (`/tmp/pytty-vm-<vm>.lock`) queues runs, a wall-clock limit (`PYTTY_VM_TIMEOUT`
seconds; 15 min for smoke, 30 for checks and latency, 90 for bench) ends stuck ones, one shared ssh connection per run keeps it fast (a smoke run
takes about 7 s once the VM is up; checks took 15 min on a loaded host, 2026-11-29), and notification banners
(`vm-clear-notifications.applescript`), system dialogs, windows restored at login and a
VoiceOver that a run left on are cleared first. `PYTTY_VM=<name>` uses another VM; `PYTTY_VM_STOP=1` shuts it down afterwards.

Display: before each run `vm-display.swift` (built on the host) sets the guest's display to
a fixed mode, by default 1504x940 points at 2x (3008x1880 pixels), 60 Hz, close to a 14-inch
MacBook Pro's default; `PYTTY_VM_DISPLAY=<w>x<h>` picks another 2x mode. The VM display
offers 60 Hz only (no ProMotion), and render cost scales with the window's pixels, so the
mode is part of every result (`vm.txt` and the run's first line name it). To look in, open
the printed `vnc://<ip>` (the guest's own Screen Sharing, admin/admin); not during bench or
latency runs, since screen sharing costs the guest CPU. The same tool then moves the mouse
to where it is and shows a small window for a moment, which must come out visible: after
long without input (42 h after boot, 2026-12-01) the guest's window server reported every
window occluded while still drawing it, so the panes presented no frame at all, slow
drawables never made a draw wait, and close-under-output failed with "no frame was
skipped". Input ends that state; if it does not, the run stops with a message to reboot
the VM. A frame skipped for an occluded window does not count as presented (the `frames:`
and `screens:` steps), so a check of what panes show cannot pass for nothing.

**Numbers from the VM are relative only.** The GPU is the Apple Paravirtual device and the
display is virtual. Metal's `presentedTime` is always 0 there: tested with
`--no-graphics`, with Virtualization.framework's VNC server (`--vnc-experimental`) while a
VNC client pulled frames, and with `--vnc`; the guest's display link still ticks at 60 Hz.
So everything "on screen" (latency.sh samples, first-present milestones, scroll pacing) is
empty in the VM and only the "rendered"/"built" timings remain. Before/after comparisons of two builds in the VM on a quiet host are valid
(`vm.txt` records the host load and the running VMs); absolute numbers, input latency above
all, are measured on real hardware, and only when the user agrees
(`PYTTY_ALLOW_HOST_GUI=1`).

One-time setup (about 32 GB, an APFS clone of the cached base image; the user's other VMs
are not touched): Tart in `~/.local/bin/tart` (github.com/cirruslabs/tart now redirects to
github.com/openai/tart; release 2.42.0 was used, the app is still signed by Cirrus Labs),
`brew install cirruslabs/cli/sshpass`, then
`tart clone ghcr.io/cirruslabs/macos-tahoe-base:latest pytty-vm && tart set pytty-vm --cpu 6
--memory 12288 --display 1920x1200` (the guest picks its own mode; `vm-display.swift` sets
it per run). The image (macOS 26, arm64, admin/admin, auto-login, passwordless sudo, SIP
off, Accessibility granted to the automation tools) needs only tmux, for the check
`tmux-spaces` (`brew install tmux` in the guest).
