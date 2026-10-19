import AppKit
import KukkaModel

extension NSPasteboard {
    private static let fileURLsOnly: [NSPasteboard.ReadingOptionKey: Any] = [.urlReadingFileURLsOnly: true]

    /// Shell-quoted paths of the files on this pasteboard, nil when there are none.
    var quotedFilePaths: String? {
        guard let urls = readObjects(forClasses: [NSURL.self], options: Self.fileURLsOnly) as? [URL],
              !urls.isEmpty else { return nil }
        return ShellEscape.quotePaths(urls.map(\.path))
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

    @IBAction func copy(_ sender: Any?) {
        guard let text = surface.selectionText() else { return }
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)
    }

    @IBAction func paste(_ sender: Any?) {
        guard let text = NSPasteboard.general.terminalText(), !text.isEmpty else { return }
        surface.paste(text)
    }

    // MARK: Drag and drop

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        sender.draggingPasteboard.canReadObject(forClasses: [NSURL.self, NSString.self]) ? .copy : []
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        let pb = sender.draggingPasteboard
        window?.makeFirstResponder(self)
        if let paths = pb.quotedFilePaths {
            // Trailing space like Terminal.app so several drops form an argument list.
            surface.paste(paths + " ")
            return true
        }
        guard let text = pb.terminalText(), !text.isEmpty else { return false }
        surface.paste(text)
        return true
    }

    // MARK: Services (as a requestor: e.g. "Search with Google" on the selection)

    override func validRequestor(forSendType sendType: NSPasteboard.PasteboardType?,
                                 returnType: NSPasteboard.PasteboardType?) -> Any? {
        let canSend = sendType == nil || (sendType == .string && surface.hasSelection)
        let canReceive = returnType == nil || returnType == .string
        if canSend, canReceive, sendType != nil || returnType != nil { return self }
        return super.validRequestor(forSendType: sendType, returnType: returnType)
    }
}

extension TerminalView: NSServicesMenuRequestor {
    func writeSelection(to pboard: NSPasteboard, types: [NSPasteboard.PasteboardType]) -> Bool {
        guard let text = surface.selectionText() else { return false }
        pboard.declareTypes([.string], owner: nil)
        return pboard.setString(text, forType: .string)
    }

    func readSelection(from pboard: NSPasteboard) -> Bool {
        guard let text = pboard.string(forType: .string) else { return false }
        surface.paste(text)
        return true
    }
}

extension TerminalView: NSMenuItemValidation {
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(copy(_:)):
            return surface.hasSelection
        case #selector(paste(_:)):
            return NSPasteboard.general.canReadObject(forClasses: [NSURL.self, NSString.self])
        default:
            return true
        }
    }
}
