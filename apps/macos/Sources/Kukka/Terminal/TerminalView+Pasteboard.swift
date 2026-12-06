import AppKit
import KukkaCore
import KukkaModel

extension NSPasteboard {
    private static let fileURLsOnly: [NSPasteboard.ReadingOptionKey: Any] = [.urlReadingFileURLsOnly: true]

    /// The file URLs on this pasteboard, nil when there are none.
    var filePaths: [String]? {
        guard let urls = readObjects(forClasses: [NSURL.self], options: Self.fileURLsOnly) as? [URL],
              !urls.isEmpty else { return nil }
        return urls.map(\.path)
    }

    /// What pasting this pasteboard into a terminal inserts: its plain text (URLs included).
    func terminalText() -> String? {
        string(forType: .string) ?? (readObjects(forClasses: [NSURL.self]) as? [URL])?
            .map(\.absoluteString).joined(separator: " ")
    }
}

extension TerminalView {
    static let dropTypes: [NSPasteboard.PasteboardType] = [.fileURL, .URL, .string]

    // Standard selectors, so Services, the Edit menu and AppKit find them; both go
    // through the core's actions.
    @IBAction func copy(_ sender: Any?) { core.perform("copy", pane: pane) }
    @IBAction func paste(_ sender: Any?) { core.perform("paste", pane: pane) }
    @IBAction override func selectAll(_ sender: Any?) { core.perform("select_all", pane: pane) }
    @IBAction func undo(_ sender: Any?) { core.perform("undo_close", pane: pane) }

    /// Pastes untrusted text (clipboard, drop, Services), asking first when the core says
    /// it could run commands.
    /// `dropped` asks even when the core would paste, saying why (dropped paths it flags).
    func paste(text: String, dropped: Bool = false) {
        guard !text.isEmpty,
              dropped || core.paste(text, pane: pane) == KUKKA_PASTE_OUTCOME_NEEDS_CONFIRMATION else { return }
        let alert = NSAlert()
        let lines = text.split(whereSeparator: \.isNewline).count
        alert.messageText = lines > 1 ? "Paste \(lines) lines?" : "Paste text that runs a command?"
        alert.informativeText = core.textPreview(text)
        if dropped { alert.informativeText = core.droppedPathsWarning + "\n\n" + alert.informativeText }
        alert.addButton(withTitle: "Paste")
        alert.addButton(withTitle: "Cancel")
        let finish: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard let self, response == .alertFirstButtonReturn else { return }
            self.core.pasteUnchecked(text, pane: self.pane)
        }
        if let window { alert.beginSheetModal(for: window, completionHandler: finish) } else { finish(alert.runModal()) }
    }

    /// Pastes what `pb` holds: files as paths quoted by the core for the shell, anything else
    /// its text. Returns whether there was something to paste.
    func insert(_ pb: NSPasteboard, trailingSpace: Bool = false) -> Bool {
        if let paths = pb.filePaths {
            guard let dropped = core.droppedPaths(paths, pane: pane) else { return false }
            paste(text: dropped.text + (trailingSpace ? " " : ""), dropped: dropped.confirm)
            return true
        }
        guard let text = pb.terminalText(), !text.isEmpty else { return false }
        paste(text: text)
        return true
    }

    /// Paste Escaped: the text of `pb` as one argument, quoted for the shell by the core;
    /// text that the core flags asks first, in the dialog of dropped files.
    func pasteEscaped(_ pb: NSPasteboard) {
        guard let text = pb.terminalText(), let quoted = core.pasteEscaped(text, pane: pane) else { return }
        paste(text: quoted, dropped: true)
    }

    /// A program asks to read the clipboard (OSC 52): with `confirm`, ask first.
    func answerClipboardRead(primary: Bool, confirm: Bool) {
        let text = NSPasteboard.general.string(forType: .string)
        guard confirm else {
            core.answerClipboardRead(pane, primary: primary, text: text)
            return
        }
        guard let window, !FocusPolicy.isSmokeTest else {
            core.answerClipboardRead(pane, primary: primary, text: nil)
            return
        }
        let alert = NSAlert()
        alert.messageText = "Allow the program in this terminal to read the clipboard?"
        alert.informativeText = "It asked for the clipboard's contents with OSC 52. Only allow programs you trust, "
            + "including over SSH. Set clipboard.osc52_read to always allow or deny."
        alert.addButton(withTitle: "Allow Once")
        alert.addButton(withTitle: "Deny")
        alert.beginSheetModal(for: window) { [weak self] response in
            guard let self else { return }
            self.core.answerClipboardRead(self.pane, primary: primary,
                                          text: response == .alertFirstButtonReturn ? text : nil)
        }
    }

    // MARK: Drag and drop

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        sender.draggingPasteboard.canReadObject(forClasses: [NSURL.self, NSString.self]) ? .copy : []
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        let pb = sender.draggingPasteboard
        takeFocus()
        // Trailing space like Terminal.app so several drops form an argument list.
        return insert(pb, trailingSpace: true)
    }

    // MARK: Services (as a requestor: e.g. "Search with Google" on the selection)

    override func validRequestor(forSendType sendType: NSPasteboard.PasteboardType?,
                                 returnType: NSPasteboard.PasteboardType?) -> Any? {
        let canSend = sendType == nil || (sendType == .string && core.hasSelection(pane))
        let canReceive = returnType == nil || returnType == .string
        if canSend, canReceive, sendType != nil || returnType != nil { return self }
        return super.validRequestor(forSendType: sendType, returnType: returnType)
    }
}

extension TerminalView: NSServicesMenuRequestor {
    func writeSelection(to pboard: NSPasteboard, types: [NSPasteboard.PasteboardType]) -> Bool {
        guard let text = core.selectionText(pane) else { return false }
        pboard.declareTypes([.string], owner: nil)
        return pboard.setString(text, forType: .string)
    }

    func readSelection(from pboard: NSPasteboard) -> Bool {
        guard let text = pboard.string(forType: .string) else { return false }
        paste(text: text)
        return true
    }
}

extension TerminalView: NSMenuItemValidation {
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        let id: String
        switch item.action {
        case #selector(performCoreAction(_:)): id = item.representedObject as? String ?? ""
        case #selector(copy(_:)): id = "copy"
        case #selector(paste(_:)): id = "paste"
        case #selector(selectAll(_:)): id = "select_all"
        case #selector(undo(_:)): id = "undo_close"
        case #selector(useSelectionForFind(_:)): return core.hasSelection(pane)
        default: return true
        }
        let state = core.actionState(id, pane: pane)
        item.state = state.checked ? .on : .off
        return state.enabled
    }
}
