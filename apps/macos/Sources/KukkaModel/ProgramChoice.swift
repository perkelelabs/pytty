/// What the control of a command shows (`ProgramPicker`: `links.editor` and the Program of a rule
/// of Open Links): no command, a program of the list, or Custom Command with its field.
public enum ProgramChoice {
    /// The tag of Custom Command: never a command, which cannot hold a NUL.
    public static let customTag = "\u{0}custom"

    /// The tag of the selected item: "" for no command, the command of a program of the list,
    /// else Custom Command (also while the user has chosen it, whatever the command is).
    public static func selection(command: String, programs: [String], custom: Bool) -> String {
        custom || !(command.isEmpty || programs.contains(command)) ? customTag : command
    }

    /// The command of a rule after its kind of link changed from the one of `oldPrograms`: a
    /// program of the old list does not fit the new kind and goes; a typed command stays.
    public static func afterKindChange(_ command: String?, oldPrograms: [String]) -> String? {
        guard let command, !oldPrograms.contains(command) else { return nil }
        return command
    }
}
