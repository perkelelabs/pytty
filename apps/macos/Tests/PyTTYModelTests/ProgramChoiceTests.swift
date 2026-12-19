import Testing
@testable import PyTTYModel

private let browsers = ["open -a /Applications/Safari.app {url}", "open -a /Applications/Firefox.app {url}"]

@Test func thePickerShowsTheProgramOfTheList() {
    #expect(ProgramChoice.selection(command: "", programs: browsers, custom: false) == "")
    #expect(ProgramChoice.selection(command: browsers[1], programs: browsers, custom: false) == browsers[1])
    // A command that is not in the list is a custom one.
    #expect(ProgramChoice.selection(command: "lynx {url}", programs: browsers, custom: false) == ProgramChoice.customTag)
    // Custom Command chosen by the user stays chosen while the field still holds a known command.
    #expect(ProgramChoice.selection(command: browsers[0], programs: browsers, custom: true) == ProgramChoice.customTag)
    #expect(ProgramChoice.selection(command: "", programs: browsers, custom: true) == ProgramChoice.customTag)
}

@Test func anotherKindOfLinkDropsAProgramOfTheOldListAndKeepsATypedCommand() {
    #expect(ProgramChoice.afterKindChange(browsers[0], oldPrograms: browsers) == nil)
    #expect(ProgramChoice.afterKindChange("my-viewer {path}", oldPrograms: browsers) == "my-viewer {path}")
    #expect(ProgramChoice.afterKindChange(nil, oldPrograms: browsers) == nil)
}
