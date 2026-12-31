import PyTTYCore
import UIKit
import WebKit

/// The conversation of the agent in a terminal, over the terminal: the page `read.html` of the
/// web frontend, with a native field for messages (docs/read.md).
final class ReadView: UIView, WKNavigationDelegate, WKScriptMessageHandler, UITextViewDelegate {
    let name: String
    private let pane: UInt64
    private let core: Core
    private unowned let terminal: TerminalView
    private let web: ReadPage
    let field = MessageField()
    private let bar = UIView()
    private let attach = UIButton(configuration: .gray())
    private let paste: UIPasteControl = {
        let look = UIPasteControl.Configuration()
        look.displayMode = .iconOnly
        look.cornerStyle = .capsule
        look.baseForegroundColor = .label
        look.baseBackgroundColor = .secondarySystemFill
        return UIPasteControl(configuration: look)
    }()
    private let hideKeyboard = UIButton(configuration: .gray())
    private let talkButton = UIButton(configuration: .gray())
    private let talkBar = TalkBar()
    private var talk: Talk?
    var isTalking: Bool { talk != nil }
    /// The text of the field before the turn of the user, and what the microphone heard.
    private var beforeHeard: String?
    private(set) var heardText = ""
    /// The last time in the conversation: a talk reads only what is newer.
    private var newest = ""
    /// What the agent asked before a talk is read at its start.
    private var lastStatus: String?
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let send = UIButton(configuration: .filled())
    private var fieldHeight: NSLayoutConstraint!
    private var lastFieldText: String?
    private var lastFieldLayoutSize: CGSize = .zero
    private static let sharedDataStore = WKWebsiteDataStore.nonPersistent()
    /// The page can take messages. Those before that wait.
    private var isReady = false
    private var waiting: [String] = []
    private var screenComes = false
    private var lastScreen: Task<Void, Never>?
    private var started = ContinuousClock.now
    private static let grace = Duration.seconds(2)

    /// The reader has the conversation of this terminal: nil until its first answer.
    private(set) var isSure: Bool? {
        didSet {
            if isSure != oldValue { terminal.readingChanged() }
            if isSure != nil { spinner.stopAnimating() }
            if isSure == false { talk?.end() }
        }
    }
    /// Why the terminal shows.
    private(set) var problem = ""
    private static let problems = [
        "unknown": "It is not certain which conversation this terminal has.",
        "old": "The machine of this terminal needs tyttyy 1.5 for that.",
        "none": "This terminal has no conversation that can be read.",
    ]
    private static let silent = "The machine of this terminal does not answer."
    /// The page of the user, and not one beside it, which is ready for a swipe.
    var isInFront = false {
        didSet {
            guard isInFront != oldValue else { return }
            isInFront ? screenChanged() : talk?.end()
        }
    }
    /// It follows its conversation.
    var isLive = false {
        didSet {
            guard isLive != oldValue else { return }
            isLive ? start() : stop()
        }
    }

    /// Readers by number: a message can come after the end of its reader, from any thread.
    private static var open: [Int: WeakView] = [:]
    private static var last = 0
    private struct WeakView { weak var view: ReadView? }
    private var number = 0

