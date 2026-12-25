import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// What a paste, a photo or a file gives to a terminal: text, or files for its machine.
enum Pasted: Sendable {
    case text(String)
    case file(name: String, data: Data)

    /// Programs such as Claude Code read images of these types.
    private nonisolated static let images: [UTType] = [.png, .jpeg, .gif, .webP]

    /// Text goes before an image of the same item, and an image before its link.
    static func load(_ provider: NSItemProvider) async throws -> Pasted {
        if provider.canLoadObject(ofClass: NSString.self), !provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
            return .text(try await string(provider))
        }
        let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
        if let type = images.first(where: types.contains) {
            return .file(name: name(provider, type), data: try await data(provider, type))
        }
        if types.contains(where: { $0.conforms(to: .image) }) {
            let image = try await data(provider, .image)
            guard let jpeg = UIImage(data: image)?.jpegData(compressionQuality: 0.9) else { throw CocoaError(.fileReadCorruptFile) }
            return .file(name: name(provider, .jpeg), data: jpeg)
        }
        if types.contains(.url), let url = URL(dataRepresentation: try await data(provider, .url), relativeTo: nil) {
            return .text(url.absoluteString)
        }
        guard let type = types.first(where: { $0.conforms(to: .data) && $0 != .fileURL }) else { throw CocoaError(.fileReadUnknown) }
        return .file(name: name(provider, type), data: try await data(provider, type))
    }

    static func load(_ url: URL) async throws -> Pasted {
        try await Task.detached {
            let isScoped = url.startAccessingSecurityScopedResource()
            defer { if isScoped { url.stopAccessingSecurityScopedResource() } }
            return .file(name: url.lastPathComponent, data: try Data(contentsOf: url))
        }.value
    }

    private static func name(_ provider: NSItemProvider, _ type: UTType) -> String {
        let name = (provider.suggestedName ?? "image").replacingOccurrences(of: "/", with: "_")
        let end = type.preferredFilenameExtension ?? "bin"
        let base = (name as NSString).deletingPathExtension
        return "\(base.isEmpty ? "file" : base).\(end)"
    }

    private static func string(_ provider: NSItemProvider) async throws -> String {
        try await withCheckedThrowingContinuation { done in
            _ = provider.loadObject(ofClass: NSString.self) { @Sendable text, error in
                if let text = text as? String { done.resume(returning: text) } else { done.resume(throwing: error ?? CocoaError(.fileReadUnknown)) }
            }
        }
    }

    private static func data(_ provider: NSItemProvider, _ type: UTType) async throws -> Data {
        try await withCheckedThrowingContinuation { done in
            _ = provider.loadDataRepresentation(for: type) { @Sendable data, error in
                if let data { done.resume(returning: data) } else { done.resume(throwing: error ?? CocoaError(.fileReadUnknown)) }
            }
        }
    }
}

/// Asks for photos or files for the terminal on the screen, and shows what goes to its machine.
struct Attachments: ViewModifier {
    @Bindable var model: AppModel
    @State private var photos: [PhotosPickerItem] = []

    func body(content: Content) -> some View {
        content
            .photosPicker(isPresented: $model.picksPhotos, selection: $photos, matching: .images, preferredItemEncoding: .compatible)
            .fileImporter(isPresented: $model.picksFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
                switch result {
                case .success(let urls): model.attach { for url in urls { $0(try await Pasted.load(url)) } }
                case .failure(let error): model.problem = error.localizedDescription
                }
            }
            .onChange(of: photos) { _, items in
                guard !items.isEmpty else { return }
                photos = []
                model.attach { send in
                    for item in items {
                        guard let data = try await item.loadTransferable(type: Data.self) else { throw CocoaError(.fileReadUnknown) }
                        let type = item.supportedContentTypes.first?.preferredFilenameExtension ?? "jpeg"
                        send(.file(name: "photo.\(type)", data: data))
                    }
                }
            }
            .overlay(alignment: .top) {
                if model.sending > 0 {
                    Label("Sending…", systemImage: "arrow.up.circle")
                        .font(.footnote.weight(.medium))
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(.regularMaterial, in: .capsule)
                        .padding(.top, 52)
                }
            }
    }
}
