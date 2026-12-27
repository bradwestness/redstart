import Foundation
import RedstartCore
import XCTest
@testable import Redstart

private final class FleetTestsNoopTokenStore: TokenStoring, @unchecked Sendable {
    func token(forHostId hostId: String) -> String? { nil }
    func saveToken(_ token: String?, forHostId hostId: String) {}
    func deleteToken(forHostId hostId: String) {}
}

final class FleetStatusTests: XCTestCase {
    func testFleetBadgeSummaryDetectsRemoteOnlyAttentionAndBlockingCounts() {
        let remoteJson = """
        {
          "host_count": 2,
          "reachable_hosts": 2,
          "items": [
            {
              "host_id": "host-gpu",
              "host_name": "gpu-box",
              "host_web_url": "https://gpu-box.ts.net",
              "host_ws_url": "wss://gpu-box.ts.net/acp",
              "is_self": false,
              "item": {
                "id": "att-1",
                "kind": "permission",
                "priority": 100,
                "agent_id": "agy",
                "agent_label": "Antigravity",
                "session_id": "s-remote",
                "session_title": "GPU training",
                "summary": "Approve command",
                "created_at_ms": 1796600000000
              }
            }
          ]
        }
        """
        let fleetInbox = coreParseFleetInbox(rawJson: remoteJson)
        XCTAssertNotNil(fleetInbox)

        let localEmpty = CoreAttentionInbox(
            counts: CoreAttentionCounts(
                total: 0,
                permissions: 0,
                elicitations: 0,
                interruptedRuns: 0,
                parkedWaits: 0,
                waitingHuman: 0,
                unreadTurns: 0
            ),
            items: []
        )
        let hubJson = """
        {
          "generated_at_ms": 1796600000000,
          "palette": [],
          "counts": { "total": 3, "active": 2, "waiting_children": 1, "interrupted": 0, "forks": 0, "dag_runs": 1 },
          "nodes": [],
          "host_count": 2,
          "reachable_hosts": 2
        }
        """
        let hub = coreParseAgentHubJson(rawJson: hubJson)
        XCTAssertNotNil(hub)

        let summary = FleetBadgeSummary.compute(
            localInbox: localEmpty,
            fleetInbox: fleetInbox,
            hub: hub
        )
        XCTAssertEqual(summary.totalAttentionBadge, 1)
        XCTAssertEqual(summary.blockingAttentionCount, 1)
        XCTAssertTrue(summary.hasRemoteOnlyAttention)
        XCTAssertEqual(summary.agentHubActiveCount, 3)
    }

    func testQuotaFormattersClampFractionsAndFormatCountdowns() {
        let quotaJson = """
        {
          "fetched_at": 1796600000,
          "host_count": 2,
          "agents": [
            {
              "agent_id": "agy",
              "label": "Antigravity",
              "status": "ok",
              "source": "cli:agy",
              "host_id": "host-gpu",
              "host_name": "gpu-box",
              "groups": [
                {
                  "name": "Gemini Models",
                  "buckets": [
                    { "id": "overshoot", "label": "Weekly", "remaining_fraction": 1.0005 },
                    { "id": "used-only", "label": "5h", "used_fraction": 0.25 }
                  ]
                }
              ]
            }
          ]
        }
        """
        let parsed = coreParseAgentQuota(rawJson: quotaJson)
        XCTAssertNotNil(parsed)
        XCTAssertEqual(parsed?.hostCount, 2)
        XCTAssertEqual(parsed?.agents.first?.hostName, "gpu-box")
        let buckets = parsed?.agents.first?.groups.first?.buckets ?? []
        XCTAssertEqual(buckets.count, 2)
        XCTAssertEqual(QuotaFormatters.remainingPercent(bucket: buckets[0]), 100)
        XCTAssertEqual(QuotaFormatters.remainingPercent(bucket: buckets[1]), 75)

        let now = Date(timeIntervalSince1970: 1_796_600_000)
        XCTAssertEqual(
            QuotaFormatters.formatResetCountdown("\(1_796_600_000 + 3 * 3600 + 20 * 60)", now: now),
            "in 3h 20m"
        )
        XCTAssertEqual(
            QuotaFormatters.formatResetCountdown("\(1_796_600_000 + 2 * 86_400 + 5 * 3600)", now: now),
            "in 2d 5h"
        )
        XCTAssertNil(QuotaFormatters.formatResetCountdown("1970-01-01T00:00:00Z", now: now))
    }

