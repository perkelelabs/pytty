/// Shell quoting for paths pasted into a terminal (drag and drop, Services).
public enum ShellEscape {
    /// Characters that never need quoting in POSIX shells.
    private static let safe = Set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789@%_+=:,./-")

    /// Backslash-escapes every unsafe character, like iTerm2 and Terminal.app do, so the
    /// result works in sh, bash, zsh and fish. Newlines are single-quoted because a
    /// backslash-newline is a line continuation.
    public static func quote(_ s: String) -> String {
        guard !s.isEmpty else { return "''" }
        var out = ""
        for ch in s {
            if safe.contains(ch) {
                out.append(ch)
            } else if ch == "\n" || ch == "\r" {
                out += "'\(ch)'"
            } else {
                out.append("\\")
                out.append(ch)
            }
        }
        return out
    }

    /// Quotes each path and joins them with spaces, ready to paste after a command.
    public static func quotePaths(_ paths: [String]) -> String {
        paths.map(quote).joined(separator: " ")
    }
}
