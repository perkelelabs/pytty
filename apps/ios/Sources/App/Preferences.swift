import Foundation

/// What the settings screen changes.
enum Preferences {
    private static let store = UserDefaults.standard

    #if PYTTY_VM
    static var memory: Int {
        get { store.object(forKey: "memory") as? Int ?? defaultMemory }
        set { store.set(newValue, forKey: "memory") }
    }
    static var cores: Int {
        get { store.object(forKey: "cores") as? Int ?? min(4, ProcessInfo.processInfo.activeProcessorCount) }
        set { store.set(newValue, forKey: "cores") }
    }
    static var jit: Bool {
        get { store.object(forKey: "jit") as? Bool ?? true }
        set { store.set(newValue, forKey: "jit") }
    }
    static var background: Bool {
        get { store.object(forKey: "background") as? Bool ?? true }
        set { store.set(newValue, forKey: "background") }
    }
    #endif
    /// The name of the phone in the tailnet and for the other pyttys.
    static var deviceName: String {
        get { store.string(forKey: "deviceName") ?? "iphone" }
        set { store.set(newValue, forKey: "deviceName") }
    }
    /// The command of New Agent.
    static var agent: String {
        get { store.string(forKey: "agent") ?? "claude" }
        set { store.set(newValue, forKey: "agent") }
    }
    /// After Return, to see more of the answer.
    static var closesKeyboard: Bool {
        get { store.bool(forKey: "closesKeyboard") }
        set { store.set(newValue, forKey: "closesKeyboard") }
    }
    /// The conversation or the terminal: one choice for all agents, not one for each.
    static var oneView: Bool {
        get { store.bool(forKey: "oneView") }
        set { store.set(newValue, forKey: "oneView") }
    }
    /// The tabs that need the user come first in the list of the machines.
    static var sortsByPriority: Bool {
        get { store.object(forKey: "sortsByPriority") as? Bool ?? true }
        set { store.set(newValue, forKey: "sortsByPriority") }
    }
    /// The session of the terminal that showed last: the app opens with it.
    static var lastSession: String? {
        get { store.string(forKey: "lastSession") }
        set { store.set(newValue, forKey: "lastSession") }
    }
    /// The language that the user speaks to an agent (`Talk`), such as `fi-FI`.
    static var talkLanguage: String {
        get { store.string(forKey: "talkLanguage") ?? Locale.preferredLanguages.first ?? "en-US" }
        set { store.set(newValue, forKey: "talkLanguage") }
    }
    /// Notify when an agent reports completion (OSC 7501 `done`).
    static var notifyAgentFinished: Bool {
        get { store.bool(forKey: "notifyAgentFinished") }
        set { store.set(newValue, forKey: "notifyAgentFinished") }
    }

    #if PYTTY_VM
    /// Half of what iOS lets the app use, in whole GiB, from 1 to 4.
    private static var defaultMemory: Int {
        #if targetEnvironment(simulator)
        return 2048
        #else
        return min(4, max(1, Int(os_proc_available_memory() >> 31))) * 1024
        #endif
    }
    #endif
}