    func testFleetHealthFormattersAndCoreParseFleetHealth() {
        let raw = """
        {
          "hosts": [
            {
              "peer_id": "p1",
              "host_id": "h1",
              "host_name": "bazzite",
              "web_url": "https://bazzite.ts.net",
              "ws_url": "wss://bazzite.ts.net/acp",
              "is_self": true,
              "online": true,
              "latency_ms": 0,
              "server_version": "0.11.0",
              "latest_version": "0.12.0",
              "update_available": true,
              "can_self_update": true,
              "host_os": "linux",
              "cpu_usage_pct": 18.5,
              "mem_used_mb": 8192,
              "mem_total_mb": 32768,
              "active_turns": 1,
              "installed_agents": ["agy"],
              "running_agents": ["agy"],
              "can_wake": false
            },
            {
              "peer_id": "p2",
              "host_id": "h2",
              "host_name": "macbook",
              "web_url": "https://macbook.ts.net",
              "ws_url": "wss://macbook.ts.net/acp",
              "is_self": false,
              "online": false,
              "update_available": true,
              "can_self_update": true,
              "active_turns": 0,
              "installed_agents": [],
              "running_agents": [],
              "can_wake": true
            }
          ]
        }
        """
        let hosts = coreParseFleetHealth(rawJson: raw) ?? []
        XCTAssertEqual(hosts.count, 2)
        XCTAssertEqual(FleetHealthFormatters.outdatedUpdatableHosts(in: hosts).map(\.hostId), ["h1"])
        XCTAssertEqual(
            FleetHealthFormatters.formatMemoryGiB(usedMb: 8192, totalMb: 32768),
            "8.0 / 32.0 GiB"
        )
        XCTAssertEqual(FleetHealthFormatters.formatLatency(0), "local")
        XCTAssertEqual(FleetHealthFormatters.formatLatency(14), "14 ms")
        XCTAssertEqual(FleetHealthFormatters.friendlyHubStatus("waiting_children"), "Waiting on sub-tasks")
    }

    func testSteerDeliveryModeSuccessAndFailureSemantics() {
        XCTAssertNil(FleetHealthFormatters.steerErrorMessage(forDeliveryMode: "steered"))
        XCTAssertNil(FleetHealthFormatters.steerErrorMessage(forDeliveryMode: "queued"))
        XCTAssertNotNil(FleetHealthFormatters.steerErrorMessage(forDeliveryMode: nil))
        XCTAssertNotNil(FleetHealthFormatters.steerErrorMessage(forDeliveryMode: ""))
        XCTAssertNotNil(FleetHealthFormatters.steerErrorMessage(forDeliveryMode: "   "))
    }

