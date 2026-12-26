import SwiftUI
import UIKit

/// Where the pages are, for the highlight in the tab bar.
@Observable
final class PagerPosition {
    static let shared = PagerPosition()
    /// 1.5 is in the middle between the second and the third tab.
    fileprivate(set) var page = 0.0
    fileprivate(set) var nearest = 0
}

/// The terminals of a space side by side, as pages that follow the finger.
struct TerminalPager: UIViewRepresentable {
    let space: Core.Space

    func makeUIView(context: Context) -> PagerView { PagerView() }
    func updateUIView(_ view: PagerView, context: Context) {
        guard space != (view.pendingSpace ?? view.shownSpace) else { return }
        let needsDispatch = view.pendingSpace == nil
        view.pendingSpace = space
        guard needsDispatch else { return }
        // Later: it changes what other views show, which SwiftUI does not allow during an update.
        DispatchQueue.main.async {
            guard let next = view.pendingSpace else { return }
            view.pendingSpace = nil
            view.show(next)
        }
    }
}

/// Only the page where it settles has the focus, the keyboard and the size of its session. The
/// pages next to it are previews.
final class PagerView: UIView, UIScrollViewDelegate {
    private let scroll = UIScrollView()
    private var space: Core.Space?
    fileprivate var pendingSpace: Core.Space?
    fileprivate var shownSpace: Core.Space? { space }
    /// The page of the last settling.
    private var current: TerminalView?
    /// Where an animation without a finger goes.
    private var goal: UInt64?

    private var tabs: [Core.Tab] { space?.tabs ?? [] }
    private var width: CGFloat { max(1, scroll.bounds.width) }
    private var isMoving: Bool { scroll.isTracking || scroll.isDragging || scroll.isDecelerating }

