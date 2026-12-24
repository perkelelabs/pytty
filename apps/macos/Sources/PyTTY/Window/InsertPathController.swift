import AppKit
import Carbon.HIToolbox
import PyTTYModel
import Observation
import SwiftUI

/// Insert Path (core `insert_path`): a small list of the shell's folder at the text cursor
/// of a pane. Typed text filters (`pytty_app_insert_path_items` on each keystroke, the
/// matched characters bold), Up and Down select, Tab or Right completes a file name into the
/// filter (from its start, like a shell, keeping the list open) or goes into a folder, Left
/// goes up, Return types the path quoted for the shell (`pytty_app_insert_path_commit`; a path
/// that the core flags asks first, as dropped files do), Escape or a click elsewhere closes
/// it. With Shift, Option, Command or Control the keys edit the query (a Tab with them does
/// nothing: it would take the keyboard from the field). A click on a row selects it, a
/// double click types it; the field keeps the keyboard.
///
/// Without a list (`pytty_app_insert_path_start` fails) a note says why, in a panel of its
/// own that takes neither the keyboard nor the mouse: the next key in any pane closes it
/// (`keyInPane`); Escape, Return and Space in its own pane only close it, any other key goes
/// on to the pane. A click in a pane and another first responder of its window close it too
/// (`closeNote`).
///
/// Both are borderless, non-activating child panels of the pane's window (they move with
/// it): the list takes the keyboard while it shows (not in a smoke run, `FocusPolicy`) and
/// gives it back to the pane when it closes. Neither activates the app: with the app in the
/// background (an action from a script), or for a pane that is not on screen, nothing opens.
/// They close when their pane closes or goes to another window.
final class InsertPathController: NSObject, NSWindowDelegate {
    @Observable
    final class Model {
        /// Why there is no list; nil while the list shows.
        var reason: String?
        var directory = ""
        var query = ""
        var list = PathList.loading
        var selection = 0
    }

    let model = Model()
    private let core: Core
    let panel = InsertPathPanel()
    /// The note: a label in a borderless panel, which never becomes key.
    private let note = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
    private let label = NSTextField(labelWithString: "")
    /// The list or the note while one shows.
    var shown: NSPanel? { pane == nil ? nil : model.reason == nil ? panel : note }
    /// The pane the list types into; nil while it is closed.
    private(set) var pane: PaneID?
    private weak var view: TerminalView?
    /// The core window of `pane` when the list opened.
    private var coreWindow: UInt64 = 0
    /// The first responder of the note's window: the note closes when it changes.
    private var responder: NSKeyValueObservation?

    init(core: Core) {
        self.core = core
        super.init()
        panel.delegate = self
        panel.keys = { [weak self] in self?.key($0) ?? false }
        panel.contentViewController = NSHostingController(rootView: InsertPathView(
            model: model, query: { [weak self] in self?.update() }, commit: { [weak self] in self?.commit() }))
        note.isRestorable = false
        note.hasShadow = true
        note.backgroundColor = .windowBackgroundColor
        // Clicks go through to the pane.
        note.ignoresMouseEvents = true
        note.contentView?.addSubview(label)
    }