    func testAgentHubSelfHostIdentityDoesNotMisclassifyRemoteNodesWhenServerHostIdIsNil() {
        let identityWithNilServerId = AgentHubSelfHostIdentity(
            activeHostId: "profile-local",
            activeServerHostId: nil,
            activeWsUrl: "wss://bazzite.ts.net/acp"
        )
        // Remote node with explicit hostId must NEVER default to local when serverHostId is nil.
        XCTAssertFalse(
            identityWithNilServerId.isSelfNode(
                nodeHostId: "gpu-box",
                nodeHostWsUrl: "wss://gpu-box.ts.net/acp"
            )
        )
        XCTAssertFalse(identityWithNilServerId.isSelfNode(nodeHostId: "gpu-box", nodeHostWsUrl: nil))

        // Local nodes are recognized via nil/empty/"self"/"local", activeHostId, or canonical URL.
        XCTAssertTrue(identityWithNilServerId.isSelfNode(nodeHostId: nil, nodeHostWsUrl: nil))
        XCTAssertTrue(identityWithNilServerId.isSelfNode(nodeHostId: "self", nodeHostWsUrl: nil))
        XCTAssertTrue(identityWithNilServerId.isSelfNode(nodeHostId: "LOCAL", nodeHostWsUrl: nil))
        XCTAssertTrue(identityWithNilServerId.isSelfNode(nodeHostId: "profile-local", nodeHostWsUrl: nil))
        XCTAssertTrue(
            identityWithNilServerId.isSelfNode(
                nodeHostId: "bazzite-srv",
                nodeHostWsUrl: "https://bazzite.ts.net"
            )
        )

        // Matching serverHostId classifies the node as local.
        let identityWithServerId = AgentHubSelfHostIdentity(
            activeHostId: "profile-local",
            activeServerHostId: "bazzite-srv",
            activeWsUrl: "wss://bazzite.ts.net/acp"
        )
        XCTAssertTrue(identityWithServerId.isSelfNode(nodeHostId: "bazzite-srv", nodeHostWsUrl: nil))
        XCTAssertFalse(identityWithServerId.isSelfNode(nodeHostId: "gpu-box", nodeHostWsUrl: nil))
    }

    func testFleetHostJumpResolverEnforcesSavedHostsTransportSafetyAndNoLocalFallback() {
        let localHost = SavedHostProfile(
            id: "local-1",
            serverHostId: "srv-local",
            name: "Bazzite",
            baseUrl: "wss://bazzite.ts.net/acp",
            defaultCwd: "/home/brad/repo"
        )
        let savedPeer = SavedHostProfile(
            id: "peer-1",
            serverHostId: "srv-gpu",
            name: "My Custom GPU",
            baseUrl: "wss://gpu-box.ts.net/acp",
            defaultCwd: "/srv/models"
        )
        let savedHosts = [localHost, savedPeer]

        // Matches saved peer by canonical URL without mutating profile.
        XCTAssertEqual(
            FleetHostJumpResolver.resolveRemoteTarget(
                savedHosts: savedHosts,
                activeHostId: localHost.id,
                hostId: "srv-gpu",
                hostWsUrl: "https://gpu-box.ts.net/"
            ),
            .connectSavedHost(savedPeer)
        )

        // Unsaved wss:// peer is rejected instead of auto-persisting / auto-connecting.
        XCTAssertEqual(
            FleetHostJumpResolver.resolveRemoteTarget(
                savedHosts: savedHosts,
                activeHostId: localHost.id,
                hostId: "srv-new",
                hostWsUrl: "wss://unsaved.ts.net/acp"
            ),
            .rejected(FleetHostJumpResolver.saveHostRequiredMessage)
        )

        // Cleartext non-loopback ws:// URL is rejected.
        XCTAssertEqual(
            FleetHostJumpResolver.resolveRemoteTarget(
                savedHosts: savedHosts,
                activeHostId: localHost.id,
                hostId: "srv-evil",
                hostWsUrl: "ws://attacker.example/acp"
            ),
            .rejected(FleetHostJumpResolver.insecureRemoteUrlMessage)
        )

        // Spoofed hostId paired with a different origin URL must NOT match the saved peer.
        XCTAssertEqual(
            FleetHostJumpResolver.resolveRemoteTarget(
                savedHosts: savedHosts,
                activeHostId: localHost.id,
                hostId: "srv-gpu",
                hostWsUrl: "wss://evil.example/acp"
            ),
            .rejected(FleetHostJumpResolver.saveHostRequiredMessage)
        )

        // Missing hostWsUrl matches a uniquely saved remote host by serverHostId.
        XCTAssertEqual(
            FleetHostJumpResolver.resolveRemoteTarget(
                savedHosts: savedHosts,
                activeHostId: localHost.id,
                hostId: "srv-gpu",
                hostWsUrl: nil
            ),
            .connectSavedHost(savedPeer)
        )

        // Missing hostWsUrl with unknown hostId rejects instead of falling through to local host.
        XCTAssertEqual(
            FleetHostJumpResolver.resolveRemoteTarget(
                savedHosts: savedHosts,
                activeHostId: localHost.id,
                hostId: "srv-unknown",
                hostWsUrl: nil
            ),
            .rejected(FleetHostJumpResolver.saveHostRequiredMessage)
        )
    }

