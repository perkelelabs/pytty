import AppKit
import KukkaCore

/// "2 programs are still running" before closing a pane, tab or window, or quitting
/// (`[window] confirm_close`). The core knows which panes run more than their shell.
enum CloseGuard {
    /// Calls `proceed` right away when nothing would be interrupted (or confirmation is off),
    /// else after the user agrees in a sheet on `window` (or an app-modal alert).
    static func confirm(_ core: Core, busy: Int, what: String, in window: NSWindow?, proceed: @escaping @MainActor () -> Void) {
        guard busy > 0, core.configBool("window.confirm_close") != false, !FocusPolicy.isSmokeTest else {
            proceed()
            return
        }
        let alert = NSAlert()
        alert.messageText = busy == 1 ? "A program is still running." : "\(busy) programs are still running."
        alert.informativeText = "Closing \(what) ends \(busy == 1 ? "it" : "them")."
        alert.addButton(withTitle: "Close")
        alert.addButton(withTitle: "Cancel")
        if let window {
            alert.beginSheetModal(for: window) { response in
                MainActor.assumeIsolated { if response == .alertFirstButtonReturn { proceed() } }
            }
        } else if alert.runModal() == .alertFirstButtonReturn {
            proceed()
        }
    }
}
