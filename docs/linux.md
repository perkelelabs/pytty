for drivers without `VK_EXT_image_drm_format_modifier` # Linux frontend

`apps/linux` (crate `pytty-linux`, installed binary `pytty`, app id `com.perkelelabs.PyTTY`, same as
the macOS bundle id). Rust + `gtk4` 0.11 + `libadwaita` 0.9, targeting GTK 4.22 and
libadwaita 1.9 (Fedora 44 / GNOME 50), driving `pytty-core` and `pytty-render`. Build and
verify with `scripts/linux.sh`; see [building.md](building.md#linux-docker).

## Principle: the core is the only model

The frontend keeps no layout, action or keybinding state of its own. `pytty_core::Workspace`
(owned by `PyTTYApplication`) holds windows, tabs, splits, focus, actions, shortcuts and
config; GTK mirrors it:

- Every user gesture goes to the core (`key`, `mouse`, `scroll`, `perform_id`,
  `select_tab`, `move_tab_to`, `set_split_ratio`, `close_window`...).
- The core's notifier hops to the main loop (`MainContext::spawn_with_priority`, never
  synchronous), marks the pane dirty and drains `poll_events`; `LayoutChanged` re-reads
  `snapshot(window)` and `PyTTYWindow::sync` reconciles pages and panes.
- Workspace access goes through `app::with_ws(|ws| ...)` (a `RefCell` borrow). Never call
  GTK inside it: GTK can re-enter our handlers. Collect, return, then act.

## Source layout

| File | What |
|---|---|
| `src/main.rs` | Entry point; non-Linux hosts get a stub `main` so `cargo build --workspace` works on macOS |
| `src/logger.rs` | `PYTTY_LOG`: pytty's `log` records to stderr (see "Debug log") |
| `src/a11y_text.rs` | Accessible-text math: screen text, offsets, word/line boundaries, minimal diffs |
| `src/ui/app.rs` | `PyTTYApplication`: owns the `Workspace`, notifier, event pump, window/pane registries, clipboard and paste confirmation, notifications, progress, config diagnostics, quick terminal toggle |
| `src/ui/window.rs` | `PyTTYWindow`: one `AdwTabView` for each space (in a `GtkStack`) and the `AdwTabOverview` mirroring core tabs, the find panel's state, toasts, `win.do('<core action>')` |
| `src/ui/top_row.rs` | `TopRow`: the row at the top of a window: window controls, buttons (with Show Spaces), and `AdwTabBar` |
| `src/ui/sidebar_split.rs` | `SidebarSplit`: the sidebar, the panes next to it and the grip over the edge; the sidebar shows narrower in a narrow window, so that the panes keep 240 px |
| `src/ui/sidebar_lists.rs` | `SidebarLists`: the machines list at the height of its rows, then the spaces list above the agents list, each with its heading in its own scrolled window, and the divider between them; the place of the divider comes from `Workspace::sidebar_split` |
| `src/ui/sidebar.rs` | `Sidebar`: the machines list, the list of the spaces of the machine on screen and the agents list, at its left edge, the selection of navigation mode, the drag of a row and the drop of a tab on a row (see "Spaces") |
| `src/ui/sidebar_look.rs` | `SidebarStyle`: the colours of the terminal, the colour of each state symbol and the terminal font for the sidebar (`Workspace::sidebar_look`), in one CSS provider; gives the `[font] files` to Pango |
| `src/ui/pane_status.rs` | The most urgent status of the panes of a tab, for its indicator |
| `src/ui/find_panel.rs` | `FindPanel`: the find field and its controls in one row; drops controls in a narrow pane |
| `src/ui/insert_path.rs` | Insert Path: the list of the shell's folder at the text cursor of a pane, or why there is none |
| `src/ui/swipe_overlay.rs` | `SwipeOverlay`: GPU-composited finger-following slide preview overlay over `AdwTabView` during horizontal tab swipes |
| `src/ui/tab.rs` | `TabContent`: one split tree (a core tab, or the pinned group); places its panes and dividers at `Workspace::tab_rects`, and the find panel over the searched pane |
| `src/ui/tab_swipe.rs` | `TabSwipe`: pure state machine and settle physics for finger-following horizontal touchpad and touchscreen tab swipes |
| `src/ui/touch_scroll.rs` | `TouchScroll` and `TouchpadPinch`: pure state machines for direct touchscreen scrolling, kinetic flick glide, tap, one- or two-finger horizontal tab swipes, and touchscreen/touchpad two-finger pinch font zoom |
| `src/ui/pinned.rs` | `PinnedSplit`: the window's content area; places the shared group at `Workspace::pinned_rects`, the tab view in the rest |
| `src/ui/pane.rs` | `PaneView`: one pane's view (title bar with close and pin buttons and drag handle, terminal in a `GtkGraphicsOffload`), drop target for dragged panes |
| `src/ui/access.rs` | `AccessCard`: what the agent in a koppi asks for, over its terminal, and the watch of each agent pane that finds it ([read.md](read.md)) |
| `src/ui/split.rs` | `Divider` (line + grip, drags set split ratios) and the allocation maths, shared by the two |
| `src/ui/terminal.rs` | `TerminalWidget`: one pane; keys through the IME, mouse, scroll, drop, frame-clock rendering, pre-edit |
| `src/ui/render.rs` | `PaneRenderer`: `pytty-render` dmabuf target into `GdkDmabufTexture`, offscreen + `GdkMemoryTexture` fallback |
| `src/ui/keys.rs` | GDK key event to core `KeyEvent`; core `KeyChord` to GTK accelerator strings (display only) |
| `src/ui/menus.rs` | Primary, terminal and tab menus built from core action ids, titles and shortcuts, with "Move to Space" of the tab menu; the profile submenus of the primary menu; the menu bar from the core's `menu_bar::MENU_BAR` |
| `src/ui/menu_bar.rs` | The menu bar widget: the tap of Alt that shows it (`AltTap`), its place over the top row or in a row of its own, the titles and the one menu that they share (ADR 0024) |
| `src/ui/preferences.rs` | Preferences window generated from the config schema: sidebar of pages, search, scheme pickers |
| `src/ui/problems_page.rs` | Problems page of the preferences: each config problem with the button of its fix (`ConfigProblem`); the question before a fix that removes settings without a fault |
| `src/ui/config_banner.rs` | The config problem banner of each window: the first problem, the button of its fix and "Open Configuration" or "Show Problems" (`ProblemBanner`), with the CSS nodes and layout of `AdwBanner` |
| `src/ui/notice_rows.rs` | The rows below the config problem banner: the notice of a newer installed build ("Relaunch to Update", with the second line that recommends the GNOME Shell extension) and the reminder to log out after the relaunch updated the extension |
| `src/ui/relaunch.rs` | Relaunch to Update: keeps the start path and the arguments, and starts the installed build after `ui::run()` returned (`execv`, or the `Spawn` of the Flatpak portal) |
| `src/ui/list_editor.rs` | Row of a list option in the preferences: an expander with a row per item and an "Add" row |
| `src/ui/profile_picker.rs` | Rows of a profile option in the preferences: a drop-down of "None" and the profiles of the config, and a "Manage Profiles" row that opens the Profiles page |
| `src/ui/profiles_page.rs` | Profiles page: the list of profiles, "New Profile", and a page per profile that edits its fields, renames, duplicates and deletes it |
| `src/ui/profile_rules.rs` | The automatic switching rules of a profile on its page: a row per rule with its host, user, directory and program |
| `src/ui/entry_editor.rs` | The entry editors for Triggers (its own page), Open Links and Link Rules (inline on Links): an expander row per entry with a row per field (`EntryKind::fields`), Save, up, down and remove |
| `src/ui/env_editor.rs` | Row of an environment option (`terminal.env`, the `env` of a profile): an expander with a `NAME=value` row per variable |
| `src/ui/editor_chooser.rs` | The `links.editor` rows of the preferences: System Default, the installed editors, a checked custom command |
| `src/ui/program_field.rs` | The Program field of a rule of Open Links: the installed programs for its kind of link, a program from the file chooser, a checked custom command |
| `src/ui/program_chooser.rs` | The rows that the two share: the list, the command, the file chooser and the check of a command |
| `src/ui/file_manager.rs` | Shows a folder, or a file in its folder, with the D-Bus service `org.freedesktop.FileManager1` |
| `src/ui/host.rs` | Programs on the host (`flatpak-spawn --host` inside Flatpak): look for programs, the host path of a file from the portal |
| `src/ui/shortcuts_page.rs` | Keyboard Shortcuts page: a row per core action, the dialog that records a shortcut, Revert, GNOME conflicts; the same row for `hotkey.shortcut` on the Hotkey Window page |
| `src/ui/gnome_keys.rs` | GNOME's own shortcuts through the host's `gsettings`: read, find the ones that use a chord, remove one accelerator; pytty's custom shortcut for the hotkey window |
| `src/ui/color_schemes.rs` | Color Schemes page: scheme cards, a page per scheme, add, duplicate, edit and delete user schemes |
| `src/ui/scheme_preview.rs` | Sample session in a scheme's colours, palette swatches, run-time CSS for both |
| `src/ui/hotkey.rs` | Global hotkey: GlobalShortcuts portal client (ashpd), else a GNOME custom shortcut; the toggle commands |
| `src/ui/quick.rs` | Quick terminal: `[hotkey]` on each kind of desktop (layer-shell, X11 through Xlib, GNOME and other Wayland desktops), the slide, and `Desktop::note` for the rows of options without effect |
| `src/ui/debug.rs` | `PYTTY_DEBUG_SCRIPT` / `PYTTY_SCREENSHOT` scripted test hooks |
| `screenshots/*.steps` | Scripts for `scripts/linux.sh screenshot <name>` |
| `../../docker/a11y-check.py` | AT-SPI check run from the `a11y` preset |
| `data/` | Desktop file and scalable app icon |

## Widget tree

```
PyTTYWindow (AdwApplicationWindow)            one per core WindowId
  AdwTabOverview                               live thumbnails, "New Tab" -> core new_tab
    GtkOverlay                                 its overlay child: the menu bar over the top row
      AdwToolbarView
        GtkBox                                 the row of the menu bar with `menu_bar = "always"`
          GtkWindowHandle .pytty-menu-row      (MenuBar) in this box or over the top row
            GtkBox .pytty-menu-bar             the titles File ... Help; their one GtkPopoverMenu
        GtkBox .pytty-top-row (TopRow)         window controls (start) | Show Spaces | new space | new tab |
                                               AdwTabBar | drag gap | AdwTabButton | primary menu |
                                               window controls (end); drag to reorder, between windows, or out
        ConfigBanner                           while the config has problems
        SidebarSplit                           the sidebar, the panes next to it, and the grip
                                               over the edge (a drag changes the width)
          GtkBox .pytty-sidebar (Sidebar)      the list of the spaces, the agents list and a
                                               separator, in the colours and the font of the
                                               terminal; hidden while Workspace::sidebar_shown
                                               is false (see "Spaces")
            SidebarLists                       the lists and the divider between the last two
                                               (a drag moves the divider)
              GtkBox                           the heading `machines`, the machines list and a
                                               line; hidden when there is no other machine
              GtkLabel                         the heading `spaces`
              GtkScrolledWindow > GtkListBox   the spaces list
              GtkSeparator                     the line of the divider
              GtkBox                           the heading `agents` (GtkLabel) and the sort
                                               label (GtkButton, `grouped` or `priority`)
              GtkScrolledWindow > GtkListBox   the agents list
              GtkBox                           the grip: 7 px from the line down, row-resize pointer
            GtkSeparator                       the line at the right edge
          AdwToastOverlay
            GtkOverlay (popup_layer)           the Insert Path popup over the panes, at the cursor
              PinnedSplit                      the tab views + the window's pinned pane, at pinned_rects
                GtkStack                       one AdwTabView for each space; the space on screen shows
                  AdwTabView                   pages mirror the core tabs of one space; its own
                                               shortcuts are disabled
                    TabContent                 one per core TabId
                      PaneView                   one per core PaneId of the tab, at tab_rects
                      GtkSeparator + grip        one per split, drag -> set_split_ratio
                      FindPanel                  over the searched pane's terminal: entry, "n of m",
                                                 regex and case toggles, previous/next, close (ADR 0003)
                TabContent                     the pinned group and its internal dividers (and the
                                               find panel while it searches a pinned pane)
                GtkSeparator + grip            between it and the tabs, drag -> set_split_ratio
          GtkBox                               the grip: 7 px over the separator, col-resize pointer

PaneView (GtkOverlay; the overlay is the drop highlight)
  GtkBox (vertical)
    GtkCenterBox .pytty-pane-title           title bar, while TabSnapshot::title_bars: title | pin
    GtkGraphicsOffload > TerminalWidget
```

### Top row

One row (`TopRow`) is the title bar and the tab bar. It is 30 px high: 24 px of content and
3 px above and below it.

- **Tabs always shown**: normal windows keep `AdwTabBar:autohide` off so even a single
  tab of a window or space can be dragged to another window or space and right-clicked for
  its context menu. The hotkey window (`show_only_tabs`) sets `autohide(true)` and binds
  the row's visibility to `tabs-revealed`, so it still hides its row when it has one tab.
  The terminal keeps its rows in normal windows across tab opens and closes.
- **Many tabs**: a tab is never narrower than libadwaita makes it; when the tabs do not fit,
  the tab bar scrolls. libadwaita scrolls to each tab that opens, and to a tab that is
  selected while it has a place in the bar (`select_page` in `adw-tab-box.c` ignores a tab
  without a width). A bar that comes on screen after its tabs (a restored window, the
  window of a tmux client, the end of full screen) would thus show the last tab that
  opened. So `show_selected_tab` scrolls each time the bar maps, after the first layout: it
  emits `notify::selected-page` of the tab view, on which the bar scrolls to the selected
  tab. A move of the selected tab (`move_tab_to_last`) scrolls the bar only
  when that page itself gets `reorder_page`, so `sync` moves the tab that moved first
  (`moved_tab`), not each tab that it passed. The agents list of the sidebar scrolls to the
  row of the tab too. A window that becomes narrower does not scroll its bar; the selected tab can then
  be out of view until the next selection.
- **New Space**: the button before New Tab runs `new_space`. A window with one space has no
  sidebar, so this button is the control that makes the second space. The hotkey window
  has no spaces, and its row shows only its tabs.
- **Show Spaces**: a `GtkToggleButton` with the icon `sidebar-show-symbolic`, the first
  button at the left end of the row, in each window that can have spaces. Its action is the stateful
  window action of `toggle_sidebar` (`win.toggle-sidebar`, `menus::TOGGLES`), so a click
  runs `toggle_sidebar`, and the button is pressed while `action_info(ToggleSidebar)` is
  checked (the sidebar shows by the number of spaces or by the override). The window sets
  the state of the action at each `sync` (each `LayoutChanged`: Show Sidebar from the
  button, the chord, the menu or the palette, New Space, a space that closes) and when a
  menu opens. The tooltip is "Show Spaces" or "Hide Spaces" (`notify::active`). The
  accessible name is always "Show Spaces"; the pressed state tells if the sidebar shows.
  Navigation mode shows the sidebar without the override, so the button stays released
  then, and in a window with one space the first click only presses it. The hotkey window
  has no spaces and no button. `window.tab_bar_buttons = false` hides Show Spaces, New Space
  and New Tab in the top row.
- **Moving the window**: the window handle of `AdwToolbarView` moves the window from the
  Show Spaces, new space, new tab, overview and menu buttons, and the drag gap of 46 px,
  which is always empty. A drag on a tab moves the tab; dragging the sole tab of a window
  with no other spaces or pinned pane out of the bar cancels in `create-window` instead of
  opening a duplicate window.
