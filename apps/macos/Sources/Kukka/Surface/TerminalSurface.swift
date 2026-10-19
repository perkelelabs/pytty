import KukkaModel
import QuartzCore

/// Everything a `TerminalView` needs from one terminal session plus its renderer.
///
/// The view is pure platform glue: it turns AppKit events into the neutral events from
/// `KukkaModel` and asks the surface to draw on vsync. `PlaceholderSurface` stands in until
/// the core is linked; the real implementation wraps the `kukka-ffi` session and renderer.
protocol TerminalSurface: AnyObject {
    var paneID: PaneID { get }
    var delegate: (any TerminalSurfaceDelegate)? { get set }
    var title: String { get }

    /// Hands over the view's backing layer; the renderer draws into it.
    func attach(layer: CAMetalLayer)
    func setSize(_ size: SurfaceSize)
    func setFocused(_ focused: Bool)
    /// True when something changed since the last `draw()`.
    var needsDraw: Bool { get }
    /// Called on vsync while `needsDraw` is true.
    func draw()

    /// Modifiers to use when asking the keyboard layout for text (option-as-alt strips `.alt`).
    func translationMods(_ mods: Modifiers) -> Modifiers
    /// Returns true when the event was consumed (encoded or bound to an action).
    @discardableResult func key(_ event: KeyEvent) -> Bool
    /// Text committed outside a key event (IME commit, dictation, Services insert).
    func commitText(_ text: String)
    /// Untrusted text from the clipboard or a drop: goes through bracketed paste and
    /// multi-line paste confirmation in the core.
    func paste(_ text: String)
    /// IME composition in progress (marked text), nil when finished.
    func setPreedit(_ text: String?)

    /// Returns true when the terminal consumed the event (mouse reporting is on).
    @discardableResult func mouseButton(_ event: MouseButtonEvent) -> Bool
    func mouseMoved(to position: CGPoint, mods: Modifiers)
    func scroll(_ event: ScrollEvent)

    var hasSelection: Bool { get }
    func selectionText() -> String?
    func selectAll()
    func clearScrollback()
    /// +1 / -1 steps, nil resets to the configured size.
    func adjustFontSize(_ delta: Int?)
    /// Where the IME candidate window should go: cursor cell in view points, top-left origin.
    func imeCursorRect() -> CGRect

    /// The pane is going away; stop the session and free GPU resources.
    func close()
}

protocol TerminalSurfaceDelegate: AnyObject {
    /// Called on the main thread when the surface has new content (coalesced by the core).
    func surfaceNeedsDisplay(_ surface: any TerminalSurface)
    func surfaceTitleDidChange(_ surface: any TerminalSurface)
    /// The child process exited and the pane should close.
    func surfaceDidExit(_ surface: any TerminalSurface)
}

/// Options for a new surface. Grows to profile / command once the core config lands.
struct SurfaceConfig {
    var workingDirectory: String?
}

/// Creates surfaces; one per app so phase 2 can share the core app handle and GPU device.
protocol SurfaceFactory: AnyObject {
    func makeSurface(pane: PaneID, config: SurfaceConfig) -> any TerminalSurface
}
