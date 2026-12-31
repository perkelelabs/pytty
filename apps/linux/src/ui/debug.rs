//! Scripted test hooks for headless verification (`docker/screenshot.sh`, `docker/bench.sh`).
//!
//! `PYTTY_DEBUG_SCRIPT` holds one step per line, run against the first window once it maps:
//!
//! | Step | Does |
//! |---|---|
//! | `do <core action id>` | Perform a core action on the focused pane (`split:right`, `copy`) |
//! | `gaction <app.x / win.x>` | Activate a GTK action (`app.preferences`, `win.tab-overview`) |
//! | `type <text>` | Write to the focused pane as typed (`\n`, `\t`, `\e` escapes) |
//! | `expect <text>` | Wait (up to 15 s) until the focused pane shows `text` |
//! | `save-texture <path>` | Save the focused pane's rendered frame (device pixels) |
//! | `timestamps <what> on\|off` / `timestamps-quick <what> on\|off` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok within 15 s when the last frame of the focused pane (of the quick terminal for `timestamps-quick`) shows a time on at least one row and its grid leaves the timestamp column free (`on`), or shows none and its grid is as wide as the pane (`off`) |
//! | `timestamp-marks <what> on\|off` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the focused pane's last frame has times with repeat marks on and at least one row that repeats the time above (`on`), or with repeat marks off (`off`) |
//! | `windows` | Print every window's id, visibility, mapping and size, the size of its content, its tabs and its focused terminal, and each monitor with its scale |
//! | `panes` | Print every pane view of the window: place in the window, pinned, shown, focus, title bar |
//! | `access-button <title>` | Click the button `title` of the question that the agent in the focused pane asks (`access.rs`) |
//! | `read-button` | Show the focused agent pane as a conversation, or as its terminal again |
//! | `close-button` | Click the close button in the focused pane's title bar |
//! | `pin-button` | Click the pin button in the focused pane's title bar |
//! | `move-pane <n> <fx> <fy>` | Drop the focused pane on the `n`th pane (as `panes` lists them) at that fraction of its view: what a title bar drag does on drop |
//! | `expect-windows <n>` | Wait until `n` windows exist and every pane in them has drawn |
//! | `extension-restarting` | Send the signal `Restarting` to the GNOME Shell extension, as a restart of an update does |
//! | `close-window` | Save the final screenshot (`PYTTY_SCREENSHOT`), then close the window as its close button does. The app ends with its last window, so later steps can be lost |
//! | `close-all` | Save the final screenshot, then ask every terminal window to close in one main-loop turn, as the desktop does for "Quit" in the GNOME dock. Later steps can be lost |
//! | `sigterm` | Save the final screenshot, then send SIGTERM to the app, as the end of the desktop session does. Later steps are lost |
//! | `window-state maximize\|unmaximize\|fullscreen\|unfullscreen` | Ask the window manager to change the state of this window |
//! | `check-size <what> <w>x<h> <state>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when this window's normal size (its size when not maximized or full screen) is `w` x `h` and its state is `normal`, `maximized` or `fullscreen` |
//! | `top-bars <what> <height>` / `top-bars <what> ><height>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the top bars of this window, without the banner rows, are `height` logical pixels high (with `>`: higher) |
//! | `selected-tab <what> in-view\|out-of-view` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when all of the selected tab is in the visible part of the tab bar of this window (`in-view`), or not (`out-of-view`) |
//! | `gtk-setting <name> <value>` | Set a GTK setting of the app, as the desktop does (`gtk-decoration-layout`, `gtk-xft-dpi`: the text scale times 98304) |
//! | `check-grid <what> <cols>x<rows>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the focused pane of the newest window has `cols` columns and `rows` rows |
//! | `check-window <what> <expected>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when `windows=<n> tabs=<n> panes=<n> size=<w>x<h>` (all windows; the size of this window) is `expected` |
//! | `check-text <what> <text>` | Like `expect`, then print `<stem>-check <what>: ok\|FAIL` |
//! | `type-all <text>` / `check-text-all <what> <text>` | `type` and `check-text` for the focused pane of every terminal window (the quick terminal too); the check gives the number of windows |
//! | `config-problem <what> <text>` | Print `<stem>-check <what>: ok\|FAIL`: ok when a config problem of the banner contains `text` within 15 s |
//! | `banner <what> hidden` / `banner <what> <text>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the config problem banner of this window (with `in-quick`: of the quick terminal) is hidden, or shows and its text contains `text` |
//! | `banner-buttons <what> <labels>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the shown buttons of the config problem banner of this window have the labels `labels`, separated by `\|` (`none`: no button) |
//! | `banner-click <label>` | Click the button labelled `label` of the config problem banner of this window |
//! | `problems <what> <texts>` / `problems <what> none` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the Problems page of the open preferences window has one row for each of `texts` (separated by `\|`), in order, and the title of each row contains its text; or no row |
//! | `problems-page <what> shown\|hidden` | Print `<stem>-check <what>: ok\|FAIL`: ok when the Problems page of the open preferences window is in its sidebar (`shown`) or not |
//! | `select <c1> <r1> <c2> <r2>` | Drag-select from cell to cell with the mouse |
//! | `mouse down\|drag\|up <col> <row>` | One left-button event at a cell (fractions, cells outside the pane allowed): a drag held across steps, through the widget's mouse path (selection autoscroll) |
//! | `glide <lines per second>` | Start the glide of the focused pane as the fingers that lift from a touchpad at this velocity do (negative: up), with the ticks on the frame clock |
//! | `check-selection <what> <min lines>` | Print `<stem>-check <what>: ok\|FAIL`: the selection has at least that many lines |
//! | `hover <c> <r>` / `ctrl-click <c> <r>` | Hover a cell with Ctrl held / Ctrl-click it (links) |
//! | `file-menu <what> <c> <r> <items> [item]` | Print `<stem>-check <what>: ok\|FAIL`: ok when the context menu at a cell has these items for the file there (`edit,run`, `edit` or `none`); then run `item` |
//! | `dialog-text <text>` | Type into the focused text field (palette, find dialogs, a dialog of the preferences) |
//! | `dialog-shows <what> = <text>` / `... != <text>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the open alert dialog (of a window or the preferences) shows `text` in a mapped label (or does not) |
//! | `expect-dialog <what> = <text>` / `... != <text>` | The same as `dialog-shows`, but it waits up to 15 s until the check is ok (the result of a reload or of a key) |
//! | `dialog-response <id>` | Answer the open alert dialog (`close`, `cancel`...), also in the preferences |
//! | `clipboard <text>` | Put `text` on the clipboard (`\n` and `\t`: a line ending and a tab) |
//! | `insert-path <what> open\|closed` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the Insert Path popup of this window is open, has the focus and is next to the cursor cell (its left edge at the cell or moved in from the right edge, its top under the row of the cell or its bottom over it), or when it is closed and the focused pane has the focus |
//! | `expect-insert-path <what> = <text>` / `... != <text>` | The same as `expect-dialog` for the Insert Path popup of this window: its folder, rows, status or reason |
//! | `preedit <text>` / `commit <text>` | Simulate input method pre-edit / commit |
//! | `resize <w> <h>` | Resize the window (logical pixels) |
//! | `find <text>` / `find-regex <pattern>` | Search with the find panel (it opens on the focused pane when closed) |
//! | `find-close` | Close the find panel as Escape does |
//! | `find-panel <what> open\|clear\|see-through\|closed [focused\|unfocused]` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the find panel is closed, or open at the top right corner of the pane that it searches with the margin, inside the pane, and opaque with the selected match (if any) clear of it (`open`), opaque with a selected match clear of it (`clear`) or translucent with the selected match under it (`see-through`); with `focused` the searched pane has the focus, with `unfocused` not |
//! | `find-field <what> selected\|unselected <text>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the find panel is open, its field shows `text` with all of it selected (`selected`) or nothing selected (`unselected`), and its pane has a search when `text` is not empty |
//! | `in-quick <step>` | Run `step` on the quick terminal (hotkey window) in place of the first window |
//! | `exec <shell command>` | Run a command (`sh -c`) and wait; output goes to stderr |
//! | `stats <path>` | Write frame statistics since the last `stats` to `path` (bench) |
//! | `prefs <page>` / `prefs scheme:<name>` / `prefs profile:<name>` / `prefs search:<text>` / `prefs pages` | Show a page (`appearance`, `color-schemes`...), a scheme, a profile, search results or the narrow layout's page list in the open preferences window |
//! | `prefs-row <title>` | Activate the row titled `title` (or button labelled `title`) on the shown preferences page |
//! | `prefs-click <title> > <button>` | Click the button labelled `button` (or with that tooltip) in the row titled `title` |
//! | `prefs-text <title> = <text>` | Put `text` in the entry row titled `title` and apply it, or `text` as the value of the spin row titled `title` |
//! | `prefs-focus <title>` | Focus the row titled `title` on the shown preferences page, which scrolls it into view |
//! | `prefs-in-view <what> <title>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the row titled `title` is mapped and in the visible part of its scrolled window. With the focus in the row it measures the focus widget (an expander row's header); a widget taller than the view needs only its top part in view |
//! | `prefs-subtitle <what> <title>: <text>` | Print `<stem>-check <what>: ok\|FAIL`: ok when the subtitle of the row (action or expander row) titled `title` has `text` within 15 s (an empty `text`: when the subtitle is empty) |
//! | `shortcut-revert <id>` / `shortcut-conflicts <id>` / `shortcut-remove <id>` / `shortcut-add <id>` / `shortcut-add-sequence <id>` / `shortcut-drop <id> <n>` | On the Keyboard Shortcuts page, the row of core action `id`: click its Revert button, open its GNOME conflict popover, click the popover's first "Remove from GNOME" button, click its Add button or its "Add a Key Sequence" button (a dialog records the shortcut), or click the cross of its shortcut or key sequence `n` (from 0) |
//! | `key-sequence <what> <shown> [tabs=<n>]` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the indicator of a waiting key sequence shows `shown` ("Ctrl+B …") or `hidden`, and the window has `n` tabs |
//! | `expect-quick <what> shown\|visible\|hidden` | Print `<stem>-check <what>: ok\|FAIL`: ok when the quick terminal is visible and focused (`shown`), visible, or hidden or not open, within 15 s |
//! | `quick-slide <what> none\|ready\|running` | Print `<stem>-check <what>: ok\|FAIL`: ok when pytty's own slide of the quick terminal is in this state now (`quick::slide_state`): `none` shows and hides it at once |
//! | `quick-size <what> <w>x<h>` | Print `<stem>-check <what>: ok\|FAIL`: ok when the quick terminal has this size (logical pixels) within 5 s |
//! | `prefs-color <#rrggbb> <title>` | Pick a colour with the colour button of row `title` |
//! | `prefs-select <n> <title>` | Select entry `n` (from 0) of the drop-down row titled `title`, as a click does |
//! | `prefs-shows <what> <title> = <text>` / `... != <text>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the row titled `title` shows `text` (or does not; a row that is not shown shows nothing): the text of a mapped label, an icon name or a tooltip in it, or `.class` for a style class of the row |
//! | `prefs-choose <title>=<item>` | Select the item labelled `item` in the combo row titled `title`, or in the drop-down of that row (the unit of Height and Width) |
//! | `prefs-combo <what> <title>=<items>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the items of the combo row `title` are `items`, separated by `\|`, with the selected one in brackets (`[System Default]\|Vim`) |
//! | `prefs-resize <w> <h>` | Resize the open preferences window (logical pixels) |
//! | `prefs-value <what> <title> = <text>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the text field of the row titled `title` (a spin or entry row) shows `text` |
//! | `prefs-cut <what>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when no shown label of the open preferences window is cut short with "..." (a drop-down value that has no space) |
//! | `prefs-popover-shot <name>` | Save a PNG of the open popover in the preferences window as `<stem>-<name>.png` |
//! | `menu-items <what> <submenu> = <items>` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the submenu titled `submenu` of the main menu has the item labels `items` (as written in the menu model), separated by `\|`, with `-` between sections |
//! | `main-menu-items <what> = <items>` | The same check for the main menu itself |
//! | `main-menu <what> open\|closed` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the main menu is open (F10 opens it) or closed |
//! | `menu-bar <what> <state>[\|<state>...]` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the menu bar of this window is in one `state`: `hidden`, `overlay` (over the top row) or `row` (a row of its own), then the title of its open menu (`overlay File`), or the highlighted title of a menu that the compositor refused (`overlay (Edit)`) |
//! | `focus <what> pane\|pinned\|tab\|find\|menu-bar\|other\|none` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the keyboard focus of this window is in a terminal (or specifically a pinned or tab terminal, matching the core's focused pane), the find panel, the menu bar, elsewhere, or nowhere |
//! | `menu-bar-items <what> <menu>[ > <submenu>...] = <items>` | Print `<stem>-check <what>: ok\|FAIL`: ok when that menu of the menu bar has the item labels `items`, as `menu-items` writes them |
//! | `action-state <what> <action> = <state>` | Print `<stem>-check <what>: ok\|FAIL`: ok when the window action `action` (`menu-bar`, `dark-scheme`) has the state `state`, in GVariant text (`true`, `'PyTTY Dark'`) |
//! | `menu-activate [<submenu> > ]<item>` | Activate the item labelled `item` of the main menu, or of its submenu titled `submenu` |
//! | `menu-open [<submenu>]` / `menu-close` | Open the main menu, or show its submenu titled `submenu` as a popover at the menu button (a screenshot of the output shows it); close it |
//! | `prefs-close` | Close the open preferences window; the next `do preferences` builds a new one |
//! | `prefs-search <what> open\|closed` | Print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the preferences window is open and its search is open with the focus in the search entry (`open`), or closed (`closed`) |
//! | `prefs-results <what> <query>` / `... <query> = <rows>` | Search the open preferences window for `query` and print `<PYTTY_SCREENSHOT stem>-check <what>: ok\|FAIL`: ok when the first results are the options of the core search for `query` (`Config::search_options`) in its order, and with `=` when all results are `rows`, separated by `\|` (an option by its key, another row by its title; nothing after `=`: no results) |
//! | `shot <name>` | Save `<PYTTY_SCREENSHOT stem>-<name>.png`, and the open preferences window as `<stem>-<name>-preferences.png` |
//! | `keep-programs` | Anywhere in the script: quitting leaves the programs running in the pty daemon as for a user (`[restore] processes`). Without it a scripted run ends them when it quits |
//! | `restarted` | The steps after this line run in the launch after Relaunch to Update (the same process after an `execv`, or the new Flatpak instance), the steps before it in the first launch. Each part has its own `keep-programs`. The checks of the second part print `<stem>-restarted-check` |
//! | `check-update` | Look for a newer installed build now, without the wait of 10 s (`Workspace::check_installed_build`) |
//! | `notice <what> hidden\|<text>` / `reminder <what> hidden\|<text>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the notice of a newer build (or the reminder to log out) of this window is hidden, or shows and its text contains `text`. The second line of the notice follows the first after ` \| ` |
//! | `notice-buttons <what> <labels>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the shown buttons of the notice and the reminder of this window have the labels `labels`, separated by `\|` (`none`: no button) |
//! | `notice-decline` | Turn on the check box "Do not show again for this version" of the notice of this window |
//! | `notice-click <label>` | Click the button labelled `label` of the notice (`Dismiss Reminder`: "Dismiss" of the reminder). For "Relaunch to Update" it saves `<stem>.before-relaunch.png` first |
//! | `sidebar <what> hidden` / `sidebar <what> <rows>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the sidebar of this window is hidden, or shows the rows `rows` (`<number> <name>`, then ` (<state id>)` when a space has a state symbol: `(blocked)`, `(idle)`), separated by `\|`, with the row of the space on screen in brackets (`[1 pytty]\|2 logs`) |
//! | `machines <what> hidden\|<rows>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the machines list of the sidebar of this window is hidden, or shows the rows `rows` (`<name>`, then ` offline` or ` ...` for the connection and ` (<state id>)`), separated by `\|`, with the machine on screen in brackets (`[x]\|main offline`) |
//! | `machine-click <n>` | Click row `n` (from 1) of the machines list of the sidebar of this window |
//! | `sidebar-width <what> <px> [<core>]` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the lists of the sidebar of this window show `px` logical pixels wide and the core has the width `core` (default: `px`) for the window (`Workspace::sidebar_width`) |
//! | `sidebar-drag <dx>` | Drag the grip at the edge of the sidebar of this window by `dx` pixels with the X pointer (xdotool, X11 only), in four moves |
//! | `sidebar-look <what> <family> <size>px <#rrggbb>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when Pango draws the text of the sidebar of this window in the font family `family` (the font that it finds, not the font that the CSS asks for) at `size` logical pixels (one decimal), and the sidebar has the background colour `#rrggbb` below its lists |
//! | `sidebar-grip <what>` | Print `<stem>-check <what>: ok\|FAIL`: ok when the grip at the edge of the sidebar shows, has the `col-resize` pointer and takes no keyboard focus |
//! | `sidebar-divider <what> <state>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the sidebar of this window shows `spaces <a>/<n> agents <b>/<m> divider=<y> core=<share>`: `a` of the `n` space rows and `b` of the `m` rows of the agents list show complete in their scrolled windows, the divider is `y` logical pixels below the top of the lists, and the core has the share `share` (`none`: five rows below the last space row) for the window (`Workspace::sidebar_split`) |
//! | `sidebar-divider-drag <dy>` | Drag the divider between the two lists of the sidebar of this window by `dy` pixels with the X pointer (xdotool, X11 only), in four moves |
//! | `sidebar-divider-double-click` | Double-click the divider between the two lists of the sidebar of this window with the X pointer (xdotool, X11 only) |
//! | `sidebar-divider-grip <what>` | Print `<stem>-check <what>: ok\|FAIL`: ok when the grip over the divider between the lists shows, has the `row-resize` pointer and takes no keyboard focus |
//! | `sidebar-sort <what> hidden\|<text>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the sidebar of this window is hidden, or its sort label (at the right of the `agents` heading) shows `text` (`grouped`, `priority`) |
//! | `sidebar-sort-click` | Click the sort label of the sidebar of this window with the X pointer (xdotool, X11 only) |
//! | `sidebar-button <what> none\|<state>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the top row of this window has no Show Spaces button (`none`, the hotkey window), or the button shows `pressed\|released <tooltip>` (`released Show Spaces`) |
//! | `sidebar-button-click` | Click the Show Spaces button of the top row of this window with the X pointer (xdotool, X11 only) |
//! | `sidebar-in-view <what> space\|agent <n>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when row `n` (from 1) of the spaces list or of the agents list shows complete in the scrolled window of its list |
//! | `agents <what> hidden\|none\|<rows>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the agents list of the sidebar of this window is hidden, has no rows (`none`), or shows the rows `rows` (`<first line> / <name>`, or `<first line> / <title> / <name>` when the row has a title line, then ` (<state id>)`, or ` (<state id>, bold)` when the first line is bold; a heading row as `# <title>`), separated by `\|` |
//! | `navigation <what> none\|space <n>: <text>\|agent <n>: <text>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the sidebar draws no selection of navigation mode (`none`), or draws it on row `n` (from 1) of the spaces list or of the agents list, and `text` is the last text that the screen reader got for the selection |
//! | `agent-label <what> <n> <label>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when row `n` (from 1) of the agents list of this window has the accessible label `label` |
//! | `view-mark` / `view-same <what>` | Remember the pane view of the focused pane of this window; then print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when that pane still has the same `TerminalWidget` (a pane that got a new view fails) |
//! | `agent-click <n>` | Click row `n` (from 1) of the agents list of the sidebar of this window |
//! | `selected-tab-in-view <what>` | Print `<stem>-check <what>: ok\|FAIL`: ok when the selected tab shows complete in the tab bar one second later |
//! | `tab-indicators <what> <icons>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the tabs of the space on screen have the indicator icons `icons`, in tab order, separated by `\|`, with `-` for a tab without one |
//! | `bells <what> <n>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the bell rang the sound `n` times since the start |
//! | `toplevel <what> <title>` | Print `<stem>-check <what>: ok\|FAIL` (with the titles of all windows): ok within 15 s when a window of the app has the title `title`; then close that window (the Save Download dialog) |
//! | `overview <what> open\|closed` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the tab overview of this window is open or closed and shows the tabs of the space on screen; else it shows ` (other view)` after the state |
//! | `space-click <n>` / `space-menu <n> [<item>]` | Click the row of space `n` (from 1) of the sidebar of this window, or open its context menu (Rename Space…, Move Up, Move Down, Close Space); with `item`, run the item with this label as a click on it does |
//! | `space-menu-items <what> <n> = <items>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the context menu of the row of space `n` (from 1) has the item labels `items`, separated by `\|`, with a dimmed item in brackets (`(Move Up)`) |
//! | `tab-click <n> <button>` | Click tab `n` (from 1, as the tab bar shows them) with the mouse button `button` (3: right) through `docker/mouse-click.sh` (COMPOSITOR=x11) |
//! | `row-click space\|machine\|agent <n> <button>` | Click row `n` (from 1) of a list of the sidebar with the X pointer (xdotool; `button` 3 is a right click) |
//! | `agent-menu <n> [<item>]` | Open the context menu of row `n` (from 1) of the agents list; with `item`, run the item of its submenus with this label as a click on it does |
//! | `agent-menu-items <what> <n> = <items>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the context menu of row `n` (from 1) of the agents list has the submenus `items`, separated by `\|`, each as `<label>: <item>, <item>` with a dimmed item in brackets, or `none` for a row with no menu |
//! | `tab-menu <n> [<item>]` | Fill the tab context menu for tab `n` (from 1) of the space on screen, as a right click does; with `item`, run the item of its submenu "Move to Space" with this label (`split right\|below <n>`: item `n` of "Move to Split") |
//! | `favorite` | Run "Favorite" of the tab context menu for the selected tab |
//! | `tab-menu-items <what> = <items>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the submenu "Move to Space" of the tab context menu, as it was filled last, has the item labels `items`, as `space-menu-items` writes them |
//! | `drag <what> tab\|space\|agent <n> space\|machine <m>` | Drag tab `n` (from 1) of the tab bar or row `n` of the spaces or agents list with the mouse onto the row of machine `m` or space `m` (`0`: the heading of the agents list) through `docker/mouse-drag.sh` (COMPOSITOR=x11), and print `<stem>-check <what>-window: ok\|FAIL`: ok when the window kept its place (the press did not drag the window) |
//! | `drag-from-newest <what> tab <n> space\|tab <m>` | Put the newest window over this one, click its selected tab, drag its tab `n` with the mouse onto the row of space `m` or tab `m` of this window (`docker/mouse-drag-windows.sh`, COMPOSITOR=x11), and print `<stem>-check <what>-window: ok\|FAIL`: ok when the newest window kept its place or closed |
//! | `row-accepts <what> tab <n> space <m> = yes\|no` | Whether the row of space `m` takes a drop of tab `n` (from 1) of the space on screen: the core can move the tab there. The row highlights during a drag only then |
//! | `in-newest <step>` | Run `step` on the newest terminal window that the core made, in place of the first window |
//! | `views <what> <tabs>` | Print `<stem>-check <what>: ok\|FAIL`: ok within 15 s when the tab views of this window show `tabs`: the number of tabs of each space, separated by `\|`, then `tabs, same as the core` (each view has the tabs of its space in the order of the core) or `tabs, not as the core` |
//! | `space-menu-shot <name>` | Save the open context menu of the sidebar as `<stem>-<name>.png` (X11 with no compositor does not draw a popup that is fully inside the window) |
//! | `new-space-button` | Click the New Space button of the top row of this window |
//! | `switch-time <what> <action> <back> <times>` | Perform core action `action`, then `back`, `times` times each, as a shortcut does (`select_space:2 select_space:1`, `next_tab previous_tab`), and print `<stem>-switch-time <what>: ...`: for each action the time until the window shows the result (`sync_ms`), the time until each shown pane has drawn (`drawn_ms`), and the number of times GTK drew a pane with no frame of its terminal (`blank`) |
//! | `check-no-text <what> <text>` | Print `<stem>-check <what>: ok\|FAIL`: ok when the focused pane does not show `text` now |
//!
//! With `PYTTY_SCREENSHOT=<png>` the app saves a final screenshot there and quits.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};
use pytty_core::frame_types::{RowTimestamp, TIMESTAMP_COLUMNS};
use pytty_core::update::UpdateNotice;
use pytty_core::{ClipboardTarget, MouseAction, MouseButton, PaneId};

