import AppKit

// The find bar of a pane. The core searches the screen and scrollback, highlights every
// match in the frames, and moves the selected match (find_next / find_previous).

extension TerminalView {
    var isFindBarVisible: Bool { findBar?.isHidden == false }

    /// Shows the bar (core `ShowFind`, cmd+f) and focuses its field.
    func showFindBar() {
        let bar = findBar ?? makeFindBar()
        bar.isHidden = false
        positionFindBar()
        window?.makeFirstResponder(bar.field)
        bar.field.selectText(nil)
        if !bar.pattern.isEmpty { runSearch() }
    }

    func closeFindBar() {
        guard let bar = findBar, !bar.isHidden else { return }
        bar.isHidden = true
        _ = core.search(pane, pattern: "", regex: false, caseSensitive: nil)
        window?.makeFirstResponder(self)
    }

    /// cmd+e: the selection becomes the search (and the system find pasteboard).
    @IBAction func useSelectionForFind(_ sender: Any?) {
        guard let text = core.selectionText(pane), !text.isEmpty else { return }
        let pb = NSPasteboard(name: .find)
        pb.clearContents()
        pb.setString(text, forType: .string)
        let bar = findBar ?? makeFindBar()
        bar.isHidden = false
        positionFindBar()
        bar.pattern = text
    }

    /// The selected match moved (`SearchUpdated`).
    func findStatusChanged(total: Int, selected: Int?) {
        guard let bar = findBar, !bar.isHidden, !bar.hasError else { return }
        bar.show(status: SearchStatus(total: total, selected: selected))
    }

    /// New output while the bar is open: the core searched it as it came; refresh the count.
    func refreshFindStatus() {
        guard let bar = findBar, !bar.isHidden, !bar.pattern.isEmpty, !bar.hasError else { return }
        bar.show(status: core.searchStatus(pane))
    }

    private func makeFindBar() -> FindBar {
        let bar = FindBar()
        bar.onChange = { [weak self] _, _, _ in self?.runSearch() }
        bar.onNext = { [weak self] in
            if let self { self.core.perform("find_next", pane: self.pane) }
        }
        bar.onPrevious = { [weak self] in
            if let self { self.core.perform("find_previous", pane: self.pane) }
        }
        bar.onClose = { [weak self] in self?.closeFindBar() }
        bar.autoresizingMask = [.minXMargin, .maxYMargin]
        addSubview(bar)
        findBar = bar
        return bar
    }

    private func positionFindBar() {
        guard let bar = findBar else { return }
        let size = bar.fittingSize
        let width = min(max(size.width, 360), bounds.width - 16)
        bar.frame = NSRect(x: bounds.maxX - width - 8, y: 8, width: width, height: size.height)
    }

    private func runSearch() {
        guard let bar = findBar else { return }
        switch core.search(pane, pattern: bar.pattern, regex: bar.isRegex, caseSensitive: bar.caseSensitive) {
        case .success(let status): bar.show(status: status)
        case .failure(let error): bar.show(status: nil, error: error.message)
        }
    }
}
