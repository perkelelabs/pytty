import AppKit
import Carbon.HIToolbox

/// "Secure Keyboard Entry": while enabled and pytty is active, other processes cannot
/// observe keystrokes (Carbon `EnableSecureEventInput`). The call is global and
/// reference-counted, so it is released whenever pytty resigns active and re-taken on
/// activation, keeping every enable balanced by a disable.
final class SecureInput {
    static let shared = SecureInput()
    private static let defaultsKey = "SecureKeyboardEntry"

    /// User's choice; persisted like Terminal.app and iTerm2 do.
    var isRequested: Bool {
        didSet {
            UserDefaults.standard.set(isRequested, forKey: Self.defaultsKey)
            apply()
        }
    }

    private(set) var isEnabled = false
    private var observers: [NSObjectProtocol] = []

    private init() {
        isRequested = UserDefaults.standard.bool(forKey: Self.defaultsKey)
        let center = NotificationCenter.default
        for name in [NSApplication.didBecomeActiveNotification, NSApplication.didResignActiveNotification] {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.apply() }
            })
        }
    }

    func apply() {
        let want = isRequested && NSApp.isActive
        guard want != isEnabled else { return }
        let status = want ? EnableSecureEventInput() : DisableSecureEventInput()
        if status == noErr { isEnabled = want }
    }
}
