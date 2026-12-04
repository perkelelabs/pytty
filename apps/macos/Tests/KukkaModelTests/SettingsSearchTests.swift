import Testing
@testable import KukkaModel

@Test func aPageMatchesWhenItsTitleHasEachWord() {
    #expect(SettingsSearch.pageMatches("Keyboard Shortcuts", query: "keyboard"))
    #expect(SettingsSearch.pageMatches("Keyboard Shortcuts", query: "SHORT key"))
    #expect(!SettingsSearch.pageMatches("Keyboard Shortcuts", query: "keyboard font"))
    // `!not` words only narrow the options; a query of only such words lists no page.
    #expect(SettingsSearch.pageMatches("Triggers", query: "trig !x"))
    #expect(!SettingsSearch.pageMatches("Triggers", query: "!x"))
    #expect(!SettingsSearch.pageMatches("Triggers", query: "  "))
}