    /// Opens at the text cursor of `view`'s pane (`PY_TTY_UI_INSERT_PATH`).
    func show(at view: TerminalView) {
        close()
        guard let parent = view.window, NSApp.isActive || !FocusPolicy.takesFocus, parent.isVisible,
              !parent.isMiniaturized, !view.isHiddenOrHasHiddenAncestor,
              parent.tabGroup?.selectedWindow.map({ $0 === parent }) ?? true else { return }
        self.view = view
        pane = view.pane
        coreWindow = core.window(of: view.pane)
        model.query = ""
        switch core.insertPathStart(view.pane) {
        case let .success(directory):
            model.reason = nil
            model.directory = directory
            update()
        case let .failure(why):
            model.reason = why.message
        }
        guard let window = shown else { return }
        if let reason = model.reason {
            label.stringValue = reason
            label.sizeToFit()
            label.setFrameOrigin(NSPoint(x: 10, y: 10))
            note.setContentSize(NSSize(width: label.frame.width + 20, height: label.frame.height + 20))
            // VoiceOver reads its title, and announces it as an alert.
            note.title = reason
        }
        // Under the line of the cursor, or over it when the screen has no room below.
        let cursor = view.firstRect(forCharacterRange: NSRange(location: 0, length: 0), actualRange: nil)
        let screen = (parent.screen ?? NSScreen.main)?.visibleFrame ?? .infinite
        let size = window.frame.size
        let top = cursor.minY - size.height >= screen.minY ? cursor.minY : cursor.maxY + size.height
        window.setFrameTopLeftPoint(NSPoint(x: max(screen.minX, min(cursor.minX, screen.maxX - size.width)), y: top))
        parent.addChildWindow(window, ordered: .above)
        guard let reason = model.reason else { return FocusPolicy.show(panel) }
        FocusPolicy.shield(note)
        note.orderFrontRegardless()
        responder = parent.observe(\.firstResponder) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.closeNote() }
        }
        NSAccessibility.post(element: note, notification: .announcementRequested, userInfo: [
            .announcement: reason, .priority: NSAccessibilityPriorityLevel.high.rawValue,
        ])
    }

    /// Closes the list: the core forgets its folder, and the pane gets the keyboard back.
    func close() {
        guard let pane else { return }
        self.pane = nil
        responder = nil
        core.insertPathEnd(pane)
        // Only a panel that has the keyboard gives it back: after a click elsewhere it went
        // where the click was.
        let hadKeyboard = panel.isKeyWindow
        for window in [panel, note] {
            window.parent?.removeChildWindow(window)
            window.orderOut(nil)
        }
        guard hadKeyboard, let view, let window = view.window else { return }
        view.takeFocus()
        window.makeKey()
    }

    /// After a batch of core events: the list closes when its pane closed, or went to
    /// another core window or (its view) to another tab window.
    func paneMayHaveMoved() {
        guard let pane else { return }
        let window = core.window(of: pane)
        // A closed pane gets no focus back.
        if window == 0 { view = nil }
        if window != coreWindow || view?.window !== shown?.parent { close() }
    }

    /// A key down in `pane` while the note shows: it closes the note. True when the key only
    /// closes it (Escape, Return, Space in the note's own pane); any other key, and any key in
    /// another pane, goes on to the pane.
    func keyInPane(_ pane: PaneID, _ event: NSEvent) -> Bool {
        guard let own = self.pane, model.reason != nil else { return false }
        close()
        return pane == own && ([kVK_Escape, kVK_Return, kVK_ANSI_KeypadEnter].contains(Int(event.keyCode))
            || event.charactersIgnoringModifiers == " ")
    }

    /// The note closes on a click in any pane, and when its window's first responder changes.
    func closeNote() {
        if pane != nil, model.reason != nil { close() }
    }

    /// `PY_TTY_EVENT_KIND_INSERT_PATH_READY`: the folder that the list of `pane` asked for is
    /// read. Nothing for a list that closed or shows another pane.
    func ready(_ pane: PaneID) {
        if pane == self.pane { update() }
    }

    #if DEBUG || PYTTY_AUTOMATION
    /// The query as typing sets it (debug steps).
    func filter(_ query: String) {
        model.query = query
        update()
    }
    #endif

    private func update() {
        guard let pane, model.reason == nil else { return }
        model.list = core.insertPathItems(pane, directory: model.directory, query: model.query)
        model.selection = 0
    }

    /// A key down for the panel: true when it was a key of the list, false lets the query
    /// field have it (typed text, Delete).
    func key(_ event: NSEvent) -> Bool {
        guard model.reason == nil else { return false }
        let modifiers = event.modifierFlags.intersection([.shift, .command, .control, .option])
        // Tab with a modifier would move the keyboard out of the field.
        if Int(event.keyCode) == kVK_Tab, !modifiers.isEmpty { return true }
        guard modifiers.isEmpty else { return false }
        switch Int(event.keyCode) {
        case kVK_Escape: close()
        case kVK_Return, kVK_ANSI_KeypadEnter: commit()
        case kVK_Tab, kVK_RightArrow:
            complete()
        case kVK_LeftArrow: go(to: (model.directory as NSString).deletingLastPathComponent)
        case kVK_UpArrow, kVK_DownArrow:
            guard case let .ready(rows) = model.list, !rows.isEmpty else { break }
            let step = Int(event.keyCode) == kVK_UpArrow ? -1 : 1
            model.selection = (model.selection + step + rows.count) % rows.count
        default: return false
        }
        return true
    }

    private var selected: PathRow? {
        guard case let .ready(rows) = model.list else { return nil }
        return rows[safe: model.selection]
    }

    /// Tab or Right: completes a file name into the filter (keeping the list open) or goes into
    /// a folder (`pytty_app_insert_path_complete`).
    private func complete() {
        switch core.insertPathComplete(directory: model.directory, query: model.query, selected: model.selection) {
        case .none: break
        case let .query(text):
            model.query = text
            update()
            // Keep the caret at the end of the completed prefix so typing continues naturally.
            if let editor = panel.firstResponder as? NSTextView {
                editor.string = text
                let end = (text as NSString).length
                editor.selectedRange = NSRange(location: end, length: 0)
            }
        case let .folder(folder):
            go(to: folder)
        }
    }

    /// Another folder, with an empty query; the core reads it (Loading until READY).
    private func go(to directory: String) {
        guard directory != model.directory else { return }
        model.directory = directory
        model.query = ""
        update()
    }

    /// Return or a double click: types the selected path at the cursor, after the list closed.
    func commit() {
        guard let pane, let view, let row = selected else { return }
        let path = (model.directory as NSString).appendingPathComponent(row.name)
        close()
        if let quoted = core.insertPathCommit(pane, path: path) { view.paste(text: quoted, dropped: true) }
    }

    func windowDidResignKey(_ notification: Notification) { close() }
}

