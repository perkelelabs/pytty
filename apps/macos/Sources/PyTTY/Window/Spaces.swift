import AppKit
import Darwin

/// Saves and restores which macOS Space a window lives on across Relaunch to Update
/// (ADR 0028). Uses private CoreGraphics Services symbols resolved dynamically via `dlsym`
/// so a future macOS release that removes or renames them degrades gracefully to opening
/// windows on the active Space.
enum Spaces {
    private typealias CGSConnectionID = Int32
    private typealias MainConnectionFn = @convention(c) () -> CGSConnectionID
    private typealias CopySpacesForWindowsFn = @convention(c) (CGSConnectionID, UInt32, CFArray) -> Unmanaged<CFArray>?
    private typealias MoveWindowsToManagedSpaceFn = @convention(c) (CGSConnectionID, CFArray, UInt64) -> Void
    private typealias CopyManagedDisplaySpacesFn = @convention(c) (CGSConnectionID) -> Unmanaged<CFArray>?

    private struct Symbols {
        let mainConnection: MainConnectionFn
        let copySpacesForWindows: CopySpacesForWindowsFn
        let moveWindowsToManagedSpace: MoveWindowsToManagedSpaceFn
        let copyManagedDisplaySpaces: CopyManagedDisplaySpacesFn
    }

    private static let symbols: Symbols? = {
        let rtldDefault = UnsafeMutableRawPointer(bitPattern: -2)
        func load<T>(_ name: String, as _: T.Type) -> T? {
            guard let ptr = dlsym(rtldDefault, name) else { return nil }
            return unsafeBitCast(ptr, to: T.self)
        }
        guard let mainConnection = load("CGSMainConnectionID", as: MainConnectionFn.self),
              let copySpacesForWindows = load("CGSCopySpacesForWindows", as: CopySpacesForWindowsFn.self),
              let moveWindowsToManagedSpace = load("CGSMoveWindowsToManagedSpace", as: MoveWindowsToManagedSpaceFn.self),
              let copyManagedDisplaySpaces = load("CGSCopyManagedDisplaySpaces", as: CopyManagedDisplaySpacesFn.self)
        else {
            return nil
        }
        return Symbols(
            mainConnection: mainConnection,
            copySpacesForWindows: copySpacesForWindows,
            moveWindowsToManagedSpace: moveWindowsToManagedSpace,
            copyManagedDisplaySpaces: copyManagedDisplaySpaces)
    }()

    /// The single Space ID `window` belongs to, or nil when unavailable, full screen,
    /// or assigned to multiple Spaces (All Desktops).
    static func spaceID(of window: NSWindow) -> UInt64? {
        guard let symbols, window.windowNumber > 0, !window.styleMask.contains(.fullScreen) else { return nil }
        let cid = symbols.mainConnection()
        let ids = [NSNumber(value: window.windowNumber)] as CFArray
        // 7 = kCGSAllSpacesMask (current + other Spaces).
        guard let spaces = symbols.copySpacesForWindows(cid, 7, ids)?.takeRetainedValue() as? [NSNumber],
              spaces.count == 1 else {
            return nil
        }
        return spaces[0].uint64Value
    }

    /// Moves `window` to `targetSpace` if that Space still exists on any display.
    static func move(_ window: NSWindow, toSpace targetSpace: UInt64) {
        guard let symbols, window.windowNumber > 0, existingSpaces(symbols).contains(targetSpace) else { return }
        let cid = symbols.mainConnection()
        let ids = [NSNumber(value: window.windowNumber)] as CFArray
        symbols.moveWindowsToManagedSpace(cid, ids, targetSpace)
    }

    private static func existingSpaces(_ symbols: Symbols) -> Set<UInt64> {
        let cid = symbols.mainConnection()
        guard let displays = symbols.copyManagedDisplaySpaces(cid)?.takeRetainedValue() as? [[String: Any]] else {
            return []
        }
        var result: Set<UInt64> = []
        for display in displays {
            guard let spaces = display["Spaces"] as? [[String: Any]] else { continue }
            for space in spaces {
                if let id = (space["id64"] as? NSNumber)?.uint64Value
                    ?? (space["ManagedSpaceID"] as? NSNumber)?.uint64Value {
                    result.insert(id)
                }
            }
        }
        return result
    }
}
