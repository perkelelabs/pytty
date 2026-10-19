import AppKit

/// Services kukka offers to other apps (declared under NSServices in Info.plist):
/// Finder > Services > "New kukka Window Here" / "New kukka Tab Here".
final class ServiceProvider: NSObject {
    private static let fileURLsOnly: [NSPasteboard.ReadingOptionKey: Any] = [.urlReadingFileURLsOnly: true]

    @objc func openTab(_ pboard: NSPasteboard, userData: String?, error: AutoreleasingUnsafeMutablePointer<NSString>) {
        open(pboard, tab: true)
    }

    @objc func openWindow(_ pboard: NSPasteboard, userData: String?, error: AutoreleasingUnsafeMutablePointer<NSString>) {
        open(pboard, tab: false)
    }

    private func open(_ pboard: NSPasteboard, tab: Bool) {
        // Finder sends file URLs; text services send a selected path as plain text.
        var urls = pboard.readObjects(forClasses: [NSURL.self], options: Self.fileURLsOnly) as? [URL] ?? []
        if urls.isEmpty, let path = pboard.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !path.isEmpty {
            urls = [URL(filePath: (path as NSString).expandingTildeInPath)]
        }
        for url in urls {
            AppDelegate.shared.openTerminal(at: url, asTab: tab)
        }
    }
}
