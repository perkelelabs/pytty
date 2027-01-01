#if DEBUG || PYTTY_AUTOMATION
import AppKit
import Carbon.HIToolbox
import PyTTYModel
import PyTTYCore
import ScreenCaptureKit

/// Scripted smoke test for debug builds, driven by the PYTTY_DEBUG_SCRIPT environment
/// variable: one step per line, run in order once the app has launched.
///
///   core:<id>           perform a core action on the focused pane (core:split:right)
///   action:<selector>   send an action through the responder chain (action:toggleTabBar:)
///   type:<text>         key events for each character, typed literally
///   enter               press Return
///   escape              press Escape in the visible Find in All Panes panel, else in the
///                       visible command palette, else in the terminal window
///   ctrl:<letter>       a control key through the real key path (ctrl:c interrupts)
///   key:<chord>         a shortcut pressed and released (key:cmd+shift+i; cmd, shift, alt,
///                       ctrl and a letter or digit), dispatched as NSApplication dispatches
///                       a key equivalent: the window's performKeyEquivalent, then the main
///                       menu's (AppKit's own matching and dispatch), else the window's
///                       keyDown. The log (notifications:) gets "key <chord> press: <what
///                       happened>", from what the menu reports (see `shortcut`)
///   hold:<chord>        the same held down: the press, then three key repeats
///   chooser:<path>      the broadcast chooser a held shortcut opened, as text (rows, checked
///                       "(on)", "(disabled)"); empty when none is open. Smoke runs keep the
///                       menu instead of opening it
///   chooserrow:<title>  pick the chooser's row whose title contains this
///   ime:<text>          set IME marked text (preedit), as an input method would
///   commit:<text>       commit IME text (insertText), ending the composition
///   drag:<x1>,<y1>,<x2>,<y2>  left-drag in the focused pane (view points, top-left)
///   mouse:<down|drag|up>:<x>,<y>  one left-button event in the focused pane (view points,
///                       top-left; outside the pane allowed): a drag held across steps.
///                       Not a press at the window's edge: AppKit then waits for real
///                       events to tell a resize
///   hover:<x>,<y>       move the pointer there with Cmd held (link hover, view points)
///   cmdclick:<x>,<y>    Cmd-click there (opens the link; smoke runs log it)
///   click:<pane>:<fx>,<fy>  click pane <pane>'s terminal at that fraction of its size,
///                       through its window's hit testing (focuses what is under it)
///   native:<what>       a native tab bar gesture on the focused tab's window: tabout (Move
///                       Tab to New Window), merge (Merge All Windows), tofront (drag the
///                       focused tab to the first position), nexttab (click the next tab:
///                       AppKit shows it before the core selects it)
///   bar:<what>          the focused pane's title bar: pin (click its pin button),
///                       hover:<pane>:<fx>,<fy> (drag it over that pane, at a fraction of
///                       the pane's size; the drop highlight shows), drop:<pane>:<fx>,<fy>
///                       (drop it there), end (end the drag)
///   wheel:<lines>       a mouse wheel event over the focused pane (positive: up / history)
///   find:<pattern>      open the focused pane's find bar and search for the pattern
///   findclick           click in the field of the focused pane's find bar
///   findall:<pattern>   Find in All Panes
///   palette:<query>     the command palette with a query (snapshots capture it)
///   activity:<query>    the activity list with a query (snapshots capture it)
///   paletterows:<path>  the rows of the palette or the activity list: "title | subtitle |
///                       shortcut" per row ("-": none), "(disabled)" after a disabled row,
///                       "* " before the selected row and "  " before the others
///   paletteselect:<row> select that row of the palette (0 is the first), as the arrows do
///   pathquery:<text>    put the query in the field of the Insert Path list, as typing does
///   pathkey:<key>       press a key of the Insert Path list: tab, right, left, up, down,
///                       enter, escape, space (or any other key: x), with modifiers as in
///                       key: (shift+tab), as the panel gets it
///   pathrows:<path>     the Insert Path list: "shown true|false pane <pane, - when closed>",
///                       "folder <directory>", "query <query>", "size <w>x<h>" (the list's
///                       or the note's panel), "responder <class>" (the first responder of
///                       the list's panel; the field's
///                       editor is a _SystemTextFieldFieldEditor), then "reason <text>",
///                       "loading", "failed <text>" or a row per item ("* " before the
///                       selected one, a folder with "/" after it, the matched characters
///                       in [brackets])
///   apptype:<text>      like type:, through NSApp.sendEvent to the key window, as the window
///                       server delivers keys (a keyboard run, FocusPolicy.keyboard)
///   appkey:<key>        a key as pathkey: names it (escape, shift+tab, cmd+ctrl+i) through
///                       NSApp.sendEvent: key equivalents and the main menu, then the key window
///   appdown:<key> / apprepeat:<key> / appup:<key>  the same, only its press, one key repeat
///                       or its release, each to the window that is key then (a held key)
///   inputsource:<id>    select that input source of the system, enabled first
///                       (com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese: an input method
///                       that composes; only in a keyboard run); `inputsource:` selects the
///                       one from before the first such step again
///   focus:<path>        "active true|false", "key <class of the key window, none>",
///                       "responder pane <pane> | <class> | none" (its first responder),
///                       "window <id> selected <tab> order <index front to back>" each
///   findregex:<pattern> the same as a regular expression
///   settings:<section> open the Settings window at a section; snapshots then capture it
///                       (settings:close closes it and snapshots go back to the terminal)
///   window:<title>      snapshots capture the visible window with that title (window: resets)
///   setconfig:<key>=<literal>  edit a config option as the Settings window does
///   clip:<text>         put text on the clipboard
///   pbdump:<path>       write the clipboard's text to a file
///   resize:<w>x<h>      set the key window's content size in points
///   wait:<seconds>      pause; only for what is about time itself (prefer until:)
///   until:<condition>   pause until the condition holds, checked every 50 ms; after
///                       20 s the run fails (exit status 5, the condition and the focused
///                       pane's screen on stderr). Conditions: prompt (the focused pane
///                       drew its first text, the shell's prompt), text:<text> (the focused
///                       pane's screen, as ax: writes it, contains the text), panes:<n> (n
///                       panes, each drew its prompt), windows:<n> (n core windows, the
///                       hotkey panel's included), tabs:<n> (the focused pane's window has
///                       n tabs), log:<text> (a line of what notifications: writes contains
///                       the text), logs:<n>:<text> (n such lines or more), sheet:<text>
///                       (a sheet on a window has a text that contains it), nosheet (no
///                       window has a sheet), agents:<n> (the agents list of the focused
///                       window has n rows), palette:<text> (a row of the palette or
///                       the activity list has a title or subtitle that contains it),
///                       nopalette:<text> (no row has), path:<text> (a row of the Insert
///                       Path list has a name that contains it; path: any row), key:<class>
///                       (the app is active and its key window is of that class: a keyboard
///                       run, after smoke.sh activated it). A script that
///                       starts with until:
///                       starts at once, not after the usual 1 s
///   snapshot:<path>     PNG of the key window with its sheet, in full screen the whole
///                       screen with AppKit's bar of the title and the tabs (the app captures
///                       its own windows, so no Screen Recording permission is needed)
///   appearance:<dark|light>  the app's appearance (empty: the system's)
///   layout:<path>       append the core's windows and tabs (with native tab bar order), and
///                       each window's spaces (id, name, tab ids), the space on screen and
///                       its sidebar (shown, saved width, shown width, the tab that hosts it),
///                       and each pane on screen (frames, title bar, grid, the address of
///                       its view, title)
///   windowinfo:<path>   each visible window's frame, full screen state, macOS Space and screen, and the
///                       frame of the indicator of a key sequence that waits
///   sidebar:<path>      the rows of the sidebar of the focused window: for each machine
///                       (none with only this computer) machine | name | connection | current |
///                       selected | accessible label; then for each space number | title |
///                       state | current | selected (navigation mode; "selected out of view"
///                       while the row is not all in view) | accessible label; then each row of the
///                       agents list: agent | heading | subtitle | state | current | selected |
///                       accessible label | tool tip (its lines joined with " / "), or
///                       "agents none" while it shows "No agents"
///   sidebarclick:<n>    click row n (from 1) of that sidebar: mouse events to its window,
///                       which hit-tests them
///   machineclick:<n>    the same on row n of its machines list
///   agentclick:<n>      the same on row n of its agents list
///   sidebarmenu:<n>:<path>  the menu of row n (what a right click on it gets): its items,
///                       "(disabled)" after a dimmed one
///   sidebarpick:<n>:<title>  choose that item of the menu of row n
///   sidebardrag:<from>:<to>  drag row <from> onto row <to> (rows from 1), as sidebarclick
///   agentmenu:<n>:<path> / agentpick:<n>:<title>  the same on row n of the agents list; an
///                       item of a submenu is "<submenu> > <title>", and the pick
///                       takes the start of it
///   agentdrag:<n>:<space>  drag row <n> of the agents list onto row <space> of the spaces
///   agenthold:<n>:<space>  the same without the release (a snapshot then shows the drag)
///   agentdrop:<n>:<space>  the release of agenthold
///   agentdraginfo:<path>   what the drag shows: its picture, the dimmed rows, the target
///   sidebarwidth:<pt>   drag the grip of the sidebar to <pt> from the left edge
///   notifications:<path> notifications posted and URLs or files opened so far (smoke runs log
///                       instead)
///   screens:start       record the text of every frame each pane presents from now on
///   screens:<path>      stop recording and write it: per frame "pane <n> frame <ns>" (when it
///                       was presented), then a "|<text>" line per row (what the pane showed)
///   windows:<path>      every window AppKit still has: address, class, visible, controller
///   texts:<path>        the text fields of each visible window: a "window <class> title <t>"
///                       line, then a "text <value>" line per field (the About panel)
///   ax:<path>           the focused pane's accessibility attributes (what VoiceOver reads)
///   searches:<path>     every pane with a search (Find or Find in All Panes) and its matches
///   waitfile:<path>     pause until the file exists (e.g. a shell command finished), 300 s max
///   corefocus           tell the core every window has focus (cursor blink, focus reports)
///                       without making any window key
///   mark:<path>         create the file (lets an outside script time things)
///   mem:<path>          append "<label> footprint_mb resident_mb threads windows" (label
///                       after a space)
///   latency:<n>:<path> input latency on the focused pane (scripts/latency.sh): n times type
///                       "x" after a random 40-140 ms, wait for the frame showing its echo to
///                       reach the display, erase it with DEL; appends "built_ms shown_ms"
///                       lines (key event to frame built, to frame on screen) to the file
///   launch:<path>       waits (3 s max) for the first pane's prompt to be on screen, then
///                       writes the launch milestones as "name ms" lines, ms after the
///                       process started (scripts/bench.sh)
///   newpane:<id>:<path> performs core action <id> (new_tab, split:right, new_window) and
///                       waits (3 s max) for the new pane's prompt on screen; appends "<id>"
///                       and ms after the action for each milestone of the new pane ("-": not
///                       within 3 s)
///   switch:<id>:<path>  performs core action <id> (previous_tab) and waits for the pane
///                       focused then to render a frame; appends "<id> rendered=ms
///                       on_screen=ms"
///   scroll:<pt>:<n>:<path>  n trackpad scroll events of <pt> points each, one per display
///                       refresh, over the focused pane; appends frames per event and the
///                       intervals between frames rendered and between frames on screen
///   wakedraw:<0|1>      whether an idle pane draws as soon as it wakes (PYTTY_WAKE_DRAW)
///   stats:<path>        append and reset the render thread's per-tick draw cost
///   menu:<path>         the menu bar (titles, shortcuts, enabled state) as text
///   import:iterm2       the Import from iTerm2 window (snapshots capture it; reads
///                       PYTTY_ITERM2_DIR, which smoke.sh sets to the test fixture)
///   import:offer        the first-launch offer as a sheet on the terminal window
///   import:details      open "Show details" (import:skipped: the Not Imported table)
///   import:apply        click Import (writes into PYTTY_CONFIG)
///   options:<path>      what the Settings window shows: its tabs, the hotkey problem, the
///                       installed editors, and each option of the selected tab (value,
///                       choices, note), and the option that a page last led to, with the
///                       number of leads; `settings:` with no section selects General. On the
///                       Profiles tab (`settings:profiles`): the profiles, the selected one
///                       and its fields
///   problem:<path>      the config banner: its text, whether each terminal window and the
///                       hotkey panel has it, the labels of its two buttons
///   bannerfix / bannermore  press the fix / second button of a terminal window's banner
///   alert:<path>        the sheet of a window (the one that asks before a fix, a program
///                       that did not start): its texts and buttons
///   alertpress:<title>  press that button of the sheet
///   alertfield:<text>   type text into the text field of the sheet (Rename Space)
///   problems:<path>     the rows of the Problems page (title | fix label)
///   settingssearch:<query>  type the query into the search field of the Settings sidebar
///                       (empty: clear it)
///   settingsrows:<path> the rows the Settings sidebar shows: "page <id> | <title>", or for a
///                       result of the search "option <key> | <title> | <section>"
///   settingsrow:<n>     click row n of the Settings sidebar
///   settingskey:<escape|up>  press the key in the list of the Settings sidebar
///   problemfix:<n>      press the fix button of row n of the Problems page
///   record:<shortcut>   click the shortcut recorder of the Settings page shown and press the
///                       keys (record:alt+a; record:escape cancels, record:backspace clears)
///   recordshortcut:<shortcut>  the same with the first Add Shortcut recorder of the Keyboard
///                       Shortcuts page, whose first recorder is the one of the prefix
///   recordsequence:<shortcut> <shortcut>  the same with the first recorder of a key sequence
///                       (Add Sequence on the Keyboard Shortcuts page) and two keys
///   pick:<title>        choose the item with that title in the first pop-up button of the
///                       Settings page shown that has it (pick:Vim), through its open menu
///   field:<text>        type text into the first editable field of the Settings page shown
///                       and press Return (field:nosuch {path})
///   choose:<path>       click the button right of that field ("Choose…" of the editor); the
///                       Open panel is skipped and returns the path
///   openpanel:<path>    the next Open panel of the Settings is skipped and returns the path
///                       (ui-ax presses the button)
///   hotkey              toggle the hotkey window
///   quit             quit and end the programs in the panes (`quit_and_end_programs`), so
///                       a run leaves none behind
///   quit:keep           quit as the user does (`quit`): with `[restore] processes` the
///                       programs keep running for the next run with the same state directory
enum DebugAutomation {
    static func runIfRequested() {
        guard let script = ProcessInfo.processInfo.environment["PYTTY_DEBUG_SCRIPT"] else { return }
        // Leading indentation is ignored; trailing spaces are kept (they may be typed).
        let steps = script.split(separator: "\n").map { String($0.drop(while: \.isWhitespace)) }.filter { !$0.isEmpty }
        // Let the first window and its shell come up, unless the script waits for what it needs.
        run(steps[...], after: steps.first?.hasPrefix("until:") == true ? 0 : 1.0)
    }