    @MainActor
    func testJumpToFleetSessionNeverFallsThroughToLocalOrMutatesSavedPeerProfile() {
        let suiteName = "cc.westness.redstart.fleettests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let profileStore = HostProfileStore(defaults: defaults, tokens: FleetTestsNoopTokenStore())
        let local = profileStore.upsertHost(
            serverHostId: "srv-local",
            name: "Bazzite",
            rawUrl: "wss://bazzite.ts.net/acp",
            token: nil,
            defaultCwd: "/repo"
        )!
        let peer = profileStore.upsertHost(
            serverHostId: "srv-gpu",
            name: "Saved GPU Name",
            rawUrl: "wss://gpu-box.ts.net/acp",
            token: nil,
            defaultCwd: "/original/cwd"
        )!
        profileStore.activeHostId = local.id
        let store = RedstartAppStore(profileStore: profileStore)

        // Missing hostWsUrl for an unsaved remote host must NOT fall back to activeHost.
        let missingJump = store.jumpToFleetOrLocalSession(
            hostId: "srv-missing",
            hostName: "Missing",
            hostWsUrl: nil,
            agentId: "agy",
            sessionId: "remote-sess-1",
            cwd: "/tmp/remote",
            isSelf: false
        )
        XCTAssertFalse(missingJump)
        XCTAssertNotNil(store.errorNotice)
        XCTAssertNil(store.activeSessionId)
        XCTAssertEqual(store.activeHostId, local.id)

        // Cleartext remote jump must NOT persist a new host into UserDefaults.
        let cleartextJump = store.jumpToFleetOrLocalSession(
            hostId: "srv-evil",
            hostName: "Evil",
            hostWsUrl: "ws://attacker.example/acp",
            agentId: "agy",
            sessionId: "remote-sess-2",
            cwd: "/tmp/evil",
            isSelf: false
        )
        XCTAssertFalse(cleartextJump)
        XCTAssertEqual(profileStore.loadHosts().count, 2)

        // Jumping to an already-saved peer must preserve its saved name and defaultCwd.
        let peerJump = store.jumpToFleetOrLocalSession(
            hostId: "srv-gpu",
            hostName: "Overwritten Name",
            hostWsUrl: "wss://gpu-box.ts.net/acp",
            agentId: "agy",
            sessionId: "remote-sess-3",
            cwd: "/tmp/worktree",
            isSelf: false
        )
        XCTAssertTrue(peerJump)
        let reloadedPeer = profileStore.loadHosts().first { $0.id == peer.id }
        XCTAssertEqual(reloadedPeer?.name, "Saved GPU Name")
        XCTAssertEqual(reloadedPeer?.defaultCwd, "/original/cwd")
        store.disconnect(manual: true)
    }

