import Foundation

/// Minimal TOML literal helpers for string values crossing the bridge.
public enum TOML {
    public static func quote(_ s: String) -> String {
        var out = "\""
        for ch in s.unicodeScalars {
            switch ch {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\t": out += "\\t"
            default:
                if ch.value < 0x20 { out += String(format: "\\u%04X", ch.value) } else { out.unicodeScalars.append(ch) }
            }
        }
        return out + "\""
    }

    /// The text of a TOML basic string literal (other literals unchanged).
    public static func unquote(_ literal: String) -> String {
        guard literal.count >= 2, literal.first == "\"", literal.last == "\"" else { return literal }
        var out = ""
        var escape = false
        for ch in literal.dropFirst().dropLast() {
            if escape {
                switch ch {
                case "n": out.append("\n")
                case "t": out.append("\t")
                default: out.append(ch)
                }
                escape = false
            } else if ch == "\\" {
                escape = true
            } else {
                out.append(ch)
            }
        }
        return out
    }
}
