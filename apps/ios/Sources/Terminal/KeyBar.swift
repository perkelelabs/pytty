import PyTTYCore
import UIKit

/// The row above the keyboard with the keys that a phone keyboard does not have.
final class KeyBar: UIInputView {
    private static var instance: KeyBar?
    private static var isInitializing = false
    /// Called when the bar enters a window or lays out so `PagerView` keeps terminal rows clear.
    static var onFrameChange: (() -> Void)?

    /// One for all terminals: it stays where it is when another one gets the keyboard.
    /// Avoids Swift's `dispatch_once` because iOS 27's `UIInputView.init` can re-enter
    /// `TerminalView.inputAccessoryView` while constructing `UITextEffectsWindow`.
    static var shared: KeyBar {
        if let instance { return instance }
        isInitializing = true
        let bar = KeyBar()
        isInitializing = false
        instance = bar
        return bar
    }

    /// Returns true once the shared bar has been constructed.
    static var isReady: Bool { instance != nil }

    /// Returns the shared bar if it already exists, without constructing it.
    static var current: KeyBar? { instance }

    /// Returns the shared bar, or nil if UIKit re-entered `inputAccessoryView` while
    /// `KeyBar.init()` is still running.
    static var sharedIfReady: KeyBar? {
        if let instance { return instance }
        guard !isInitializing else { return nil }
        return shared
    }

    weak var terminal: TerminalView? {
        didSet { paste.target = terminal }
    }
    /// The one key that may read the clipboard without a question of iOS.
    private let paste: UIPasteControl = {
        let look = UIPasteControl.Configuration()
        look.displayMode = .iconOnly
        look.cornerStyle = .fixed
        look.cornerRadius = 7
        look.baseForegroundColor = .label
        look.baseBackgroundColor = .secondarySystemBackground
        return UIPasteControl(configuration: look)
    }()
    private var control: UIButton!
    private var option: UIButton!
    private var lastReportedFrame: CGRect = .null
    private var lastHasWindow = false

    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: 400, height: 46), inputViewStyle: .keyboard)
        allowsSelfSizing = false
        // The symbol of the paste key disappears when it has no room.
        maximumContentSizeCategory = .large
        autoresizingMask = .flexibleWidth
        control = key("ctrl", name: "Control") { [weak self] in self?.terminal?.toggle(PYTTY_MODS_CTRL) }
        option = key("alt", name: "Option") { [weak self] in self?.terminal?.toggle(PYTTY_MODS_ALT) }
        let attach = key(image: "paperclip", name: "Attach") {}
        attach.menu = UIMenu(children: [
            UIAction(title: "Photos", image: UIImage(systemName: "photo")) { _ in AppModel.shared.picksPhotos = true },
            UIAction(title: "Files", image: UIImage(systemName: "folder")) { _ in AppModel.shared.picksFiles = true },
        ])
        attach.showsMenuAsPrimaryAction = true
        let keys = [
            press("esc", "Escape", Key.escape), press("tab", "Tab", Key.tab),
            control!, option!,
            press(image: "arrow.left", "Left", Key.left, repeats: true), press(image: "arrow.down", "Down", Key.down, repeats: true),
            press(image: "arrow.up", "Up", Key.up, repeats: true), press(image: "arrow.right", "Right", Key.right, repeats: true),
            type("/"), type("|"), type("~"), type("-"), type("_"), type("`"),
        ]
        let row = UIStackView(arrangedSubviews: keys)
        row.spacing = 6
        let scroll = UIScrollView()
        scroll.showsHorizontalScrollIndicator = false
        scroll.contentInset = UIEdgeInsets(top: 0, left: 8, bottom: 0, right: 8)
        let hide = key(image: "keyboard.chevron.compact.down", name: "Hide Keyboard") { [weak self] in
            self?.terminal?.hideKeyboard(byUser: true)
        }
        addGestureRecognizer(PullRecognizer(.down) { [weak self] in self?.terminal?.hideKeyboard(byUser: true) })
        for view in [row, scroll, attach, paste, hide] { view.translatesAutoresizingMaskIntoConstraints = false }
        scroll.addSubview(row)
        addSubview(scroll)
        addSubview(attach)
        addSubview(paste)
        addSubview(hide)
        NSLayoutConstraint.activate([
            scroll.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: attach.leadingAnchor, constant: -6),
            attach.trailingAnchor.constraint(equalTo: paste.leadingAnchor, constant: -6),
            attach.topAnchor.constraint(equalTo: scroll.topAnchor),
            attach.heightAnchor.constraint(equalTo: scroll.heightAnchor),
            attach.widthAnchor.constraint(equalToConstant: 38),
            paste.trailingAnchor.constraint(equalTo: hide.leadingAnchor, constant: -6),
            paste.topAnchor.constraint(equalTo: scroll.topAnchor),
            paste.heightAnchor.constraint(equalTo: scroll.heightAnchor),
            paste.widthAnchor.constraint(equalToConstant: 42),
            scroll.topAnchor.constraint(equalTo: topAnchor, constant: 5),
            scroll.heightAnchor.constraint(equalToConstant: 36),
            row.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            row.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            row.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            row.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            row.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor),
            hide.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -8),
            hide.topAnchor.constraint(equalTo: scroll.topAnchor),
            hide.heightAnchor.constraint(equalTo: scroll.heightAnchor),
        ])
    }

    private func reportFrameIfChanged() {
        let hasWindow = window != nil
        guard frame != lastReportedFrame || hasWindow != lastHasWindow else { return }
        lastReportedFrame = frame
        lastHasWindow = hasWindow
        Self.onFrameChange?()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        reportFrameIfChanged()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        reportFrameIfChanged()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Shows which modifiers wait for the next key.
    func show(mods: UInt16) {
        control.isSelected = mods & UInt16(PYTTY_MODS_CTRL) != 0
        option.isSelected = mods & UInt16(PYTTY_MODS_ALT) != 0
    }

    private func press(_ title: String? = nil, image: String? = nil, _ name: String, _ code: UInt16,
                       mods: Int32 = 0, repeats: Bool = false) -> UIButton {
        let button = key(title, image: image, name: name) { [weak self] in
            self?.terminal?.press(code, mods: UInt16(mods))
        }
        if repeats {
            button.addGestureRecognizer(RepeatRecognizer { [weak self] in
                self?.terminal?.press(code, mods: UInt16(mods))
            })
        }
        return button
    }

    private func type(_ text: String) -> UIButton {
        key(text, name: text) { [weak self] in self?.terminal?.insert(text) }
    }

    private func key(_ title: String? = nil, image: String? = nil, name: String, action: @escaping () -> Void) -> UIButton {
        var look = UIButton.Configuration.gray()
        look.title = title
        look.image = image.flatMap { UIImage(systemName: $0) }
        look.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 14, weight: .medium)
        look.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 11, bottom: 0, trailing: 11)
        look.background.cornerRadius = 7
        look.titleTextAttributesTransformer = .init { attributes in
            var attributes = attributes
            attributes.font = .systemFont(ofSize: 15, weight: .medium)
            return attributes
        }
        let button = UIButton(configuration: look, primaryAction: UIAction { _ in
            UIDevice.current.playInputClick()
            action()
        })
        button.configurationUpdateHandler = { button in
            button.configuration?.baseForegroundColor = button.isSelected ? .white : .label
            button.configuration?.baseBackgroundColor = button.isSelected ? .tintColor : .secondarySystemFill
        }
        button.accessibilityLabel = name
        return button
    }
}