use super::app::{PyTTYApplication, with_ws};
use super::pane;
use super::terminal::TerminalWidget;
use super::window::PyTTYWindow;
use super::{insert_path, preferences, quick};

const EXPECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A new size takes a round trip to the compositor.
const QUICK_SIZE_TIMEOUT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(16);
/// Consecutive quiet polls (no pending frame or event) before a screenshot.
const SETTLE_POLLS: u32 = 6;
/// The longest wait for them: GNOME sends no frame callbacks to a window that another window
/// covers, so a pane there keeps its frame pending.
const SETTLE_MAX: Duration = Duration::from_secs(5);
/// Longer than `GtkSearchEntry:search-delay`.
const SEARCH_DELAY: Duration = Duration::from_millis(250);
/// A longer gap between two frames of a pane means its output paused: not a frame interval.
const MAX_FRAME_INTERVAL: Duration = Duration::from_millis(250);

thread_local! {
    /// Times GTK drew a pane with no frame of its terminal (`switch-time`).
    static BLANKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Times a bell rang the sound (`bells`).
    static BELLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The pane view of `view-mark`, for `view-same`.
    static MARKED_VIEW: RefCell<Option<(PaneId, TerminalWidget)>> = const { RefCell::new(None) };
    /// The popover of `menu-open`, until `menu-close`.
    static MENU_POPOVER: RefCell<Option<gtk::PopoverMenu>> = const { RefCell::new(None) };
    /// Rendered frames (pane, start, UI-thread time) while a script runs, for `stats`.
    static FRAMES: RefCell<Option<Vec<(PaneId, Instant, Duration)>>> = const { RefCell::new(None) };
}

/// Records a rendered frame of `pane` that started at `start` (only while a script runs).
pub fn record_frame(pane: PaneId, start: Instant) {
    FRAMES.with_borrow_mut(|frames| {
        if let Some(frames) = frames {
            frames.push((pane, start, start.elapsed()));
        }
    });
}

/// A bell rang the sound.
pub fn record_bell() {
    BELLS.set(BELLS.get() + 1);
}

/// GTK drew a pane that has no frame of its terminal yet: it shows only the background.
pub fn record_blank() {
    BLANKS.set(BLANKS.get() + 1);
}

pub fn install(app: &PyTTYApplication, win: &PyTTYWindow) {
    let script = std::env::var("PYTTY_DEBUG_SCRIPT").unwrap_or_default();
    let script = script_part(&script, super::relaunch::restarted());
    let screenshot = std::env::var_os("PYTTY_SCREENSHOT").map(PathBuf::from);
    if script.trim().is_empty() && screenshot.is_none() {
        return;
    }
    // Only the first window runs the script.
    if app.windows().len() > 1 {
        return;
    }
    FRAMES.with_borrow_mut(|frames| *frames = Some(Vec::new()));
    let handler = std::rc::Rc::new(std::cell::Cell::new(None));
    let id = win.connect_map(glib::clone!(
        #[weak]
        app,
        #[strong]
        handler,
        move |win| {
            if let Some(id) = handler.take() {
                win.disconnect(id);
            }
            let (win, script, screenshot) = (win.clone(), script.clone(), screenshot.clone());
            glib::spawn_future_local(async move {
                // A scripted run leaves no programs behind in the pty daemon unless it
                // says so.
                if !script.lines().any(|line| line.trim() == "keep-programs") {
                    with_ws(|ws| ws.end_programs_on_quit());
                }
                run(&win, &script, screenshot.as_deref()).await;
                if let Some(path) = screenshot {
                    shot(&win, &path).await;
                    app.quit();
                }
            });
        }
    ));
    handler.set(Some(id));
}

/// The part of `script` for this launch: the steps before the line `restarted`, or after a
/// relaunch the steps after it (nothing when the script has no such line).
fn script_part(script: &str, restarted: bool) -> String {
    let mut parts = script.splitn(2, "\nrestarted\n");
    let (first, second) = (parts.next().unwrap_or_default(), parts.next());
    match restarted {
        false => first.to_owned(),
        true => second.unwrap_or_default().to_owned(),
    }
}

