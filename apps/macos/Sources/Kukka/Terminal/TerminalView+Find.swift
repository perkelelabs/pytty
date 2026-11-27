import AppKit
import KukkaCore
import KukkaModel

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
        bar.alphaValue = 1
        kukka_app_set_search_cover(core.handle, pane.raw, 0, 0, false)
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
        updateFindTranslucency()
    }

    /// New output while the bar is open: the core searched it as it came; refresh the count.
    func refreshFindStatus() {
        guard let bar = findBar, !bar.isHidden, !bar.pattern.isEmpty, !bar.hasError else { return }
        bar.show(status: core.searchStatus(pane))
    }

    /// The bar is translucent while the selected match shows under it, where the scrollback
    /// did not permit to scroll the match clear (ADR 0003). Called after a search update, a
    /// new query, a placement and each frame of the pane (`outputDidChange`: every source of
    /// a scroll marks the pane dirty).
    func updateFindTranslucency() {
        guard let bar = findBar, !bar.isHidden else { return }
        let covered = kukka_app_search_match_covered(core.handle, pane.raw)
        bar.alphaValue = covered ? Self.coveredFindAlpha : 1
    }

    private static let coveredFindAlpha: CGFloat = 0.35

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

    /// Sizes the bar for the pane (at each resize), hides the controls that do not fit and
    /// gives the core the area that the bar covers.
    func positionFindBar() {
        guard let bar = findBar, !bar.isHidden else { return }
        let (width, shown) = FindBarLayout.compute(paneWidth: bounds.width)
        let margin = FindBarLayout.margin
        bar.show(controls: shown)
        bar.frame = NSRect(x: bounds.maxX - width - margin, y: margin, width: width, height: FindBarLayout.height)
        let cover = FindBarLayout.cover(bar: bar.frame, scale: scale)
        kukka_app_set_search_cover(core.handle, pane.raw, cover.left, cover.bottom, true)
        updateFindTranslucency()
    }

    private func runSearch() {
        guard let bar = findBar else { return }
        switch core.search(pane, pattern: bar.pattern, regex: bar.isRegex, caseSensitive: bar.caseSensitive) {
        case .success(let status): bar.show(status: status)
        case .failure(let error): bar.show(status: nil, error: error.message)
        }
        updateFindTranslucency()
    }
}
