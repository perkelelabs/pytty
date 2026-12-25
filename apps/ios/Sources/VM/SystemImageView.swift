import SwiftUI
import UniformTypeIdentifiers

/// Gets the system for the Linux and replaces it: on the start screen when there is none, and in
/// the settings.
struct SystemImageView: View {
    @Bindable private var image = SystemImage.shared
    @State private var address = SystemImage.shared.source?.absoluteString ?? ""
    @State private var picksFile = false
    @State private var asksOldDebian = false

    var body: some View {
        Form {
            Section {
                if let installed = image.installed { LabeledContent("Installed", value: installed.version) }
                if let next = image.next { LabeledContent("At the Next Start", value: next.version) }
                if let progress = image.progress {
                    VStack(alignment: .leading, spacing: 8) {
                        if progress.isChecking || progress.total == 0 {
                            ProgressView().progressViewStyle(.linear)
                            Text(progress.isChecking ? "Checking" : "Connecting").foregroundStyle(.secondary)
                        } else {
                            ProgressView(value: Double(progress.done), total: Double(progress.total))
                            Text("\(progress.done.formatted(.byteCount(style: .file))) of \(progress.total.formatted(.byteCount(style: .file)))")
                                .monospacedDigit().foregroundStyle(.secondary)
                        }
                    }
                    Button("Stop", role: .cancel) { image.cancel() }
                } else {
                    TextField("Address", text: $address, prompt: Text(verbatim: "http://my-server/peti-arm64.json"))
                        .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .onSubmit(download)
                    Button(image.installed == nil ? "Download" : "Update", action: download).disabled(url == nil)
                    Button("Choose a File") { picksFile = true }
                }
                if let problem = image.problem { Text(problem).foregroundStyle(.red) }
                if image.isNewest { Text("This is the newest version.").foregroundStyle(.secondary) }
            } header: {
                Text("System")
            } footer: {
                Text("An Ubuntu made from your recipe, about 1 GB. Your home folder stays when you replace it. Installed packages and changes outside the home folder do not.")
            }
            if image.hasOldDebian, image.installed != nil {
                Section {
                    Button("Delete the Old System", role: .destructive) { asksOldDebian = true }
                } footer: {
                    Text("The Debian of an earlier version of PyTTY. Its home folder is already in use here.")
                }
            }
        }
        .fileImporter(isPresented: $picksFile, allowedContentTypes: [UTType(filenameExtension: "qcow2") ?? .data, .data]) { result in
            switch result {
            case .success(let url): image.importFile(url)
            case .failure(let error): image.problem = error.localizedDescription
            }
        }
        .confirmationDialog("Delete the old system?", isPresented: $asksOldDebian, titleVisibility: .visible) {
            Button("Delete", role: .destructive) { image.removeOldDebian() }
        } message: {
            Text("Files outside the home folder in it are lost.")
        }
    }

    private var url: URL? {
        guard let url = URL(string: address.trimmingCharacters(in: .whitespaces)), url.host() != nil,
              ["http", "https"].contains(url.scheme) else { return nil }
        return url
    }

    private func download() {
        if let url { image.download(url) }
    }
}
