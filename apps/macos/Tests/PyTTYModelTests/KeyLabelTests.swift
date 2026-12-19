import Testing
@testable import PyTTYModel

@Test func glyphsAreSpokenAsWords() {
    #expect(KeyLabel.spoken("\u{2303}F") == "Control F")
    #expect(KeyLabel.spoken("\u{21e7}\u{2318}\u{21a9}") == "Shift Command Return")
    #expect(KeyLabel.spoken("\u{2303}Page Up") == "Control Page Up")
}
