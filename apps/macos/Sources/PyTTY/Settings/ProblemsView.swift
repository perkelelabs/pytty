import AppKit
import SwiftUI

/// The Problems page: each problem of the config file in the words of the banner, where it
/// is, and the button of its fix (the core decides both). A problem about an option leads
/// to the row of that option. The page is first in the Settings, only while the file has
/// problems (`SettingsWindowController.syncProblemsPage`).
struct ProblemsView: View {
    let model: SettingsModel

    var body: some View {
        Form {
            Section {
                ForEach(model.problems) { problem in
                    ProblemRow(model: model, problem: problem)
                }
            } header: {
                Text("Problems in the Configuration File")
            } footer: {
                Text("pytty cannot use these lines of the configuration file and ignores them. Remove a line or reset its setting with the button of the line, or open the file and correct the line.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section {
                Button("Open Configuration") { model.openConfigFile() }
            }
        }
        .formStyle(.grouped)
        .frame(minWidth: 520, idealWidth: 560, minHeight: 360)
        .overlay {
            if model.problems.isEmpty {
                Text("No Problems").font(.title3).foregroundStyle(.secondary)
            }
        }
    }
}

private struct ProblemRow: View {
    let model: SettingsModel
    let problem: ConfigProblemInfo

    var body: some View {
        HStack {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.yellow)
            VStack(alignment: .leading, spacing: 2) {
                Text(problem.title).textSelection(.enabled)
                if !problem.subtitle.isEmpty {
                    Text(problem.subtitle).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
            Spacer()
            if !problem.fixLabel.isEmpty {
                Button(problem.fixLabel) {
                    ConfigProblemFix.run(problem, in: AppDelegate.shared.settingsWindow.window)
                }
                .help(problem.fixDescription)
            }
            if !problem.option.isEmpty, model.canReveal(problem.option) {
                Button { model.reveal(problem.option) } label: { Image(systemName: "chevron.right") }
                    .buttonStyle(.borderless)
                    .help("Show the setting")
                    .accessibilityLabel("Show the setting")
            }
        }
    }
}