async fn run(win: &PyTTYWindow, script: &str, screenshot: Option<&std::path::Path>) {
    for line in script
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (step, arg) = line.split_once(' ').unwrap_or((line, ""));
        settle(win).await;
        let Some(app) = PyTTYApplication::get() else {
            return;
        };
        let quick = match step {
            "in-quick" if app.quick_window().is_none() => {
                eprintln!("PYTTY_DEBUG_SCRIPT: {line:?}: no quick terminal");
                continue;
            }
            "in-quick" => app.quick_window(),
            "in-newest" => newest_window(&app),
            _ => None,
        };
        let (win, (step, arg)) = match &quick {
            Some(quick) => (quick, arg.split_once(' ').unwrap_or((arg, ""))),
            None => (win, (step, arg)),
        };
        match step {
            "do" => app.perform(arg, win.focused_pane()),
            "gaction" => {
                let target: &gtk::Widget = win.upcast_ref();
                match arg.strip_prefix("app.") {
                    Some(name) => app.activate_action(name, None),
                    None => {
                        let _ = target.activate_action(arg, None);
                    }
                }
            }
            "type" => {
                if let Some(pane) = win.focused_pane() {
                    with_ws(|ws| ws.session(pane).map(|s| s.write(unescape(arg).as_bytes())));
                }
            }
            "type-all" => {
                for pane in app
                    .pytty_windows()
                    .iter()
                    .filter_map(PyTTYWindow::focused_pane)
                {
                    with_ws(|ws| ws.session(pane).map(|s| s.write(unescape(arg).as_bytes())));
                }
            }
            "check-text-all" => {
                let (what, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let start = Instant::now();
                let shows = || {
                    let windows = app.pytty_windows();
                    let all = windows.iter().all(|w| {
                        w.focused_terminal()
                            .is_some_and(|t| t.screen_text().contains(text))
                    });
                    (all && !windows.is_empty(), windows.len())
                };
                while !shows().0 && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let (ok, windows) = shows();
                check(screenshot, what, ok, &format!("windows={windows}: {text}"));
            }
            "config-problem" => {
                let (what, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let start = Instant::now();
                let shows = || app.diagnostics().iter().any(|p| p.contains(text));
                while !shows() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shows(), &app.diagnostics().join("|"));
            }
            "banner" => {
                let (what, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let start = Instant::now();
                let ok = || match win.banner_text() {
                    None => text == "hidden",
                    Some(shown) => text != "hidden" && shown.contains(text),
                };
                while !ok() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let shown = win.banner_text().unwrap_or_else(|| "hidden".into());
                check(screenshot, what, ok(), &shown);
            }
            "banner-buttons" => {
                let (what, labels) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || {
                    let buttons = win.banner().map(|b| b.buttons()).unwrap_or_default();
                    if buttons.is_empty() {
                        "none".to_owned()
                    } else {
                        buttons.join("|")
                    }
                };
                let start = Instant::now();
                while shown() != labels && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == labels, &shown());
            }
            "banner-click" => {
                if !win.banner().is_some_and(|b| b.click(arg)) {
                    eprintln!("PYTTY_DEBUG_SCRIPT: banner-click {arg:?}: no such button");
                }
            }
            "check-update" => with_ws(|ws| ws.check_installed_build()),
            "notice" | "reminder" => {
                let (what, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || {
                    let rows = win.notice_rows()?;
                    match step {
                        "notice" => rows.notice_text(),
                        _ => rows.reminder_text(),
                    }
                };
                let ok = || match shown() {
                    None => text == "hidden",
                    Some(shown) => text != "hidden" && shown.contains(text),
                };
                let start = Instant::now();
                while !ok() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, ok(), &shown().unwrap_or("hidden".into()));
            }
            "notice-buttons" => {
                let (what, labels) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || {
                    let buttons = win.notice_rows().map(|r| r.buttons()).unwrap_or_default();
                    match buttons.is_empty() {
                        true => "none".to_owned(),
                        false => buttons.join("|"),
                    }
                };
                let start = Instant::now();
                while shown() != labels && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == labels, &shown());
            }
            "notice-decline" => {
                if let Some(rows) = win.notice_rows() {
                    rows.set_decline(true);
                }
            }
            "notice-click" => {
                if arg == UpdateNotice::RELAUNCH
                    && let Some(path) = screenshot
                {
                    shot(win, &path.with_extension("before-relaunch.png")).await;
                }
                if !win.notice_rows().is_some_and(|r| r.click(arg)) {
                    eprintln!("PYTTY_DEBUG_SCRIPT: notice-click {arg:?}: no such button");
                }
            }
            "problems" => {
                let (what, texts) = arg.split_once(' ').unwrap_or((arg, ""));
                let wanted: Vec<&str> = match texts {
                    "none" => Vec::new(),
                    texts => texts.split('|').collect(),
                };
                let shown = || preferences::debug_problems().unwrap_or_default();
                let ok = || {
                    let shown = shown();
                    shown.len() == wanted.len()
                        && shown
                            .iter()
                            .zip(&wanted)
                            .all(|(row, text)| row.contains(text))
                };
                let start = Instant::now();
                while !ok() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, ok(), &shown().join("|"));
            }
            "problems-page" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = preferences::debug_problems_shown();
                let detail = format!("{shown:?}");
                check(screenshot, what, shown == Some(want == "shown"), &detail);
            }
            "expect" => {
                let start = Instant::now();
                while !win
                    .focused_terminal()
                    .is_some_and(|t| t.screen_text().contains(arg))
                {
                    if start.elapsed() > EXPECT_TIMEOUT {
                        eprintln!("PYTTY_DEBUG_SCRIPT: timed out waiting for {arg:?}");
                        break;
                    }
                    glib::timeout_future(POLL).await;
                }
            }
            "expect-windows" => {
                let want: usize = arg.trim().parse().unwrap_or(1);
                let start = Instant::now();
                loop {
                    let windows = app.pytty_windows();
                    let drawn = windows
                        .iter()
                        .flat_map(PyTTYWindow::terminals)
                        .all(|t| !t.is_mapped() || t.has_texture());
                    if windows.len() >= want && drawn {
                        break;
                    }
                    if start.elapsed() > EXPECT_TIMEOUT {
                        eprintln!("PYTTY_DEBUG_SCRIPT: timed out waiting for {want} drawn windows");
                        break;
                    }
                    glib::timeout_future(POLL).await;
                }
            }
            // The signal of a restart to the GNOME Shell extension (window-place-desk).
            "extension-restarting" => super::gnome_extension::restarting(),
            "close-window" => {
                if let Some(path) = screenshot {
                    shot(win, path).await;
                }
                win.close();
            }
            "close-all" => {
                if let Some(path) = screenshot {
                    shot(win, path).await;
                }
                for window in app.pytty_windows() {
                    window.close();
                }
            }
            "sigterm" => {
                if let Some(path) = screenshot {
                    shot(win, path).await;
                }
                // SAFETY: a signal to this process; the app handles it in the main loop.
                unsafe { libc::kill(std::process::id() as libc::pid_t, libc::SIGTERM) };
            }
            "window-state" => match arg {
                "maximize" => win.maximize(),
                "unmaximize" => win.unmaximize(),
                "fullscreen" => win.fullscreen(),
                "unfullscreen" => win.unfullscreen(),
                _ => eprintln!("PYTTY_DEBUG_SCRIPT: window-state {arg:?}"),
            },
            "check-size" => {
                let (what, expected) = arg.split_once(' ').unwrap_or((arg, ""));
                let actual = || {
                    let (width, height) = win.default_size();
                    format!("{width}x{height} {}", window_state(win))
                };
                let start = Instant::now();
                while actual() != expected && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, actual() == expected, &actual());
            }
            "check-grid" => {
                let (what, expected) = arg.split_once(' ').unwrap_or((arg, ""));
                let actual = || {
                    app.pytty_windows()
                        .into_iter()
                        .max_by_key(|w| w.id().map(|id| id.get()))
                        .and_then(|newest| newest.focused_pane())
                        .and_then(|pane| with_ws(|ws| ws.session(pane).map(|s| s.size())))
                        .map_or_else(String::new, |g| format!("{}x{}", g.cols, g.rows))
                };
                let start = Instant::now();
                while actual() != expected && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, actual() == expected, &actual());
            }
            "top-bars" => {
                let (what, expected) = arg.split_once(' ').unwrap_or((arg, ""));
                let ok = || match expected.strip_prefix('>') {
                    Some(min) => min.parse().is_ok_and(|min: i32| top_bars_height(win) > min),
                    None => top_bars_height(win).to_string() == expected,
                };
                let start = Instant::now();
                while !ok() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, ok(), &top_bars_height(win).to_string());
            }
            // `key-sequence <what> <shown>`: the indicator of a waiting key sequence shows
            // `<shown>` ("Ctrl+B …"), or `hidden`; and `tabs=<n>` after it checks the tabs.
            "key-sequence" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (want, tabs) = match rest.rsplit_once(" tabs=") {
                    Some((want, tabs)) => (want, tabs.parse::<u32>().ok()),
                    None => (rest, None),
                };
                let state = || {
                    let shown = win
                        .debug_key_sequence()
                        .unwrap_or_else(|| "hidden".to_owned());
                    let count = win.tab_view().n_pages() as u32;
                    (
                        shown == want && tabs.is_none_or(|t| t == count),
                        format!("{shown} tabs={count}"),
                    )
                };
                let start = Instant::now();
                while !state().0 && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let (ok, detail) = state();
                check(screenshot, what, ok, &detail);
            }
            "sidebar" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || match win.sidebar().debug_rows() {
                    None => "hidden".to_owned(),
                    Some((rows, selected)) => rows
                        .iter()
                        .enumerate()
                        .map(|(i, row)| match Some(i) == selected {
                            true => format!("[{row}]"),
                            false => row.clone(),
                        })
                        .collect::<Vec<_>>()
                        .join("|"),
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            // `machines <name> <rows>`: the machines list of the sidebar shows these rows.
            "machines" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || {
                    let rows = win.sidebar().debug_machines();
                    rows.unwrap_or_else(|| "hidden".to_owned())
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "machine-click" => {
                let number = arg.trim().parse().unwrap_or(0);
                if !win.sidebar().debug_machine_activate(number) {
                    eprintln!("PYTTY_DEBUG_SCRIPT: {step} {arg:?}: no such row");
                }
            }
            // `sidebar-width <name> <px>`: the lists of the sidebar show this wide, and the
            // core has this width for the window.
            "sidebar-width" => {
                let mut words = arg.split_whitespace();
                let (what, px) = (words.next().unwrap_or_default(), words.next().unwrap_or(""));
                let want = format!("{px} core={}", words.next().unwrap_or(px));
                let shown = || {
                    let width = win.sidebar().debug_width();
                    let core = win.id().map(|w| with_ws(|ws| ws.sidebar_width(w)));
                    let width = width.map_or_else(|| "hidden".to_owned(), |w| w.to_string());
                    format!("{width} core={}", core.unwrap_or_default())
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            // `sidebar-drag <dx>`: a drag of the grip at the edge of the sidebar of this
            // window by `dx` pixels, with the X pointer (xdotool) in four moves.
            "sidebar-drag" => match arg.trim().parse::<i32>() {
                Ok(dx) => drag_grip(win, win.sidebar().debug_grip(), dx, 0).await,
                Err(_) => eprintln!("PYTTY_DEBUG_SCRIPT: sidebar-drag <dx>: not a number"),
            },
            // `sidebar-divider-drag <dy>`: the same for the divider between the lists.
            "sidebar-divider-drag" => match arg.trim().parse::<i32>() {
                Ok(dy) => drag_grip(win, win.sidebar().debug_divider_grip(), 0, dy).await,
                Err(_) => eprintln!("PYTTY_DEBUG_SCRIPT: sidebar-divider-drag <dy>: not a number"),
            },
            "sidebar-divider-double-click" => {
                let grip = win.sidebar().debug_divider_grip();
                let point = grip
                    .is_mapped()
                    .then(|| win.debug_surface_point(grip.upcast_ref(), 0.5, 0.5))
                    .flatten();
                match (win.debug_x11(), point) {
                    (Some((xid, _)), Some((x, y))) => {
                        exec(&format!(
                            "xdotool windowraise {xid}; sleep 0.2; \
                             xdotool mousemove --window {xid} {} {}; sleep 0.2; \
                             xdotool click --repeat 2 --delay 100 1",
                            x.round(),
                            y.round(),
                        ))
                        .await
                    }
                    _ => eprintln!("PYTTY_DEBUG_SCRIPT: {step}: no grip on screen"),
                }
            }
            // `sidebar-grip <name>`: the grip shows the resize pointer and takes no keyboard
            // focus.
            "sidebar-grip" => check_grip(screenshot, arg, win.sidebar().debug_grip(), "col-resize"),
            "sidebar-divider-grip" => {
                let grip = win.sidebar().debug_divider_grip();
                check_grip(screenshot, arg, grip, "row-resize");
            }
            // `sidebar-divider <name> <state>`: the rows in view of the two lists, the place
            // of the divider, and the share of the core.
            "sidebar-divider" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || {
                    let state = win.sidebar().debug_divider();
                    let share = win.id().and_then(|w| with_ws(|ws| ws.sidebar_split(w)));
                    let share = share.map_or_else(|| "none".to_owned(), |s| s.to_string());
                    format!("{} core={share}", state.as_deref().unwrap_or("hidden"))
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "sidebar-sort" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || {
                    let sort = win.sidebar().debug_sort();
                    sort.unwrap_or_else(|| "hidden".to_owned())
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "sidebar-sort-click" => click(win, win.sidebar().debug_sort_label()).await,
            "sidebar-button" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let button = &win.top_row().sidebar_button;
                let shown = || match button.is_visible() {
                    false => "none".to_owned(),
                    true => {
                        let pressed = if button.is_active() {
                            "pressed"
                        } else {
                            "released"
                        };
                        let tooltip = button.tooltip_text().unwrap_or_default();
                        format!("{pressed} {tooltip}")
                    }
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "sidebar-button-click" => click(win, &win.top_row().sidebar_button).await,
            // `sidebar-in-view <name> space|agent <n>`: the row shows complete in its list.
            "sidebar-in-view" => {
                let words: Vec<&str> = arg.split_whitespace().collect();
                let (what, list, number) = match words.as_slice() {
                    [what, list, number] => (*what, *list, number.parse().unwrap_or(0)),
                    _ => (arg, "", 0),
                };
                let shows = || win.sidebar().debug_row_in_view(list == "agent", number);
                let start = Instant::now();
                while !shows() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let detail = win.sidebar().debug_divider().unwrap_or_default();
                check(screenshot, what, shows(), &detail);
            }
            // `sidebar-look <name> <family> <size>px <#rrggbb>`: the text of the sidebar has
            // the font family and the size, and its background the colour.
            "sidebar-look" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || match win.sidebar().debug_look() {
                    None => "hidden".to_owned(),
                    Some((family, size, background)) => {
                        format!("{family} {size:.1}px {background}")
                    }
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "navigation" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || win.sidebar().debug_navigation();
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "agents" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || match win.sidebar().debug_agent_rows() {
                    None => "hidden".to_owned(),
                    Some((rows, _)) if rows.is_empty() => "none".to_owned(),
                    Some((rows, selected)) => rows
                        .iter()
                        .enumerate()
                        .map(|(i, row)| match Some(i) == selected {
                            true => format!("[{row}]"),
                            false => row.clone(),
                        })
                        .collect::<Vec<_>>()
                        .join("|"),
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "agent-label" => {
                let mut parts = arg.splitn(3, ' ');
                let (what, number, want) = (
                    parts.next().unwrap_or_default(),
                    parts.next().and_then(|n| n.parse().ok()).unwrap_or(0),
                    parts.next().unwrap_or_default(),
                );
                let shown = || win.sidebar().debug_agent_label(number).unwrap_or_default();
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "view-mark" => {
                let marked = win
                    .focused_pane()
                    .and_then(|pane| Some((pane, app.terminal(pane)?)));
                MARKED_VIEW.set(marked);
            }
            "view-same" => {
                let what = arg.trim();
                let same = || {
                    MARKED_VIEW.with_borrow(|marked| {
                        marked
                            .as_ref()
                            .is_some_and(|(pane, view)| app.terminal(*pane).as_ref() == Some(view))
                    })
                };
                let start = Instant::now();
                while !same() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let pane = MARKED_VIEW.with_borrow(|m| m.as_ref().map(|(p, _)| *p));
                check(screenshot, what, same(), &format!("pane {pane:?}"));
                // The mark keeps the view alive: a later close of the pane must drop it.
                MARKED_VIEW.set(None);
            }
            "agent-click" => {
                let number = arg.trim().parse().unwrap_or(0);
                if !win.sidebar().debug_agent_activate(number) {
                    eprintln!("PYTTY_DEBUG_SCRIPT: {step} {arg:?}: no such row");
                }
            }
            // `selected-tab-in-view <name>`: also after the scroll of the bar had time to end.
            "selected-tab-in-view" => {
                glib::timeout_future(Duration::from_secs(1)).await;
                let (shows, detail) = win.debug_selected_tab_in_view();
                check(screenshot, arg, shows, &detail);
            }
            "tab-indicators" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || win.debug_tab_indicators().join("|");
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "bells" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || BELLS.get().to_string();
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "toplevel" => {
                let (what, title) = arg.split_once(' ').unwrap_or((arg, ""));
                let find = || {
                    let all = gtk::Window::list_toplevels();
                    let mut windows = all.iter().filter_map(|w| w.downcast_ref::<gtk::Window>());
                    windows
                        .find(|w| w.title().as_deref() == Some(title))
                        .cloned()
                };
                let start = Instant::now();
                while find().is_none() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let found = find();
                let titles: Vec<String> = gtk::Window::list_toplevels()
                    .iter()
                    .filter_map(|w| w.downcast_ref::<gtk::Window>()?.title())
                    .map(Into::into)
                    .collect();
                check(screenshot, what, found.is_some(), &titles.join("|"));
                if let Some(window) = found {
                    window.close();
                }
            }
            "overview" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let overview = win.debug_overview();
                let shown = || {
                    let state = if overview.is_open() { "open" } else { "closed" };
                    match overview.view() == Some(win.tab_view()) {
                        true => state.to_owned(),
                        false => format!("{state} (other view)"),
                    }
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "space-click" | "space-menu" | "agent-menu" => {
                let (number, item) = match arg.split_once(' ') {
                    Some((number, item)) => (number, Some(item)),
                    None => (arg, None),
                };
                let number = number.trim().parse().unwrap_or(0);
                let sidebar = win.sidebar();
                let done = match step {
                    "space-click" => sidebar.debug_activate(number),
                    "agent-menu" => sidebar.debug_agent_menu(number, item),
                    _ => sidebar.debug_menu(number, item),
                };
                if !done {
                    eprintln!("PYTTY_DEBUG_SCRIPT: {step} {arg:?}: no such row");
                }
            }
            "favorite" => {
                let _ = gtk::prelude::WidgetExt::activate_action(win, "win.tab-favorite", None);
            }
            "views" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let shown = || win.debug_views();
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "space-menu-items" | "agent-menu-items" | "tab-menu-items" => {
                let (head, want) = arg.split_once(" = ").unwrap_or((arg, ""));
                let (what, number) = head.split_once(' ').unwrap_or((head, ""));
                let number = number.trim().parse().unwrap_or(0);
                let shown = || match step {
                    "space-menu-items" => win.sidebar().debug_menu_items(number).join("|"),
                    "agent-menu-items" => win.sidebar().debug_agent_menu_items(number).join("|"),
                    _ => win.debug_move_to_space_items().join("|"),
                };
                let start = Instant::now();
                while shown() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shown() == want, &shown());
            }
            "row-accepts" => {
                let (head, want) = arg.split_once(" = ").unwrap_or((arg, ""));
                let words: Vec<&str> = head.split_whitespace().collect();
                let [what, "tab", tab, "space", row] = words.as_slice() else {
                    eprintln!(
                        "PYTTY_DEBUG_SCRIPT: {line:?}: row-accepts <what> tab <n> space <m> = yes|no"
                    );
                    continue;
                };
                let page = tab
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| win.pages().into_iter().nth(n.checked_sub(1)?));
                let accepts = page
                    .zip(row.parse().ok())
                    .map(|(page, row)| win.sidebar().debug_accepts(&page, row));
                let shown = match accepts {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "no such tab or row",
                };
                check(screenshot, what, shown == want, shown);
            }
            "tab-menu" => {
                let (number, item) = match arg.split_once(' ') {
                    Some((number, item)) => (number, Some(item)),
                    None => (arg, None),
                };
                let number = number.trim().parse().unwrap_or(0);
                if win.debug_tab_menu(number, item) {
                    app.pump();
                } else {
                    eprintln!("PYTTY_DEBUG_SCRIPT: {step} {arg:?}: no such tab or item");
                }
            }
            "tab-click" | "row-click" | "drag" | "drag-from-newest" => {
                // The scripts take points in the content of the window, inside the frame of
                // 5 pixels that GTK draws around it (X11 without a compositor).
                const FRAME: f64 = 5.0;
                let words: Vec<&str> = arg.split_whitespace().collect();
                let newest = newest_window(&app);
                let widget = |win: &PyTTYWindow, kind: &str, number: &str| {
                    let number = number.parse().unwrap_or(usize::MAX);
                    let widget = match kind {
                        "tab" => win.debug_tab_widget(number),
                        "space" => win.sidebar().debug_row(number),
                        // The lower part of a pane on screen, in the order of the pane ids.
                        "pane-below" => {
                            let mut terminals = win.terminals();
                            terminals.retain(|t| t.is_mapped());
                            terminals.sort_by_key(super::terminal::TerminalWidget::pane);
                            let terminal = terminals.get(number.wrapping_sub(1))?;
                            let (x, y) =
                                win.debug_surface_point(terminal.upcast_ref(), 0.5, 0.9)?;
                            return Some(format!(
                                "{} {}",
                                (x - FRAME).round(),
                                (y - FRAME).round()
                            ));
                        }
                        "machine" => win.sidebar().debug_list_row(true, number),
                        "agent" => win.sidebar().debug_list_row(false, number),
                        _ => None,
                    }?;
                    let (x, y) = win.debug_surface_point(&widget, 0.5, 0.5)?;
                    Some(format!("{} {}", (x - FRAME).round(), (y - FRAME).round()))
                };
                // The check of the place of the window: `<what>-window`.
                let check = |what: &str| format!("{}-check {what}-window", stem(screenshot));
                let command = match (step, words.as_slice()) {
                    ("tab-click", [number, button]) => widget(win, "tab", number)
                        .map(|at| format!("/src/docker/mouse-click.sh {at} {button}")),
                    ("row-click", [kind @ ("space" | "machine" | "agent"), number, button]) => {
                        widget(win, kind, number)
                            .map(|at| format!("/src/docker/mouse-click.sh {at} {button}"))
                    }
                    ("drag", [what, kind, number, to_kind, to_number]) => {
                        let from = widget(win, kind, number);
                        from.zip(widget(win, to_kind, to_number)).map(|(from, to)| {
                            let check = format!("{} {what}-window", stem(screenshot));
                            // A screenshot before the release shows the row that highlights.
                            let shot = screenshot.map(|base| {
                                let name = format!("{}-drag-{what}.png", stem(screenshot));
                                format!("SHOT='{}' ", base.with_file_name(name).display())
                            });
                            let shot = shot.unwrap_or_default();
                            let script = "/src/docker/mouse-drag.sh";
                            format!("{shot}{script} --check {check} stays {from} {to} 0.5")
                        })
                    }
                    (
                        "drag-from-newest",
                        [what, "tab", number, to_kind @ ("space" | "tab"), to],
                    ) => (|| {
                        let newest = newest.as_ref()?;
                        let (from_xid, selected) = newest.debug_x11()?;
                        let (to_xid, _) = win.debug_x11()?;
                        let click = widget(newest, "tab", &selected.to_string())?;
                        let from = widget(newest, "tab", number)?;
                        let to = widget(win, to_kind, to)?;
                        let check = check(what);
                        let ids = format!("{from_xid} {to_xid}");
                        let script = "/src/docker/mouse-drag-windows.sh";
                        Some(format!("{script} '{check}' {ids} {click} {from} {to}"))
                    })(),
                    _ => None,
                };
                match command {
                    Some(command) => exec(&command).await,
                    None => eprintln!("PYTTY_DEBUG_SCRIPT: {step} {arg:?}: no such tab or row"),
                }
            }
            // X11 with no compositor (Xvfb, openbox) does not draw a popup that is fully inside the
            // window: this draws the open context menu of the sidebar by itself.
            "space-menu-shot" => {
                settle(win).await;
                let Some(base) = screenshot else { continue };
                let path = base.with_file_name(format!("{}-{arg}.png", stem(screenshot)));
                let saved = win.sidebar().debug_open_menu().map(|menu| {
                    let paintable = gtk::WidgetPaintable::new(Some(&menu));
                    let snapshot = gtk::Snapshot::new();
                    let (width, height) = (f64::from(menu.width()), f64::from(menu.height()));
                    paintable.snapshot(&snapshot, width, height);
                    let node = snapshot.to_node().ok_or("empty snapshot")?;
                    let renderer = menu.renderer().ok_or("menu has no renderer")?;
                    let texture = renderer.render_texture(&node, None);
                    texture.save_to_png(&path).map_err(|e| e.to_string())
                });
                match saved {
                    Some(Ok(())) => {}
                    Some(Err(err)) => eprintln!("PYTTY_DEBUG_SCRIPT: {step}: {err}"),
                    None => eprintln!("PYTTY_DEBUG_SCRIPT: {step}: the menu is not open"),
                }
            }
            "new-space-button" => win.top_row().new_space.emit_clicked(),
            "switch-time" => switch_time(win, screenshot, arg).await,
            "selected-tab" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let ok = || selected_tab(win).0 == (want == "in-view");
                let start = Instant::now();
                while !ok() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, ok(), &selected_tab(win).1);
            }
            "gtk-setting" => {
                let (name, value) = arg.split_once(' ').unwrap_or((arg, ""));
                if let Some(settings) = gtk::Settings::default() {
                    match value.parse::<i32>() {
                        Ok(number) => settings.set_property(name, number),
                        Err(_) => settings.set_property(name, value),
                    }
                }
            }
            "check-window" => {
                let (what, expected) = arg.split_once(' ').unwrap_or((arg, ""));
                let windows = app.pytty_windows();
                let tabs: i32 = windows.iter().map(|w| w.tab_view().n_pages()).sum();
                let panes: usize = windows.iter().map(|w| w.terminals().len()).sum();
                let actual = format!(
                    "windows={} tabs={tabs} panes={panes} size={}x{}",
                    windows.len(),
                    win.width(),
                    win.height()
                );
                check(screenshot, what, actual == expected, &actual);
            }
            "check-no-text" => {
                let (what, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let shows = win
                    .focused_terminal()
                    .is_some_and(|t| t.screen_text().contains(text));
                check(screenshot, what, !shows, text);
            }
            "check-text" => {
                let (what, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let start = Instant::now();
                let shows = || {
                    win.focused_terminal()
                        .is_some_and(|t| t.screen_text().contains(text))
                };
                while !shows() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, shows(), text);
            }
            "save-texture" => {
                if let Some(Err(err)) = win
                    .focused_terminal()
                    .map(|t| t.save_texture(std::path::Path::new(arg)))
                {
                    eprintln!("PYTTY_DEBUG_SCRIPT: save-texture: {err}");
                }
            }
            "timestamps" | "timestamps-quick" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, "on"));
                let on = want != "off";
                // (rows with a time, frame columns, pane columns) of the last frame.
                let state = || {
                    let t = if step == "timestamps-quick" {
                        app.quick_window()?.focused_terminal()?
                    } else {
                        win.focused_terminal()?
                    };
                    let (rows, cols) = {
                        let imp = gtk::subclass::prelude::ObjectSubclassIsExt::imp(&t);
                        let frame = imp.frame.borrow();
                        let rows = frame.timestamps.as_ref().map(|s| s.rows.clone());
                        (rows, frame.cols)
                    };
                    let pane = t.pane()?;
                    let pane_cols = with_ws(|ws| ws.session(pane).map(|s| s.pane_size().cols))?;
                    Some((rows, cols, pane_cols))
                };
                // Times on at least one row and their column beside the grid, or no times
                // and the grid as wide as the pane.
                let ok = |state: &Option<(Option<Vec<RowTimestamp>>, u16, u16)>| {
                    state.as_ref().is_some_and(|(rows, cols, pane_cols)| {
                        let timed = rows.as_ref().map_or(0, Vec::len);
                        let column = if on { TIMESTAMP_COLUMNS } else { 0 };
                        (timed > 0) == on && cols + column == *pane_cols
                    })
                };
                let start = Instant::now();
                while !ok(&state()) && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let state = state();
                let detail = match &state {
                    Some((rows, cols, pane_cols)) => format!(
                        "{} rows with a time{}, grid {cols} of {pane_cols} columns",
                        rows.as_ref().map_or(0, Vec::len),
                        rows.as_ref()
                            .and_then(|rows| rows.first())
                            .map(|r| format!(", row {} at {}", r.row, r.text))
                            .unwrap_or_default()
                    ),
                    None => "no pane".into(),
                };
                check(screenshot, what, ok(&state), &detail);
            }
            "timestamp-marks" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, "on"));
                let on = want != "off";
                // (repeat marks on, rows that repeat the time of the row above).
                let marks = || {
                    let t = win.focused_terminal()?;
                    let imp = gtk::subclass::prelude::ObjectSubclassIsExt::imp(&t);
                    let frame = imp.frame.borrow();
                    let stamps = frame.timestamps.as_ref()?;
                    let repeats = stamps
                        .rows
                        .windows(2)
                        .filter(|pair| {
                            pair[0].row + 1 == pair[1].row && pair[0].text == pair[1].text
                        })
                        .count();
                    Some((stamps.repeat_mark, repeats))
                };
                // Marks on with rows to mark, or marks off.
                let ok = |marks: Option<(bool, usize)>| {
                    marks.is_some_and(|(mark, repeats)| mark == on && (!on || repeats > 0))
                };
                let start = Instant::now();
                while !ok(marks()) && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let detail = marks().map_or("no timestamps".into(), |(mark, repeats)| {
                    format!("repeat_mark={mark}, {repeats} rows repeat the time above")
                });
                check(screenshot, what, ok(marks()), &detail);
            }
            "windows" => {
                for w in app.pytty_windows() {
                    let (normal_width, normal_height) = w.default_size();
                    let size = |widget: Option<gtk::Widget>| {
                        widget.map_or_else(String::new, |w| format!("{}x{}", w.width(), w.height()))
                    };
                    eprintln!(
                        "window {:?}: visible={} mapped={} size={}x{} normal={normal_width}x{normal_height} {} classes={:?} content={} tabs={} terminal={}",
                        w.id(),
                        w.is_visible(),
                        w.is_mapped(),
                        w.width(),
                        w.height(),
                        window_state(&w),
                        w.css_classes(),
                        size(w.content()),
                        size(Some(w.tab_view().clone().upcast())),
                        size(w.focused_terminal().map(Cast::upcast)),
                    );
                }
                let monitors = gtk::gdk::Display::default().map(|d| d.monitors());
                for monitor in monitors
                    .iter()
                    .flat_map(|list| list.iter::<gtk::gdk::Monitor>().flatten())
                {
                    let g = monitor.geometry();
                    eprintln!(
                        "monitor {:?}: {},{} {}x{} scale={} scale_factor={}",
                        monitor.connector(),
                        g.x(),
                        g.y(),
                        g.width(),
                        g.height(),
                        monitor.scale(),
                        monitor.scale_factor()
                    );
                }
            }
            "panes" => {
                let tabs = win.tab_view();
                let selected = tabs.selected_page().map_or(-1, |p| tabs.page_position(&p));
                let pinned = win.pinned_panes();
                eprintln!(
                    "panes: tab {} of {}, focused {:?}, pinned {:?}",
                    selected + 1,
                    tabs.n_pages(),
                    win.focused_pane(),
                    pinned
                );
                let mut terminals = win.terminals();
                terminals.sort_by_key(super::terminal::TerminalWidget::pane);
                for term in terminals {
                    let collapsed = term
                        .pane()
                        .and_then(|id| with_ws(|ws| ws.pane_collapsed(id)));
                    let bounds = if collapsed.is_some() {
                        pane::pane_bounds(&term, win)
                    } else {
                        term.compute_bounds(win)
                            .unwrap_or_else(gtk::graphene::Rect::zero)
                    };
                    eprintln!(
                        "  {:?}{}: {}x{} at {},{} shown={} drawn={} focus={} dimmed={} bar={}{}",
                        term.pane(),
                        if term.pane().is_some_and(|pane| pinned.contains(&pane)) {
                            " pinned"
                        } else {
                            ""
                        },
                        bounds.width(),
                        bounds.height(),
                        bounds.x(),
                        bounds.y(),
                        term.is_mapped(),
                        term.has_texture(),
                        term.is_focus(),
                        !term.active(),
                        match pane::bar_state(&term) {
                            None => "none",
                            Some((false, _)) => "no-pin",
                            Some((true, false)) => "pin-off",
                            Some((true, true)) => "pin-on",
                        },
                        match collapsed {
                            None => "",
                            Some(pytty_core::Axis::Vertical) => " collapsed=bar",
                            Some(pytty_core::Axis::Horizontal) => " collapsed=strip",
                        }
                    );
                }
            }
            "access-button" => {
                let pressed = win
                    .focused_pane()
                    .is_some_and(|pane| super::access::debug_press(pane, arg));
                if !pressed {
                    eprintln!("PYTTY_DEBUG_SCRIPT: {step} {arg:?}: no such button");
                }
            }
            "read-button" => win.toggle_reading(),
            "close-button" => match win
                .focused_terminal()
                .as_ref()
                .and_then(pane::close_button)
                .filter(|b| b.is_mapped())
            {
                Some(button) => button.emit_clicked(),
                None => eprintln!("PYTTY_DEBUG_SCRIPT: the focused pane shows no close button"),
            },
            "pin-button" => match win
                .focused_terminal()
                .as_ref()
                .and_then(pane::pin_button)
                .filter(|b| b.is_mapped())
            {
                Some(button) => button.emit_clicked(),
                None => eprintln!("PYTTY_DEBUG_SCRIPT: the focused pane shows no pin button"),
            },
            "move-pane" => {
                let mut terminals = win.terminals();
                terminals.sort_by_key(super::terminal::TerminalWidget::pane);
                let v: Vec<f32> = arg
                    .split_whitespace()
                    .filter_map(|v| v.parse().ok())
                    .collect();
                let target = v
                    .first()
                    .and_then(|n| terminals.get((*n as usize).checked_sub(1)?))
                    .and_then(super::terminal::TerminalWidget::pane);
                match (win.focused_pane(), target, v.as_slice()) {
                    (Some(source), Some(target), &[_, x, y]) => {
                        let moved = pane::drop_pane(source, target, x, y);
                        eprintln!(
                            "move-pane: {source:?} onto {target:?} at {x},{y}: {}",
                            if moved { "moved" } else { "refused" }
                        );
                        app.pump();
                    }
                    _ => eprintln!("PYTTY_DEBUG_SCRIPT: move-pane <n> <fx> <fy>"),
                }
            }
            "select" => select(win, arg),
            "mouse" => mouse(win, arg),
            "glide" => match (win.focused_terminal(), arg.trim().parse::<f64>()) {
                (Some(term), Ok(lines_per_second)) => term.start_glide(lines_per_second),
                _ => eprintln!("PYTTY_DEBUG_SCRIPT: glide <lines per second>"),
            },
            "check-selection" => {
                let (what, min) = arg.split_once(' ').unwrap_or((arg, "1"));
                let min: usize = min.trim().parse().unwrap_or(1);
                let text = win
                    .focused_terminal()
                    .and_then(|t| t.selected_text())
                    .unwrap_or_default();
                let lines = text.lines().count();
                let ends = (
                    text.lines().next().unwrap_or_default(),
                    text.lines().last().unwrap_or_default(),
                );
                check(
                    screenshot,
                    what,
                    lines >= min,
                    &format!("{lines} lines, from {:?} to {:?}", ends.0, ends.1),
                );
            }
            "hover" | "ctrl-click" => {
                let v: Vec<u16> = arg
                    .split_whitespace()
                    .filter_map(|v| v.parse().ok())
                    .collect();
                if let (Some(term), &[col, row]) = (win.focused_terminal(), v.as_slice()) {
                    if step == "hover" {
                        term.hover_cell(col, row, true);
                    } else if !term.click_link(col, row) {
                        eprintln!("PYTTY_DEBUG_SCRIPT: no link at {col} {row}");
                    }
                }
                app.pump();
            }
            "file-menu" => {
                let words: Vec<&str> = arg.split_whitespace().collect();
                let cell = words
                    .get(1..3)
                    .and_then(|w| Some((w[0].parse::<u16>().ok()?, w[1].parse::<u16>().ok()?)));
                match (win.focused_terminal(), cell, words.as_slice()) {
                    (Some(term), Some((col, row)), [what, _, _, want, run @ ..]) => {
                        let items = term.debug_file_menu(col, row, run.first().copied());
                        let shown = items.map_or("none".to_owned(), |items| items.join(","));
                        check(screenshot, what, shown == *want, &shown);
                        app.pump();
                    }
                    _ => eprintln!("PYTTY_DEBUG_SCRIPT: file-menu <what> <c> <r> <items> [item]"),
                }
            }
            "dialog-response" => match win
                .visible_dialog()
                .or_else(|| preferences::debug_window().and_then(|p| p.visible_dialog()))
                .and_downcast::<adw::AlertDialog>()
            {
                Some(dialog) => {
                    dialog.emit_by_name::<()>("response", &[&arg]);
                    dialog.close();
                }
                None => eprintln!("PYTTY_DEBUG_SCRIPT: no alert dialog open"),
            },
            "dialog-text" => match gtk::prelude::RootExt::focus(win)
                .and_downcast::<gtk::Text>()
                .or_else(|| {
                    let prefs = preferences::debug_window()?;
                    gtk::prelude::RootExt::focus(&prefs).and_downcast::<gtk::Text>()
                }) {
                Some(text) => {
                    text.set_text(arg);
                    // Search fields fire `search-changed` after their search delay (150 ms).
                    glib::timeout_future(SEARCH_DELAY).await;
                }
                None => eprintln!("PYTTY_DEBUG_SCRIPT: no focused text field"),
            },
            "preedit" => win
                .focused_terminal()
                .iter()
                .for_each(|t| t.set_preedit(Some(arg), arg.chars().count())),
            "commit" => win.focused_terminal().iter().for_each(|t| {
                t.set_preedit(None, 0);
                t.commit_text(arg);
            }),
            "exec" => exec(arg).await,
            // Read before the run starts (`install`).
            "keep-programs" => {}
            "stats" => {
                if let Err(err) = std::fs::write(arg, frame_stats()) {
                    eprintln!("PYTTY_DEBUG_SCRIPT: stats {arg}: {err}");
                }
            }
            "find" | "find-regex" => {
                win.find_text(arg, step == "find-regex");
                // Else the field's delayed `search-changed` searches again after a
                // `find_next` of the next step, and the selection goes.
                glib::timeout_future(SEARCH_DELAY).await;
            }
            "find-close" => match win
                .find_panel()
                .and_then(|(_, panel)| panel.first_child())
                .and_downcast::<gtk::SearchEntry>()
            {
                // What Escape in the field does.
                Some(entry) => entry.emit_by_name::<()>("stop-search", &[]),
                None => eprintln!("PYTTY_DEBUG_SCRIPT: find-close: the find panel is closed"),
            },
            "find-panel" => {
                let mut words = arg.split_whitespace();
                let what = words.next().unwrap_or_default();
                let want = words.next().unwrap_or("open");
                let focus = words.next();
                let start = Instant::now();
                let (ok, detail) = loop {
                    let (ok, detail) = find_panel_state(win, want, focus);
                    if ok || start.elapsed() > EXPECT_TIMEOUT {
                        break (ok, detail);
                    }
                    glib::timeout_future(POLL).await;
                };
                check(screenshot, what, ok, &detail);
            }
            "find-field" => {
                let mut words = arg.splitn(3, ' ');
                let (what, selection, want) = (
                    words.next().unwrap_or_default(),
                    words.next().unwrap_or_default(),
                    words.next().unwrap_or_default(),
                );
                let expected = format!("{want:?} {selection}, searching={}", !want.is_empty());
                let actual = || find_field_state(win);
                let start = Instant::now();
                while actual() != expected && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, actual() == expected, &actual());
            }
            "resize" | "prefs-resize" => {
                let mut size = arg.split_whitespace().filter_map(|v| v.parse().ok());
                if let (Some(w), Some(h)) = (size.next(), size.next()) {
                    match step {
                        "resize" => win.set_default_size(w, h),
                        _ => preferences::debug_window()
                            .iter()
                            .for_each(|p| p.set_default_size(w, h)),
                    }
                }
            }
            "menu-items" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (title, expected) = rest.split_once(" = ").unwrap_or((rest, ""));
                let shown = main_submenu(win, title).map_or_else(
                    || "no such submenu".to_owned(),
                    |m| menu_labels(&m).join("|"),
                );
                check(screenshot, what, shown == expected, &shown);
            }
            "main-menu-items" => {
                let (what, expected) = arg.split_once(" = ").unwrap_or((arg, ""));
                let shown = win
                    .menu_button()
                    .menu_model()
                    .map(|m| menu_labels(&m).join("|"))
                    .unwrap_or_default();
                check(screenshot, what, shown == expected, &shown);
            }
            "main-menu" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let actual = || {
                    let open = win.menu_button().popover().is_some_and(|p| p.is_visible());
                    if open { "open" } else { "closed" }
                };
                let start = Instant::now();
                while actual() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, actual() == want, actual());
            }
            "menu-bar" => {
                let (what, expected) = arg.split_once(' ').unwrap_or((arg, ""));
                let actual = || {
                    win.debug_menu_bar()
                        .map_or_else(|| "none".to_owned(), |bar| bar.debug_state())
                };
                let matches = || expected.split('|').any(|state| state == actual());
                let start = Instant::now();
                while !matches() && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, matches(), &actual());
            }
            "focus" => {
                let (what, expected) = arg.split_once(' ').unwrap_or((arg, ""));
                let actual = || match gtk::prelude::GtkWindowExt::focus(win) {
                    None => "none",
                    Some(f) if f.is::<TerminalWidget>() => {
                        if matches!(expected, "pinned" | "tab") {
                            let pane = f
                                .downcast_ref::<TerminalWidget>()
                                .and_then(TerminalWidget::pane);
                            let pinned = win.pinned_panes();
                            if pane.is_some() && pane == win.focused_pane() {
                                if pane.is_some_and(|p| pinned.contains(&p)) {
                                    "pinned"
                                } else {
                                    "tab"
                                }
                            } else {
                                "pane-mismatch"
                            }
                        } else {
                            "pane"
                        }
                    }
                    Some(f) if win.find_panel().is_some_and(|(_, p)| f.is_ancestor(&p)) => "find",
                    Some(f) if win.debug_composer().is_some_and(|c| c.contains(&f)) => "composer",
                    Some(f) if win.debug_menu_bar().is_some_and(|b| b.contains(&f)) => "menu-bar",
                    Some(_) => "other",
                };
                let start = Instant::now();
                while actual() != expected && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, actual() == expected, actual());
            }
            "menu-bar-items" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (path, expected) = rest.split_once(" = ").unwrap_or((rest, ""));
                let shown = win
                    .debug_menu_bar()
                    .and_then(|bar| bar.model())
                    .and_then(|bar| path.split(" > ").try_fold(bar, |m, t| submenu(&m, t)))
                    .map_or_else(|| "no such menu".to_owned(), |m| menu_labels(&m).join("|"));
                check(screenshot, what, shown == expected, &shown);
            }
            "action-state" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (name, expected) = rest.split_once(" = ").unwrap_or((rest, ""));
                let state = win
                    .lookup_action(name)
                    .and_then(|a| a.state())
                    .map_or_else(|| "none".to_owned(), |v| v.print(false).to_string());
                check(screenshot, what, state == expected, &state);
            }
            "menu-activate" => {
                let (menu, label) = match arg.split_once(" > ") {
                    Some((title, label)) => (main_submenu(win, title), label),
                    None => (win.menu_button().menu_model(), arg),
                };
                match menu.and_then(|menu| menu_item_action(&menu, label)) {
                    Some((action, target)) => {
                        if let Err(err) = WidgetExt::activate_action(win, &action, target.as_ref())
                        {
                            eprintln!("PYTTY_DEBUG_SCRIPT: menu-activate {arg:?}: {err}");
                        }
                        app.pump();
                    }
                    None => eprintln!("PYTTY_DEBUG_SCRIPT: menu-activate {arg:?}: no such item"),
                }
            }
            "menu-open" if arg.is_empty() => win.menu_button().popup(),
            "menu-open" => match main_submenu(win, arg) {
                Some(model) => {
                    let popover = gtk::PopoverMenu::from_model(Some(&model));
                    popover.set_parent(&win.menu_button());
                    popover.popup();
                    MENU_POPOVER.with_borrow_mut(|open| *open = Some(popover));
                }
                None => eprintln!("PYTTY_DEBUG_SCRIPT: menu-open {arg:?}: no such submenu"),
            },
            "menu-close" => {
                win.menu_button().popdown();
                if let Some(popover) = MENU_POPOVER.with_borrow_mut(Option::take) {
                    popover.popdown();
                    popover.unparent();
                }
            }
            "prefs" => preferences::debug_show(arg),
            "prefs-close" => preferences::debug_window().iter().for_each(|p| p.close()),
            "prefs-search" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let (ok, detail) = search_state(want == "open");
                check(screenshot, what, ok, &detail);
            }
            "prefs-results" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (query, want) = match rest.split_once(" =") {
                    Some((query, want)) => (query, Some(want.trim())),
                    None => (rest, None),
                };
                let core: Vec<String> = with_ws(|ws| ws.config().search_options(query))
                    .into_iter()
                    .map(|found| found.key)
                    .collect();
                preferences::debug_show(&format!("search:{query}"));
                // At once, not after the delay of the entry.
                preferences::debug_window()
                    .and_then(|w| find(w.upcast_ref(), &|w| w.is::<gtk::SearchBar>()))
                    .and_downcast::<gtk::SearchBar>()
                    .and_then(|bar| bar.child())
                    .and_downcast::<gtk::SearchEntry>()
                    .inspect(|entry| entry.emit_by_name::<()>("search-changed", &[]));
                let shown = preferences::debug_results();
                let ok = shown.starts_with(&core) && want.is_none_or(|w| shown.join("|") == w);
                let detail = format!("shown {}; core {}", shown.join("|"), core.join("|"));
                check(screenshot, what, ok, &detail);
            }
            "prefs-row" => match preferences_row(arg) {
                Some(row) => {
                    if let Some(row) = row.downcast_ref::<adw::ButtonRow>() {
                        row.emit_by_name::<()>("activated", &[]);
                    } else {
                        row.activate();
                    }
                }
                None => eprintln!("PYTTY_DEBUG_SCRIPT: no preferences row {arg:?}"),
            },
            "clipboard" => {
                let text = arg.replace("\\n", "\n").replace("\\t", "\t");
                if let Some(clipboard) = PyTTYApplication::clipboard(ClipboardTarget::Standard) {
                    clipboard.set_text(&text);
                }
            }
            "composer-panel" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let actual = || {
                    if win.debug_composer().is_some_and(|c| c.is_visible()) {
                        "open"
                    } else {
                        "closed"
                    }
                };
                let start = Instant::now();
                while actual() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                check(screenshot, what, actual() == want, actual());
            }
            "composer-draft" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let expected = want.replace("\\n", "\n").replace("\\t", "\t");
                let actual = win
                    .focused_pane()
                    .map(|p| with_ws(|ws| ws.composer_draft(p).to_owned()))
                    .unwrap_or_default();
                check(screenshot, what, actual == expected, &actual);
            }
            "composer-type" => {
                let text = arg.replace("\\n", "\n").replace("\\t", "\t");
                if let Some(bar) = win.debug_composer() {
                    bar.set_text(&text);
                    if let Some(pane) = win.focused_pane() {
                        with_ws(|ws| ws.set_composer_draft(pane, text));
                    }
                }
            }
            "composer-send" => win.send_composer(true),
            "composer-paste" => win.send_composer(false),
            "composer-rows-shrank" => {
                let (what, baseline_str) = arg.split_once(' ').unwrap_or((arg, "0"));
                let baseline: u16 = baseline_str.parse().unwrap_or(0);
                let rows = || {
                    win.focused_pane()
                        .and_then(|p| with_ws(|ws| ws.session(p).map(|s| s.pane_size().rows)))
                        .unwrap_or(0)
                };
                let start = Instant::now();
                while !(rows() > 0 && rows() < baseline) && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let actual = rows();
                check(
                    screenshot,
                    what,
                    actual > 0 && actual < baseline,
                    &format!("rows={actual} baseline={baseline}"),
                );
            }
            "composer-pane-rows" => {
                let (what, want_str) = arg.split_once(' ').unwrap_or((arg, "0"));
                let want: u16 = want_str.parse().unwrap_or(0);
                let rows = || {
                    win.focused_pane()
                        .and_then(|p| with_ws(|ws| ws.session(p).map(|s| s.pane_size().rows)))
                        .unwrap_or(0)
                };
                let start = Instant::now();
                while rows() != want && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let actual = rows();
                check(screenshot, what, actual == want, &format!("rows={actual}"));
            }
            "composer-inside-pane" => {
                let what = arg.trim();
                let check_bounds = || {
                    let pane = win.focused_pane()?;
                    let term = win.terminal(pane)?;
                    let bar = win.debug_composer()?;
                    if !bar.is_visible() {
                        return Some((false, "composer hidden".to_owned()));
                    }
                    let pane_bounds = super::pane::pane_bounds(&term, win);
                    let comp_bounds = bar.root.compute_bounds(win)?;
                    let dx = (comp_bounds.x() - pane_bounds.x()).abs();
                    let dw = (comp_bounds.width() - pane_bounds.width()).abs();
                    let inside_v = comp_bounds.y() >= pane_bounds.y() - 1.0
                        && comp_bounds.y() + comp_bounds.height()
                            <= pane_bounds.y() + pane_bounds.height() + 2.0;
                    let narrower_than_window = comp_bounds.width() < win.width() as f32 - 4.0;
                    let ok = dx <= 2.0 && dw <= 2.0 && inside_v && narrower_than_window;
                    let detail = format!(
                        "comp=({:.0},{:.0} {}x{:.0}) pane=({:.0},{:.0} {:.0}x{:.0}) win_w={}",
                        comp_bounds.x(),
                        comp_bounds.y(),
                        comp_bounds.width(),
                        comp_bounds.height(),
                        pane_bounds.x(),
                        pane_bounds.y(),
                        pane_bounds.width(),
                        pane_bounds.height(),
                        win.width()
                    );
                    Some((ok, detail))
                };
                let start = Instant::now();
                let (mut ok, mut detail) = check_bounds().unwrap_or((false, "missing".to_owned()));
                while !ok && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                    (ok, detail) = check_bounds().unwrap_or((false, "missing".to_owned()));
                }
                check(screenshot, what, ok, &detail);
            }
            "insert-path" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let start = Instant::now();
                let (ok, detail) = loop {
                    let (ok, detail) = insert_path_state(win, want == "open");
                    if ok || start.elapsed() > EXPECT_TIMEOUT {
                        break (ok, detail);
                    }
                    glib::timeout_future(POLL).await;
                };
                check(screenshot, what, ok, &detail);
            }
            "dialog-shows" | "expect-dialog" | "expect-insert-path" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (text, wanted) = match (rest.strip_prefix("!= "), rest.strip_prefix("= ")) {
                    (Some(text), _) => (text, false),
                    (None, Some(text)) => (text, true),
                    _ => (rest, true),
                };
                let shown = || match step {
                    "expect-insert-path" => {
                        insert_path::debug_open(win).map(|(popup, _)| shown_text(&popup))
                    }
                    _ => win
                        .visible_dialog()
                        .or_else(|| preferences::debug_window().and_then(|p| p.visible_dialog()))
                        .map(|dialog| shown_text(dialog.upcast_ref())),
                };
                let ok = |shown: &Option<String>| {
                    shown
                        .as_deref()
                        .map_or(!wanted, |shown| shown.contains(text) == wanted)
                };
                let start = Instant::now();
                while step != "dialog-shows" && !ok(&shown()) && start.elapsed() < EXPECT_TIMEOUT {
                    glib::timeout_future(POLL).await;
                }
                let shown = shown();
                check(screenshot, what, ok(&shown), &format!("{shown:?}"));
            }
            "prefs-click" => {
                let (title, button) = arg.split_once(" > ").unwrap_or((arg, ""));
                let found = preferences_row(title).and_then(|row| {
                    find(&row, &|w| {
                        w.is_mapped()
                            && (w.downcast_ref::<gtk::Button>().is_some_and(|b| {
                                b.label().as_deref() == Some(button)
                                    || b.tooltip_text().as_deref() == Some(button)
                            }) || w
                                .downcast_ref::<adw::ButtonContent>()
                                .is_some_and(|content| content.label() == button))
                    })
                });
                let found = found.and_then(|w| match w.downcast::<adw::ButtonContent>() {
                    Ok(content) => content.parent(),
                    Err(widget) => Some(widget),
                });
                match found.and_downcast::<gtk::Button>() {
                    Some(button) => button.emit_clicked(),
                    None => eprintln!("PYTTY_DEBUG_SCRIPT: prefs-click {arg:?}: no such button"),
                }
            }
            "prefs-text" => {
                let (title, text) = arg.split_once(" = ").unwrap_or((arg, ""));
                let row = preferences_row(title);
                if let Some(row) = row.as_ref().and_then(|r| r.downcast_ref::<adw::EntryRow>()) {
                    row.set_text(text);
                    row.emit_by_name::<()>("apply", &[]);
                } else if let (Some(row), Ok(value)) = (
                    row.as_ref().and_then(|r| r.downcast_ref::<adw::SpinRow>()),
                    text.parse(),
                ) {
                    row.set_value(value);
                } else {
                    eprintln!("PYTTY_DEBUG_SCRIPT: prefs-text {arg:?}: no entry or spin row");
                }
            }
            "prefs-focus" => match preferences_row(arg) {
                Some(row) => {
                    row.grab_focus();
                }
                None => eprintln!("PYTTY_DEBUG_SCRIPT: no preferences row {arg:?}"),
            },
            "prefs-in-view" => {
                let (what, title) = arg.split_once(' ').unwrap_or((arg, ""));
                let stem = stem(screenshot);
                let result = match preferences_row(title) {
                    Some(row) => in_view(&row),
                    None => Err("no mapped row".into()),
                };
                match result {
                    Ok(detail) => eprintln!("{stem}-check {what}: ok ({detail})"),
                    Err(detail) => eprintln!("{stem}-check {what}: FAIL ({detail})"),
                }
            }
            "prefs-subtitle" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (title, text) = rest.split_once(':').unwrap_or((rest, ""));
                let text = text.trim();
                let start = Instant::now();
                let (done, subtitle) = loop {
                    let subtitle = preferences_row(title).and_then(|row| {
                        let subtitle = match row.downcast::<adw::ActionRow>() {
                            Ok(row) => row.subtitle().unwrap_or_default(),
                            Err(row) => row.downcast::<adw::ExpanderRow>().ok()?.subtitle(),
                        };
                        Some(subtitle.to_string())
                    });
                    let done = subtitle.as_deref().is_some_and(|s| {
                        if text.is_empty() {
                            s.is_empty()
                        } else {
                            s.contains(text)
                        }
                    });
                    if done || start.elapsed() > EXPECT_TIMEOUT {
                        break (done, subtitle);
                    }
                    glib::timeout_future(POLL).await;
                };
                let result = if done { "ok" } else { "FAIL" };
                eprintln!("{}-check {what}: {result} ({subtitle:?})", stem(screenshot));
            }
            "expect-quick" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let start = Instant::now();
                let (done, visible, active) = loop {
                    let (visible, active) = app
                        .quick_window()
                        .map_or((false, false), |w| (w.is_visible(), w.is_active()));
                    let done = match want {
                        "shown" => visible && active,
                        "visible" => visible,
                        _ => !visible,
                    };
                    if done || start.elapsed() > EXPECT_TIMEOUT {
                        break (done, visible, active);
                    }
                    glib::timeout_future(POLL).await;
                };
                let result = if done { "ok" } else { "FAIL" };
                eprintln!(
                    "{}-check {what}: {result} (visible={visible} active={active})",
                    stem(screenshot)
                );
            }
            "quick-slide" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let state = quick::slide_state();
                check(screenshot, what, state == want, state);
            }
            "quick-size" => {
                let (what, want) = arg.split_once(' ').unwrap_or((arg, ""));
                let start = Instant::now();
                let size = loop {
                    let size = app
                        .quick_window()
                        .map(|w| format!("{}x{}", w.width(), w.height()));
                    if size.as_deref() == Some(want) || start.elapsed() > QUICK_SIZE_TIMEOUT {
                        break size.unwrap_or_else(|| "no quick terminal".into());
                    }
                    glib::timeout_future(POLL).await;
                };
                check(screenshot, what, size == want, &size);
            }
            "shortcut-revert"
            | "shortcut-remove"
            | "shortcut-conflicts"
            | "shortcut-add"
            | "shortcut-add-sequence"
            | "shortcut-drop" => {
                // `shortcut-drop <id> <n>` clicks the cross of shortcut `n` (from 0).
                let (arg, what) = match (step.trim_start_matches("shortcut-"), arg.split_once(' '))
                {
                    ("drop", Some((id, n))) => (id, format!("drop:{n}")),
                    (what, _) => (arg, what.to_owned()),
                };
                if !preferences::debug_shortcut_click(arg, &what) {
                    eprintln!("PYTTY_DEBUG_SCRIPT: {step} {arg:?}: no such button");
                }
            }
            "prefs-color" => {
                let (color, title) = arg.split_once(' ').unwrap_or((arg, ""));
                let button = preferences_row(title)
                    .and_then(|row| find(&row, &|w| w.is::<gtk::ColorDialogButton>()))
                    .and_downcast::<gtk::ColorDialogButton>();
                match (button, gtk::gdk::RGBA::parse(color)) {
                    (Some(button), Ok(rgba)) => button.set_rgba(&rgba),
                    _ => eprintln!("PYTTY_DEBUG_SCRIPT: prefs-color {arg:?}"),
                }
            }
            "prefs-select" => {
                let (entry, title) = arg.split_once(' ').unwrap_or((arg, ""));
                let row = preferences_row(title).and_downcast::<adw::ComboRow>();
                match (row, entry.parse()) {
                    (Some(row), Ok(entry)) => row.set_selected(entry),
                    _ => eprintln!("PYTTY_DEBUG_SCRIPT: prefs-select {arg:?}"),
                }
            }
            "prefs-shows" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (title, text, wanted) = match rest.split_once(" != ") {
                    Some((title, text)) => (title, text, false),
                    None => {
                        let (title, text) = rest.split_once(" = ").unwrap_or((rest, ""));
                        (title, text, true)
                    }
                };
                let stem = stem(screenshot);
                // A row that is not shown shows nothing.
                let shown = preferences_row(title).map(|row| shown_text(&row));
                let ok = shown
                    .as_deref()
                    .map_or(!wanted, |shown| shown.contains(text) == wanted);
                if ok {
                    eprintln!("{stem}-check {what}: ok");
                } else {
                    eprintln!("{stem}-check {what}: FAIL ({shown:?})");
                }
            }
            "prefs-value" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (title, want) = rest.split_once(" = ").unwrap_or((rest, ""));
                let shown = preferences_row(title)
                    .and_dynamic_cast::<gtk::Editable>()
                    .map_or_else(|_| "no text field".into(), |row| row.text().to_string());
                check(screenshot, what, shown == want, &shown);
            }
            "prefs-popover-shot" => {
                settle(win).await;
                let Some(base) = screenshot else { continue };
                let path = base.with_file_name(format!("{}-{arg}.png", stem(screenshot)));
                let saved = preferences::debug_window()
                    .and_then(|window| {
                        find(window.upcast_ref(), &|w| {
                            w.is_mapped() && w.is::<gtk::Popover>()
                        })
                    })
                    .and_downcast::<gtk::Popover>()
                    .map(|popover| {
                        let paintable = gtk::WidgetPaintable::new(Some(&popover));
                        let snapshot = gtk::Snapshot::new();
                        let (width, height) =
                            (f64::from(popover.width()), f64::from(popover.height()));
                        paintable.snapshot(&snapshot, width, height);
                        let node = snapshot.to_node().ok_or("empty snapshot")?;
                        let renderer = popover.renderer().ok_or("popover has no renderer")?;
                        let texture = renderer.render_texture(&node, None);
                        texture.save_to_png(&path).map_err(|e| e.to_string())
                    });
                match saved {
                    Some(Ok(())) => {}
                    Some(Err(err)) => eprintln!("PYTTY_DEBUG_SCRIPT: {step}: {err}"),
                    None => eprintln!("PYTTY_DEBUG_SCRIPT: {step}: no popover is open"),
                }
            }
            "prefs-cut" => {
                let cut = preferences::debug_window()
                    .map(|window| cut_labels(window.upcast_ref()))
                    .unwrap_or_default();
                check(screenshot, arg, cut.is_empty(), &cut.join("|"));
            }
            "prefs-choose" => {
                let (title, item) = arg.split_once('=').unwrap_or((arg, ""));
                let found = preferences_row(title);
                let row = found.clone().and_downcast::<adw::ComboRow>();
                // Else a drop-down in the row: the unit of Height and Width.
                let unit = found
                    .and_then(|row| find(&row, &|w| w.is::<gtk::DropDown>()))
                    .and_downcast::<gtk::DropDown>();
                let items = match (&row, &unit) {
                    (Some(row), _) => combo_items(row),
                    (None, Some(unit)) => drop_down_items(unit),
                    (None, None) => Vec::new(),
                };
                let index = items.iter().position(|i| i == item).map(|i| i as u32);
                match (row, unit, index) {
                    (Some(row), _, Some(index)) => row.set_selected(index),
                    (None, Some(unit), Some(index)) => unit.set_selected(index),
                    _ => eprintln!("PYTTY_DEBUG_SCRIPT: prefs-choose {arg:?}: no such item"),
                }
            }
            "prefs-combo" => {
                let (what, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let (title, expected) = rest.split_once('=').unwrap_or((rest, ""));
                let shown = preferences_row(title)
                    .and_downcast::<adw::ComboRow>()
                    .map(|row| {
                        let selected = row.selected() as usize;
                        let items = combo_items(&row).into_iter().enumerate();
                        items
                            .map(|(i, item)| {
                                if i == selected {
                                    format!("[{item}]")
                                } else {
                                    item
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("|")
                    })
                    .unwrap_or_else(|| "no combo row".into());
                check(screenshot, what, shown == expected, &shown);
            }
            "shot" => {
                if let Some(base) = screenshot {
                    let stem = base
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    shot(win, &base.with_file_name(format!("{stem}-{arg}.png"))).await;
                }
            }
            _ => eprintln!("PYTTY_DEBUG_SCRIPT: unknown step {line:?}"),
        }
    }
}

/// The label of item `index` of `model`.
fn menu_label(model: &gio::MenuModel, index: i32) -> Option<String> {
    let label = model.item_attribute_value(index, "label", Some(glib::VariantTy::STRING))?;
    label.str().map(str::to_owned)
}

/// The submenu titled `title` of the main menu of `win`, also inside a section.
fn main_submenu(win: &PyTTYWindow, title: &str) -> Option<gio::MenuModel> {
    submenu(&win.menu_button().menu_model()?, title)
}

/// The submenu titled `title` of `model`, also inside a section.
fn submenu(model: &gio::MenuModel, title: &str) -> Option<gio::MenuModel> {
    (0..model.n_items()).find_map(|i| {
        if let Some(section) = model.item_link(i, "section") {
            return submenu(&section, title);
        }
        let submenu = model.item_link(i, "submenu")?;
        (menu_label(model, i).as_deref() == Some(title)).then_some(submenu)
    })
}

/// The labels of the items of `model`, with `-` between its sections.
fn menu_labels(model: &gio::MenuModel) -> Vec<String> {
    let mut labels = Vec::new();
    for i in 0..model.n_items() {
        match model.item_link(i, "section") {
            Some(section) => {
                if !labels.is_empty() {
                    labels.push("-".to_owned());
                }
                labels.extend(menu_labels(&section));
            }
            None => labels.extend(menu_label(model, i)),
        }
    }
    labels
}

/// The action and the target of the item labelled `label` of `model`, also in a section.
fn menu_item_action(
    model: &gio::MenuModel,
    label: &str,
) -> Option<(String, Option<glib::Variant>)> {
    (0..model.n_items()).find_map(|i| {
        if let Some(section) = model.item_link(i, "section") {
            return menu_item_action(&section, label);
        }
        if menu_label(model, i).as_deref() != Some(label) {
            return None;
        }
        let action = model.item_attribute_value(i, "action", Some(glib::VariantTy::STRING))?;
        let target = model.item_attribute_value(i, "target", None);
        Some((action.str()?.to_owned(), target))
    })
}

/// The file stem of the screenshot, which starts the lines of the checks.
/// The stem of `PYTTY_SCREENSHOT` for the lines of the checks; after a relaunch with
/// `-restarted`.
fn stem(screenshot: Option<&std::path::Path>) -> String {
    let stem = screenshot
        .and_then(|path| path.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match super::relaunch::restarted() {
        true => format!("{stem}-restarted"),
        false => stem,
    }
}

/// The mapped row titled `title`, or button labelled `title` (an icon button: with that
/// tooltip), in the open preferences window (dialogs included).
fn preferences_row(title: &str) -> Option<gtk::Widget> {
    let window = preferences::debug_window()?;
    let found = find(window.upcast_ref(), &|w| {
        w.is_mapped()
            && (w.downcast_ref::<adw::PreferencesRow>().is_some_and(|row| {
                // A search result has markup for its bold letters.
                let text = gtk::pango::parse_markup(&row.title(), '\0').map(|(_, t, _)| t);
                row.title() == title || text.is_ok_and(|text| text == title)
            }) || w
                .downcast_ref::<adw::ButtonContent>()
                .is_some_and(|content| content.label() == title)
                || w.downcast_ref::<gtk::Button>().is_some_and(|button| {
                    button.label().as_deref() == Some(title)
                        || button.tooltip_text().as_deref() == Some(title)
                }))
    })?;
    match found.downcast_ref::<adw::ButtonContent>() {
        Some(content) => content.parent(),
        None => Some(found),
    }
}

/// Whether `row` is in the visible part of its scrolled window. When the focus is in the
/// row, the focus widget is measured (the header of an expander row, which is what the
/// page scrolls to). A widget taller than the view needs only its top part in view. The
/// text gives the positions in the view.
fn in_view(row: &gtk::Widget) -> Result<String, String> {
    let scrolled = row
        .ancestor(gtk::ScrolledWindow::static_type())
        .ok_or("no scrolled window")?;
    let focus = gtk::prelude::RootExt::focus(&row.root().ok_or("no root")?)
        .filter(|focus| focus == row || focus.is_ancestor(row));
    let bounds = focus
        .as_ref()
        .unwrap_or(row)
        .compute_bounds(&scrolled)
        .ok_or("no bounds in the scrolled window")?;
    let view = scrolled.height() as f32;
    let (top, height) = (bounds.y(), bounds.height());
    let measured = if focus.is_some() { "focus" } else { "row" };
    let detail = format!(
        "{measured} {top:.0}..{:.0}, view 0..{view:.0}",
        top + height
    );
    if height > 0.0 && top >= 0.0 && top + height.min(view) <= view {
        Ok(detail)
    } else {
        Err(detail)
    }
}

/// For `find-field`: the text of the find field, its selection (`selected`: all of the
/// text), and whether its pane has a search.
fn find_field_state(win: &PyTTYWindow) -> String {
    let Some((pane, panel)) = win.find_panel() else {
        return "closed".into();
    };
    let Some(entry) = panel.first_child().and_downcast::<gtk::SearchEntry>() else {
        return "no find field".into();
    };
    let text = entry.text();
    let end = text.chars().count() as i32;
    let selection = match entry.selection_bounds() {
        None => "unselected".to_owned(),
        Some((0, e)) if e == end => "selected".to_owned(),
        Some(bounds) => format!("selected {bounds:?}"),
    };
    let searching = with_ws(|ws| ws.session(pane).is_some_and(|s| s.search_active()));
    format!("{:?} {selection}, searching={searching}", text.as_str())
}

/// For `find-panel`: whether the find panel of `win` is in state `want` (`closed`, `open`,
/// `clear` or `see-through`) and, with `focus` (`focused` or `unfocused`), whether the searched
/// pane has the focus; and the geometry, in logical pixels of the searched pane.
fn find_panel_state(win: &PyTTYWindow, want: &str, focus: Option<&str>) -> (bool, String) {
    let Some((pane, panel)) = win.find_panel() else {
        return (want == "closed", "closed".into());
    };
    let Some(term) = win.terminals().into_iter().find(|t| t.pane() == Some(pane)) else {
        return (false, "no view of the searched pane".into());
    };
    let Some(at) = panel.compute_bounds(&term) else {
        return (false, "the panel is not placed".into());
    };
    let (width, height) = (term.width() as f32, term.height() as f32);
    let margin = super::tab::FIND_MARGIN as f32;
    let right = width - at.x() - at.width();
    let corner = (right - margin).abs() <= 1.0 && (at.y() - margin).abs() <= 1.0;
    let inside = at.x() >= margin - 1.0 && at.y() + at.height() <= height;
    let covered = with_ws(|ws| ws.session(pane).map(|s| s.search_match_covered()));
    let see_through = panel.is_see_through();
    let selected = {
        let imp = gtk::subclass::prelude::ObjectSubclassIsExt::imp(&term);
        let frame = imp.frame.borrow();
        frame
            .overlays
            .iter()
            .find(|o| o.kind == pytty_core::frame_types::OverlayKind::ActiveSearchMatch)
            .map(|o| (o.rect.row, o.rect.col))
    };
    let focused = win.focused_pane() == Some(pane);
    let state = match want {
        "open" => !see_through && covered == Some(false),
        "clear" => !see_through && covered == Some(false) && selected.is_some(),
        "see-through" => see_through && covered == Some(true) && selected.is_some(),
        _ => false,
    };
    let ok = panel.is_mapped()
        && corner
        && inside
        && state
        && focus.is_none_or(|f| (f == "focused") == focused);
    let detail = format!(
        "pane {width}x{height}, panel at {},{} {}x{}, mapped={}, see-through={see_through}, \
         selected match (row, col) {selected:?} covered={covered:?}, searched pane focused={focused}",
        at.x(),
        at.y(),
        at.width(),
        at.height(),
        panel.is_mapped()
    );
    (ok, detail)
}

fn window_state(win: &PyTTYWindow) -> &'static str {
    if win.is_fullscreen() {
        "fullscreen"
    } else if win.is_maximized() {
        "maximized"
    } else {
        "normal"
    }
}

/// `insert-path`: whether the Insert Path popup of `win` is open, has the focus and is next
/// to the cursor cell (`open`), or is closed with the focus in the focused pane; and what
/// it found.
fn insert_path_state(win: &PyTTYWindow, open: bool) -> (bool, String) {
    let focus = gtk::prelude::RootExt::focus(win);
    let Some((popup, cell)) = insert_path::debug_open(win) else {
        let focused = win.focused_terminal().is_some_and(|t| t.has_focus());
        return (!open && focused, format!("closed, pane focused={focused}"));
    };
    let focused = focus.is_some_and(|f| f == popup || f.is_ancestor(&popup));
    let layer = win.popup_layer();
    let Some(at) = popup.compute_bounds(layer) else {
        return (false, "open, not placed".into());
    };
    let (x, y, w, h) = (
        at.x().round() as i32,
        at.y().round() as i32,
        at.width().round() as i32,
        at.height().round() as i32,
    );
    let left = x == cell.x() || (x < cell.x() && x + w == layer.width() - insert_path::MARGIN);
    let under = y == cell.y() + cell.height() || y + h == cell.y();
    let ok = open && popup.is_mapped() && focused && left && under;
    let detail = format!(
        "open at {x},{y} {w}x{h}, cell {},{} {}x{}, layer {}x{}, focused={focused}",
        cell.x(),
        cell.y(),
        cell.width(),
        cell.height(),
        layer.width(),
        layer.height(),
    );
    (ok, detail)
}

/// The `switch-time` step: the time of a change of what the window shows, and the frames of
/// panes that had nothing to show.
async fn switch_time(win: &PyTTYWindow, screenshot: Option<&std::path::Path>, arg: &str) {
    let mut args = arg.split_whitespace();
    let (Some(what), Some(action), Some(back)) = (args.next(), args.next(), args.next()) else {
        eprintln!("PYTTY_DEBUG_SCRIPT: switch-time {arg:?}: <what> <action> <back> <times>");
        return;
    };
    let times: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(5);
    let Some(app) = PyTTYApplication::get() else {
        return;
    };
    let drawn = || {
        let terminals = win.terminals();
        let mut shown = terminals.iter().filter(|t| t.is_mapped()).peekable();
        shown.peek().is_some() && shown.all(|t| t.has_texture() && !t.frame_pending())
    };
    let (mut syncs, mut drawns, mut blanks) = (Vec::new(), Vec::new(), Vec::new());
    for change in 0..times * 2 {
        BLANKS.set(0);
        let start = Instant::now();
        app.perform([action, back][change % 2], win.focused_pane());
        syncs.push(start.elapsed());
        while !drawn() && start.elapsed() < EXPECT_TIMEOUT {
            glib::timeout_future(Duration::from_millis(1)).await;
        }
        drawns.push(start.elapsed());
        // A pane that draws blank can do it one frame after the others drew.
        glib::timeout_future(Duration::from_millis(100)).await;
        blanks.push(BLANKS.get());
    }
    let ms = |d: &[Duration]| {
        let values: Vec<String> = d
            .iter()
            .map(|d| format!("{:.1}", d.as_secs_f64() * 1000.0))
            .collect();
        values.join(",")
    };
    eprintln!(
        "{}-switch-time {what}: views={} sync_ms={} drawn_ms={} blank={blanks:?}",
        stem(screenshot),
        win.terminals().len(),
        ms(&syncs),
        ms(&drawns),
    );
}

/// A drag of `grip` of the window `win` by `dx`, `dy` pixels with the X pointer (xdotool),
/// in four moves. No `--sync`, so that a move at the edge of the screen cannot hang.
async fn drag_grip(win: &PyTTYWindow, grip: &gtk::Box, dx: i32, dy: i32) {
    let point = grip
        .is_mapped()
        .then(|| win.debug_surface_point(grip.upcast_ref(), 0.5, 0.5))
        .flatten();
    let (Some((xid, _)), Some((x, y))) = (win.debug_x11(), point) else {
        eprintln!("PYTTY_DEBUG_SCRIPT: drag of a grip: no grip on screen");
        return;
    };
    let part = |d: i32, i: i32| d * (i + 1) / 4 - d * i / 4;
    let moves: Vec<String> = (0..4)
        .map(|i| {
            let (mx, my) = (part(dx, i), part(dy, i));
            format!("xdotool mousemove_relative -- {mx} {my}; sleep 0.1")
        })
        .collect();
    exec(&format!(
        "xdotool windowraise {xid}; sleep 0.2; \
         xdotool mousemove --window {xid} {} {}; sleep 0.2; \
         xdotool mousedown 1; sleep 0.1; {}; xdotool mouseup 1",
        x.round(),
        y.round(),
        moves.join("; ")
    ))
    .await;
}

/// A click of the X pointer (xdotool) in the middle of `widget`.
async fn click(win: &PyTTYWindow, widget: &impl IsA<gtk::Widget>) {
    let point = widget
        .is_mapped()
        .then(|| win.debug_surface_point(widget.upcast_ref(), 0.5, 0.5))
        .flatten();
    let (Some((xid, _)), Some((x, y))) = (win.debug_x11(), point) else {
        eprintln!("PYTTY_DEBUG_SCRIPT: click: the widget is not on screen");
        return;
    };
    exec(&format!(
        "xdotool windowraise {xid}; sleep 0.2; \
         xdotool mousemove --window {xid} {} {}; sleep 0.2; xdotool click 1; sleep 0.2",
        x.round(),
        y.round(),
    ))
    .await;
}

/// Prints the check `what`: `grip` shows, has the pointer `cursor` and takes no keyboard
/// focus.
fn check_grip(screenshot: Option<&std::path::Path>, what: &str, grip: &gtk::Box, cursor: &str) {
    let shown = grip.cursor().and_then(|c| c.name());
    let detail = format!(
        "visible={} cursor={} focusable={} role={:?}",
        grip.is_visible(),
        shown.as_deref().unwrap_or("none"),
        grip.is_focusable(),
        grip.accessible_role(),
    );
    let ok = grip.is_visible() && shown.as_deref() == Some(cursor) && !grip.is_focusable();
    check(screenshot, what, ok, &detail);
}

/// Prints `<PYTTY_SCREENSHOT stem>-check <what>: ok|FAIL (<detail>)`.
fn check(screenshot: Option<&std::path::Path>, what: &str, ok: bool, detail: &str) {
    let stem = stem(screenshot);
    let result = if ok { "ok" } else { "FAIL" };
    eprintln!("{stem}-check {what}: {result} ({detail})");
}

/// The texts of the shown labels under `widget` that Pango cuts short with "...".
fn cut_labels(widget: &gtk::Widget) -> Vec<String> {
    let mut cut = Vec::new();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if widget.is_mapped() {
            if let Some(label) = widget.downcast_ref::<gtk::Label>()
                && label.layout().is_ellipsized()
            {
                cut.push(label.text().into());
            }
            cut.extend(cut_labels(&widget));
        }
        child = widget.next_sibling();
    }
    cut
}

