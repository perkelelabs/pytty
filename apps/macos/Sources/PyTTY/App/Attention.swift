import AppKit
import PyTTYCore
import PyTTYModel
import UserNotifications

/// OSC 9;4 progress of one pane.
struct PaneProgress: Equatable {
    var state: PyTTYProgressState
    /// 0...100, nil when the program gave none.
    var percent: Int?

    var isActive: Bool { state != PY_TTY_PROGRESS_STATE_REMOVE }
}

/// Getting the user's attention for panes they are not looking at: desktop notifications
/// (OSC 9 / 777, bell), the Dock badge and bounce, and OSC 9;4 progress in the Dock tile.
/// Nothing is shown for the pane that the core says is in view. A pane's notification goes
/// from Notification Center when the core withdraws it (ADR 0002).
final class Attention: NSObject, UNUserNotificationCenterDelegate {
    /// Asks which pane is focused and focuses a pane when a notification is clicked.
    private unowned let windows: TerminalWindows
    private var authorized: Bool?
    private var unseen = 0
    private let dockProgress = DockProgressView()
    /// Identifiers of pane notifications that wait for the user's permission: one that the
    /// core withdraws meanwhile is not posted.
    private var waiting: Set<String> = []
    /// Smoke runs log notifications here instead of posting them (no permission prompt).
    var smokeLog: [String] = []
    /// The panes with progress in the Dock tile, which a smoke run logs when it changes.
    private var smokeProgress = 0

    init(windows: TerminalWindows) {
        self.windows = windows
        super.init()
        guard !FocusPolicy.isSmokeTest else { return }
        UNUserNotificationCenter.current().delegate = self
        NotificationCenter.default.addObserver(
            self, selector: #selector(appDidBecomeActive), name: NSApplication.didBecomeActiveNotification, object: nil)
    }

    private var core: Core { windows.core }

    /// OSC 9 / 777 from a program (`notifications.desktop`, `only_when_unfocused`).
    func notify(pane: PaneID, title: String?, body: String) {
        guard core.configBool("notifications.desktop") != false else { return }
        if core.configBool("notifications.only_when_unfocused") != false, core.paneInView(pane) { return }
        let tabTitle = windows.title(of: pane)
        post(pane: pane, title: title.flatMap { $0.isEmpty ? nil : $0 } ?? tabTitle, body: body)
    }

    /// `pytty notify` from a script: a notification unless `notifications.desktop` is off.
    func notifyFromScript(title: String?, body: String) {
        guard core.configBool("notifications.desktop") != false else { return }
        post(pane: nil, title: title.flatMap { $0.isEmpty ? nil : $0 } ?? "pytty", body: body)
    }

    /// `notifications.bell`: the sound for `sound` and `both` (the core's frames flash the
    /// pane for `visual` and `both`); a bell in a background app bounces the Dock icon with
    /// `bell_attention`.
    func bell(pane: PaneID) {
        let style = core.configString("notifications.bell") ?? "sound"
        if style == "sound" || style == "both" { NSSound.beep() }
        if !NSApp.isActive, core.configBool("notifications.bell_attention") != false, !FocusPolicy.isSmokeTest {
            NSApp.requestUserAttention(.informationalRequest)
        }
        if FocusPolicy.isSmokeTest { smokeLog.append("\(pane): bell (\(style))") }
    }

    private func post(pane: PaneID?, title: String, body: String) {
        // A pane's notification has the core's id, so that the core can withdraw it. A
        // script's notification is about no pane and stays.
        let identifier: String
        if let pane {
            guard let id = core.registerNotification(pane) else { return }
            identifier = Self.identifier(id)
        } else {
            identifier = UUID().uuidString
        }
        if FocusPolicy.isSmokeTest {
            smokeLog.append("\(pane.map(\.description) ?? "script"): \(title): \(body)")
            return
        }
        if !NSApp.isActive {
            unseen += 1
            NSApp.dockTile.badgeLabel = "\(unseen)"
            NSApp.requestUserAttention(.informationalRequest)
        }
        if pane != nil { waiting.insert(identifier) }
        withAuthorization { [weak self] in
            guard let self else { return }
            if pane != nil, self.waiting.remove(identifier) == nil { return }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = .default
            if let pane {
                content.threadIdentifier = "pane-\(pane.raw)"
                content.userInfo = ["pane": NSNumber(value: pane.raw)]
            }
            let request = UNNotificationRequest(identifier: identifier, content: content, trigger: nil)
            UNUserNotificationCenter.current().add(request)
        }
    }

    /// The core withdraws a pane's notification: the pane came into view or closed, or the
    /// app ends. An identifier that the user cleared already is harmless.
    func withdraw(_ id: UInt64) {
        withdraw([id])
    }

    /// Removes the notifications of these ids. With `wait` it returns after the removal is
    /// done: macOS removes through another process, and a process that ends first may leave
    /// them in Notification Center.
    func withdraw(_ ids: [UInt64], wait: Bool = false) {
        let identifiers = ids.map(Self.identifier)
        if FocusPolicy.isSmokeTest {
            for identifier in identifiers {
                smokeLog.append("withdraw \(identifier)")
                NSLog("pytty smoke: withdraw \(identifier)")
            }
            return
        }
        guard !identifiers.isEmpty else { return }
        waiting.subtract(identifiers)
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: identifiers)
        center.removePendingNotificationRequests(withIdentifiers: identifiers)
        guard wait else { return }
        // The requests to the notification service are handled in order: when this answer
        // comes, the removals before it are done. Its handler runs off the main thread.
        let done = DispatchSemaphore(value: 0)
        center.getDeliveredNotifications { _ in done.signal() }
        _ = done.wait(timeout: .now() + 2)
    }

