import AppKit
import Observation
import SwiftUI

/// "Import from iTerm2": what the import would add to the config file (profiles, colour
/// schemes, triggers, the hotkey window), with the exact changes and what is left out
/// under "Show details". Nothing is written before Import; iTerm2's files are only read.
/// On first launch it is offered as a sheet on the first window (Import / Not Now /
/// Never); the app menu and Settings open it as a window any time.
final class ITerm2ImportWindowController: NSWindowController {
    private let core: Core
    private let hosting: NSHostingController<ITerm2ImportView>
    /// The window the first-launch offer is a sheet on.
    private var sheetParent: NSWindow?
    /// Whether "Show details" is open (kept across plans).
    let disclosure = ITerm2ImportView.Disclosure()

    /// Set once the user chose Never (or imported) on the first-launch offer.
    static let declinedKey = "ITerm2ImportDeclined"

    init(core: Core) {
        self.core = core
        hosting = NSHostingController(rootView: ITerm2ImportView(state: .loading, offering: false, disclosure: disclosure, action: { _ in }))
        // The window follows the view, so "Show details" grows it (also as a sheet).
        hosting.sizingOptions = [.preferredContentSize]
        let window = NSWindow(contentViewController: hosting)
        window.title = "Import from iTerm2"
        window.styleMask = [.titled, .closable, .resizable]
        window.isRestorable = false
        super.init(window: window)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// From the menu or Settings: plans the import afresh and shows it as a window.
    func show() {
        guard let window, plan(offering: false) else { return }
        if window.isVisible != true { window.center() }
        FocusPolicy.show(window)
    }

    /// First launch: a sheet on `parent`, when there is something to import.
    func offer(on parent: NSWindow) {
        guard let window, plan(offering: true) else { return }
        sheetParent = parent
        parent.beginSheet(window)
    }

    /// Fills the view with a new plan; false (nothing shown) when an offer has nothing to
    /// import, so first launch stays quiet.
    private func plan(offering: Bool) -> Bool {
        switch core.planITerm2Import() {
        case .success(let plan): render(.plan(plan), offering: offering)
        case .failure(let error):
            if offering { return false }
            render(.failed(error.message), offering: false)
        }
        return true
    }

    private func render(_ state: ITerm2ImportView.State, offering: Bool) {
        hosting.rootView = ITerm2ImportView(state: state, offering: offering, disclosure: disclosure) { [weak self] choice in
            self?.chose(choice, offering: offering)
        }
    }

    private func chose(_ choice: ITerm2ImportView.Choice, offering: Bool) {
        switch choice {
        case .importNow:
            if offering { UserDefaults.standard.set(true, forKey: Self.declinedKey) }
            switch core.applyITerm2Import() {
            case .success: render(.done, offering: false)
            case .failure(let error): render(.failed(error.message), offering: false)
            }
        case .never:
            UserDefaults.standard.set(true, forKey: Self.declinedKey)
            dismiss()
        case .notNow:
            dismiss()
        }
    }

    private func dismiss() {
        guard let window else { return }
        if let parent = sheetParent {
            parent.endSheet(window)
            sheetParent = nil
        } else {
            close()
        }
    }

    #if DEBUG || KUKKA_AUTOMATION
    func importNow() { chose(.importNow, offering: sheetParent != nil) }
    #endif
}

struct ITerm2ImportView: View {
    enum State {
        case loading
        case plan(ITerm2ImportPlan)
        case failed(String)
        case done
    }

    enum Choice { case importNow, notNow, never }

    @Observable
    final class Disclosure {
        var expanded = false
        var tab = 0
    }

    let state: State
    /// The first-launch offer (adds Never and the "later" hint).
    let offering: Bool
    @Bindable var disclosure: Disclosure
    let action: (Choice) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch state {
            case .loading:
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            case .plan(let plan):
                planView(plan)
            case .failed(let message):
                notice(message, symbol: "exclamationmark.triangle.fill", color: .yellow)
                HStack { Spacer(); Button("Close") { action(.notNow) }.keyboardShortcut(.cancelAction) }
            case .done:
                notice("Imported. kukka now uses your iTerm2 profiles; the config file has every setting.",
                       symbol: "checkmark.circle.fill", color: .green)
                HStack {
                    Spacer()
                    Button("Done") { action(.notNow) }.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
                }
            }
        }
        .padding(20)
        .frame(minWidth: 560, idealWidth: 640)
    }

    private func planView(_ plan: ITerm2ImportPlan) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 14) {
                Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 56, height: 56)
                VStack(alignment: .leading, spacing: 6) {
                    Text("Import your iTerm2 profiles, colours, triggers and hotkey window?").font(.headline)
                    Text(summary(plan)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if offering {
                        Text("You can import later from the kukka menu or Settings.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            DisclosureGroup("Show details", isExpanded: $disclosure.expanded) {
                VStack(alignment: .leading, spacing: 8) {
                    Picker("", selection: $disclosure.tab) {
                        Text("Changes to the Config File").tag(0)
                        Text("Not Imported (\(plan.skipped.count))").tag(1)
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    if disclosure.tab == 0 {
                        ScrollView([.vertical, .horizontal]) {
                            Text(plan.diff).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                                .fixedSize().padding(8)
                        }
                        .defaultScrollAnchor(.topLeading)
                        .background(Color(nsColor: .textBackgroundColor))
                        .clipShape(RoundedRectangle(cornerRadius: 6))
                    } else {
                        Table(plan.skipped) {
                            TableColumn("Profile") { Text($0.profile ?? "(global)") }.width(min: 60, ideal: 80, max: 140)
                            TableColumn("Setting") { Text($0.setting).help($0.setting) }.width(min: 100, ideal: 170)
                            TableColumn("Not imported because") { Text($0.reason).help($0.reason) }.width(min: 160, ideal: 340)
                        }
                    }
                }
                // Fixed, so the window grows by a screenful instead of the whole diff.
                .frame(height: 320)
                .padding(.top, 6)
            }
            HStack {
                if offering { Button("Never") { action(.never) } }
                Spacer()
                Button("Not Now") { action(.notNow) }.keyboardShortcut(.cancelAction)
                Button("Import") { action(.importNow) }.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
            }
        }
    }

    private func summary(_ plan: ITerm2ImportPlan) -> String {
        let n = plan.profiles.count
        var parts = ["\(n) profile\(n == 1 ? "" : "s") (\(plan.profiles.joined(separator: ", ")))"]
        if plan.triggers > 0 { parts.append("\(plan.triggers) trigger\(plan.triggers == 1 ? "" : "s")") }
        if plan.linkRules > 0 { parts.append("\(plan.linkRules) link rule\(plan.linkRules == 1 ? "" : "s")") }
        return "Adds " + ListFormatter.localizedString(byJoining: parts)
            + " to kukka's config file, with \(n == 1 ? "its" : "their") colours as colour schemes. "
            + "Existing kukka profiles stay as they are; iTerm2's settings are only read."
    }

    private func notice(_ text: String, symbol: String, color: Color) -> some View {
        Label { Text(text).textSelection(.enabled) } icon: { Image(systemName: symbol).foregroundStyle(color) }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
