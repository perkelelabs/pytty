import AppKit
import KukkaCore

/// What a pane's programs report (OSC 7501 / OSC 21337, `StatusChanged`).
struct PaneStatus: Equatable {
    var state: KukkaProgramState
    /// The reporting program.
    var app: String?
    /// Its title or message.
    var text: String?
    /// 0...100; nil while working means indeterminate.
    var progress: Int?

    /// Lower is more urgent: what the tab shows first.
    var urgency: Int {
        switch state {
        case KUKKA_PROGRAM_STATE_BLOCKED: 0
        case KUKKA_PROGRAM_STATE_ERROR: 1
        case KUKKA_PROGRAM_STATE_DONE: 2
        case KUKKA_PROGRAM_STATE_WORKING: 3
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

    var look: Look {
        switch self {
        case .status(let s):
            switch s.state {
            case KUKKA_PROGRAM_STATE_BLOCKED: .symbol("hand.raised.fill", .systemOrange)
            case KUKKA_PROGRAM_STATE_ERROR: .symbol("exclamationmark.triangle.fill", .systemRed)
            case KUKKA_PROGRAM_STATE_DONE: .symbol("checkmark.circle.fill", .systemGreen)
            default: .progress(s.progress)
            }
        case .progress(let p):
            p.state == KUKKA_PROGRESS_STATE_ERROR ? .symbol("exclamationmark.triangle.fill", .systemRed)
                : .progress(p.state == KUKKA_PROGRESS_STATE_INDETERMINATE ? nil : p.percent)
        }
    }

    var tooltip: String? {
        switch self {
        case .status(let s):
            let what = switch s.state {
            case KUKKA_PROGRAM_STATE_BLOCKED: "Waiting for you"
            case KUKKA_PROGRAM_STATE_ERROR: "Failed"
            case KUKKA_PROGRAM_STATE_DONE: "Done"
            default: "Working"
            }
            return [s.app, what, s.text].compactMap(\.self).joined(separator: ": ")
        case .progress(let p):
            return p.percent.map { "\($0) %" }
        }
    }
}