/// The labels of the items of a combo row with a string list.
fn combo_items(row: &adw::ComboRow) -> Vec<String> {
    let Some(model) = row.model() else {
        return Vec::new();
    };
    (0..model.n_items())
        .filter_map(|i| model.item(i).and_downcast::<gtk::StringObject>())
        .map(|item| item.string().into())
        .collect()
}

/// The labels of the items of a drop-down of strings.
fn drop_down_items(unit: &gtk::DropDown) -> Vec<String> {
    let Some(model) = unit.model() else {
        return Vec::new();
    };
    (0..model.n_items())
        .filter_map(|i| model.item(i).and_downcast::<gtk::StringObject>())
        .map(|item| item.string().into())
        .collect()
}

/// For `prefs-search`: whether the preferences window is open and its search is `open`
/// with the focus in the search entry, or closed; and what it is.
fn search_state(open: bool) -> (bool, String) {
    let Some(window) = preferences::debug_window() else {
        return (false, "no preferences window".to_owned());
    };
    let bar =
        find(window.upcast_ref(), &|w| w.is::<gtk::SearchBar>()).and_downcast::<gtk::SearchBar>();
    let searching = bar.is_some_and(|bar| bar.is_search_mode());
    let in_entry = gtk::prelude::GtkWindowExt::focus(&window)
        .and_then(|focus| focus.ancestor(gtk::SearchEntry::static_type()))
        .is_some();
    let ok = if open {
        searching && in_entry
    } else {
        !searching
    };
    (ok, format!("search={searching} focus-in-entry={in_entry}"))
}

