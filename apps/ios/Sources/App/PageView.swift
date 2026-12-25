import SwiftUI
import WebKit

/// A page of a server on another machine: the app has its port on the loopback of the phone.
struct Page: Identifiable {
    let id = UUID()
    let url: URL
    let machine: String
    /// The link in the terminal, which works on the machine itself.
    let link: URL
}

/// In the app and not in Safari: iOS stops the app behind Safari, and the port with it.
struct PageView: View {
    let page: Page
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var web = WebPage()
    @State private var trust = LoopbackTrust()

    var body: some View {
        NavigationStack {
            WebView(web)
                .ignoresSafeArea(edges: .bottom)
                .overlay { if let problem { ContentUnavailableView("The Page Does Not Open", systemImage: "network.slash", description: Text(problem)) } }
                .overlay(alignment: .top) { if web.isLoading { ProgressView(value: web.estimatedProgress).progressViewStyle(.linear) } }
                .navigationTitle(web.title.isEmpty ? page.link.absoluteString : web.title)
                .navigationSubtitle(page.machine)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Done", systemImage: "xmark") { dismiss() } }
                    ToolbarItemGroup(placement: .bottomBar) {
                        Button("Back", systemImage: "chevron.left") { web.backForwardList.backList.last.map { _ = web.load($0) } }
                            .disabled(web.backForwardList.backList.isEmpty)
                        Button("Reload", systemImage: "arrow.clockwise") { load(web.url ?? page.url) }
                        Spacer()
                        ShareLink(item: page.link)
                        Button("Open in Safari", systemImage: "safari") { openURL(web.url ?? page.url) }
                    }
                }
        }
        .onAppear {
            web = WebPage(configuration: .init(), navigationDecider: trust)
            web.isInspectable = true
            load(page.url)
        }
    }

    @State private var problem: String?

    private func load(_ url: URL) {
        problem = nil
        Task {
            do {
                for try await _ in web.load(URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData)) {}
            } catch {
                problem = "Nothing answers at \(page.link.absoluteString) on \(page.machine)."
            }
        }
    }
}

/// A server for development has a certificate of its own. The way to it is through the tailnet.
private final class LoopbackTrust: WebPage.NavigationDeciding {
    func decideAuthenticationChallengeDisposition(for challenge: URLAuthenticationChallenge) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust, Page.isLoopback(challenge.protectionSpace.host),
              let trust = challenge.protectionSpace.serverTrust else { return (.performDefaultHandling, nil) }
        return (.useCredential, URLCredential(trust: trust))
    }
}

extension Page {
    static func isLoopback(_ host: String) -> Bool {
        ["localhost", "127.0.0.1", "0.0.0.0", "::1", "[::1]"].contains(host.lowercased()) || host.lowercased().hasSuffix(".localhost")
    }

    /// `link` with the port here. The name stays when it can: some servers look at it.
    static func local(_ link: URL, port: Int) -> URL? {
        var parts = URLComponents(url: link, resolvingAgainstBaseURL: false)
        if ["0.0.0.0", "::1", "[::1]"].contains(parts?.host ?? "") { parts?.host = "127.0.0.1" }
        parts?.port = port
        return parts?.url
    }
}
