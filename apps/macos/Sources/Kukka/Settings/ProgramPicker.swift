import AppKit
import SwiftUI

/// The control for a command, of `links.editor` (`EditorRow`) and of a rule of Open Links
/// (`LinkProgramField`): no command, the installed programs and Custom Command. The field shows
/// the command, and "Choose…" gives the path of a program or an app.
struct ProgramPicker<Label: View>: View {
    /// What no command is called.
    let emptyTitle: String
    let programs: [(name: String, command: String)]
    /// The command in effect; empty for none.
    let command: String
    /// What the field shows.
    @Binding var text: String
    /// Custom Command is selected, whatever `command` is.
    @Binding var custom: Bool
    /// What the Open panel asks for.
    let message: String
    /// The command of the selected program; empty for none.
    let select: (String) -> Void
    /// Return in the field.
    let submit: () -> Void
    let choose: (String) -> Void
    @ViewBuilder let label: () -> Label

    /// The tag of Custom Command: never a command, which cannot hold a NUL.
    private static var customTag: String { "\u{0}custom" }

    private var isKnown: Bool { command.isEmpty || programs.contains { $0.command == command } }

    var body: some View {
        let selection = Binding<String>(
            get: { custom || !isKnown ? Self.customTag : command },
            set: { if $0 == Self.customTag { custom = true } else { select($0) } })
        VStack(alignment: .leading, spacing: 4) {
            Picker(selection: selection) {
                Text(emptyTitle).tag("")
                ForEach(programs, id: \.command) { Text($0.name).tag($0.command) }
                Text("Custom Command").tag(Self.customTag)
            } label: { label() }
            HStack {
                if selection.wrappedValue.isEmpty {
                    Spacer()
                } else {
                    TextField("Command", text: $text)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { submit() }
                }
                Button("Choose\u{2026}") { if let path = chosenPath() { choose(path) } }
            }
        }
    }

    /// The program or the app that the user chooses in the Open panel.
    private func chosenPath() -> String? {
        #if DEBUG || KUKKA_AUTOMATION
        if let url = DebugAutomation.chosenFile.take() { return url.path }
        #endif
        let panel = NSOpenPanel()
        panel.message = message
        panel.prompt = "Choose"
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        return panel.runModal() == .OK ? panel.url?.path : nil
    }
}
