import AVFAudio
import NaturalLanguage
import PyTTYCore
import UIKit

/// The user talks with the agent of a conversation: what comes is read aloud, and what the user
/// says goes to the agent after a silence. The voice and the dictation are those of iOS, on the
/// device. It does not listen while it speaks, so that it does not hear itself.
@MainActor
final class Talk: NSObject, AVSpeechSynthesizerDelegate {
    enum State: Equatable { case starting, listening, hearing, speaking }

    /// The microphone and the speaker are for one conversation.
    private(set) static weak var current: Talk?

    private(set) var state = State.starting {
        didSet { if state != oldValue { view?.talkChanged() } }
    }
    private weak var view: ReadView?
    private let language: String
    private let voice = AVSpeechSynthesizer()
    private let microphone = Microphone()
    private var hearing: Hearing?
    private var turn: Task<Void, Never>?
    private var silence: Task<Void, Never>?
    private var turnNumber = 0
    private var observers: [any NSObjectProtocol] = []
    /// What waits to be read.
    private var queue: [String] = []
    private var saying: AVSpeechUtterance?
    private var question: Question?
    /// The agent waits for the user, also when the screen has no question that the reader knows.
    private var waits = false
    private var lastTool = ""
    private var newest = ""
    private var ended = false

    private struct Question: Equatable {
        var text: String
        var choices: [String]
        var writes: [Bool]
    }

    /// The user stopped to think, or is ready.
    private static let pause = Duration.milliseconds(1800)

    init(_ view: ReadView) {
        self.view = view
        language = Preferences.talkLanguage
        super.init()
        voice.delegate = self
    }

    // MARK: Start and end