/// The first widget under `root` (depth first) that `matches`.
fn find(root: &gtk::Widget, matches: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    let mut child = root.first_child();
    while let Some(widget) = child {
        if matches(&widget) {
            return Some(widget);
        }
        if let Some(found) = find(&widget, matches) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

/// The height of the top bars of `win` without the banner rows.
fn top_bars_height(win: &PyTTYWindow) -> i32 {
    let bars = find(win.upcast_ref(), &|w| w.is::<adw::ToolbarView>())
        .and_downcast::<adw::ToolbarView>()
        .map_or(0, |view| view.top_bar_height());
    bars - win.shown_banners().iter().map(|b| b.height()).sum::<i32>()
}

/// For `selected-tab`: whether all of the selected tab is in the visible part of the tab bar,
/// and where it is. `AdwTab` is not public; the selected one has the `SELECTED` state.
fn selected_tab(win: &PyTTYWindow) -> (bool, String) {
    let bar = &win.top_row().tab_bar;
    let selected = find(bar.upcast_ref(), &|w| {
        w.type_().name() == "AdwTab" && w.state_flags().contains(gtk::StateFlags::SELECTED)
    });
    let Some(bounds) = selected
        .filter(|tab| tab.is_mapped())
        .and_then(|tab| tab.compute_bounds(bar))
    else {
        return (false, "not shown".to_owned());
    };
    let view = win.tab_view();
    let position = view
        .selected_page()
        .map_or(0, |page| view.page_position(&page) + 1);
    let (left, right) = (bounds.x(), bounds.x() + bounds.width());
    (
        left >= 0.0 && right <= bar.width() as f32,
        format!(
            "tab {position} of {}: {left}..{right} of {}",
            view.n_pages(),
            bar.width()
        ),
    )
}

/// What `row` shows, for `prefs-shows`: its style classes as `.class`, then for each mapped
/// widget in it the text of a label, the icon name of an image and the tooltip, separated
/// by ` | `.
fn shown_text(row: &gtk::Widget) -> String {
    fn labels(widget: &gtk::Widget, out: &mut Vec<String>) {
        let mut child = widget.first_child();
        while let Some(widget) = child {
            if widget.is_mapped() {
                if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                    out.push(label.text().into());
                }
                if let Some(image) = widget.downcast_ref::<gtk::Image>() {
                    out.extend(image.icon_name().map(Into::into));
                }
                out.extend(widget.tooltip_text().map(Into::into));
                labels(&widget, out);
            }
            child = widget.next_sibling();
        }
    }
    let mut parts: Vec<String> = row.css_classes().iter().map(|c| format!(".{c}")).collect();
    labels(row, &mut parts);
    parts.join(" | ")
}

/// The pytty window that the core made last (not the hotkey window), for `in-newest`.
fn newest_window(app: &PyTTYApplication) -> Option<PyTTYWindow> {
    let quick = app.quick_window();
    let windows = app.pytty_windows().into_iter();
    let windows = windows.filter(|w| Some(w) != quick.as_ref());
    windows
        .filter(|w| w.id().is_some())
        .max_by_key(|w| w.id().map(|id| id.get()))
}

async fn exec(command: &str) {
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE;
    match gio::Subprocess::newv(&["sh".as_ref(), "-c".as_ref(), command.as_ref()], flags) {
        Ok(process) => match process.communicate_utf8_future(None).await {
            Ok((output, _)) => eprint!("{}", output.as_deref().unwrap_or_default()),
            Err(err) => eprintln!("PYTTY_DEBUG_SCRIPT: exec {command:?}: {err}"),
        },
        Err(err) => eprintln!("PYTTY_DEBUG_SCRIPT: exec {command:?}: {err}"),
    }
}

/// Frames rendered since the last call: how many, UI-thread time per frame (fill, render,
/// texture handoff) and the interval between a pane's consecutive frames while it keeps
/// rendering (its frame rate as seen on screen).
fn frame_stats() -> String {
    let frames = FRAMES
        .with_borrow_mut(|frames| frames.as_mut().map(std::mem::take))
        .unwrap_or_default();
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else {
        return "no frames\n".into();
    };
    let span = (last.1 + last.2).duration_since(first.1).as_secs_f64();
    let times: Vec<Duration> = frames.iter().map(|f| f.2).collect();
    let mut panes: Vec<PaneId> = frames.iter().map(|f| f.0).collect();
    panes.sort_unstable();
    panes.dedup();
    let intervals: Vec<Duration> = panes
        .iter()
        .flat_map(|pane| {
            let starts: Vec<Instant> = frames
                .iter()
                .filter(|f| f.0 == *pane)
                .map(|f| f.1)
                .collect();
            starts
                .windows(2)
                .map(|w| w[1] - w[0])
                .filter(|d| *d < MAX_FRAME_INTERVAL)
                .collect::<Vec<_>>()
        })
        .collect();
    format!(
        "frames {} from {} pane(s) in {span:.1} s ({:.0} per second)\nframe time {}\nframe interval {}\n",
        frames.len(),
        panes.len(),
        frames.len() as f64 / span.max(1e-3),
        percentiles(times),
        percentiles(intervals)
    )
}

fn percentiles(mut samples: Vec<Duration>) -> String {
    if samples.is_empty() {
        return "(none)".into();
    }
    samples.sort_unstable();
    let at =
        |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize].as_secs_f64() * 1e3;
    format!(
        "p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms",
        at(0.5),
        at(0.99),
        at(1.0)
    )
}

