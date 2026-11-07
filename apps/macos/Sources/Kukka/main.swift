import AppKit

LaunchTrace.mark("main")
// The core and the first shells start before AppKit, see AppDelegate.init.
let delegate = AppDelegate()
let app = NSApplication.shared
LaunchTrace.mark("app_created")
app.delegate = delegate
// Also lets the bare executable from `swift run` behave like the bundled app. Set before any
// window exists so smoke runs never become a regular, activatable app.
app.setActivationPolicy(FocusPolicy.activationPolicy)
FocusPolicy.guardSmokeTest()
// The GPU device, its pipelines and the font, on background threads while AppKit finishes
// launching and the first window is made. Only now: Metal and CoreGraphics work on other
// threads must not race NSApplication's own setup of the window server connection.
delegate.core.warmUp(scale: Float(NSScreen.main?.backingScaleFactor ?? 2))
LaunchTrace.mark("run")
app.run()
