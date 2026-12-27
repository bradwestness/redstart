import Foundation
import RedstartCore

enum ActiveUtilitySheet: String, Identifiable, Sendable {
    case attention
    case agentHub
    case usageAndQuota
    case fleetHealth
    case workspaceInspector
    case privateShell
    case virtualBrowser

    var id: String { rawValue }
}

enum FleetScopeChoice: String, CaseIterable, Identifiable, Sendable {
    case local
    case all

    var id: String { rawValue }

    var label: String {
        switch self {
        case .local: "This host"
        case .all: "All hosts"
        }
    }

    var wireValue: String {
        switch self {
        case .local: "local"
        case .all: "all"
        }
    }
}

enum AgentHubFilterChoice: String, CaseIterable, Identifiable, Sendable {
    case active
    case all

    var id: String { rawValue }

    var label: String {
        switch self {
        case .active: "Active"
        case .all: "All"
        }
    }
}

/// Fleet-aware topbar badge counts derived from Attention Inbox and Agent Hub snapshots.
struct FleetBadgeSummary: Equatable, Sendable {
    var localAttentionCount: Int = 0
    var fleetAttentionCount: Int = 0
    var blockingAttentionCount: Int = 0
    var agentHubActiveCount: Int = 0

    var totalAttentionBadge: Int {
        max(localAttentionCount, fleetAttentionCount)
    }

    var hasRemoteOnlyAttention: Bool {
        localAttentionCount == 0 && fleetAttentionCount > 0
    }

    static func isBlockingItem(_ item: CoreAttentionItem) -> Bool {
        switch item.kind {
        case "permission", "elicitation", "interrupted_run", "waiting_human":
            return true
        case "parked_wait":
            if let wait = item.parkedWait {
                return wait.waitKind == "human"
            }
            return item.priority <= 2
        default:
            return false
        }
    }

    static func compute(
        localInbox: CoreAttentionInbox?,
        fleetInbox: CoreFleetInboxResult?,
        hub: CoreAgentHubSnapshot?
    ) -> FleetBadgeSummary {
        let localCount = Int(localInbox?.counts.total ?? 0)
        let fleetCount = fleetInbox?.items.count ?? localCount
        let blocking: Int
        if let fleetItems = fleetInbox?.items {
            blocking = fleetItems.filter { isBlockingItem($0.item) }.count
        } else if let local = localInbox {
            blocking = Int(
                local.counts.permissions
                    + local.counts.elicitations
                    + local.counts.waitingHuman
                    + local.counts.interruptedRuns
            )
        } else {
            blocking = 0
        }
        let activeHub = Int((hub?.counts.active ?? 0) + (hub?.counts.waitingChildren ?? 0))
        return FleetBadgeSummary(
            localAttentionCount: localCount,
            fleetAttentionCount: fleetCount,
            blockingAttentionCount: blocking,
            agentHubActiveCount: activeHub
        )
    }
}

/// Pure formatting helpers for Account Quota buckets and reset countdowns.
enum QuotaFormatters {
    static func remainingPercent(bucket: CoreAgentQuotaBucket) -> Int? {
        let frac: Double?
        if let rem = bucket.remainingFraction, rem.isFinite {
            frac = min(max(rem, 0.0), 1.0)
        } else if let used = bucket.usedFraction, used.isFinite {
            frac = min(max(1.0 - used, 0.0), 1.0)
        } else {
            frac = nil
        }
        return frac.map { Int(($0 * 100.0).rounded()) }
    }

    static func formatResetCountdown(_ raw: String, now: Date = Date()) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        let target: Date?
        if let epoch = Double(trimmed), epoch > 1_000_000_000 {
            target = Date(timeIntervalSince1970: epoch)
        } else {
            let isoFrac = ISO8601DateFormatter()
            isoFrac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            let isoPlain = ISO8601DateFormatter()
            isoPlain.formatOptions = [.withInternetDateTime]
            target = isoFrac.date(from: trimmed) ?? isoPlain.date(from: trimmed)
        }