/// `\n` (sent as Enter, i.e. CR), `\t`, `\e` and `\\`; anything else stays as written.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('e') => out.push('\x1b'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Drag-selects between two cells of the focused pane through the core's mouse handling.
fn select(win: &PyTTYWindow, arg: &str) {
    let v: Vec<f64> = arg
        .split_whitespace()
        .filter_map(|v| v.parse().ok())
        .collect();
    let (Some(term), &[c1, r1, c2, r2]) = (win.focused_terminal(), v.as_slice()) else {
        return;
    };
    let ((cw, ch), padding) = term.cell_geometry();
    let at = |c: f64, r: f64| (padding + (c + 0.5) * cw, padding + (r + 0.5) * ch);
    let state = gtk::gdk::ModifierType::empty();
    let (x1, y1) = at(c1, r1);
    let (x2, y2) = at(c2, r2);
    term.send_mouse(MouseAction::Press, Some(MouseButton::Left), x1, y1, state);
    term.send_mouse(
        MouseAction::Motion,
        Some(MouseButton::Left),
        (x1 + x2) / 2.0,
        (y1 + y2) / 2.0,
        state,
    );
    term.send_mouse(MouseAction::Motion, Some(MouseButton::Left), x2, y2, state);
    term.send_mouse(MouseAction::Release, Some(MouseButton::Left), x2, y2, state);
}

