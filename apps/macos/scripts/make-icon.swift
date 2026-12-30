// Draws the PyTTY ("pytty" is Finnish for wooden bucket/tub) app icon and writes an .iconset
// directory.
// Usage: swift make-icon.swift <out.iconset>   (then: iconutil -c icns <out.iconset>)
import AppKit

let out = URL(filePath: CommandLine.arguments[1])
try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

/// Approximates the lower half of an ellipse (from left to right or right to left) using cubic
/// Beziers (`kappa = 0.55228475`), matching the SVG elliptical arcs of the kiulu rim, hoops, and
/// base in AppKit's bottom-up coordinate space.
func addLowerEllipticalArc(
    to path: NSBezierPath,
    cx: CGFloat,
    cy: CGFloat,
    rx: CGFloat,
    ry: CGFloat,
    leftToRight: Bool
) {
    let k: CGFloat = 0.55228475
    if leftToRight {
        path.curve(
            to: NSPoint(x: cx, y: cy - ry),
            controlPoint1: NSPoint(x: cx - rx, y: cy - k * ry),
            controlPoint2: NSPoint(x: cx - k * rx, y: cy - ry)
        )
        path.curve(
            to: NSPoint(x: cx + rx, y: cy),
            controlPoint1: NSPoint(x: cx + k * rx, y: cy - ry),
            controlPoint2: NSPoint(x: cx + rx, y: cy - k * ry)
        )
    } else {
        path.curve(
            to: NSPoint(x: cx, y: cy - ry),
            controlPoint1: NSPoint(x: cx + rx, y: cy - k * ry),
            controlPoint2: NSPoint(x: cx + k * rx, y: cy - ry)
        )
        path.curve(
            to: NSPoint(x: cx - rx, y: cy),
            controlPoint1: NSPoint(x: cx - k * rx, y: cy - ry),
            controlPoint2: NSPoint(x: cx - rx, y: cy - k * ry)
        )
    }
}

