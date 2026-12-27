#if DEBUG
import Foundation
import SwiftUI

/// Strictly Debug-only, loopback-only launch configuration used by
/// `.agents/skills/capture-screenshots/scripts/capture-ios.sh` to capture deterministic,
/// privacy-safe iOS/iPadOS showcase screenshots without touching real user hosts or Keychain.
struct DebugDemoLaunchConfig: Sendable {
    let wsUrl: String
    let hostName: String
    let cwd: String
    let agentId: String?
    let preferredSessionId: String?
    let sheet: ActiveUtilitySheet?
    let workspaceTab: WorkspaceInspectorTab?
    let handsFreePhase: HandsFreePhase?
    let ptyCommand: String?
    let column: String?
    let theme: ThemePreference?

    static func fromEnvironment(_ env: [String: String] = ProcessInfo.processInfo.environment) -> DebugDemoLaunchConfig? {
        guard let rawUrl = env["REDSTART_DEMO_URL"]?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawUrl.isEmpty,
              let components = URLComponents(string: rawUrl),
              let host = components.host?.lowercased(),
              host == "127.0.0.1" || host == "localhost" || host == "::1"
        else {
            return nil
        }

        let name = env["REDSTART_DEMO_NAME"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let cwd = env["REDSTART_DEMO_CWD"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let agentId = env["REDSTART_DEMO_AGENT"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let session = env["REDSTART_DEMO_SESSION"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let sheet = env["REDSTART_DEMO_SHEET"].flatMap { ActiveUtilitySheet(rawValue: $0) }
        let wsTab = env["REDSTART_DEMO_WORKSPACE_TAB"].flatMap { WorkspaceInspectorTab(rawValue: $0) }
        let handsFreePhase = env["REDSTART_DEMO_HANDS_FREE"].flatMap { HandsFreePhase(rawValue: $0) }
        let ptyCommand = env["REDSTART_DEMO_PTY_CMD"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let column = env["REDSTART_DEMO_COLUMN"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let theme = env["REDSTART_DEMO_THEME"].flatMap { ThemePreference(rawValue: $0.lowercased()) }

        return DebugDemoLaunchConfig(
            wsUrl: rawUrl,
            hostName: (name?.isEmpty == false) ? name! : "devbox",
            cwd: (cwd?.isEmpty == false) ? cwd! : ".",
            agentId: (agentId?.isEmpty == false) ? agentId : nil,
            preferredSessionId: (session?.isEmpty == false) ? session : nil,
            sheet: sheet,
            workspaceTab: wsTab,
            handsFreePhase: handsFreePhase,
            ptyCommand: (ptyCommand?.isEmpty == false) ? ptyCommand : nil,
            column: column,
            theme: theme
        )
    }

    @MainActor
    func makeDemoStore() -> RedstartAppStore {
        let suiteName = "cc.westness.redstart.debugdemo.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName) ?? .standard
        let store = RedstartAppStore(
            profileStore: HostProfileStore(defaults: defaults, tokens: InMemoryDemoTokenStore()),
            notificationManager: .shared
        )
        if let theme {
            store.themePreference = theme
        }
        _ = store.saveHost(
            id: "demo-devbox",
            name: hostName,
            rawUrl: wsUrl,
            token: "",
            keepExistingTokenIfEmpty: false,
            defaultCwd: cwd,
            connectImmediately: false
        )
        if let host = store.savedHosts.first {
            store.connect(to: host, agentId: agentId, preferredSessionId: preferredSessionId)
        }
        return store
    }
}

private final class InMemoryDemoTokenStore: TokenStoring, @unchecked Sendable {
    func token(forHostId hostId: String) -> String? { nil }
    func saveToken(_ token: String?, forHostId hostId: String) {}
    func deleteToken(forHostId hostId: String) {}
}
#endif