    private static func identifier(_ id: UInt64) -> String { "pane-notification-\(id)" }

    /// Asks for permission the first time something is posted, not at launch.
    private func withAuthorization(_ post: @escaping @MainActor () -> Void) {
        if let authorized {
            if authorized { post() }
            return
        }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) { [weak self] granted, _ in
            DispatchQueue.main.async {
                self?.authorized = granted
                if granted { post() }
            }
        }
    }

    @objc private func appDidBecomeActive() {
        unseen = 0
        NSApp.dockTile.badgeLabel = nil
    }

    // MARK: UNUserNotificationCenterDelegate

    /// While the app is active, still show banners for panes the user is not looking at.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification)
        async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }

    /// Clicking a notification brings its pane to the front.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard let raw = (response.notification.request.content.userInfo["pane"] as? NSNumber)?.uint64Value else { return }
        await MainActor.run { self.windows.reveal(PaneID(raw)) }
    }

    // MARK: Progress

    /// Shows the panes' progress in the Dock tile: the average of determinate ones, red when
    /// any reports an error, indeterminate otherwise.
    func showProgress(_ all: [PaneProgress]) {
        let active = all.filter(\.isActive)
        guard !FocusPolicy.isSmokeTest else {
            if active.count != smokeProgress { smokeLog.append("dock progress \(active.count)") }
            smokeProgress = active.count
            return
        }
        let tile = NSApp.dockTile
        if active.isEmpty {
            tile.contentView = nil
        } else {
            let values = active.compactMap(\.percent)
            dockProgress.fraction = values.isEmpty ? nil : Double(values.reduce(0, +)) / Double(values.count) / 100
            dockProgress.isError = active.contains { $0.state == PY_TTY_PROGRESS_STATE_ERROR }
            tile.contentView = dockProgress
        }
        tile.display()
    }
}

/// The app icon with a progress bar along its bottom, for the Dock tile.
private final class DockProgressView: NSView {
    var fraction: Double?
    var isError = false

    override func draw(_ dirtyRect: NSRect) {
        NSApp.applicationIconImage?.draw(in: bounds)
        let bar = NSRect(x: bounds.width * 0.1, y: bounds.height * 0.08, width: bounds.width * 0.8, height: bounds.height * 0.1)
        NSColor.black.withAlphaComponent(0.55).setFill()
        NSBezierPath(roundedRect: bar, xRadius: bar.height / 2, yRadius: bar.height / 2).fill()
        let inner = bar.insetBy(dx: 2, dy: 2)
        let width = inner.width * (fraction ?? 1)
        (isError ? NSColor.systemRed : fraction == nil ? NSColor.systemGray : NSColor.controlAccentColor).setFill()
        NSBezierPath(roundedRect: NSRect(x: inner.minX, y: inner.minY, width: width, height: inner.height),
                     xRadius: inner.height / 2, yRadius: inner.height / 2).fill()
    }
}