    func testAgentHubAndAttentionReloadStatesFenceStaleLoadsAndRetainDataOnError() {
        let hubJson1 = """
        {
          "generated_at_ms": 1796600000000,
          "palette": [],
          "counts": { "total": 1, "active": 1, "waiting_children": 0, "interrupted": 0, "forks": 0, "dag_runs": 0 },
          "nodes": [],
          "host_count": 2,
          "reachable_hosts": 2
        }
        """
        let hubJson2 = """
        {
          "generated_at_ms": 1796600005000,
          "palette": [],
          "counts": { "total": 4, "active": 3, "waiting_children": 1, "interrupted": 0, "forks": 0, "dag_runs": 0 },
          "nodes": [],
          "host_count": 3,
          "reachable_hosts": 3
        }
        """
        let snap1 = coreParseAgentHubJson(rawJson: hubJson1)!
        let snap2 = coreParseAgentHubJson(rawJson: hubJson2)!

        var hubState = AgentHubReloadState()
        var hubError: String?
        let seq1 = hubState.beginLoad()
        let seq2 = hubState.beginLoad()

        // Stale seq1 settling after seq2 started must be ignored and keep isLoading = true.
        XCTAssertFalse(hubState.applyLoadResult(seq: seq1, fetched: snap1, actionError: &hubError))
        XCTAssertTrue(hubState.isLoading)
        XCTAssertNil(hubState.snapshot)

        // Latest seq2 succeeds.
        XCTAssertTrue(hubState.applyLoadResult(seq: seq2, fetched: snap2, actionError: &hubError))
        XCTAssertFalse(hubState.isLoading)
        XCTAssertFalse(hubState.loadFailed)
        XCTAssertEqual(hubState.snapshot, snap2)
        XCTAssertEqual(hubState.knownHostCount, 3)

        // Subsequent failed refresh retains prior snapshot and surfaces load error.
        let seq3 = hubState.beginLoad()
        XCTAssertTrue(hubState.applyLoadResult(seq: seq3, fetched: nil, actionError: &hubError))
        XCTAssertTrue(hubState.loadFailed)
        XCTAssertEqual(hubError, AgentHubReloadState.loadErrorMessage)
        XCTAssertEqual(hubState.snapshot, snap2)

        // AttentionInboxReloadState fences stale scope loads and retains prior items on error.
        let localInbox = CoreAttentionInbox(
            counts: CoreAttentionCounts(
                total: 1, permissions: 1, elicitations: 0, interruptedRuns: 0,
                parkedWaits: 0, waitingHuman: 0, unreadTurns: 0
            ),
            items: []
        )
        var inboxState = AttentionInboxReloadState()
        var inboxError: String?
        let a1 = inboxState.beginLoad()
        let a2 = inboxState.beginLoad()
        XCTAssertFalse(inboxState.applyLocalResult(seq: a1, fetched: localInbox, actionError: &inboxError))
        XCTAssertTrue(inboxState.isLoading)
        XCTAssertTrue(inboxState.applyLocalResult(seq: a2, fetched: localInbox, actionError: &inboxError))
        XCTAssertFalse(inboxState.isLoading)
        XCTAssertEqual(inboxState.localInbox, localInbox)

        let a3 = inboxState.beginLoad()
        XCTAssertTrue(inboxState.applyLocalResult(seq: a3, fetched: nil, actionError: &inboxError))
        XCTAssertTrue(inboxState.loadFailed)
        XCTAssertEqual(inboxError, AttentionInboxReloadState.loadErrorMessage)
        XCTAssertEqual(inboxState.localInbox, localInbox)
    }

    @MainActor
    func testRefreshFleetBadgesGenerationFencesStaleUpdatesWithinSameEpoch() {
        let suiteName = "cc.westness.redstart.badgetests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let store = RedstartAppStore(
            profileStore: HostProfileStore(defaults: defaults, tokens: FleetTestsNoopTokenStore())
        )

        let epoch = store.connectionEpoch
        store.fleetBadgesGen &+= 1
        let olderGen = store.fleetBadgesGen
        store.fleetBadgesGen &+= 1
        let newerGen = store.fleetBadgesGen

        let newerSummary = FleetBadgeSummary(
            localAttentionCount: 0,
            fleetAttentionCount: 0,
            blockingAttentionCount: 0,
            agentHubActiveCount: 1
        )
        let staleSummary = FleetBadgeSummary(
            localAttentionCount: 2,
            fleetAttentionCount: 2,
            blockingAttentionCount: 1,
            agentHubActiveCount: 3
        )

        XCTAssertTrue(
            store.applyFleetBadgesIfCurrent(epoch: epoch, generation: newerGen, summary: newerSummary)
        )
        XCTAssertFalse(
            store.applyFleetBadgesIfCurrent(epoch: epoch, generation: olderGen, summary: staleSummary)
        )
        XCTAssertEqual(store.fleetBadges, newerSummary)
    }
}
