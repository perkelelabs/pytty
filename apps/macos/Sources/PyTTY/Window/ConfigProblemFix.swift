import AppKit

/// The fix button of a config problem (banner and Problems page): asks first when the core
/// says so (it removes settings that are not faulty), then calls the core, which writes the
/// file only when it still has the same faulty entry at the same place.
enum ConfigProblemFix {
    static func run(_ problem: ConfigProblemInfo, in window: NSWindow?) {
        guard !problem.confirmHeading.isEmpty else { return apply(problem, in: window) }
        let alert = NSAlert()
        alert.messageText = problem.confirmHeading
        alert.informativeText = problem.confirmBody
        alert.alertStyle = .warning
        alert.addButton(withTitle: "Cancel")  // the default button
        let accept = alert.addButton(withTitle: problem.confirmAccept)
        accept.hasDestructiveAction = true
        let answer: (NSApplication.ModalResponse) -> Void = {
            if $0 == .alertSecondButtonReturn { apply(problem, in: window) }
        }
        if let window {
            alert.beginSheetModal(for: window, completionHandler: answer)
        } else {
            answer(alert.runModal())
        }
    }

    private static func apply(_ problem: ConfigProblemInfo, in window: NSWindow?) {
        guard let message = AppDelegate.shared.core.fixConfigProblem(problem.text) else { return }
        let alert = NSAlert()
        alert.messageText = "Could not fix the problem"
        alert.informativeText = message
        alert.alertStyle = .warning
        if let window {
            alert.beginSheetModal(for: window)
        } else {
            alert.runModal()
        }
    }
}