    init(name: String, pane: UInt64, core: Core, terminal: TerminalView) {
        self.name = name
        self.pane = pane
        self.core = core
        self.terminal = terminal
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = Self.sharedDataStore
        configuration.dataDetectorTypes = []
        configuration.setURLSchemeHandler(PageFiles.shared, forURLScheme: PageFiles.scheme)
        web = ReadPage(frame: CGRect(x: 0, y: 0, width: 390, height: 500), configuration: configuration)
        super.init(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        configuration.userContentController.add(WeakHandler(self), name: "read")
        backgroundColor = .systemBackground
        web.navigationDelegate = self
        web.view = self
        web.isOpaque = false
        web.backgroundColor = .clear
        web.scrollView.backgroundColor = .clear
        // The page scrolls inside itself, up and down only: the way to the side is of the pages.
        web.scrollView.isScrollEnabled = false
        web.scrollView.contentInsetAdjustmentBehavior = .never
        web.allowsLinkPreview = false
        #if DEBUG
        web.isInspectable = true
        #endif
        layOut()
        field.text = draft
        fieldChanged()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (view: ReadView, _) in view.sizeText() }
        sizeText()
        load()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    func close() {
        talk?.end()
        isLive = false
        web.configuration.userContentController.removeAllScriptMessageHandlers()
        removeFromSuperview()
    }

    // MARK: Layout

    private func layOut() {
        field.view = self
        field.delegate = self
        field.accessibilityLabel = "Message to \(name)"
        field.placeholder.text = "Message to \(name)"
        var attachLook = UIButton.Configuration.gray()
        attachLook.image = UIImage(systemName: "plus")
        attachLook.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 15, weight: .medium)
        attachLook.cornerStyle = .capsule
        attachLook.contentInsets = .zero
        attach.configuration = attachLook
        attach.maximumContentSizeCategory = .large
        attach.accessibilityLabel = "Attach"
        attach.menu = UIMenu(children: [
            UIDeferredMenuElement.uncached { [weak self] show in show(self.map { [$0.commandMenu()] } ?? []) },
            UIAction(title: "Photos", image: UIImage(systemName: "photo")) { _ in AppModel.shared.picksPhotos = true },
            UIAction(title: "Files", image: UIImage(systemName: "folder")) { _ in AppModel.shared.picksFiles = true },
        ])
        attach.showsMenuAsPrimaryAction = true

        // The symbol of the paste key disappears when it has no room.
        paste.maximumContentSizeCategory = .large
        paste.target = terminal

        var hideLook = UIButton.Configuration.gray()
        hideLook.image = UIImage(systemName: "keyboard.chevron.compact.down")
        hideLook.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 14, weight: .medium)
        hideLook.cornerStyle = .capsule
        hideLook.contentInsets = .zero
        hideKeyboard.configuration = hideLook
        hideKeyboard.maximumContentSizeCategory = .large
        hideKeyboard.accessibilityLabel = "Hide Keyboard"
        hideKeyboard.addAction(UIAction { [weak self] _ in self?.terminal.hideKeyboard(byUser: true) }, for: .primaryActionTriggered)
        hideKeyboard.isHidden = true

