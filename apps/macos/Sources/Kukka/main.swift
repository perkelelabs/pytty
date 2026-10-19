import AppKit

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
// Also lets the bare executable from `swift run` behave like the bundled app. Set before any
// window exists so smoke runs never become a regular, activatable app.
app.setActivationPolicy(FocusPolicy.activationPolicy)
FocusPolicy.guardSmokeTest()
app.run()