        guard let target, target.timeIntervalSince1970 > 86_400 else { return nil }
        let delta = Int(target.timeIntervalSince(now))
        if delta <= 0 { return "soon" }
        if delta < 60 { return "in <1m" }
        let days = delta / 86_400
        let hours = (delta % 86_400) / 3_600
        let mins = (delta % 3_600) / 60
        if days > 0 {
            return hours > 0 ? "in \(days)d \(hours)h" : "in \(days)d"
        }
        if hours > 0 {
            return mins > 0 ? "in \(hours)h \(mins)m" : "in \(hours)h"
        }
        return "in \(mins)m"
    }
}

/// Pure formatting helpers for Fleet Health telemetry and Agent Hub labels.
enum FleetHealthFormatters {
    static func formatMemoryGiB(usedMb: Int64?, totalMb: Int64?) -> String? {
        guard let total = totalMb, total > 0 else { return nil }
        let totalGiB = Double(total) / 1024.0
        if let used = usedMb, used >= 0 {
            let usedGiB = Double(used) / 1024.0
            return String(format: "%.1f / %.1f GiB", usedGiB, totalGiB)
        }
        return String(format: "%.1f GiB", totalGiB)
    }

    static func formatLatency(_ latencyMs: Int64?) -> String? {
        guard let ms = latencyMs, ms >= 0 else { return nil }
        return ms == 0 ? "local" : "\(ms) ms"
    }

    static func outdatedUpdatableHosts(in hosts: [CoreFleetHostHealth]) -> [CoreFleetHostHealth] {
        hosts.filter { $0.online && $0.updateAvailable && $0.canSelfUpdate }
    }

    static func isNodeLocal(
        _ node: CoreAgentHubNode,
        selfHostId: String?,
        activeHostId: String? = nil,
        selfWsUrl: String? = nil
    ) -> Bool {
        AgentHubSelfHostIdentity(
            activeHostId: activeHostId,
            activeServerHostId: selfHostId,
            activeWsUrl: selfWsUrl
        ).isSelfNode(node)
    }

    /// Parses the return value of `coreSteerAgentHubSession` (`"steered"` / `"queued"` on 2xx
    /// success, `nil` on failure) into an optional error banner string (`nil` on success).
    static func steerErrorMessage(forDeliveryMode mode: String?) -> String? {
        let trimmed = mode?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? "Unable to send steering guidance." : nil
    }