        var look = UIButton.Configuration.filled()
        look.image = UIImage(systemName: "arrow.up")
        look.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 15, weight: .bold)
        look.cornerStyle = .capsule
        look.contentInsets = .zero
        send.configuration = look
        send.maximumContentSizeCategory = .large
        send.accessibilityLabel = "Send"
        send.addAction(UIAction { [weak self] _ in self?.submit() }, for: .primaryActionTriggered)

        var talkLook = hideLook
        talkLook.image = UIImage(systemName: "waveform")
        talkButton.configuration = talkLook
        talkButton.maximumContentSizeCategory = .large
        talkButton.addAction(UIAction { [weak self] _ in self?.toggleTalk() }, for: .primaryActionTriggered)
        talkBar.skip.addAction(UIAction { [weak self] _ in self?.talk?.skip() }, for: .primaryActionTriggered)
        talkChanged()
        spinner.startAnimating()

        web.scrollView.panGestureRecognizer.addTarget(self, action: #selector(scrolled))
        bar.addGestureRecognizer(PullRecognizer(.up) { [weak self] in
            guard let self, !field.isFirstResponder else { return }
            _ = field.becomeFirstResponder()
        })
        bar.addGestureRecognizer(PullRecognizer(.down) { [weak self] in
            // A long message scrolls first.
            guard let self, field.isFirstResponder, field.contentOffset.y <= 0 else { return }
            terminal.hideKeyboard(byUser: true)
        })

        let leadingStack = UIStackView(arrangedSubviews: [attach, paste])
        leadingStack.spacing = 6
        let trailingStack = UIStackView(arrangedSubviews: [hideKeyboard, talkButton, send])
        trailingStack.spacing = 6

        let line = UIView()
        line.backgroundColor = .separator
        for view in [web, talkBar, bar, line, leadingStack, field, trailingStack, spinner] { view.translatesAutoresizingMaskIntoConstraints = false }
        addSubview(web)
        addSubview(spinner)
        addSubview(talkBar)
        addSubview(bar)
        for view in [line, leadingStack, field, trailingStack] { bar.addSubview(view) }
        // In a sheet of its own iOS gives the view no size for a moment.
        let bottom = bar.bottomAnchor.constraint(equalTo: safeAreaLayoutGuide.bottomAnchor)
        bottom.priority = .defaultHigh
        fieldHeight = field.heightAnchor.constraint(equalToConstant: 38)
        NSLayoutConstraint.activate([
            web.topAnchor.constraint(equalTo: topAnchor),
            web.leadingAnchor.constraint(equalTo: leadingAnchor),
            web.trailingAnchor.constraint(equalTo: trailingAnchor),
            web.bottomAnchor.constraint(equalTo: talkBar.topAnchor),
            spinner.centerXAnchor.constraint(equalTo: web.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: web.centerYAnchor),
            talkBar.leadingAnchor.constraint(equalTo: leadingAnchor),
            talkBar.trailingAnchor.constraint(equalTo: trailingAnchor),
            talkBar.bottomAnchor.constraint(equalTo: bar.topAnchor),
            bar.leadingAnchor.constraint(equalTo: leadingAnchor),
            bar.trailingAnchor.constraint(equalTo: trailingAnchor),
            bottom,
            line.topAnchor.constraint(equalTo: bar.topAnchor),
            line.leadingAnchor.constraint(equalTo: bar.leadingAnchor),
            line.trailingAnchor.constraint(equalTo: bar.trailingAnchor),
            line.heightAnchor.constraint(equalToConstant: 0.5),
            leadingStack.leadingAnchor.constraint(equalTo: bar.leadingAnchor, constant: 10),
            leadingStack.bottomAnchor.constraint(equalTo: field.bottomAnchor, constant: -1),
            attach.widthAnchor.constraint(equalToConstant: 36),
            attach.heightAnchor.constraint(equalToConstant: 36),
            paste.widthAnchor.constraint(equalToConstant: 36),
            paste.heightAnchor.constraint(equalToConstant: 36),
            field.topAnchor.constraint(equalTo: bar.topAnchor, constant: 7),
            field.bottomAnchor.constraint(equalTo: bar.bottomAnchor, constant: -7),
            field.leadingAnchor.constraint(equalTo: leadingStack.trailingAnchor, constant: 8),
            field.trailingAnchor.constraint(equalTo: trailingStack.leadingAnchor, constant: -8),
            fieldHeight,
            trailingStack.trailingAnchor.constraint(equalTo: bar.trailingAnchor, constant: -10),
            trailingStack.bottomAnchor.constraint(equalTo: field.bottomAnchor, constant: -1),
            hideKeyboard.widthAnchor.constraint(equalToConstant: 36),
            hideKeyboard.heightAnchor.constraint(equalToConstant: 36),
            talkButton.widthAnchor.constraint(equalToConstant: 36),
            talkButton.heightAnchor.constraint(equalToConstant: 36),
            send.widthAnchor.constraint(equalToConstant: 36),
            send.heightAnchor.constraint(equalToConstant: 36),
        ])
    }

    /// The finger comes from the conversation and pulls the keyboard down with it.
    @objc private func scrolled(_ pan: UIPanGestureRecognizer) {
        guard field.isFirstResponder, pan.state == .changed, pan.velocity(in: self).y > 0,
              pan.location(in: self).y > bar.frame.minY + 12 else { return }
        terminal.hideKeyboard(byUser: true)
    }

    /// Shows the dismiss button while the keyboard is open.
    fileprivate func keyboardChanged() {
        hideKeyboard.isHidden = !field.isFirstResponder
        // There is room for one of them.
        talkButton.isHidden = field.isFirstResponder && talk == nil
    }

    // MARK: Talk

    func toggleTalk() {
        if let talk { return talk.end() }
        _ = field.resignFirstResponder()
        let new = Talk(self)
        new.begins(at: newest, status: lastStatus)
        talk = new
        talkChanged()
        new.start()
    }

    func talkChanged() {
        talkBar.show(talk?.state)
        talkButton.accessibilityLabel = talk == nil ? "Talk" : "Stop Talking"
        talkButton.configuration?.baseBackgroundColor = talk == nil ? nil : .tintColor
        talkButton.configuration?.baseForegroundColor = talk == nil ? nil : .white
    }

    /// What the user said without an end stays in the field.
    func talkEnded() {
        talk = nil
        beforeHeard = nil
        heardText = ""
        talkChanged()
        keyboardChanged()
    }

    func heard(_ text: String) {
        let before = beforeHeard ?? field.text ?? ""
        beforeHeard = text.isEmpty ? nil : before
        heardText = text
        let gap = before.isEmpty || text.isEmpty || before.last?.isWhitespace == true ? "" : " "
        field.text = before + gap + text
        fieldChanged()
    }

    func sendHeard() {
        beforeHeard = nil
        heardText = ""
        submit()
    }

    func answer(_ choices: [String], to: Int) {
        guard let data = try? JSONSerialization.data(withJSONObject: ["t": "read_answer", "choices": choices, "to": to] as [String: Any]) else { return }
        pytty_app_read_message(core.handle, pane, String(decoding: data, as: UTF8.self))
        core.poll()
    }

    #if DEBUG
    /// The simulator has no speech for its microphone.
    func pretend(_ text: String) { talk?.heard(text) }
    #endif

    // MARK: Reply

    /// The text that is selected in the conversation goes into the message as a quote.
    fileprivate func reply() {
        Task {
            let code = "const s = getSelection(); const t = String(s); s.removeAllRanges(); return t;"
            guard let text = try? await web.callAsyncJavaScript(code, contentWorld: .page) as? String else { return }
            quote(text)
        }
    }

    func quote(_ text: String) {
        let lines = text.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "\n", omittingEmptySubsequences: false)
        guard lines.contains(where: { !$0.isEmpty }) else { return }
        let old = (field.text ?? "").trimmingCharacters(in: .newlines)
        field.text = (old.isEmpty ? "" : old + "\n\n") + lines.map { $0.isEmpty ? ">" : "> \($0)" }.joined(separator: "\n") + "\n\n"
        fieldChanged()
        _ = field.becomeFirstResponder()
        field.selectedRange = NSRange(location: field.text.utf16.count, length: 0)
        field.scrollRangeToVisible(field.selectedRange)
    }

    private func sizeText() {
        if isReady { sizePage() }
        // The largest sizes leave no room for the text.
        let size = min(traitCollection.preferredContentSizeCategory, .accessibilityMedium)
        field.font = .preferredFont(forTextStyle: .body, compatibleWith: UITraitCollection(preferredContentSizeCategory: size))
        field.placeholder.font = field.font
        fieldChanged(forceLayout: true)
    }

    /// The web view knows no region that differs from the one of the language.
    private static var clock: String {
        let locale = Locale.current
        return "\(locale.language.languageCode?.identifier ?? "en")-\(locale.region?.identifier ?? "US")-u-hc-\(locale.hourCycle.rawValue)"
    }

    private func sizePage() {
        let percent = min(220, UIFontMetrics(forTextStyle: .body).scaledValue(for: 100, compatibleWith: traitCollection).rounded())
        call("textSize(\(percent))")
    }

    // MARK: The page

    private func load() {
        isReady = false
        web.load(URLRequest(url: PageFiles.start))
    }

    private func stop() {
        Self.open[number] = nil
        waiting = []
        pytty_app_read_close(core.handle, pane)
    }

    private func start() {
        stop()
        Self.last += 1
        number = Self.last
        Self.open[number] = WeakView(view: self)
        _ = pytty_app_read_open(core.handle, pane, Self.receive, UnsafeMutableRawPointer(bitPattern: number))
        started = .now
        problem = ""
        let reader = number
        for wait in [Self.grace, .seconds(4)] {
            Task { [weak self] in
                try? await Task.sleep(for: wait)
                // A machine that does not answer must not hide the terminal for long.
                guard let self, number == reader, isLive, isSure == nil, !problem.isEmpty || wait > Self.grace else { return }
                if problem.isEmpty { problem = Self.silent }
                isSure = false
            }
        }
    }

    /// Any thread.
    private nonisolated static let receive: PyTTYReadCallback = { userdata, message in
        guard let message else { return }
        let number = Int(bitPattern: userdata), text = String(cString: message)
        DispatchQueue.main.async { open[number]?.view?.show(text) }
    }

    private static func skipWS(_ bytes: String.UTF8View, _ i: inout String.UTF8View.Index) {
        while i < bytes.endIndex {
            switch bytes[i] {
            case 0x20, 0x09, 0x0A, 0x0D: bytes.formIndex(after: &i)
            default: return
            }
        }
    }

    private struct JSONStringSlice {
        let start: String.UTF8View.Index
        let end: String.UTF8View.Index
        let hasEscape: Bool
    }

    /// Advances past a JSON string starting at its opening quote.
    private static func scanJSONString(_ bytes: String.UTF8View, _ i: inout String.UTF8View.Index) -> JSONStringSlice? {
        guard i < bytes.endIndex, bytes[i] == 0x22 /* " */ else { return nil }
        bytes.formIndex(after: &i)
        let start = i
        var hasEscape = false
        while i < bytes.endIndex {
            let b = bytes[i]
            if b == 0x5C /* \ */ {
                hasEscape = true
                bytes.formIndex(after: &i)
                guard i < bytes.endIndex else { return nil }
                bytes.formIndex(after: &i)
            } else if b == 0x22 /* " */ {
                let end = i
                bytes.formIndex(after: &i)
                return JSONStringSlice(start: start, end: end, hasEscape: hasEscape)
            } else {
                bytes.formIndex(after: &i)
            }
        }
        return nil
    }

    private static func decodeJSONString(_ bytes: String.UTF8View, _ slice: JSONStringSlice) -> String? {
        if !slice.hasEscape { return String(decoding: bytes[slice.start..<slice.end], as: UTF8.self) }
        let raw = "\"" + String(decoding: bytes[slice.start..<slice.end], as: UTF8.self) + "\""
        return try? JSONDecoder().decode(String.self, from: Data(raw.utf8))
    }

    private static func matchesASCII(_ bytes: String.UTF8View, _ slice: JSONStringSlice, _ ascii: StaticString) -> Bool {
        if !slice.hasEscape {
            return ascii.withUTF8Buffer { bytes[slice.start..<slice.end].elementsEqual($0) }
        }
        return decodeJSONString(bytes, slice).map { decoded in
            ascii.withUTF8Buffer { decoded.utf8.elementsEqual($0) }
        } ?? false
    }

    private static func skipJSONValue(_ bytes: String.UTF8View, _ i: inout String.UTF8View.Index) -> Bool {
        skipWS(bytes, &i)
        guard i < bytes.endIndex else { return false }
        switch bytes[i] {
        case 0x22 /* " */:
            return scanJSONString(bytes, &i) != nil
        case 0x7B /* { */, 0x5B /* [ */:
            var depth = 0
            while i < bytes.endIndex {
                let b = bytes[i]
                if b == 0x22 /* " */ {
                    guard scanJSONString(bytes, &i) != nil else { return false }
                } else if b == 0x7B || b == 0x5B {
                    depth += 1
                    bytes.formIndex(after: &i)
                } else if b == 0x7D || b == 0x5D {
                    depth -= 1
                    bytes.formIndex(after: &i)
                    if depth == 0 { return true }
                } else {
                    bytes.formIndex(after: &i)
                }
            }
            return false
        default:
            while i < bytes.endIndex {
                switch bytes[i] {
                case 0x2C /* , */, 0x7D /* } */, 0x5D /* ] */, 0x20, 0x09, 0x0A, 0x0D: return true
                default: bytes.formIndex(after: &i)
                }
            }
            return true
        }
    }

    /// Reads top-level `"state"` when top-level `"t" == "read"`, without decoding `"items"`.
    /// Returns `nil` when the message is not a `"read"` payload.
    private static func readState(from message: String) -> String?? {
        let bytes = message.utf8
        var i = bytes.startIndex
        skipWS(bytes, &i)
        guard i < bytes.endIndex, bytes[i] == 0x7B /* { */ else { return nil }
        bytes.formIndex(after: &i)
        skipWS(bytes, &i)
        if i < bytes.endIndex, bytes[i] == 0x7D /* } */ { return nil }

        var isRead = false
        var sawT = false
        var sawState = false
        var stateValue: String?

        while i < bytes.endIndex {
            skipWS(bytes, &i)
            guard let key = scanJSONString(bytes, &i) else { return nil }
            skipWS(bytes, &i)
            guard i < bytes.endIndex, bytes[i] == 0x3A /* : */ else { return nil }
            bytes.formIndex(after: &i)
            skipWS(bytes, &i)
            guard i < bytes.endIndex else { return nil }

            if matchesASCII(bytes, key, "t") {
                guard let value = scanJSONString(bytes, &i) else { return nil }
                sawT = true
                isRead = matchesASCII(bytes, value, "read")
                if !isRead { return nil }
            } else if matchesASCII(bytes, key, "state") {
                if bytes[i] == 0x22 /* " */ {
                    guard let value = scanJSONString(bytes, &i) else { return nil }
                    sawState = true
                    stateValue = decodeJSONString(bytes, value)
                } else {
                    guard skipJSONValue(bytes, &i) else { return nil }
                    sawState = true
                    stateValue = nil
                }
            } else {
                guard skipJSONValue(bytes, &i) else { return nil }
            }

            if sawT && sawState { return .some(stateValue) }
            skipWS(bytes, &i)
            guard i < bytes.endIndex else { return nil }
            if bytes[i] == 0x2C /* , */ {
                bytes.formIndex(after: &i)
            } else if bytes[i] == 0x7D /* } */ {
                break
            } else {
                return nil
            }
        }
        return isRead ? .some(stateValue) : nil
    }

    private func show(_ message: String) {
        // The rest is for the page.
        if let state = Self.readState(from: message) {
            switch state {
            case "log", "empty": isSure = true
            // What was read stays, also on the page: after the background the machine answers a moment later.
            case "offline" where isSure == true: return
            case let state:
                problem = state.flatMap { Self.problems[$0] } ?? Self.silent
                // Codex shows its conversation a moment after its start.
                if isSure != nil || started.duration(to: .now) > Self.grace { isSure = false }
            }
        }
        // The text of the terminal is only for a page without a conversation.
        if isSure == true, message.contains(#""t":"read_text""#) { return }
        if message.hasPrefix("{"), message.contains(#""t":"read_status""#) { lastStatus = message }
        talk?.came(message)
        noteTime(message)
        guard isReady else { return waiting.append(message) }
        call("message(JSON.parse(text))", message)
    }

    /// The last time of the message, without the whole of a long log: the times are in their order.
    private func noteTime(_ message: String) {
        guard message.utf8.starts(with: #"{"#.utf8), let key = message.range(of: #""at":""#, options: .backwards),
              let end = message[key.upperBound...].firstIndex(of: "\"") else { return }
        newest = max(newest, String(message[key.upperBound..<end]))
    }

    private func call(_ code: String, _ text: String = "") {
        web.callAsyncJavaScript("pyttyRead.\(code)", arguments: ["text": text], in: nil, in: .page)
    }

    fileprivate func received(_ body: Any) {
        guard let text = body as? String, let message = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else { return }
        switch message["t"] as? String {
        case "ready":
            isReady = true
            sizePage()
            call("open(text, '\(Self.clock)')", name)
            for each in waiting { call("message(JSON.parse(text))", each) }
            waiting = []
        case "open_link": (message["url"] as? String).flatMap(URL.init(string:)).map { AppModel.shared.open($0, from: pane) }
        case "open_path": (message["path"] as? String).map { AppModel.shared.path = $0 }
        case "copy": (message["text"] as? String).map { UIPasteboard.general.string = $0 }
        case "command": (message["text"] as? String).map { sendCommand($0) }
        case "asks": AppModel.shared.problem = "Answer \(name) first."
        case "terminal": AppModel.shared.read(false, pane: pane)
        case "write": _ = field.becomeFirstResponder()
        case "stop": terminal.press(Key.escape)
        case "read_send_now":
            sendNow(text)
            core.poll()
        default:
            pytty_app_read_message(core.handle, pane, text)
            core.poll()
        }
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) { received(message.body) }

    /// Only the page itself: a link goes to the app as a message.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        action.request.url == PageFiles.start ? .allow : .cancel
    }

    /// iOS took the memory of the page.
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        load()
        if isLive { start() }
    }

    /// Re-syncs the conversation after returning from background without destroying the web view.
    func resumedFromBackground(reopen: Bool) {
        guard isLive else { return }
        // A reader that has the conversation goes on where it was, and gets only what is new.
        // A new one would load the end of the log again, which takes long on a slow network.
        if reopen, isSure != true {
            start()
        } else {
            screenChanged()
        }
    }

    /// The terminal changed. The status and the questions come from its screen.
    func screenChanged() {
        guard isLive else { return }
        // The pages beside that of the user wait until it is quiet.
        // Output between two frames has one notice. So once more when it is quiet: nothing is missed.
        lastScreen?.cancel()
        lastScreen = Task { [weak self] in
            guard (try? await Task.sleep(for: .milliseconds(500))) != nil, let self, isLive else { return }
            pytty_app_read_screen(core.handle, pane)
        }
        guard isInFront, !screenComes else { return }
        screenComes = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) { [weak self] in
            guard let self else { return }
            screenComes = false
            if isLive { pytty_app_read_screen(core.handle, pane) }
        }
    }

    // MARK: The message

    private var draft: String {
        guard let text = pytty_app_composer_draft(core.handle, pane) else { return "" }
        defer { pytty_string_free(text) }
        return String(cString: text)
    }

    func insert(_ text: String) {
        field.insertText(text)
        fieldChanged()
    }

    private func sendNow(_ message: String) {
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        pytty_app_read_message(core.handle, pane, message)
    }

    fileprivate func submit(now: Bool = false) {
        // What the keyboard still has under its line belongs to the message.
        field.unmarkText()
        let text = field.text ?? ""
        if text.isEmpty {
            if now {
                call("hurry()")
                sendNow("{\"t\":\"read_send_now\"}")
            } else {
                terminal.press(Key.enter)
            }
        } else {
            guard pytty_app_send_composer(core.handle, pane, text, text.utf8.count, true) else {
                AppModel.shared.problem = "The message was not sent."
                return
            }
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            call("sent(text)", text)
            field.text = ""
            fieldChanged()
        }
        core.poll()
    }

    /// The list of this agent in the config.
    private var commandsKey: String { "agent_commands.\(name.lowercased())" }

    private var commands: String {
        guard let text = pytty_app_config_list(core.handle, commandsKey) else { return "" }
        defer { pytty_string_free(text) }
        return String(cString: text)
    }

    private func commandMenu() -> UIMenu {
        // The page knows whether the agent asks something: the command would be the answer.
        let all = commands.split(separator: "\n").map(String.init).map { command in
            UIAction(title: command) { [weak self] _ in self?.call("command(text)", command) }
        }
        let edit = UIAction(title: "Edit Commands…", image: UIImage(systemName: "pencil")) { [weak self] _ in self?.editCommands() }
        return UIMenu(options: .displayInline, children: all + [edit])
    }

    private func editCommands() {
        let editor = CommandsEditor(name: name, text: commands) { [weak self] text in
            guard let self else { return }
            var error: UnsafeMutablePointer<CChar>?
            if !pytty_app_set_config_list(core.handle, commandsKey, text, &error) {
                AppModel.shared.problem = error.map { String(cString: $0) } ?? "The commands were not saved."
            }
            error.map { pytty_string_free($0) }
        }
        window?.rootViewController?.present(UINavigationController(rootViewController: editor), animated: true)
    }

    /// The text in the field stays.
    private func sendCommand(_ text: String) {
        if !pytty_app_send_composer(core.handle, pane, text, text.utf8.count, true) {
            AppModel.shared.problem = "The command was not sent."
        }
        call("sent(text)", text)
        core.poll()
    }

    func textViewDidChange(_ textView: UITextView) { fieldChanged() }

    private func fieldChanged(forceLayout: Bool = false) {
        guard fieldHeight != nil else { return }
        let text = field.text ?? ""
        let textChanged = text != lastFieldText
        if textChanged {
            lastFieldText = text
            pytty_app_set_composer_draft(core.handle, pane, text, text.utf8.count)
            field.placeholder.isHidden = !text.isEmpty
            send.accessibilityLabel = text.isEmpty ? "Enter" : "Send"
            send.configuration?.image = UIImage(systemName: text.isEmpty ? "return" : "arrow.up")
        }
        let width = max(100, field.bounds.width > 0 ? field.bounds.width : bounds.width - 64)
        let layoutSize = CGSize(width: width, height: bounds.height)
        if forceLayout || textChanged || layoutSize != lastFieldLayoutSize {
            lastFieldLayoutSize = layoutSize
            let needs = field.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
            let height = min(max(38, needs.rounded(.up)), max(38, min(150, bounds.height * 0.4)))
            field.isScrollEnabled = needs > height + 1
            if fieldHeight.constant != height { fieldHeight.constant = height }
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        fieldChanged()
    }
}