/// One left-button event (`down`, `drag` or `up`) at a cell of the focused pane, through the
/// widget's mouse path; fractional and out-of-pane cells (negative, past the last row) allowed.
fn mouse(win: &PyTTYWindow, arg: &str) {
    let mut words = arg.split_whitespace();
    let action = match words.next() {
        Some("down") => MouseAction::Press,
        Some("drag") => MouseAction::Motion,
        Some("up") => MouseAction::Release,
        _ => return eprintln!("PYTTY_DEBUG_SCRIPT: mouse down|drag|up <col> <row>"),
    };
    let v: Vec<f64> = words.filter_map(|v| v.parse().ok()).collect();
    let (Some(term), &[col, row]) = (win.focused_terminal(), v.as_slice()) else {
        return eprintln!("PYTTY_DEBUG_SCRIPT: mouse down|drag|up <col> <row>");
    };
    let ((cw, ch), padding) = term.cell_geometry();
    term.send_mouse(
        action,
        Some(MouseButton::Left),
        padding + col * cw,
        padding + row * ch,
        gtk::gdk::ModifierType::empty(),
    );
}

/// Waits until no visible pane (in any window) has a frame pending for a few polls in a row
/// (panes in hidden tabs get no frame clock ticks until shown), at most [`SETTLE_MAX`].
async fn settle(_win: &PyTTYWindow) {
    let start = Instant::now();
    let mut quiet = 0;
    while quiet < SETTLE_POLLS {
        if start.elapsed() >= SETTLE_MAX {
            eprintln!(
                "PYTTY_DEBUG_SCRIPT: a frame is pending after {SETTLE_MAX:?} (a covered window?)"
            );
            return;
        }
        glib::timeout_future(POLL).await;
        let windows = PyTTYApplication::get()
            .map(|app| app.pytty_windows())
            .unwrap_or_default();
        let busy = windows
            .iter()
            .flat_map(PyTTYWindow::terminals)
            .any(|t| t.is_mapped() && t.frame_pending());
        quiet = if busy { 0 } else { quiet + 1 };
    }
}

