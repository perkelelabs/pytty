// Sets the main display of the Tart VM (scripts/vm.sh) to a fixed mode, so runs are comparable:
// WIDTHxHEIGHT points at 2x (Retina), 60 Hz, and makes sure windows show on it. Prints the mode
// in effect. Built on the host by vm.sh and run in the guest's GUI session; not for the user's
// Mac.
//   vm-display 1504x940
import AppKit
import CoreGraphics
import Foundation

let wanted = CommandLine.arguments.dropFirst().first ?? "1504x940"
let size = wanted.split(separator: "x").compactMap { Int($0) }
guard size.count == 2 else {
    FileHandle.standardError.write("usage: vm-display WIDTHxHEIGHT (points)\n".data(using: .utf8)!)
    exit(2)
}
let display = CGMainDisplayID()
let options = [kCGDisplayShowDuplicateLowResolutionModes: true] as CFDictionary
let modes = CGDisplayCopyAllDisplayModes(display, options) as? [CGDisplayMode] ?? []

func describe(_ mode: CGDisplayMode) -> String {
    "\(mode.width)x\(mode.height) pt, \(mode.pixelWidth)x\(mode.pixelHeight) px, \(Int(mode.refreshRate.rounded())) Hz"
}

func matches(_ mode: CGDisplayMode) -> Bool {
    mode.width == size[0] && mode.height == size[1] && mode.pixelWidth == 2 * size[0] && mode.isUsableForDesktopGUI()
}

if let current = CGDisplayCopyDisplayMode(display), !matches(current) {
    guard let mode = modes.filter(matches).max(by: { $0.refreshRate < $1.refreshRate }) else {
        FileHandle.standardError.write("vm-display: no \(wanted) pt 2x mode; have: \(modes.map(describe))\n".data(using: .utf8)!)
        exit(1)
    }
    var config: CGDisplayConfigRef?
    guard CGBeginDisplayConfiguration(&config) == .success,
          CGConfigureDisplayWithDisplayMode(config, display, mode, nil) == .success,
          CGCompleteDisplayConfiguration(config, .permanently) == .success
    else {
        FileHandle.standardError.write("vm-display: could not switch to \(describe(mode))\n".data(using: .utf8)!)
        exit(1)
    }
}

// After long without input (seen 2026-12-01, 42 h after the guest booted; nothing in the VM
// is input but this) the window server reports every window occluded although it draws
// them. Kukka then presents no frame at all, and the checks of what panes show pass or fail
// for nothing. Input ends it: a mouse move to where the pointer already is. A window shown
// for a moment then has to be visible, or the run stops here.
let pointer = CGEvent(source: nil)?.location ?? .zero
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: pointer, mouseButton: .left)?
    .post(tap: .cghidEventTap)
let app = NSApplication.shared
app.setActivationPolicy(.accessory) // never takes the focus
let probe = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 64, height: 64), styleMask: .borderless,
                     backing: .buffered, defer: false)
probe.level = .floating
probe.orderFrontRegardless()
let shown = Date()
// Polls the occlusion state as the run loop delivers it; done once visible (at once, normally).
Timer.scheduledTimer(withTimeInterval: 0.02, repeats: true) { _ in
    let visible = probe.occlusionState.contains(.visible)
    guard visible || Date().timeIntervalSince(shown) > 3 else { return }
    probe.orderOut(nil)
    guard visible else {
        FileHandle.standardError.write(
            "vm-display: the guest's window server reports windows occluded even after input, so no frame would be presented; reboot the VM (tart stop)\n"
                .data(using: .utf8)!)
        exit(1)
    }
    print(CGDisplayCopyDisplayMode(display).map(describe) ?? "unknown")
    exit(0)
}
app.run()
