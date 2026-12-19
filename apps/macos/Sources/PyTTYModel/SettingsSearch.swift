/// The search of the Settings window, beside the core's search of the options.
public enum SettingsSearch {
    /// Whether the search lists the page `title` after the options (the same rule on Linux and
    /// Windows): each word of `query` that does not start with `!` is in the title, ignoring
    /// case, and there is such a word.
    public static func pageMatches(_ title: String, query: String) -> Bool {
        let words = query.lowercased().split(whereSeparator: \.isWhitespace).filter { !$0.hasPrefix("!") }
        let title = title.lowercased()
        return !words.isEmpty && words.allSatisfy { title.contains($0) }
    }
}
