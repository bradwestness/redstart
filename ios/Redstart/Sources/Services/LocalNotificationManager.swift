import Foundation
import Observation
import UserNotifications

/// Deep-link route delivered when the user taps a Redstart iOS notification.
enum NotificationRoute: Equatable, Sendable {
    case openSession(sessionId: String, agentId: String?, hostId: String? = nil)
    case openAttentionInbox
    case openVirtualBrowser
    case openPrivateShell

    static func parse(userInfo: [AnyHashable: Any]) -> NotificationRoute? {
        guard let kind = userInfo["redstart_route"] as? String else { return nil }
        switch kind {
        case "session":
            guard let sid = userInfo["session_id"] as? String, !sid.isEmpty else { return nil }
            let agentId = (userInfo["agent_id"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            let hostId = (userInfo["host_id"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            return .openSession(sessionId: sid, agentId: agentId, hostId: hostId)
        case "attention":
            return .openAttentionInbox
        case "virtual_browser":
            return .openVirtualBrowser
        case "private_shell":
            return .openPrivateShell
        default:
            return nil
        }
    }

    var userInfo: [String: String] {
        switch self {
        case .openSession(let sid, let agentId, let hostId):
            var dict = ["redstart_route": "session", "session_id": sid]
            if let agentId, !agentId.isEmpty {
                dict["agent_id"] = agentId
            }
            if let hostId, !hostId.isEmpty {
                dict["host_id"] = hostId
            }
            return dict
        case .openAttentionInbox:
            return ["redstart_route": "attention"]
        case .openVirtualBrowser:
            return ["redstart_route": "virtual_browser"]
        case .openPrivateShell:
            return ["redstart_route": "private_shell"]
        }
    }
}

/// Manages opt-in native iOS `UNUserNotificationCenter` permissions, local alert dispatch,
/// and notification tap routing back into `RedstartAppStore`.
@MainActor
@Observable
final class LocalNotificationManager: NSObject {
    static let shared = LocalNotificationManager()
    private static let enabledKey = "redstart.ios.notifications.enabled"

    var isEnabled: Bool {
        didSet {
            defaults.set(isEnabled, forKey: Self.enabledKey)
        }
    }
    var authorizationStatus: UNAuthorizationStatus = .notDetermined
    var lastError: String?

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var onRoute: ((NotificationRoute) -> Void)?
    @ObservationIgnored private var pendingRoute: NotificationRoute?
    @ObservationIgnored private var delegateInstalled = false

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        self.isEnabled = defaults.bool(forKey: Self.enabledKey)
        super.init()
    }

    func installDelegateIfNeeded() {
        guard !delegateInstalled else { return }
        delegateInstalled = true
        UNUserNotificationCenter.current().delegate = self
    }

    func install(onRoute: @escaping (NotificationRoute) -> Void) {
        self.onRoute = onRoute
        installDelegateIfNeeded()
        if let buffered = pendingRoute {
            pendingRoute = nil
            onRoute(buffered)
        }
        Task { await refreshAuthorizationStatus() }
    }

    func receiveRoute(_ route: NotificationRoute) {
        if let onRoute {
            onRoute(route)
        } else {
            pendingRoute = route
        }
    }

    func refreshAuthorizationStatus() async {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        authorizationStatus = settings.authorizationStatus
        if settings.authorizationStatus == .denied && isEnabled {
            isEnabled = false
        }
    }

    func setEnabled(_ wantEnabled: Bool) async {
        lastError = nil
        if !wantEnabled {
            isEnabled = false
            return
        }
        do {
            let granted = try await UNUserNotificationCenter.current().requestAuthorization(
                options: [.alert, .sound, .badge]
            )
            await refreshAuthorizationStatus()
            if granted {
                isEnabled = true
            } else {
                isEnabled = false
                lastError = "Notifications are disabled in iOS Settings."
            }
        } catch {
            isEnabled = false
            lastError = error.localizedDescription
        }
    }

    func postAlert(
        identifier: String,
        title: String,
        body: String,
        route: NotificationRoute
    ) {
        guard isEnabled else { return }
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty || !cleanBody.isEmpty else { return }

        let content = UNMutableNotificationContent()
        content.title = cleanTitle.isEmpty ? "Redstart" : cleanTitle
        content.body = cleanBody
        content.sound = .default
        content.userInfo = route.userInfo

        let request = UNNotificationRequest(
            identifier: identifier,
            content: content,
            trigger: nil
        )
        UNUserNotificationCenter.current().add(request) { _ in }
    }

    func clearDeliveredNotifications() {
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    }
}

extension LocalNotificationManager: UNUserNotificationCenterDelegate {
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .sound, .list]
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse
    ) async {
        let userInfo = response.notification.request.content.userInfo
        guard let route = NotificationRoute.parse(userInfo: userInfo) else { return }
        await MainActor.run { [weak self] in
            self?.receiveRoute(route)
        }
    }
}
