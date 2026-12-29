import Foundation
import RedstartCore

/// Unified row displayed in the iOS Hosts sheet, merging live `CoreFleetHostHealth` telemetry
/// with locally persisted `SavedHostProfile` entries (including non-mesh hosts and offline bookmarks).
struct UnifiedHostEntry: Identifiable, Equatable {
    let id: String
    let name: String
    let displayUrl: String
    let isActive: Bool
    let health: CoreFleetHostHealth?
    let savedProfile: SavedHostProfile?

    var isOnline: Bool {
        health?.online ?? false
    }

    var canSwitch: Bool {
        !isActive
    }

    var canEdit: Bool {
        savedProfile != nil
    }

    var canForget: Bool {
        savedProfile != nil
    }
}

enum UnifiedHostListBuilder {
    static func findSavedProfile(
        in savedHosts: [SavedHostProfile],
        matching health: CoreFleetHostHealth
    ) -> SavedHostProfile? {
        let wsKey = health.wsUrl.isEmpty ? "" : HostUrlResolver.canonicalHostKey(health.wsUrl)
        let webKey = health.webUrl.isEmpty ? "" : HostUrlResolver.canonicalHostKey(health.webUrl)
        return savedHosts.first { saved in
            if saved.id == health.hostId { return true }
            if let serverId = saved.serverHostId, !serverId.isEmpty, serverId == health.hostId {
                return true
            }
            let savedKey = HostUrlResolver.canonicalHostKey(saved.baseUrl)
            if !savedKey.isEmpty && (savedKey == wsKey || savedKey == webKey) {
                return true
            }
            return false
        }
    }

    static func merge(
        healthHosts: [CoreFleetHostHealth],
        savedHosts: [SavedHostProfile],
        activeHostId: String?
    ) -> [UnifiedHostEntry] {
        var matchedSavedIds = Set<String>()
        var entries: [UnifiedHostEntry] = []

        for health in healthHosts {
            let saved = findSavedProfile(in: savedHosts, matching: health)
            if let saved {
                matchedSavedIds.insert(saved.id)
            }
            let isActive = health.isSelf || (saved != nil && saved?.id == activeHostId)
            let url = saved?.baseUrl ?? (health.wsUrl.isEmpty ? health.webUrl : health.wsUrl)
            entries.append(
                UnifiedHostEntry(
                    id: "health:\(health.peerId):\(health.hostId)",
                    name: health.hostName.isEmpty ? (saved?.name ?? "Host") : health.hostName,
                    displayUrl: url,
                    isActive: isActive,
                    health: health,
                    savedProfile: saved
                )
            )
        }

        for saved in savedHosts where !matchedSavedIds.contains(saved.id) {
            entries.append(
                UnifiedHostEntry(
                    id: "saved:\(saved.id)",
                    name: saved.name,
                    displayUrl: saved.baseUrl,
                    isActive: saved.id == activeHostId,
                    health: nil,
                    savedProfile: saved
                )
            )
        }

        return entries.sorted { lhs, rhs in
            if lhs.isActive != rhs.isActive { return lhs.isActive }
            if lhs.isOnline != rhs.isOnline { return lhs.isOnline }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
    }
}
