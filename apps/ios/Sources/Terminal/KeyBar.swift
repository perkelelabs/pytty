import PyTTYCore
import UIKit

/// The row above the keyboard with the keys that a phone keyboard does not have.
final class KeyBar: UIInputView {
    /// One for all terminals: it stays where it is when another one gets the keyboard.
    static let shared = KeyBar()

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
    /// Above the keyboard, or below the field of a conversation while there is no keyboard.
    private let isAbove: Bool
    private var control: UIButton!
    private var option: UIButton!

    init(isAbove: Bool = true) {
        self.isAbove = isAbove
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
            // The same row as on the web page (hand.js): change both. The first ones show
            // without a scroll.
            press(image: "arrow.left", "Left", Key.left, repeats: true), press(image: "arrow.down", "Down", Key.down, repeats: true),
            press(image: "arrow.up", "Up", Key.up, repeats: true), press(image: "arrow.right", "Right", Key.right, repeats: true),
            press("↵", "Enter", Key.enter), type("/"),
            key("⌃C", name: "Control C") { [weak self] in self?.terminal?.interrupt() }, control!,
            jump("▲ me", "Previous message of mine", -1), jump("▼", "Next message of mine, or the end", 1),
            press("esc", "Escape", Key.escape), press("tab", "Tab", Key.tab),
            // Claude Code changes its mode with it.
            press("⇧tab", "Shift Tab", Key.tab, mods: PYTTY_MODS_SHIFT), option!,
            type("|"), type("~"), type("-"), type("_"), type("`"),
            press("⌫", "Backspace", Key.backspace, repeats: true),
            attach,
        ]
        let row = UIStackView(arrangedSubviews: keys)
        row.spacing = 6
        let scroll = UIScrollView()
        scroll.showsHorizontalScrollIndicator = false
        scroll.contentInset = UIEdgeInsets(top: 0, left: 8, bottom: 0, right: 8)
        let hide = key(image: isAbove ? "keyboard.chevron.compact.down" : "keyboard", name: isAbove ? "Hide Keyboard" : "Show Keyboard") { [weak self] in
            guard let self else { return }
            if isAbove { terminal?.hideKeyboard(byUser: true) } else { _ = terminal?.becomeFirstResponder() }
        }
        for view in [row, scroll, paste, hide] { view.translatesAutoresizingMaskIntoConstraints = false }
        scroll.addSubview(row)
        addSubview(scroll)
        addSubview(paste)
        addSubview(hide)
        NSLayoutConstraint.activate([
            scroll.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: paste.leadingAnchor, constant: -6),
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

    private func jump(_ title: String, _ name: String, _ step: Int) -> UIButton {
        key(title, name: name) { [weak self] in self?.terminal?.jumpToPrompt(step) }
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