    private static func run(_ steps: ArraySlice<String>, after delay: Double) {
        guard let step = steps.first else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
            let next = { run(steps.dropFirst(), after: 0) }
            // Steps that wait for something call `next` when they are done.
            let (verb, arg) = split(step)
            switch verb {
            case "latency":
                // Runs on its own timers.
                let parts = arg.split(separator: ":", maxSplits: 1)
                guard parts.count == 2, let count = Int(parts[0]), let view = focusedView else {
                    NSLog("pytty debug: bad step \(step)")
                    return next()
                }
                measureLatency(view, remaining: count, path: String(parts[1]), done: next)
            case "waitfile":
                poll(timeout: 300, until: { FileManager.default.fileExists(atPath: arg) }, then: next)
            case "until":
                guard let condition = condition(arg) else {
                    NSLog("pytty debug: bad step \(step)")
                    return next()
                }
                waitUntil(timeout: untilTimeout, condition) { held in
                    if held { return next() }
                    let screen = focusedView?.accessibilityValue() as? String ?? "(no focused pane)"
                    FileHandle.standardError.write(Data(
                        "pytty debug: FAIL, \(step) did not hold within \(Int(untilTimeout)) s; the focused pane shows:\n\(screen)\n".utf8))
                    exit(5)
                }
            case "launch":
                awaitPrompt({ windows.allViews.first }) {
                    writeLaunchTimeline(to: arg)
                    next()
                }
            case "newpane":
                let (action, path) = splitLast(arg)
                measureNewPane(action, path: path, done: next)
            case "switch":
                let (action, path) = splitLast(arg)
                measureSwitch(action, path: path, done: next)
            case "snapshot":
                snapshot(to: arg, done: next)
            case "scroll":
                let parts = arg.split(separator: ":", maxSplits: 2)
                guard parts.count == 3, let points = Double(parts[0]), let count = Int(parts[1]),
                      let view = focusedView else {
                    NSLog("pytty debug: bad step \(step)")
                    return next()
                }
                measureScroll(view, points: points, count: count, path: String(parts[2]), done: next)
            default:
                // The events of the step before reach the main thread through a queue, which can
                // be behind on a slow machine: a step sees the app after them, as the user does.
                if windows.core.delegate != nil { windows.core.poll() }
                run(steps.dropFirst(), after: perform(step))
            }
        }
    }

    /// `verb:arg` (the argument may contain more colons).
    private static func split(_ step: String) -> (String, String) {
        step.firstIndex(of: ":").map { (String(step[..<$0]), String(step[step.index(after: $0)...])) } ?? (step, "")
    }

    /// `action:path` where the action may contain colons (`split:right`).
    private static func splitLast(_ arg: String) -> (String, String) {
        arg.lastIndex(of: ":").map { (String(arg[..<$0]), String(arg[arg.index(after: $0)...])) } ?? (arg, "")
    }

    /// Checks `condition` every 50 ms until it holds or `timeout` seconds passed, then runs
    /// `then`. (Timing steps read their times from the renderer, so polling adds no error.)
    private static func poll(timeout: Double, until condition: @escaping () -> Bool, then: @escaping () -> Void) {
        waitUntil(timeout: timeout, condition) { _ in then() }
    }

    /// Checks `condition` every 50 ms; `done(true)` once it holds, `done(false)` when
    /// `timeout` seconds passed first.
    private static func waitUntil(timeout: Double, _ condition: @escaping () -> Bool, done: @escaping (Bool) -> Void) {
        let limit = Date().addingTimeInterval(timeout)
        func check() {
            if condition() { return done(true) }
            if Date() >= limit { return done(false) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05, execute: check)
        }
        check()
    }

    /// How long an `until:` step waits before it fails the run: long enough for a loaded VM.
    private static let untilTimeout = 20.0

    /// The condition of an `until:` step, nil for one it does not know.
    private static func condition(_ arg: String) -> (() -> Bool)? {
        let (kind, value) = split(arg)
        let count = Int(value)
        switch kind {
        case "prompt":
            return { (focusedView?.timeline?.content_render ?? 0) > 0 }
        case "text":
            return { (focusedView?.accessibilityValue() as? String)?.contains(value) == true }
        case "panes":
            guard let count else { return nil }
            return {
                let views = windows.allViews
                return views.count == count && views.allSatisfy { ($0.timeline?.content_render ?? 0) > 0 }
            }
        case "windows":
            guard let count else { return nil }
            return { windows.groups.count == count }
        case "tabs":
            guard let count else { return nil }
            return {
                guard let view = focusedView, let group = windows.group(of: view.pane) else { return false }
                return group.layout?.tabs.count == count
            }
        case "log":
            return { windows.attention.smokeLog.contains { $0.contains(value) } }
        case "logs":
            let (n, text) = split(value)
            guard let n = Int(n) else { return nil }
            return { windows.attention.smokeLog.filter { $0.contains(text) }.count >= n }
        case "nosheet":
            return { NSApp.windows.allSatisfy { $0.attachedSheet == nil } }
        case "updatebanner":
            return { windows.updateNotice != nil }
        case "noupdatebanner":
            return { windows.updateNotice == nil }
        case "agents":
            guard let count else { return nil }
            return { focusedGroup?.sidebar.agentRows.filter { $0.data?.isHeading == false }.count == count }
        case "key":
            // The window that has the keyboard, by its class (a keyboard run).
            return { NSApp.isActive && NSApp.keyWindow.map { "\(Swift.type(of: $0))" == value } == true }
        case "palette", "nopalette":
            return {
                AppDelegate.shared.palette.model.items.contains { $0.title.contains(value) || $0.subtitle.contains(value) }
                    == (kind == "palette")
            }
        case "path":
            return {
                guard case let .ready(rows) = windows.insertPath?.model.list else { return false }
                return rows.contains { value.isEmpty || $0.name.contains(value) }
            }
        case "sheet":
            return {
                NSApp.windows.lazy.compactMap(\.attachedSheet).contains { sheet in
                    subviews(of: NSTextField.self, in: sheet).contains { $0.stringValue.contains(value) }
                }
            }
        default:
            return nil
        }
    }

    private static var windows: TerminalWindows { AppDelegate.shared.windows }

    /// The focused pane as the core sees it (key window first, else the frontmost core
    /// window), so steps work even when the app was not activated.
    private static var focusedView: TerminalView? {
        let groups = windows.groups.values
        let group = (aimAtHotkeyWindow ? windows.groups[AppDelegate.shared.hotkeyCoreWindow] : nil)
            ?? groups.first(where: \.hasKeyWindow)
            ?? NSApp.orderedWindows.lazy.compactMap { w in groups.first { $0.tabWindows.contains(w) } }.first
            ?? groups.first
        return group?.focusedPane.flatMap(windows.view(for:))
    }

    /// The window of the focused pane.
    private static var focusedGroup: WindowGroup? { focusedView.flatMap { windows.group(of: $0.pane) } }

    /// `target:hotkey` aims the steps that type at the hotkey panel, `target:default` back.
    private static var aimAtHotkeyWindow = false

    /// Where a window's pinned pane is: the tab window holding its view (it must be the one
    /// on screen), the view's frame in that window (top-left origin), the pane with the
    /// core's focus, the first responder and the zoomed panes. One `layout:` line.
    private static func describePinned(_ pinned: PaneID, in group: WindowGroup, _ layout: WindowLayout) -> String {
        let view = windows.view(for: pinned)
        let window = view?.window
        let shown = window.flatMap(windows.tabID(of:)).map { "\($0)" } ?? "-"
        let selected = (group.activeWindow?.tabGroup?.selectedWindow ?? group.activeWindow).flatMap(windows.tabID(of:))
        var frame = "-"
        if let view, let content = window?.contentView {
            frame = "\(describeFrame(view)) of \(Int(content.bounds.width))x\(Int(content.bounds.height))"
        }
        let responder = (group.activeWindow?.firstResponder as? TerminalView).map { "\($0.pane)" } ?? "-"
        let zoomed = layout.tabs.map { $0.zoomRoot.map { "\($0)" } ?? "-" }
        return "  pinned \(pinned) in tab \(shown) selected \(selected.map { "\($0)" } ?? "-") frame \(frame) "
            + "focus \(layout.active.map { "\($0.focused)" } ?? "-") responder \(responder) zoomed \(zoomed)\n"
    }

    /// A view's frame in its window's content view, top-left origin: "x,y WxH".
    private static func describeFrame(_ view: NSView) -> String {
        guard let content = view.window?.contentView else { return "-" }
        let r = view.convert(view.bounds, to: content)
        let y = content.isFlipped ? r.minY : content.bounds.height - r.maxY
        return "\(Int(r.minX.rounded())),\(Int(y.rounded())) \(Int(r.width.rounded()))x\(Int(r.height.rounded()))"
    }

    /// The panes of a window's tab on screen, one `layout:` line each: the pane's frame
    /// (title bar included), its bar's height (0: none), pin button (on, off, none), the
    /// terminal's frame and grid, and the title the bar shows.
    private static func describePanes(of group: WindowGroup, _ layout: WindowLayout) -> String {
        guard let tab = layout.active else { return "" }
        let (own, dock) = tab.visible(pinned: layout.pinned)
        return (own.panes + (dock?.root.panes ?? [])).compactMap { pane in
            guard let view = windows.view(for: pane), let frame = view.paneView else { return nil }
            let pin = frame.pinButton.map { $0.isHidden ? "none" : $0.accessibilityValue() as? String ?? "?" } ?? "none"
            let grid = view.metrics.map { "\($0.cols)x\($0.rows)" } ?? "-"
            return "  \(pane) frame \(describeFrame(frame)) bar \(Int(frame.barDisplayHeight)) pin \(pin) "
                + "terminal \(describeFrame(view)) grid \(grid) view \(Unmanaged.passUnretained(view).toOpaque()) "
                + "title \(frame.title.debugDescription)\n"
        }.joined()
    }

    /// `bar:<what>`: a pane's title bar. `pin` clicks the focused pane's pin button;
    /// `hover:<pane>:<fx>,<fy>` drags the focused pane's bar over pane <pane> at that
    /// fraction of its size (the drop highlight shows), `drop:<pane>:<fx>,<fy>` drops it
    /// there, `end` ends a drag without dropping. Real drag sessions follow the real
    /// pointer, so these call what the dragging destination calls.
    private static func bar(_ arg: String) {
        guard let source = focusedView else { return }
        let parts = arg.split(separator: ":").map(String.init)
        windows.allViews.forEach { $0.paneView?.endDrop() }
        switch parts.first {
        case "pin":
            guard let button = source.paneView?.pinButton, !button.isHidden else {
                return windows.smokeLog("bar: \(source.pane) has no pin button")
            }
            button.performClick(nil)
        case "hover", "drop":
            let at = parts.count == 3 ? parts[2].split(separator: ",").compactMap { Double($0) } : []
            guard at.count == 2, let raw = UInt64(parts[1]), let target = windows.view(for: PaneID(raw))?.paneView else { return }
            let point = NSPoint(x: target.bounds.width * at[0], y: target.bounds.height * at[1])
            guard let side = target.proposeDrop(of: source.pane, at: point) else {
                return windows.smokeLog("bar: \(source.pane) on \(target.terminal.pane) rejected")
            }
            let highlight = target.dropHighlightFrame.map { "\(Int($0.minX)),\(Int($0.minY)) \(Int($0.width))x\(Int($0.height))" } ?? "-"
            windows.smokeLog("bar: \(parts[0]) \(source.pane) on \(target.terminal.pane) \(side) highlight \(highlight)")
            if parts[0] == "drop" { target.drop(source.pane, at: point) }
        default: break
        }
    }

    private static var targetWindow: NSWindow? {
        focusedView?.window ?? NSApp.keyWindow ?? NSApp.orderedWindows.first(where: \.isVisible)
    }

    /// Runs one step; returns how long to wait before the next.
    private static func perform(_ step: String) -> Double {
        let (verb, arg) = split(step)
        switch verb {
        case "core":
            guard let view = focusedView else {
                // No terminal: what the menu would do (AppDelegate handles new_window).
                let item = NSMenuItem()
                item.representedObject = arg
                AppDelegate.shared.performCoreAction(item)
                break
            }
            view.core.perform(arg, pane: view.pane)
        case "action":
            if !NSApp.sendAction(NSSelectorFromString(arg), to: nil, from: nil) {
                NSLog("pytty debug: no responder for \(arg)")
            }
        case "type":
            type(arg)
        case "apptype":
            type(arg, app: true)
        case "appkey", "appdown", "apprepeat", "appup":
            // As the window server delivers a key to the app: key equivalents (the key window,
            // the main menu), then the key window.
            let type: NSEvent.EventType = verb == "appup" ? .keyUp : .keyDown
            guard let window = NSApp.keyWindow,
                  let event = keyEvent(type, arg, in: window, isARepeat: verb == "apprepeat") else {
                windows.smokeLog("\(verb): \(arg) not sent (no key window or no such key)")
                break
            }
            NSApp.sendEvent(event)
            // AppKit delivers no key-up while Command is down.
            if verb == "appkey", !event.modifierFlags.contains(.command), let up = keyEvent(.keyUp, arg, in: window) {
                NSApp.sendEvent(up)
            }
        case "inputsource":
            if arg.isEmpty, let previous = inputSourceBefore {
                selectInputSource(previous)
            } else if !arg.isEmpty {
                inputSourceBefore = inputSourceBefore ?? KeyboardLayout.id
                selectInputSource(arg)
            }
        case "focus":
            // Who has the keyboard: the app active or not, the key window, its first responder.
            let key = NSApp.keyWindow
            let responder = (key?.firstResponder as? TerminalView).map { "pane \($0.pane)" }
                ?? key?.firstResponder.map { "\(Swift.type(of: $0))" } ?? "none"
            // Then for each window the selected native tab and its place in the stacking order.
            let ordered = NSApp.orderedWindows
            let selected = windows.groups.values.sorted { $0.id < $1.id }.compactMap { group -> String? in
                guard let tab = group.tabWindows.first, let window = tab.tabGroup?.selectedWindow ?? Optional(tab) else { return nil }
                return "window \(group.id) selected \(windows.tabID(of: window).map { "\($0)" } ?? "-")"
                    + " order \(ordered.firstIndex(of: window).map { "\($0)" } ?? "-")\n"
            }
            let out = "active \(NSApp.isActive)\nkey \(key.map { "\(Swift.type(of: $0))" } ?? "none")\nresponder \(responder)\n"
                + selected.joined()
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "enter":
            type("\n")
        case "escape":
            let panels = [windows.globalFind.window, AppDelegate.shared.palette.window]
            type("\u{1b}", in: panels.compactMap { $0 }.first(where: \.isVisible))
        case "ctrl":
            ctrl(arg)
        case "key":
            shortcut(arg, repeats: 0)
        case "hold":
            shortcut(arg, repeats: 3)
        case "chooser":
            // The rows as the menu has them (not validated again, as `menu:` does).
            let rows = (windows.smokeChooser?.items ?? []).map { item in
                item.isSeparatorItem ? "---"
                    : item.title + (item.isEnabled ? "" : " (disabled)") + (item.state == .on ? " (on)" : "")
            }
            try? rows.map { $0 + "\n" }.joined().write(toFile: arg, atomically: true, encoding: .utf8)
        case "chooserrow":
            guard let menu = windows.smokeChooser,
                  let index = menu.items.firstIndex(where: { $0.title.contains(arg) }) else {
                windows.smokeLog("chooserrow: no row \(arg)")
                break
            }
            windows.smokeChooser = nil
            menu.performActionForItem(at: index)
        case "ime":
            focusedView?.setMarkedText(arg, selectedRange: NSRange(location: arg.utf16.count, length: 0),
                                       replacementRange: NSRange(location: NSNotFound, length: 0))
        case "commit":
            focusedView?.insertText(arg, replacementRange: NSRange(location: NSNotFound, length: 0))
        case "drag":
            let v = arg.split(separator: ",").compactMap { Double($0) }
            if v.count == 4, let view = focusedView { drag(view, from: NSPoint(x: v[0], y: v[1]), to: NSPoint(x: v[2], y: v[3])) }
        case "mouse":
            let (kind, at) = split(arg)
            let v = at.split(separator: ",").compactMap { Double($0) }
            let types: [String: NSEvent.EventType] = ["down": .leftMouseDown, "drag": .leftMouseDragged, "up": .leftMouseUp]
            guard v.count == 2, let type = types[kind], let view = focusedView else {
                NSLog("pytty debug: bad step \(step)")
                break
            }
            sendMouse(type, to: view, at: NSPoint(x: v[0], y: v[1]))
        case "hover":
            let v = arg.split(separator: ",").compactMap { Double($0) }
            guard v.count == 2, let view = focusedView else { break }
            let p = view.pixelPosition(of: NSPoint(x: v[0], y: v[1]))
            view.lastPointer = p
            view.updateHover(commandHeld: true)
            let link = AppDelegate.shared.core.setHover(view.pane, at: p, held: true)
            windows.attention.smokeLog.append("hover \(p) link \(link) pointer \(view.pointerShape() == .pointingHand ? "hand" : "other")")
        case "cmdclick":
            let v = arg.split(separator: ",").compactMap { Double($0) }
            guard v.count == 2, let view = focusedView else { break }
            click(view, at: NSPoint(x: v[0], y: v[1]), modifiers: .command)
        case "click":
            let parts = arg.split(separator: ":")
            let at = parts.count == 2 ? parts[1].split(separator: ",").compactMap { Double($0) } : []
            guard at.count == 2, let raw = UInt64(parts[0]), let view = windows.view(for: PaneID(raw)) else {
                NSLog("pytty debug: bad step \(step)")
                break
            }
            click(view, at: NSPoint(x: view.bounds.width * at[0], y: view.bounds.height * at[1]))
        case "wheel":
            guard let view = focusedView, let window = view.window, let lines = Int32(arg),
                  let cg = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1,
                                   wheel1: lines, wheel2: 0, wheel3: 0) else { break }
            cg.location = window.convertPoint(toScreen: view.convert(NSPoint(x: 50, y: 50), to: nil))
            if let event = NSEvent(cgEvent: cg) { view.scrollWheel(with: event) }
        case "native":
            guard let window = targetWindow else { break }
            switch arg {
            case "tabout": window.moveTabToNewWindow(nil)
            case "merge": window.mergeAllWindows(nil)
            case "nexttab":
                // A click on the next native tab: AppKit shows it, then tells its delegate.
                guard let tabs = window.tabbedWindows, let at = tabs.firstIndex(of: window) else { break }
                let next = tabs[(at + 1) % tabs.count]
                window.tabGroup?.selectedWindow = next
                (next.windowController as? TabWindowController)?.windowDidBecomeKey(
                    Notification(name: NSWindow.didBecomeKeyNotification, object: next))
            case "tofront":
                if let first = window.tabbedWindows?.first, first !== window {
                    window.tabGroup?.removeWindow(window)
                    first.addTabbedWindow(window, ordered: .below)
                }
            default: NSLog("pytty debug: unknown native gesture \(arg)")
            }
        case "bar":
            bar(arg)
        case "palette":
            let palette = AppDelegate.shared.palette
            palette.show(over: targetWindow)
            palette.model.query = arg
            palette.model.items = AppDelegate.shared.core.paletteItems(arg)
            snapshotOverride = palette.window
        case "activity":
            // The activity list with `arg` in its field; `paletterun` goes to the selected pane.
            let palette = AppDelegate.shared.palette
            palette.show(over: targetWindow, activity: true)
            palette.model.query = arg
            palette.model.items = AppDelegate.shared.core.activityItems(arg)
            snapshotOverride = palette.window
        case "paletterun":
            // Return in the palette: runs the selected row (the key goes to the pane in a smoke run).
            AppDelegate.shared.palette.run(nil)
        case "paletterows":
            let model = AppDelegate.shared.palette.model
            let out = model.items.enumerated().map { index, item in
                (index == model.selection ? "* " : "  ") + "\(item.title) | \(item.subtitle) | \(item.shortcut ?? "-")"
                    + (item.enabled ? "" : " (disabled)") + "\n"
            }.joined()
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "paletteselect":
            AppDelegate.shared.palette.model.selection = Int(arg) ?? 0
        case "pathquery":
            windows.insertPath?.filter(arg)
        case "pathkey":
            // As a keyboard sends the key; the panel takes the keys of the list before the field.
            guard let panel = windows.insertPath?.panel, panel.isVisible else {
                windows.smokeLog("pathkey: no Insert Path list")
                break
            }
            if let event = keyEvent(.keyDown, arg, in: panel) { panel.sendEvent(event) }
        case "pathrows":
            let list = windows.insertPath
            var out = "shown \(list?.shown?.isVisible == true) pane \(list?.pane.map { "\($0)" } ?? "-")\n"
            if let model = windows.insertPath?.model, let panel = list?.panel {
                let window = list?.shown ?? panel
                out += "folder \(model.directory)\nquery \(model.query)\n"
                out += "size \(Int(window.frame.width))x\(Int(window.frame.height))\n"
                out += "responder \(panel.firstResponder.map { "\(Swift.type(of: $0))" } ?? "none")\n"
                switch (model.reason, model.list) {
                case let (reason?, _): out += "reason \(reason)\n"
                case (nil, .loading): out += "loading\n"
                case let (nil, .failed(text)): out += "failed \(text)\n"
                case let (nil, .ready(rows)):
                    for (index, row) in rows.enumerated() {
                        let name = row.name.unicodeScalars.enumerated().map { i, ch in
                            row.matched.contains(i) ? "[\(ch)]" : "\(ch)"
                        }.joined()
                        out += (index == model.selection ? "* " : "  ") + name + (row.folder ? "/" : "") + "\n"
                    }
                }
            }
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "findall":
            let find = windows.globalFind
            find.show()
            find.model.pattern = arg
            find.search()
        case "find", "findregex":
            guard let view = focusedView else { break }
            view.showFindBar()
            view.findBar?.setOptions(regex: verb == "findregex", caseSensitive: false)
            view.findBar?.pattern = arg
        case "findclick":
            // A click in the field of the focused pane's find bar, through the window.
            guard let field = focusedView?.findBar?.field, !field.isHiddenOrHasHiddenAncestor else {
                windows.smokeLog("findclick: no find bar")
                break
            }
            click(field, at: NSPoint(x: field.bounds.midX, y: field.bounds.midY))
        case "findbar":
            // The focused pane's find bar: its frame in the pane (points), its opacity, the
            // controls that show and whether the core says the match is under it.
            guard let view = focusedView else { break }
            var out = "pane \(view.bounds.width)x\(view.bounds.height)\n"
            if let bar = view.findBar, !bar.isHidden {
                let shown = bar.controls.filter { !$0.0.isHidden }.map { "\($0.1)" }.joined(separator: ",")
                out += "bar \(bar.frame.minX),\(bar.frame.minY) \(bar.frame.width)x\(bar.frame.height)\n"
                out += "count \(bar.countText)\nalpha \(bar.alphaValue)\ncontrols \(shown)\n"
                out += "covered \(pytty_app_search_match_covered(windows.core.handle, view.pane.raw))\n"
            } else {
                out += "closed\n"
            }
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "settings":
            let settings = AppDelegate.shared.settingsWindow
            if arg == "close" {
                settings.window?.close()
                snapshotOverride = nil
            } else {
                settings.show()
                settings.select(section: arg)
                snapshotOverride = settings.window
            }
        case "window":
            snapshotOverride = arg.isEmpty ? nil : NSApp.windows.first { $0.isVisible && $0.title == arg }
        case "setconfig":
            guard let eq = arg.firstIndex(of: "=") else { break }
            AppDelegate.shared.settingsWindow.model.set(String(arg[..<eq]), String(arg[arg.index(after: eq)...]))
        case "clip":
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(arg.replacingOccurrences(of: "\\n", with: "\n"), forType: .string)
        case "pbdump":
            try? (NSPasteboard.general.string(forType: .string) ?? "").write(toFile: arg, atomically: true, encoding: .utf8)
        case "resize":
            let parts = arg.split(separator: "x").compactMap { Double($0) }
            if parts.count == 2 { targetWindow?.setContentSize(NSSize(width: parts[0], height: parts[1])) }
        case "wait":
            return Double(arg) ?? 0.5
        case "appearance":
            NSApp.appearance = arg.isEmpty ? nil : NSAppearance(named: arg == "dark" ? .darkAqua : .aqua)
        case "layout":
            var out = "---\n"
            for group in windows.groups.values.sorted(by: { $0.id < $1.id }) {
                // A pinned pane is listed on its own line, not in every tab.
                let titles = group.layout?.tabs.map { tab in
                    tab.root.panes.filter { group.layout?.pinned.contains($0) != true }.map { "\($0)" }.joined(separator: "+")
                } ?? []
                let native = group.tabWindows.first?.tabbedWindows?.compactMap(windows.tabID(of:)) ?? []
                out += "window \(group.id): core tabs \(group.layout?.tabs.map(\.id) ?? []) panes \(titles) "
                    + "active \(group.layout?.activeTab ?? -1) native \(native) focus \(group.focusedPane.map { "\($0)" } ?? "-") "
                    + "responder \((group.activeWindow?.firstResponder as? TerminalView).map { "\($0.pane)" } ?? "-")\n"
                if let layout = group.layout {
                    for pane in layout.pinned { out += describePinned(pane, in: group, layout) }
                }
                if let spaces = group.spaces {
                    let list = spaces.spaces.map { "\($0.id):\($0.name.debugDescription):\($0.tabs)" }.joined(separator: " ")
                    let host = group.sidebar.window.flatMap(windows.tabID(of:)).map { "\($0)" } ?? "-"
                    let shown = group.activeWindow.flatMap { $0.windowController as? TabWindowController }?.shownSidebarWidth ?? 0
                    out += "  spaces \(list) shown \(spaces.active) sidebar \(group.sidebarWidth != nil)/"
                        + "\(Int(group.core.sidebarWidth(group.id))) width \(Int(shown)) host tab \(host)\n"
                }
                if let zoom = group.layout?.active?.zoomRoot {
                    out += "  zoom \(zoom)\n"
                }
                if let layout = group.layout { out += describePanes(of: group, layout) }
            }
            if let handle = FileHandle(forWritingAtPath: arg) {
                handle.seekToEndOfFile()
                handle.write(Data(out.utf8))
                try? handle.close()
            } else {
                try? out.write(toFile: arg, atomically: true, encoding: .utf8)
            }
        case "frames":
            // Per pane, the view's size and the size of the last frame presented (device
            // pixels): they differ only while the frame for a new size is not shown yet.
            let lines = windows.allViews.sorted { $0.pane.raw < $1.pane.raw }.map { view -> String in
                let (w, h) = view.pixelSize
                let m = view.surface.map { pytty_surface_metrics($0) }
                return "pane \(view.pane.raw) view \(w)x\(h) frame \(m?.frame_width ?? 0)x\(m?.frame_height ?? 0)"
            }
            try? (lines.joined(separator: "\n") + "\n").write(toFile: arg, atomically: true, encoding: .utf8)
        case "screens":
            // `screens:start` records what every pane presents, frame by frame; `screens:<path>`
            // stops and writes it: "pane <n> frame <ns>" then a "|<text>" line per row.
            let views = windows.allViews.sorted { $0.pane.raw < $1.pane.raw }
            if arg == "start" {
                for surface in views.compactMap(\.surface) { pytty_surface_debug_record_screens(surface, true) }
                break
            }
            var out = ""
            for view in views {
                guard let surface = view.surface else { continue }
                pytty_surface_debug_record_screens(surface, false)
                guard let raw = pytty_surface_debug_screens_take(surface) else { continue }
                out += String(cString: raw).replacingOccurrences(of: "\nframe ", with: "\npane \(view.pane.raw) frame ")
                    .replacingOccurrences(of: "^frame ", with: "pane \(view.pane.raw) frame ", options: .regularExpression)
                pytty_string_free(raw)
            }
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "windows":
            // Every window AppKit still has, for leak hunting (`leaks --traceTree=<address>`).
            let out = NSApp.windows.map { w in
                "\(Unmanaged.passUnretained(w).toOpaque()) \(Swift.type(of: w)) visible \(w.isVisible)"
                    + " controller \(w.windowController.map { "\(Swift.type(of: $0))" } ?? "-") title \(w.title.debugDescription)"
            }.joined(separator: "\n")
            try? (out + "\n").write(toFile: arg, atomically: true, encoding: .utf8)
        case "texts":
            func fields(_ view: NSView) -> [String] {
                ((view as? NSTextField).map { ["text \($0.stringValue.debugDescription)"] } ?? [])
                    + view.subviews.flatMap(fields)
            }
            let out = NSApp.windows.filter(\.isVisible).map { w in
                (["window \(Swift.type(of: w)) title \(w.title.debugDescription)"]
                    + (w.contentView.map(fields) ?? [])).joined(separator: "\n")
            }.joined(separator: "\n")
            try? (out + "\n").write(toFile: arg, atomically: true, encoding: .utf8)
        case "searches":
            // The core's searches, which the panes highlight (a snapshot can lag in a VM).
            let out = windows.core.searchResults().map { "pane \($0.pane.raw) matches \($0.count)\n" }.joined()
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "reveal":
            // A click on the notification of pane <n> (the `pane<n>` of the notifications
            // file), or of the focused pane of the hotkey window.
            let hotkeyPane = windows.groups.values.first { group in
                if case .panel = group.presentation { return true } else { return false }
            }?.focusedPane
            if let pane = arg == "hotkey" ? hotkeyPane : UInt64(arg).map(PaneID.init) { windows.reveal(pane) }
        case "notifications":
            try? windows.attention.smokeLog.joined(separator: "\n").write(toFile: arg, atomically: true, encoding: .utf8)
        case "ax":
            guard let view = focusedView else { break }
            let selected = view.accessibilitySelectedTextRange()
            let line = view.accessibilityInsertionPointLineNumber()
            let out = """
                role: \(view.accessibilityRole()?.rawValue ?? "-") / \(view.accessibilityRoleDescription() ?? "-")
                characters: \(view.accessibilityNumberOfCharacters())
                selected range: \(selected) text: \((view.accessibilitySelectedText() ?? "").debugDescription)
                insertion line: \(line) range: \(view.accessibilityRange(forLine: line))
                line 0: \((view.accessibilityString(for: view.accessibilityRange(forLine: 0)) ?? "").debugDescription)
                frame of selection: \(view.accessibilityFrame(for: selected))
                value:
                \(view.accessibilityValue() as? String ?? "")
                """
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "corefocus":
            for group in windows.groups.values { group.core.setWindowFocused(group.id, true) }
        case "mark":
            FileManager.default.createFile(atPath: arg, contents: nil)
        case "mem":
            let (path, label) = arg.firstIndex(of: " ").map { (String(arg[..<$0]), String(arg[arg.index(after: $0)...])) } ?? (arg, "")
            append(memoryLine(label), to: path)
        case "stats":
            append(RenderStats.shared.takeSummary(), to: arg)
        case "wakedraw":
            PaneRenderer.wakeDraw.withLock { $0 = arg == "1" }
        case "problem":
            let banners = windows.tabs.values.compactMap { $0.window?.contentView?.subviews.contains { $0 is ConfigBanner } }
            let panel = windows.groups.values.compactMap(\.panelController).map { controller in
                controller.window?.contentView?.subviews.contains { $0 is ConfigBanner } ?? false
            }
            let info = windows.configBanner
            try? ("problem: \(info?.text ?? "nil")\nbanners: \(banners)\npanel banners: \(panel)\n"
                + "fix: \(info?.first.fixLabel ?? "nil")\nmore: \(info?.moreLabel ?? "nil")\n")
                .write(toFile: arg, atomically: true, encoding: .utf8)
        case "bannerfix", "bannermore":
            // Press a button of the config banner of the first terminal window that has one.
            let banner = windows.tabs.values.lazy.compactMap { $0.window?.contentView?.subviews.first { $0 is ConfigBanner } }
                .compactMap { $0 as? ConfigBanner }.first
            if verb == "bannerfix" { banner?.pressFix() } else { banner?.pressMore() }
        case "updatecheck":
            windows.core.checkInstalledBuild()
        case "updatebanner":
            let tabBanners = windows.tabs.values.compactMap { $0.window?.contentView?.subviews.contains { $0 is UpdateBanner } }
            let panelBanners = windows.groups.values.compactMap(\.panelController).map { controller in
                controller.window?.contentView?.subviews.contains { $0 is UpdateBanner } ?? false
            }
            let info = windows.updateNotice
            try? ("notice: \(info?.text ?? "nil")\nversion: \(info?.version ?? "nil")\n"
                + "relaunch: \(info?.relaunchLabel ?? "nil")\ndismiss: \(info?.dismissLabel ?? "nil")\n"
                + "decline: \(info?.declineLabel ?? "nil")\nwaits: \(windows.core.updateWaits)\n"
                + "restarted: \(windows.core.restarted)\npid: \(ProcessInfo.processInfo.processIdentifier)\n"
                + "banners: \(tabBanners)\npanel banners: \(panelBanners)\n")
                .write(toFile: arg, atomically: true, encoding: .utf8)
        case "updatebannerrelaunch", "updatebannerdismiss", "updatebannerdecline":
            let banner = windows.tabs.values.lazy.compactMap { $0.window?.contentView?.subviews.first { $0 is UpdateBanner } }
                .compactMap { $0 as? UpdateBanner }.first
            switch verb {
            case "updatebannerrelaunch": banner?.pressRelaunch()
            case "updatebannerdecline": banner?.pressDismiss(neverAgain: true)
            default: banner?.pressDismiss(neverAgain: false)
            }
        case "spaceinfo":
            var out = "pid \(ProcessInfo.processInfo.processIdentifier) restarted \(windows.core.restarted)\n"
            for id in windows.groups.keys.sorted() {
                guard let group = windows.groups[id], case .tabs = group.presentation,
                      let window = group.activeWindow else { continue }
                let space = Spaces.spaceID(of: window).map(String.init) ?? "-"
                out += "window \(id) frame \(window.frame) spaceID \(space) minimized \(window.isMiniaturized)\n"
            }
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "movetospace":
            if let spaceID = UInt64(arg), let window = targetWindow {
                Spaces.move(window, toSpace: spaceID)
                windows.recordWindowSpaces()
            }
        case "miniaturize":
            targetWindow?.miniaturize(nil)
        case "alert":
            // The sheet of a window (the confirmation of a fix): its texts and buttons.
            let sheet = NSApp.windows.lazy.compactMap(\.attachedSheet).first
            let text = sheet.map { subviews(of: NSTextField.self, in: $0).map(\.stringValue) } ?? []
            let buttons = sheet.map { subviews(of: NSButton.self, in: $0).map(\.title) } ?? []
            try? "alert: \(sheet == nil ? "none" : "shown")\ntexts: \(text.joined(separator: " | "))\nbuttons: \(buttons.joined(separator: " | "))\n"
                .write(toFile: arg, atomically: true, encoding: .utf8)
        case "alertfield":
            if let sheet = NSApp.windows.lazy.compactMap(\.attachedSheet).first,
               let field = subviews(of: NSTextField.self, in: sheet).first(where: \.isEditable) {
                field.stringValue = arg
            }
        case "sidebar":
            let sidebar = focusedGroup?.sidebar
            // The selection of navigation mode, and whether all of its row is in view.
            func selected(_ row: SidebarListRow) -> String {
                guard row.data?.isSelected == true else { return "-" }
                return row.visibleRect.height < row.bounds.height ? "selected out of view" : "selected"
            }
            var out = (sidebar?.machineRows ?? []).compactMap { row in
                row.data.map { r in
                    "machine | \(r.title) | \(r.subtitle.isEmpty ? "-" : r.subtitle) | \(r.isCurrent ? "current" : "-") | "
                        + "\(selected(row)) | \(r.label)\n"
                }
            }.joined()
            out += (sidebar?.rows ?? []).compactMap { row in
                row.data.map { r in
                    "\(r.number) | \(r.title) | \(Core.title(of: r.state) ?? "-") | \(r.isCurrent ? "current" : "-") | "
                        + "\(selected(row)) | \(r.label)\n"
                }
            }.joined()
            let tierIdx = sidebar?.showsTierDivider == true ? sidebar?.tierDividerIndex : nil
            out += (sidebar?.agentRows ?? []).enumerated().compactMap { i, row in
                row.data.map { r in
                    let prefix = tierIdx == i ? "tier-divider\n" : ""
                    if r.isHeading {
                        return prefix + "heading | \(r.title) | \(r.label)\n"
                    }
                    let sym = Core.symbol(of: r.state) ?? "-"
                    let bold = r.attention ? " | bold" : ""
                    let extra = r.agentTitle.map { " | title:\($0)" } ?? ""
                    return prefix + "agent | \(r.title) | \(r.subtitle) | \(Core.title(of: r.state) ?? "-") | \(r.isCurrent ? "current" : "-") | \(selected(row)) | "
                        + "\(r.label) | \((r.toolTip ?? "").replacingOccurrences(of: "\n", with: " / ")) | sym:\(sym)\(bold)\(extra)\n"
                }
            }.joined()
            if sidebar?.showsNoAgents == true { out += "agents none\n" }
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "sidebarinfo":
            let group = focusedGroup
            let sidebar = group?.sidebar
            let look = sidebar?.look ?? windows.sidebarLook
            let sp = sidebar?.spacesRowsInView ?? (0, 0)
            let ag = sidebar?.agentsRowsInView ?? (0, 0)
            let sort = sidebar?.sortButton
            let controller = group?.activeWindow?.windowController as? TabWindowController
            let btn = controller?.showSpacesButton
            let share = group.flatMap { windows.core.sidebarSplit($0.id) } ?? 0
            let bgHex = String(format: "#%06x", look.backgroundRGB)
            let alpha = String(format: "%.2f", look.opacity)
            let fontName = look.font.familyName ?? look.font.fontName
            let fontSize = String(format: "%.1f", look.font.pointSize)
            func hex(_ color: NSColor?) -> String {
                guard let c = color?.usingColorSpace(.sRGB) else { return "-" }
                let r = Int((c.redComponent * 255).rounded())
                let g = Int((c.greenComponent * 255).rounded())
                let b = Int((c.blueComponent * 255).rounded())
                return String(format: "#%02x%02x%02x", r, g, b)
            }
            func rect(_ r: NSRect) -> String {
                "\(Int(r.minX.rounded())),\(Int(r.minY.rounded())),\(Int(r.width.rounded())),\(Int(r.height.rounded()))"
            }
            var out = "bg \(bgHex) alpha \(alpha)\n"
            out += "font \(fontName) \(fontSize)\n"
            out += "sort \(sort?.label ?? "-") axLabel \(sort?.accessibilityLabel() ?? "-") axValue \((sort?.accessibilityValue() as? String) ?? "-") toolTip \(sort?.toolTip ?? "-")\n"
            if let btn = sidebar?.newSpaceButton {
                out += "newSpace axLabel \(btn.accessibilityLabel() ?? "-") toolTip \(btn.toolTip ?? "-")\n"
            }
            out += "divider y \(Int((sidebar?.dividerY ?? 0).rounded())) share \(share) spaces \(sp.0)/\(sp.1) agents \(ag.0)/\(ag.1)\n"
            if let btn, btn.window != nil {
                out += "showSpaces shown pressed \(btn.state == .on) axLabel \(btn.accessibilityLabel() ?? "-") toolTip \(btn.toolTip ?? "-")\n"
            } else {
                out += "showSpaces none\n"
            }
            let sbW = Int((sidebar?.bounds.width ?? 0).rounded())
            let sbMin = Int((sidebar?.minimumWidth ?? 0).rounded())
            let tierAlpha = String(format: "%.2f", look.tierDivider.usingColorSpace(.sRGB)?.alphaComponent ?? 0)
            let hDiv = sidebar?.dividerLineColor ?? look.divider
            let vDiv = controller?.sidebarDividerColor ?? look.dividerSurface
            let hAlpha = String(format: "%.2f", hDiv.usingColorSpace(.sRGB)?.alphaComponent ?? 0)
            let vAlpha = String(format: "%.2f", vDiv.usingColorSpace(.sRGB)?.alphaComponent ?? 0)
            out += "width \(sbW) min \(sbMin) lineH \(Int(look.lineHeight)) secLineH \(Int(look.secondaryLineHeight))\n"
            out += "colors fg \(hex(look.foreground)) dim \(hex(look.dim)) selFg \(hex(look.selectedForeground)) tier \(hex(look.tierDivider))@\(tierAlpha)\n"
            out += "dividers h \(hex(hDiv))@\(hAlpha) v \(hex(vDiv))@\(vAlpha)\n"
            if let sidebar, sidebar.showsTierDivider, let idx = sidebar.tierDividerIndex {
                let f = sidebar.tierDividerFrame
                out += "tierDivider before \(idx + 1) rect \(rect(f))\n"
            } else {
                out += "tierDivider none\n"
            }
            for (i, row) in (sidebar?.agentRows ?? []).enumerated() {
                let info = row.debugLayoutInfo()
                let pPt = String(format: "%.1f", info.primaryFontSize)
                let prPt = String(format: "%.1f", info.programFontSize)
                let sPt = String(format: "%.1f", info.secondaryFontSize)
                out += "agentRow \(i + 1) mode \(info.mode) rect \(rect(row.frame)) current \(row.data?.isCurrent == true) selected \(row.data?.isSelected == true)"
                    + " | primary \(info.primaryText) | pLines \(info.primaryMaxLines) pWraps \(info.primaryWraps) pBold \(info.primaryBold) pPt \(pPt) pFg \(hex(info.primaryColor)) pRect \(rect(info.primaryFrame))"
                    + " | program \(info.programVisible ? info.programText : "-") | prPt \(prPt) prFg \(hex(info.programColor)) prRect \(rect(info.programFrame))"
                    + " | secondary \(info.secondaryVisible ? info.secondaryText : "-") | sLines \(info.secondaryMaxLines) sWraps \(info.secondaryWraps) sPt \(sPt) sFg \(hex(info.secondaryColor)) sRect \(rect(info.secondaryFrame))"
                    + " | symRect \(rect(info.symbolFrame))\n"
            }
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "sidebarnewspace":
            if let btn = focusedGroup?.sidebar.newSpaceButton {
                sendMouse(.leftMouseDown, to: btn, at: NSPoint(x: btn.bounds.midX, y: btn.bounds.midY))
                sendMouse(.leftMouseUp, to: btn, at: NSPoint(x: btn.bounds.midX, y: btn.bounds.midY))
            }
        case "sidebarsort":
            if let btn = focusedGroup?.sidebar.sortButton {
                sendMouse(.leftMouseDown, to: btn, at: NSPoint(x: btn.bounds.midX, y: btn.bounds.midY))
                sendMouse(.leftMouseUp, to: btn, at: NSPoint(x: btn.bounds.midX, y: btn.bounds.midY))
            }
        case "sidebardivider":
            if let sidebar = focusedGroup?.sidebar {
                let grip = sidebar.dividerGrip
                let start = NSPoint(x: grip.bounds.midX, y: grip.bounds.midY)
                if arg == "reset" {
                    if let window = grip.window, let event = NSEvent.mouseEvent(
                        with: .leftMouseDown, location: grip.convert(start, to: nil), modifierFlags: [],
                        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                        context: nil, eventNumber: 0, clickCount: 2, pressure: 1) {
                        window.sendEvent(event)
                    }
                } else if let targetY = Double(arg) {
                    let end = grip.convert(NSPoint(x: sidebar.bounds.midX, y: targetY), from: sidebar)
                    sendMouse(.leftMouseDown, to: grip, at: start)
                    sendMouse(.leftMouseDragged, to: grip, at: NSPoint(x: start.x, y: (start.y + end.y) / 2))
                    sendMouse(.leftMouseDragged, to: grip, at: end)
                    sendMouse(.leftMouseUp, to: grip, at: end)
                }
            }
        case "sidebardragtoagents":
            if let from = sidebarRow(arg), let heading = focusedGroup?.sidebar.agentsHeading {
                let end = heading.convert(NSPoint(x: heading.bounds.midX, y: heading.bounds.midY), to: from)
                sendMouse(.leftMouseDown, to: from, at: NSPoint(x: from.bounds.midX, y: from.bounds.midY))
                sendMouse(.leftMouseDragged, to: from, at: end)
                sendMouse(.leftMouseUp, to: from, at: end)
            }
        case "showspaces":
            if let controller = focusedGroup?.activeWindow?.windowController as? TabWindowController,
               let btn = controller.showSpacesButton {
                btn.performClick(nil)
            }
        case "sidebarclick":
            if let row = sidebarRow(arg) { dragRow(from: row, to: row) }
        case "machineclick":
            if let row = Int(arg).flatMap({ focusedGroup?.sidebar.machineRows[safe: $0 - 1] }) { dragRow(from: row, to: row) }
        case "agentclick":
            if let row = agentRow(arg) { dragRow(from: row, to: row) }
        case "agentdrag":
            let (from, to) = split(arg)
            if let from = agentRow(from), let to = sidebarRow(to) { dragRow(from: from, to: to) }
        case "agenthold", "agentdrop":
            let (from, to) = split(arg)
            guard let from = agentRow(from), let to = sidebarRow(to) else { break }
            dragRow(from: from, to: to, only: verb == "agenthold" ? 0..<3 : 3..<4)
        case "agentdraginfo":
            try? ((agentRow("1")?.list?.agentDragInfo ?? "-") + "\n").write(toFile: arg, atomically: true, encoding: .utf8)
        case "sidebarmenu", "sidebarpick", "agentmenu", "agentpick":
            let (n, rest) = split(arg)
            guard let row = verb.hasPrefix("agent") ? agentRow(n) : sidebarRow(n), let window = row.window,
                  let click = NSEvent.mouseEvent(
                      with: .rightMouseDown, location: row.convert(NSPoint(x: row.bounds.midX, y: row.bounds.midY), to: nil),
                      modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                      context: nil, eventNumber: 0, clickCount: 1, pressure: 1),
                  let menu = row.menu(for: click) else { break }
            let items = menu.items.flatMap { item in
                item.submenu.map { sub in sub.items.map { (title: "\(item.title) > \($0.title)", item: $0) } }
                    ?? [(title: item.title, item: item)]
            }
            if verb.hasSuffix("pick") {
                if let item = items.first(where: { verb == "agentpick" ? $0.title.hasPrefix(rest) : $0.title == rest })?.item, item.isEnabled, let action = item.action {
                    NSApp.sendAction(action, to: item.target, from: item)
                }
                break
            }
            let out = items.map { $0.item.isSeparatorItem ? "-" : $0.title + ($0.item.isEnabled ? "" : " (disabled)") }
            try? (out.joined(separator: "\n") + "\n").write(toFile: rest, atomically: true, encoding: .utf8)
        case "sidebardrag":
            let (from, to) = split(arg)
            if let from = sidebarRow(from), let to = sidebarRow(to) { dragRow(from: from, to: to) }
        case "sidebarwidth":
            if let x = Double(arg), let group = focusedGroup, let width = group.activeWindow?.contentView?.bounds.width {
                group.sidebarDragged(to: x, in: width)
            }
        case "alertpress":
            // Press the button with this title on the sheet of a window.
            if let sheet = NSApp.windows.lazy.compactMap(\.attachedSheet).first,
               let button = subviews(of: NSButton.self, in: sheet).first(where: { $0.title == arg }) {
                button.performClick(nil)
            }
        case "problems":
            // The rows of the Problems page of the Settings: title | fix label.
            let model = AppDelegate.shared.settingsWindow.model
            try? model.problems.map { "\($0.title) | \($0.fixLabel)\n" }.joined()
                .write(toFile: arg, atomically: true, encoding: .utf8)
        case "settingssearch":
            // Through the field editor, as typing does: the field sends its action.
            guard let window = AppDelegate.shared.settingsWindow.window,
                  let field = subviews(of: NSSearchField.self, in: window).first else {
                NSLog("pytty debug: no settings search field")
                break
            }
            window.makeFirstResponder(field)
            guard let editor = field.currentEditor() as? NSTextView else { break }
            editor.selectAll(nil)
            editor.insertText(arg, replacementRange: editor.selectedRange())
        case "settingsrows":
            let out = AppDelegate.shared.settingsWindow.sidebarRows.map { row in
                switch row.target {
                case let .page(id): "page \(id) | \(row.title)\n"
                case let .option(key): "option \(key) | \(row.title) | \(row.subtitle ?? "")\n"
                }
            }.joined()
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "settingsrow":
            if let n = Int(arg) { AppDelegate.shared.settingsWindow.chooseSidebarRow(n) }
        case "settingskey":
            AppDelegate.shared.settingsWindow.pressSidebarKey(arg == "up" ? kVK_UpArrow : kVK_Escape)
        case "problemfix":
            // The fix button of row <n> of the Problems page.
            let model = AppDelegate.shared.settingsWindow.model
            if let n = Int(arg), model.problems.indices.contains(n) {
                ConfigProblemFix.run(model.problems[n], in: AppDelegate.shared.settingsWindow.window)
            }
        case "menu":
            let context = focusedView.map { "Pane context menu\n" + describe($0.contextMenu(), depth: 1) } ?? ""
            try? (describe(NSApp.mainMenu, depth: 0) + context).write(toFile: arg, atomically: true, encoding: .utf8)
        case "windowinfo":
            // Each visible window with its frame, its full screen state, whether it is on the
            // macOS Space on screen and the visible frame of its screen (AppKit coordinates,
            // points); then the indicator of a key sequence
            // that waits ("⌃F …") and the content area of the window, on the screen too. A second
            // line has the tab bar and the height of the content area.
            let out = NSApp.windows.filter(\.isVisible).map { w in
                let sequences = (w.contentView?.subviews ?? []).filter {
                    ($0.subviews.first as? NSTextField)?.stringValue.hasSuffix("\u{2026}") == true
                }.map { box in
                    "  sequence \(w.convertToScreen(box.convert(box.bounds, to: nil))) hidden \(box.isHiddenOrHasHiddenAncestor)"
                        + " content \(w.convertToScreen(w.contentLayoutRect))\n"
                }
                return "\(Swift.type(of: w)) frame \(w.frame) fullscreen \(w.styleMask.contains(.fullScreen))"
                    + " space \(w.isOnActiveSpace) visible \(w.screen?.visibleFrame ?? .zero) screen \(w.screen?.frame ?? .zero)\n"
                    + "  tabbar \(w.tabGroup?.isTabBarVisible ?? false) content \(Int(w.contentLayoutRect.height))\n" + sequences.joined()
            }.joined()
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "setframe":
            // "x,y,w,h" in points. The VM's window server does not report a programmatic move
            // to the window delegate, so the step posts the notification of a move.
            let n = arg.split(separator: ",").compactMap { Double($0) }
            if n.count == 4, let window = targetWindow {
                window.setFrame(NSRect(x: n[0], y: n[1], width: n[2], height: n[3]), display: true)
                NotificationCenter.default.post(name: NSWindow.didMoveNotification, object: window)
            }
        case "fullscreen":
            targetWindow?.toggleFullScreen(nil)
        case "openprofile":
            // "new_tab:work": the profile item of the Shell menu for the focused pane, which a
            // smoke run has no key window for.
            let parts = arg.split(separator: ":", maxSplits: 1).map(String.init)
            if parts.count == 2, !windows.core.open(parts[0], pane: focusedView?.pane, profile: parts[1]) {
                NSLog("pytty debug: no profile \(parts[1])")
            }
        case "menuitem":
            // "Shell>New Tab with Profile>work": a click on that item, the submenus updated first.
            var menu = NSApp.mainMenu
            for title in arg.components(separatedBy: ">") {
                menu?.update()
                guard let index = menu?.items.firstIndex(where: { $0.title == title }) else { menu = nil; break }
                if let sub = menu?.items[index].submenu { menu = sub } else { menu?.performActionForItem(at: index); break }
            }
        case "import":
            let controller = AppDelegate.shared.iTerm2Import
            switch arg {
            case "apply": controller.importNow()
            case "offer": if let window = targetWindow { controller.offer(on: window) }
            case "details": controller.disclosure.expanded = true
            case "skipped": controller.disclosure.tab = 1
            default: controller.show()
            }
            snapshotOverride = controller.window
        case "options":
            // What the Settings window shows: its pages, and the selected page's options as
            // their rows get them.
            let settings = AppDelegate.shared.settingsWindow
            let model = settings.model
            // The identifier of a page is its section's key ("profiles" for Profiles).
            let selected = settings.selectedPage
            var out = "tabs: \(settings.pageTitles.joined(separator: ", "))\n"
                + "hotkey problem: \(model.hotkeyProblem ?? "nil")\n"
                + "revealed: \(model.revealed ?? "nil") \(model.reveals)\n"
                + "editors: \(Core.installedEditors().map { $0.name ?? $0.command }.joined(separator: ", "))\n"
            var options = model.pages.first { $0.id == (selected ?? "") }?.groups.flatMap(\.options) ?? []
            if selected == "shortcuts", let prefix = model.prefixOption {
                options.insert(prefix, at: 0)
            }
            if selected == "profiles" {
                out += "profiles: \(model.profiles.map(\.name).joined(separator: ", "))\n"
                    + "selected profile: \(model.selectedProfile ?? "nil")\n"
                options = model.profileOptions
            }
            for option in options {
                out += "option \(option.key) kind \(option.kind.rawValue) value \(option.value) missing \(option.missing)\n"
                    + "  choices: \(option.choices.map(\.label).joined(separator: ", "))\n"
                    + "  note: \(option.note.replacingOccurrences(of: "\n", with: " | "))\n"
            }
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "record", "recordshortcut", "recordsequence":
            // `recordsequence:ctrl+g a`: the first recorder of a key sequence, and two keys.
            let sequence = verb == "recordsequence"
            guard let window = AppDelegate.shared.settingsWindow.window,
                  let button = subviews(of: ShortcutRecorder.RecorderButton.self, in: window)
                    .first(where: {
                        $0.sequence == sequence && (verb != "recordshortcut" || $0.placeholder == "Add Shortcut")
                    }) else {
                NSLog("pytty debug: no shortcut recorder")
                break
            }
            button.performClick(nil)
            for chord in arg.split(separator: " ").map(String.init) {
                let parsed = pytty_parse_shortcut(chord)
                var flags: NSEvent.ModifierFlags = []
                if parsed.mods & UInt16(PYTTY_MODS_CTRL) != 0 { flags.insert(.control) }
                if parsed.mods & UInt16(PYTTY_MODS_ALT) != 0 { flags.insert(.option) }
                if parsed.mods & UInt16(PYTTY_MODS_SHIFT) != 0 { flags.insert(.shift) }
                if parsed.mods & UInt16(PYTTY_MODS_SUPER) != 0 { flags.insert(.command) }
                let key = String(chord.split(separator: "+").last ?? "")
                let chars = ["grave": "`", "escape": "\u{1b}", "backspace": "\u{7f}", "minus": "-"][key] ?? key
                // Through the event queue, so the recorder's local monitor sees it.
                if parsed.valid, let event = NSEvent.keyEvent(
                    with: .keyDown, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, characters: chars,
                    charactersIgnoringModifiers: chars, isARepeat: false, keyCode: parsed.keycode) {
                    NSApp.postEvent(event, atStart: false)
                }
            }
        case "pick":
            // SwiftUI fills a picker's menu only while it is open: open each pop-up, and while
            // its menu tracks, choose the item and close it.
            guard let window = AppDelegate.shared.settingsWindow.window else { break }
            var picked = false
            for popup in subviews(of: NSPopUpButton.self, in: window) where !picked {
                let timer = Timer(timeInterval: 0.2, repeats: false) { _ in
                    MainActor.assumeIsolated {
                        guard let menu = popup.menu else { return }
                        let index = popup.indexOfItem(withTitle: arg)
                        if index >= 0 {
                            picked = true
                            menu.performActionForItem(at: index)
                        }
                        menu.cancelTracking()
                    }
                }
                RunLoop.main.add(timer, forMode: .common)
                popup.performClick(nil)
            }
            if !picked { NSLog("pytty debug: no pop-up with \(arg)") }
        case "field":
            guard let window = AppDelegate.shared.settingsWindow.window, let field = editableField(in: window) else {
                NSLog("pytty debug: no text field")
                break
            }
            window.makeFirstResponder(field)
            guard let editor = field.currentEditor() as? NSTextView else { break }
            editor.selectAll(nil)
            editor.insertText(arg, replacementRange: editor.selectedRange())
            editor.insertNewline(nil)
        case "openpanel":
            chosenFile = URL(filePath: arg)
        case "choose":
            chosenFile = URL(filePath: arg)
            guard let window = AppDelegate.shared.settingsWindow.window, let field = editableField(in: window) else {
                NSLog("pytty debug: no Choose button")
                break
            }
            // "Choose…" is the button right of the field (SwiftUI buttons have no title here).
            let button = subviews(of: NSButton.self, in: window).filter({
                let f = field.convert(field.bounds, to: nil), b = $0.convert($0.bounds, to: nil)
                return b.minX >= f.maxX && b.minY < f.maxY && b.maxY > f.minY
            }).min(by: { $0.convert($0.bounds, to: nil).minX < $1.convert($1.bounds, to: nil).minX })
            if let button {
                button.performClick(nil)
            } else {
                // SwiftUI of macOS 26 draws the button with no AppKit view: a click where it is.
                click(field, at: NSPoint(x: field.bounds.maxX + 30, y: field.bounds.midY))
            }
        case "hotkey":
            // `hotkey:hide` slides the panel out (a toggle only hides a key panel).
            if arg == "hide" { AppDelegate.shared.hideHotkeyWindow() } else { AppDelegate.shared.toggleHotkeyWindow(nil) }
        case "target":
            aimAtHotkeyWindow = arg == "hotkey"
        case "quit":
            // A run leaves nothing behind unless it says so: the programs in the panes end
            // with it, whatever `[restore] processes` says.
            AppDelegate.shared.endProgramsOnQuit = arg != "keep"
            // AppKit refuses to terminate while a sheet is open.
            for window in NSApp.windows { if let sheet = window.attachedSheet { window.endSheet(sheet) } }
            NSApp.terminate(nil)
        default:
            NSLog("pytty debug: unknown step \(step)")
        }
        // A step that changes something lets it settle; one that only writes down what is
        // there changes nothing to wait for.
        return observations.contains(verb) ? 0 : 0.3
    }

    /// The steps that only read the app's state into a file.
    private static let observations: Set<String> = [
        "snapshot", "layout", "frames", "screens", "windows", "searches", "notifications", "ax", "findbar",
        "pbdump", "mark", "mem", "stats", "menu", "windowinfo", "options", "problem", "alert", "problems",
        "chooser", "paletterows", "settingsrows", "pathrows", "focus", "sidebar", "sidebarinfo", "agentdraginfo",
    ]

    /// What the next Open panel of the Settings returns instead of showing (`choose:`,
    /// `openpanel:`).
    static var chosenFile: URL?

    /// The first editable text field of a window (the Settings page shown, not the sidebar's
    /// search field).
    private static func editableField(in window: NSWindow) -> NSTextField? {
        subviews(of: NSTextField.self, in: window).first { $0.isEditable && !$0.isHidden && !($0 is NSSearchField) }
    }

    /// The views of a class in a window, depth first.
    private static func subviews<T: NSView>(of _: T.Type, in window: NSWindow) -> [T] {
        func walk(_ view: NSView) -> [T] { [view as? T].compactMap { $0 } + view.subviews.flatMap(walk) }
        return window.contentView.map(walk) ?? []
    }

    private static func append(_ line: String, to path: String) {
        let data = Data((line + "\n").utf8)
        if let handle = FileHandle(forWritingAtPath: path) {
            handle.seekToEndOfFile()
            handle.write(data)
            try? handle.close()
        } else {
            FileManager.default.createFile(atPath: path, contents: data)
        }
    }

    /// Physical footprint (what Activity Monitor shows as Memory) and resident size.
    private static func memoryLine(_ label: String) -> String {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let kr = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard kr == KERN_SUCCESS else { return "\(label) unavailable" }
        let mb = { (b: UInt64) in String(format: "%.1f", Double(b) / 1_048_576) }
        return "\(label) footprint_mb \(mb(info.phys_footprint)) resident_mb \(mb(info.resident_size))"
            + " threads \(threadCount) windows \(NSApp.windows.count)"
            + " tab_controllers \(NSApp.windows.filter { $0.windowController is TabWindowController }.count)"
            + " views \(TerminalView.live.allObjects.count)"
    }

    /// Threads of this process (a closed pane must not leave its render thread behind).
    private static var threadCount: Int {
        var list: thread_act_array_t?
        var count: mach_msg_type_number_t = 0
        guard task_threads(mach_task_self_, &list, &count) == KERN_SUCCESS, let list else { return -1 }
        for i in 0..<Int(count) { mach_port_deallocate(mach_task_self_, list[i]) }
        vm_deallocate(mach_task_self_, vm_address_t(UInt(bitPattern: list)),
                      vm_size_t(Int(count) * MemoryLayout<thread_act_t>.stride))
        return Int(count)
    }

    /// `app`: through `NSApp.sendEvent` to the key window, as the window server delivers keys.
    private static func type(_ text: String, in panel: NSWindow? = nil, app: Bool = false) {
        guard let window = app ? NSApp.keyWindow : panel ?? targetWindow else {
            return windows.smokeLog("type: no window for \(text)")
        }
        for ch in text {
            let isReturn = ch == "\n"
            let s = isReturn ? "\r" : String(ch)
            // Return, Delete (DEL) and Escape as their keys; anything else as text.
            let keyCode: UInt16 = isReturn ? 0x24 : ch == "\u{7f}" ? 0x33 : ch == "\u{1b}" ? 0x35 : 0xFFFF
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                guard let event = NSEvent.keyEvent(
                    with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, characters: s,
                    charactersIgnoringModifiers: s, isARepeat: false,
                    keyCode: keyCode) else { continue }
                if app { NSApp.sendEvent(event) } else { window.sendEvent(event) }
            }
        }
    }

    /// The input source before the first `inputsource:` step.
    private static var inputSourceBefore: String?

    /// Enables the input source (and the input method of a mode first, as
    /// `com.apple.inputmethod.Kotoeri.RomajiTyping` of its mode `….Japanese`) and selects it.
    private static func selectInputSource(_ id: String) {
        // The input source belongs to the user of the machine: only in a VM.
        guard FocusPolicy.keyboard else { return windows.smokeLog("inputsource: only in a keyboard run") }
        func sourceID(_ source: TISInputSource) -> String {
            guard let raw = TISGetInputSourceProperty(source, kTISPropertyInputSourceID) else { return "" }
            return Unmanaged<CFString>.fromOpaque(raw).takeUnretainedValue() as String
        }
        let all = TISCreateInputSourceList(nil, true)?.takeRetainedValue() as? [TISInputSource] ?? []
        guard let source = all.first(where: { sourceID($0) == id }) else {
            return windows.smokeLog("inputsource: no \(id)")
        }
        for parent in all where id.hasPrefix(sourceID(parent) + ".") { TISEnableInputSource(parent) }
        TISEnableInputSource(source)
        let status = TISSelectInputSource(source)
        let now = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue()
        windows.smokeLog("inputsource \(id) status \(status) now \(now.map(sourceID) ?? "-")")
    }

    /// Keys by name for `pathkey:` and `appkey:`.
    private static let namedKeys: [String: (UInt16, String)] = [
        "tab": (UInt16(kVK_Tab), "\t"), "enter": (UInt16(kVK_Return), "\r"), "escape": (UInt16(kVK_Escape), "\u{1b}"),
        "space": (UInt16(kVK_Space), " "), "left": (UInt16(kVK_LeftArrow), "\u{F702}"),
        "right": (UInt16(kVK_RightArrow), "\u{F703}"), "up": (UInt16(kVK_UpArrow), "\u{F700}"),
        "down": (UInt16(kVK_DownArrow), "\u{F701}"),
    ]

    /// A key event of a chord (`escape`, `shift+tab`, `cmd+ctrl+i`, `x`) for `window`, as a
    /// keyboard has it: the characters typed with Shift (with Control alone, the control
    /// character of a letter or of `[`), and without the modifiers.
    private static func keyEvent(_ type: NSEvent.EventType, _ chord: String, in window: NSWindow,
                                 isARepeat: Bool = false) -> NSEvent? {
        let parts = chord.split(separator: "+", omittingEmptySubsequences: false).map(String.init)
        guard let key = parts.last, let named = namedKeys[key]
            ?? (key.count == 1 ? (key.lowercased().first.flatMap { keyCodes[$0] } ?? 0xFFFF, key) : nil) else { return nil }
        let (code, chars) = named
        let names: [String: NSEvent.ModifierFlags] = ["cmd": .command, "shift": .shift, "alt": .option, "ctrl": .control]
        let flags = parts.dropLast().reduce(into: NSEvent.ModifierFlags()) { $0.formUnion(names[$1] ?? []) }
        var typed = flags.contains(.shift) ? chars.uppercased() : chars
        if flags.contains(.control), !flags.contains(.command), let letter = chars.first, letter.isLetter || letter == "[",
           let ascii = letter.asciiValue {
            typed = String(UnicodeScalar(ascii & 0x1f))
        }
        return NSEvent.keyEvent(
            with: type, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, characters: typed,
            charactersIgnoringModifiers: chars, isARepeat: isARepeat, keyCode: code)
    }

    private static func now() -> UInt64 { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) }

    /// Waits (3 s max) for the pane's prompt to be rendered, then (0.5 s max) on screen: in a
    /// VM Metal reports no presentation times, so only the rendered milestones come.
    private static func awaitPrompt(_ view: @escaping () -> TerminalView?, then: @escaping () -> Void) {
        poll(timeout: 3, until: { (view()?.timeline?.content_render ?? 0) > 0 }) {
            poll(timeout: 0.5, until: { (view()?.timeline?.content_present ?? 0) > 0 }, then: then)
        }
    }

    /// Milliseconds from `t0` to `t`; "-" for what never happened.
    private static func ms(_ t: UInt64, since t0: UInt64) -> String {
        t == 0 ? "-" : String(format: "%.1f", (Double(t) - Double(t0)) / 1e6)
    }

    /// A pane's first frames, as milestones (`launch:`, `newpane:`).
    private static func milestones(_ t: PyTTYSurfaceTimeline) -> [(String, UInt64)] {
        [("surface_created", t.created), ("first_draw", t.first_draw), ("renderer_ready", t.renderer_ready),
         ("first_render", t.first_render), ("first_present", t.first_present),
         ("prompt_render", t.content_render), ("prompt_present", t.content_present)]
    }

    /// The launch milestones, ms after the process started.
    private static func writeLaunchTimeline(to path: String) {
        guard let start = LaunchTrace.processStart else { return }
        let marks = [("exec", start)] + LaunchTrace.marks.map { ($0.name, $0.ns) }
            + ((windows.allViews.first?.timeline).map(milestones) ?? [])
        let out = marks.map { "\($0.0) \(ms($0.1, since: start))" }.joined(separator: "\n")
        try? (out + "\n").write(toFile: path, atomically: true, encoding: .utf8)
    }

    /// From a core action to the new pane's first frames (new tab, split, window).
    private static func measureNewPane(_ action: String, path: String, done: @escaping () -> Void) {
        guard let view = focusedView else { return done() }
        let existing = Set(windows.allViews.map(\.pane))
        let t0 = now()
        view.core.perform(action, pane: view.pane)
        let performed = now()
        let fresh = { windows.allViews.first { !existing.contains($0.pane) } }
        awaitPrompt(fresh) {
            let marks = [("action_returned", performed)] + ((fresh()?.timeline).map(milestones) ?? [])
            append(([action] + marks.map { "\($0.0)=\(ms($0.1, since: t0))" }).joined(separator: " "), to: path)
            done()
        }
    }

    /// From a core action to the next frame on screen of the pane focused afterwards (tab
    /// switch).
    private static func measureSwitch(_ action: String, path: String, done: @escaping () -> Void) {
        guard let view = focusedView else { return done() }
        let old = view.pane, core = view.core, window = core.window(of: old)
        let surfaces = windows.allViews.compactMap(\.surface)
        for surface in surfaces { pytty_surface_debug_record_presents(surface, true) }
        let t0 = now()
        core.perform(action, pane: old)
        var frame: Frame?
        poll(timeout: 2, until: {
            guard let pane = core.focusedPane(window), pane != old,
                  let surface = windows.view(for: pane)?.surface else { return false }
            frame = frame ?? frames(surface).first { $0.rendered > t0 }
            return frame != nil
        }) {
            for surface in surfaces {
                pytty_surface_debug_record_presents(surface, false)
                _ = frames(surface)
            }
            append("\(action) rendered=\(ms(frame?.rendered ?? 0, since: t0)) on_screen=\(ms(frame?.presented ?? 0, since: t0))", to: path)
            done()
        }
    }

    private struct Frame {
        var rendered: UInt64
        /// 0: not reported (in a VM).
        var presented: UInt64
    }

    /// The frames recorded for `surface` since the last call: when each was rendered and
    /// reached the display (ns; a frame comes once its display time did, or 100 ms late).
    private static func frames(_ surface: OpaquePointer) -> [Frame] {
        guard let raw = pytty_surface_debug_presents_take(surface) else { return [] }
        defer { pytty_string_free(raw) }
        return String(cString: raw).split(separator: "\n").compactMap { line in
            let v = line.split(separator: " ").compactMap { UInt64($0) }
            return v.count == 2 ? Frame(rendered: v[0], presented: v[1]) : nil
        }
    }

    /// Trackpad scrolling: one scroll event per display refresh (from a display link on the
    /// main thread, as AppKit delivers trackpad events), then the intervals between the
    /// frames rendered and between the ones that reached the display.
    private static func measureScroll(_ view: TerminalView, points: Double, count: Int, path: String,
                                      done: @escaping () -> Void) {
        guard let surface = view.surface else { return done() }
        let refresh = refresh(view)
        pytty_surface_debug_record_presents(surface, true)
        let driver = ScrollDriver(view: view, points: points, count: count) {
            // Let the last frames reach the display.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                pytty_surface_debug_record_presents(surface, false)
                let recorded = frames(surface)
                func spread(_ times: [UInt64]) -> String {
                    let intervals = zip(times.dropFirst(), times).map { Double($0 - $1) / 1e6 }.sorted()
                    guard let longest = intervals.last else { return "-" }
                    func q(_ p: Double) -> String {
                        String(format: "%.2f", intervals[min(intervals.count - 1, Int(Double(intervals.count) * p))])
                    }
                    return "p50 \(q(0.5)) p90 \(q(0.9)) p99 \(q(0.99)) max \(String(format: "%.2f", longest)) ms"
                        + ", over 1.5 refreshes \(intervals.filter { $0 > 1.5 * refresh }.count)"
                }
                let shown = recorded.map(\.presented).filter { $0 > 0 }
                append("scroll \(points) pt x \(count): \(recorded.count) frames"
                    + " (\(String(format: "%.2f", Double(recorded.count) / Double(count))) per event);"
                    + " rendered every \(spread(recorded.map(\.rendered))); on screen every \(spread(shown))", to: path)
                done()
            }
        }
        driver.start()
    }

    /// The refresh interval of the view's display, ms.
    private static func refresh(_ view: NSView) -> Double {
        let fps = view.window?.screen?.maximumFramesPerSecond ?? 60
        return 1000 / Double(max(fps, 1))
    }

    /// One latency sample per call: after a random pause (so samples do not lock to vsync)
    /// types "x" with the probe armed just before the key event, then erases it.
    private static func measureLatency(_ view: TerminalView, remaining: Int, path: String, done: @escaping () -> Void) {
        guard remaining > 0, let surface = view.surface else {
            if let surface = view.surface, let raw = pytty_surface_debug_latency_take(surface) {
                append(String(cString: raw).trimmingCharacters(in: .newlines), to: path)
                pytty_string_free(raw)
            }
            return done()
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Int.random(in: 40...140))) {
            pytty_surface_debug_latency_arm(surface, UInt32(("x" as Unicode.Scalar).value), clock_gettime_nsec_np(CLOCK_UPTIME_RAW))
            type("x")
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(150)) {
                type("\u{7f}")
                measureLatency(view, remaining: remaining - 1, path: path, done: done)
            }
        }
    }

    /// Virtual key codes of the ANSI letters and digits.
    private static let keyCodes: [Character: UInt16] = [
        "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11, "q": 12, "w": 13,
        "e": 14, "r": 15, "y": 16, "t": 17, "o": 31, "u": 32, "i": 34, "p": 35, "l": 37, "j": 38, "k": 40, "n": 45,
        "m": 46, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26, "8": 28, "9": 25, "0": 29,
        "-": 27, "[": 33,
    ]

    /// `key:` and `hold:`: a shortcut as key events, dispatched as `NSApplication.sendEvent`
    /// dispatches a key down with a key window: the window's `performKeyEquivalent` (the
    /// terminal window's check for held shortcuts, then its views), then the main menu's own
    /// `performKeyEquivalent` (AppKit's matching of the items, validation, the action and the
    /// highlight of the menu bar title), else the window's `keyDown`. A smoke run has no key
    /// window: `NSApp.sendEvent` drops key events without one, and no window of an inactive
    /// app becomes key (a non-activating panel does, but then the app is active and has the
    /// keyboard). So these steps call the same three in that order, and while the menu runs,
    /// its items without a target are aimed at the window's responder chain, where AppKit
    /// would send their actions with the window key. The log (notifications:) gets what
    /// happened to each event, as the menu reports it (`NSMenu.willSendActionNotification`):
    /// `menu <item>` (the menu sent that item's action and flashed its title), `menu (no
    /// action)` (an item matched but is disabled), `held` (the window took it before the
    /// menu), `view` (a plain key). A menu that opens meanwhile logs `menu tracking <title>`.
    private static func shortcut(_ chord: String, repeats: Int) {
        let names: [String: NSEvent.ModifierFlags] = ["cmd": .command, "shift": .shift, "alt": .option, "ctrl": .control]
        let parts = chord.lowercased().split(separator: "+").map(String.init)
        var flags: NSEvent.ModifierFlags = []
        for name in parts.dropLast() { flags.formUnion(names[name] ?? []) }
        guard let view = focusedView, let window = view.window, let menu = NSApp.mainMenu, let key = parts.last,
              key.count == 1, let ch = key.first, let code = keyCodes[ch] else {
            NSLog("pytty debug: bad shortcut \(chord)")
            return
        }
        observeMenus()
        // As a keyboard's event has them: the characters typed with Shift (Command and Control
        // do not change them), and without it (what AppKit matches menu key equivalents on).
        let typed = flags.contains(.shift) ? key.uppercased() : key
        func send(_ type: NSEvent.EventType, isRepeat: Bool) {
            guard let event = NSEvent.keyEvent(
                with: type, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, characters: typed,
                charactersIgnoringModifiers: key, isARepeat: isRepeat, keyCode: code) else { return }
            let what = "key \(chord) \(type == .keyUp ? "release" : isRepeat ? "repeat" : "press")"
            guard type == .keyDown else { return window.sendEvent(event) }
            if window.performKeyEquivalent(with: event) { return windows.smokeLog("\(what): held") }
            menuActions = []
            let restore = aimTargetlessItems(of: menu, at: window)
            let matched = menu.performKeyEquivalent(with: event)
            restore()
            if let actions = menuActions, !actions.isEmpty {
                windows.smokeLog("\(what): menu \(actions.joined(separator: ", "))")
            } else if matched {
                windows.smokeLog("\(what): menu (no action)")
            } else {
                windows.smokeLog("\(what): view")
                window.sendEvent(event)
            }
            menuActions = nil
        }
        send(.keyDown, isRepeat: false)
        for _ in 0..<repeats { send(.keyDown, isRepeat: true) }
        // AppKit delivers no key-up while Command is down.
        if !flags.contains(.command) { send(.keyUp, isRepeat: false) }
    }

    /// The titles of the items a menu sent actions for while `key:` dispatches an event (nil
    /// otherwise).
    private static var menuActions: [String]?
    private static var menuObservers: [NSObjectProtocol] = []

    /// Notes every action a menu sends and every menu that starts tracking (opens).
    private static func observeMenus() {
        guard menuObservers.isEmpty else { return }
        let center = NotificationCenter.default
        menuObservers.append(center.addObserver(forName: NSMenu.willSendActionNotification, object: nil, queue: nil) { note in
            let title = (note.userInfo?["MenuItem"] as? NSMenuItem)?.title ?? "?"
            MainActor.assumeIsolated { menuActions?.append(title) }
        })
        menuObservers.append(center.addObserver(forName: NSMenu.didBeginTrackingNotification, object: nil, queue: nil) { note in
            let title = (note.object as? NSMenu)?.title ?? "?"
            MainActor.assumeIsolated { windows.smokeLog("menu tracking \(title)") }
        })
    }

    /// Aims the items of `menu` (and its submenus) that have an action and no target at the
    /// first object of `window`'s responder chain that takes the action, as AppKit's
    /// `sendAction(_:to:from:)` would with the window key; returns what puts them back.
    private static func aimTargetlessItems(of menu: NSMenu, at window: NSWindow) -> () -> Void {
        var aimed: [NSMenuItem] = []
        func aim(_ menu: NSMenu) {
            for item in menu.items {
                if item.target == nil, let action = item.action, let target = responder(for: action, in: window) {
                    item.target = target
                    aimed.append(item)
                }
                if let submenu = item.submenu { aim(submenu) }
            }
        }
        aim(menu)
        return { for item in aimed { item.target = nil } }
    }

    /// The first object of the window's responder chain that takes `action` (the window's
    /// delegate last).
    private static func responder(for action: Selector, in window: NSWindow) -> AnyObject? {
        var next: NSResponder? = window.firstResponder
        while let responder = next {
            if responder.responds(to: action) { return responder }
            next = responder.nextResponder
        }
        return window.delegate?.responds(to: action) == true ? window.delegate : nil
    }

    /// Control plus a letter, with the letter's US-layout keycode as a keyboard sends it.
    private static func ctrl(_ letter: String) {
        guard let window = targetWindow, let ch = letter.lowercased().first, let code = keyCodes[ch],
              let ascii = ch.asciiValue, ch.isLetter else { return }
        let control = String(UnicodeScalar(ascii - 96))
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            guard let event = NSEvent.keyEvent(
                with: type, location: .zero, modifierFlags: .control, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, characters: control,
                charactersIgnoringModifiers: String(ch), isARepeat: false, keyCode: code) else { continue }
            window.sendEvent(event)
        }
    }

    /// A left click at `point` in `view`, sent to its window: the window's hit testing
    /// decides which view gets it.
    private static func click(_ view: NSView, at point: NSPoint, modifiers: NSEvent.ModifierFlags = []) {
        guard let window = view.window else { return }
        let events = [NSEvent.EventType.leftMouseDown, .leftMouseUp].compactMap {
            NSEvent.mouseEvent(
                with: $0, location: view.convert(point, to: nil), modifierFlags: modifiers,
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
        }
        guard events.count == 2 else { return }
        // The release waits in the queue: a control under the pointer (a button) tracks the
        // mouse until it comes, and anything else gets it from the event loop.
        NSApp.postEvent(events[1], atStart: false)
        window.sendEvent(events[0])
    }

    private static func drag(_ view: TerminalView, from: NSPoint, to: NSPoint) {
        let steps = 8
        for i in 0...steps + 1 {
            let t = Double(min(i, steps)) / Double(steps)
            let p = NSPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t)
            let type: NSEvent.EventType = i == 0 ? .leftMouseDown : (i == steps + 1 ? .leftMouseUp : .leftMouseDragged)
            sendMouse(type, to: view, at: p)
        }
    }

    /// Row `n` (from 1) of the sidebar of the focused window.
    private static func sidebarRow(_ n: String) -> SidebarListRow? {
        Int(n).flatMap { focusedGroup?.sidebar.rows[safe: $0 - 1] }
    }

    private static func agentRow(_ n: String) -> SidebarListRow? {
        Int(n).flatMap { focusedGroup?.sidebar.agentRows[safe: $0 - 1] }
    }

    /// A press on the middle of `from`, a move to the middle of `to` (nothing between for the
    /// same row: a click) and the release there, as events to the window: AppKit hit-tests
    /// the press and gives the rest to the view it hit.
    private static func dragRow(from: SidebarListRow, to: SidebarListRow, only: Range<Int> = 0..<4) {
        let end = to.convert(NSPoint(x: to.bounds.midX, y: to.bounds.midY), to: from)
        let types: [NSEvent.EventType] = from === to ? [.leftMouseDown, .leftMouseUp]
            : [.leftMouseDown, .leftMouseDragged, .leftMouseDragged, .leftMouseUp]
        for (i, type) in types.enumerated() where only.contains(i) {
            // A held drag stops on the target, not on the way to it.
            let t = only.count < 4 && i >= 2 ? 1 : CGFloat(i) / CGFloat(types.count - 1)
            sendMouse(type, to: from, at: NSPoint(x: from.bounds.midX + (end.x - from.bounds.midX) * t,
                                                  y: from.bounds.midY + (end.y - from.bounds.midY) * t))
        }
    }

    /// A left-button event at a point of the view (view points, may be outside it), through
    /// its window as AppKit delivers it.
    private static func sendMouse(_ type: NSEvent.EventType, to view: NSView, at point: NSPoint) {
        guard let window = view.window, let event = NSEvent.mouseEvent(
            with: type, location: view.convert(point, to: nil), modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { return }
        window.sendEvent(event)
    }

    private static func describe(_ menu: NSMenu?, depth: Int) -> String {
        guard let menu else { return "" }
        menu.update()
        return menu.items.map { item in
            if item.isSeparatorItem { return String(repeating: "  ", count: depth) + "---\n" }
            let key = item.keyEquivalent.isEmpty ? "" : " [\(item.keyEquivalentModifierMask.rawValue >> 16):\(item.keyEquivalent.debugDescription)]"
            // No window is key in smoke runs: validate terminal items against the focused
            // pane, as AppKit would with its window key.
            let enabled = item.action == #selector(TerminalView.performCoreAction(_:))
                ? focusedView?.validateMenuItem(item) ?? false : item.isEnabled
            let state = (enabled ? "" : " (disabled)") + (item.state == .on ? " (on)" : "")
                + (item.isHidden ? " (hidden)" : "")
            return String(repeating: "  ", count: depth) + item.title + key + state + "\n"
                + describe(item.submenu, depth: depth + 1)
        }.joined()
    }

    /// A window snapshots capture instead of the terminal (the Settings window).
    private static var snapshotOverride: NSWindow?

    /// Writes a PNG of one window of the app, then calls `done`. ScreenCaptureKit gives a
    /// process its own windows without the Screen Recording permission (`currentProcess`),
    /// also while no window is key and the app is not active. (`CGWindowListCreateImage`,
    /// used before, is deprecated since macOS 14.)
    private static func snapshot(to path: String, done: @escaping () -> Void) {
        guard let window = snapshotOverride ?? targetWindow else { return done() }
        if ProcessInfo.processInfo.environment["PYTTY_TRACE_EVENTS"] != nil { NSLog("pytty debug: snapshot \(path)") }
        guard #available(macOS 14.4, *) else {
            NSLog("pytty debug: snapshot needs macOS 14.4")
            return done()
        }
        let id = CGWindowID(window.windowNumber)
        // With its sheet on top, as the user sees it, and in full screen with the bar of its
        // title and tabs that AppKit keeps in a window of its own.
        let fullScreenBars = window.styleMask.contains(.fullScreen)
            ? NSApp.windows.filter { "\(Swift.type(of: $0))" == "NSToolbarFullScreenWindow" && $0.isVisible } : []
        let sheetIDs = ([window.attachedSheet].compactMap(\.self) + fullScreenBars).map { CGWindowID($0.windowNumber) }
        let screenFrame = (window.screen ?? NSScreen.main)?.frame ?? .zero
        let frame = fullScreenBars.isEmpty ? window.frame : screenFrame
        Task {
            defer { done() }
            do {
                let content = try await SCShareableContent.currentProcess
                guard let found = content.windows.first(where: { $0.windowID == id }) else {
                    return NSLog("pytty debug: snapshot failed, ScreenCaptureKit does not list window \(id)")
                }
                let filter: SCContentFilter
                let config = SCStreamConfiguration()
                let above = content.windows.filter { sheetIDs.contains($0.windowID) }
                if !above.isEmpty,
                   let display = content.displays.first(where: { $0.frame.intersects(found.frame) }) ?? content.displays.first {
                    // The window and its sheet composited, cropped to the window (top-left origin).
                    filter = SCContentFilter(display: display, including: [found] + above)
                    config.sourceRect = CGRect(x: frame.minX - screenFrame.minX, y: screenFrame.maxY - frame.maxY,
                                               width: frame.width, height: frame.height)
                    let scale = CGFloat(filter.pointPixelScale)
                    config.width = Int(frame.width * scale)
                    config.height = Int(frame.height * scale)
                } else {
                    filter = SCContentFilter(desktopIndependentWindow: found)
                    let scale = CGFloat(filter.pointPixelScale)
                    config.width = Int(filter.contentRect.width * scale)
                    config.height = Int(filter.contentRect.height * scale)
                    config.ignoreShadowsSingleWindow = true
                }
                config.showsCursor = false
                let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
                let rep = NSBitmapImageRep(cgImage: image)
                try rep.representation(using: .png, properties: [:])?.write(to: URL(filePath: path))
            } catch {
                NSLog("pytty debug: snapshot failed: \(error)")
            }
        }
    }
}