- **Full screen** hides the row (`fullscreened`); the config problem banner, which is also a
  top bar, stays, as on Windows. F10 then goes to the program in the terminal (see "Menu
  bar" for F10 in a window). With the mouse, Toggle Full Screen in the right-click menu of
  a pane (`terminal_context`) ends full screen. The hotkey window keeps its tabs: there
  full screen is a `position`.
- **Height**: the CSS in `PyTTYApplication::load_css` replaces the larger heights of
  libadwaita with minimum heights, so a larger text scale makes the row higher. It uses
  nodes and classes of libadwaita itself (`tabbox`, `tab`, `.collapse-spacing`). If a later
  version renames one, the row becomes higher and still works.

### Menu bar

`window.menu_bar` (`alt`, `always`, `never`; only Linux has a menu bar now) is the core's. The bar
(`menu_bar.rs`) shows the menu model that `menus::menu_bar` builds from the core's
layout (`pytty_core::menu_bar::MENU_BAR`): File, Edit, View, Profiles, Window, Help. Each
action of the command palette (`Action::all`) has one place in it, and a core test fails
when a new action has none. The items show the core's title and shortcut, as the other
menus do (see "Actions, keyboard and menus"). The window builds the bar again on each
`ConfigReloaded`.

- **The tap of Alt.** A press and a release of Alt_L or Alt_R, with no other key, mouse
  button, touch or scroll between them, and no other modifier or mouse button held at the
  press (a drag that becomes a block selection), is a tap (`AltTap`, a pure state machine
  with unit tests). A long hold is a tap too: modifier keys do not repeat. Alt's own masks
  in the state of the press do not count: GNOME 46 gives an open menu the press of Alt
  with Alt in the state. With Shift down the Alt key gives `Meta_L` in most layouts, so a
  release of Meta also ends the press; a press of Meta is another key, because some
  layouts give Meta to the Windows key. AltGr (`ISO_Level3_Shift`) is another key.
  Controllers in the capture phase of the window watch the keys and the pointer and return
  `Proceed`, so Alt+letter, Alt+click and Alt+drag still go to the terminal. An open menu
  grabs the input (`gtk_grab_add` of `GtkPopover`), so the menu of the bar and each of its
  submenus (a popover for each submenu, `MenuBar::connect_submenu`) has the same
  controllers. A
  window manager that moves windows on Alt+drag (openbox, Xfce) takes the click, and the
  window sees only the pointer leave: a leave also stops a tap. A tap does not open the
  bar while a dialog of the window (`visible_dialog`), the Insert Path list or the tab
  overview is open: the keys and the focus stay theirs.
- **Over the top row.** With `alt`, a tap shows the row of the bar (`.pytty-menu-row`, a
  `GtkWindowHandle`) as an overlay child of the `GtkOverlay` around the toolbar view, as
  high as the top row and over it, and opens File (one frame after the row shows, as F10
  does in GTK). The terminal keeps its grid, so a program gets no `SIGWINCH`. Escape, a
  second tap, a click outside the bar and a chosen item close the menu, and then the row
  hides (`closed`, then an idle callback). The focus goes back to the
  widget that had it before the bar opened (the find field), else to the pane, except when
  the item gave it to something else (a dialog). A dialog that an item opened (Command
  Palette) gives the focus back to the bar when it closes; the window moves it on from
  there (`focus-widget`), so that the keys go to the pane again. The box of the titles
  takes the focus: when the menu closes, GTK gives the focus to the nearest ancestor of the
  menu that takes it, and so the window knows that the focus was in the bar. When the
  window opens the menu again after a click on the bar, it keeps the widget that it
  remembered at the first open (`MenuBar::keeps_return_focus`). A loss of the
  window focus with the bar shown and no menu open also hides it.
- **One menu for all titles** (ADR 0024). The titles are labels in a box
  (`.pytty-menu-bar`, `.pytty-menu-title`, drawn as Adwaita draws the items of a
  `GtkPopoverMenuBar`), and they share one `GtkPopoverMenu` (`NESTED`, a child of the box).
  A move to another menu changes the model of the open menu and the rectangle that it
  points to (`set_pointing_to`): GTK moves the open popup (`xdg_popup.reposition`) and
  opens no new one. Before the change, `Menus::close_submenus` closes an open submenu
  with the Left move of GTK (`child_focus(Left)`, no `cascade-popdown` meanwhile): GTK
  forgets its open submenu only then, and else the next key uses the freed submenu and
  the app crashes. After the change, the focus goes into the new content, because the
  focused item went with the old content. GNOME Shell 46 accepts a new grabbing popup only with the serial of a
  key or a click after the last change of the keyboard focus, so with a popup for each
  title it refused each next menu after a key.
- **The next menu.** Right and Left open the next and the previous menu and go round (Help
  to File, File to Help; capture key controllers on the menu and its submenus). Right on an
  item with a submenu opens the submenu (Edit > Find), and Left in a submenu closes only
  the submenu (`close_only_submenu_on_left`: GTK 4.22 closes the whole menu, because its
  menus have `cascade-popdown`). While a menu is open, a motion of the pointer onto
  another title opens its menu (`Menus::pointer_at`; motion controllers on the box and on
  the popovers, because an open popover grabs the input). A motion to the last position
  is no move: a pointer that rests on a title does not take the menu from the keys. GTK
  makes up crossing events at each grab change, so the bar uses no enter events.
- **Clicks.** A click on a title opens its menu. While a menu is open, GDK closes it at a
  press outside it (`check_autohide`), also on the bar, and the press goes nowhere. So when
  the menu closes and the pointer is on the bar, the window opens a menu again
  (`MenuBar::reopen_at`): the menu of the title there, else the menu that was open. A click
  on the bar so keeps a menu open, and a click outside the bar closes the bar. The menu
  does not open again after a close on purpose: Escape, Return or Space in the menu, or
  `disengage` (`MenuBar::take_closing`). On GNOME Shell 46 the menu opens again only while
  the button is down (the serial of the press): a click that ends before pytty opens the
  menu again closes the bar. `docker/input.sh hold` clicks as a hand does.
- **A row of its own.** With `always`, the row is the first top bar of the toolbar view, and
  the terminal has that much less height. Full screen hides it, as it hides the top row;
  there a tap shows it over the terminal.
- **F10.** GTK's own F10 (`handle-menubar-accel`) is off in the terminal windows: it opens
  the menu bar or the primary menu that its focus sort puts first, and that sort compares
  the two in the coordinates of their parents. A capture controller does it instead: F10
  opens File when the bar has its own row, else the main menu (as before the bar). With
  neither on screen (full screen, the hotkey window) F10 goes to the terminal.
- **The hotkey window** has no bar: it shows only its tabs, and Alt goes to the terminal.
- **Items.** The toggles of `menus::TOGGLES` (also Copy Mode, Show Timestamps and the
  Broadcast Input choices) have check marks; the window sets them at each sync and when a
  menu opens. View > Menu Bar (`win.menu-bar`, also in the main menu after Toggle Full
  Screen) is checked with `always`, and its shortcut column shows "Alt" (the accel `<Alt>`,
  which no key matches). View > Color Scheme lists the schemes of `color_schemes` in a Dark
  and a Light section as radio items of `win.dark-scheme` and `win.light-scheme`, so the
  scheme in use has the mark; Profiles lists the profiles (`win.new-tab-profile`), "New
  Window with Profile" (`win.new-window-profile`) and "Manage Profiles…". The two settings
  items write through `ws.set_config` (ADR 0008). The bar leaves out the actions of
  `menus::NOT_ON_LINUX` (Import Settings: Linux has no settings of another terminal to
  import), as the command palette and the Keyboard Shortcuts page do, so each action of the
  Linux palette is in the bar.
- Debug steps `menu-bar`, `menu-bar-items`, `main-menu`, `main-menu-items`, `action-state`,
  `focus`;
  preset `menu-bar` (COMPOSITOR=x11 or gnome, also on GNOME 46: `docker/input.sh` sends
  real keys and clicks, `input.sh slow` holds each arrow key 0.1 s, as a hand does, or
  `PYTTY_KEY_HOLD` seconds, and `input.sh hold` holds a click 0.1 s), and
  `menu-bar-gnome46` for the rules of GNOME Shell 46 (only `just linux
  screenshot-gnome46`). Run them also with the GTK of the Flatpak (`just linux gtk-libs`,
  then `PYTTY_GTK_LIBS=$PWD/build/gtk-libs`): the Flatpak runtime can have a newer GTK
  than the images. With `PYTTY_LOG=debug` the window writes `menu bar: ...` lines: the keys
  and clicks while the bar is open, and each open, move and close of the menu, with the
  state of the bar (`MenuBar::trace`).

### Pane title bars

`window.pane_title_bars` (`split`, `always`, `never`) is the core's: `TabSnapshot::title_bars`
says whether the panes of a tab show their bar (the pinned pane follows the active tab), and
every sync applies it. The bar is inside the pane's rectangle, so the terminal gets the rest
and the session resizes with it.

- **Title**: `pane_title`, refreshed on `TitleChanged`; dimmed with the pane.
- **Close button** (`window-close-symbolic`, flat button after the pin button, rightmost):
  performs `close_pane` on its pane.
- **Pin button** (`view-pin-symbolic`, flat toggle): performs `pin_pane` on its pane. It is
  dimmed while unpinned, and highlighted with the accent color and shown as
  `action_info(PinPane, pane)` says (`checked`, `enabled`).
- **Click** focuses the pane (`focus_pane`); **double click** toggles zoom (`toggle_zoom`).
  While zoomed, the panes outside the zoom root hide their terminal widget (so their PTY
  size is preserved) and collapse to a thin horizontal title bar (stacked splits) or a
  rotated `VerticalStrip` (side-by-side splits); clicking a collapsed bar or strip moves
  zoom to that pane on release (while still allowing drags). The dividers inside a split
  zoom root (`zoom_pane_group`) keep their grip. **Right click** opens a menu targeting
  that pane directly (Zoom Pane and Show Pane in All Tabs with their check marks, Zoom Pane
  Group, Close Pane). The right-click menu of the terminal and the primary menu have Zoom
  Pane Group after Zoom Pane too.
- **Drag** moves the pane: a `GtkDragSource` on the bar carries the pane id as a private
  boxed type (`PyTTYPaneDrag`, so only panes of this process take it, in any window), and
  every `PaneView` is a `GtkDropTarget`. While hovering, the half nearest the pointer
  (`PaneRect::drop_side`) is highlighted; the drop calls `move_pane`. The pane itself and
  the pinned pane show no highlight and refuse the drop (the core refuses them too).
  Hovering a tab in the tab bar selects it (`AdwTabBar` extra drop target), to drop on a
  pane of another tab.
- **Drop of a tab on a pane**: the same drop target takes the only tab of a space
  (`PyTTYSingleTabDrag`) and a row of the agents list. An `AdwTabPage` has a drop target on the
  stack of the tab views (`setup_tab_drop`), which finds the pane under the pointer, because
  libadwaita gives the pointer to no child of a tab view during a transfer. It is in the
  capture phase: libadwaita has a drop target of its own on the tab view, which opens a new window. Both take the tab when `can_merge_tab` allows it, and the
  drop calls `merge_tab`. libadwaita detaches the page of a dragged tab, so the drop goes
  through `PyTTYApplication::space_drop` as a drop on a space row does (see "Spaces"): the
  page returns to its view, `page-attached` calls `merge_tab`, and the next `sync` closes the
  page and gives its pane views to the other tab. A pane that cannot take the tab refuses the
  drop, and libadwaita opens a new window. "Move to Split" in the menu of a tab and of an
  agent row does the same without a drag (the window action `tab-to-split`).

### Pinned pane

The pinned subtree shares the window with the native tab view. Splitting a pinned pane
adds a terminal and a draggable divider to that subtree in every tab.

- `PinnedSplit` allocates the shared group, outer divider and tab view using
  `Workspace::pinned_rects`. Each page lays out its own subtree with `tab_rects`.
  The group's `TabContent` uses `pinned_group_rects` for its panes and internal dividers.
- The group stays in place across tab switches and beside a zoomed tab pane. The tab
  overview's thumbnails contain the tabs' own panes.
- Pinning, swapping and unpinning transfer the existing pane views between containers.
  Dragging a pinned member out moves its view. The group refuses drops.
- Keyboard focus and dimming follow the focused member. Pinned members follow the
  active tab's title bar setting. As with a single pinned pane, their status is visible
  in the dock and does not mark any tab in the Linux tab bar.

Dialogs are `AdwDialog`s (`AdwAboutDialog`, the command palette, Find in All Panes).
Preferences are a separate window, so the terminal stays in view and shows each change:

```
AdwWindow "Preferences"                       one at a time; the action presents the open one
  AdwToastOverlay                              errors from set_config and scheme files
    AdwNavigationSplitView                     collapses below 600sp (breakpoint)
      sidebar: AdwToolbarView                  header with a search toggle, GtkSearchBar
        AdwViewSwitcherSidebar                 the pages of the AdwViewStack; page mode when collapsed
      content: AdwNavigationView               scheme and profile pages are pushed here
        AdwToolbarView > GtkStack              the AdwViewStack, or the search results
          AdwPreferencesPage                   Problems (only while the config has problems),
                                               General, Appearance, Color Schemes, Window,
                                               Sidebar, Terminal, Profiles, Keyboard Shortcuts,
                                               Hotkey Window, Notifications, Links, Triggers
```

Ctrl+F in Preferences opens the search, as the search button does, and puts the focus in
the search entry (also when the search is open). Its shortcut controller on the window
runs in the bubble phase: a text field does not use Ctrl+F, so the key comes through from
an entry row, and the shortcut recorder dialog takes keys in the capture phase first.
Typing in an entry row stays in the row (the search bar captures keys only when the focus
is not in a text field). The results are on the root page of the content side: when the
search gets text, a scheme or profile page that is open goes back to it. Escape in
Preferences closes the search first (also when the focus is not in the search entry), then
goes back from a scheme or profile page, then closes the window.

Search in Preferences (`search_results` in `preferences.rs`) lists three groups, in this
order. First the option rows, in the order of the core search
(`ws.config().search_options(query)`: title, then section title, key and search keywords,
then help text, then fuzzy title; [core API](core-api.md#search-of-a-settings-window)),
with the matched characters of the title in bold (not for Link Rules, whose title in the
core is "Rules"). Link Rules and Open Links are in this group: their rows are the options
`links.rules` and `links.open`. Then the rows of the Keyboard Shortcuts page, in the order
of `ws.search_shortcuts(query)` (title, then action id, then fuzzy title). Last, in
sidebar order, the rows whose title has each word of the query that does not start with
`!` (case ignored; the page rule of the core API): a row for each page (subtitle "Page":
"appearance" finds the Appearance page, "keyboard" Keyboard Shortcuts, "trigger"
Triggers), New Profile, the fields of a profile, Automatic switching and the GNOME Shell
Extension group. A core result that has no row in the window, or whose row is hidden, is
left out; Import Settings has no row on Linux. The subtitle "Page › Section" of a result
is not searched: the page row stands for the page. `just linux screenshot prefs-search`
checks for the queries of the core test that the option rows come in the order of the
core search.

A click on a result (`Prefs::reveal`) closes the search, shows the
page of the row and gives the focus to the row, and the page scrolls to the focus row. The
scroll uses the position of the row, which the page gets in its layout: a page that was
never shown in this window has no position yet, and a hidden page keeps its old positions
when the window size changes. Thus the row gets the focus after the next frame
(`after-paint` of the frame clock), not at once. For a list option (an expander row) the
page scrolls to its header, so its items can be below the visible part.

## Configuration

- **Preferences are generated from the schema and `SETTINGS_PAGES`.** `ws.config().options()`
  lists every option with its section, title, help, kind, default and value, and
  `pytty_core::config::SETTINGS_PAGES` gives the cross-platform grouping and order (General,
  Appearance + Color Schemes, Window, Sidebar, Terminal, Profiles, Keyboard Shortcuts, Hotkey
  Window, Notifications, Links, Triggers). `preferences.rs` leaves out
  `[colors]`, `[dark_colors]` and `[light_colors]` (see Appearance page), and maps each
  `OptionKind` to a row: `Bool` to `AdwSwitchRow`, `Integer`/`Float` to `AdwSpinRow`,
  `Choice` and `ColorScheme` (from the scheme list, with palette swatches) to `AdwComboRow`
  (with custom factories in place of libadwaita's 20-character cap: closed rows keep values
  up to 220 px unellipsized so multi-line subtitles do not crush them and ellipsize longer
  custom names between 20 and 32 characters; popovers widen up to 48 characters with
  tooltips for longer names),
  `Color` to a `GtkColorDialogButton`, `FontFamily` to a monospace-filtered
  `GtkFontDialogButton`, `Text` to `AdwEntryRow`, `Shortcut` (`hotkey.shortcut`) to the
  row and record dialog of the Keyboard Shortcuts page (see "Quick terminal and global
  hotkey"), `TextList` to a list editor, `Environment` to an environment editor and
  `Profile` to a profile picker (see below); a table has the Triggers, Link Rules or Open Links editor and the colour
  lists have no row (colours come from schemes). Every edit is `ws.set_config(key,
  value)`: validated, written with the user's comments kept, applied at once
  (`ConfigReloaded`). Errors show as a toast in the window. On `ConfigReloaded` and
  `ConfigFailed` the window updates the scheme pickers, the scheme cards, the open scheme
  page, the preview, the colour override row, the list and environment editors, the
  profile pickers, the Profiles page and the shortcut rows; the other rows keep what they
  showed. After a rejected edit, a scheme picker shows the scheme in use again. A scheme
  picker writes in an idle callback after the selection, as the profile picker does.
- **Profile picker** (`profile_picker.rs`): a `Profile` option (`default_profile`,
  `hotkey.profile`) names a `[profiles.<name>]` table. It is an `AdwComboRow` of
  `ws.config().profile_choices(value)`: "None" (writes `ConfigValue::Unset`), the profiles
  of the config, and last the name of the config when no profile has it, as
  "<name> (Missing)". That entry writes nothing, and the row then has the style class
  `error`. There is no free text, because a name that is not a profile only causes a
  warning (the banner). The subtitle of the drop-down is `ProfileChoices::note` when the
  config has no profiles or names a missing one ("There are no profiles yet. Create one on
  the Profiles page."), else the help of the option. An `AdwButtonRow` "Manage Profiles"
  below it opens the Profiles page: profiles are made in one place only. Every refresh
  reads the profiles again, so a profile added in the file shows at once. The write runs
  in an idle callback after the selection: the refresh that follows can replace the
  entries, and GTK must not lose the model while it handles the selection.
- **Profiles page** (`profiles_page.rs`), after Terminal in the sidebar: the description is
  `config::PROFILES_DESCRIPTION` (what a profile is and where it is used). A list of the
  profiles of the config, each with `ProfileUses::summary` as subtitle ("Default profile,
  switches automatically"), and "New Profile". The name dialog (`color_schemes::name_dialog`,
  shared with the Color Schemes page) checks the name with `Config::check_profile_name` at
  each key press and enables "Create" only for a valid name; `ws.create_profile` writes it
  and the page of the new profile opens. The page of a profile (`prefs profile:<name>`)
  has "Rename…", "Duplicate…" and "Delete" (an `AdwAlertDialog` with
  `ProfileUses::delete_text`), then a group per section of `Config::profile_options`: each
  field has the row of the main pages for its kind (`option_row`, `SchemePicker`,
  `ListEditor`, `EnvEditor`) and writes `set_config("profiles.<name>.<field>", value)`. A
  row shows the value in effect: the profile's value, else the general value
  (`option.default`); a text field that the profile does not set is empty and its title
  ends with "(not set)". The help of the option ends with "Not set: ..." for a field that
  the profile does not set (`ListEditor::set_help` for the command row, which shows the
  problem of the command in place of the help, for example a program that ended right
  after it started). A set field has a reset button (`edit-undo-symbolic`) that
  writes `Unset`, also a field whose value pytty skips (`Config::is_set`): the row shows
  the general setting, and the button removes the value. The rows of `option_row` show a
  value from outside only when they are built again: a refresh builds the page again in
  place when such a row must show another value than it wrote (a reset, a change in the
  file). Profile colours are chosen through
  schemes: the page has no colour rows, only the colour override row of the Appearance page
  for the `colors` of the profile. "Automatic Switching" (`profile_rules.rs`) has an
  `AdwExpanderRow` per rule with "Host", "User", "Directory" and "Program" entry rows; a
  field is applied with Enter, and all rules are written with `ws.set_profile_rules`
  (rules without a field are left out). A pattern that the core refuses shows on its row
  in the error style. Search finds the page, "New Profile" and the field titles
  ("Profiles › Appearance"); the search result shows the Profiles page.
- **Triggers, Open Links and Link Rules editors** (`entry_editor.rs`). `EntryEditor` serves the
  lists of tables, because the core describes the fields (`EntryKind::fields`, see
  [core-api.md](core-api.md#triggers-and-link-rules-as-entries)). The Triggers page is
  after Profiles in the sidebar; Link Rules and Open Links are the pages after it (the
  `links.rules` and `links.open` options of the schema have no row on Other, and a problem about
  them leads to their page). The page
  shows the description of the list and an `AdwExpanderRow` per entry, titled with the
  summary of its values (`Config::entry_summary`: the regular expression, "Highlight"),
  with up, down and remove buttons as suffixes and a row per field: an `AdwEntryRow` for
  text, a regular expression and a colour, an `AdwComboRow` for a choice and for the
  profile ("All profiles" first), an `AdwSwitchRow` for a switch. A help text of more than 100
  characters is behind an info button (a popover); a choice then shows its selection as the
  subtitle, because beside a long text the selection was cut to "...". A field that
  `only_when` hides is not shown (the colours of a trigger only for Highlight). "Add
  Trigger", "Add Link Rule" and "Add Rule" open an empty entry (a draft) that is written when
  saved. Each change asks the core (`Config::check_entry`): a field with a problem has the
  error style, the problem shows in a row with the message (for a draft after its first
  change), and "Save" is off while there is a problem or nothing changed. Save writes
  `ws.set_entry` or, for a draft, `ws.add_entry`; the refresh builds the rows again when
  the list of the config changed (the expanded entry stays open), and a draft stays.
  Remove asks first (`AdwAlertDialog`; a draft goes at once), then `ws.delete_entry`;
  up and down call `ws.move_entry`. Search finds "Triggers", "Link Rules" and "Open Links".
- **Program field** (`program_field.rs`, the program of a rule of Open Links). The value is a
  command. The list has "Select a Program" (no command), the known programs that are installed
  for the kind of link of the rule (`pytty_core::link_programs`), "Choose Program…" and Custom
  Command. The Command row shows only for Custom Command, which starts with the command
  that was selected. One host command finds the known programs of all kinds when the window
  opens. A known program also sets "Open with" (`ProgramChoice::open`): a program of
  the terminal needs a window, and it stays in a tab when the user selected a tab. "Choose
  Program…" opens the file chooser; a known program (`link_programs::program_for_path`) gets
  its arguments. When the kind changes, the list changes and the command stays: the core
  says when its placeholder does not fit. The core does not look for the program, so the
  field does: 150 ms after an edit and when the entry is opened, it asks the host
  (`editors::check_command`). Only the result for the command that the form shows counts. Save
  is off until that result is there and good; else the problem row of the form has the
  reason. A rule of the file whose program is missing shows it when it is opened.
- **Environment editor** (`env_editor.rs`): an `Environment` option is an
  `AdwExpanderRow` with a row "NAME=value" per variable, a Remove button and "Add
  Variable". A row is written when it is applied (all variables as one table) and when it
  is removed; a row without `=` gets the error style and is not written.
- **List editor** (`list_editor.rs`): a `TextList` option (`terminal.command`, the font
  lists, `shell_integration.features`) is an `AdwExpanderRow` with the item count as a
  suffix. It has one `AdwEntryRow` for each item, in list order, with a Remove button, and
  an "Add" row at the end, which adds an empty item and gives it the focus. The titles come
  from `pytty_core::config::schema::ListLabels::of(key)`: a command (`terminal.command`,
  `profiles.<name>.command`) has "Path to command", then "Argument 1", "Argument 2", and
  its button says "Add Path to Command" for an empty list, else "Add Argument". The other
  lists number a noun of their own ("Family 1", "Feature 1", "File 1", "Variation 1",
  "Add Family"); an unknown key gets "Item 1" and "Add Item". The help of the option is the
  subtitle; while the config problem banner has a line for the key of the option
  (`Workspace::config_warnings_shown`, for example a command that ended right after it
  started), that line is the subtitle, with a warning icon in front.
  The row starts open when the list has items. The text of an item is one array
  item of the file: a comma or a space does not divide it. The list is written when an item
  is applied (Enter or the apply button) and when an item is removed, not while the user
  types, because a write is applied at once. Items are trimmed, an item without text is
  removed. An empty list removes the key (`ConfigValue::Unset`) when the default of the
  option is an empty list. When the default has items (`shell_integration.features`), an
  empty list writes `[]`, because without the key the default items apply again. A `[]` in
  the file shows as an empty list, not as the default items. An item that is not applied
  is not written when another item is applied.
  On a refresh the editor compares the list of the config with the list that it shows, and
  it builds the item rows again only when the two are different. Thus its own writes and
  changes of other options keep the focus and a half-typed item. A change of the same list
  in the file replaces the rows, and an item that is not applied is lost.
  For a command (`pytty_core::config::COMMAND_OPTIONS`: `terminal.command`, and
  `profiles.<name>.command` with the `PATH` of that profile), a write that changes the
  program (the first item, also after a removal) waits for `Config::find_program` on a
  worker thread (`gio::spawn_blocking`): in the Flatpak it asks the host. When the program
  cannot start, nothing is written, and the row of the program gets the `error` style, the
  reason in its title ("Path to command: the program does not exist"), the same text as
  tooltip (a long PATH does not fit) and the invalid accessible state. A change of its text
  clears the error. Arguments are not checked: an argument can be any text. A program typed
  with its arguments (`zsh -l`; `config::split_command_line`: words between spaces, none
  with quotes or backslashes) whose first word is found gets a "Split into Arguments"
  button; it puts the words in the program row and new argument rows (in front of the
  arguments that are there) and writes them.
- **Editor chooser** (`editor_chooser.rs`, Links): `links.editor` is an
  `AdwComboRow` "Editor" (the selection is its subtitle): System Default (the empty value),
  the known editors that are installed (`pytty_core::editors`), and Custom Command. Under
  it, the "Command" entry row shows the command of the selection (hidden for System
  Default) and has a "Choose Program" button (`GtkFileDialog`). These two rows and the check
  are `program_chooser.rs`, which the Program field of Open Links uses too. The chooser also owns the
  "Editor runs in a tab" switch: a known editor writes `links.editor_in_terminal` (on for
  a terminal editor, removed for the others), System Default removes both keys, and the
  switch is dimmed while no editor is set. A custom command (applied in the entry, or a
  program from the file chooser) is written only after its program is found on the host;
  else a row under the entry gives the reason (`editors::check_command`) and the entry
  gets the `error` style. A chosen program of a known editor (`/usr/bin/nvim`,
  `vim.basic`) gets the arguments of that editor (`editors::editor_for_program`); another
  program is quoted. The installed editors are found with one host command when the window
  opens (`host::program_states`: `/bin/sh` with `command -v` for names, `test -f -x` for
  paths, through `flatpak-spawn --host` inside Flatpak, so the host's `PATH` applies, as
  for the editor itself). On a refresh the chooser shows the config again only when one of
  its two options changed. A command from the file that is no known editor shows as Custom
  Command, with the reason when its program is missing. The chooser does not use
  `Config::find_program` (the check of `terminal.command`): that check is for a pane
  (`terminal.env`, a leading `~` expanded) and asks the host agent once for each program,
  but a detached editor starts in the environment of `flatpak-spawn --host` and its `~`
  is not expanded.
- **Scheme list**: the window keeps one list of the schemes with their parsed colours
  (`config::load_color_schemes`, one read per file), and the scheme pages and dialogs use
  it. An edit through `set_config` changes no scheme file, so the refreshes that follow
  it keep the list and update only `theme.dark` / `theme.light`. Each other refresh (the
  config watcher, Reload Configuration, a scheme edit, create or delete) reads the files
  again.
- **Markup**: `AdwActionRow` titles and subtitles, `AdwPreferencesGroup` descriptions and
  `AdwToast` titles parse Pango markup by default (libadwaita 1.9). Text from files and
  programs (colour values, paths, errors, notifications) is escaped with
  `glib::markup_escape_text` or shown with `use-markup` off. `AdwComboRow` and
  `AdwAlertDialog` show plain text by default.
- **Appearance page**: a sample session in the dark and the light scheme in use
  (`Config::appearance_theme`, so the colours of `config.toml` are included) is at the top,
  then `[theme]`, `[font]`, `[window]`. Colours are chosen through schemes: duplicate a
  scheme or add a new one on the Color Schemes page, then edit it. The window has no rows
  for `[colors]`, `[dark_colors]` and `[light_colors]` (the rule is `config::is_color_override_section`
of the core), also not in search.
  If the config sets options of these sections (for example a config that an earlier
  window wrote), one row below the sample names them (for example `colors.foreground`) and
  tells that they replace the colours of the schemes in use. The row starts with a warning
  icon (`dialog-warning-symbolic`, style class `warning`). Its "Remove" button calls
  `set_config(key, Unset)` for each of them, as an edit does; the row is hidden when the
  config sets none. The row finds them in `ws.config().options()`: an option is set when
  its value is not its default (an absent `palette` is an empty list, not `Unset`).
  The page of a profile has the same row for the `colors` of the profile. The samples use
  the rules of the frame builder
  (`Theme::selected`, `cursor_colors`, `ensure_contrast`), so `terminal.minimum_contrast`
  shows in this preview. A scheme page shows the scheme alone, without the config.
- **Color Schemes page** (`color_schemes.rs`): every scheme of the scheme list as a card
  (its background, 16 ANSI swatches, its name in its text colour), user schemes first, tagged
  "Dark Mode" / "Light Mode" when `theme.dark` / `theme.light` names it. A scheme's page shows
  the sample session and every colour, "Use in Dark Mode" / "Use in Light Mode" (`set_config`)
  and "Duplicate…". "Add New" copies `pytty-dark`. New schemes go through
  `config::create_scheme`, which never replaces a file; the name dialog checks the name with
  the same `config::check_new_scheme`. User TOML schemes are edited in place
  (`GtkColorDialogButton` per colour, `config::set_scheme_color`) and can be deleted after a
  confirmation. The delete decides what to do when the user confirms: if no built-in scheme
  has the name, `theme.dark` / `theme.light` that name the scheme are set back to the
  default first, and the file (`config::delete_scheme`) goes only if that worked. If the
  config still uses the name after the delete (a profile, or the built-in scheme that the
  file hid), the window calls `ws.reload_config()`. A profile keeps the name in the file:
  pytty uses its default scheme for it and shows the problem banner. The dialog tells this
  before the delete. Built-in schemes and `.itermcolors` files are read only; their page
  shows swatches, and a refresh that finds other colours in the file builds the page again
  in place. The config watcher does not see `themes/`, so after a change to a scheme that
  the config uses (`Config::uses_scheme`, which includes the profiles) the window calls
  `ws.reload_config()`. An open scheme page closes when its scheme is gone, or when the name
  now belongs to another file (for example a built-in scheme after the delete of a user
  file of the same name). A scheme picker whose scheme is gone shows it as "(Missing)" and
  writes nothing for it.
- **Config file row**: the Terminal page ends with the path of the config file
  (`ws.config_path()`) and two buttons (`preferences::config_file_buttons`): "Copy Path"
  puts the path on the clipboard (toast "Path copied"), "Open in Text Editor" runs
  `open_config`. The core writes the commented template if the file is missing. With
  `links.editor` set, the editor opens the file (as a click on a path does, see Links);
  else the frontend opens it with `GtkFileLauncher` (inside Flatpak the OpenURI portal,
  which uses the default application of `application/toml`, not `$EDITOR`). If that
  fails, a toast gives the path and the error (in Preferences if the window is open, else
  in a terminal window). The Keyboard Shortcuts page shows the same path and buttons.
- **Problems** (`Workspace::load` diagnostics, `ConfigReloaded` warnings, `ConfigFailed`)
  show in a banner in every window, the quick terminal too, and clear on the next clean
  load. The banner (`config_banner.rs`) shows `ProblemBanner::of(ws.config_problems())`:
  the first problem (`path:line:column: message`) and "(and N more)", the button of the
  fix of the first problem ("Remove", "Reset to the Default"), and "Open Configuration"
  (`open_config`) for one problem or "Show Problems" for more. `AdwBanner` has one button
  only, so the banner copies its CSS nodes (`banner > revealer > widget`) and its layout:
  the buttons beside the bold, centred text when all fits on one line, else centred below
  it. The text has at most three lines, as in `AdwBanner`; its tooltip has the whole text.
  The size of the quick terminal does not count the banner (`quick::window_frame`, ADR
  0001). A fix that removes settings without a fault asks first in an `AdwAlertDialog` with
  the words of the core (`FixConfirmation`); `Workspace::fix_config_problem` writes the
  file, and the `ConfigReloaded` that follows updates every window. A file that changed
  since the problem showed gives a toast, and nothing is written.
- **Problems page** (`problems_page.rs`), first in the sidebar with the number of problems,
  only while the config has problems; "Show Problems" of the banner opens it, Preferences
  from the menu still opens Appearance. A row per problem: the title is the message of the
  banner with a capital letter, the subtitle `ConfigProblem::subtitle` ("Line 5:
  `size = 40`"), and the button of the fix. A problem of an option has an arrow and leads to
  the row of the option (`Prefs::reveal_option`; a field of a profile: the page of the
  profile). In a narrow window (the split view collapsed) the buttons show an icon:
  `edit-undo-symbolic` for a reset, as the reset buttons of the option rows,
  `user-trash-symbolic` for a removal. "Open Configuration" is a button row below the list.
  When the last problem goes while the page shows, it says "No Problems" until another page
  shows; then the page leaves the sidebar.
- **Fonts**: `ws.font_config(window)`; the frontend has no font mapping of its own.
- **Appearance**: `theme.appearance` drives `AdwStyleManager` (system, force dark, force
  light) for the chrome; while it follows the system, `notify::dark` feeds
  `set_appearance`, so the core picks `theme.dark` or `theme.light` live.
- **Window**: `window.opacity` below 1 makes the window background transparent (CSS class
  `pytty-translucent`) so the renderer's translucent background shows through.
  `window.blur` is not available to GTK clients (KDE's blur protocol is not exposed; GNOME
  has none).
- **Notifications** (`[notifications]`): OSC 9/777 notifications and the core's own
  long-command notices (it times OSC 133 `C` to `D` and posts a `Notification`) become a
  `GNotification` when the pane is not in view (`Workspace::pane_in_view`: window inactive,
  tab not selected or another pane focused), a toast otherwise unless
  `only_when_unfocused`. `bell` plays the system bell (`gtk_widget_error_bell`), flashes the
  pane, both or neither; `bell_attention` sends a notification for bells in background
  panes (GTK 4 has no urgency hint). Each notification of a pane has its own id from
  `Workspace::register_notification`; `WithdrawNotifications` (the pane came into view or
  closed) calls `withdraw_notification`, and `shutdown` removes the rest (ADR 0002), so the
  notification list of the desktop and the counter of the dock keep none for a pane that
  the user has seen. A click runs `app.show-pane` (the pane id as target): the window of the
  pane comes to the front, with its tab and the pane focused; the hidden hotkey window
  shows. In the Flatpak the same ids go through the notification portal
  (`AddNotification`, `RemoveNotification`); xdg-desktop-portal-gtk passes them to GNOME
  Shell. `pytty notify` is about no pane and stays until the user clears it.
- **Tab status** (`StatusChanged`, `Progress`): each tab shows its most urgent pane status
  from `session.status()`: blocked (question icon), error or failed progress (error icon),
  done (check mark), working or OSC 9;4 progress (static `content-loading-symbolic` icon,
  percentage as tooltip, avoiding libadwaita's 60-120 Hz spinner repaint loop); the
  record's app, title and message are the tooltip. Blocked, error and done tabs ask for
  attention (`AdwTabPage:needs-attention`) until selected. The average determinate progress
  also goes to `com.canonical.Unity.LauncherEntry.Update` on the session bus
  (`application://com.perkelelabs.PyTTY.desktop`), which Dash to Dock, Ubuntu Dock and KDE's
  task manager show on the app icon.
- **Clipboard** (`[clipboard]`): the core enforces `osc52_write`, `copy_on_select` and
  `confirm_paste`. OSC 52 reads arrive as `ClipboardReadRequest { target, confirm }`; with
  `confirm` (`osc52_read = "ask"`) an `AdwAlertDialog` asks first (with the title and the
  place of the pane, `Workspace::pane_place`), then the clipboard text (or nothing on
  Deny) goes back through `answer_clipboard_read`.
- **Closing with programs running** (`window.confirm_close`): every close goes through the
  core: the `close_pane` / `close_tab` / `close_window` / `quit` / `quit_and_end_programs`
  actions, the window close button (`close_window`) and tab close buttons (`close_tab`). On
  busy targets the core emits `AppUi::ConfirmClose(id)`; the app reads `close_prompt(id)`
  (heading, grouped running program names, consequence, and a hint to use Quit (Keep
  Programs) when closing a window or ending programs while `[restore] processes` is on),
  asks with a wide `AdwAlertDialog` (`prefer_wide_layout = true`, so Cancel and longer
  confirm labels such as Close Window stay side by side and one Tab press moves focus to the
  confirm button), and answers `confirm_close(id, proceed)`. A confirmed quit
  arrives as `Quit` and is not asked again.
- **Session restore**: the first activation gives the core the connected screens
  (`set_screens`): those of the GNOME Shell extension (contract 3, see "GNOME Shell
  extension"), else the GDK monitors (connector, manufacturer as the EDID vendor, model as
  the product, no serial, geometry, scale). It calls the core's `restore_on_launch()` (it
  checks `[restore]`); otherwise it opens a new window. Then it calls `forget_screens` on a
  desktop other than GNOME on Wayland, and on GNOME on Wayland when the extension was not
  there in the run before (no state file) and has not greeted yet: no extension reports
  places then, and a saved place with a screen changes only by such a report
  (`PYTTY_LOG=info` writes `session: the screens of the saved places are forgotten` when a
  place had one). Each terminal window gets the size and the state of `window_opening`
  (`set_default_size`, `maximize()`, `fullscreen()`, or `fullscreen_on_monitor()` for a
  place on a screen that GDK has) before it is presented (X11 maps it at once); with no
  size GTK takes the natural size, the grid of `window.columns` x `window.rows` in each
  pane. The desktop chooses the screen and the position (Wayland gives a client neither);
  on GNOME on Wayland the extension moves each window to its place (its target, see
  "GNOME Shell extension"). Window size changes (`default-width`/
  `default-height`, which GTK does not change while the window is maximized, full screen or
  tiled) go to `report_window_place` as `PlaceReport::Size`, `maximized` and `fullscreened`
  as `PlaceReport::State`: the core files them only into a place with no screen. `shutdown`
  calls `save_on_quit()`. The app ends when its last window closes, and the core keeps that
  window for the save, so the close button restores like Quit. The quick terminal is marked
  with `set_hotkey_window` and never saved. An open quick terminal keeps the app running
  after the last terminal window closes; a later quit still saves that window, unless a new
  one opened.
- **Quit from the desktop**: GNOME Shell's "Quit" (app menu, Alt+Tab) activates the
  exported `app.quit` action (`shell_app_request_quit` in `src/shell-app.c`, GNOME Shell 46).
  The Ubuntu Dock's "Quit" and GNOME Shell without that action ask each window to close
  (`closeAllWindows` in the dock's `appIcons.js`). The close requests of one main-loop turn
  go to the core together (`close_windows`), which takes a request for every open window as
  a quit: one question about running programs, and all windows come back.
- **Session end**: GTK quits the app when the desktop session ends (GTK 4.20 and later
  through the Inhibit portal; older GTK with `register-session`). SIGTERM, SIGHUP and SIGINT
  quit too (GLib's signal source, `g_unix_signal_add`): `shutdown` then saves the session.
- **New window size**: the terminal measures its natural size with the cell size of its
  current scale (the renderer gets a new scale at once, not at the next frame) and rounds
  the padding to device pixels as the renderer does, so a new window holds exactly
  `window.columns` x `window.rows` at any scale (Mutter at 1, 1.25, 1.5, 1.75 and 2).
- **Programs outlive the app** (`[restore] processes`, default on; the model is in
  [architecture](architecture.md#the-pty-daemon)): at startup the app enables the pty
  daemon the core finds (`Workspace::find_process_daemon`: `pytty-ptyd` next to the
  executable in a build tree, `/usr/libexec/pytty-ptyd` from the packages, or
  `PYTTY_PTYD`). Panes then run in the daemon and quitting leaves their programs running;
  the next launch attaches to them. The app ends with its last window, so its close
  button (or Alt+F4; the request goes through `close_windows`) is a quit: its
  programs keep running and come back with it, and the question names only the programs
  that quitting ends. Closing a window while others stay open ends its programs, as do
  Close Window (also of the last window) and closing a pane or tab. While the quick terminal exists, closing the last
  normal window is a close (the app runs on). The quick terminal is not saved, so quitting
  ends its programs (and asks first when one is busy). Surviving a logout needs the user's
  systemd manager to outlive the session: `loginctl enable-linger` (pytty does not turn it
  on; see "The pty daemon and systemd"). The daemon's socket, lock and log are in the state
  directory (`~/.local/state/pytty/ptyd-v1.sock`, `ptyd-v1.lock`, `ptyd.log`).
  When `[restore] processes` is active with the daemon, Quit shows as **Quit (Keep
  Programs)** and **Quit and End Programs** (`quit_and_end_programs`) appears in the main
  menu, in File of the menu bar and in the command palette (and can be bound). Without the
  daemon binary (a bare `cargo build -p pytty-linux`) or with `restore.processes = false`,
  Quit shows as plain **Quit** and programs end with the app. Scripted runs
  (`PYTTY_DEBUG_SCRIPT`) end the programs when they quit unless the script has a
  `keep-programs` step. In the Flatpak the daemon is the host agent's `--ptyd` mode on the
  host (below, "The pty daemon and systemd").
- **Downloads** (`Event::Download { name, data }`, OSC 1337 File `inline=0`): never saved
  silently. A `GtkFileDialog` save dialog opens in Downloads with the program's file name
  (last path component only); cancelling discards the data.
- **Inline images** (OSC 1337 `inline=1`, kitty graphics, sixel) arrive in the `Frame` and
  are drawn by the renderer; the frontend has no image code.
## Accessibility

`TerminalWidget` has the `terminal` role and implements `GtkAccessibleText` (GTK 4.14+)
over the core's `Session::accessibility_text()`: the viewport text, the cursor and the
selection as character offsets. AT-SPI clients (Orca, Accerciser) read it by range,
character, word and line (`a11y_text.rs`, unit-tested). After frames, at most every 250 ms,
the widget reports one replaced range (the minimal diff, usually appended output), caret
moves and selection changes, so screen readers hear only what changed.

## Scripting socket

`PyTTYApplication` starts `pytty_ipc::Server` after `Workspace::load` (if another instance
owns the socket it logs and carries on) and drains it at the start of every event pump,
before `poll_events`; `AppRequest::ToggleHotkeyWindow` toggles the quick terminal and
`AppRequest::Notify` sends a `GNotification`. The installed `pytty` binary is also the CLI
(`pytty_cli::run` in `main.rs`, docs/scripting.md); `pytty --toggle-quick-terminal` uses the
socket when an instance is running and falls back to GApplication activation otherwise.

## Tabs and windows

| Gesture | Core call |
|---|---|
| Click a tab | `select_tab` |
| Close button / tab menu "Close" | `close_tab` (the page closes when the core says so) |
| Drag to reorder | `move_tab_to(tab, Some(this window), index)` |
| Drop on another window's tab bar | `page-attached` there: `move_tab_to(tab, Some(that window), index)` |
| Tab menu "Favorite", agent row menu "Add to Favorites" | `set_tab_favorite(tab, ..)`; the title of the tab and the row have a star |
| Tab menu "Rename Tab" | `set_tab_title(tab, Some(title))`, or `None` when left empty |
| Tab menu "Move to Space" | `move_tab_to_space(tab, space)` for the space of the item (see "Spaces") |
| Drop on a space row of the sidebar | `page-attached` in the view of that space: `move_tab_to_space(tab, space)` (see "Spaces") |
| Drag out / "Move to New Window" | a pending `PyTTYWindow` receives the page, calls `move_tab_to(tab, None, 0)` and adopts the window id the core returns |
| Overview "New Tab" | `new_tab`, then the pump runs synchronously to return the new page |
| Window close button | `close_windows`: `close_window`, or `quit` for the last window when programs are kept |

Moving pages keeps their `TabContent` and terminal views (renderer, frame, IME state).
While `AdwTabView:is-transferring-page` is true (a tab is detached mid-drag), `PyTTYWindow::sync`
and `notify::selected-page` defer until the transfer finishes so the source window never creates
ghost views for the in-flight tab.

## Spaces

The Linux frontend shows spaces: `PyTTYApplication` calls `Workspace::set_shows_spaces(true)`
before the restore, so the restore keeps the spaces of the session file and the space
actions and their shortcuts operate (`docs/core-api.md`). The hotkey window has one space
and no sidebar.

- **Sidebar** (`sidebar.rs`): at the left edge of the window, below the top row, for all
  tabs of the window. It shows while `Workspace::sidebar_shown` is true: with two or more
  spaces (or always with `[sidebar] show = "always"`), or as the override of Show Sidebar (`toggle_sidebar`) says. A row has the state
  symbol of the space, its number in the dim colour (1 to 9; a space after the ninth has
  no number, because no shortcut selects it) and its name. The tooltip and the accessible label of a row give
  the name and the status. The agents list is below the spaces (see "Agents list"). The
  rows do not take the keyboard focus: it stays in the terminal. The sidebar reads the
  rows of the two lists again when `agent_panes_revision` changes, at each sync and each
  pump. That number changes with the spaces (`spaces_revision`: also a new directory,
  which changes a name with no layout event), with a status of a pane, and when the
  worker of the core finds another program in a pane. A read never asks the PTY.
- **Favicon** (`SpaceSnapshot::icon`): between the number and the name of a space, when all its
  tabs are in one git repository that has a favicon ([core API](core-api.md)). When no space of
  the list has one, the names start right after the numbers. The preset `sidebar-icons`
  shows it and the icons of the agents.
- **Machines** (ADR 0037): `PyTTYApplication` calls `Workspace::set_shows_machines(true)`
  after `set_shows_spaces`. The list has the rows of `Workspace::machines`, and hides when
  that is empty. A row has the state symbol of the machine, its name, and `offline` or `...`
  for the connection. A click calls `select_machine`. At
  `WorkspaceEvent::MachineUnreachable` a toast says that the machine does not answer. The
  spaces list shows only the spaces of the machine on screen. The preset `machines` checks it (it
  needs a `tyttyy` binary, see the file).
- **Move to a machine** (ADR 0038): the drop target of the sidebar takes a tab or an agent row on a
  row of the machines list. The page of a dragged tab goes back to its view first (`drop_tab` with no
  space), because the tab stays until the core sends `TabMove`. "Move to Machine" of the menu of an
  agent row and "Move to Space" of the tab menu have a
  section for each other machine. `PyTTYWindow::tab_move` shows a toast until the move ends, then a
  toast with Show, or a dialog with the reason of a failure. The preset `machines-move` checks it.
- **Look**: the sidebar looks like a part of the terminal, as the sidebar of herdr. The
  colours and the font come from `Workspace::sidebar_look` (`docs/core-api.md`): the
  background with the opacity of the window (`window.opacity`), the text colour, a dim
  colour, the colours of a selected row and of each state, and the family and the size of
  `[font]` (no family: `monospace`). `SidebarStyle` (`sidebar_look.rs`) writes them in one
  CSS provider for the class `.pytty-sidebar`, and loads it again at a config reload and
  at a change of the system appearance. The font is a CSS font, not a Pango attribute list
  on each label: a reload changes all labels at once, also the headings and the
  placeholder. A family from `[font] files` is not known to GTK, so `SidebarStyle` gives
  each file (`pytty_text::font_files`: the files of a folder, 16 folders deep at most, as
  fontique scans them) to Pango (`pango_font_map_add_font_file`, Pango 1.56). Pango keeps the fonts that it found for a family: a family that the sidebar used
  before its file came into `[font] files` keeps the fallback font until pytty starts
  again. The size is in pixels (`size` times 96/72), as the terminal has it: the text
  scale of the desktop does not change it, and a window zoom does not change it either. The
  layout of the rows is in the static CSS of `PyTTYApplication::load_css`: the lists have no
  `navigation-sidebar` class, and a row has 0 px above and below it, 6 px at the sides and
  no round corners. A space row has one line of text. An agent row has two lines, or three
  when the title of the tab has its own line (see "Agents list"). The headings `spaces` and
  `agents` are lower case, bold and dim; the accessible names of the lists stay "Spaces"
  and "Agents". The selected row (the space on screen) has the selection colours of the
  scheme; the dim text in it has the text colour of the selection.
- **State symbol**: a label at the start of a row with `AgentPaneState::symbol` (`×`
  blocked, `!` error, `✓` done, `●` working, `○` idle, `·` unknown) in the colour of the
  state (the CSS class `pytty-state-<id>`). Its column is two cells of the font wide (the
  symbol and one cell of space), also in a row with no state, so the names align. A row
  sets its symbol only when the state changes, because the rows are filled again at each
  title change.
- **Width**: the sidebar of a new window uses `[sidebar] width` (default 200 px), and a separator follows it. When
  it shows, the panes of the window get narrower by this width and the separator, and
  their programs get a resize (at 912x582 the tab area goes from 912 to 711 px).
- **Resize**: a drag of the separator changes the width. The grip is a `GtkBox`, 7 px
  wide (3 px on each side of the line, as the grip of a split divider), with the
  `col-resize` pointer. `SidebarSplit` (`sidebar_split.rs`) puts it over the separator,
  on top of the sidebar and the panes. At each motion the sidebar gives the width to the
  core (`Workspace::set_sidebar_width`), which puts it in its limits (140 to 960 px) and
  keeps it for the window. The session saves the width with the window
  (`sidebar_width`) when it differs from `[sidebar] width`, so a restore gives each window its width again; the sidebar reads
  `Workspace::sidebar_width` each time it shows. Changing `[sidebar] width` in the settings
  clears the per-window overrides. The grip does not take the keyboard focus, and its
  accessible role is generic, so Orca does not read it. The keyboard cannot change the
  width.
- **Room for the panes**: the sidebar never makes the panes narrower than 240 px (the
  separator is not in these 240 px). `SidebarSplit` shows the lists at the width of the
  core and the 1 px separator after them, at most the width of the window less 240 px,
  and at least the minimum width of the sidebar: 140 px for the lists, more with a large
  terminal font (at 28 pt the lists need 208 px: the placeholder "no agents" does not get
  an ellipsis). So in a narrow window the sidebar shows
  narrower, also when it shows by Show Sidebar, by navigation mode or at a restore, and
  the window does not get wider. The core keeps its width, and the sidebar gets it again
  when the window is wide enough. A drag gives the core the width that shows. The
  minimum width of the window is the minimum width of the sidebar and of the panes.
- **Divider**: the spaces list and the agents list each have a scrolled window, and a
  1 px line is between them. `SidebarLists` (`sidebar_lists.rs`) allocates the two
  headings, the two scrolled windows, the line and the grip itself, as `SidebarSplit`
  does. It is not a `GtkPaned`, because a `GtkPaned` takes the keyboard focus and binds
  F6 and F8. It does not put a heading and its list in a vertical `GtkBox`, because a box
  does not give a scrolled window less than the minimum height of its scrollbar (about 57
  px, more than two rows). The place comes from `Workspace::sidebar_split`, the share of
  the spaces list (with its heading) in parts of 1000 of the height of the lists, less
  the line. With no share (a new window, or no drag yet), the line is below the last space
  row with a gap of five space rows between them (`GAP_ROWS`; the height of a row follows
  the font). The gap gets smaller when the agents list would not have room for its
  heading and two rows (a short window, many spaces). Each list keeps its heading and its
  first two rows (or its placeholder): the line does not go nearer to a heading, also when
  the share says so, and the core keeps the share between 100 and 900. The two rows
  limit only where the line can go, not the height of the window: the minimum height of the
  lists is the two headings and the line. In a window that is too short for two rows in
  each list, the spaces list keeps its rows as far as the agents list keeps its heading.
  The grip is a `GtkBox`, 7 px high (the line and 6 px below it, the top margin of the
  heading `agents`), with the `row-resize` pointer, on top of the lists. Nothing of it is
  above the line, so it covers no space row and not the end of the scrollbar of the spaces
  list. At each motion of a drag the sidebar gives the core the share of the place where
  the line can
  show (`Workspace::set_sidebar_split`), and shows the share that the core keeps. Each
  window has its own share, the session saves it (`sidebar_split`), and the sidebar reads
  it each time it shows, so Show Sidebar and a restore keep it. A taller or shorter window
  moves the line with the share. The line moves only after the pointer moved
  `gtk-dnd-drag-threshold` pixels, so a click does not fix its place. A double click on
  the grip (a `GtkGestureClick`) sets no share (`set_sidebar_split(window, None)`), so
  the line goes back to its place with the gap. The keyboard cannot move the line. The
  grip takes no keyboard focus and has the generic role, as the grip at the edge.
- **Right to left**: the sidebar stays at the left edge of the window, and its box is
  always left to right, so the separator and the grip are at the edge next to the panes.
  The rows inside follow the locale.
- **Resize of the programs**: during a drag the pane widgets get a new size at each
  frame, but a program gets a PTY resize only when its number of columns changes.
- **Mouse**: a click on a row runs `select_space`; a click on the row of the space on
  screen gives the focus back to its terminal. The right-click menu of a row has Rename
  Space…, Move Up, Move Down and Close Space (the window actions `space-rename`,
  `space-move-up`, `space-move-down` and `space-close`, with the id of the space). Move Up
  and Move Down run `move_space_by(space, -1 or 1)`. The menu sets the enabled state of the
  two actions for its row when it opens, from `move_space_unavailable`: Move Up is dimmed in
  the first row and Move Down in the last row. They are for the mouse, without a drag. The
  rows cannot get the keyboard focus, so the keyboard and a screen reader do not open this
  menu: they use Move Space Up and Move Space Down of the Window menu of the menu bar (Alt
  then the arrows), the command palette or a shortcut. These move the space on screen, and
  the core dims them at the ends of the list in the same way. Close Space runs
  `close_space` for the focused pane of that space (`space_pane`), so the core asks before
  it closes running programs. Rename Space and the `AppUi::RenameSpace` of the
  `rename_space` action open an `AdwAlertDialog` with a text field; an empty name follows
  the directory again. One `GtkPopoverMenu`, parented to the sidebar, gets the menu of the
  row at each right click.
- **Status of a space**: `Workspace::space_state`, the most urgent state of the panes of
  all its tabs, the same rule as the `status` of a space in `pytty list --json`. The pinned
  pane is in no tab, so its status shows in no row. The row shows the state symbol; an
  unknown state does not count for a space, so a space with no other state has no symbol.
  The tab indicators show the same states with icons, except for idle: the tab indicator
  has no idle icon, so a tab of an idle pane shows none. An idle pane is an agent pane, so
  its row in the agents list has the symbol, and a click on it finds the pane. A paused
  progress (OSC 9;4 state 4) shows as working in the row and in the tab, with the tooltip
  "Paused" in the tab.
- **New Space**: the button in the top row, the main menu and the Window menu of the menu
  bar. The Keyboard Shortcuts page has a "Spaces" section.
- **Order of the spaces**: a drag of a row (a `GtkDragSource` on the list) carries the id
  of the space as a private boxed type (`PyTTYSpaceDrag`), so no other drop target takes
  it. A drop on a row runs `move_space_to(space, index of that row)`; the window keeps the
  space on screen. Only a space of the same window moves.
- **What a drag shows** (`DropMarks`): while the pointer is over the sidebar, the rows that do
  not take the drop are dim (`pytty-drop-refuses`), also the space that has the tab already,
  and the selected rows keep only a trace of their colour. The row under the pointer has the
  accent colour when the tab goes into it (`pytty-drop-into`), or a thick line at the edge
  where a moved row lands (`pytty-drop-before`, `pytty-drop-after`). The core decides what a
  row takes (`move_tab_to_space_unavailable` and the like); the drop target preloads the
  value of the drag, so `motion` can read it. The picture of a dragged row is a small label
  at the lower right of the pointer, so it does not hide the row. The frames that GTK draws
  for `:drop(active)` are off. The preset `sidebar-drop` shows each case.
- **Move a tab to another space**: the tab context menu has the submenu "Move to Space".
  The window fills it when the menu opens (`AdwTabView::setup-menu`): one item for each
  other space of the window (`<number> <name>`, the window action `tab-to-space` with the id
  of the space), or one dimmed item with the reason from the core
  (`move_tab_to_space_unavailable`: "Not for a tmux tab"; with one space, "Needs 2 or more
  spaces"). The tab goes to the end of the space and keeps its pane views: `sync` moves
  them to the page in the view of the new space.
- **Drop of a tab on a space row**: a `GtkDropTarget` for `AdwTabPage` on the content of
  the sidebar. libadwaita detaches the page at the start of the drag, and its public API
  cannot attach a detached page. So the drop handler only writes the drop on the app
  (`PyTTYApplication::space_drop`: the page and the space, or no space) and returns true.
  libadwaita then emits `create-window` on the tab view where the drag started, and the
  handler returns the view of the space of the drop (also in another window, or a view
  that does not show). libadwaita attaches the page at position 0 there, and
  `page-attached` runs `move_tab_to_space`. A drop that does not move the tab (on the row
  of its own space, beside the rows, a tab of tmux) returns the view where the drag
  started, and the sync at the end of the drag puts the page back at its place. The drop
  target accepts each tab, because a refused drop makes libadwaita open a new window.
  A drop with no move gives no reason text; the row was dim.
  This uses behaviour that libadwaita does not document: `create-window` documents only a
  new window, and libadwaita only checks that the result is a tab view
  (`detach_into_new_window` in `adw-tab-box.c`; tested with 1.5 and 1.9, the same code up
  to 1.10). Check the drop when the libadwaita of the Flatpak runtime changes. A new drag
  forgets a drop that did not land.
- **The only tab of a space**: a space with one tab still shows its tab in the tab bar, so
  it can be dragged to a space row or another window and right-clicked for its tab context
  menu (Move to Space, Close Tab). Because libadwaita's `AdwTabBox` skips `begin_drag` when
  `n_pages <= 1`, `PyTTYWindow` attaches a capture-phase `GtkGestureDrag` (`gdk::Drag::begin`,
  `PyTTYSingleTabDrag`) on `tab_bar` for single-tab spaces, accepted by other windows'
  `tab_bar`, `view_stack`, and `Sidebar`. Move Tab to Space in the Window menu of the menu
  bar and the command palette (`move_tab_to_space:N`) also move it.

### Agents list

The agents list is the lower part of the sidebar, under the title `agents`. It shows the
rows of `Workspace::agents_list` for the window, so `[sidebar] agents_scope` (Agents of)
and `Workspace::agents_sort` (Order of agents, or Sort Agents by Priority in the window)
decide which panes and which order. It is in the sidebar, so it shows only while the
sidebar shows (two or more spaces, or Show Sidebar). With no agent pane it shows "no
agents" in the dim colour.

- **Row**: the state symbol (an unknown state has `·`) aligned to the top of the first
  line, bold primary text when the state needs the user (`AgentPaneState::needs_attention`:
  blocked, error, done), and a tooltip with the full place.
  - In the **grouped** order, the first line shows `<tab number> <tab name>` followed in
    the dim colour by ` · ` and the agent program (with the OSC 21337 label when present).
    When the pane has a non-redundant program title (`AgentPaneRow::title`), it wraps to at
    most two lines below and the row gets subtle vertical padding (`pytty-agent-multiline`).
  - In the **priority** order (`pytty-agents-priority`), rows get breathing room between
    items and a 1 px horizontal divider (`pytty-tier-separator`, via
    `GtkListBox::set_header_func`) separates attention rows (`Blocked`, `Error`, `Done`)
    from other rows (`Working`, `Idle`, `Unknown`). When `AgentPaneRow::title` is present,
    the task title sits on top (wrapped to at most two lines with an ellipsis) and
    `<location> · <program>` sits below in a slightly smaller dim line (`pytty-agent-meta`).
    When `AgentPaneRow::title` is `None`, the row collapses to one compact line with
    `<location>` on the left and the dim program name right-aligned (`pytty-agent-program`,
    ellipsized when narrow). Rows in the current window omit the window prefix; other normal
    windows use `Win <N> - ` (`Win 1 - Tab 2`, `Win 1 - pytty 1`, `Win 1 - Pinned`) and the
    hotkey window uses `Hotkey Window - `. Redundant self-titles (`agy` for `agy`,
    `Claude Code` for `claude`, or a tab directory matching the space name) are suppressed.
- **Icon**: after the state symbol, the icon of the agent program (`AgentPane::icon`), in the
  colour of the program or of the text (`SidebarLook::agent_icon_color`); a terminal for a
  program with no icon. It is a `GtkSvg` of the file in `crates/pytty-core/icons/agents`, in
  the CSS colour of its widget (`url(#gpa:foreground)`). The text of the row has the name of
  the program, so a screen reader skips the icon.
- **Heading row**: in the grouped order only, one row before the agent rows of each
  space (and of the pinned panes, `Pinned`): the name of the space in the dim colour, with
  `Window N` before it when two or more normal windows are open. It has no symbol and
  starts at the left edge of the row: the row of the space has the state. The space
  of the hotkey window is `Hotkey Window`. Under `Pinned` the first line of a row is the
  title of the pane.
- **Tooltip and accessible label**: the same three parts in two orders. The accessible
  label has the name first, then the state in words (the OSC 21337 label when the state
  is unknown), then the place, also under a heading row, for example "codex, Needs you,
  Window 2 · 1 sh". The tooltip has the place, the name and the state on three lines. The
  accessible label of a heading row is its text.
- **Click**: `Workspace::activate_pane`, the path of `pytty focus --pane`. The space and
  the tab of the pane show, the pane gets the focus, and its window comes to the front,
  also the hotkey window. A click on a heading row does the same with the focused pane of
  its space (`Workspace::space_pane`), so the space shows. The `Pinned` heading row is not
  activatable. The row of the focused pane of the window has the selection colour, as the
  row of the space on screen does (no row is selected when the focused pane is not an agent
  pane); heading rows are not selectable. The rows do not take the keyboard focus.
- **Right-click menu** (`PyTTYWindow::agent_menu`): moves the tab of the row, also a tab that
  does not show. "Move to Space" has the other spaces of this window on the machine of the
  tab, or one dimmed item with the reason. "Move to Machine" shows only with other machines,
  and has a section for each: its spaces, or the reason (for example no move command). The
  window actions are `agent-to-space` and `agent-to-machine`, with the id of the tab in the
  target. A tab of another window comes to this window, as with a drag of the row. A heading
  row and the row of a pinned pane, which is in no tab, have no menu.
- **Sort label**: at the right of the heading `agents`, a flat button with the text of
  `AgentsSort::label` for the window (`grouped` or `priority`), in the dim colour and the
  font of the sidebar. A click runs `toggle_agents_sort` (`win.do`), the same action as
  Sort Agents by Priority in the main menu, the View menu of the menu bar and the command
  palette. `Sidebar::refresh` reads `Workspace::agents_sort` at each pump, so the text
  follows each source, also a change of Order of agents (which clears the order of each
  window). The text is a child label, not the label of the button: GTK names a button by
  its label, and the accessible name is "Order of agents". The accessible description is
  the order (`grouped`), and the tooltip is "Order of agents: grouped", because a narrow
  sidebar can cut the text to "…". The button does not take the keyboard focus, as the
  rows do not.
- **Settings**: Preferences > Sidebar has Agents of, Order of agents (Grouped or
  Priority), Agent programs and Show the selection while navigating (the rows that the
  schema of `[sidebar]` makes).

### Navigation mode

Navigation mode (`navigate_sidebar`, ADR 0032) is in the core: `Workspace::key` gives it
each key, and the core keeps the selection (`docs/core-api.md`, "Navigation mode"). The
keyboard focus stays in the terminal, so the terminal sends each key press to the core
before the input method (`key_is_bound` is true while the mode is on). At each
`SidebarNavigation` event while the mode is on, the window calls `focus_terminal`. A button
of the top row can have the keyboard when the mode starts, and the key controller of the
window sends no releases; the mode needs the releases to wrap at the ends of a list.

- **Drawing**: at each refresh (the end of each pump, after the event
  `SidebarNavigation`) the sidebar reads `Workspace::sidebar_navigation` and gives the
  selected row the CSS class `pytty-navigation`: a frame of 2 px in the accent colour.
  The row of the space on screen keeps its selection colour, so the two can differ. The
  selected row scrolls into view in the scrolled window of its list.
- **Screen reader**: the lists have no keyboard focus, so a screen reader does not read
  their selection. The sidebar announces each newly selected item with
  `gtk_accessible_announce`, and not again when the label of its row changes (a new tab
  title): the accessible label of the row ("Space 2, beta, Needs you",
  "codex, Needs you, beta · 1 beta"); at the start of the mode, after "Navigate the
  sidebar:", with a hint for Enter and Escape.
- **Mouse**: a click on a row ends the mode (`end_sidebar_navigation`) before it shows the
  row. A click in a pane or on a tab ends it in the core. Rename Space in the context menu
  of a row is the action `rename_space`, so it also ends the mode.
- **Sidebar**: it shows while the mode is on, also in a window with one space
  (`sidebar_shown`), so the panes of the window get a resize at the start and at the end of
  the mode in such a window.

### One tab view for each space

A window keeps one `AdwTabView` for each space in a `GtkStack`, and the stack shows the
view of the space on screen. The tab bar, the tab button and the tab overview follow that
view. The views of the hidden spaces keep their pages and their `TerminalWidget` views.

The tab overview cannot change its view while it is open or while its close animation
runs: libadwaita counts the open overviews of each tab view, on the view of the open and
on the view of the end of the close, and aborts the app when a count goes below zero. It
also aborts when the view of the overview is not inside the overview. So when the space
on screen changes while the overview is open or closes, `show_overview_view` closes it
and gives it the new view only when the close is over: the part of the overview that
does not hold the window content is no longer child-visible (`overview_busy`). A view of
a closed space that the overview still has stays in the stack, with its pages but
without their pane views, until then. While the overview waits, its button does not open
it. A limit: at the end of the close, libadwaita gives the focus back to the terminal that
had it at the open, which is in the space that no longer shows, and pytty gives the focus
to the terminal of the new space at the next check of the wait (at most 50 ms later). So
when the user changes the space while the overview is open and types at once, one or two
keys at the end of the close do not arrive. A close of the overview with no change of the
space loses more keys in libadwaita itself.

The other choice was one tab view that `sync` fills again at each change of the space.
Then each change closes all pages and makes new pane views, and a new pane view draws one
frame with no text. The preset `spaces-sidebar` measures both (`switch-time`: 20 changes
in each run, two panes in each space, COMPOSITOR=x11, debug build; one run with pages made
again, five runs with one view for each space):

| Change | Time of `sync` | Time until all panes drew | Frames with no text |
|---|---|---|---|
| Space, pages made again | 9 to 12 ms | 34 to 38 ms | 2 at each change (flicker) |
| Space, one view for each space | 3.4 to 5.6 ms (2 of 100 changes up to 7.3 ms) | 11 to 16 ms (3 of 100 up to 27 ms) | 0 |
| Tab in a space (for comparison) | 1.1 to 2.6 ms | 10 to 22 ms | 0 |

The cost of one view for each space is the memory of the views that do not show: their
renderers and textures stay. A tab that moves to another space keeps its pane views: its
page closes, and the page in the view of the new space gets them. This is also true for
the only tab of a space, whose space closes with the move. A tab that is dropped
from another window goes into the view of the space on screen.

### Pane events in a hidden space

The panes of a hidden space keep their views, so the pane events that need a
`TerminalWidget` (the sound of the bell) operate as in a space on screen. A status (OSC
7501, OSC 21337, OSC 9;4 progress) shows in the row of the space and in the indicator of
its tab. The clipboard question and the Save Download dialog open in the window of the
pane, and name its place (`Workspace::pane_place`, "Tab 1 of logs"), because the pane
can be in a tab or a space that does not show. A notification asks for attention when
the pane is not in view (`Workspace::pane_in_view`). The preset `spaces-sidebar` checks
the bell (the debug step `bells` counts the sounds), the two dialogs and the indicator.

## Actions, keyboard and menus

- **Shortcuts are the core's.** `TerminalWidget` turns each GDK key event into a core
  `KeyEvent` (`KeyCode::from_xkb`, modifiers, consumed modifiers, unshifted character from
  `gdk_display_translate_key`, press/repeat/release) and calls `Workspace::key`, which runs
  bound actions and encodes everything else (legacy, kitty keyboard protocol). GTK gets no
  accelerators; a window-level key controller does the same lookup when focus is outside a
  terminal (buttons and tabs of the top row). Defaults are Ctrl+Shift based;
  `[keybindings]` overrides. Key repeats of a held shortcut go to the core as `Repeat`, and
  the core performs the action again only when it is one that repeats
  ([core-api.md](core-api.md#held-shortcuts)).
- **Key sequences** ([core-api.md](core-api.md#key-sequences), ADR 0029). The terminal and
  the window-level controller send a key to the core before the input method when
  `Workspace::key_is_bound` says so: a shortcut, the first key of a sequence, and every key
  while a sequence waits. So the second key of a sequence never goes to the input method.
  The terminal gives such a key its text (`keys::typed_text`), because the core can give it
  to the program: a space shortcut in the hotkey window, where Ctrl+Shift+B must arrive as
  `\e[98;6u` and not as nothing. `TerminalWidget::commit_text` calls `text_without_key`
  first: it ends the wait, and in navigation mode the text does not go to the program. The
  focus leave of a terminal (a click on the find bar or a button) calls `end_key_sequence`.
  While a text field has the keyboard (`gtk::Editable`: the find field, a dialog), the
  window controller sends only a chord shortcut (`lookup_key`) to the core, so a key there
  does not start a sequence: the field would take the key that ends the wait (preset
  `find-keys`). A capture key controller (`keep_held_key_from_fields`) on the window, on
  the settings window (typing there starts its search) and on each dialog with a text
  field (Rename Space, Rename Tab, the palette and Find in All Panes) stops each press of `Workspace::held_key` outside a terminal, and gives its
  release to `held_key_released`: GTK gives the repeats of a held key to the widget with
  the focus, so a held `prefix+r` (Rename Space) would type r in the name.
  On `PrefixPending` the window shows the first key ("Ctrl+F …", an `osd` label at the top right of
  `PyTTYWindow::popup_layer`, so also without the top row) and announces it to screen
  readers. The Keyboard Shortcuts page has the group "Key Sequences" with the row of
  `keys.prefix` (the same recorder as the hotkey, but it writes `keys.prefix`; Backspace
  turns the prefix off). The button "Add a Key Sequence" of a row (keyboard icon, next to
  the plus button) opens the dialog for a sequence: it records a first key (it must not
  type text), and then any second key but Escape, which cancels. A first key that is the
  prefix is written
  as `prefix+`. The dialog names the conflicts (`chord_use`, `sequence_owner`) and the GNOME
  shortcuts on the two keys. A row shows its key sequences after its chords, with a remove
  button; a sequence of the prefix is dim while the prefix is off. An action with no chord
  shows its first key sequence in the menus after its title ("Send Prefix Key (Ctrl+F, F)"):
  a GTK accelerator is one chord. The palette shows it as keycaps with "then" between.
  Debug step `key-sequence`; preset `key-sequences` (COMPOSITOR=x11).
- **Broadcast chooser.** Holding the broadcast shortcut (Ctrl+Shift+I) makes the core emit
  `AppUi::BroadcastChooser(pane)`: the terminal shows `broadcast_choices(pane)` as a
  `GtkPopoverMenu` at the text cursor (`menus::broadcast_chooser`). Each row is a stateful
  action of a group of its own, so it shows the core's check mark and enabled state; the
  pick performs that core action on the pane.
- **Insert Path** (`insert_path.rs`, `insert_path`, Ctrl+Shift+Alt+I; in the right-click
  menu of a pane and in Edit of the menu bar, after Paste Escaped). `AppUi::InsertPath(pane)` opens a popup under the
  text cursor of the pane (`TerminalWidget::cursor_rect`, the rectangle that the input
  method gets), or over it when there is no room under it; nothing for a pane that is not
  in view. The popup has the folder, a filter field and the rows (folder or file icon, the
  matched characters of the name in bold, `palette::highlight`); 360 px wide where the
  window permits, the rows scroll above 260 px. It calls `insert_path_start`: an `Err`
  shows its text in the popup (accessible role `Alert`, named by the text). Escape, Enter
  and Space close it; any other key but a modifier closes it and goes to the pane
  (`GtkEventControllerKey::forward`), so typed text and shortcuts are not lost. Else
  `insert_path_items` on the opening, on each edit of the filter and on `InsertPathReady`
  of that pane (ignored for another pane or when it is closed); `Loading` shows
  "Loading…", `Failed` its text, an empty `Ready` "No files" or "No match". Keys (a
  capture-phase controller on the popup): Up and Down select, Tab or Right calls
  `insert_path_complete` (completing a file name into the filter with the cursor at the end
  and keeping the list open, or going into a folder) and Left goes up (the filter empties),
  Enter or a double click calls
  `insert_path_commit(pane, directory.join(name))`, Escape closes; Shift+Tab does nothing,
  so the focus stays. With Shift, Ctrl, Alt or Super held (the `state` of the key), Left and
  Right go to the field (Shift+Left selects, Ctrl+Left goes back a word) and Tab does
  nothing, as on macOS and Windows (`key_use`, unit-tested). While the input method of the filter has a pre-edit
  (`GtkText::preedit-changed` of the field), the popup takes no key: Enter then accepts the
  composition, not a row. Typing on a row goes to the filter. The popup (a group named
  "Insert Path"; the field is named "Filter files and folders") closes, calls
  `insert_path_end` and gives the focus back to the pane on Escape, Enter, when the focus
  leaves it (a click in a pane, the window loses the focus; a click in another pane leaves
  the focus there), and when the terminal unmaps (pane closed, tab switched, hotkey window
  hidden). One popup is open at a time, as the core reads one folder. A
  `NeedsConfirmation` of the commit shows the dialog of dropped files (see Clipboard). The
  popup is a child of the window (`PyTTYWindow::popup_layer`, a `GtkOverlay` over the
  panes, under the toasts), not a `GtkPopover`: a popover is a surface of its own, and when
  it takes the keyboard the window becomes inactive, which hides the hotkey window with
  `hide_on_focus_loss` (issue 30). In the window the popup takes the keyboard as the find
  panel does, on X11, Wayland and in the hotkey window, and screenshots of the window show
  it. It never goes outside the window, except in a window smaller than its minimum size:
  in a small window its list is shorter. Debug steps `insert-path`, `expect-insert-path`;
  presets `insert-path` and `insert-path-reason` (COMPOSITOR=x11), `insert-path-gnome`
  (COMPOSITOR=gnome), and `a11y` for the names.
- **Super shortcuts.** Only on Linux, Super+D splits right and Super+Shift+D splits down,
  as Cmd+D and Cmd+Shift+D do on macOS (Super is the Cmd key on an Apple keyboard).
  Super+Alt+Right and Super+Alt+Left select the next and previous tab. Ctrl+Super+arrows
  resize the focused pane: GNOME on Ubuntu 24.04 binds Ctrl+Shift+Alt+Down (move the
  window one workspace down), and it binds no Ctrl+Super+arrow. The Ctrl-based chords
  (Ctrl+Shift+O/E, Ctrl+Page Down/Up, Ctrl+Tab, Ctrl+Shift+Alt+arrows) also stay. Menus, the palette and
  Keyboard Shortcuts show the Super chords. A desktop that binds Super+D keeps the key, so pytty never gets it:
  - Ubuntu: the `ubuntu-settings` package binds Super+D, Ctrl+Super+D and Ctrl+Alt+D to
    "Hide all normal windows" (`show-desktop`). The Keyboard Shortcuts page shows this on
    the Split Right row, and its "Remove from GNOME" button removes `<Super>d` only. The
    same with a command:
    `gsettings set org.gnome.desktop.wm.keybindings show-desktop "['<Primary><Super>d', '<Primary><Alt>d']"`
  - KDE Plasma: Meta+D is "Peek at Desktop". Remove it in System Settings, Shortcuts.
  - Upstream GNOME (for example Fedora) does not bind Super+D.
- **Shortcuts Overlay** (`shortcuts_overlay.rs`; `show_shortcuts_overlay`, `prefix+?`): a
  centred `AdwDialog` sized to 80% of the window that shows the active keybindings from
  `ws.shortcuts_overlay()` grouped by menu in 3 to 4 balanced columns (`layout_overlay_columns`)
  inside a vertically scrollable view, with a `Prefix only` checkbox and a top-right search
  field aligned to the third column (`/` focuses search and filters live with
  `filter_shortcuts_overlay`). Escape,
  clicking outside or pressing `prefix+?` again closes it; arrow keys, Page Up/Down, Home/End
  and `j`/`k` scroll.
- **Keyboard Shortcuts page** (`shortcuts_page.rs`; the `show_shortcuts` action,
  Ctrl+Shift+/, opens the preferences on it). It replaces the read-only
  `AdwShortcutsDialog`, which cannot hold buttons. One `AdwActionRow` per action of
  `ws.shortcuts()` (grouped as `menus::SHORTCUT_SECTIONS`, the rest under "Other"), with
  the shortcuts in effect as keycaps in the core's `shortcut_label` order, or "Disabled".
  The first one is the shown shortcut (the one that menus show). Preferences search finds
  the rows by action title. At the top, a small selectable label gives the config file
  path (`ws.config_path()`, inside Flatpak the host's file) with the buttons of the config
  file row ("Copy Path", "Open in Text Editor"). A row has a plus button ("Add Another
  Shortcut"), and each shortcut has a cross button ("Remove <shortcut>"), so no task of
  the page needs the file.
  - **Record.** A click on a row opens an `AdwAlertDialog` that records the next key
    press and replaces only the shown shortcut; the other shortcuts of the action stay.
    Escape cancels, Backspace removes the shown shortcut (`set_shortcut(action, None)`),
    a modifier key alone is ignored. A key controller in the capture phase gets the keys
    first; `keys::chord` turns the GDK event into a core chord with
    `KeyChord::from_key_event`. While the dialog is open it asks the compositor to pause
    the system shortcuts (`gdk::Toplevel::inhibit_system_shortcuts`), else GNOME Shell
    takes Super+D before pytty sees it; GNOME can ask the user first. A shortcut that
    `KeyChord::blocks_typing` (a letter without Ctrl, Alt or Super, a plain Enter or
    arrow) is refused. Without a conflict the dialog calls `ws.set_shortcut` and closes.
    The plus button opens the same dialog in add mode ("Add Shortcut for ...", Backspace
    does nothing) and calls `ws.add_shortcut`; the cross calls `ws.remove_shortcut`. The
    added shortcut is the one that menus show (the last entry, see
    [config.md](config.md#keybindings)). A chord that the action has needs no write.
    When another action has the chord (`ws.shortcut_owner`), the dialog names it and
    offers "Move Here", which moves only that chord. When GNOME uses the chord, it names the GNOME shortcuts and offers
    "Remove from GNOME" (all of them) and "Set Anyway".
  - **Revert.** A row whose shortcuts differ from the defaults
    (`ShortcutInfo::is_overridden`) has a Revert button (`edit-undo-symbolic`):
    `ws.revert_shortcut(action)` removes the action's entries from `[keybindings]`,
    `"unbind"` entries too, so all its defaults come back. All writes keep the comments of the file (see
    [config.md](config.md#keybindings)).
  - **GNOME conflicts** (`gnome_keys.rs`). When the window opens, when the page is shown
    and after a change, a worker thread (`gio::spawn_blocking`) runs the host's
    `gsettings list-recursively` for the schemas that the Rektangel extension reads:
    `org.gnome.desktop.wm.keybindings`, `org.gnome.mutter.keybindings`,
    `org.gnome.mutter.wayland.keybindings`, `org.gnome.shell.keybindings`,
    `org.gnome.settings-daemon.plugins.media-keys` (also its custom shortcuts) and
    `org.freedesktop.ibus.panel.emoji`. A schema that the host does not have is left out,
    so other desktops show no conflicts. The command is `env
    PATH=/usr/bin:/bin:/run/current-system/sw/bin gsettings`, so it is the desktop's own
    `gsettings`. Another one that comes first in the user's `PATH` can have no dconf:
    Homebrew's shows the schema defaults and writes
    `~/.config/glib-2.0/settings/keyfile`, which GNOME does not read (found 2026-11-17:
    "Remove from GNOME" had no effect on a host with Homebrew's GLib). Accelerators
    compare by modifiers and lowercase keyval; `Above_Tab` is the key above Tab in the
    current layout. The GNOME name is the
    schema key's summary when this process has the schema ("Hide all normal windows"),
    else the key name ("Switch to workspace left"). A row with a conflict shows it as
    its subtitle ("Super+D is used by GNOME: Hide all normal windows") and gets a warning
    button whose popover has a "Remove from GNOME" button per GNOME setting. So the
    defaults that GNOME takes are visible: on stock GNOME Ctrl+Alt+Left/Right and
    Super+Alt+Left/Right switch workspaces, on Ubuntu Super+D shows the desktop.
  - **Remove from GNOME** writes the host's settings, only after that click: `gsettings
    get`, then `gsettings set` of the same list without the accelerator, so the other
    accelerators of that GNOME shortcut stay. For a media-keys `<name>-static` key the
    `<name>` key is written again, because gnome-settings-daemon applies a change only
    when `<name>` changes. A toast names what was removed and offers Undo (writes the old
    list back). Custom shortcuts of GNOME Settings are shown but not changed: the user
    knows them by name in Settings > Keyboard.
- **Input method.** Bound keys (`lookup_key`) never reach the IME. Other keys go through
  `GtkIMMulticontext::filter_keypress` first: text committed during it becomes the key
  event's `text`; filtered keys without a commit are composing (dead keys, pre-edit) and stop
  there; asynchronous commits go to `Session::key` as text without a key, so they scroll to
  the bottom and clear the selection as typed keys do. Pre-edit is drawn underlined at the
  core's cursor cell, which is also the IME candidate-window position.
- **Menus** (`menus.rs`) list core action ids; items activate `win.do('<id>')` with the
  core's title and show its shortcut as a display-only `accel` attribute. They are rebuilt
  on `ConfigReloaded`. Preferences (`ctrl+,`), Keyboard Shortcuts, Command Palette, Find in
  All Panes, Activity and Toggle Hotkey Window are core actions that come back as
  `WorkspaceEvent::Ui`; the frontend only shows the UI. Toggles (`menus::TOGGLES`:
  `toggle_zoom`, `pin_pane`, `copy_mode`, `toggle_timestamps` and the broadcast choices) are
  stateful window actions (`win.toggle-zoom`, `win.pin-pane`...) that perform the core
  action; every sync, and the open of the main menu or a menu of the menu bar, sets their
  check mark and sensitivity from `action_info` for the focused pane. Frontend-only items:
  About, Move to New Window, the tab overview button, Menu Bar. The last section of the
  main menu has Quit (Keep Programs) and Quit and End Programs when `[restore] processes`
  is active (or plain Quit otherwise): the close button of the last window is a
  quit that keeps the programs in the pty daemon. The menu bar: see "Menu bar".
  The primary menu has "New Window with Profile" and "New Tab with Profile" after New Window
  and New Tab: a submenu with an item per profile of the config (`win.new-tab-profile` /
  `win.new-window-profile` with the name as target, which call
  `ws.open_with_profile(Action::NewTab / NewWindow, focused pane, name)`, as the palette
  does), then a section with "Manage Profiles…" (`win.manage-profiles`: the preferences on
  the Profiles page), alone without a profile. A `_` of a name is doubled (GTK reads one as
  a mnemonic), and a name longer than 40 characters is cut with "…". The window builds the
  menu again on each `ConfigReloaded`, so a profile made, renamed or deleted on the Profiles
  page or in the file shows at once. Debug steps `menu-items`, `menu-activate`, `menu-open`,
  `menu-close`; preset `new-tab-profile` (sway: `grim` saves the open menu).
- **Command palette** (`palette.rs`, Ctrl+Shift+P): the core's `palette_items(query)`
  (actions, open tabs, profiles, colour schemes; fuzzy-ranked by the core) in a
  `GtkListView`, re-queried on every keystroke. Matched characters (`matched`) are bold,
  shortcuts are keycaps in the core's `shortcut_label` order (Ctrl+Shift+O); Up/Down move
  the selection from the search field, Enter or a click runs `run_palette_item`. A disabled
  action (`enabled` false, last in the list) has its title and keycaps in `dim-label` and
  the reason in its subtitle; it is not insensitive, so the selection can move onto it,
  and Enter or a click on it does nothing and keeps the dialog open. The actions of
  `menus::NOT_ON_LINUX` (Import Settings) are left out, as in the menu bar. Escape
  closes it: the search field takes Escape as `stop-search`, so `search_dialog` closes the
  dialog on that signal (Find in All Panes too).
- **Activity list** (`palette.rs`, `show_activity`, no default shortcut; "Activity" in the
  primary menu after Find in All Panes, and in the command palette): the same dialog with
  the core's `activity_items(query)`, one row per pane that needs the user, with the group,
  the place and the directory as subtitle. Enter or a click goes to the pane
  (`run_palette_item("pane:<id>")`); the row "No pane needs you" of an empty list is
  disabled. While lists show (one in each window at most), `pump` calls `refresh_activity`
  after its event loop: when `activity_revision()` changed, each list reads its rows again
  for the text of its field. Only the rows from the first to the last difference are
  replaced (`changed_rows`), and equal rows change nothing. GTK sends a press to the row
  that was under the pointer when the pointer last moved, and gives that row the state
  `PRELIGHT`. When rows move under a pointer that does not move (a pane comes into the list
  or leaves it above the row under the pointer), that is another row. So a capture-phase
  `GtkGestureClick` on the list (the command palette has it too) takes a press on a row
  that is not `PRELIGHT`: the click only selects the row under the pointer (GTK selects it
  on the release), and the next click goes to its pane. A click never goes to a different
  pane than the row under the pointer. Known limit: a row that is replaced while the
  pointer stays on it is not `PRELIGHT` either, so a click on it only selects. A row that
  shows the title of its pane (an OSC 7501 record with no title and no message, OSC 9;4
  progress only, or desktop notifications only) is replaced each time that title changes.
  If that title changes many times each second, a click on that row goes to the pane only
  when no change comes between the last pointer move and the click; else it only selects.
  Enter goes to the pane. The selected pane stays selected and in view (an empty list has
  no selection). Preset `activity` (COMPOSITOR=x11).
- **Find panel** (`find` action, `find_panel.rs`, ADR 0003): a panel over the top right
  corner of the pane that it searches, 8 px from its edges, 432 px wide where the pane
  leaves room, else the pane's width less the margins. It is a child of the `TabContent` of
  that pane, not a bar: to open and close it changes no grid size. Its field takes what the
  other controls leave; below 100 px for the field, the controls go in this order: Match
  Case, Regular Expression, the count, previous/next, close. Every edit or toggle calls
  `search_query`; Enter and the arrow buttons run `find_next` / `find_previous` on the
  searched pane; Escape (in the field or on a button) and the close button close it, clear
  the highlights and give the focus back to the terminal. The field keeps its text: each
  find action selects all of it (also when the focus is already in the field), and a panel
  that opens again searches its pane again (preset `find-keys`, COMPOSITOR=x11). On each
  allocation `TabContent` gives the searched pane the area that the panel covers
  (`Session::set_search_cover`, in device pixels), so `find_next` scrolls a match clear of
  the panel; on each rendered frame the panel is translucent (35 % opacity) while
  `search_match_covered()` is true (the scrollback did not permit to scroll the match
  clear). One panel per window: a focus move
  to another pane leaves it on the pane it searches; the find action in another pane moves
  it there, searches that pane with the same text and clears the old pane's highlights. It
  shows only with the tab of its pane, and closes when its pane closes or its tab goes to
  another window. With the timestamp column, it covers the times of the top rows.
- **Find in All Panes** (`global_find.rs`): `search_all` on every edit (after the search
  delay), one row per pane with its match count and the newest match in context (bold);
  activating a row calls `reveal_match`. `SearchUpdated` refreshes the rows from
  `search_results()` while panes search their history. It is an `AdwDialog` over the
  window, so it does not change the grid size either.
## Terminal pane

- **Crash containment.** The frame tick runs rendering under `catch_unwind`: a panic there
  (for example a wgpu validation error) would otherwise unwind into GTK and abort the whole
  app. A failed pane logs, gets a fresh renderer (twice at most), then keeps its last frame.
- **Rendering.** Each pane has a `Session` handle (`session_handle`) and its own
  `PaneRenderer`. `Notify::Pane` calls `queue_frame()`, which installs a one-shot frame
  clock tick; the tick resizes if needed, calls `fill_frame` only when `needs_render()`,
  renders, and swaps the texture. When `fill_frame` holds a frame back (DECSET 2026
  synchronized output), a short one-shot retry (`RENDER_HOLD_RETRY_MS`, 50 ms) retries
  until the hold ends or times out, and is cancelled immediately by any new wakeup. Idle
  panes cost nothing.
- **Trim.** Each render restarts a one-shot timer (`TRIM_DELAY_MS`, 1 s). When a pane has
  not rendered for that long, the timer returns the released dmabufs to the renderer and
  calls `Renderer::trim`: the pane keeps the frame GTK shows and one spare. GTK releases
  old frames soon (not measured), so after 1 s only the shown frame is held. The spare
  prevents a new buffer after each pause in typing. Then the timer starts a second one-shot
  timer: when the pane has not rendered for `DROP_SPARE_DELAY_MS` (30 s), it calls
  `Renderer::drop_spare`, and the pane keeps only the frame GTK shows. The next frame
  creates a buffer again (about 1 ms more for a 4010x3236 pane on radv). The timers hold
  the pane weakly and do not render or draw. A render stops the pending timer. After the
  second timer, no timer runs until the next render. `PYTTY_LOG=debug` shows each step and
  what GTK holds at that time (see "Debug log").
- **Textures.** Preferred: the renderer's dmabuf target, wrapped in a `GdkDmabufTexture`
  (XB24 for opaque panes with premultiplied AB24 fallback, LINEAR) whose release callback returns the buffer
  through a queue drained before the next render or trim. The pane sits in a
  `GtkGraphicsOffload` widget with offload disabled by default (opt in with
  `PYTTY_GRAPHICS_OFFLOAD=1`), because GTK 4.24's Wayland subsurface path overwrites
  `has_pending_subsurface_commits` across split panes and leaks `wl_surface.frame` callbacks
  on bufferless subsurfaces (GTK #6993); `GdkDmabufTexture` still composites zero-copy in GSK.
  Fallback (`PYTTY_RENDER=offscreen`, or the driver cannot export, for example lavapipe without
  `/dev/udmabuf`): offscreen render + `read_pixels` into a `GdkMemoryTexture`. `PYTTY_LOG=warn`
  shows the reason, `PYTTY_LOG=debug` shows the export path (see "Debug log").
- **Size and scale.** Device pixels = allocation x `GdkSurface::scale()` (fractional,
  updated on `notify::scale`). The renderer computes the grid (`grid_size_for`, padding from
  `[window] padding`), and `Session::resize` gets cols, rows, cell size and padding. Font
  family, ligatures and line height come from `[font]`, the size from the window snapshot
  (`FontSizeChanged` re-rasterizes).
- **Drawing 1:1.** The texture is device-sized, so each texel must land on one device
  pixel. At fractional scales a pane's origin can fall between device pixels (a 46 px header
  at 1.25 puts it at 57.5), so `device_aligned_rect` snaps the origin down to the device grid
  (`compute_point` to the native plus `surface_transform`) and sizes the rect as texture /
  scale. It is drawn with plain `append_texture`: `append_scaled_texture(.., Nearest, ..)`
  makes GSK render the node into a logical-size offscreen at any scale but 1 and upscale
  that, which blurs text and drops hairlines (box drawing). See Verification for the check.
- **Mouse.** A legacy event controller forwards press, release and motion in surface
  pixels to `Workspace::mouse` (selection, click counting, reporting, focus). `Ignored`
  right clicks open the context menu, middle clicks paste the primary selection. While
  `selection_autoscrolling` says a selection drag left the pane (GTK keeps sending motion
  during the implicit grab), a `glib::timeout_add_local` of `SELECTION_AUTOSCROLL_INTERVAL`
  ticks `selection_autoscroll_tick` until it returns false; release and dispose stop it.
  Preset `selection-autoscroll` checks it.
- **Links.** While the link modifier (`ws.link_modifier()`, Ctrl) is held, motion calls
  `set_hover(pane, cell)` so the link under the pointer is underlined (pressing or
  releasing Ctrl updates it in place); Ctrl-click calls `open_link` instead of selecting.
  A right click on a file adds a section to the context menu (`menus::file_context`): Run in
  Split Pane and Open in Text Editor. With Ctrl it opens also when the program reports the mouse.
  The core starts the program of a rule (`[[links.open]]`) and the editor. `OpenUrl` goes to
  `GtkUriLauncher`; `OpenFile` (the default application) goes to `GtkFileLauncher`, and inside
  Flatpak to `xdg-open` on the host. `ShowInFileManager` calls the D-Bus service
  `org.freedesktop.FileManager1` (`file_manager.rs`): `ShowFolders` for a folder, `ShowItems` for a
  file, which is then selected in its folder. The startup id of the call is an activation token of
  the Wayland compositor, so the window of the file manager gets the focus. X11 and a compositor
  without `xdg-activation` give no token. A desktop without the service opens the folder
  as `OpenFile` does. A failure of these and `ProgramFailed` (a program that did not start)
  show a toast with the reason. See "Links in the Flatpak". The
  pointer follows `session.mouse_shape()`: a hand over links, else the program's
  OSC 22 shape, else the arrow while the program has mouse reporting on, else the I-beam.
- **Scroll.** Touchpad pixels x 2.5 / cell height and wheel notches x 3 go to
  `Workspace::scroll` as fractional lines; the core routes them (scrollback, mouse
  reporting, alternate-screen arrows). The gain 2.5 (`TOUCHPAD_GAIN` in
  `terminal.rs`) is GTK's `MAGIC_SCROLL_FACTOR`: each `GtkScrolledWindow` multiplies
  touchpad pixels by it, so the scrollback moves as far as the other applications. A
  program with mouse reporting (`session.wheel_reported()`) gets the pixels with no gain,
  because it multiplies each wheel report itself. The scroll controller has the `KINETIC`
  flag: when the fingers lift, `decelerate` gives their velocity in units per second
  (GTK's documentation says per millisecond, its code divides the sum of the deltas of the
  last 150 ms by milliseconds and multiplies by 1000). The same conversion makes it lines
  per second for `Workspace::scroll_glide_start`, and a tick callback on the frame clock
  calls `scroll_glide_tick` until it returns false. The glide slows down as GTK's does
  (v0 * e^(-4t)). It stops when the fingers touch the touchpad again (`scroll-begin`), at
  the top or the bottom of the scrollback, at a click, a key press that sends bytes, a
  paste or a new scroll, and after a frame gap of more than 250 ms (a hidden tab gets no
  ticks). With mouse reporting the glide goes to the program as wheel reports, with no
  gain, as the momentum events of macOS do; the core cannot see an edge there, so the
  glide runs to its end. A glide ends when mouse reporting turns on or off. X11 gives
  wheel units, so no gain there;
  the glide on X11 needs a stop event from GDK and is not tested. Preset `scroll-glide` checks the glide.
- **Clipboard.** `CopyToClipboard` / OSC 52 writes set the clipboard or primary
  selection; `PasteRequested` reads it and calls `paste`; `NeedsConfirmation` shows an
  `AdwAlertDialog` before `paste_unchecked`. Dropped files are shell-quoted and pasted.
  Paste Escaped (`paste_escaped`, Ctrl+Shift+Alt+V; after Paste in the right-click menu
  and in Edit of the menu bar): `PasteEscapedRequested` reads the clipboard as
  `PasteRequested` does and calls `paste_escaped(pane, text)`. A `QuotedPaste::NeedsConfirmation(quoted)` of it or of
  `insert_path_commit` shows the dialog of dropped files (`shell_quote::WARNING` and
  `preview(quoted)`; `paste_unchecked(pane, quoted)` on Paste). Debug step `clipboard`;
  preset `paste-escaped`.
- **Dim inactive panes.** Panes other than the focused one (the pinned pane included) get
  a background veil of `window.dim_inactive_panes` opacity (0 turns it off).
- **Per-pane appearance.** `PaneAppearanceChanged` (automatic profile switching, `pytty
  set-badge`) re-reads `ws.pane_font_config(pane)` for the renderer. Badges and the visual
  bell are drawn by the renderer from the frame; the frontend only plays the bell sound.
- **Cursor blink** runs a 600 ms timer only while the pane has focus and
  `cursor_blinking()` is true.
- **Find** (`ShowFind`): `search_query` on every edit with the regex and case toggles;
  invalid patterns show the error; the count refreshes from `search_status()` after each
  rendered frame of the searched pane.

## Texture path findings (2026-10-19, Docker fedora:44, Mesa 26.2.4 lavapipe)

Probed with a throwaway program (wgpu 30.0.1 + ash 0.38 + gtk4 0.11.5) under headless weston:

- **wgpu headless on lavapipe works**: Vulkan adapter "llvmpipe", offscreen render + buffer
  readback of a 64x32 RGBA8 target in about 1 ms.
- **dmabuf export needs `/dev/udmabuf` and `/dev/dma_heap/system`** in the container. Without
  them lavapipe reports LINEAR RGBA8 `DMA_BUF` memory as importable only. The colima VM kernel
  has both, so `scripts/linux.sh` passes them by default (`PYTTY_NO_DMABUF=1` disables). With
  them: wgpu enables `VK_KHR_external_memory_fd` itself, `VULKAN_EXTERNAL_MEMORY_DMA_BUF`
  (import) becomes available, and exporting works.
- **Export recipe that works**: ash `VkImage` R8G8B8A8_UNORM, `LINEAR` tiling,
  `ExternalMemoryImageCreateInfo(DMA_BUF)`, dedicated `ExportMemoryAllocateInfo(DMA_BUF)`
  allocation, `vkGetMemoryFdKHR`, offset/stride from `vkGetImageSubresourceLayout`; wrap with
  `hal::vulkan::Device::texture_from_raw(.., TextureMemory::External)` +
  `wgpu::Device::create_texture_from_hal`, render into it with ordinary wgpu passes. wgpu 30
  only has dmabuf *import* (needs `VK_EXT_image_drm_format_modifier`), so export stays ours.
  Real GPUs should prefer an optimal-tiling image with a DRM modifier
  (`VK_EXT_image_drm_format_modifier`) negotiated against `gdk_display_get_dmabuf_formats()`.
  The recipe with `LINEAR` tiling works on lavapipe only, see the radv findings below.
- **GTK side works**: GDK advertises 160 dmabuf formats including `AB24` (ABGR8888, i.e.
  Vulkan RGBA8) with the LINEAR modifier; `GdkDmabufTextureBuilder` builds the texture and its
  pixels match (GL and Vulkan GSK renderers, and cairo via the mmap downloader).
- **Offload**: inside `GtkGraphicsOffload` GTK creates the subsurface, and with
  `GDK_DEBUG=force-offload` it attaches the dmabuf texture to it. With default heuristics it
  composited instead in this setup (probably because the test texture was scaled 64x32 to
  1024x640). This still needs checking on real hardware with 1:1 textures.
- **Interim `GdkMemoryTexture` path** (until export lands, and as the fallback when the
  driver cannot export): render to a wgpu texture, `copy_texture_to_buffer` into one of 2-3
  persistent `MAP_READ` staging buffers (row pitch is 256-aligned, pass it as the stride; no
  repacking), map and wrap the bytes in `glib::Bytes`, build with `GdkMemoryTextureBuilder`.
  Use `set_update_texture(previous)` + `set_update_region(dirty rows)` (GTK 4.16+) so GTK
  uploads only the damaged rows (`Frame` already carries per-row dirty flags). Format:
  `R8g8b8a8Premultiplied` for `Rgba8Unorm` (premultiplied matters once `background_opacity`
  is below 1). Map after the GPU finishes (`device.poll`) on the frame tick; the copy is
  milliseconds on lavapipe for a full window.

### radv findings (Radeon 8060S, Mesa 25.2.8 on the host, 26.2.5 in the Flatpak runtime)

- **radv does not export `LINEAR` tiling.** For the `DMA_BUF` handle type,
  `radv_get_external_image_format_properties` (`src/amd/vulkan/radv_formats.c`) reports the
  format as not supported unless the tiling is `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT`.
  Thus the lavapipe recipe above failed with "Requested format is not supported on this
  device", and the app used the `GdkMemoryTexture` fallback.
- **Export with the LINEAR modifier works.** wgpu-hal 30 enables
  `VK_EXT_image_drm_format_modifier`, `VK_EXT_external_memory_dma_buf` and
  `VK_KHR_external_memory_fd` on each device that has them, also when no feature asks for
  them. The exporter creates the image with `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT` and a
  one-entry `VkImageDrmFormatModifierListCreateInfoEXT` (`DRM_FORMAT_MOD_LINEAR`). It reads
  the modifier back with `vkGetImageDrmFormatModifierPropertiesEXT`, and offset and stride
  with `VK_IMAGE_ASPECT_MEMORY_PLANE_0_BIT_EXT`. Drivers without the extension keep `LINEAR`
  tiling, for example lavapipe in the fedora:44 container. lavapipe of the host Mesa 25.2.8
  has the extension and uses modifier tiling.
- **radv modifiers of `R8G8B8A8_SRGB`**: `0x02000000186abb04` and `0x020000001866bb04` (2
  planes), `0x0200000018667b04` and `0x0200000018637b04` (3 planes), `0x0200000018601b04`,
  `0x0200000000000a04` and `0x0` (LINEAR) with 1 plane. All of them have `COLOR_ATTACHMENT`
  and `TRANSFER_SRC`. The extra planes hold DCC compression metadata. A future modifier
  negotiation with GDK must handle them.
- **Memory type.** The first memory type that radv allows for the image is `DEVICE_LOCAL`
  without `HOST_VISIBLE`, and `mmap` of a dmabuf on that memory fails with `EPERM`. Thus the
  exporter prefers `DEVICE_LOCAL | HOST_VISIBLE` memory, then `HOST_VISIBLE` memory, so that
  CPU readers can map the dmabuf.
- **GTK shows these dmabufs correctly under headless weston** (2026-11-22,
  `PYTTY_GPU=1 PYTTY_LOG=trace just linux screenshot tour`: the fedora:44 container with the render
  node of the host, radv of Mesa 26.2.6). The screenshots are correct. GTK releases the
  previous frame approximately 2 ms after it gets the next frame, thus each pane keeps 2
  buffers. Mutter is not verified yet.

## Quick terminal and global hotkey

Research (2026-10, GNOME part 2026-11): a global hotkey on Linux has two halves, triggering
and placement, with different support on each desktop.

1. **Triggering from anywhere**: the xdg-desktop-portal **GlobalShortcuts** portal (v2).
   Supported by GNOME 48+, KDE Plasma 5.27+, Hyprland (with xdg-desktop-portal-hyprland).
   Not supported by wlroots compositors (Sway, river: xdg-desktop-portal-wlr has no
   implementation). The app proposes `hotkey.shortcut` as the trigger; the desktop shows an approval
   dialog and owns the final binding, which the user changes in desktop settings (or through
   `ConfigureShortcuts`, portal v2). `Activated` carries an `activation_token` we pass to
   `gtk_window_set_startup_id` so Wayland focus-stealing prevention lets the window take focus.
   The trigger is `hotkey.shortcut` (core syntax, converted to the XDG format, e.g.
   `ctrl+grave` to `CTRL+grave`); it is empty by default, so no session is made and no
   desktop asks anything until the user records a shortcut. The session is re-created when
   it changes, and an empty shortcut turns it off. Preferences > Hotkey Window shows the status: which way the hotkey is
   active, or why it is not.
2. **GNOME without the portal** (GNOME 46 and older; for example Ubuntu 24.04 has
   xdg-desktop-portal-gnome 46.2, whose `gnome.portal` lists no
   `org.freedesktop.impl.portal.GlobalShortcuts`, so the portal frontend has no
   `org.freedesktop.portal.GlobalShortcuts` interface and ashpd returns
   `PortalNotFound`). When the portal or its session cannot be made,
   `XDG_CURRENT_DESKTOP` names GNOME and the config file sets `hotkey.shortcut`
   (the recorder writes the line), pytty keeps
   one custom shortcut of GNOME Settings (`gnome_keys::set_hotkey`), which
   gnome-settings-daemon runs: path
   `/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/pytty-hotkey-window/`,
   name "pytty Hotkey Window", binding `hotkey.shortcut` as a GTK accelerator
   (`<Control>grave`). The command is `gapplication action com.perkelelabs.PyTTY
   toggle-quick-terminal` in the Flatpak (the app action over D-Bus; D-Bus activation
   starts pytty when it does not run, and no sandbox starts per press), else this program
   with `--toggle-quick-terminal`. pytty writes the binding, the command and the name first,
   then adds its path to the end of `custom-keybindings`; the other custom shortcuts and
   their order stay. A change of `hotkey.shortcut` writes it again; an empty shortcut (also no
   `shortcut` line: the default) or an active portal removes the path from the list and
   resets the three keys. pytty adds a GNOME shortcut only for a shortcut that the user
   recorded or wrote: that is a lasting change of another program's settings, which stays
   after an uninstall. Writes go through the same host
   `gsettings` as the Keyboard Shortcuts page (`env PATH=<system directories>`, see "GNOME
   shortcuts from the Flatpak"), on a worker thread, one change at a time. The status says
   "Active: Ctrl+` through a GNOME custom shortcut", the `gsettings` error, or without a
   `shortcut` line "Off: record a shortcut below to turn the hotkey window on". The shortcut stays when pytty
   quits, so the hotkey also starts pytty; remove it with an empty shortcut (Backspace in
   the recorder), with Revert, or in Settings > Keyboard. gnome-settings-daemon 46 starts the command without a startup notification
   ID (`G_APP_INFO_CREATE_NONE`), so the press brings no activation token. In the Mutter 46
   source, a window that maps without a timestamp takes the focus, but an activation
   without a valid token only marks a visible window as "demands attention". Thus a hidden
   quick terminal shows with the focus, and one that is visible behind another window does
   not come to the front. With `hide_on_focus_loss` (the default) the quick terminal is
   always hidden before a press shows it. (Read from the source, not yet tested on a GNOME
   session.)
3. **Fallback everywhere else** (Sway, X11 WMs, or portal disabled): `pytty
   --toggle-quick-terminal` asks the running instance over the scripting socket (or starts
   pytty showing the quick terminal), so it can be bound as a custom shortcut in any
   desktop. In the Flatpak the command is `flatpak run com.perkelelabs.PyTTY
   --toggle-quick-terminal` (the host has no `pytty`). The "Toggle Command" row of the
   Hotkey Window page shows the command of this install with a copy button. The desktop
   file also exposes it as a jump-list action (`app.toggle-quick-terminal` over D-Bus).
4. **Recording the shortcut**: the Shortcut row of the Hotkey Window page is the row of the
   Keyboard Shortcuts page (`ShortcutsPage::hotkey_row`, a `Target::Hotkey`): a click opens
   the same dialog, Escape cancels, Backspace writes `shortcut = ""` (off), a recorded key
   is always written. Revert removes the line: the hotkey window is off again (the default
   is empty), pytty drops the portal session or removes its GNOME custom shortcut, and the
   Status row says that it is off. The dialog names GNOME's shortcuts that use the chord,
   but not pytty's own custom shortcut, and a pytty action that has the chord ("The
   hotkey takes it first"; Set Anyway).
5. **Drop-down placement** (`src/ui/quick.rs`). Wayland gives clients no window position;
   a quake-style panel needs `wlr-layer-shell`, which KDE, wlroots compositors and Hyprland
   support but **GNOME/Mutter does not** (Ghostty documents the same limit). What each
   `[hotkey]` option does, by `quick::Desktop` (decided once from the GDK backend,
   `gtk_layer_is_supported()` and `XDG_CURRENT_DESKTOP`):

   | Option | layer-shell (KDE, Sway, Hyprland) | X11 (any EWMH window manager) | GNOME on Wayland, other Wayland |
   |---|---|---|---|
   | `position` | anchors: its edge, and the two edges across when the window is as wide (or high) as the screen; a smaller window is anchored to its edge only and the compositor centres it; all four edges for `fullscreen` | pytty moves and sizes the window (Xlib) | only the size: the compositor chooses the place; `fullscreen` is the full-screen state |
   | `height`, `width` | a share of the screen, or rows and columns | a share of the work area (`_NET_WORKAREA`, `_GTK_WORKAREAS`), or rows and columns | a share of the screen, or rows and columns; Mutter keeps the window in the work area |
   | `screen` | `primary` is the first monitor of GDK (on layer-shell its order can change between runs; on X11 it is the primary monitor); `pointer` and `focused` let the compositor choose | pointer (`XQueryPointer`), active window (`_NET_ACTIVE_WINDOW`), primary | no effect: Mutter opens a new window on the screen with the pointer |
   | `animation_ms` | slide: the margin of the anchored edge | slide: the window moves in from its edge | no effect: the compositor animates the window |
   | `all_workspaces` | always: a layer surface is on every workspace | `_NET_WM_DESKTOP` = all, after each map | no effect: a new window opens on the workspace in use |
   | `hide_on_focus_loss` | yes | yes | yes |

   With pytty's GNOME Shell extension (item 6), GNOME on Wayland gets the X11 column,
   except for `animation_ms`: there is no animation, and the hotkey window always shows and
   hides at once.

   `animation_ms = 0` turns the slide off: pytty sets no slide (`quick::slide_state` is
   `none`), so the window shows when it maps and hides at once (`set_visible(false)`). In
   the preferences the Animation row shows 0 as "Off" (`quick::show_off`: the spin row
   takes letters, its `output` signal writes "Off" and `input` reads it back). The default
   stays 150.

   `height` and `width` in rows and columns become logical pixels in pytty
   (`quick::lengths`, the core's `hotkey_lengths`): the cell size of the font of the hotkey
   window (`hotkey.profile` at the window's zoom, `Workspace::hotkey_font_config`) at the
   scale of the screen (`gdk::Monitor::scale`, from `pytty_render::cell_metrics`), plus the
   padding on both sides and what the window always adds (`quick::window_frame`: the CSS
   border and padding of the window, 5 pixels at each side on X11 without a compositor), in
   whole logical pixels that hold the cells, as the terminal widget measures itself. The
   row of the tabs and the config problem banner are not counted: the row shows only with
   two tabs or more, and both take rows from the terminal while they show, so the window
   keeps its size (ADR 0001).
   The find panel is an overlay of its pane (ADR 0003) and adds nothing. The size follows a
   change of the options, the profile and the zoom of the hotkey window (`FontSizeChanged`
   calls `quick::config_changed`) at once while the window shows, and the screen that the
   window enters (`enter-monitor`). In the preferences, Height and Width are spin rows with
   a drop-down of the unit ("%", "rows" or "columns") and a reset button when the file sets
   them, also to a value that pytty skips (`ExtentRow`, `src/ui/extent_row.rs`); not set or
   skipped, they show the default of the selected position.

   The quick terminal opens with `hotkey.profile` (`Workspace::open_hotkey_window`), and so
   do its new tabs; another profile in the preferences applies at once to its open tabs that
   used the old one (`Workspace::follow_hotkey_profile`: colours, font, timestamps).
   On each desktop the quick terminal has no title bar (`set_decorated(false)`): its top row
   has only the tabs and shows when it has two tabs or more (`TopRow::show_only_tabs`). On
   X11 it also has
   `_NET_WM_STATE_SKIP_TASKBAR` and `SKIP_PAGER`. GTK 4 has no call to move a window and no
   API for the pointer or another app's window, so `quick::x11` uses Xlib through `x11-dl`
   (`gdk4-x11` with its `xlib` feature, which `ashpd` already builds): `XMoveWindow` on the
   window's XID after each map, as the window manager places each new map itself. The slide
   moves the window on X11, and on layer-shell the margin of the anchored edge, from one
   pixel row in view (a surface out of view gets no frame callbacks, and GTK's frame clock
   would stop) to 0, eased, over `animation_ms`; it hides the same way. It does not slide
   from an edge that another screen touches (`quick::slide_stays_on`): the slide starts
   with the window just outside its screen, and that part would show on the other screen.
   X11 moves the window there, and Sway draws the part of a layer surface outside its
   output on the output next to it (preset `quick-screens`, two outputs; also with a window
   of 20 rows at the centre of the right edge). The window then
   shows and hides at once, as with 0. On layer-shell with Screen "Pointer" or "Focused"
   the compositor chooses the output, so pytty checks the screen that it guessed.
   A change of the
   config applies at once to a quick terminal on screen (`quick::config_changed` from
   `ConfigReloaded`), and to a hidden one when it shows. On GNOME and other Wayland
   desktops the size follows the screen that the window enters (`enter-monitor`), and the
   size from before full screen comes back first when the window leaves it, so pytty sets
   its size again after that.

   **GNOME (Mutter 46, the source of Ubuntu 24.04's mutter 46.2)**: a client cannot choose
   the place of a new toplevel. `meta_window_place` (`src/core/place.c`) centres a Wayland
   window over its transient parent (`xdg_toplevel.set_parent`, lines 845 to 879), centres
   dialogs and, with `center-new-windows`, normal windows (`window_place_centered`,
   lines 378 to 388), and else tries the window centred in the work area, then below or to
   the right of other windows, then cascades from the top-left corner (`find_first_fit`,
   lines 559 to 685; lines 966 to 973). The monitor is the one with the pointer
   (`meta_backend_native_get_current_logical_monitor`, `src/backends/native/
   meta-backend-native.c` lines 261 to 271). Auto-maximize never applies, as Mutter
   marks every Wayland window undecorated (`src/wayland/meta-window-wayland.c` line 853;
   `place.c` line 941). `constrain_fully_onscreen` (`src/core/constraints.c`, lines 1733
   to 1758) shrinks a new window that asks for more than the work area to fit in it. Requests that
   look like ways to place a window, and why pytty does not use them: `xdg_positioner` is
   only for popups, which need a parent surface, take the keyboard only with a grab, and
   close on a click elsewhere; `xdg_toplevel.set_maximized` fills the whole work area and
   Mutter ignores the maximum size of a maximized window (`constraints.c` line 1245); the
   tiled states are only sent by the compositor, there is no request for them;
   `xdg_toplevel.set_fullscreen(output)` moves the window to that monitor
   (`src/wayland/meta-wayland-xdg-shell.c` lines 493 to 520), but only for full screen;
   `gtk_surface1.set_modal` makes a modal dialog, which Mutter centres, a side effect of a
   modal hint that pytty must not depend on. GNOME 46 has no D-Bus or portal interface
   that places another app's window (`org.gnome.Shell.Eval` works only in unsafe mode).
   Measured with headless GNOME Shell 50.6 (`COMPOSITOR=gnome`, `quick-gnome` preset):
   main c0ac456 put the quick terminal in the centre for each position and did not go
   full screen (`fullscreen` gave 0,32 1600x968, a normal window); now the size follows
   the position (`top` 1600x400, `left` 640x968 in the 1600x968 work area), `fullscreen`
   is the full-screen state, and on a second screen the size is that screen's. GNOME 50
   places a window differently from 46 (it cascades from the centre), and a window that
   maps without an activation token gets the focus only now and then; the preset gives it
   the focus through the shell. In the preferences, the rows of `position`, `screen`,
   `animation_ms` and `all_workspaces` add one sentence that says what GNOME does instead
   (`Desktop::note`); while the extension is active, only `animation_ms` has a note:
   "No effect on GNOME: always instant show and hide."
6. **GNOME Shell extension "PyTTY Terminal Extensions"** (`apps/linux/gnome-shell-extension/`:
   `extension.js`, `windows.js` for the terminal windows, `frame.js`; UUID
   `pytty@perkelelabs.com`; pytty's side in `src/ui/gnome_extension.rs`). It runs
   in GNOME Shell, which can move a window: it puts the hotkey window where `[hotkey]`
   says, and each terminal window at the place that the core gives it (its home place, ADR
   0022).

   **Only GNOME on Wayland**: `Desktop::uses_extension` (`src/ui/quick.rs`, unit-tested
   for GNOME, KDE, Sway, Hyprland, GNOME on X11 and an unknown Wayland desktop) is true for
   `Desktop::Gnome` only. Everywhere else pytty serves no D-Bus object, runs no host
   command for the extension, shows no row and writes no log line about it; GNOME on X11
   gets the Xlib placement. No package installs the extension: the files are in the pytty
   binary (`include_str!`) until the user selects Install. From a source tree,
   `just install` and `just ext-install` also install it on GNOME (below).
   `metadata.json` lists GNOME Shell versions only. The extension stays idle where pytty
   serves no object (GNOME on X11).

   **D-Bus contract 3.** pytty is the service on its own name `com.perkelelabs.PyTTY` (no new
   Flatpak permission: the D-Bus proxy of Flatpak lets any peer outside the sandbox call
   methods of the app and lets the app send signals, `flatpak-proxy.c` of xdg-dbus-proxy,
   lines 85 to 105 and 2999 to 3028, main branch). Object `/com/perkelelabs/PyTTY/ShellExtension`,
   interface `com.perkelelabs.PyTTY.ShellExtension`:

   | Member | Direction | Content |
   |---|---|---|
   | Property `Version` | read | `u`, 3: the contract |
   | Method `Hello` | extension to pytty | `a{sv}`: `version` (`u`, the extension), `contract` (`u`, the `Version` that it reads), `shell` (`s`, the GNOME Shell version) |
   | Method `Goodbye` | extension to pytty | none |
   | Method `Screens` | extension to pytty | `aa{sv}`, one for each connected screen (a logical monitor of `GetCurrentState`): `connector`, `vendor`, `product`, `serial` (`s`), `x`, `y` (`d`, its origin in the arrangement), `width`, `height` (`d`), `scale` (`d`), `primary` (`b`); all lengths in logical pixels. Sent after `Hello`, and after each change of the monitors or of a work area, also when the list is the same |
   | Method `GetHotkey` | extension to pytty | `a{sv}`: `window` (`s`, the GTK window object path of the hotkey window, empty when there is none), `position` (`s`), `screen` (`s`), `height` and `width` (each `a{sv}` with `share` (`d`, a share of the work area) or `pixels` (`d`, the logical pixels of its rows or columns)), `animation_ms` (`u`), `all_workspaces` (`b`) |
   | Signal `HotkeyChanged` | pytty to extension | the same `a{sv}`, when it changes; pytty sends it once when it serves the object |
   | Method `GetWindows` | extension to pytty | `(u aa{sv})`: the serial of the list, and for each terminal window `window` (`s`, its GTK window object path) and, while it waits for a place, `target` (`a{sv}`, below) |
   | Signal `WindowsChanged` | pytty to extension | `u`, the new serial: a target came, changed or went |
   | Signal `Restarting` | pytty to extension | none: pytty restarts (an update), its windows close and the new pytty opens them again. The extension (`VERSION` 5) keeps each workspace with a terminal window for 10 s (`Main.wm.keepWorkspaceAlive`), so that GNOME does not remove a workspace that is empty for a moment. The signal goes through the bus daemon, but the unmaps go directly to Mutter, so a window can close before the signal comes. Thus the extension keeps the workspace of each terminal window that closes for 1 s, and `Restarting` in that time keeps it for 10 s too (`WorkspaceHolds` in `frame.js`; a 1 s hold does not shorten a hold of `Restarting`). After a normal close an empty workspace goes 1 s later |
   | Method `Applied` | extension to pytty | `u`: the serial of the list that the extension has now |
   | Method `WindowFrame` | extension to pytty | `a{sv}`: `window` (`s`), `screen` (`s`, a connector), `state` (`s`: `normal`, `maximized`, `fullscreen`, or `other` for a window that GNOME tiled), with `normal` also `x`, `y`, `width`, `height` (`d`, logical pixels from the corner of the screen), `placed` (`b`: the confirmation of a target), and from `VERSION` 5 `workspace` (`u`, the index; absent on all workspaces), `all_workspaces` and `minimized` (`b`) |

   A `target` has `state` (`normal`, `maximized` or `fullscreen`), and `screen` (a
   connector of the last `Screens`; absent: the screen with the pointer), `x` and `y`
   (logical pixels from the corner of the screen; absent: centred in the work area, one
   step of 32 pixels down and to the right while another terminal window has its corner
   there), `width` and `height` (logical pixels; absent: the size that the window has).
   The extension does not read the frame of a target that is not `normal`; a full screen
   target at the opening has only `state`, as pytty asks GTK for full screen on its
   monitor. A target of a window that has not shown can also have `workspace` (`u`, an
   index), `all_workspaces` and `minimized` (`b`, sent only when true), and a restored
   window has `order` (`u`, its place in the session file, which pytty writes in the order
   of the last focus) and `focus` (`b`, the window that had the focus last). An extension
   older than `VERSION` 5 ignores these keys (ADR 0026).

   The extension watches the name (never with auto start), reads `Version`, says `Hello`,
   sends `Screens` and reads `GetHotkey` and `GetWindows`. pytty serves the object in
   `dbus_register`, before it asks for its bus name, so an extension that sees the name
   finds the object; `startup` removes it on GNOME on X11. An extension that asked too
   early (a remote error, which it does not log) greets at the first signal. pytty knows
   that the extension is active between a `Hello` with `contract` 3 and `Goodbye`, or until
   the sender leaves the bus. A new key in an `a{sv}` needs no new `Version`; a change that
   an old extension cannot use does, and the preferences then offer Update (the
   extension's `VERSION` is older than pytty's, or its files differ). The constants in
   `extension.js` and `gnome_extension.rs` are checked against each other by a unit test.
   The extension of an older pytty (contracts 1 and 2, another UUID and another object)
   finds no object and does nothing, also next to this one (preset `extension-two`);
   `just ext-uninstall <uuid>` removes it (ADR 0022 names its UUID), and `just install`
   removes it before it installs this one.

   pytty ignores a `Hello` without `contract` 3, and takes `Screens`, `Applied` and
   `WindowFrame` only from the sender of the last valid `Hello`. It checks `Screens` (at
   most 16 screens; each `connector` there, not empty and unique; each text at most 128
   bytes; each number finite; the width, the height and the scale above 0) and
   `WindowFrame` (an open terminal window that is not the hotkey window, a connector of
   the last `Screens`, a known state; with `normal` the width and the height from 1 to
   32767, `x` and `y` from -32767 to 32767). Each call succeeds, also an ignored one;
   `PYTTY_LOG=debug` shows each message as `extension: ...`, and the reason of an ignored
   one.

   **The targets and the show gate** (`src/ui/gnome_extension/gate.rs`, a pure state
   machine with unit tests). While an extension of contract 3 has greeted and sent its
   `Screens`, each terminal window that opens gets a target (the place of
   `wait_for_target`: the connector, the position and the size of its place on a screen,
   else only its size and state; a full screen window only its state, as GTK makes it full
   screen on the monitor; a window that a tab leaves for `normal`). The core gets each
   `Screens` (`set_screens`), and each window gets the target of its home place or none
   (T1). Each change of a target gets the next serial of the list, and the turn of the main
   loop ends with one `WindowsChanged`. pytty shows a new window after the extension says
   `Applied` with its serial or a later one, at the latest 250 ms after the activation at a
   cold start and 100 ms after a later window opens; at that limit the window shows and
   keeps its target while the extension is there (it then applies the target to the window
   that shows). A `WindowFrame` with `placed` ends the target only when the extension had
   the target's list before it (its serial is at most the last `Applied`); an earlier one
   counts as no confirmation, and the core ignores each report of a window that waits for
   a target. A target that is not confirmed in 2 s goes. `Goodbye` or the end of the
   extension's bus name ends each target and shows each held window.

   **The state file** `gnome-extension` in the state directory (`~/.local/state/pytty`, in
   the Flatpak its own) has the contract of the extension that greeted, `3`: a `Hello`
   writes it. A start with the file waits up to 250 ms from the activation for the
   extension's `Screens` before it opens the first windows (pytty holds the application,
   which has no window yet, and a quit then does not save the session); with no greeting
   in that time it removes the file, and the next start forgets the screens of the saved
   places. A start
   with no file waits for nothing. With no extension of contract 3 nothing waits and no
   window has a target.

   **The window.** GTK 4 gives Mutter the application id, the window object path
   (`/com/perkelelabs/PyTTY/window/<id>` of a `GtkApplicationWindow`; `PyTTYWindow` is an
   `AdwApplicationWindow`) and the unique bus name of each new toplevel
   (`gtk_surface1.set_dbus_properties`, gtk 4.22.5 `gdk/wayland/gdktoplevel-wayland.c`
   lines 1016 to 1018 and 2443 to 2467, `gtk/gtkapplication-wayland.c` line 139), again for
   each show, as GTK makes a new toplevel then. Mutter 46 makes the `MetaWindow` at
   `get_toplevel` (`src/wayland/meta-wayland-xdg-shell.c` line 2122) and emits
   `window-created` at once, before the properties; they come with
   `notify::gtk-window-object-path` (`src/core/window.c` lines 7274 to 7310). The
   extension accepts a window only when the three values are the ones of the pytty that
   owns `com.perkelelabs.PyTTY`, and the path is the `window` of `GetHotkey` (the hotkey window)
   or a path of the last `GetWindows` (a terminal window, below). Each other window of
   pytty, such as Preferences, is never touched. For the hotkey window it then: chooses
   the monitor (`screen`: pointer, the monitor of the focus window, or primary), computes the frame in
   the monitor's work area with `frame.js` (the core's rule, see below), moves the window
   to that monitor and its frame, keeps it above, sticks or unsticks it
   (`all_workspaces`), and at map places it again and gives it the focus
   (`Main.activateWindow`). In full screen it only chooses the monitor; pytty asks for the
   state. It places the window again on `HotkeyChanged`, when the monitors or work
   areas change, and when the window leaves full screen. The first visible frame is at
   the right place: the extension moves the window in the `map` signal, before GNOME
   draws it. Its size is pytty's own guess (the share of the whole screen) for one round
   trip (about 0.1 s): Mutter 46 sends the first configure with 0x0 and takes the
   extension's size only after the first buffer (`WAYLAND_DEBUG` trace in the evidence).
   No slide: GNOME's open animation ends with `_mapWindowDone`, which removes the window
   actor's transitions and resets its translation (gnome-shell 46.0
   `js/ui/windowManager.js` lines 1534 to 1545), so a slide would stop after 0.15 s.

   **The screen.** Mutter opens each new window on the monitor with the pointer
   (`meta_backend_get_current_logical_monitor`, `src/core/place.c`), and each show of the
   hotkey window is a new window. No frame may show the window on another monitor (preset
   `extension-screen`). Mutter moves a Wayland window at once only when its size stays: a
   move with a new size waits until pytty answers with a buffer of that size, one round
   trip (`src/wayland/meta-window-wayland.c` lines 393 to 448). So the extension first
   moves the window with its present size into the work area of the target monitor
   (`move_frame`; the constraints never change the size of a move, `src/core/constraints.c`
   `do_screen_and_monitor_relative_constraints`), then asks for the frame
   (`move_resize_frame`). It does not use `move_to_monitor` for a window that is not full
   screen: that call starts GNOME's size change animation (`META_SIZE_CHANGE_MONITOR_MOVE`,
   `src/core/window.c` line 4173; gnome-shell 46.0 `js/ui/windowManager.js` lines 1287 to
   1411), which keeps a copy of the window on the old monitor and moves the window from
   there in 250 ms, also with Animation Off (the open animation used the skipped effect).
   Before its first buffer Mutter does not move a Wayland window (`meta-window-wayland.c`
   lines 401 to 405), so the move in the `map` signal is the one that counts. When the
   first size of the window (the signal `size-changed` of its first buffer, which comes
   before the map: the show waits for `META_QUEUE_CALC_SHOWING`,
   `src/wayland/meta-wayland-shell-surface.c` line 227) is larger than the work area of the
   target monitor, no move can put it fully there before pytty's answer. GNOME opens a new
   window on the screen with the pointer, with the size that pytty computed for the target
   screen. When that size covers more than 80 % of the area of the work area where it opens,
   Mutter maximizes the window (its `auto-maximize` setting; before the map, and in GNOME 49
   and 50 also in an idle source after it). The extension then gives the window its frame:
   it undoes the maximize (`unmaximize`, as for the terminal windows, `windows.js`) and
   places it again, also on `notify::maximized-horizontally` and `-vertically`. In these
   two cases the extension asks GNOME to skip the open animation of this show and each size
   change animation while the window is invisible (Mutter takes an undo of the maximize at
   times only after the map), sets the opacity of the window actor to 0 at the map, and
   sets it back to 255 when the window has the size of its frame, not maximized, on the
   target monitor, or after 500 ms at the latest. A skip that no size change uses goes with
   the close animation of that show. `autoMaximizes` in
   `frame.js` is Mutter's rule (the area of the window more than 0.8 of the area of the
   work area); the terminal windows use it too. A full-screen window is on its monitor from its
   first buffer: Mutter does not place it (`place_window_if_needed` in `constraints.c`), and
   the extension moved it there with `move_to_monitor` before that buffer. Measured for
   each painted frame (`pyttyWatchFrames` of `docker/gnome-shell-test.js`) on GNOME 50.6 and
   46.0: before this, 10 of the 13 shows of `extension-screen` had frames on the other
   monitor (all but Full Screen and Screen "Pointer"); now none, and with the extension
   every show is instant with no animation.

   **A terminal window** (`windows.js`, one `Win` for each window of the list; spikes S1
   to S10 of issue #35). A target that comes before the window shows is its opening:
   `maximized` with a `screen` moves the window with `move_to_monitor` before its first
   buffer (a window with no size has an unconstrained frame of 0x0, so Mutter plays no move
   effect: it is maximized there from its first frame, with GNOME's open animation);
   `fullscreen` moves nothing (pytty asked GTK for the monitor). For `normal`, at the first
   size (`size-changed` of the first buffer, before the map) the extension computes the
   frame in the work area of the target's screen, or of the screen with the pointer: `fit`
   of the saved position, or `centred`. GTK made the size fit the screen where Mutter
   created the window, and Mutter maximizes a window that covers more than 80 % of a work
   area (`auto-maximize`). When the size is not that of the frame, when GNOME will
   maximize the window, or when the target has no size on a screen with a fractional scale
   (GTK draws the first buffers at another scale), the window is invisible when it shows:
   GNOME skips its open animation, and the actor has the opacity 0 from the map. At the
   map the extension undoes a maximize (a skipped effect first, else GNOME shows a copy of
   the maximized frame), moves the window with its present size, then asks for the frame.
   When GTK takes an older configure after that (GNOME 50: the maximized one), Mutter
   moves the window back, and the extension corrects again from an idle source, at most 3
   times. The window shows when its frame has stayed at the target for 100 ms, at the
   latest 500 ms after the map. Mutter 49 and 50 maximize in an idle source after the
   placement, so the extension undoes one maximize until the first idle source of low
   priority after the map, and confirms after it. In the physical layout a window that
   opens on a screen with another scale stays invisible until GTK has drawn it at that
   scale, at most 500 ms.

   A target for a window that shows (T1, or one that came after the limit of the gate)
   moves nothing when the window is at the target (`normal`: its frame; `maximized` or
   `fullscreen`: that state on the target's screen; tiled by GNOME, state `other`: on that
   screen), when the screen is not there, or when the user has the window in a grab (its
   drop place is then a report). Else the extension ends a maximized or full screen state,
   moves the window with its present size to the target's screen (`move_frame`), asks for
   the frame (`move_resize_frame`), and makes the state of the target, each step with a
   skipped effect, so GNOME plays no size change animation. With `user_op` true the screen
   becomes the preferred screen of Mutter, which then does not move the window back at the
   next change of the monitors; `move_to_monitor` leaves the old screen preferred for a
   window whose size changes, and plays a copy of the size change animation (spike S8).
   The window is not hidden: the move is one jump, and one frame
   can show the window at the target position with its old size. The extension confirms
   (`placed`) when the window has stayed at the target for 100 ms, places it again when
   GNOME moved it back (at most 3 times: GNOME 46 moves a window back when GTK takes a
   configure of before the move), and confirms at the latest 500 ms after the target.

   **Workspaces, the minimized state and the order** (`VERSION` 5, ADR 0026; spike S6 of
   issue #43). At the opening target the extension puts the window on its workspace
   (`change_workspace_by_index` with the append flag: Mutter adds one workspace at the end
   when the index is not there), on all workspaces (`stick`), and minimizes it, before the
   first buffer. A window that is then minimized or on another workspace does not map: the
   extension places it at its first size as a window that shows, and confirms it with no
   map. pytty shows a restored window (a target with `order`) with `set_visible`, not
   `present`, when the extension has `VERSION` 5: the XDG activation of `present` takes
   GNOME to the workspace of the window, unminimizes it and raises it. At each map of a
   restored window, less than 2 s after its target, the extension raises it and then the
   restored windows of its workspace with a larger `order`, so they are in their order;
   from an idle source of low priority it activates the `focus` window when that window
   shows on the workspace in use (GNOME 46 gives the focus to the window that mapped last,
   after the map). A target of a window that shows has none of these keys: pytty does not
   move a window to another workspace. The core gives the saved workspace only after a
   relaunch (ADR 0028): `Restarting` keeps the numbers then. After a quit GNOME removes the
   empty workspaces and renumbers the later ones, so a restored window opens on the
   workspace in use; `all_workspaces`, `minimized` and the order still apply. With
   `workspaces-only-on-primary` (the GNOME default) a window on another screen is on all
   workspaces, and the extension reports `all_workspaces` false for it. Preset
   `window-place-desk` (GNOME 50.6 and 46.0): four windows on two workspaces, one
   minimized, come back after a relaunch on their workspaces, minimized, in their order and
   with the focus; with `Restarting` the workspaces stay while the windows close. Preset
   `window-place-quit`: after a quit, two windows of two workspaces open on the workspace
   in use, in their order and with the focus.

   **Reports.** The extension sends the `WindowFrame` of a terminal window from an idle
   source after a change of its position, size, state, workspace or minimized state, and
   after a workspace comes, goes or moves (the numbers change), never in the handler of
   the change, and at once at the end of a grab. While a target is in work it sends only the
   confirmation, and it sends no report that is equal to the last one of that window. At
   `monitors-changed` and `workareas-changed` it holds the reports, reads
   `GetCurrentState` (asynchronous, a timeout of 1 s, asked again at most 3 times: a busy
   shell at its start answers late), sends `Screens`, and then the reports: Mutter moves
   the windows before it sends these signals, so pytty gets the new list before the move
   that GNOME made. The lengths are logical pixels from the corner of the screen: in the
   physical layout the extension divides by the scale of the monitor.

   **Always instant show and hide.** With the extension installed, the hotkey window always
   shows and hides with no animation regardless of `animation_ms`. The extension calls
   `Main.wm.skipNextEffect(actor)` (`window.get_compositor_private()`) unconditionally: the
   window manager puts the actor in `_skippedActors`, and its next effect (open, close, size
   change) checks `_shouldAnimateActor`, which takes the actor out of the set and plays
   nothing (gnome-shell 46.0 `js/ui/windowManager.js` lines 1091, 1136 to 1147, open 1487,
   close 1559, size change 1288). The open animation is connected before any extension, so the
   extension asks when it takes the window, before the map; the change to full screen
   before the map (`meta_window_make_fullscreen`, mutter 46.2 `src/core/window.c` line
   3347) uses up a skip, so it asks again on `notify::fullscreen`; a size change before the
   map (`effect`) also asks again; and it asks on the window's signal `unmanaging`, which
   Mutter sends before it removes the window and GNOME starts its close animation
   (`window.c` lines 1405 and 1416). Measured with `--force-animations`
   (`extension-animation`): for both `animation_ms = 0` and `animation_ms = 150`, the window
   is fully opaque with scale 1 at its frame when it maps and in the first frame after, and
   its actor goes at once after `unmanaging`.

   **The frame rule** is one function in the core, `pytty_core::hotkey_frame` (a height
   and a width that are each a share of the work area or pixels, never more than the work
   area; a window smaller than the work area along its edge is at the centre of that edge;
   sizes and offsets rounded half away from zero, the offset never negative), which Linux
   and Windows use. pytty sends the extension the height and the width as it resolved them
   (a share, or the logical pixels of the rows and columns), so the extension needs no font.
   Without fractional scaling Mutter lays out the monitors in physical pixels: the extension
   reads `layout-mode` of `org.gnome.Mutter.DisplayConfig.GetCurrentState` (an asynchronous
   call at enable and when the monitors change; 2 is physical) and then multiplies the
   pixels of pytty by the scale of the monitor. GDK gives such a monitor the scale 1, so
   pytty takes the scale of the window's surface on it (`quick::screen_scale`); at the first
   show on such a monitor the size is right one round trip after the window maps. Preset
   `hotkey-size-scale`: the logical and the physical layout at scale 2.
   `frame.js` is a copy for the extension, also of the core's `fit` and `centred`
   (`pytty_core::window_placement`) for the terminal windows: `just linux ext-test` (gjs,
   `apps/linux/gnome-shell-extension/test-frame.js`) checks it against
   `crates/pytty-core/src/hotkey_frame/cases.json` and
   `crates/pytty-core/src/window_placement/cases.json`, the tables of the core tests, and
   `autoMaximizes`, `raiseOrder`, the target keys and `WorkspaceHolds` against tables of
   their own in `test-frame.js`. The macOS
   frontend gets the frame from the core (`pytty_app_hotkey_frame`).

   **Safety in GNOME Shell.** No synchronous D-Bus call, no change of GNOME Shell code;
   its timers and idle sources (the 500 ms limit of a hidden window and of a target, the
   check after 100 ms, a correction, the reports) are removed when the window shows or goes
   and in `disable()`: each terminal window keeps the ids of its own; each signal, reply
   and source handler catches and logs its errors (a cancelled call is no error); nothing
   is made before `enable()`; `disable()` sends `Goodbye`, cancels the pending calls,
   removes the name watch and each signal, and shows each hidden window again. GNOME
   disables extensions on the lock screen; enable after disable works any number of
   times (preset `extension-gnome`).

   **Install, update, turn on, remove**: pytty does them only after a click in
   Preferences > Window, on a worker thread, through the host's programs (`flatpak-spawn --host env
   PATH=/usr/bin:/bin...`, as `gnome_keys.rs`): `sh` writes the four files to
   `${XDG_DATA_HOME:-~/.local/share}/gnome-shell/extensions/pytty@perkelelabs.com/` (each
   through a temporary file), and `gsettings` adds the UUID to `org.gnome.shell
   enabled-extensions` (and takes it from `disabled-extensions`); Remove takes it from the
   list and deletes that directory. Without pytty, `just ext-uninstall`
   (`scripts/gnome-extension-uninstall.sh`) takes the UUID from both lists and deletes the
   directory (preset `ext-uninstall`); `just ext-uninstall <uuid>` does it for another
   UUID, such as that of the extension of an older pytty. Also without pytty,
   `just ext-install` (`scripts/gnome-extension-install.sh`, also a step of `just install`
   and `just install-fast`) writes each of the four files of the source tree that is not the
   same as the installed file, also through a temporary file, so the row then shows the
   files as the same. After a write, it changes the two lists as Install does. When all
   four files are the same, it says that the extension is up to date, does not change
   the lists (so an extension that the user turned off stays off), and reminds the user
   to log out and log in if GNOME Shell does not have the extension active. It first
   removes the extensions of an older kukka/pytty (`terminal-extensions@kukka.dev`,
   `hotkey-window@kukka.dev`) with
   `scripts/gnome-extension-uninstall.sh`. When `XDG_CURRENT_DESKTOP` does not contain
   `GNOME`, it writes one line and stops with exit status 0, so that `just install` also
   works on other desktops (preset `ext-install`). GNOME Shell reads the extension
   directories only at its start (gnome-shell 46.0 `js/ui/extensionSystem.js` lines 729 to 792), so on Wayland
   a new or updated extension starts at the next login; `gnome-extensions enable` cannot
   turn on an extension that the running shell does not know (`EnableExtension` returns
   false, `extensionSystem.js` lines 275 to 293). A loaded extension turns on at once when
   the list changes. Update writes the files again: all of them as `.new` files first,
   and then a rename of each, so a failed write leaves the old files. The row reads the state with the
   host's `gnome-shell --version`, `gnome-extensions info`, `gsettings` and the installed
   files (compared with the files in the binary); pytty writes nothing at start or at a
   config reload. Only the launch after Relaunch to Update writes the files of an
   installed extension (ADR 0027, see [Relaunch to Update](#relaunch-to-update)).

   **The row** "GNOME Shell Extension" (Preferences > Window, group "GNOME Shell"
   after the group "Window") shows on GNOME on Wayland, also while the hotkey window is
   off. `gnome_extension::row_state` (unit tested) gives its text and button: not
   installed ("GNOME chooses the screen and the place of each window. With the pytty
   extension for GNOME Shell, a window comes back where it was, and the hotkey window
   opens at the screen edge.", Install), installed but not loaded ("Log out and log in
   again to start the extension.", Remove), turned off (Turn On), active ("The extension
   places the windows of pytty.", Remove), older files (Update), an older running
   extension with the files of this pytty on disk ("The new version of the extension
   starts at the next login. Log out and log in again.", Remove: Update would write the
   same files again), a GNOME version that is not in `metadata.json`, or GNOME with all extensions
   turned off (no button), an error of GNOME or of the check (Install). While the hotkey
   window is enabled and the extension is not active, the Hotkey Window page has a row
   "GNOME Shell Extension" ("It puts this window at the screen edge. Find it on the
   Appearance page.") with a button Show that opens the Appearance page at the row; it has
   no Install button. The row "Restored windows" (page General) has a note without the
   active extension: "GNOME chooses the screen and the place without the pytty
   extension." (elsewhere: "The desktop chooses the place.").

   **A new GNOME release** (each six months): run `COMPOSITOR=gnome
   PYTTY_GNOME_EXTENSION=on just linux screenshot extension-gnome` with the new GNOME Shell in
   the image (Fedora's next release), or check in the new GNOME Shell and Mutter source
   that each API below still exists; then add the major version to `shell-version` in
   `metadata.json` and to `SHELL_VERSIONS` in `gnome_extension.rs` (a unit test checks that
   they agree). APIs that the extension uses, with their place in the 46 source: Mutter
   `meta_window_get_gtk_application_id`, `_get_gtk_window_object_path`,
   `_get_gtk_unique_bus_name` (`src/core/window.c` lines 6678, 6714, 6690), `_stick`,
   `_unstick` (4985, 4998), `_make_above` (3275), `_is_above` (7603, checks only),
   `_is_fullscreen` (2802), `_get_monitor` (3639), `_move_to_monitor` (4142),
   `_get_work_area_for_monitor` (5921), `_move_resize_frame` (4113), `_move_frame` (4023),
   `_get_frame_rect` (4486), for the terminal windows also `_maximize` (2715), `_unmaximize`
   (3147), `_make_fullscreen` (3335), `_unmake_fullscreen` (3363),
   `_get_work_area_current_monitor` (5905), the properties `maximized-horizontally` and
   `maximized-vertically` (496, 500); the signals
   `unmanaged` (640), `unmanaging` (632), `notify::fullscreen` (492),
   `notify::gtk-window-object-path` (562), `position-changed` (659) and `size-changed`
   (692), `meta_window_get_compositor_private`; `meta_display_get_primary_monitor`, `_get_current_monitor`,
   `_get_monitor_geometry`, `_get_monitor_scale`, the property `focus-window`
   (`src/core/display.c` lines 3356, 3313, 3382, 3415, 2619), the signals `window-created`
   (362), `grab-op-begin` (387), `grab-op-end` (397) and `workareas-changed` (557);
   `meta_prefs_get_auto_maximize` (`src/core/prefs.c` line 2104, called only when it
   exists); `meta_backend_get_monitor_manager` (`src/backends/meta-backend.c` line 1347)
   and `meta_monitor_manager_get_monitor_for_connector`
   (`src/backends/meta-monitor-manager.c` line 3911); the property `meta-window` of
   `MetaWindowActor` (`src/compositor/meta-window-actor.c` line 217); the D-Bus method
   `org.gnome.Mutter.DisplayConfig.GetCurrentState`
   (`data/dbus-interfaces/org.gnome.Mutter.DisplayConfig.xml` line 434: the connector,
   vendor, product and serial of each monitor, each logical monitor, and `layout-mode`).
   Mutter 49 changed `maximize` and `unmaximize` (no flags; `set_unmaximize_flags` is new,
   49.0 `src/meta/window.h` lines 289 to 292 and 457 to 461) and maximizes a new window in
   an idle source after the placement (49.0 and 50.0 `src/core/place.c` line 1099): the
   extension checks for `set_unmaximize_flags` and has code for the two forms. GNOME Shell
   `global.window_manager` signals `map` and `size-change` (`src/shell-wm.c` lines 97,
   89), `global.backend` and `global.get_window_actors()` (`src/shell-global.c` lines 575,
   873), `Main.activateWindow` (`js/ui/main.js` line 821), `Main.wm.skipNextEffect`
   (`js/ui/windowManager.js` line 1091), `Main.layoutManager`
   `monitors-changed` (`js/ui/layout.js` line 197), `Config.PACKAGE_VERSION`, the
   `Extension` class (`js/extensions/extension.js` line 7); Gio `bus_watch_name`,
   `DBus.session.call` and `signal_subscribe`; GLib `timeout_add`, `idle_add` and
   `source_remove`; the Clutter property `opacity` of the window actor. The functions of
   the hotkey window are also in the 47.0, 48.0 and 49.0 sources; the harness runs 46.0
   and 50.6 (47 to 49 for the terminal windows: source reading only, issue #35). Run the
   presets of the terminal windows (`window-place-*`, below) on the new release too.

   **Tests**: unit tests (decision, notes, row states, `a{sv}`, the versions of both
   sides, the frame table); `just linux ext-test` with gjs; presets on headless GNOME Shell 50
   (`extension-gnome` with `PYTTY_GNOME_EXTENSION=on`, `extension-later` with `off`,
   `extension-install`, `extension-rows` with `on` (the Appearance page with the row in
   each state, the row of the Hotkey Window page that leads there, the note of Restored
   windows, stand-in programs for a broken GNOME, the search, and `prefs-cut` on the
   Hotkey Window page: no label cut short with "..."), `extension-animation` with `on`
   (show and hide with 0, 150 and full screen, measured in the shell by `pyttyWatchEffects` of
   `docker/gnome-shell-test.js`), `extension-screen` with `on` (each painted frame of each
   show, by `pyttyWatchFrames`: no frame on a monitor other than the target, for Screen
   "Primary", "Focused" and "Pointer", Right, Full Screen, Off and 150, the first show and
   later ones; its `.steps2` is the first show with 150 in a second launch of pytty), and
   `hotkey-size-screens` with `on` (the same probe for a window of 160 columns that fits one
   screen and not the other: Screen "Primary" and "Focused", both ways, Off and 150; for
   a narrow primary screen `pyttyPrimary` of `docker/gnome-shell-test.js` changes the
   primary monitor, as Mutter makes the monitor with the most pixels primary), and
   `extension-scale` with `on` at monitor scale 1, 1.5
   and 2 as `quick-scale`; the terminal windows: `window-place-new`, `-restore`, `-state`,
   `-many`, `-away`, `-default`, `-layout`, `-move`, `-workarea`, `-disconnect`,
   `-connect`, `-back` and `-gone`, each with `on` and three screens
   (`PYTTY_MONITORS="3200x2000 1500x900 800x1280"` at the scales 2, 1.5 and 1, as the
   screens of issue #35; a `.steps2` relaunches pytty, a `.before` changes the session file
   or moves the pointer before it; also with `PYTTY_LAYOUT=physical` on GNOME 46)), each of
   them also against GNOME Shell 46 of Ubuntu 24.04 with
   `just linux screenshot-gnome46 <preset>` (`scripts/gnome46.sh`; it takes `PYTTY_MONITORS`, but not
   `PYTTY_SCALE`: GNOME 46 has no `gdctl`), `extension-absent` and `window-place-absent`
   on Sway with `PYTTY_DESKTOP=KDE` and on X11 with `PYTTY_DESKTOP=GNOME`, and
   `extension-two` (not in CI: its header says how to take the files of the extension of
   an older pytty from the repository) with the two extensions on. The CI screenshot step
   (`step_screenshots` in `scripts/ci/linux.sh`) runs each of them with its variables. Each GNOME preset ends with
   a check that the log of GNOME Shell has no "JS ERROR" and no line of the extension. The
   preferences search finds the row only while it shows. `quick`, `quick-x11` and
   `quick-gnome` check pytty's own slide with `quick-slide` (none with 0, and none on
   GNOME).

## X11

GTK picks X11 when there is no Wayland display (or with `GDK_BACKEND=x11`); nothing in pytty
is Wayland-only except the layer-shell quick terminal. Verified (2026-10-20) with
`COMPOSITOR=x11 scripts/linux.sh screenshot x11`: Xvfb + openbox, GTK's GL renderer over
EGL (llvmpipe), and the pane still gets the dmabuf texture path.

- **Keyboard**: real X key events from `xdotool` reach the shell.
- **Clipboard**: a selection copied in pytty reads back through `xclip` from both CLIPBOARD
  and PRIMARY; text another X client owns pastes into the pane.
- **Input method**: ibus (GTK 4's ibus module, sync mode) with the Hangul engine; the
  pre-edit is drawn at the cursor, and Return commits the last syllable and then runs the
  line. ibus commits a finished pre-edit *during* `filter_keypress` of a key it does not
  take, so that text goes to the shell before the key (`TerminalWidget::on_key`).
- **Hotkey fallback**: an openbox key binding (Ctrl+grave) runs `pytty
  --toggle-quick-terminal`: the first press shows the quick terminal (45 % of the screen
  high, at the top, focused), the second hides it. The `quick-x11` preset checks the place
  of each position from the X server (`xdotool`), the taskbar and desktop hints (`xprop`),
  a change in the preferences while it is open, and the slide.

## Packaging and Flatpak

Native packages and the Flatpak are built by `scripts/linux.sh package` (see
[building.md](building.md#linux-packages)). App id `com.perkelelabs.PyTTY` everywhere; the desktop
file is `DBusActivatable`, so desktop actions arrive as the app's `new-window` and
`toggle-quick-terminal` GActions.

**Flatpak** (`apps/linux/flatpak/com.perkelelabs.PyTTY.yml`, GNOME 51 runtime, offline build from
`cargo-sources.json` and Ghostty's `zig-packages.json` at the pinned commit): a terminal in a
sandbox must run the user's shell on the host. pytty follows Ptyxis: `pytty-pty`'s
`flatpak` module starts `pytty-host-agent` on the host (`flatpak-spawn --host --watch-bus
--forward-fd=3 <app-path>/libexec/pytty-host-agent --socket-fd=3`, `app-path` from
`/.flatpak-info`), which opens the PTYs and spawns the shells there with the native Unix
code and passes each PTY master back with `SCM_RIGHTS`. Reading, writing and resizing then
use the descriptor directly; foreground process, process working directory, the default
shell and exit statuses come from the agent, because host PIDs are invisible in the
sandbox. The agent is a static musl binary, so it runs against any host's libc. If it does
not say hello within 3 s, terminals run inside the sandbox. Finish args: `--device=all`
(GPU rendering and host PTYs; it includes `dri`), Wayland/X11,
`--talk-name=org.freedesktop.Flatpak` (`flatpak-spawn --host`),
`--talk-name=org.freedesktop.FileManager1` (a click on a folder) and
`--filesystem=xdg-config/pytty:create` (the host's config; the core prefers
`$HOST_XDG_CONFIG_HOME` in Flatpak).

**GNOME shortcuts from the Flatpak.** The Keyboard Shortcuts page runs
`flatpak-spawn --host env PATH=<system directories> gsettings ...` (the same without
`flatpak-spawn --host` outside Flatpak). `flatpak-spawn --env=PATH=...` is not sufficient:
the Flatpak session helper finds the program with its own `PATH`. This needs no new
permission: `--talk-name=org.freedesktop.Flatpak` is there for the host shells, and with it
the app can already run any command on the host as the user. The page reads GNOME's
shortcuts with it, and writes one GNOME setting only when the user clicks "Remove from
GNOME" (or Undo). Without the GlobalShortcuts portal, pytty also writes its own custom
shortcut for the hotkey window with it (see "Quick terminal and global hotkey"); it never
changes another custom shortcut. The other way, dconf access (`--filesystem=xdg-run/dconf`,
`--filesystem=~/.config/dconf`, `--talk-name=ca.desrt.dconf`,
`--env=DCONF_USER_CONFIG_DIR=.config/dconf`), is a new and wide permission (write access to
every desktop setting) and does not work alone: the GNOME runtime has no mutter,
gnome-shell and gnome-settings-daemon schemas, and the distribution's defaults (Ubuntu's
Super+D) are in the host's schemas, not in the dconf database. If pytty ever drops the
host permission, the page can still show pytty's own conflicts, but not GNOME's.
Verified (2026-11-16) with the installed bundle in the `pytty-linux` container (the
container is the "host"): the page names `show-desktop` as "Hide all normal windows" (the
runtime has that schema), and "Remove from GNOME" left `['<Super>h']` of
`['<Super>d', '<Super>h']`. `PYTTY_PTY_NATIVE=1` forces in-sandbox
terminals, `PYTTY_HOST_AGENT` overrides the agent path.

**Links in the Flatpak.** The sandbox has the GNOME runtime (it has `nano`, but no `code`
and no browser), it does not have the home directory, and its `/tmp` and `/usr` are not
those of the host. Thus these parts of a link use the host:

- **The path.** A path is a link only when it exists. `pytty_pty::path_kind` asks the host
  agent (`PathKind` request, ADR 0021) and waits for 100 ms at most. The core keeps each
  answer, also no answer, for one second (`path_kinds.rs`). Without an answer the text is
  not a link. The first lookup starts an agent that does not run (panes of the pty daemon
  do not need it), so the text can become a link one second later.
- **The program.** A program of `links.handlers`, a rule (`[[links.open]]`) and an editor that
  are not in a window or a tab start
  with `flatpak-spawn --host` (`Session::start_program`, `pytty_pty::spawn_on_host`). There
  is no fallback to the sandbox. The Flatpak session helper finds the program in its own
  `PATH` (the systemd user environment of the host, which can have `~/.linuxbrew/bin`
  first). Windows and tabs use the same `PATH` (the host agent runs from the same helper), and
  the editor chooser too (`flatpak-spawn --host /bin/sh -c ...`). `flatpak-spawn` itself
  always starts, so a program that ends with an error in the first 3 s is a failure. The
  host agent (`FindProgram`) then tells if the program is missing; else the toast gives the
  exit status. pytty does not read the error text of `flatpak-spawn`: the program gets the
  same stderr, and a pipe there breaks when pytty quits before the program ends.
- **The system application.** A web address goes to `GtkUriLauncher`, because the portal
  runs on the host. A file or folder of `OpenFile` opens with `xdg-open` on the host:
  `GtkFileLauncher` gives the portal an open file, and the sandbox cannot open the file.
  `xdg-open` fails with status 4 for a type without a default application. For
  `text/x-shellscript` that is usual: shared-mime-info does not make it a subtype of
  `text/plain`. Thus a `text/*` file without its own application opens in the default
  application for `text/plain`, with `gtk-launch` (`host::open_command`).
- **The file manager.** `org.freedesktop.FileManager1` is a service of the host. Without
  `--talk-name=org.freedesktop.FileManager1` the sandbox does not see it ("ServiceUnknown",
  tested with the installed Flatpak, 2026-11-30). The permission is small: the service only shows
  files and folders. `flatpak-builder-lint` has no finding for it. Without the service, `xdg-open`
  on the host opens the folder.

`startup.run` starts in the sandbox. The real sandbox of the installed Flatpak was tested
(2026-11-30) with a small program that uses this `pytty-pty` and this agent: paths in the
home directory and `/usr/bin/nautilus` have the correct kind (0.03 to 0.07 ms for each
lookup), `/app/bin/pytty` is missing, a host program starts, and each failure comes back: a
program that is missing, that is not executable or that ends with status 4. The screenshot
preset `links-flatpak` runs the native app with a fake `flatpak-spawn`. Not tested: the
complete app in a real Flatpak (`docker/flatpak-test.sh` has a check for it).

A program from the file chooser portal comes as a path in the document portal
(`$XDG_RUNTIME_DIR/doc/<id>/<name>`); the program chooser asks the portal for its host path
(`org.freedesktop.portal.Documents.GetHostPaths`, xdg-desktop-portal 1.17 and later). Not
verified in a real Flatpak (the screenshot presets run the native binary).

**The config file in the Flatpak.** Inside the sandbox, `XDG_CONFIG_HOME` is
`~/.var/app/com.perkelelabs.PyTTY/config`. Flatpak mounts the host directory of
`xdg-config/pytty` two times: at its host path (`~/.config/pytty`) and at `pytty` in that
private directory. Both mounts show the same files, but on the host the private
`~/.var/app/com.perkelelabs.PyTTY/config/pytty` is empty. Thus pytty uses the host path to load,
watch, show and open the file, and for the `themes/` directory next to it
(`Config::default_path`): `$HOST_XDG_CONFIG_HOME/pytty`, else `$HOME/.config/pytty`.
Flatpak finds the `xdg-config` directory with the host's `XDG_CONFIG_HOME` (else
`~/.config`), and it sets `HOST_XDG_CONFIG_HOME` only when the host sets
`XDG_CONFIG_HOME`. Thus the two always agree, also for a custom host config directory. If
that directory is not in the sandbox (the permission was removed), pytty uses the private
directory: then it is a plain directory of the app, at the same path on the host.
"Open in Text Editor" needs the host path: `GtkFileLauncher` sends a file descriptor to
the OpenURI portal, and the portal refuses the file if the path of the descriptor does
not show the same file on the host. `~/.var/app/com.perkelelabs.PyTTY` holds only the private
data of the app: state (`.local/state/pytty`: session restore, recent searches), cache
and GTK settings. It does not hold the config. Verified (2026-11-17) with the installed
bundle in the `pytty-linux` container, with `xdg-desktop-portal-gtk` and one text editor
added: the Terminal page shows `/root/.config/pytty/config.toml` and the portal gives that
path to the editor. With `PYTTY_CONFIG` set to the private path (the earlier behaviour),
the portal refuses the file and the toast says "The application launch failed". With
`XDG_CONFIG_HOME=/root/dots` on the host, the page shows and opens
`/root/dots/pytty/config.toml`.

**Pane scopes in the Flatpak.** The session helper runs `pytty-host-agent` in
`flatpak-session-helper.service`, which has `PartOf=graphical-session.target`. At logout
systemd stops that unit and kills each process in its control group, also a detached daemon
such as a tmux or herdr server. `systemd-oomd` also kills a whole control group, thus it
killed all panes together. Therefore the agent starts each pane program through
`pytty-host-agent --scope-exec PROGRAM ARGV0 [ARG...]`. This mode asks the systemd user
manager (`busctl --user ... StartTransientUnit`) for a transient scope
`pytty-spawn-<uuid>.scope` in the slice `app-com.perkelelabs.PyTTY.slice`. It waits at most 500 ms
for its own control group to change, then replaces itself with the program (`exec`). The PID
stays the same, so the protocol does not change. A scope has no `PartOf`, like the
`vte-spawn-*.scope` of the VTE terminals, so the logout does not stop it. One drop-in file
for the slice can limit all PyTTY panes.

- No `/run/systemd/system` on the host: the agent gives no launcher and starts the program
  directly.
- The `busctl` call fails, or 500 ms pass without a scope: the program starts in the control
  group of the session helper, as before. A pane never fails because of the scope.
- Without `loginctl enable-linger`, the user manager stops after the last session ends, and
  the scopes stop with it.
- Native packages (deb, rpm) use the launcher only through the pty daemon (next section).

The tests are in `crates/pytty-host-agent/tests/`: one without a user manager (the
fallback), and one with a user manager (the scope), which skips itself in Docker.

### Relaunch to Update

The core sees a newer installed build ([core API](core-api.md#relaunch-to-update)); the
frontend shows it and starts the new build.

- **The notice** is a row below the config problem banner of each terminal window, the
  hotkey window too (`notice_rows.rs`): the text of `update_notice()`, the check box "Do
  not show again for this version", "Dismiss" and "Relaunch to Update". The row takes its
  height from the panes, so each program gets a size change: the find panel is an overlay
  to prevent this (ADR 0003), but the user chose a row for the notice. `AdwBanner` has
  one button only, so the row copies its CSS nodes (`banner > revealer > widget`), as the
  config problem banner does; the row shows with the visibility of its node `banner`,
  because a revealer with no transition keeps the size of its hidden child. It has one line (two with the second line below), its text is cut with "..."
  and its tooltip has all of it, and a narrow window cuts the row at its right edge. The
  row shows and goes with no slide, so a program in a pane gets one size change for the
  show and one for the dismiss (preset `update-notice`). The size of the hotkey window
  does not count the shown rows (`quick::window_frame`), as with the config problem banner. The primary menu has Relaunch to Update
  above Quit while `update_waits()`, also after a dismiss; the menu bar has it in the
  pytty menu.
- **The relaunch** (`relaunch.rs`): the quit path saves the session with the restart
  flag, and the app sets `set_hotkey_window_shown` from the hotkey window at its
  shutdown. When the workspace is `restarting()`, `gnome_extension::restarting()` sends
  the signal `Restarting` before the windows close, and after `ui::run()` returned the
  process starts the installed build. Native: an `execv` of the path of the start
  (`current_exe()` read at the start, because the link of a replaced file ends in
  "(deleted)") with the first arguments and `PYTTY_RESTARTED=1`; the PID stays, so the
  systemd unit of a D-Bus activated app stays too. Flatpak: the `Spawn` of the portal
  `org.freedesktop.portal.Flatpak` with the flag 2 (the latest version), which starts a
  new sandbox of the installed deployment (spike S3 of issue #43). A failure is logged and
  the exit status is 1; the session file has the restart, so a start by hand restores all
  of it.
- **The new launch** takes `PYTTY_RESTARTED` out of its environment before any thread
  starts, so the programs of new panes do not get it. After the native `execv` it is still
  the parent of the children of the old build (without the daemon its shells, which end
  after the hang-up, and a daemon that the old build started): a thread for each reaps it
  when it ends, so no zombie process stays. In service mode (D-Bus activation)
  it opens its windows without an `Activate`. The windows come back with their frames;
  without an extension that holds them, a window that was minimized is minimized again at
  its first show. Only X11 tells pytty when the user unminimizes a window, so elsewhere
  the place then forgets the state: else the window would be minimized at each launch
  (preset `window-place-minimized`). The hotkey window (`waiting_hotkey_window()`) gets its native window at
  once: it shows when it was on the screen (`hotkey_was_shown()`), else it stays hidden
  until the hotkey or the toggle command, also when `hotkey.shortcut` is empty (Sway
  `bindsym`). As before the relaunch, a hidden hotkey window keeps the app when the
  last terminal window closes, and a relaunch with only the hotkey window opens no
  terminal window.
- **The GNOME Shell extension** (ADR 0027): on GNOME on Wayland the new launch writes the
  files of an installed extension when they are not the files in the binary (also a
  turned-off one, which stays off), on a worker thread, through the host's programs. A
  failure is only logged. When the notice shows and the extension is not installed (and
  GNOME can run it), the notice has a second line: "With the pytty extension for GNOME
  Shell, the windows come back to their screens and places." and "Show", which opens
  Preferences > Window at the row "GNOME Shell Extension". After a write, the old
  extension runs until the next login, so a second row says "The pytty extension for GNOME
  Shell is updated. Log out and log in again to start it." with "Dismiss". It shows at
  each launch while the active extension has a lower `VERSION` and the files on disk are
  the files of the binary (also after `just install`), until the login or "Dismiss", which
  writes the `VERSION` to the state file `extension-reminder-declined`. A screen lock,
  where GNOME turns the extension off and on, does not hide it.

The presets `restart-update`, `restart-hotkey`, `restart-no-daemon`, `update-notice`,
`restart-places`, `restart-unmap-first`, `restart-extension`, `restart-extension-absent`
and `restart-extension-off` test it ([Verification](#verification));
`docker/install-build.sh` "installs" a newer build in the container. A D-Bus activated
app in a systemd unit is not in a container: that is a hand check.

### The pty daemon and systemd

With `[restore] processes` the programs of the panes belong to `tyttyy` when the app finds one, as in the
native packages ([below](#tyttyy-in-the-packages)), else to the pty daemon
([architecture](architecture.md#the-pty-daemon)). Where the daemon and its programs live decides what a
quit, a crash and a logout do to them:

| | Native (build tree) | Flatpak |
|---|---|---|
| The daemon is | `pytty-ptyd` next to the app (`/usr/libexec/pytty-ptyd` in the packages) | `<app-path>/libexec/pytty-host-agent --ptyd`, on the host |
| Started by | the app (`posix_spawn`, own session) | the app through `flatpak-spawn --host`, without `--watch-bus`; the agent with `--detach` starts the daemon in a new session and exits, so `flatpak-spawn` returns at once and the sandbox ends with the app |
| Starts in the control group of | the app's unit (`app-*.scope`, or `dbus-...com.perkelelabs.PyTTY@N.service` when D-Bus activated) | `flatpak-session-helper.service` |
| Socket | `~/.local/state/pytty/ptyd-v1.sock` | `~/.var/app/com.perkelelabs.PyTTY/.local/state/pytty/ptyd-v1.sock` (the same path in the sandbox) |

Both starting places are wrong for something that must outlive the app: systemd kills what
is left in a service's control group when the service stops (a D-Bus activated pytty is
one, and so is the session helper, which is `PartOf=graphical-session.target` and stops at
logout). So on a systemd host (`/run/systemd/system` exists):

- **The daemon** asks the user manager for a transient scope holding itself
  (`pytty-spawn-<uuid>.scope`, description "PyTTY terminal: pytty-ptyd", in
  `app-com.perkelelabs.PyTTY.slice`) before it listens, and waits at most 500 ms for it.
- **Each program** starts through the daemon's `--scope-exec` launcher (the same code as
  the host agent's, `pytty-pty`'s `scope` module), which gets a `pytty-spawn-<uuid>.scope`
  of its own in the same slice and then execs the program. One scope per pane also means
  `systemd-oomd` ends one pane, not all of them, and one drop-in for the slice limits them
  all.
- The scopes have no `PartOf=`. If the user manager does not answer, the daemon or the
  program stays in the control group it started in; nothing fails because of a scope.

What then happens to a pane's program:

| Event | The program |
|---|---|
| Quit (`quit`), the close button of the last window | keeps running in its scope; the next launch attaches to it |
| `quit_and_end_programs`, closing its pane or tab, Close Window, the close button of a window that is not the last | is hung up |
| The app crashes or is killed, its unit is stopped | keeps running; the next launch shows it |
| The app is updated (package or Flatpak) | keeps running. Each window shows the notice of the new build; its "Relaunch to Update" quits and starts the new build at once ([Relaunch to Update](#relaunch-to-update)). The next launch of the app asks the daemon to replace itself with the daemon file of the new build (ADR 0023); the daemon keeps its process id, its scope and its programs. A daemon older than protocol 1.7 cannot, and serves the new app until its last program ends (the log and `pytty doctor` say so). `just linux flatpak-check` (also the last step of `just install`) shows the Flatpak commit of the daemon and if it runs the same file as the installed daemon |
| Logout | keeps running if the user's systemd manager does: with `loginctl enable-linger`, or while another session of the user is open. Otherwise the manager stops after the last session ends and takes every scope with it, the shells too |
| Host without systemd | daemon and programs stay in the session they started in; logout does to them what it does to any background process (`KillUserProcesses`) |

This was decided deliberately: a program in the daemon follows the rule the Flatpak's pane
scopes already set for a detached tmux server (it survives the logout when linger is on),
and it now applies to the pane's shell too, which is the point of `processes`. The native
packages get the same protection as the Flatpak. A daemon without linger does not survive
the user manager; pytty does not turn linger on for the user.

Tested: the launcher's argument form (`pytty-pty`), the launcher itself without a user
manager and, where one answers, the scope it lands in
(`crates/pytty-host-agent/tests/scope_exec.rs`, which skips that case in Docker), and the
daemon end to end without systemd (`crates/pytty-ptyd/tests`, in the container).
`docker/flatpak-test.sh` runs the installed Flatpak twice: after the first quit `flatpak ps`
must have no instance while the daemon runs (the detached start), and the second launch
must show the first one's shell. Then it tests Relaunch to Update: it installs a bundle B
(the deployment with another version in `build-info` and one more byte in the agent, so
that ostree makes it another file) while a program runs, and expects `/app/.updated`, the
notice of B, after the relaunch the commit of B in the new instance, the same program, the
same daemon PID with the agent file of B, and no deployment in `.removed` after one more
install. `docker/package-test.sh` runs the preset `restart-update` with the rpm and the
deb: the package manager installs the package again over the running pytty. The
replacement of the daemon is tested with a copy of the daemon binary as the new build
(`crates/pytty-ptyd/tests/daemon.rs` and `upgrade.rs`).
Not tested: the scopes under a real user manager, and a logout.

### tyttyy in the packages

The rpm and the deb have `/usr/libexec/tyttyy` ([building](building.md#linux-packages)). The app takes it before
one in `~/.local/bin` or on the `PATH`; `PYTTY_TYTTYY` names another one. It is not on the `PATH`, so for `ssh`
from another computer and for `tyttyy listen` a server still needs `tyttyy` installed by itself.

- Each session has a holder process, in a scope of its own (`tyttyy-holder-<id>.scope`). It outlives the app,
  and an update of the package too: it runs the old file until its program ends.
- The app talks to the holders through one `tyttyy serve`, which ends with the app. After Relaunch to
  Update it is the new file.
- `/usr/libexec/pytty-ptyd` stays in the packages. Programs that an older pytty started there move to `tyttyy`
  at the next launch of the app and run on. It is also used when `tyttyy` cannot start.

`docker/package-test.sh` checks these with the installed package (not the scopes, as there is no systemd).

The Flatpak has no `tyttyy` yet and uses the one of the host (`~/.local/bin`, `/usr/local/bin` or the `PATH`),
else its host agent. To bring it, these are missing:

- A static musl build in the manifest, as that of the host agent. It must be offline: crate sources of the
  `Cargo.lock` of `tyttyy`, and libghostty-vt for musl with the Zig packages that the manifest already has.
- The core must start `<app-path>/libexec/tyttyy` on the host, as it does with the host agent. Now it looks for
  the name `tyttyy` there (`serve`, `adopt` and `handoff` in `workspace/processes.rs`).
- A check that a holder can start more programs after an update of the Flatpak removed its deployment.

Build notes: Flathub's `rust-stable` extension (rustc 1.98.0) ships no musl standard
library, so the manifest adds the matching official `rust-std` musl archive (sha256-pinned,
bump it with the extension) as the agent's sysroot; the app itself builds with the plain
extension.

A Flatpak that is not a release adds its [version](building.md#version) to the installed
metainfo as a release of the type `snapshot` (a build command of the manifest), because
`flatpak info` and `flatpak list` show the version of the newest release there. The manifest
gets `PYTTY_GIT_DESCRIBE` from the environment of `flatpak-builder` with `secret-env`,
because the value of a variable in `env` is fixed.

### Before publishing

Open items for a Flathub (or other public) release. Deferred while the repository is
private. `flatpak-builder-lint` finds three of them; the check names are in parentheses.
`apps/linux/flatpak/lint-exceptions.json` excepts these checks, thus the build shows
only new findings. When you fix an item, remove its checks from that file.
`just install-fast` does not run the lint, so use `just linux flatpak` to see the findings.

- **App id domain** (`appid-url-not-reachable`): `com.perkelelabs.PyTTY` implies `pytty.dev`,
  which must be reachable and verifiable by Flathub; otherwise the id becomes
  `com.perkelelabs.PyTTY` (and the macOS bundle id, desktop file, D-Bus names and icons
  follow).
- **Flathub exceptions** (`finish-args-flatpak-spawn-access`):
  `--talk-name=org.freedesktop.Flatpak` (shells on the host, and the host's `gsettings`
  for the shortcut editor; Ptyxis and Ghostty have the same exception) and
  `--filesystem=xdg-config/pytty:create` (the host's config file).
- **Screenshots** (`metainfo-missing-screenshots`,
  `appstream-screenshots-not-mirrored-in-ostree`): the AppStream metainfo needs
  `<screenshots>` with publicly hosted images.
- **Release metadata**: maintainer contact for the deb (left out on purpose so far).

## Debug log

The Rust crates write diagnostic records with the `log` macros. By default pytty has no
logger: the records go nowhere and the macros cost almost nothing. Set `PYTTY_LOG` to
`error`, `warn`, `info`, `debug` or `trace` (any letter case) to write the records to
stderr, one line for each record:

```
pytty 1.819 DEBUG pytty_linux::ui::terminal: trim timer fires: pane 1 912x552, dmabuf false
```

The number is the time in seconds since pytty started. The logger shows only the records
of pytty's crates (targets that start with `pytty`), because wgpu and naga write too many
lines at `debug`. An empty value or `off` sets no logger. A different value writes one
line to stderr and sets no logger. `scripts/linux.sh` gives `PYTTY_LOG` to the container,
for example `PYTTY_LOG=debug just linux screenshot tour`.

Lines about the dmabuf pool (see "Trim" in "Terminal pane"). `#<n>` is the number of the
pool, unique in the process. A pane gets a new pool when it gets a new renderer. Buffer ids
are counted for each pool. `<w>x<h>` is the size of the frames in device pixels.

| Level | Line | Shows |
|---|---|---|
| `debug` | `trim timer fires: pane <id> <w>x<h>, dmabuf <true\|false>` | The trim timer of a pane ran (frontend) |
| `debug` | `drop spare timer fires: pane <id> <w>x<h>, dmabuf <true\|false>` | The second timer of a pane ran, 30 s after its last render (frontend) |
| `debug` | `dmabuf pool #<n> <w>x<h> trim: 4 buffers, 2 held [3, 4], current 4 held, 1 free, 3 remain` | What one trim found and kept. It shows also when the trim drops nothing |
| `debug` | `dmabuf pool #<n> <w>x<h> drop spare: 2 buffers, 1 held [6], current 6 held, 1 free, 1 remain` | What the second step found and kept. It shows also when it drops nothing |
| `debug` | `dmabuf pool #<n> <w>x<h> grows to <k> buffers, created in <t> ms`, `... shrinks to <k> buffers` | The pool made or dropped a buffer. `<t>` is the time to create the buffer (allocate and export) |
| `warn` | `dmabuf pool #<n> <w>x<h>: all dmabufs in use, overwriting one GTK may still show` | GTK holds all buffers |
| `trace` | `dmabuf pool #<n> <w>x<h> frame <f>: renders into <id>, held [...], <k> buffers` | One line for each frame |
| `trace` | `GTK releases dmabuf <id> (<w>x<h>)` | GTK called the release callback of a texture (frontend) |
| `trace` | `dmabuf pool #<n> <w>x<h> frame <f>: GTK released <id>` | The pool got the release, before the next frame or trim |

Lines about the texture path of a new pane renderer:

| Level | Line | Shows |
|---|---|---|
| `warn` | `dmabuf rendering unavailable (<reason>); using offscreen` | The pane uses the `GdkMemoryTexture` fallback, and why (frontend) |
| `debug` | `dmabuf export: Modifier tiling, modifier 0x0, stride <s>` | The export uses DRM modifier tiling (radv) with this modifier. `Linear tiling` is the path for drivers without `VK_EXT_image_drm_format_modifier` (lavapipe) |
| `debug` | `dmabuf export: no modifier tiling: <reason>` | Why the export does not use modifier tiling |

"Held" buffers are the buffers that GTK did not release. GTK releases a texture when the
compositor sends `wl_buffer.release` for it. The trim keeps the held buffers, the current
frame and one spare. The drop spare step keeps the held buffers and the current frame. Thus,
if a trim line shows `4 remain` with 3 or 4 held, GTK or the compositor keeps the old
frames. If no trim line shows for a pane, its timer did not run.

Lines about the terminal windows (not the hotkey window), two for each window that opens:
at its map and one second later (a GLib timer). They show what the desktop did with the
saved size and state, for example a window that GNOME maximized or put on another screen.
A restored window that was maximized:

```
pytty 0.128 INFO  pytty_linux::ui::window: window 1 at map: saved 1000x650, size 1000x650, maximized, screen Meta-0
pytty 1.131 INFO  pytty_linux::ui::window: window 1 1 s after map: saved 1000x650, size 1000x650, maximized, screen Meta-0
```

| Level | Line | Shows |
|---|---|---|
| `info` | `window <id> at map: saved <w>x<h>, size <w>x<h>, <state>, screen <connector>` | The window maps. `saved`: the size that the window opens with (`window_opening`), `none` for GTK's natural size (a new window). `size`: GTK's default size, the size that GTK asks for (`0x0`: none, GTK sizes the window to its content). `<state>`: `normal`, `maximized` or `fullscreen`. `screen`: the connector of the monitor that GDK reports for the surface, `none` if it reports none. The desktop has not answered yet: the screen can be GDK's guess |
| `info` | `window <id> 1 s after map: ...` | The same fields one second later. `size` is the normal size that GTK keeps, also while the window is maximized; GTK fits it to the size bounds that the desktop sends |

The id is the core's window id, `-` for a tab that was dragged out to a new window. To have
these lines at each start of the installed Flatpak, set `PYTTY_LOG=info` as below.

Lines about the GNOME Shell extension of contract 3 and the targets of the terminal windows
(see "GNOME Shell extension"). `<ms> ms after the activation` counts from the first
activation, `before the activation` when there was none yet. `<key>` is the GTK id of the
window, the last part of its object path:

| Level | Line | Shows |
|---|---|---|
| `info` | `extension: hello version <v> shell <s>, <ms> ms after the activation` | The extension greeted |
| `info` | `extension: screens <n> (<connectors>), <ms> ms after the activation` | Each valid `Screens` |
| `info` | `window <key>: target <state> <connector\|pointer> <x>,<y>\|centred <w>x<h>\|own size, serial <n>` | A window got a target (at its opening, or at a `Screens`) |
| `info` | `extension: applied <serial>, <n> windows shown, <ms> ms after the activation` | An `Applied` that showed held windows |
| `warn` | `window <key>, ...: shown without the extension after <ms> ms (limit <n> ms)` | Windows that showed at the limit, one line for each limit (a cold start has one). With the extension there they keep their targets |
| `warn` | `extension: no greeting in 250 ms`, `extension: no screens in 250 ms` | A start that waited for the extension opened its windows without it |
| `info` | `window <key>: target cancelled (<reason>)` | A target went: its screen is not in a new `Screens`, or no confirmation came in 2 s |
| `info` | `extension: gone` | `Goodbye`, or the extension left the bus: each target went |
| `info` | `session: the screens of the saved places are forgotten` | The first activation removed the screens of the saved places |
| `debug` | `extension: ignored <method> of <sender>: <reason>` | A message that pytty ignored, and why |

The installed Flatpak:

```
flatpak override --user --env=PYTTY_LOG=debug com.perkelelabs.PyTTY
```

Then quit pytty (close all windows) and start it again. A pytty that runs keeps its
environment: a new start only opens a window in it. When GNOME starts pytty, the user
journal gets its stderr. The logger lines have the identifier `com.perkelelabs.PyTTY` (the
Flatpak app id):

```
journalctl --user -t com.perkelelabs.PyTTY -f
```

Or select the lines of one process with `journalctl --user _PID=<pid>`. Only the GLib
messages of pytty (for example `g_warning`) have the identifier `pytty`.

To stop the log, remove the variable and restart pytty:

```
flatpak override --user --unset-env=PYTTY_LOG com.perkelelabs.PyTTY
```

## Verification

```
scripts/linux.sh test                        # unit tests (workspace) + desktop-file-validate
just linux test-as-user                      # restore tests as a non-root user
scripts/linux.sh screenshot tour             # acceptance tour -> build/linux/tour-*.png
scripts/linux.sh screenshot splits           # second tab split three ways, left pane focused
scripts/linux.sh screenshot pinned           # pin_pane through tabs, focus, zoom, swap, unpin; `panes` prints each step
scripts/linux.sh screenshot pane-bars        # title bars only with >1 pane in view, close and pin buttons, pane move (`move-pane` = the drop's code path)
scripts/linux.sh screenshot top-row          # the top row: one height with 1 to 20 tabs, the same
                                             # grid, title, window controls at the left, text
                                             # scale 1.25 and 2, narrow, full screen with and
                                             # without the config problem banner, relaunch in
                                             # full screen; prints "top-row-check <name>: ok|FAIL"
scripts/linux.sh screenshot tabs-restore     # 21 tabs: the selected one (first, middle, last) is in
                                             # view after three relaunches and after full screen;
                                             # prints "tabs-restore<-relaunch n>-check <name>:
                                             # ok|FAIL"
scripts/linux.sh screenshot move-tab-ends    # Move Tab to First and to Last with 12 tabs: the
                                             # bar and the agents list scroll to the tab;
                                             # prints "move-tab-ends-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot top-row-mouse  # drags with the mouse: a single tab,
                                             # the drag gap and the buttons, dragging the last
                                             # tab of a second window onto the first, a tab
                                             # reorder, a pane over a tab; the wheel over 20
                                             # tabs; prints "top-row-mouse-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot tab-to-split  # a tab dropped on a pane with the mouse,
                                             # and "Move to Split"; prints
                                             # "tab-to-split-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot run-file  # a rule for executable files, and the items
                                             # for a file in the context menu; prints
                                             # "run-file-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot pane-menu  # the right-click menu of a pane, with the
                                             # mouse: full screen and back, the keys reach the
                                             # shell, a program with mouse reporting gets the
                                             # click; prints "pane-menu-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot menu-bar  # the menu bar with real keys and clicks
                                             # (also COMPOSITOR=gnome and screenshot-gnome46):
                                             # a tap of Alt, Right and Left round the menus,
                                             # also with the pointer on a title, Edit > Find,
                                             # the pointer over a title, clicks on the bar,
                                             # no resize, Escape, a second tap, a click,
                                             # Alt+click, Alt+b, F10, View > Menu Bar, the
                                             # colour schemes (menu-bar-*.png); prints
                                             # "menu-bar-check <name>: ok|FAIL"
just linux screenshot-gnome46 menu-bar-gnome46  # GNOME Shell 46: the pointer after a key opens
                                             # the next menu, the keys with the pointer on a
                                             # title, clicks on the bar, Escape
COMPOSITOR=x11 scripts/linux.sh screenshot spaces-sidebar  # spaces: the New Space button, the
                                             # sidebar with two spaces, a click on a row, Alt+Down
                                             # and Ctrl+1, Rename Space and Close Space of the
                                             # context menu of a row, the status of a hidden
                                             # space and of its tabs, the bell, clipboard
                                             # question and download of a hidden pane, the
                                             # pinned pane in no row, a space change in the
                                             # tab overview, Show Sidebar, Undo Close, Move Tab
                                             # to Space, the time of a change of the space
                                             # (`switch-time`), the hotkey window without
                                             # spaces; prints "spaces-sidebar-check <name>:
                                             # ok|FAIL". Xvfb with openbox does not draw a popup
                                             # that is fully inside the window, so
                                             # `space-menu-shot` saves the open context menu by
                                             # itself (spaces-sidebar-row-menu.png)
scripts/linux.sh screenshot access           # the questions of an agent in a koppi, over its
                                             # terminal; needs tyttyy 1.7 (see the preset)
COMPOSITOR=x11 scripts/linux.sh screenshot agents-sidebar  # the agents list: rows of two
                                             # spaces and two windows with their states,
                                             # the idle state of a space, a click that goes to a
                                             # pane in a hidden space and in another window,
                                             # the accessible label, Order of agents and Agents
                                             # of in the settings window, a program that ends,
                                             # an OSC 21337 label;
                                             # prints "agents-sidebar-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot agents-menu  # the right-click menu of an agent row:
                                             # "Move to Space" for a tab of a hidden space and
                                             # of another window;
                                             # prints "agents-menu-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot favorites  # the star of a favorite tab in the tab
                                             # bar and the agents list, and its menu item;
                                             # prints "favorites-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot navigation-mode  # navigation mode with real
                                             # keys: the sidebar of one space, the frame of the
                                             # selection and the text of the screen reader,
                                             # Down, j, k, the wrap at the ends (also when a
                                             # button had the keyboard) and a held key that
                                             # stops there, Tab and a held Tab, Enter, a
                                             # digit, Escape,
                                             # the setting in the settings window and the
                                             # window that follows the selection, a click on a
                                             # row;
                                             # prints "navigation-mode-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot spaces-order  # Move Up and Move Down of a row,
                                             # a drag of a row, "Move to Space" after a right
                                             # click on a tab, a tab dropped on a row (xdotool),
                                             # drops that put the tab back, the rows that take
                                             # a drop, tabs of a second window dropped on rows,
                                             # and the order after a restart
                                             # (spaces-order.steps2); each drag checks that the
                                             # window did not move; prints
                                             # "spaces-order<-relaunch>-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot sidebar-drop  # what the rows show during a
                                             # drag, in sidebar-drop-drag-*.png
COMPOSITOR=x11 scripts/linux.sh screenshot sidebar-icons  # the favicons of the spaces and the
                                             # icons of the agent programs
COMPOSITOR=x11 scripts/linux.sh screenshot spaces-restore  # two spaces, a name, Show
                                             # Sidebar off and the width of the sidebar come
                                             # back after a restart
                                             # (spaces-restore.steps2); prints
                                             # "spaces-restore<-relaunch>-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot sidebar-width  # a drag of the edge of the
                                             # sidebar (xdotool), the limits 140 and 960, a
                                             # narrow window (the panes keep 240 px, also with
                                             # Show Sidebar and navigation mode), a new window,
                                             # a drag in a second window, large text (text
                                             # scale 3, no change) and a terminal font of 28 pt;
                                             # prints
                                             # "sidebar-width-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot sidebar-divider  # the divider between the
                                             # lists: five rows below the last space row with
                                             # no drag, also in a short window,
                                             # a drag (xdotool), a click that does not move
                                             # it, a double click that puts it back, a tab
                                             # dropped over a space row that is scrolled
                                             # out, two rows and a heading for
                                             # each list, the limits 100 and 900 of the core
                                             # in a tall window, navigation mode in a short
                                             # agents list, Show Sidebar off and on, a new
                                             # window and a restart
                                             # (sidebar-divider.steps2); prints
                                             # "sidebar-divider<-relaunch>-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot sidebar-sort  # the sort label of the agents
                                             # list (a click with xdotool, the palette, the
                                             # main menu, the setting and its titles Grouped
                                             # and Priority) and the Show Spaces button (a
                                             # click, Show Sidebar, New Space with a hidden
                                             # sidebar, a new window, the hotkey window);
                                             # prints "sidebar-sort-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot sidebar-look  # the look of the sidebar: the
                                             # colours and the font of the terminal, the state
                                             # symbols, bold rows, the frame of navigation
                                             # mode, a size that the text scale does not
                                             # change, with pytty-dark (sidebar-look-dark.png),
                                             # solarized-light (sidebar-look-light.png) and a
                                             # family from [font] files
                                             # (sidebar-look-font-file.png); prints
                                             # "sidebar-look-check <name>: ok|FAIL"
just linux gtk-libs                          # GTK of the Flatpak runtime -> build/gtk-libs;
                                             # PYTTY_GTK_LIBS=$PWD/build/gtk-libs runs the
                                             # presets with it
scripts/linux.sh screenshot find             # find panel: no grid change, a match scrolled clear
                                             # of it, translucent on a first screen, a split, a
                                             # narrow window, timestamps, light (find-*.png)
COMPOSITOR=x11 scripts/linux.sh screenshot find-quick  # the find panel in the quick terminal
COMPOSITOR=x11 scripts/linux.sh screenshot find-keys  # Ctrl+Shift+F with real keys: the field
                                             # keeps its text, all selected, after a close, in
                                             # the field and from the terminal; prints
                                             # "find-keys-check <name>: ok|FAIL"
scripts/linux.sh screenshot scroll-glide     # a glide reaches the top and the bottom of the
                                             # scrollback; prints "scroll-glide-check <name>: ok|FAIL"
scripts/linux.sh screenshot prefs "" light   # preferences window: Appearance, Color Schemes, Nord, narrow
                                             # (build/linux/prefs-*-preferences.png)
scripts/linux.sh screenshot prefs-search     # search of the preferences: the option rows in
                                             # the order of the core search, page rows; prints
                                             # "prefs-search-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot agents-settings  # the Sidebar page: a program
                                             # name added to the agent programs; prints
                                             # "agents-check <name>: ok|FAIL"
scripts/linux.sh screenshot config-error     # syntax error -> banner, old config stays
COMPOSITOR=x11 scripts/linux.sh screenshot config-skip  # faulty entries skipped, the rest
                                             # applies; banner in each window and the quick
                                             # terminal; preferences write and fix; relaunch
COMPOSITOR=x11 scripts/linux.sh screenshot config-fix   # the fixes of the banner (also in the quick
                                             # terminal) and of the Problems page, the
                                             # questions, the file text, narrow windows
scripts/linux.sh screenshot config-file      # config file row: Copy Path (pasted into the
                                             # terminal), Open in Text Editor (no editor in the
                                             # container: the toast gives the error), Shortcuts page
scripts/linux.sh screenshot progress         # OSC 9;4 tab spinner + build/linux/progress-dbus.txt
GTK_A11Y=atspi scripts/linux.sh screenshot a11y      # pyatspi reads the terminal and finds the
                                             # sort label, the Show Spaces button and the
                                             # Insert Path popups by name (docker/a11y-check.py)
COMPOSITOR=sway scripts/linux.sh screenshot quick    # layer-shell quick terminal: slide, sizes per
                                             # position, notes (build/linux/quick-output*.png)
COMPOSITOR=sway scripts/linux.sh screenshot quick-screens  # two outputs: no slide from the edge
                                             # next to the other output (quick-screens-*.png)
COMPOSITOR=x11 scripts/linux.sh screenshot quick-x11  # quick terminal on X11: place per position,
                                             # hints, hot reload, slide (quick-x11-*.png)
COMPOSITOR=gnome scripts/linux.sh screenshot quick-gnome  # headless GNOME Shell: size per position,
                                             # full screen, second screen, notes (quick-gnome-*.png)
COMPOSITOR=gnome scripts/linux.sh screenshot notifications  # GNOME Shell's notification list
                                             # (docker/notifications.sh): none stay for a tab
                                             # that is selected (also after the user closed
                                             # one), a clicked notification, a closed pane,
                                             # the hotkey window that shows, a quit
                                             # (.steps2); notifications-list.png
COMPOSITOR=gnome PYTTY_MONITORS=3200x2000 PYTTY_SCALE=2 scripts/linux.sh screenshot quick-scale
                                             # quick terminal at a scale (also 2400x1500 at 1.5)
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on scripts/linux.sh screenshot extension-gnome
                                             # the GNOME Shell extension places the window:
                                             # positions, screens, hot reload, off and on;
                                             # also extension-later (PYTTY_GNOME_EXTENSION=off),
                                             # extension-install (no variable), and
                                             # extension-absent (COMPOSITOR=sway
                                             # PYTTY_DESKTOP=KDE, COMPOSITOR=x11
                                             # PYTTY_DESKTOP=GNOME); just linux screenshot-gnome46
                                             # <preset> runs them on GNOME Shell 46
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS="3200x2000 1500x900 800x1280" scripts/linux.sh screenshot window-place-restore
                                             # the extension places a terminal window: a
                                             # restored one at its home place from its first
                                             # frame; also each window-place-* preset of
                                             # "GNOME Shell extension" (Tests), on GNOME
                                             # Shell 46 also with PYTTY_LAYOUT=physical, and
                                             # extension-two (the extension of an older pytty
                                             # next to it; its header says how; not in CI)
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=1600x1000 scripts/linux.sh screenshot window-place-desk
                                             # after a relaunch: restored windows on their
                                             # workspaces, minimized, in their order, with
                                             # the focus; Restarting keeps the workspaces;
                                             # also window-place-quit (after a quit: on the
                                             # workspace in use)
scripts/linux.sh screenshot restart-update   # Relaunch to Update (docker/install-build.sh
                                             # installs a newer build): the notice in each
                                             # window, the hotkey window too; after the execv
                                             # the windows, the hotkey window on the screen,
                                             # the same programs and app PID, the daemon with
                                             # its PID and the new file; "restart-update-
                                             # restarted-check <name>: ok|FAIL"
scripts/linux.sh screenshot window-place-minimized  # Wayland without the extension: a
                                             # window minimized one time, then the session
                                             # file forgets the state
scripts/linux.sh screenshot restart-no-daemon  # [restore] processes off: after the execv
                                             # no zombie child of the app
scripts/linux.sh screenshot restart-hotkey   # the hotkey window, hidden at the relaunch,
                                             # stays hidden and keeps the app when the last
                                             # terminal window closes; its programs run on;
                                             # no hotkey.shortcut: the toggle shows it
PYTTY_GIT_DESCRIBE=v<version>-0-g0123456789 scripts/linux.sh screenshot update-notice
                                             # (a release build) no notice for the same
                                             # release; one size change for the show and one
                                             # for the dismiss; "Do not show again" and a
                                             # plain Dismiss; the next build shows it again
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_LOG=info scripts/linux.sh screenshot restart-places
                                             # three windows on two screens and workspaces,
                                             # one minimized: after the relaunch the same
                                             # places, order and focus, no workspace removed;
                                             # also on GNOME Shell 46; its header has a run
                                             # with an older extension
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=1600x1000 PYTTY_LOG=info scripts/linux.sh screenshot restart-unmap-first
                                             # a window closes before Restarting comes: its
                                             # workspace stays 10 s, then GNOME removes it
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_GNOME_EXTENSION_VERSION=4 PYTTY_LOG=info scripts/linux.sh screenshot restart-extension
                                             # the relaunch writes the files of the installed
                                             # (older) extension, the lists stay, the reminder
                                             # to log out, no reminder after its Dismiss
                                             # (.steps2); restart-extension-absent (no
                                             # extension: the second line, Show) and
                                             # restart-extension-off (PYTTY_GNOME_EXTENSION=off:
                                             # new files, still off); also on GNOME Shell 46
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on scripts/linux.sh screenshot ext-uninstall
                                             # just ext-uninstall: the UUID out of the two
                                             # lists, the directory gone, the shell turns the
                                             # extension off, a second run, the guards; also
                                             # on GNOME Shell 46 and with COMPOSITOR=mutter
                                             # (no GNOME Shell; also no session bus)
COMPOSITOR=gnome scripts/linux.sh screenshot ext-install
                                             # just ext-install: a new install, a second
                                             # run (up to date), an update of a changed
                                             # file, the removal of the older UUID, another
                                             # desktop, XDG_DATA_HOME; also on GNOME Shell 46
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on scripts/linux.sh screenshot extension-screen
                                             # each frame of each show is on the target
                                             # screen (no frame on the other screen)
COMPOSITOR=gnome PYTTY_MONITORS="1600x1000 1280x800 1600x1200" scripts/linux.sh screenshot monitor-switch
                                             # pyttyMonitor of docker/gnome-shell-test.js
                                             # turns a monitor off and on, also with
                                             # another scale (a dock that goes away and
                                             # comes back; also on GNOME Shell 46)
COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on scripts/linux.sh screenshot hotkey-size-gnome
                                             # height and width in rows and columns with
                                             # the extension, on a wide and a narrow screen;
                                             # also hotkey-size-screens (no frame on the
                                             # other screen), hotkey-size-x11 (COMPOSITOR=x11),
                                             # hotkey-size-sway (COMPOSITOR=sway),
                                             # hotkey-size-scale (scale 2, also with
                                             # PYTTY_LAYOUT=physical) and hotkey-profile-times
                                             # (COMPOSITOR=x11: no times in the hotkey window
                                             # through its profile)
scripts/linux.sh screenshot quick-quit       # dock Quit with the quick terminal shown; also
                                             # quick-sigterm, quick-last (last normal window
                                             # closed, then app.quit): never saved
scripts/linux.sh screenshot links            # Ctrl-hover underline; Ctrl-click runs links.editor,
                                             # also for a file:// address; the toast of a
                                             # handler that cannot start; rules of
                                             # [[links.open]] with a program, a window and a
                                             # tab ("links-check <name>: ok|FAIL")
COMPOSITOR=x11 scripts/linux.sh screenshot links-flatpak  # the programs of links go through
                                             # `flatpak-spawn --host` (a fake one); prints
                                             # "links-flatpak-check <name>: ok|FAIL"
scripts/linux.sh screenshot file-manager     # a fake org.freedesktop.FileManager1: a folder, a
                                             # file, an error (toast), and no service; with
                                             # COMPOSITOR=sway or mutter also the activation
                                             # token; "file-manager-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot palette  # command palette: "split", "zoom" and
                                             # "pane" (disabled actions dimmed, last), the
                                             # end of the full list, Enter on a disabled row
scripts/linux.sh screenshot global-find      # Find in All Panes across two tabs
COMPOSITOR=x11 scripts/linux.sh screenshot insert-path  # Insert Path in a folder that the
                                             # shell reports (OSC 7): names with a space, a ',
                                             # a $ and a tab; filter, Right and Tab into a
                                             # folder, Left up, Shift+Left edits the
                                             # filter, Enter types the quoted path
                                             # (printf shows one argument), the tab asks
                                             # first, Escape; the right-click menu and the
                                             # command palette open it; a click in this pane
                                             # or another closes it, and the keys go to the
                                             # clicked pane; then the hotkey window keeps its
                                             # list and stays; "insert-path-check <name>:
                                             # ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot insert-path-reason  # the reason at the cursor
                                             # with `ssh` in front and with a folder of another
                                             # host (OSC 7); Escape closes it, a typed key
                                             # closes it and reaches the program;
                                             # "insert-path-reason-check <name>: ok|FAIL"
COMPOSITOR=gnome scripts/linux.sh screenshot insert-path-gnome  # the list in the hotkey
                                             # window on headless GNOME Shell (Wayland), with
                                             # the default hide_on_focus_loss: the window
                                             # stays and the list keeps the focus (the main
                                             # menu popover hides it there);
                                             # "insert-path-gnome-check <name>: ok|FAIL"
scripts/linux.sh screenshot paste-escaped    # Paste Escaped: one argument with a space, a ',
                                             # a $ and a final line ending; a tab asks first;
                                             # "paste-escaped-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot activity  # the activity list: empty, all groups
                                             # in two windows, the reload while it shows,
                                             # Enter to another window and tab, a click
                                             # after a reload, from the menu and the
                                             # palette, lists in two windows;
                                             # "activity-check <name>: ok|FAIL"
scripts/linux.sh screenshot busy             # close_pane on `sleep` -> busy-ask.png, then closed
scripts/linux.sh screenshot busy-quit        # quit with two programs -> one confirmation
scripts/linux.sh screenshot osc52            # OSC 52 read -> permission prompt
scripts/linux.sh screenshot status           # failed progress in a background tab
scripts/linux.sh screenshot restore          # quit, relaunch: restore-relaunch.png has the two tabs
                                             # back; prints "restore-relaunch-check <name>: ok|FAIL"
scripts/linux.sh screenshot processes        # quit, relaunch: the same shell and program carry
                                             # on; "processes-relaunch-check <what>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot processes-close  # the same with a click on the
                                             # close button of the last window
scripts/linux.sh screenshot processes-close-full-screen  # a close request in full screen
scripts/linux.sh screenshot timestamps       # Timestamps switch with a pane open, a new tab, a
                                             # full-screen program (no times); prints
                                             # "timestamps-check <name>: ok|FAIL"
scripts/linux.sh screenshot timestamps-launch  # the option at start, restored contents (no
                                             # times on the restored rows), relaunch check
scripts/linux.sh screenshot timestamps-column  # the timestamp column: a line as wide as the
                                             # grid stays whole, a burst, the toggle, a new
                                             # window, a split, tmux at full width; prints
                                             # "timestamps-column-check <name>: ok|FAIL"
scripts/linux.sh screenshot timestamps-ended   # a command that ends at once: the login shell
                                             # has the column and the narrower grid
COMPOSITOR=x11 scripts/linux.sh screenshot timestamps-quick  # the quick terminal with times
COMPOSITOR=mutter scripts/linux.sh screenshot timestamps-restore  # dock Quit, three relaunches:
                                             # the saved size and the same grid each time
scripts/linux.sh screenshot timestamps-less    # less with LESS=-RFX (normal screen: times) and
                                             # without -X (alternate screen: no times)
scripts/linux.sh screenshot last-window      # close button + confirm, relaunch: size, tabs and
                                             # screen back; "last-window-relaunch-check
                                             # <name>: ok|FAIL" (weston sizes)
scripts/linux.sh screenshot quit-all         # "Quit" in the GNOME dock with three windows and a
                                             # program: one question, all windows come back
scripts/linux.sh screenshot quit-action      # app.quit over D-Bus (GNOME Shell's Quit) asks first
scripts/linux.sh screenshot sigterm          # SIGTERM saves both windows; relaunch check
COMPOSITOR=mutter scripts/linux.sh screenshot window-size   # new window 100x30 cells, then
                                             # the same size over three launches (also with
                                             # PYTTY_SCALE=2 PYTTY_MONITORS=3200x2000)
COMPOSITOR=mutter scripts/linux.sh screenshot window-state  # maximized over three launches,
                                             # normal size kept
scripts/linux.sh screenshot images           # OSC 1337 and kitty PNGs (apps/linux/screenshots/make-png.py)
COMPOSITOR=sway scripts/linux.sh screenshot download # OSC 1337 inline=0 -> save dialog (download-output.png)
scripts/linux.sh screenshot ipc              # CLI over the socket: badge, dimming, hotkey toggle
COMPOSITOR=sway PYTTY_SCALE=1.25 scripts/linux.sh screenshot scale  # HiDPI, see below
COMPOSITOR=x11 scripts/linux.sh screenshot x11  # Xvfb + openbox: keys, X selections, ibus, hotkey (## X11)
COMPOSITOR=x11 scripts/linux.sh screenshot shortcuts  # Keyboard Shortcuts page: xdotool keys into the
                                             # record dialog, Revert, Move Here, Backspace, Remove from
                                             # GNOME (gsettings + dconf in the container, and a
                                             # no-op gsettings first in PATH); prints
                                             # "shortcuts-check <name>: ok|FAIL"
COMPOSITOR=x11 PYTTY_DESKTOP=GNOME scripts/linux.sh screenshot hotkey  # Hotkey Window page:
                                             # the recorder, no GNOME write for the default
                                             # alone, pytty's GNOME custom shortcut (a
                                             # stand-in media-keys schema, a user's custom
                                             # shortcut that must stay), its command toggling
                                             # the quick terminal (focus, hide, focus loss),
                                             # gapplication, Backspace (off), Revert, a
                                             # gsettings error; "hotkey-check <name>: ok|FAIL"
scripts/linux.sh screenshot hotkey-wayland   # weston (no layer-shell): gapplication and the
                                             # CLI show the quick terminal as a plain window
COMPOSITOR=x11 scripts/linux.sh screenshot lists  # list options of the preferences: xdotool types
                                             # items, Enter, Tab to Remove, a reload while an
                                             # item is typed, all Features removed;
                                             # prints "lists-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot bad-command  # terminal.command that cannot start:
                                             # errors on the Command row (nothing written), a
                                             # reload -> banner, new tab and split run the login
                                             # shell, relaunch opens the window (.steps2);
                                             # prints "bad-command-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot command-args  # command rows ("Path to command",
                                             # "Argument 1"), "Split into Arguments", Ctrl+F
                                             # and Escape in the preferences; a command that
                                             # ends at once: new tab, split, the problem on the
                                             # Command row, a held pane (Enter, Ctrl+D) and a
                                             # relaunch (.steps2); prints
                                             # "command-args-check <name>: ok|FAIL"
scripts/linux.sh screenshot ended-quit        # a command that ends at once in two windows,
                                             # dock Quit (close-all), relaunch: both windows
                                             # back with the notice and a shell
COMPOSITOR=mutter scripts/linux.sh screenshot ended-state  # the pane in the place of a
                                             # command that ended at once keeps the window
                                             # maximized, also after a relaunch
COMPOSITOR=x11 scripts/linux.sh screenshot ended-quick  # the quick terminal with that
                                             # command: it stays, no loop, a shell answers
                                             # after 4 s ("ended-*-check <name>: ok|FAIL")
COMPOSITOR=x11 scripts/linux.sh screenshot editor  # editor chooser (Links) with fake
                                             # `code` and `nvim`: known editors, a Ctrl-click
                                             # at a line, custom commands that are refused,
                                             # the file chooser (xclip and xdotool), Open in
                                             # Text Editor; prints "editor-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot open-links  # Open Links on the Links page with fake programs:
                                             # two rules made in the window, clicks on links
                                             # that use them, order, remove, search, a narrow
                                             # window; "open-links-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot open-links-program  # its Program field: the list of
                                             # each kind of link, commands that are refused,
                                             # the file chooser, a check that ends late;
                                             # "open-links-program-check <name>: ok|FAIL"
COMPOSITOR=x11 scripts/linux.sh screenshot search-scroll  # preferences search: a click on a
                                             # result scrolls the row into view (a new window,
                                             # a shown page, Keyboard Shortcuts, a list option,
                                             # a resized window, the narrow layout); prints
                                             # "search-scroll-check <name>: ok|FAIL"
scripts/linux.sh screenshot profiles         # profile options of the preferences: no profiles,
                                             # two profiles (added in the file while the window
                                             # is open), a missing profile and its repair with
                                             # "None"; prints "profiles-check <name>: ok|FAIL"
scripts/linux.sh bench                       # release build, performance phases (docs/performance.md#linux)
```

**Scaling** (2026-10-20, sway headless, `output scale` 1, 1.25, 1.5, 2): GTK uses
`wp_fractional_scale_v1` + `wp_viewport` (at 1.25: 1650x1050 buffer for a 1320x840
surface), so the window is rendered at the device scale, not upscaled. The `scale` preset
prints text, CJK, emoji, box drawing and shades plus `stty size`, captures the output with
`grim` (`build/linux/scale-<scale>.png`) and saves the pane texture
(`build/linux/scale-texture.png`). The captured pane matches the texture pixel for pixel at
1 and 2, within 3/255 at 1.25 and within 15/255 on glyph edges at 1.5 (lavapipe); box
lines stay one device pixel wide and solid. Padding stays about 7 logical px at every scale
and the grid fills the pane (`stty size`: 52x176 at 1, 40x144 at 1.25, 32x121 at 1.5,
23x87 at 2 in a 1600x1000 output).

`screenshot` starts headless weston (desktop shell, so windows can be resized; no
layer-shell, like GNOME), with `COMPOSITOR=sway` headless sway (wlroots, layer-shell;
`grim` captures the whole output), with `COMPOSITOR=x11` Xvfb and openbox
(`GDK_BACKEND=x11`, `GTK_IM_MODULE=ibus`; `xwd -root` captures the screen), with
`COMPOSITOR=mutter` headless Mutter, GNOME's compositor (window placement, size limits and
automatic maximize as on GNOME; image `pytty-linux-gnome:dev`, see below; one virtual
monitor per size in `PYTTY_MONITORS`, default
`1600x1000`; `PYTTY_SCALE` sets the scale of the first one with `gdctl`; Mutter's own bus
address is in `$XDG_RUNTIME_DIR/mutter-bus`; no capture of the whole output), or with
`COMPOSITOR=gnome` headless GNOME Shell (Mutter with the top bar and its work area, with
its animations (`--force-animations`: it turns them off with software rendering); the app
runs on the shell's session bus, as on a GNOME desktop; `PYTTY_GNOME_EXTENSION=on` or `off`
installs pytty's GNOME Shell extension in the container before the shell starts (`PYTTY_GNOME_EXTENSION_FROM` takes the files from other directories of the repository, separated by spaces, one extension each, such as an older version for `extension-two`; `PYTTY_GNOME_EXTENSION_VERSION` sets its `VERSION`, an older extension with other files for `restart-extension`); `PYTTY_MONITORS` default `1600x1000 1280x800`, and
`PYTTY_SCALE` as for mutter (`PYTTY_LAYOUT=physical` with it: the layout of GNOME without fractional scaling); the shell on its own session bus and a private stand-in for
the system bus, `XDG_CURRENT_DESKTOP=GNOME`; `docker/gnome-shell-test.js` turns on unsafe
mode and adds a virtual keyboard and pointer, and `docker/quick-frame.sh` reads window
frames through `org.gnome.Shell.Eval`, moves the pointer and captures the screen; helpers
for Eval set the scale, the origin and the primary flag of each monitor (`pyttyLayout`,
also on GNOME 46, which has no `gdctl`), move the pointer when Mutter creates the next
window (`pyttyPointerAtCreate`) and check each painted frame of a window against one
rectangle (`pyttyFramesAt`, `quick-frame.sh --frames-at`; the preset `gnome-harness`
checks them); `pyttyWindows` and `pyttyCentred` describe each terminal window in logical
pixels, from the corner of its screen or from the centre of the work area; `pyttyMove`,
`pyttyPointerOn`, `pyttyMaximize` and `pyttyStrut` move a window or the pointer to a
monitor (by its connector), maximize a window, or make a work area smaller as a dock does;
with `PYTTY_LAYOUT=physical` `pyttyLayout` keeps the physical layout mode, also on GNOME
46; the hot corner is off; the virtual monitors are equal monitors for pytty (vendor
`MetaVendor`, product `MetaVirtualMonitor`, only the serial differs), so the home screen of a
window that goes away is found on another one, and a preset gets a home screen that is not
connected through another vendor in the session file), runs the
debug build under `dbus-run-session` with `PYTTY_DEBUG_SCRIPT` (the preset's steps),
`XDG_CURRENT_DESKTOP` from `PYTTY_DESKTOP` (empty by default, never the host's) and
`PYTTY_SCREENSHOT=build/linux/<name>.png`. Steps (`ui/debug.rs`): `do <core action>`,
`gaction <app.x>`, `type <text>` (`\n` is Enter), `expect <text>` (waits for screen
content), `select c1 r1 c2 r2` (mouse drag through the core), `preedit` / `commit` (IME),
`find` / `find-regex`, `find-close`, `find-panel` (checks the place and state of the find
panel), `in-quick <step>` (a step on the quick terminal), `top-bars` (checks the height of
the top bars), `gtk-setting <name> <value>` (text scale, place of the window controls),
`resize w h`, `exec <shell command>`, `save-texture <path>` (the
focused pane's texture as PNG), `expect-windows <n>`,
`windows`, `hover c r` / `ctrl-click c r`, `dialog-text <text>`, `dialog-response <id>`,
`clipboard <text>` (`\n` and `\t` are a line ending and a tab), `insert-path <what>
open|closed` (the Insert Path popup at the cursor with the focus, or closed with the focus
in the pane), `expect-insert-path <what> = <text>` (what the popup shows),
`sidebar <what> hidden|<rows>` (a row with a state ends with the state id, `(idle)`),
`sidebar-look <what> <family> <size>px <#rrggbb>` (Pango finds this font family and this
size for the text of the sidebar, and the sidebar has this background below its lists),
`sidebar-width <what> <px> [<core>]` (the lists show this wide and the core has the
width `core`, by default `px`), `sidebar-drag <dx>` (a drag of the grip of this window
with the X pointer, xdotool), `sidebar-grip <what>` (the grip has the `col-resize` pointer
and takes no focus), `sidebar-divider <what> spaces <a>/<n> agents <b>/<m> divider=<y>
core=<share>|none` (`a` of `n` space rows and `b` of `m` agent rows show complete, the
divider is `y` px below the top of the lists, the core has this share), `sidebar-divider-drag
<dy>` (a drag of the divider with the X pointer, xdotool), `sidebar-divider-double-click`
(a double click on the divider, xdotool), `sidebar-divider-grip <what>`
(the grip of the divider has the `row-resize` pointer and takes no focus),
`sidebar-in-view <what> space|agent <n>` (row `n` shows complete in its list),
`selected-tab-in-view <what>` (the selected tab shows complete in the tab bar),
`sidebar-sort <what> hidden|<text>` (the text of the sort label), `sidebar-sort-click` (a
click on the sort label with the X pointer, xdotool), `sidebar-button <what>
none|pressed|released <tooltip>` (the Show Spaces button of the top row),
`sidebar-button-click` (a click on it with the X pointer), `space-click <n>`, `space-menu <n> [<item>]`,
`agents <what> hidden|none|<rows>` (an agent row shows `<heading> · <name>`, followed by
` / <title>` when the title shows, and ends with the state id, and `bold` when its heading
is bold: `2 · alpha · codex / alpha (blocked, bold)`; the highlighted row of the focused
pane is in brackets), `agent-label <what> <n> <label>`, `agent-click <n>`,
`agent-menu <n> [<item>]`, `agent-menu-items <what> <n> = <submenus>`, `row-click space|machine|agent
<n> <button>` (the X pointer),
`navigation <what> none|space <n>: <text>|agent <n>: <text>` (the selection of navigation
mode that the sidebar draws, and the text of the screen reader),
`view-mark` / `view-same <what>` (a pane keeps its `TerminalWidget`),
`space-menu-shot <name>`, `new-space-button` and `switch-time <what> <action> <back>
<times>` (the sidebar, its agents list and the time of a change of the space, see the table in
`ui/debug.rs`), `close-window` (the close button; saves the final screenshot first), `close-all` (every
window asked to close at once, as the GNOME dock's "Quit" does), `extension-restarting`
(the signal `Restarting` to the GNOME Shell extension), `window-state
maximize|unmaximize|fullscreen|unfullscreen`, `check-window` / `check-text` /
`check-size` / `check-grid` (print `<name>-check <what>: ok|FAIL`), `shot <name>`,
`keep-programs` (quitting leaves the programs running in the pty daemon; without it a
scripted run ends them). A
`<name>.steps2` file runs a second launch in the same container (session restore); its line
`# relaunches: <n>` (or `PYTTY_RELAUNCHES`) runs it n times, as `<name>-relaunch`,
`<name>-relaunch2`... Before each of them `/tmp/before-launch`, when a preset wrote it
(the `window-place-*` presets copy their `<name>.before`), runs with the number of the
launch: it can change the session file or move the pointer. `/tmp/pytty.log` has the
stderr of each launch (`PYTTY_LOG`). Each step and each screenshot waits until no pane has
a frame pending, at most 5 s (GNOME sends no frame callbacks to a window that another window
covers); screenshots then render the window through `GtkWidgetPaintable`, so dialogs are included.

Both GNOME options run in the image `pytty-linux-gnome:dev` (`docker/linux-gnome.Dockerfile`:
Mutter and GNOME Shell on top of the main image, which keeps its tag). Mutter brings
gnome-settings-daemon and its schemas; in the main image they made the `hotkey` preset's
check `gsettings-error` fail, as that check removes the stand-in schema and expects an
error. Which one: `mutter` starts fast; use it for checks that the app makes itself (window
size, state, grid, quit), where GNOME's placement and size rules matter but the top bar
does not. `gnome` adds the whole shell: use it when a check needs the top bar's work area,
the frame of a window as the shell sees it, the keyboard focus (a virtual keyboard), the
pointer on a second screen, or a capture of the screen (`quick-gnome`). `just linux
screenshot-gnome46 <preset>` (`scripts/gnome46.sh`) runs a `gnome` preset against GNOME
Shell 46.0 of Ubuntu 24.04 (`docker/linux-gnome46.Dockerfile`, started by
`docker/gnome46-shell.sh`): pytty needs GTK 4.22 and runs in the GNOME image, the shell in
its own container; they share the runtime directory (Wayland socket, session bus, log), the
dconf database and the extension directory. pytty starts when the shell is ready and, with
`PYTTY_GNOME_EXTENSION=on`, the extension is enabled. GNOME Shell 46 at times stalls
minutes at its start and then keeps the extension off: after 30 s the script prints "GNOME
Shell not ready in 30 s" and starts a second shell. A `<preset>.steps2` runs in a second
launch of pytty against the same shell, n times with `# relaunches: <n>`, as with `just
linux screenshot`. With `PYTTY_LINUX_PREBUILT=1` the script builds no image: it uses
`pytty-linux-gnome:dev` and `pytty-linux-gnome46:dev` as they are, as `scripts/linux.sh`
does with its images.

The `tour` preset covers the phase 2 acceptance criteria: a real login shell, `printf
'\e[1;31mred\e[0m 你好 🙂\n'` (bold red, CJK, colour emoji), a split, `seq 1 200` scrolled
back a page, a mouse selection copied and pasted at the prompt, IME pre-edit, a second
tab, and a window resize with reflow.

## Known gaps

- Insert Path and Paste Escaped are tested in the container only (X11, weston, and the
  hotkey window on headless GNOME Shell without keys). The Flatpak, where the host agent
  reads the folder of the host, the keys in the popup of the hotkey window on GNOME on
  Wayland, and an input method in the filter field wait for a check on a real desktop. The
  popup never goes outside the window, except in a window smaller than its minimum size: in
  a small window its list is shorter.
- Rendering runs on the UI thread's frame clock; `session_handle` + `needs_render` allow a
  render thread later if profiling asks for it.
- Session restore places windows on their screens only on GNOME on Wayland with the
  extension: elsewhere Wayland lets clients choose only their size, and GTK 4 has no call
  that moves a window on X11 (pytty does not use Xlib for it).
- Scaling has been verified on headless sway, and the size of a new window on headless
  Mutter at 1, 1.25, 1.5, 1.75 and 2, with the software renderer only; real GPUs and a
  real GNOME session remain to be checked.
- Keypad keys cannot be recorded in the shortcut editor (the shortcut syntax has no names
  for them).
- GNOME conflicts are read when the page opens or is shown, and after a removal; a change
  in GNOME Settings while the page is open shows after the next of these. Only GNOME
  schemas are read: KDE, Sway and others show pytty's own conflicts only.
- The GNOME check compares accelerators by keyval: a GNOME accelerator written with a
  shifted symbol (`<Control>question`) does not match pytty's `ctrl+shift+/`.
- The 16 ANSI colours and the single colours of a profile have no editor: the page selects
  its colour schemes, and removes the colours that the file sets.
- The GNOME custom shortcut of the hotkey window was tested with gsettings and dconf in the
  container only, not on a GNOME Shell session. When the user removes it in GNOME
  Settings, the status still says "Active" until pytty starts again or the shortcut
  changes; then pytty adds it again (the file still sets the shortcut). A Flatpak
  uninstall leaves it in GNOME Settings (remove it there, or turn the hotkey off first).
- The Flatpak shows a pointer that is too large (2x at scale 2) on GNOME 46, for example
  Ubuntu 24.04, when a monitor scale is more than 1. Mutter 46 does not have the cursor-shape
  protocol, and it ignores `wp_viewporter` on cursor surfaces. GTK 4.16 and later load the
  cursor image at the monitor scale and make it smaller only with the viewport. This
  occurs in all GTK 4.16+ Flatpak apps; Mutter 47.4 and later are correct (mutter!3859).
  pytty has no workaround: the workaround makes the pointer image soft.
- In the Flatpak, the host agent is a static musl binary, and musl does not load NSS
  modules. When the environment of the Flatpak session helper has no `SHELL`, the agent
  reads the login shell from `/etc/passwd` only, so a user from LDAP, SSSD or
  systemd-homed gets `/bin/sh` (ADR 0018). Set `terminal.command` to use another shell.
  Not tested.
- The pty daemon's systemd scopes and its Flatpak path (`flatpak-spawn --host` to the
  agent's `--ptyd` mode, the socket under `~/.var/app`) have not been run on a real
  systemd host with a logout; the container has no user manager. See "The pty daemon and
  systemd" for what is tested.
- Of the native build, the GUI run that shows programs outliving the app
  (`scripts/linux.sh screenshot processes`) prints its checks but does not fail on them,
  as the other presets; the daemon and the core's use of it are asserted by `cargo test`
  (`crates/pytty-ptyd/tests`). The Flatpak install test (`docker/flatpak-test.sh`) fails
  when the program of the first launch does not answer in the second.
