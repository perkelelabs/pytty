import AppKit
import Carbon.HIToolbox
import KukkaModel
import Observation
import SwiftUI

/// Insert Path (core `insert_path`): a small list of the shell's folder at the text cursor
/// of a pane. Typed text filters (`kukka_app_insert_path_items` on each keystroke, the
/// matched characters bold), Up and Down select, Tab or Right goes into a folder, Left goes
/// up, Return types the path quoted for the shell (`kukka_app_insert_path_commit`; a path
/// that the core flags asks first, as dropped files do), Escape or a click elsewhere closes
/// it. With Shift, Option, Command or Control the keys edit the query.
///
/// Without a list (`kukka_app_insert_path_start` fails) a note says why. It does not take
/// the keyboard: the next key in the pane closes it (`keyInPane`); Escape, Return and Space
/// only close it, any other key goes on to the pane.
///
/// A borderless, non-activating child panel of the pane's window (it moves with it): the
/// list takes the keyboard while it shows (not in a smoke run, `FocusPolicy`) and gives it
/// back to the pane when it closes. It never activates the app: with the app in the
/// background (an action from a script), or for a pane that is not on screen, it does not
/// open. It closes when its pane closes or goes to another window.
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
    /// The pane the list types into; nil while it is closed.
    private(set) var pane: PaneID?
    private weak var view: TerminalView?
    /// The core window of `pane` when the list opened.
    private var coreWindow: UInt64 = 0

    init(core: Core) {
        self.core = core
        super.init()
        panel.delegate = self
        panel.keys = { [weak self] in self?.key($0) ?? false }
        panel.contentViewController = NSHostingController(rootView: InsertPathView(
            model: model, query: { [weak self] in self?.update() }))
    }

    /// Opens at the text cursor of `view`'s pane (`KUKKA_UI_INSERT_PATH`).
    func show(at view: TerminalView) {
        close()
        guard let parent = view.window, NSApp.isActive || FocusPolicy.isSmokeTest, parent.isVisible,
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
        if let content = panel.contentView { panel.setContentSize(content.fittingSize) }
        // Under the line of the cursor, or over it when the screen has no room below.
        let cursor = view.firstRect(forCharacterRange: NSRange(location: 0, length: 0), actualRange: nil)
        let screen = (parent.screen ?? NSScreen.main)?.visibleFrame ?? .infinite
        let size = panel.frame.size
        let top = cursor.minY - size.height >= screen.minY ? cursor.minY : cursor.maxY + size.height
        panel.setFrameTopLeftPoint(NSPoint(x: max(screen.minX, min(cursor.minX, screen.maxX - size.width)), y: top))
        // The note lets clicks through to the pane, and VoiceOver reads it as an alert.
        panel.ignoresMouseEvents = model.reason != nil
        panel.takesKeyboard = model.reason == nil && !FocusPolicy.isSmokeTest
        panel.title = model.reason ?? "Insert Path"
        parent.addChildWindow(panel, ordered: .above)
        guard let reason = model.reason else { return FocusPolicy.show(panel) }
        FocusPolicy.shield(panel)
        panel.orderFrontRegardless()
        NSAccessibility.post(element: panel, notification: .announcementRequested, userInfo: [
            .announcement: reason, .priority: NSAccessibilityPriorityLevel.high.rawValue,
        ])
    }

    /// Closes the list: the core forgets its folder, and the pane gets the keyboard back.
    func close() {
        guard let pane else { return }
        self.pane = nil
        core.insertPathEnd(pane)
        // Only a panel that has the keyboard gives it back: after a click elsewhere it went
        // where the click was.
        let hadKeyboard = panel.isKeyWindow
        panel.parent?.removeChildWindow(panel)
        panel.orderOut(nil)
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
        if window != coreWindow || view?.window !== panel.parent { close() }
    }

    /// A key down in `pane` while the note of `pane` shows: it closes the note. True when
    /// the key only closes it (Escape, Return, Space); any other key goes on to the pane.
    func keyInPane(_ pane: PaneID, _ event: NSEvent) -> Bool {
        guard pane == self.pane, model.reason != nil else { return false }
        close()
        return [kVK_Escape, kVK_Return, kVK_ANSI_KeypadEnter].contains(Int(event.keyCode))
            || event.charactersIgnoringModifiers == " "
    }

    /// `KUKKA_EVENT_KIND_INSERT_PATH_READY`: the folder that the list of `pane` asked for is
    /// read. Nothing for a list that closed or shows another pane.
    func ready(_ pane: PaneID) {
        if pane == self.pane { update() }
    }

    /// The query as typing sets it (debug steps).
    func filter(_ query: String) {
        model.query = query
        update()
    }

    private func update() {
        guard let pane, model.reason == nil else { return }
        model.list = core.insertPathItems(pane, directory: model.directory, query: model.query)
        model.selection = 0
    }

    /// A key down for the panel: true when it was a key of the list, false lets the query
    /// field have it (typed text, Delete).
    func key(_ event: NSEvent) -> Bool {
        guard model.reason == nil,
              event.modifierFlags.intersection([.shift, .command, .control, .option]).isEmpty else { return false }
        switch Int(event.keyCode) {
        case kVK_Escape: close()
        case kVK_Return, kVK_ANSI_KeypadEnter: commit()
        case kVK_Tab, kVK_RightArrow:
            if let row = selected, row.folder { go(to: (model.directory as NSString).appendingPathComponent(row.name)) }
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

    /// Another folder, with an empty query; the core reads it (Loading until READY).
    private func go(to directory: String) {
        guard directory != model.directory else { return }
        model.directory = directory
        model.query = ""
        update()
    }

    /// Return: types the selected path at the cursor, after the list closed.
    private func commit() {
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
    var keys: ((NSEvent) -> Bool)?
    /// The list, outside smoke runs; never the note. AppKit can also give the keyboard to a
    /// child window that may take it (when a tab moves to another window).
    var takesKeyboard = false

    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 420, height: 300),
                   styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        // For VoiceOver and the `window:` step of smoke runs; a borderless panel shows none.
        title = "Insert Path"
        isRestorable = false
        hasShadow = true
        backgroundColor = .windowBackgroundColor
    }

    override var canBecomeKey: Bool { takesKeyboard }

    override func sendEvent(_ event: NSEvent) {
        let composing = (firstResponder as? NSTextView)?.hasMarkedText() == true
        if event.type == .keyDown, !composing, keys?(event) == true { return }
        super.sendEvent(event)
    }
}