async fn shot(win: &PyTTYWindow, path: &std::path::Path) {
    settle(win).await;
    if let Err(err) = save_png(win.upcast_ref(), path) {
        eprintln!("PYTTY_SCREENSHOT: {err}");
    }
    if let Some(prefs) = preferences::debug_window().filter(|p| p.is_mapped()) {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let path = path.with_file_name(format!("{stem}-preferences.png"));
        if let Err(err) = save_png(prefs.upcast_ref(), &path) {
            eprintln!("PYTTY_SCREENSHOT: {err}");
        }
    }
}

fn save_png(win: &gtk::Window, path: &std::path::Path) -> Result<(), String> {
    let (width, height) = (f64::from(win.width()), f64::from(win.height()));
    let paintable = gtk::WidgetPaintable::new(Some(win));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width, height);
    let node = snapshot.to_node().ok_or("empty snapshot")?;
    let renderer = win.renderer().ok_or("window has no renderer")?;
    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn unescape() {
        assert_eq!(super::unescape(r"ls\n"), "ls\r");
        assert_eq!(
            super::unescape(r"printf '\\e[1m\\n'\n"),
            "printf '\\e[1m\\n'\r"
        );
        assert_eq!(super::unescape(r"a\qb\"), "a\\qb\\");
    }
}