    static func friendlyHubStatus(_ status: String) -> String {
        switch status.lowercased() {
        case "active_turn", "running": "Working"
        case "waiting_children": "Waiting on sub-tasks"
        case "waiting_human": "Waiting for input"
        case "interrupted": "Interrupted"
        case "completed": "Done"
        case "failed": "Failed"
        case "cancelled": "Cancelled"
        case "idle": "Idle"
        default: status.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
}

/// Identifies the currently active Redstart host across saved profile ID, server-reported
/// `host_id`, and canonical WebSocket URL so Agent Hub nodes are classified accurately even
/// before `serverHandshake?.hostId` arrives.
struct AgentHubSelfHostIdentity: Equatable, Sendable {
    let activeHostId: String?
    let activeServerHostId: String?
    let activeWsUrl: String?

    func isSelfNode(nodeHostId: String?, nodeHostWsUrl: String? = nil) -> Bool {
        let trimmedHost = nodeHostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if trimmedHost.isEmpty
            || trimmedHost.caseInsensitiveCompare("self") == .orderedSame
            || trimmedHost.caseInsensitiveCompare("local") == .orderedSame
        {
            return true
        }
        if let localId = activeHostId?.trimmingCharacters(in: .whitespacesAndNewlines),
           !localId.isEmpty,
           trimmedHost == localId
        {
            return true
        }
        if let serverId = activeServerHostId?.trimmingCharacters(in: .whitespacesAndNewlines),
           !serverId.isEmpty,
           trimmedHost == serverId
        {
            return true
        }
        if let activeWs = activeWsUrl?.trimmingCharacters(in: .whitespacesAndNewlines),
           let nodeWs = nodeHostWsUrl?.trimmingCharacters(in: .whitespacesAndNewlines),
           !activeWs.isEmpty,
           !nodeWs.isEmpty
        {
            let activeKey = HostUrlResolver.canonicalHostKey(activeWs)
            let nodeKey = HostUrlResolver.canonicalHostKey(nodeWs)
            return !activeKey.isEmpty && activeKey == nodeKey
        }
        return false
    }

    func isSelfNode(_ node: CoreAgentHubNode) -> Bool {
        isSelfNode(nodeHostId: node.hostId, nodeHostWsUrl: node.hostWsUrl)
    }

    func remoteHostId(for node: CoreAgentHubNode) -> String? {
        guard !isSelfNode(node) else { return nil }
        let trimmed = node.hostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }
}

enum FleetRemoteJumpResolution: Equatable, Sendable {
    case connectSavedHost(SavedHostProfile)
    case rejected(String)
}

/// Resolves cross-host jumps strictly against already-saved host profiles over safe transport
/// (`wss://` or loopback `ws://`) without mutating saved profile metadata or auto-connecting to
/// unconfirmed hosts.
enum FleetHostJumpResolver {
    static let saveHostRequiredMessage = "Save this host in Hosts to jump directly."
    static let insecureRemoteUrlMessage =
        "Refusing to jump to an unencrypted remote host URL. Save this host over wss:// in Hosts first."
    static let invalidRemoteUrlMessage = "Unable to jump: invalid remote host URL."

    static func resolveRemoteTarget(
        savedHosts: [SavedHostProfile],
        activeHostId: String?,
        hostId: String?,
        hostWsUrl: String?
    ) -> FleetRemoteJumpResolution {
        let trimmedWs = hostWsUrl?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedHostId = hostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        if !trimmedWs.isEmpty {
            guard let normalized = HostUrlResolver.validatedWebSocketUrl(trimmedWs) else {
                return .rejected(invalidRemoteUrlMessage)
            }
            guard HostUrlResolver.isSafeTokenTransport(normalized) else {
                return .rejected(insecureRemoteUrlMessage)
            }
            let targetKey = HostUrlResolver.canonicalHostKey(normalized)
            if !targetKey.isEmpty,
               let matched = savedHosts.first(where: {
                   HostUrlResolver.canonicalHostKey($0.baseUrl) == targetKey
               })
            {
                return .connectSavedHost(matched)
            }
            return .rejected(saveHostRequiredMessage)
        }

        if !trimmedHostId.isEmpty {
            let candidates = savedHosts.filter { host in
                host.id != activeHostId
                    && (host.id == trimmedHostId || host.serverHostId == trimmedHostId)
            }
            if candidates.count == 1, let matched = candidates.first {
                guard HostUrlResolver.isSafeTokenTransport(matched.baseUrl) else {
                    return .rejected(insecureRemoteUrlMessage)
                }
                return .connectSavedHost(matched)
            }
        }

        return .rejected(saveHostRequiredMessage)
    }
}

/// Sequence-fenced reload state for `AgentHubSheet`, retaining prior snapshots on reload failure
/// and preventing stale fetches from overwriting newer filter/scope results.
struct AgentHubReloadState: Equatable {
    static let loadErrorMessage = "Unable to load Agent Hub snapshot."

    var snapshot: CoreAgentHubSnapshot?
    var knownHostCount: UInt32 = 1
    var isLoading: Bool = true
    var loadFailed: Bool = false
    var loadSeq: UInt64 = 0
    var navEpoch: UInt64 = 0

    mutating func beginLoad() -> UInt64 {
        loadSeq &+= 1
        isLoading = true
        return loadSeq
    }

    mutating func invalidatePending() {
        loadSeq &+= 1
        navEpoch &+= 1
    }

    mutating func abortLoadIfCurrent(seq: UInt64) {
        guard seq == loadSeq else { return }
        isLoading = false
    }

    mutating func bumpNavEpoch() -> UInt64 {
        navEpoch &+= 1
        return navEpoch
    }

    @discardableResult
    mutating func applyLoadResult(
        seq: UInt64,
        fetched: CoreAgentHubSnapshot?,
        actionError: inout String?
    ) -> Bool {
        guard seq == loadSeq else { return false }
        if let fetched {
            snapshot = fetched
            knownHostCount = max(knownHostCount, fetched.hostCount)
            loadFailed = false
            if actionError == Self.loadErrorMessage {
                actionError = nil
            }
        } else {
            loadFailed = true
            actionError = Self.loadErrorMessage
        }
        isLoading = false
        return true
    }
}

/// Sequence-fenced reload state for `AttentionInboxSheet`, retaining prior inbox items on
/// refresh failure and preventing stale scope fetches from clearing `isLoading` prematurely.
struct AttentionInboxReloadState: Equatable {
    static let loadErrorMessage = "Unable to load Needs Attention inbox."

    var localInbox: CoreAttentionInbox?
    var fleetInbox: CoreFleetInboxResult?
    var isLoading: Bool = true
    var loadFailed: Bool = false
    var loadSeq: UInt64 = 0

    mutating func beginLoad() -> UInt64 {
        loadSeq &+= 1
        isLoading = true
        return loadSeq
    }

    mutating func invalidatePending() {
        loadSeq &+= 1
    }

    mutating func abortLoadIfCurrent(seq: UInt64) {
        guard seq == loadSeq else { return }
        isLoading = false
    }

    @discardableResult
    mutating func applyLocalResult(
        seq: UInt64,
        fetched: CoreAttentionInbox?,
        actionError: inout String?
    ) -> Bool {
        guard seq == loadSeq else { return false }
        if let fetched {
            localInbox = fetched
            loadFailed = false
            if actionError == Self.loadErrorMessage {
                actionError = nil
            }
        } else {
            loadFailed = true
            actionError = Self.loadErrorMessage
        }
        isLoading = false
        return true
    }

    @discardableResult
    mutating func applyFleetResult(
        seq: UInt64,
        fetched: CoreFleetInboxResult?,
        actionError: inout String?
    ) -> Bool {
        guard seq == loadSeq else { return false }
        if let fetched {
            fleetInbox = fetched
            loadFailed = false
            if actionError == Self.loadErrorMessage {
                actionError = nil
            }
        } else {
            loadFailed = true
            actionError = Self.loadErrorMessage
        }
        isLoading = false
        return true
    }
}

/// Sequence-fenced loading state for single-snapshot sheets (`UsageAndQuotaSheet`, `FleetHealthSheet`)
/// so cancelled or epoch-mismatched loads reset `isLoading` without clobbering newer loads.
struct SheetLoadFence: Equatable, Sendable {
    var isLoading: Bool = true
    var loadSeq: UInt64 = 0

    mutating func beginLoad() -> UInt64 {
        loadSeq &+= 1
        isLoading = true
        return loadSeq
    }

    mutating func invalidatePending() {
        loadSeq &+= 1
    }

    @discardableResult
    mutating func finishIfCurrent(seq: UInt64) -> Bool {
        guard seq == loadSeq else { return false }
        isLoading = false
        return true
    }

    mutating func abortIfCurrent(seq: UInt64) {
        guard seq == loadSeq else { return }
        isLoading = false
    }
}

enum AttentionActionRoute: Equatable, Sendable {
    case local
    case remote(hostId: String)
    case invalid(String)
}

/// Validates local vs. remote routing for Attention Inbox actions so non-self actions with a
/// missing or blank `hostId` never silently fall back to the local host endpoints.
enum AttentionActionRouter {
    static let missingRemoteHostIdMessage = "Missing remote host ID."

    static func resolve(hostId: String?, isSelf: Bool) -> AttentionActionRoute {
        if isSelf {
            return .local
        }
        let trimmed = hostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmed.isEmpty else {
            return .invalid(missingRemoteHostIdMessage)
        }
        return .remote(hostId: trimmed)
    }
}
