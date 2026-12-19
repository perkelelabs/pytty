/// A value of a `PERCENT_OR_COUNT` option (`hotkey.height`, `hotkey.width`) as the settings
/// row shows it: a number and a unit. In the file a percentage is a string (`"40%"`, 10 to
/// 100) and a count is a whole number (1 to 1000: rows or columns).
public struct Extent: Equatable {
    public var number: Int
    public var isPercent: Bool

    public static let percents = 10...100
    public static let counts = 1...1000

    public init(number: Int, isPercent: Bool) {
        self.number = number
        self.isPercent = isPercent
    }

    /// Reads the TOML literal of the core: `"40%"` or `30`. Nil for anything else (empty: not set).
    public init?(literal: String) {
        if literal.hasPrefix("\""), literal.hasSuffix("%\""), literal.count > 3,
           let n = Int(literal.dropFirst().dropLast(2)) {
            self.init(number: n, isPercent: true)
        } else if let n = Int(literal) {
            self.init(number: n, isPercent: false)
        } else {
            return nil
        }
    }

    /// The number inside the limits of its unit.
    public var clamped: Extent {
        let limits = isPercent ? Self.percents : Self.counts
        return Extent(number: min(max(number, limits.lowerBound), limits.upperBound), isPercent: isPercent)
    }

    /// The TOML literal to write.
    public var literal: String {
        let n = clamped.number
        return isPercent ? "\"\(n)%\"" : String(n)
    }
}
