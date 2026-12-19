// Draws the PyTTY ("Pyjama TTY", and Finnish for bucket/tub) app icon and writes an .iconset
// directory.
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
    // Convert top-down 128x128 SVG coords to AppKit bottom-up 1024x1024 canvas.
    let body = NSRect(x: 100 * s, y: 100 * s, width: 824 * s, height: 824 * s)
    let shape = NSBezierPath(roundedRect: body, xRadius: 185 * s, yRadius: 185 * s)
    NSGradient(starting: NSColor(calibratedRed: 0.18, green: 0.24, blue: 0.44, alpha: 1),
               ending: NSColor(calibratedRed: 0.10, green: 0.13, blue: 0.25, alpha: 1))!
        .draw(in: shape, angle: -90)

    // Subtle vertical pyjama stripes inside the bezel.
    NSGraphicsContext.saveGraphicsState()
    shape.addClip()
    NSColor(calibratedRed: 0.29, green: 0.38, blue: 0.66, alpha: 0.35).setFill()
    var sx: CGFloat = 175
    while sx < 920 {
        NSBezierPath(rect: NSRect(x: sx * s, y: 100 * s, width: 44 * s, height: 824 * s)).fill()
        sx += 118
    }
    NSGraphicsContext.restoreGraphicsState()

    // Inner terminal screen.
    let screen = NSRect(x: 145 * s, y: 145 * s, width: 734 * s, height: 734 * s)
    let screenPath = NSBezierPath(roundedRect: screen, xRadius: 110 * s, yRadius: 110 * s)
    NSGradient(starting: NSColor(calibratedRed: 0.08, green: 0.11, blue: 0.19, alpha: 1),
               ending: NSColor(calibratedRed: 0.05, green: 0.07, blue: 0.13, alpha: 1))!
        .draw(in: screenPath, angle: -90)

    // Top-left window dots.
    let dotColors = [
        NSColor(calibratedRed: 0.88, green: 0.35, blue: 0.28, alpha: 1),
        NSColor(calibratedRed: 0.99, green: 0.90, blue: 0.54, alpha: 1),
        NSColor(calibratedRed: 0.55, green: 0.91, blue: 0.60, alpha: 1),
    ]
    for (i, col) in dotColors.enumerated() {
        col.setFill()
        let cx = (225 + CGFloat(i) * 66) * s
        NSBezierPath(ovalIn: NSRect(x: cx - 19 * s, y: 785 * s, width: 38 * s, height: 38 * s)).fill()
    }

    // Prompt chevron and cozy mint underscore cursor.
    let prompt = NSBezierPath()
    prompt.lineWidth = 48 * s
    prompt.lineCapStyle = .round
    prompt.lineJoinStyle = .round
    prompt.move(to: NSPoint(x: 220 * s, y: 635 * s))
    prompt.line(to: NSPoint(x: 325 * s, y: 550 * s))
    prompt.line(to: NSPoint(x: 220 * s, y: 465 * s))
    NSColor(calibratedRed: 0.97, green: 0.95, blue: 0.89, alpha: 1).setStroke()
    prompt.stroke()

    NSColor(calibratedRed: 0.55, green: 0.91, blue: 0.60, alpha: 1).setFill()
    NSBezierPath(roundedRect: NSRect(x: 345 * s, y: 448 * s, width: 98 * s, height: 42 * s),
                 xRadius: 21 * s, yRadius: 21 * s).fill()

    // Wooden pytty (sauna bucket).
    let bucket = NSBezierPath()
    bucket.move(to: NSPoint(x: 505 * s, y: 485 * s))
    bucket.line(to: NSPoint(x: 790 * s, y: 485 * s))
    bucket.line(to: NSPoint(x: 758 * s, y: 245 * s))
    bucket.curve(to: NSPoint(x: 537 * s, y: 245 * s),
                 controlPoint1: NSPoint(x: 745 * s, y: 195 * s),
                 controlPoint2: NSPoint(x: 550 * s, y: 195 * s))
    bucket.close()
    NSGradient(starting: NSColor(calibratedRed: 0.55, green: 0.33, blue: 0.14, alpha: 1),
               ending: NSColor(calibratedRed: 0.85, green: 0.59, blue: 0.33, alpha: 1))!
        .draw(in: bucket, angle: 0)

    NSGraphicsContext.saveGraphicsState()
    bucket.addClip()
    NSColor(calibratedRed: 0.41, green: 0.23, blue: 0.09, alpha: 0.55).setStroke()
    for xTop in [560, 616, 678, 734] {
        let stave = NSBezierPath()
        stave.lineWidth = 10 * s
        stave.move(to: NSPoint(x: CGFloat(xTop) * s, y: 485 * s))
        stave.line(to: NSPoint(x: (CGFloat(xTop) * 0.85 + 97) * s, y: 205 * s))
        stave.stroke()
    }
    NSColor(calibratedRed: 0.33, green: 0.37, blue: 0.43, alpha: 1).setFill()
    NSBezierPath(rect: NSRect(x: 495 * s, y: 392 * s, width: 310 * s, height: 32 * s)).fill()
    NSBezierPath(rect: NSRect(x: 515 * s, y: 280 * s, width: 270 * s, height: 32 * s)).fill()
    NSGraphicsContext.restoreGraphicsState()

    // Striped pyjama nightcap (yomyssy).
    let cap = NSBezierPath()
    cap.move(to: NSPoint(x: 498 * s, y: 505 * s))
    cap.curve(to: NSPoint(x: 688 * s, y: 690 * s),
              controlPoint1: NSPoint(x: 498 * s, y: 635 * s),
              controlPoint2: NSPoint(x: 590 * s, y: 698 * s))
    cap.curve(to: NSPoint(x: 820 * s, y: 505 * s),
              controlPoint1: NSPoint(x: 760 * s, y: 685 * s),
              controlPoint2: NSPoint(x: 815 * s, y: 615 * s))
    cap.close()
    NSColor(calibratedRed: 0.85, green: 0.31, blue: 0.26, alpha: 1).setFill()
    cap.fill()

    NSGraphicsContext.saveGraphicsState()
    cap.addClip()
    NSColor(calibratedRed: 0.97, green: 0.95, blue: 0.89, alpha: 1).setFill()
    for dy in [-60, 20, 100] {
        let stripe = NSBezierPath()
        stripe.move(to: NSPoint(x: 470 * s, y: CGFloat(515 + dy) * s))
        stripe.line(to: NSPoint(x: 720 * s, y: CGFloat(645 + dy) * s))
        stripe.line(to: NSPoint(x: 745 * s, y: CGFloat(605 + dy) * s))
        stripe.line(to: NSPoint(x: 495 * s, y: CGFloat(475 + dy) * s))
        stripe.close()
        stripe.fill()
    }
    NSGraphicsContext.restoreGraphicsState()

    // Fluffy cream cuff.
    NSColor(calibratedRed: 0.97, green: 0.95, blue: 0.89, alpha: 1).setFill()
    NSBezierPath(roundedRect: NSRect(x: 482 * s, y: 468 * s, width: 332 * s, height: 62 * s),
                 xRadius: 31 * s, yRadius: 31 * s).fill()

    // Pom-pom.
    NSColor(calibratedRed: 0.99, green: 0.90, blue: 0.54, alpha: 1).setFill()
    NSBezierPath(ovalIn: NSRect(x: 774 * s, y: 494 * s, width: 82 * s, height: 82 * s)).fill()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

for size in [16, 32, 128, 256, 512] {
    try! render(size).write(to: out.appending(path: "icon_\(size)x\(size).png"))
    try! render(size * 2).write(to: out.appending(path: "icon_\(size)x\(size)@2x.png"))
}
