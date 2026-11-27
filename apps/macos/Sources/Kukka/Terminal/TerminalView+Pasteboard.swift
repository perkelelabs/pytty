import AppKit
import KukkaCore
import KukkaModel

extension NSPasteboard {
    private static let fileURLsOnly: [NSPasteboard.ReadingOptionKey: Any] = [.urlReadingFileURLsOnly: true]

    /// Shell-quoted paths of the files on this pasteboard, nil when there are none.
    var quotedFilePaths: String? {
        guard let urls = readObjects(forClasses: [NSURL.self], options: Self.fileURLsOnly) as? [URL],
              !urls.isEmpty else { return nil }
        // The core's POSIX rule, the same text as on Linux; the shell is not known here.
        return urls.map { url in
            guard let quoted = kukka_quote_path_posix(url.path) else { return url.path }
            defer { kukka_string_free(quoted) }
            return String(cString: quoted)
        }.joined(separator: " ")
    }

    /// What pasting or dropping this pasteboard into a terminal inserts: files become
    /// shell-quoted paths, anything else its plain text (URLs included).
    func terminalText() -> String? {
        quotedFilePaths ?? string(forType: .string) ?? (readObjects(forClasses: [NSURL.self]) as? [URL])?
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

    /// Pastes untrusted text (clipboard, drop, Services), asking first when the core says
    /// it could run commands.
    func paste(text: String) {
        guard !text.isEmpty, core.paste(text, pane: pane) == KUKKA_PASTE_OUTCOME_NEEDS_CONFIRMATION else { return }
        let alert = NSAlert()
        let lines = text.split(whereSeparator: \.isNewline).count
        alert.messageText = lines > 1 ? "Paste \(lines) lines?" : "Paste text that runs a command?"
        alert.informativeText = String(text.prefix(400))
        alert.addButton(withTitle: "Paste")
        alert.addButton(withTitle: "Cancel")
        let finish: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard let self, response == .alertFirstButtonReturn else { return }
            self.core.pasteUnchecked(text, pane: self.pane)
        }
        if let window { alert.beginSheetModal(for: window, completionHandler: finish) } else { finish(alert.runModal()) }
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
        window?.makeFirstResponder(self)
        // Trailing space like Terminal.app so several drops form an argument list.
        guard let text = pb.quotedFilePaths.map({ $0 + " " }) ?? pb.terminalText(), !text.isEmpty else { return false }
        paste(text: text)
        return true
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
        case #selector(useSelectionForFind(_:)): return core.hasSelection(pane)
        default: return true
        }
        let state = core.actionState(id, pane: pane)
        item.state = state.checked ? .on : .off
        return state.enabled
    }
}