extension TerminalView {
    /// When this pane's first frames were rendered and shown.
    var timeline: PyTTYSurfaceTimeline? { surface.map { pytty_surface_debug_timeline($0) } }
}

/// Sends `count` precise (trackpad) scroll events of `points` each to a view, one per
/// refresh of the view's display.
private final class ScrollDriver: NSObject {
    private let view: TerminalView
    private let points: Double
    private var remaining: Int
    private let done: () -> Void
    private var link: CADisplayLink?
    /// Keeps the driver alive while its link runs.
    private static var running: Set<ScrollDriver> = []

    init(view: TerminalView, points: Double, count: Int, done: @escaping () -> Void) {
        self.view = view
        self.points = points
        remaining = count
        self.done = done
    }

    func start() {
        Self.running.insert(self)
        let link = view.displayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    @objc private func tick(_ link: CADisplayLink) {
        guard remaining > 0, let window = view.window,
              let cg = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
                               wheel1: Int32(points.rounded()), wheel2: 0, wheel3: 0) else {
            link.invalidate()
            Self.running.remove(self)
            return done()
        }
        remaining -= 1
        cg.location = window.convertPoint(toScreen: view.convert(NSPoint(x: 50, y: 50), to: nil))
        // A gesture in progress, as a trackpad sends it.
        cg.setIntegerValueField(.scrollWheelEventScrollPhase, value: 2)
        if let event = NSEvent(cgEvent: cg) { view.scrollWheel(with: event) }
    }
}
#endif