    override init(frame: CGRect) {
        super.init(frame: frame)
        clipsToBounds = true
        scroll.isPagingEnabled = true
        scroll.alwaysBounceHorizontal = true
        scroll.showsHorizontalScrollIndicator = false
        scroll.showsVerticalScrollIndicator = false
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.scrollsToTop = false
        scroll.isDirectionalLockEnabled = true
        scroll.panGestureRecognizer.maximumNumberOfTouches = 1
        scroll.delegate = self
        addSubview(scroll)
        Keyboard.shared.changed = { [weak self] in self?.setNeedsLayout() }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override func layoutSubviews() {
        super.layoutSubviews()
        var end = bounds.height
        if let window, let top = Keyboard.shared.top(in: window) { end = min(end, convert(CGPoint(x: 0, y: top), from: window).y) }
        // Guard against iOS 27 keyboard frame notifications omitting or lagging the accessory bar.
        if let keyBar = KeyBar.current, keyBar.window != nil, !keyBar.isHidden, keyBar.bounds.height > 0 {
            let barTop = convert(CGPoint(x: 0, y: 0), from: keyBar).y
            if barTop > 0 { end = min(end, barTop) }
        }
        let frame = CGRect(x: 0, y: 0, width: bounds.width, height: max(0, end))
        guard frame != scroll.frame else { return }
        let page = scroll.contentOffset.x / width
        let turned = frame.width != scroll.frame.width
        scroll.frame = frame
        place()
        if turned { scroll.contentOffset.x = (current.flatMap { index(of: $0.pane) }.map(CGFloat.init) ?? page) * width }
        load()
    }

    private func index(of pane: UInt64) -> Int? { tabs.firstIndex { $0.pane == pane } }

    func show(_ new: Core.Space) {
        let isOther = new.id != space?.id
        let isSame = !isOther && new.tabs.map(\.pane) == tabs.map(\.pane)
        // The page under the finger stays there when tabs come and go beside it.
        let before = scroll.contentOffset.x / width
        let anchor = tabs.indices.contains(Int(before.rounded())) ? tabs[Int(before.rounded())].pane : nil
        let old = anchor.flatMap(index)
        space = new
        guard new.tabs.indices.contains(new.activeTab) else { return }
        let target = new.tabs[new.activeTab].pane
        if !isSame {
            place()
            if !isOther, let old, let now = anchor.flatMap(index), now != old { scroll.contentOffset.x += CGFloat(now - old) * width }
        }
        if isMoving, !isOther, anchor.flatMap(index) != nil { return load() }
        if goal == target, isSame { return }
        if current?.pane == target, isSame, goal == nil { return }
        let distance = abs(CGFloat(new.activeTab) - scroll.contentOffset.x / width)
        if current != nil, !isOther, window != nil, distance > 0.01, distance < 1.01 {
            goal = target
            scroll.setContentOffset(CGPoint(x: CGFloat(new.activeTab) * width, y: 0), animated: true)
        } else {
            scroll.setContentOffset(CGPoint(x: CGFloat(new.activeTab) * width, y: 0), animated: false)
            settle()
        }
    }

    private func place() {
        scroll.contentSize = CGSize(width: CGFloat(tabs.count) * width, height: scroll.bounds.height)
        for case let view as TerminalView in scroll.subviews {
            guard let index = index(of: view.pane) else { continue }
            view.frame = CGRect(x: CGFloat(index) * width, y: 0, width: width, height: scroll.bounds.height)
        }
    }

    /// Makes the pages that can be seen, and the two next to the current one. The others go.
    private func load() {
        guard scroll.bounds.height > 0, !tabs.isEmpty else { return }
        let at = scroll.contentOffset.x / width
        var wanted = Set([Int(at.rounded(.down)), Int(at.rounded(.up))])
        if let middle = current.flatMap({ index(of: $0.pane) }) { wanted.formUnion(middle - 1...middle + 1) }
        for index in wanted where tabs.indices.contains(index) {
            let pane = tabs[index].pane
            let isPreview = current?.pane != pane
            guard let view = AppModel.shared.view(for: pane, preview: isPreview), view.superview !== scroll else { continue }
            view.isPreview = isPreview
            view.frame = CGRect(x: CGFloat(index) * width, y: 0, width: width, height: scroll.bounds.height)
            scroll.addSubview(view)
        }
        for case let view as TerminalView in scroll.subviews where view !== current {
            if let index = index(of: view.pane), wanted.contains(index) { continue }
            AppModel.shared.release(view)
        }
    }

    private func settle() {
        goal = nil
        load()
        let page = max(0, min(Int((scroll.contentOffset.x / width).rounded()), tabs.count - 1))
        update()
        guard let space, tabs.indices.contains(page), let view = AppModel.shared.view(for: tabs[page].pane, preview: false) else { return }
        guard view !== current || view.superview !== scroll else { return }
        let old = current
        // Without a view before it, or after a tab closed, the keyboard opens.
        let hadKeyboard = old.map { $0.isClosed || $0.isReading || $0.hasKeyboard } ?? true
        let hadField = old.map { $0.isReading && $0.hasKeyboard } ?? false
        current = view
        load()
        view.isPreview = false
        AppModel.shared.updateReading(view)
        view.focus()
        if view.isReading ? hadField : hadKeyboard && TerminalView.wantsKeyboard {
            openKeyboard(view)
        } else {
            old?.hideKeyboard()
        }
        if let old, old !== view { old.isPreview = true }
        load()
        if space.activeTab != page { AppModel.shared.select(tabs[page], in: space) }
    }

    /// The question about a tab that closes can still be there: no view gets the keyboard then.
    private func openKeyboard(_ view: TerminalView, tries: Int = 30) {
        guard view === current, !view.isClosed, tries > 0, window == nil || !view.becomeFirstResponder() else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self] in self?.openKeyboard(view, tries: tries - 1) }
    }

    private func update() {
        let position = PagerPosition.shared
        let page = scroll.contentOffset.x / width
        if position.page != page { position.page = page }
        let nearest = max(0, min(Int(page.rounded()), tabs.count - 1))
        if position.nearest != nearest { position.nearest = nearest }
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        guard !tabs.isEmpty else { return }
        load()
        update()
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { goal = nil }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate: Bool) {
        if !willDecelerate { stopped() }
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { stopped() }
    func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) { stopped() }

    private func stopped() {
        guard !scroll.isTracking else { return }
        let page = (scroll.contentOffset.x / width).rounded()
        if abs(scroll.contentOffset.x - page * width) > 1 {
            return scroll.setContentOffset(CGPoint(x: page * width, y: 0), animated: true)
        }
        settle()
    }
}

/// Where the keyboard ends up, with the row of keys. The layout guide of UIKit has a space of its
/// own while the keyboard is closed, and no height for a moment when the phone turns.
private final class Keyboard {
    static let shared = Keyboard()
    var changed: () -> Void = {}
    private var frame: CGRect?
    private var screen = CGSize.zero

    private init() {
        for name in [
            UIResponder.keyboardWillShowNotification,
            UIResponder.keyboardDidShowNotification,
            UIResponder.keyboardWillChangeFrameNotification,
            UIResponder.keyboardDidChangeFrameNotification,
            UIResponder.keyboardWillHideNotification,
        ] {
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { @Sendable [weak self] note in
                let isHiding = note.name == UIResponder.keyboardWillHideNotification
                let end = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.frame = isHiding ? nil : end
                    self.screen = UIApplication.shared.connectedScenes.lazy.compactMap { ($0 as? UIWindowScene)?.screen.bounds.size }.first ?? .zero
                    self.changed()
                }
            }
        }
        KeyBar.onFrameChange = { [weak self] in self?.changed() }
    }

    /// Nil when it is closed, and for a frame from before the phone turned.
    func top(in window: UIWindow) -> CGFloat? {
        guard let frame, frame.height > 0, window.screen.bounds.size == screen else { return nil }
        let place = window.convert(frame, from: window.screen.coordinateSpace)
        return place.maxY >= window.bounds.maxY - 48 ? place.minY : nil
    }
}
