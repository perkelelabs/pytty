import AVFAudio

/// Keeps the app, and with it Linux, running behind the lock screen: iOS suspends an app in the
/// background unless it plays audio, so this plays silence, mixed with what else plays.
final class KeepAlive {
    static let shared = KeepAlive()
    private let engine = AVAudioEngine()
    private var observers: [any NSObjectProtocol] = []
    private var wanted = false

    private init() {
        let silence = AVAudioSourceNode { @Sendable isSilence, _, _, buffers in
            for buffer in UnsafeMutableAudioBufferListPointer(buffers) {
                if let data = buffer.mData { memset(data, 0, Int(buffer.mDataByteSize)) }
            }
            isSilence.pointee = true
            return noErr
        }
        engine.attach(silence)
        engine.connect(silence, to: engine.mainMixerNode, format: nil)
        // A call or a change of the output stops the engine.
        for name in [AVAudioSession.interruptionNotification, .AVAudioEngineConfigurationChange,
                     AVAudioSession.mediaServicesWereResetNotification] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { @Sendable _ in
                MainActor.assumeIsolated { KeepAlive.shared.update(KeepAlive.shared.wanted) }
            })
        }
    }

    /// Only the Linux in the app needs it: the programs of the other machines run there.
    func updateForLinux() { update(Preferences.background && VirtualMachine.shared.state == .running) }

    private func update(_ on: Bool) {
        wanted = on
        // The sound of a talk with an agent has another category, and it keeps the app awake too.
        guard Talk.current == nil else { return }
        guard on else {
            engine.stop()
            try? AVAudioSession.sharedInstance().setActive(false)
            return
        }
        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.playback, options: .mixWithOthers)
            try session.setActive(true)
            if !engine.isRunning { try engine.start() }
        } catch {
            NSLog("keep alive: \(error)")
        }
    }
}