    func start() {
        Self.current?.end()
        Self.current = self
        UIApplication.shared.isIdleTimerDisabled = true
        let center = NotificationCenter.default
        observers = [
            center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.end() }
            },
            center.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
                let began = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt == AVAudioSession.InterruptionType.began.rawValue
                if began { MainActor.assumeIsolated { self?.end() } }
            },
            // Another microphone or speaker, such as a headset.
            center.addObserver(forName: .AVAudioEngineConfigurationChange, object: microphone.engine, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.listenAgain() }
            },
        ]
        Task {
            guard await AVAudioApplication.requestRecordPermission() else {
                return end("PyTTY cannot use the microphone. Allow it in Settings > Apps > PyTTY.")
            }
            do {
                #if !targetEnvironment(simulator)
                try await Hearing.prepare(language)
                #endif
                guard !ended else { return }
                let session = AVAudioSession.sharedInstance()
                try session.setCategory(.playAndRecord, options: [.defaultToSpeaker, .allowBluetoothHFP])
                try session.setActive(true)
                next()
            } catch Hearing.Problem.noLanguage {
                end("iOS has no dictation on this device for the language of the conversation. Settings of PyTTY has the others.")
            } catch {
                end("The conversation did not start: \(error.localizedDescription)")
            }
        }
    }

    func end(_ problem: String? = nil) {
        guard !ended else { return }
        ended = true
        if let problem { AppModel.shared.problem = problem }
        observers.forEach(NotificationCenter.default.removeObserver)
        queue = []
        stopListening()
        voice.stopSpeaking(at: .immediate)
        UIApplication.shared.isIdleTimerDisabled = false
        if Self.current === self {
            Self.current = nil
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
            #if PYTTY_VM
            KeepAlive.shared.updateForLinux()
            #endif
        }
        view?.talkEnded()
    }

    // MARK: Read aloud

    /// A message for the page.
    func came(_ message: String) {
        guard let message = try? JSONSerialization.jsonObject(with: Data(message.utf8)) as? [String: Any] else { return }
        switch message["t"] as? String {
        case "read":
            // After a new connection everything comes again.
            let again = message["fresh"] as? Bool == true
            for item in message["items"] as? [[String: Any]] ?? [] { came(item, again: again) }
        case "read_status":
            let new = (message["question"] as? [String: Any]).map { question in
                let choices = question["choices"] as? [[String: Any]] ?? []
                return Question(text: question["text"] as? String ?? "", choices: choices.map { $0["text"] as? String ?? "" },
                                writes: choices.map { $0["writes"] as? Bool ?? false })
            }
            waits = message["waits"] as? Bool == true
            guard new != question else { return }
            question = new
            if new != nil { ask() }
        case "read_box":
            let box = message["box"] as? [String: Any]
            for each in box?["questions"] as? [[String: Any]] ?? [] {
                say("\(view?.name ?? "") asks for access: \(each["what"] as? String ?? ""). Answer on the screen.")
            }
        default: break
        }
    }

    private func came(_ item: [String: Any], again: Bool) {
        let at = item["at"] as? String ?? ""
        if again, at.isEmpty || at <= newest { return }
        newest = max(newest, at)
        switch item["is"] as? String {
        case "agent": say(Self.speech(of: item["text"] as? String ?? ""))
        case "note" where item["error"] as? Bool == true: say(Self.speech(of: item["text"] as? String ?? ""))
        case "tool":
            // Many steps come at once: one of them is enough, and only as long as nothing else is read.
            let about = item["about"] as? String ?? ""
            let isText = !about.isEmpty && about.count < 120 && about.rangeOfCharacter(from: CharacterSet(charactersIn: "/|=${}<>\\`_")) == nil
            let text = isText ? about : item["name"] as? String ?? ""
            guard state == .listening, queue.isEmpty, text != lastTool else { return }
            lastTool = text
            say(text)
        default: break
        }
    }

    /// The conversation as it was at the start: only what comes after it is read.
    func begins(at time: String, status: String?) {
        newest = time
        if let status { came(status) }
    }

    private func ask() {
        guard let question else { return }
        let choices = question.choices.enumerated().map { "\($0.offset + 1): \($0.element)." }
        say(([Self.speech(of: question.text)] + choices).joined(separator: "\n"))
    }

    private func say(_ text: String) {
        guard !ended, !text.isEmpty else { return }
        queue.append(text)
        if state == .listening { next() }
    }

    /// The user has heard enough.
    func skip() {
        queue = []
        voice.stopSpeaking(at: .immediate)
    }

    /// Reads what waits, else listens.
    private func next() {
        guard !ended else { return }
        guard !queue.isEmpty else { return listen() }
        stopListening()
        let text = queue.removeFirst()
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = Self.voice(for: text, else: language)
        saying = utterance
        state = .speaking
        voice.speak(utterance)
    }

    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) { spoke(utterance) }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) { spoke(utterance) }

    private nonisolated func spoke(_ utterance: AVSpeechUtterance) {
        let id = ObjectIdentifier(utterance)
        Task { @MainActor in
            guard let saying, ObjectIdentifier(saying) == id else { return }
            self.saying = nil
            // The end of the sound is still in the room.
            if queue.isEmpty { try? await Task.sleep(for: .milliseconds(250)) }
            next()
        }
    }

    // MARK: Listen

    private func listen() {
        stopListening()
        state = .listening
        #if targetEnvironment(simulator)
        // It has no dictation: the step `heard` says something (docs/ios.md).
        return
        #else
        let number = turnNumber
        turn = Task {
            do {
                let hearing = try await Hearing(language)
                let texts = try await hearing.texts()
                guard number == turnNumber, !ended else { return await hearing.cancel() }
                self.hearing = hearing
                try microphone.start(hearing)
                for try await text in texts where number == turnNumber { heard(text) }
            } catch {
                if number == turnNumber, !ended, !(error is CancellationError) {
                    end("PyTTY cannot listen: \(error.localizedDescription)")
                }
            }
        }
        #endif
    }

    private func stopListening() {
        turnNumber += 1
        silence?.cancel()
        microphone.stop()
        turn?.cancel()
        turn = nil
        if let hearing { Task { await hearing.cancel() } }
        hearing = nil
    }

    private func listenAgain() {
        if state == .listening || state == .hearing { listen() }
    }

    /// The whole text of this turn so far.
    func heard(_ text: String) {
        guard !ended, !text.isEmpty else { return }
        state = .hearing
        view?.heard(text)
        silence?.cancel()
        silence = Task {
            guard (try? await Task.sleep(for: Self.pause)) != nil else { return }
            await finishTurn(text)
        }
    }

    private func finishTurn(_ text: String) async {
        let number = turnNumber
        microphone.stop()
        var last = text
        if let hearing {
            self.hearing = nil
            // The last words become certain: they still come through `heard`.
            silence = nil
            await hearing.finish()
            guard number == turnNumber, !ended else { return }
            last = view?.heardText ?? text
        }
        silence?.cancel()
        turnNumber += 1
        if let question {
            view?.heard("")
            if let to = Self.choice(last, of: question.choices, language: language) {
                self.question = nil
                view?.answer(question.choices, to: to)
            } else {
                // A message would answer the question in the terminal with whatever is chosen there.
                ask()
            }
        } else if waits {
            view?.heard("")
            say("\(view?.name ?? "The agent") waits for you. Answer in the terminal.")
        } else {
            view?.sendHeard()
        }
        state = .listening
        next()
    }

    // MARK: Text

    /// The answer that the user said: its number, as a digit or a word, or its text, and nothing else.
    static func choice(_ said: String, of choices: [String], language: String) -> Int? {
        func plain(_ text: String) -> String {
            text.lowercased().components(separatedBy: CharacterSet.alphanumerics.inverted).filter { !$0.isEmpty }.joined(separator: " ")
        }
        let said = plain(said)
        guard !said.isEmpty else { return nil }
        let words = NumberFormatter()
        words.numberStyle = .spellOut
        let found = choices.indices.filter { index in
            let number = index + 1
            let spelled = [language, "en"].compactMap { locale -> String? in
                words.locale = Locale(identifier: locale)
                return words.string(from: number as NSNumber).map(plain)
            }
            return said == "\(number)" || spelled.contains(said) || said == plain(choices[index])
        }
        return found.count == 1 ? found[0] : nil
    }

    /// Markdown as somebody would read it: without its marks, code and long addresses.
    static func speech(of markdown: String) -> String {
        var text = markdown
        for (pattern, with) in [
            ("(?s)```.*?(```|$)", " "),
            ("!?\\[([^\\]]*)\\]\\([^)]*\\)", "$1"),
            ("https?://([^/\\s)]+)[^\\s)]*", "$1"),
            ("(?m)^\\s*\\|?[-:| ]+\\|[-:| ]*$", ""),
            ("(?m)^\\s*#+\\s*(.*?)[.:]?\\s*$", "$1."),
            ("(?m)^\\s*(?:[-*+]|>)\\s+", ""),
            ("(?<=\\s|^|[(`])~?/?(?:[\\w.-]+/)+([\\w.-]+)", "$1"),
            ("\\s*\\|\\s*", ", "),
            ("[*`]+", ""),
        ] {
            text = text.replacingOccurrences(of: pattern, with: with, options: .regularExpression)
        }
        let lines = text.split(separator: "\n").map { $0.trimmingCharacters(in: CharacterSet(charactersIn: " ,\t")) }
        return lines.filter { !$0.isEmpty }.joined(separator: "\n")
    }

    /// The best voice of the device for the language of `text`. A short text can be of any language.
    private static func voice(for text: String, else language: String) -> AVSpeechSynthesisVoice? {
        let recognizer = NLLanguageRecognizer()
        recognizer.languageHints = [.english: 0.4]
        recognizer.languageHints[NLLanguage(String(language.prefix(2)))] = 0.6
        recognizer.processString(text)
        let guess = recognizer.languageHypotheses(withMaximum: 1).first { $0.value > 0.6 }?.key.rawValue
        let wanted = guess ?? String(language.prefix(2))
        let voices = AVSpeechSynthesisVoice.speechVoices().filter { $0.language.hasPrefix(wanted) && !$0.voiceTraits.contains(.isNoveltyVoice) }
        let usual = AVSpeechSynthesisVoice(language: wanted == language.prefix(2) ? language : wanted)
        let best = voices.max { $0.quality.rawValue < $1.quality.rawValue }
        return best.map { $0.quality.rawValue > (usual?.quality.rawValue ?? 0) ? $0 : usual ?? $0 } ?? usual ?? AVSpeechSynthesisVoice(language: language)
    }
}

/// The sound of the microphone for a `Hearing`.
private final class Microphone {
    let engine = AVAudioEngine()
    private var isTapped = false

    func start(_ hearing: Hearing) throws {
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { throw Hearing.Problem.noFormat }
        input.installTap(onBus: 0, bufferSize: 4096, format: format) { @Sendable buffer, _ in hearing.hear(buffer) }
        isTapped = true
        engine.prepare()
        try engine.start()
    }

    func stop() {
        guard isTapped else { return }
        isTapped = false
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
    }
}