private struct InsertPathView: View {
    @Bindable var model: InsertPathController.Model
    let query: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        if let reason = model.reason {
            Text(reason).padding(10).fixedSize()
        } else {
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
            .frame(width: 420, height: 300)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Insert Path")
            .onAppear { focused = true }
        }
    }

    @ViewBuilder private var rows: some View {
        switch model.list {
        case .loading: status("Loading\u{2026}")
        case let .failed(text): status(text)
        case let .ready(rows) where rows.isEmpty: status(model.query.isEmpty ? "The folder is empty" : "No name matches")
        case let .ready(rows):
            ScrollViewReader { proxy in
                List(Array(rows.enumerated()), id: \.offset) { index, row in
                    HStack {
                        Image(systemName: row.folder ? "folder" : "doc").foregroundStyle(.secondary).frame(width: 18)
                        Text(bolded(row.name, row.matched)).lineLimit(1).truncationMode(.middle)
                    }
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(row.folder ? "\(row.name), Folder" : row.name)
                    .accessibilityAddTraits(index == model.selection ? .isSelected : [])
                    .id(index)
                    .listRowBackground(index == model.selection ? Color.accentColor.opacity(0.25) : Color.clear)
                }
                .listStyle(.plain)
                .onChange(of: model.selection) { proxy.scrollTo(model.selection) }
            }
        }
    }

    private func status(_ text: String) -> some View {
        Text(text).foregroundStyle(.secondary).padding(8).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