/// Takes the keyboard without activating the app; the keys of the list reach `keys` before
/// the query field, except while an input method composes there.
final class InsertPathPanel: NSPanel {
    static let listSize = NSSize(width: 420, height: 300)
    var keys: ((NSEvent) -> Bool)?

    init() {
        super.init(contentRect: NSRect(origin: .zero, size: Self.listSize),
                   styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        // For VoiceOver and the `window:` step of smoke runs; a borderless panel shows none.
        title = "Insert Path"
        isRestorable = false
        hasShadow = true
        backgroundColor = .windowBackgroundColor
    }

    /// Not in a smoke run: AppKit also gives the keyboard to a child window that may take it
    /// (when a tab moves to another window).
    override var canBecomeKey: Bool { FocusPolicy.takesFocus }

    override func sendEvent(_ event: NSEvent) {
        let composing = (firstResponder as? NSTextView)?.hasMarkedText() == true
        if event.type == .keyDown, !composing, keys?(event) == true { return }
        super.sendEvent(event)
    }
}

private struct InsertPathView: View {
    @Bindable var model: InsertPathController.Model
    let query: () -> Void
    let commit: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(model.directory).font(.caption).foregroundStyle(.secondary)
                .lineLimit(1).truncationMode(.head)
                .padding([.horizontal, .top], 8)
            TextField("Filter", text: $model.query)
                .textFieldStyle(.plain)
                .accessibilityLabel("Filter files and folders in \((model.directory as NSString).lastPathComponent)")
                .focused($focused)
                .onChange(of: model.query) { query() }
                .padding(8)
            Divider()
            rows
        }
        .frame(width: InsertPathPanel.listSize.width, height: InsertPathPanel.listSize.height)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Insert Path")
        .onAppear { focused = true }
    }

    /// Plain views, not a List: a click on a row must not take the keyboard from the field.
    @ViewBuilder private var rows: some View {
        switch model.list {
        case .loading: status("Loading\u{2026}")
        case let .failed(text): status(text)
        case let .ready(rows) where rows.isEmpty: status(model.query.isEmpty ? "The folder is empty" : "No name matches")
        case let .ready(rows):
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(spacing: 0) {
                        ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                            HStack {
                                Image(systemName: row.folder ? "folder" : "doc").foregroundStyle(.secondary).frame(width: 18)
                                Text(bolded(row.name, row.matched)).lineLimit(1).truncationMode(.middle)
                                Spacer(minLength: 0)
                            }
                            .padding(.horizontal, 8).padding(.vertical, 4)
                            .background(index == model.selection ? Color.accentColor.opacity(0.25) : Color.clear)
                            .contentShape(Rectangle())
                            .onTapGesture {
                                model.selection = index
                                focused = true
                                // Not for VoiceOver's press: its current event may be a key,
                                // and clickCount raises for any but a mouse event.
                                if let event = NSApp.currentEvent, [.leftMouseDown, .leftMouseUp].contains(event.type),
                                   event.clickCount == 2 { commit() }
                            }
                            .accessibilityElement(children: .ignore)
                            // VoiceOver's press (the element drops the tap) selects the row.
                            .accessibilityAction {
                                model.selection = index
                                focused = true
                            }
                            .accessibilityLabel(row.folder ? "\(row.name), Folder" : row.name)
                            .accessibilityAddTraits(index == model.selection ? [.isButton, .isSelected] : .isButton)
                            .id(index)
                        }
                    }
                }
                .onChange(of: model.selection) { proxy.scrollTo(model.selection) }
            }
        }
    }

    private func status(_ text: String) -> some View {
        Text(text).foregroundStyle(.secondary).padding(8).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