func render(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let s = CGFloat(px) / 1024

    // Clean dark rounded terminal body (macOS HIG icon grid).
    let body = NSRect(x: 100 * s, y: 100 * s, width: 824 * s, height: 824 * s)
    let shape = NSBezierPath(roundedRect: body, xRadius: 185 * s, yRadius: 185 * s)
    NSGradient(starting: NSColor(calibratedRed: 0.19, green: 0.23, blue: 0.34, alpha: 1),
               ending: NSColor(calibratedRed: 0.10, green: 0.13, blue: 0.20, alpha: 1))!
        .draw(in: shape, angle: -90)

    let bezelStroke = NSBezierPath(roundedRect: body.insetBy(dx: 5 * s, dy: 5 * s),
                                   xRadius: 180 * s, yRadius: 180 * s)
    bezelStroke.lineWidth = 9 * s
    NSColor(calibratedRed: 0.30, green: 0.36, blue: 0.52, alpha: 0.45).setStroke()
    bezelStroke.stroke()

    // Inner terminal screen.
    let screen = NSRect(x: 145 * s, y: 145 * s, width: 734 * s, height: 734 * s)
    let screenPath = NSBezierPath(roundedRect: screen, xRadius: 110 * s, yRadius: 110 * s)
    NSGradient(starting: NSColor(calibratedRed: 0.07, green: 0.10, blue: 0.16, alpha: 1),
               ending: NSColor(calibratedRed: 0.05, green: 0.06, blue: 0.11, alpha: 1))!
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

    // Prompt chevron.
    let prompt = NSBezierPath()
    prompt.lineWidth = 53 * s
    prompt.lineCapStyle = .round
    prompt.lineJoinStyle = .round
    prompt.move(to: NSPoint(x: 220 * s, y: 584 * s))
    prompt.line(to: NSPoint(x: 344 * s, y: 488 * s))
    prompt.line(to: NSPoint(x: 220 * s, y: 392 * s))
    NSColor(calibratedRed: 0.97, green: 0.95, blue: 0.89, alpha: 1).setStroke()
    prompt.stroke()

    let cx: CGFloat = 612 * s
    let rimY: CGFloat = 584 * s
    let rimRx: CGFloat = 180 * s
    let rimRy: CGFloat = 46.4 * s
    let botY: CGFloat = 250 * s
    let botRx: CGFloat = 136 * s
    let ratio: CGFloat = rimRy / rimRx
    let botRy: CGFloat = botRx * ratio

    // Soft ground shadow beneath the kiulu.
    NSColor(calibratedRed: 0.02, green: 0.04, blue: 0.07, alpha: 0.8).setFill()
    NSBezierPath(ovalIn: NSRect(x: cx - 142 * s, y: botY - botRy - 26 * s, width: 284 * s, height: 50 * s)).fill()

    // Tall upright single-stave handle on the right side of the kiulu.
    let handle = NSBezierPath()
    handle.move(to: NSPoint(x: 712 * s, y: rimY))
    handle.line(to: NSPoint(x: 732 * s, y: 752 * s))
    handle.curve(to: NSPoint(x: 810 * s, y: 745 * s),
                 controlPoint1: NSPoint(x: 736 * s, y: 792 * s),
                 controlPoint2: NSPoint(x: 812 * s, y: 784 * s))
    handle.line(to: NSPoint(x: 792 * s, y: rimY))
    handle.close()
    NSGradient(colors: [
        NSColor(calibratedRed: 0.56, green: 0.33, blue: 0.13, alpha: 1),
        NSColor(calibratedRed: 0.87, green: 0.62, blue: 0.36, alpha: 1),
        NSColor(calibratedRed: 0.46, green: 0.27, blue: 0.11, alpha: 1),
    ])!.draw(in: handle, angle: 0)

    // Finger-grip cutout in the handle.
    NSGraphicsContext.saveGraphicsState()
    let holeCenter = NSPoint(x: 768 * s, y: 716 * s)
    let holeTransform = NSAffineTransform()
    holeTransform.translateX(by: holeCenter.x, yBy: holeCenter.y)
    holeTransform.rotate(byDegrees: -6.5)
    holeTransform.concat()
    let hole = NSBezierPath(ovalIn: NSRect(x: -16 * s, y: -28 * s, width: 32 * s, height: 56 * s))
    NSColor(calibratedRed: 0.06, green: 0.08, blue: 0.13, alpha: 1).setFill()
    hole.fill()
    hole.lineWidth = 7 * s
    NSColor(calibratedRed: 0.41, green: 0.23, blue: 0.09, alpha: 0.7).setStroke()
    hole.stroke()
    NSGraphicsContext.restoreGraphicsState()

    // Open rim and water surface inside the kiulu.
    let rimOuter = NSBezierPath(ovalIn: NSRect(x: cx - rimRx, y: rimY - rimRy, width: 2 * rimRx, height: 2 * rimRy))
    NSColor(calibratedRed: 0.85, green: 0.60, blue: 0.35, alpha: 1).setFill()
    rimOuter.fill()

    let innerRx = 157 * s
    let innerRy = 31 * s
    let rimInner = NSBezierPath(ovalIn: NSRect(x: cx - innerRx, y: rimY - innerRy - 1.5 * s, width: 2 * innerRx, height: 2 * innerRy))
    NSGradient(starting: NSColor(calibratedRed: 0.24, green: 0.13, blue: 0.04, alpha: 1),
               ending: NSColor(calibratedRed: 0.42, green: 0.24, blue: 0.09, alpha: 1))!
        .draw(in: rimInner, angle: -90)

    NSGraphicsContext.saveGraphicsState()
    rimInner.addClip()
    let water = NSBezierPath(ovalIn: NSRect(x: cx - 149 * s, y: rimY - 42 * s, width: 298 * s, height: 51 * s))
    NSGradient(colors: [
        NSColor(calibratedRed: 0.17, green: 0.36, blue: 0.56, alpha: 1),
        NSColor(calibratedRed: 0.40, green: 0.72, blue: 0.91, alpha: 1),
        NSColor(calibratedRed: 0.16, green: 0.31, blue: 0.48, alpha: 1),
    ])!.draw(in: water, angle: 0)
    let glint = NSBezierPath()
    glint.lineWidth = 9 * s
    glint.lineCapStyle = .round
    glint.move(to: NSPoint(x: 526 * s, y: 574 * s))
    glint.curve(to: NSPoint(x: 638 * s, y: 574 * s),
                controlPoint1: NSPoint(x: 564 * s, y: 583 * s),
                controlPoint2: NSPoint(x: 600 * s, y: 583 * s))
    NSColor(calibratedRed: 0.74, green: 0.89, blue: 0.98, alpha: 0.75).setStroke()
    glint.stroke()
    NSGraphicsContext.restoreGraphicsState()

    // Wooden bucket front body with matching elliptical top and bottom arcs.
    let bucket = NSBezierPath()
    bucket.move(to: NSPoint(x: cx - rimRx, y: rimY))
    addLowerEllipticalArc(to: bucket, cx: cx, cy: rimY, rx: rimRx, ry: rimRy, leftToRight: true)
    bucket.line(to: NSPoint(x: cx + botRx, y: botY))
    addLowerEllipticalArc(to: bucket, cx: cx, cy: botY, rx: botRx, ry: botRy, leftToRight: false)
    bucket.close()
    NSGradient(colors: [
        NSColor(calibratedRed: 0.55, green: 0.33, blue: 0.14, alpha: 1),
        NSColor(calibratedRed: 0.87, green: 0.62, blue: 0.36, alpha: 1),
        NSColor(calibratedRed: 0.77, green: 0.50, blue: 0.24, alpha: 1),
        NSColor(calibratedRed: 0.46, green: 0.27, blue: 0.11, alpha: 1),
    ])!.draw(in: bucket, angle: 0)

    // Stave seams and two slim graphite hoops matching the bucket's elliptical curvature.
    NSGraphicsContext.saveGraphicsState()
    bucket.addClip()
    NSColor(calibratedRed: 0.41, green: 0.23, blue: 0.09, alpha: 0.45).setStroke()
    for (xTop, xBot) in [(504, 520), (574, 582), (650, 642), (720, 704)] {
        let stave = NSBezierPath()
        stave.lineWidth = 11 * s
        stave.move(to: NSPoint(x: CGFloat(xTop) * s, y: 552 * s))
        stave.line(to: NSPoint(x: CGFloat(xBot) * s, y: 196 * s))
        stave.stroke()
    }

    let hoopGrad = NSGradient(colors: [
        NSColor(calibratedRed: 0.16, green: 0.19, blue: 0.24, alpha: 1),
        NSColor(calibratedRed: 0.48, green: 0.53, blue: 0.59, alpha: 1),
        NSColor(calibratedRed: 0.33, green: 0.38, blue: 0.44, alpha: 1),
        NSColor(calibratedRed: 0.15, green: 0.17, blue: 0.21, alpha: 1),
    ])!
    for (yTop, yBot) in [(492.0 * s, 469.5 * s), (350.0 * s, 327.5 * s)] {
        let tTop = (rimY - yTop) / (rimY - botY)
        let tBot = (rimY - yBot) / (rimY - botY)
        let rTop = rimRx - (rimRx - botRx) * tTop + 1.5 * s
        let rBot = rimRx - (rimRx - botRx) * tBot + 1.5 * s
        let hoop = NSBezierPath()
        hoop.move(to: NSPoint(x: cx - rTop, y: yTop))
        addLowerEllipticalArc(to: hoop, cx: cx, cy: yTop, rx: rTop, ry: rTop * ratio, leftToRight: true)
        hoop.line(to: NSPoint(x: cx + rBot, y: yBot))
        addLowerEllipticalArc(to: hoop, cx: cx, cy: yBot, rx: rBot, ry: rBot * ratio, leftToRight: false)
        hoop.close()
        hoopGrad.draw(in: hoop, angle: 0)
    }
    NSGraphicsContext.restoreGraphicsState()

    // Front rim highlight lip.
    let rimLip = NSBezierPath()
    rimLip.lineWidth = 14 * s
    rimLip.lineCapStyle = .round
    rimLip.move(to: NSPoint(x: cx - rimRx + 1.5 * s, y: rimY - 1.5 * s))
    addLowerEllipticalArc(
        to: rimLip, cx: cx, cy: rimY - 1.5 * s, rx: rimRx - 1.5 * s, ry: rimRy - 0.5 * s, leftToRight: true
    )
    NSColor(calibratedRed: 0.92, green: 0.72, blue: 0.49, alpha: 1).setStroke()
    rimLip.stroke()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

for size in [16, 32, 128, 256, 512] {
    try! render(size).write(to: out.appending(path: "icon_\(size)x\(size).png"))
    try! render(size * 2).write(to: out.appending(path: "icon_\(size)x\(size)@2x.png"))
}
