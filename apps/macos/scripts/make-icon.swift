// Draws the placeholder app icon and writes an .iconset directory.
// Usage: swift make-icon.swift <out.iconset>   (then: iconutil -c icns <out.iconset>)
import AppKit

let out = URL(filePath: CommandLine.arguments[1])
try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

func render(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let s = CGFloat(px) / 1024
    // macOS icon grid: 824pt body centred on a 1024pt canvas, ~185pt corner radius.
    let body = NSRect(x: 100 * s, y: 100 * s, width: 824 * s, height: 824 * s)
    let shape = NSBezierPath(roundedRect: body, xRadius: 185 * s, yRadius: 185 * s)
    NSGradient(starting: NSColor(calibratedRed: 0.16, green: 0.17, blue: 0.22, alpha: 1),
               ending: NSColor(calibratedRed: 0.06, green: 0.06, blue: 0.09, alpha: 1))!
        .draw(in: shape, angle: -90)

    // "kukka" is Finnish for flower: five petals around a centre.
    let centre = NSPoint(x: 600 * s, y: 420 * s)
    NSColor(calibratedRed: 0.98, green: 0.62, blue: 0.75, alpha: 1).setFill()
    for i in 0..<5 {
        let angle = CGFloat(i) * 2 * .pi / 5 + .pi / 2
        let r = 95 * s
        let c = NSPoint(x: centre.x + cos(angle) * r, y: centre.y + sin(angle) * r)
        NSBezierPath(ovalIn: NSRect(x: c.x - 72 * s, y: c.y - 72 * s, width: 144 * s, height: 144 * s)).fill()
    }
    NSColor(calibratedRed: 1, green: 0.85, blue: 0.35, alpha: 1).setFill()
    NSBezierPath(ovalIn: NSRect(x: centre.x - 58 * s, y: centre.y - 58 * s, width: 116 * s, height: 116 * s)).fill()

    // Prompt chevron.
    let prompt = NSBezierPath()
    prompt.lineWidth = 56 * s
    prompt.lineCapStyle = .round
    prompt.lineJoinStyle = .round
    prompt.move(to: NSPoint(x: 230 * s, y: 760 * s))
    prompt.line(to: NSPoint(x: 360 * s, y: 660 * s))
    prompt.line(to: NSPoint(x: 230 * s, y: 560 * s))
    NSColor(white: 0.92, alpha: 1).setStroke()
    prompt.stroke()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

for size in [16, 32, 128, 256, 512] {
    try! render(size).write(to: out.appending(path: "icon_\(size)x\(size).png"))
    try! render(size * 2).write(to: out.appending(path: "icon_\(size)x\(size)@2x.png"))
}