extension KeyBar: UIInputViewAudioFeedback {
    nonisolated var enableInputClicksWhenVisible: Bool { true }
}

/// A finger pulls the row above the keyboard down, to close the keyboard, or the message bar up, to open it.
final class PullRecognizer: UIPanGestureRecognizer, UIGestureRecognizerDelegate {
    enum Direction: CGFloat { case up = -1, down = 1 }
    private let direction: Direction
    private let action: () -> Void

    init(_ direction: Direction, _ action: @escaping () -> Void) {
        self.direction = direction
        self.action = action
        super.init(target: nil, action: nil)
        maximumNumberOfTouches = 1
        delegate = self
        addTarget(self, action: #selector(changed))
    }

    @objc private func changed() {
        let way = translation(in: view).y * direction.rawValue, speed = velocity(in: view).y * direction.rawValue
        switch state {
        case .began, .changed:
            guard way > 12 else { return }
            // One time: this ends the gesture.
            isEnabled = false
            isEnabled = true
            action()
        // A quick flick can end before it came far.
        case .ended where way > 0 && speed > 200: action()
        default: break
        }
    }

    /// Sideways is for the keys.
    func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        let speed = velocity(in: view)
        return speed.y * direction.rawValue > abs(speed.x)
    }

    func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
}

/// Repeats while a finger stays on an arrow key.
private final class RepeatRecognizer: UILongPressGestureRecognizer {
    private let action: () -> Void
    private var timer: Timer?

    init(_ action: @escaping () -> Void) {
        self.action = action
        super.init(target: nil, action: nil)
        minimumPressDuration = 0.35
        addTarget(self, action: #selector(changed))
    }

    @objc private func changed() {
        switch state {
        case .began:
            action()
            timer = Timer.scheduledTimer(withTimeInterval: 0.06, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.action() }
            }
        case .ended, .cancelled, .failed:
            timer?.invalidate()
            timer = nil
        default: break
        }
    }
}
