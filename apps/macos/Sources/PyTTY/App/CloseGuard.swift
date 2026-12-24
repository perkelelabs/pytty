import AppKit
import PyTTYCore

/// Asks before closing ends running programs (`[window] confirm_close`). The core decides
/// when to ask: its `close_pane`, `close_tab`, `close_window` and `quit` emit
/// `PY_TTY_UI_CONFIRM_CLOSE` instead of closing busy panes; this shows the question and
/// gives the core the answer. Smoke runs log the question and close.
enum CloseGuard {
    static func ask(_ core: Core, request id: UInt64, in window: NSWindow?, log: (String) -> Void) {
        guard let request = core.closeRequest(id) else { return }
        let alert = NSAlert()
        alert.messageText = request.heading
        alert.informativeText = request.body
        alert.addButton(withTitle: request.confirm)
        alert.addButton(withTitle: "Cancel")
        if FocusPolicy.isSmokeTest {
            log("confirm close: \(alert.messageText) \(alert.informativeText)")
            NSLog("pytty smoke: confirm close: \(alert.messageText) \(alert.informativeText)")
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
}
