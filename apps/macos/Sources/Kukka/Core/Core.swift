import Foundation
import KukkaCore

/// Entry point to the Rust core behind `kukka-ffi` (see crates/kukka-ffi/include/kukka.h).
enum Core {
    /// Fails fast when the linked library was built from a different `kukka.h`.
    static func checkABI() {
        let linked = kukka_abi_version()
        precondition(linked == UInt32(KUKKA_ABI_VERSION),
                     "kukka-ffi ABI \(linked) does not match header \(KUKKA_ABI_VERSION)")
    }

    static var version: String { String(cString: kukka_version()) }
}

/// Turns a C callback that the core fires on any thread into a main-actor closure.
///
/// Pass `MainThreadCallback.trampoline` as the C function pointer and `userdata` as its
/// context; keep the object alive for as long as the core may call it.
final class MainThreadCallback: Sendable {
    private let action: @MainActor @Sendable () -> Void

    init(_ action: @escaping @MainActor @Sendable () -> Void) {
        self.action = action
    }

    /// Unretained: the owner (e.g. the surface) holds the callback object.
    var userdata: UnsafeMutableRawPointer { Unmanaged.passUnretained(self).toOpaque() }

    nonisolated static let trampoline: KukkaCallback = { userdata in
        guard let userdata else { return }
        let callback = Unmanaged<MainThreadCallback>.fromOpaque(userdata).takeUnretainedValue()
        DispatchQueue.main.async { callback.action() }
    }
}
