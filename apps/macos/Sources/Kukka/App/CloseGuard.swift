import AppKit
import KukkaCore

/// Asks before closing ends running programs (`[window] confirm_close`). The core decides
/// when to ask: its `close_pane`, `close_tab`, `close_window` and `quit` emit
/// `KUKKA_UI_CONFIRM_CLOSE` instead of closing busy panes; this shows the question and
/// gives the core the answer. Smoke runs log the question and close.
enum CloseGuard {
    static func ask(_ core: Core, request id: UInt64, in window: NSWindow?, log: (String) -> Void) {
        guard let request = core.closeRequest(id) else { return }
        let alert = NSAlert()
        alert.messageText = switch request.action {
        case KUKKA_CLOSE_ACTION_TAB: "Close this tab?"
        case KUKKA_CLOSE_ACTION_WINDOW: "Close this window?"
        case KUKKA_CLOSE_ACTION_QUIT: "Quit Kukka?"
        default: "Close this pane?"
        }
        alert.informativeText = running(request)
        alert.addButton(withTitle: request.action == KUKKA_CLOSE_ACTION_QUIT ? "Quit" : "Close")
        alert.addButton(withTitle: "Cancel")
        if FocusPolicy.isSmokeTest {
            log("confirm close: \(alert.messageText) \(alert.informativeText)")
            NSLog("kukka smoke: confirm close: \(alert.messageText) \(alert.informativeText)")
            core.confirmClose(id, proceed: true)
            return
        }
        let answer = { (response: NSApplication.ModalResponse) in
            core.confirmClose(id, proceed: response == .alertFirstButtonReturn)
        }
        if let window, window.attachedSheet == nil {
            alert.beginSheetModal(for: window) { response in MainActor.assumeIsolated { answer(response) } }
        } else {
            answer(alert.runModal())
        }
    }

    /// "vim is still running.", "vim and cargo are still running.", "3 programs are ...".
    static func running(_ request: Core.CloseRequest) -> String {
        let names = request.programs
        let ending = "Closing ends \(request.busyCount == 1 ? "it" : "them")."
        guard names.count == request.busyCount, !names.isEmpty else {
            return request.busyCount == 1 ? "A program is still running. \(ending)"
                : "\(request.busyCount) programs are still running. \(ending)"
        }
        let list = ListFormatter.localizedString(byJoining: names)
        return "\(list) \(names.count == 1 ? "is" : "are") still running. \(ending)"
    }
}
