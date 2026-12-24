import AppKit
import PyTTYCore

/// What a pane's programs report (OSC 7501 / OSC 21337, `StatusChanged`).
struct PaneStatus: Equatable {
    var state: PyTTYProgramState
    /// The reporting program.
    var app: String?
    /// Its title or message.
    var text: String?
    /// 0...100; nil while working means indeterminate.
    var progress: Int?

    /// Lower is more urgent: what the tab shows first.
    var urgency: Int {
        switch state {
        case PY_TTY_PROGRAM_STATE_BLOCKED: 0
        case PY_TTY_PROGRAM_STATE_ERROR: 1
        case PY_TTY_PROGRAM_STATE_DONE: 2
        case PY_TTY_PROGRAM_STATE_WORKING: 3
        default: 9
        }
    }
}

/// A native tab's indicator: the most urgent program status of its panes, else OSC 9;4
/// progress.
enum TabIndicator: Equatable {
    case status(PaneStatus)
    case progress(PaneProgress)

    enum Look {
        case symbol(String, NSColor)
        case progress(Int?)
    }

    static func pick(statuses: [PaneStatus], progress: [PaneProgress]) -> TabIndicator? {
        if let status = statuses.filter({ $0.urgency < 9 }).min(by: { $0.urgency < $1.urgency }) {
            return .status(status)
        }
        return progress.first(where: \.isActive).map { .progress($0) }
    }

    /// The icon of a state, the same in a tab and in a row of the sidebar; nil for working
    /// (a spinner), for no state and for unknown.
    static func symbol(for state: PyTTYProgramState) -> (name: String, color: NSColor)? {
        switch state {
        case PY_TTY_PROGRAM_STATE_BLOCKED: ("hand.raised.fill", .systemOrange)
        case PY_TTY_PROGRAM_STATE_ERROR: ("exclamationmark.triangle.fill", .systemRed)
        case PY_TTY_PROGRAM_STATE_DONE: ("checkmark.circle.fill", .systemGreen)
        // Only a space row shows idle: a tab shows nothing then.
        case PY_TTY_PROGRAM_STATE_IDLE: ("moon.fill", .secondaryLabelColor)
        default: nil
        }
    }

    var look: Look {
        switch self {
        case .status(let s):
            // `pick` keeps only blocked, error, done and working.
            Self.symbol(for: s.state).map { .symbol($0.name, $0.color) } ?? .progress(s.progress)
        case .progress(let p):
            p.state == PY_TTY_PROGRESS_STATE_ERROR ? .symbol("exclamationmark.triangle.fill", .systemRed)
                : .progress(p.state == PY_TTY_PROGRESS_STATE_INDETERMINATE ? nil : p.percent)
        }
    }

    var tooltip: String? {
        switch self {
        case .status(let s):
            let what = switch s.state {
            case PY_TTY_PROGRAM_STATE_BLOCKED: "Waiting for you"
            case PY_TTY_PROGRAM_STATE_ERROR: "Failed"
            case PY_TTY_PROGRAM_STATE_DONE: "Done"
            default: "Working"
            }
            return [s.app, what, s.text].compactMap(\.self).joined(separator: ": ")
        case .progress(let p):
            return p.percent.map { "\($0) %" }
        }
    }
}
