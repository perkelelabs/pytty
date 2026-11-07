// Sets the main display of the Tart VM (scripts/vm.sh) to a fixed mode, so runs are comparable:
// WIDTHxHEIGHT points at 2x (Retina), 60 Hz. Prints the mode in effect. Built on the host by
// vm.sh and run in the guest's GUI session; not for the user's Mac.
//   vm-display 1504x940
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
print(CGDisplayCopyDisplayMode(display).map(describe) ?? "unknown")
