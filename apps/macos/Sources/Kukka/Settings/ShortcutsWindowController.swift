import AppKit
import SwiftUI

/// The keyboard shortcuts (core `show_shortcuts`): every action with its shortcut as the
/// core's bindings define it, searchable.
final class ShortcutsWindowController: NSWindowController {
    private let hosting: NSHostingController<ShortcutsView>

    init(core: Core) {
        hosting = NSHostingController(rootView: ShortcutsView(actions: core.actionList()))
        hosting.sizingOptions = []
        let window = NSWindow(contentViewController: hosting)
        window.title = "Keyboard Shortcuts"
        window.styleMask = [.titled, .closable, .resizable]
        window.setContentSize(NSSize(width: 460, height: 560))
        window.isRestorable = false
        super.init(window: window)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Shows the shortcuts as bound now (the config may have changed them).
    func show(core: Core) {
        hosting.rootView = ShortcutsView(actions: core.actionList())
        if window?.isVisible != true { window?.center() }
        if let window { FocusPolicy.show(window) }
    }
}

struct ShortcutsView: View {
    let actions: [CoreActionInfo]
    @State private var filter = ""

    var body: some View {
        List(actions.filter { filter.isEmpty || $0.title.localizedCaseInsensitiveContains(filter) }) { action in
            HStack {
                Text(action.title)
                Spacer()
                Text(action.shortcutLabel).foregroundStyle(.secondary).monospaced()
            }
        }
        .searchable(text: $filter, placement: .toolbar)
    }
}
