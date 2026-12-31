import AppKit
import CoreGraphics
import PyTTYCore

/// Renders and caches the vector icons of agent programs (`pytty_agent_icon_svg`) and
/// project favicons (`ProjectIconInfo`) for the macOS sidebar.
@MainActor
enum SidebarIcons {
    private static var agentCache: [UInt32: NSImage] = [:]

    /// Template `NSImage` (24×24 pt) for `icon`, tinted by `NSImageView.contentTintColor`.
    static func agentImage(_ icon: PyTTYAgentIcon) -> NSImage {
        if let cached = agentCache[icon.rawValue] {
            return cached
        }
        let svg = String(cString: pytty_agent_icon_svg(icon))
        let paths = extractPathData(from: svg).map(parseSVGPath)
        let image = NSImage(size: NSSize(width: 24, height: 24), flipped: true) { _ in
            guard let ctx = NSGraphicsContext.current?.cgContext else { return false }
            ctx.setFillColor(NSColor.black.cgColor)
            for path in paths {
                ctx.addPath(path)
                ctx.fillPath(using: .evenOdd)
            }
            return true
        }
        image.isTemplate = true
        agentCache[icon.rawValue] = image
        return image
    }

    /// Full-colour `NSImage` for a space's project favicon, or nil when unsupported.
    static func projectImage(_ icon: ProjectIconInfo) -> NSImage? {
        switch icon {
        case .pixels(let width, let height, let rgba):
            guard width > 0, height > 0, rgba.count >= width * height * 4 else { return nil }
            let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
            let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue)
            guard let provider = CGDataProvider(data: rgba as CFData),
                  let cgImage = CGImage(
                      width: width,
                      height: height,
                      bitsPerComponent: 8,
                      bitsPerPixel: 32,
                      bytesPerRow: width * 4,
                      space: colorSpace,
                      bitmapInfo: bitmapInfo,
                      provider: provider,
                      decode: nil,
                      shouldInterpolate: true,
                      intent: .defaultIntent)
            else { return nil }
            return NSImage(cgImage: cgImage, size: NSSize(width: width, height: height))

        case .svg:
            return nil
        }
    }

    // MARK: - Minimal SVG <path d="..."> parser (24×24 viewBox)

    private static func extractPathData(from svg: String) -> [String] {
        var result: [String] = []
        var search = svg.startIndex
        while let tagRange = svg.range(of: "<path", range: search..<svg.endIndex),
              let closeIdx = svg[tagRange.upperBound...].firstIndex(of: ">") {
            let attrs = svg[tagRange.upperBound..<closeIdx]
            if let dRange = attrs.range(of: "d=\"") {
                let start = dRange.upperBound
                if let end = attrs[start...].firstIndex(of: "\"") {
                    result.append(String(attrs[start..<end]))
                }
            }
            search = svg.index(after: closeIdx)
        }
        return result
    }

    private static func parseSVGPath(_ d: String) -> CGPath {
        let path = CGMutablePath()
        var scanner = PathScanner(d)
        var current = CGPoint.zero
        var subpathStart = CGPoint.zero
        var lastControl: CGPoint?
        var lastCommand: Character = " "

        while let cmd = scanner.nextCommand() {
            let rel = cmd.isLowercase
            switch cmd.lowercased() {
            case "m":
                var first = true
                while let x = scanner.nextNumber(), let y = scanner.nextNumber() {
                    let pt = rel ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                    if first {
                        path.move(to: pt)
                        subpathStart = pt
                        first = false
                    } else {
                        path.addLine(to: pt)
                    }
                    current = pt
                }
                lastControl = nil

            case "l":
                while let x = scanner.nextNumber(), let y = scanner.nextNumber() {
                    let pt = rel ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                    path.addLine(to: pt)
                    current = pt
                }
                lastControl = nil

            case "h":
                while let x = scanner.nextNumber() {
                    let pt = CGPoint(x: rel ? current.x + x : x, y: current.y)
                    path.addLine(to: pt)
                    current = pt
                }
                lastControl = nil

            case "v":
                while let y = scanner.nextNumber() {
                    let pt = CGPoint(x: current.x, y: rel ? current.y + y : y)
                    path.addLine(to: pt)
                    current = pt
                }
                lastControl = nil

            case "c":
                while let x1 = scanner.nextNumber(), let y1 = scanner.nextNumber(),
                      let x2 = scanner.nextNumber(), let y2 = scanner.nextNumber(),
                      let x = scanner.nextNumber(), let y = scanner.nextNumber() {
                    let c1 = rel ? CGPoint(x: current.x + x1, y: current.y + y1) : CGPoint(x: x1, y: y1)
                    let c2 = rel ? CGPoint(x: current.x + x2, y: current.y + y2) : CGPoint(x: x2, y: y2)
                    let end = rel ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                    path.addCurve(to: end, control1: c1, control2: c2)
                    lastControl = c2
                    current = end
                }

            case "s":
                while let x2 = scanner.nextNumber(), let y2 = scanner.nextNumber(),
                      let x = scanner.nextNumber(), let y = scanner.nextNumber() {
                    let c1: CGPoint
                    if let lc = lastControl, lastCommand == "c" || lastCommand == "C" || lastCommand == "s" || lastCommand == "S" {
                        c1 = CGPoint(x: 2 * current.x - lc.x, y: 2 * current.y - lc.y)
                    } else {
                        c1 = current
                    }
                    let c2 = rel ? CGPoint(x: current.x + x2, y: current.y + y2) : CGPoint(x: x2, y: y2)
                    let end = rel ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                    path.addCurve(to: end, control1: c1, control2: c2)
                    lastControl = c2
                    current = end
                    lastCommand = cmd
                }

            case "q":
                while let x1 = scanner.nextNumber(), let y1 = scanner.nextNumber(),
                      let x = scanner.nextNumber(), let y = scanner.nextNumber() {
                    let c = rel ? CGPoint(x: current.x + x1, y: current.y + y1) : CGPoint(x: x1, y: y1)
                    let end = rel ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                    path.addQuadCurve(to: end, control: c)
                    lastControl = c
                    current = end
                }

            case "t":
                while let x = scanner.nextNumber(), let y = scanner.nextNumber() {
                    let c: CGPoint
                    if let lc = lastControl, lastCommand == "q" || lastCommand == "Q" || lastCommand == "t" || lastCommand == "T" {
                        c = CGPoint(x: 2 * current.x - lc.x, y: 2 * current.y - lc.y)
                    } else {
                        c = current
                    }
                    let end = rel ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                    path.addQuadCurve(to: end, control: c)
                    lastControl = c
                    current = end
                    lastCommand = cmd
                }

            case "a":
                while let rx = scanner.nextNumber(), let ry = scanner.nextNumber(),
                      let rot = scanner.nextNumber(),
                      let largeArc = scanner.nextFlag(), let sweep = scanner.nextFlag(),
                      let x = scanner.nextNumber(), let y = scanner.nextNumber() {
                    let end = rel ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                    addSVGArc(to: path, from: current, to: end,
                              rx: rx, ry: ry, rotationDegrees: rot,
                              largeArc: largeArc, sweep: sweep)
                    current = end
                }
                lastControl = nil

            case "z":
                path.closeSubpath()
                current = subpathStart
                lastControl = nil

            default:
                break
            }
            lastCommand = cmd
        }
        return path
    }

    /// Converts an SVG elliptical arc (W3C SVG 1.1 F.6.5) into cubic Bezier segments.
    private static func addSVGArc(
        to path: CGMutablePath,
        from p0: CGPoint,
        to p1: CGPoint,
        rx rawRx: CGFloat,
        ry rawRy: CGFloat,
        rotationDegrees: CGFloat,
        largeArc: Bool,
        sweep: Bool
    ) {
        if p0 == p1 { return }
        var rx = abs(rawRx)
        var ry = abs(rawRy)
        if rx < 1e-6 || ry < 1e-6 {
            path.addLine(to: p1)
            return
        }
        let phi = rotationDegrees * .pi / 180.0
        let cosPhi = cos(phi)
        let sinPhi = sin(phi)

        let dx = (p0.x - p1.x) / 2.0
        let dy = (p0.y - p1.y) / 2.0
        let x1p = cosPhi * dx + sinPhi * dy
        let y1p = -sinPhi * dx + cosPhi * dy

        var rxSq = rx * rx
        var rySq = ry * ry
        let x1pSq = x1p * x1p
        let y1pSq = y1p * y1p

        let lambda = x1pSq / rxSq + y1pSq / rySq
        if lambda > 1.0 {
            let s = sqrt(lambda)
            rx *= s
            ry *= s
            rxSq = rx * rx
            rySq = ry * ry
        }

        let num = max(0, rxSq * rySq - rxSq * y1pSq - rySq * x1pSq)
        let den = rxSq * y1pSq + rySq * x1pSq
        let factor = (largeArc == sweep ? -1.0 : 1.0) * sqrt(num / max(den, 1e-12))
        let cxp = factor * (rx * y1p / ry)
        let cyp = factor * (-ry * x1p / rx)

        let cx = cosPhi * cxp - sinPhi * cyp + (p0.x + p1.x) / 2.0
        let cy = sinPhi * cxp + cosPhi * cyp + (p0.y + p1.y) / 2.0

        func angle(_ ux: CGFloat, _ uy: CGFloat, _ vx: CGFloat, _ vy: CGFloat) -> CGFloat {
            let dot = ux * vx + uy * vy
            let len = max(1e-12, sqrt((ux * ux + uy * uy) * (vx * vx + vy * vy)))
            let sign: CGFloat = (ux * vy - uy * vx) < 0 ? -1.0 : 1.0
            return sign * acos(min(1.0, max(-1.0, dot / len)))
        }

        let ux = (x1p - cxp) / rx
        let uy = (y1p - cyp) / ry
        let vx = (-x1p - cxp) / rx
        let vy = (-y1p - cyp) / ry

        let theta1 = angle(1, 0, ux, uy)
        var dTheta = angle(ux, uy, vx, vy)
        if !sweep && dTheta > 0 { dTheta -= 2 * .pi }
        if sweep && dTheta < 0 { dTheta += 2 * .pi }

        let segments = max(1, Int(ceil(abs(dTheta) / (.pi / 2.0))))
        let delta = dTheta / CGFloat(segments)
        let alpha = (4.0 / 3.0) * tan(delta / 4.0)

        func map(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: cosPhi * (rx * x) - sinPhi * (ry * y) + cx,
                    y: sinPhi * (rx * x) + cosPhi * (ry * y) + cy)
        }

        var t1 = theta1
        for _ in 0..<segments {
            let t2 = t1 + delta
            let cos1 = cos(t1), sin1 = sin(t1)
            let cos2 = cos(t2), sin2 = sin(t2)
            let c1 = map(cos1 - alpha * sin1, sin1 + alpha * cos1)
            let c2 = map(cos2 + alpha * sin2, sin2 - alpha * cos2)
            let end = map(cos2, sin2)
            path.addCurve(to: end, control1: c1, control2: c2)
            t1 = t2
        }
    }

    private struct PathScanner {
        private let chars: [Character]
        private var index = 0

        init(_ s: String) {
            self.chars = Array(s)
        }

        private mutating func skipSeparators() {
            while index < chars.count, chars[index].isWhitespace || chars[index] == "," {
                index += 1
            }
        }

        mutating func nextCommand() -> Character? {
            skipSeparators()
            guard index < chars.count, chars[index].isLetter else { return nil }
            let c = chars[index]
            index += 1
            return c
        }

        mutating func nextFlag() -> Bool? {
            skipSeparators()
            guard index < chars.count else { return nil }
            if chars[index] == "0" { index += 1; return false }
            if chars[index] == "1" { index += 1; return true }
            return nil
        }

        mutating func nextNumber() -> CGFloat? {
            skipSeparators()
            guard index < chars.count else { return nil }
            let start = index
            if chars[index] == "+" || chars[index] == "-" {
                index += 1
            }
            var hasDigits = false
            while index < chars.count, chars[index].isNumber {
                hasDigits = true
                index += 1
            }
            if index < chars.count, chars[index] == "." {
                index += 1
                while index < chars.count, chars[index].isNumber {
                    hasDigits = true
                    index += 1
                }
            }
            guard hasDigits else {
                index = start
                return nil
            }
            if index < chars.count, chars[index] == "e" || chars[index] == "E" {
                let expStart = index
                index += 1
                if index < chars.count, chars[index] == "+" || chars[index] == "-" {
                    index += 1
                }
                var expDigits = false
                while index < chars.count, chars[index].isNumber {
                    expDigits = true
                    index += 1
                }
                if !expDigits { index = expStart }
            }
            guard let val = Double(String(chars[start..<index])) else {
                index = start
                return nil
            }
            return CGFloat(val)
        }
    }
}
