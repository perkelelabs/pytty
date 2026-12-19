import Testing
@testable import PyTTYModel

@Test func tomlStringsRoundTrip() {
    for s in ["plain", "with \"quotes\"", "back\\slash", "tab\tnew\nline", ""] {
        #expect(TOML.unquote(TOML.quote(s)) == s)
    }
    #expect(TOML.quote("a\"b") == "\"a\\\"b\"")
    #expect(TOML.unquote("14") == "14")
}
