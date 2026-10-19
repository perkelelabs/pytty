import AppKit

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
// Also lets the bare executable from `swift run` behave like the bundled app.
app.setActivationPolicy(.regular)
app.run()
