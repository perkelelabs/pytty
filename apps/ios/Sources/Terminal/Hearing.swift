import AVFAudio
import Speech

/// Changes speech to text on the device, with the dictation of the system: one turn of the user.
/// Any thread may give it sound.
nonisolated final class Hearing: @unchecked Sendable {
    enum Problem: Error { case noLanguage, noFormat }

    let format: AVAudioFormat
    private let transcriber: DictationTranscriber
    private let analyzer: SpeechAnalyzer
    private let input: AsyncStream<AnalyzerInput>
    private let feed: AsyncStream<AnalyzerInput>.Continuation
    /// Only the thread of the microphone uses them.
    private var converter: AVAudioConverter?

    static func transcriber(_ language: String) async throws -> DictationTranscriber {
        guard let locale = await DictationTranscriber.supportedLocale(equivalentTo: Locale(identifier: language)) else {
            throw Problem.noLanguage
        }
        return DictationTranscriber(locale: locale, preset: .progressiveLongDictation)
    }

    /// Gets the language from Apple when the device does not have it.
    static func prepare(_ language: String) async throws {
        let transcriber = try await transcriber(language)
        try await AssetInventory.assetInstallationRequest(supporting: [transcriber])?.downloadAndInstall()
    }

    init(_ language: String) async throws {
        transcriber = try await Self.transcriber(language)
        analyzer = SpeechAnalyzer(modules: [transcriber], options: .init(priority: .userInitiated, modelRetention: .processLifetime))
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) else { throw Problem.noFormat }
        self.format = format
        (input, feed) = AsyncStream.makeStream()
        try await analyzer.prepareToAnalyze(in: format)
    }

    /// The whole text so far, each time that it changes. It ends after `finish`.
    func texts() async throws -> AsyncThrowingStream<String, any Error> {
        try await analyzer.start(inputSequence: input)
        let results = transcriber.results
        return AsyncThrowingStream { stream in
            let task = Task {
                var certain = ""
                do {
                    for try await result in results {
                        let text = String(result.text.characters)
                        if result.isFinal { certain += text }
                        stream.yield((result.isFinal ? certain : certain + text).trimmingCharacters(in: .whitespacesAndNewlines))
                    }
                    stream.finish()
                } catch {
                    stream.finish(throwing: error)
                }
            }
            stream.onTermination = { _ in task.cancel() }
        }
    }

    func hear(_ buffer: AVAudioPCMBuffer) {
        guard buffer.frameLength > 0 else { return }
        if converter?.inputFormat != buffer.format { converter = AVAudioConverter(from: buffer.format, to: format) }
        let frames = AVAudioFrameCount((Double(buffer.frameLength) * format.sampleRate / buffer.format.sampleRate).rounded(.up)) + 16
        guard let converter, let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { return }
        nonisolated(unsafe) var next: AVAudioPCMBuffer? = buffer
        converter.convert(to: out, error: nil) { _, status in
            defer { next = nil }
            status.pointee = next == nil ? .noDataNow : .haveData
            return next
        }
        if out.frameLength > 0 { feed.yield(AnalyzerInput(buffer: out)) }
    }

    /// No more sound: the last words become certain.
    func finish() async {
        feed.finish()
        try? await analyzer.finalizeAndFinishThroughEndOfInput()
    }

    func cancel() async {
        feed.finish()
        await analyzer.cancelAndFinishNow()
    }
}