/// The commands of an agent, one in each line.
private final class CommandsEditor: UIViewController {
    private let field = UITextView()
    private let save: (String?) -> Void

    /// `save` gets nil for the defaults.
    init(name: String, text: String, save: @escaping (String?) -> Void) {
        self.save = save
        super.init(nibName: nil, bundle: nil)
        title = "Commands for \(name)"
        field.text = text
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let about = UILabel()
        about.text = "One in each line, in the order of the menu. A message works too."
        about.font = .preferredFont(forTextStyle: .footnote)
        about.textColor = .secondaryLabel
        about.adjustsFontForContentSizeCategory = true
        about.numberOfLines = 0
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
        field.smartDashesType = .no
        field.smartQuotesType = .no
        field.accessibilityLabel = "Commands"
        for each in [about, field] {
            each.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(each)
        }
        NSLayoutConstraint.activate([
            about.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
            about.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            about.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            field.topAnchor.constraint(equalTo: about.bottomAnchor, constant: 8),
            field.leadingAnchor.constraint(equalTo: about.leadingAnchor, constant: -5),
            field.trailingAnchor.constraint(equalTo: about.trailingAnchor, constant: 5),
            field.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItems = [
            UIBarButtonItem(systemItem: .save, primaryAction: UIAction { [weak self] _ in self?.finish(self?.field.text ?? "") }),
            UIBarButtonItem(title: "Defaults", primaryAction: UIAction { [weak self] _ in self?.finish(nil) }),
        ]
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        field.becomeFirstResponder()
    }

    private func finish(_ text: String?) {
        save(text)
        dismiss(animated: true)
    }
}

/// The page of the conversation. The menu of its selected text has Reply first.
private final class ReadPage: WKWebView {
    weak var view: ReadView?

    override func buildMenu(with builder: any UIMenuBuilder) {
        super.buildMenu(with: builder)
        guard builder.system == .context else { return }
        let reply = UIAction(title: "Reply", image: UIImage(systemName: "arrowshape.turn.up.left")) { [weak self] _ in self?.view?.reply() }
        builder.insertSibling(UIMenu(options: .displayInline, children: [reply]), beforeMenu: .standardEdit)
    }
}

/// What the microphone and the voice do, over the field.
private final class TalkBar: UIView {
    let skip = UIButton(configuration: .plain())
    private let icon = UIImageView()
    private let label = UILabel()
    private var height: NSLayoutConstraint!

    init() {
        super.init(frame: .zero)
        clipsToBounds = true
        icon.contentMode = .scaleAspectFit
        icon.tintColor = .tintColor
        label.font = .preferredFont(forTextStyle: .subheadline)
        label.adjustsFontForContentSizeCategory = true
        label.maximumContentSizeCategory = .accessibilityMedium
        skip.configuration?.title = "Skip"
        skip.maximumContentSizeCategory = .accessibilityMedium
        let stack = UIStackView(arrangedSubviews: [icon, label, UIView(), skip])
        stack.spacing = 8
        stack.alignment = .center
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        height = heightAnchor.constraint(equalToConstant: 0)
        NSLayoutConstraint.activate([
            height,
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            icon.widthAnchor.constraint(equalToConstant: 22),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    func show(_ state: Talk.State?) {
        height.constant = state == nil ? 0 : 44
        isHidden = state == nil
        guard let state else { return }
        let (text, symbol) = switch state {
        case .starting: ("Starting…", "ellipsis")
        case .listening: ("Listening", "mic")
        case .hearing: ("Listening. A pause sends it.", "mic.fill")
        case .speaking: ("Speaking", "speaker.wave.2.fill")
        }
        label.text = text
        icon.image = UIImage(systemName: symbol)
        skip.isHidden = state != .speaking
    }
}

/// The text for the agent.
final class MessageField: UITextView {
    fileprivate weak var view: ReadView?
    let placeholder = UILabel()

    init() {
        super.init(frame: .zero, textContainer: nil)
        backgroundColor = .secondarySystemBackground
        layer.cornerRadius = 19
        layer.cornerCurve = .continuous
        textContainerInset = UIEdgeInsets(top: 8, left: 10, bottom: 8, right: 10)
        placeholder.adjustsFontSizeToFitWidth = true
        placeholder.minimumScaleFactor = 0.5
        // Quotes and lines stay as the user types them: a message can have code.
        smartQuotesType = .no
        smartDashesType = .no
        placeholder.textColor = .placeholderText
        placeholder.isAccessibilityElement = false
        addSubview(placeholder)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var inputAccessoryView: UIView? { get { nil } set {} }

    override func layoutSubviews() {
        super.layoutSubviews()
        placeholder.frame = CGRect(x: 15, y: 0, width: bounds.width - 30, height: 38).offsetBy(dx: 0, dy: max(0, ((font?.lineHeight ?? 22) + 16 - 38) / 2))
    }

    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok {
            view?.hasKeyboard()
            view?.keyboardChanged()
        }
        return ok
    }

    override func resignFirstResponder() -> Bool {
        let ok = super.resignFirstResponder()
        view?.keyboardChanged()
        return ok
    }

    /// An image or a file goes to the machine, and its path comes into the field.
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        action == #selector(paste(_:)) ? UIPasteboard.general.numberOfItems > 0 : super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        UIPasteboard.general.hasStrings ? super.paste(sender) : view?.pasteFiles()
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        // Escape of a computer keyboard is for the agent, and Command Return sends.
        if presses.contains(where: { $0.key?.keyCode == .keyboardEscape }) { view?.escape(); return }
        if presses.contains(where: { $0.key?.keyCode == .keyboardReturnOrEnter && $0.key?.modifierFlags.isDisjoint(with: [.command, .control]) == false }) {
            view?.submit(now: true)
            return
        }
        super.pressesBegan(presses, with: event)
    }
}

fileprivate extension ReadView {
    func hasKeyboard() { terminal.tookKeyboard() }
    func escape() { terminal.press(Key.escape) }
    func pasteFiles() { terminal.pasteFromClipboard() }
}

/// `WKUserContentController` keeps its handlers.
private final class WeakHandler: NSObject, WKScriptMessageHandler {
    private weak var view: ReadView?
    init(_ view: ReadView) { self.view = view }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        view?.userContentController(controller, didReceive: message)
    }
}

/// The files of the page in the app, and nothing else. A page of `file:` cannot load modules.
private final class PageFiles: NSObject, WKURLSchemeHandler {
    static let shared = PageFiles()
    static let scheme = "pytty-page"
    static let start = URL(string: "\(scheme)://app/read.html")!
    private static let types = ["html": "text/html", "js": "text/javascript", "css": "text/css", "svg": "image/svg+xml"]

    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        guard let url = task.request.url, let folder = Bundle.main.resourceURL?.appending(path: "page").standardizedFileURL else { return }
        let file = folder.appending(path: url.path()).standardizedFileURL
        guard url.host() == "app", file.path.hasPrefix(folder.path + "/"), let type = Self.types[file.pathExtension],
              let data = try? Data(contentsOf: file),
              let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: ["Content-Type": "\(type); charset=utf-8"]) else {
            return task.didFailWithError(URLError(.fileDoesNotExist))
        }
        task.didReceive(response)
        task.didReceive(data)
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {}
}
