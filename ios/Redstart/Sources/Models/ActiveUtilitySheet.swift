import Foundation

/// Top-level utility sheets presented from `RootNavigationView`.
enum ActiveUtilitySheet: String, Identifiable, Sendable {
    case attention
    case agentHub
    case usageAndQuota
    case fleetHealth
    case fleetPowerTools
    case workspaceInspector
    case privateShell
    case virtualBrowser
    case dynamicPanels
    case schedules
    case mcpHub
    case sessionHandoff
    case preferences

    var id: String { rawValue }
}
