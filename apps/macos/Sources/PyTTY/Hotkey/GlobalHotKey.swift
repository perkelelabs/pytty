import AppKit
import Carbon.HIToolbox

/// A system-wide shortcut registered with Carbon's `RegisterEventHotKey`.
///
/// Still the right API on macOS 26: it needs no Accessibility or Input Monitoring
/// permission (CGEventTap and NSEvent global monitors do) and the event is consumed
/// instead of also reaching the frontmost app. Since macOS 15 a shortcut must include a
/// modifier other than Shift/Option alone, otherwise registration fails (-9868).
final class GlobalHotKey {
    private static var actions: [UInt32: () -> Void] = [:]
    private static var lastID: UInt32 = 0
    private static var handlerInstalled = false
    /// 'kukk'
    private static let signature: OSType = 0x6B75_6B6B

    private let id: UInt32
    private var ref: EventHotKeyRef?

    /// Returns nil when the shortcut is taken or not allowed.
    init?(keyCode: UInt16, modifiers: NSEvent.ModifierFlags, action: @escaping () -> Void) {
        guard Self.installHandler() else { return nil }
        Self.lastID += 1
        id = Self.lastID
        var ref: EventHotKeyRef?
        let status = RegisterEventHotKey(
            UInt32(keyCode), Self.carbonModifiers(modifiers),
            EventHotKeyID(signature: Self.signature, id: id),
            GetEventDispatcherTarget(), 0, &ref)
        guard status == noErr, let ref else { return nil }
        self.ref = ref
        Self.actions[id] = action
    }

    isolated deinit {
        if let ref { UnregisterEventHotKey(ref) }
        Self.actions[id] = nil
    }

    private static func carbonModifiers(_ flags: NSEvent.ModifierFlags) -> UInt32 {
        var m = 0
        if flags.contains(.command) { m |= cmdKey }
        if flags.contains(.shift) { m |= shiftKey }
        if flags.contains(.option) { m |= optionKey }
        if flags.contains(.control) { m |= controlKey }
        return UInt32(m)
    }

    private static func installHandler() -> Bool {
        if handlerInstalled { return true }
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let status = InstallEventHandler(GetEventDispatcherTarget(), hotKeyHandler, 1, &spec, nil, nil)
        handlerInstalled = status == noErr
        return handlerInstalled
    }

    fileprivate static func fire(_ id: UInt32) {
        actions[id]?()
    }
}

/// Carbon delivers hot key events on the main thread's event dispatcher.
nonisolated private func hotKeyHandler(_: EventHandlerCallRef?, _ event: EventRef?, _: UnsafeMutableRawPointer?) -> OSStatus {
    guard let event else { return OSStatus(eventNotHandledErr) }
    var hotKey = EventHotKeyID()
    let status = GetEventParameter(
        event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
        nil, MemoryLayout<EventHotKeyID>.size, nil, &hotKey)
    guard status == noErr else { return status }
    let id = hotKey.id
    MainActor.assumeIsolated { GlobalHotKey.fire(id) }
    return noErr
}
