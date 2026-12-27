import Foundation
import RedstartCore
import XCTest
@testable import Redstart

private final class FleetEdgeCaseNoopTokenStore: TokenStoring, @unchecked Sendable {
    func token(forHostId hostId: String) -> String? { nil }
    func saveToken(_ token: String?, forHostId hostId: String) {}
    func deleteToken(forHostId hostId: String) {}
}

final class FleetStatusEdgeCaseTests: XCTestCase {
    func testFleetBadgeSummaryCountsHumanParkedWaitAsBlockingAndPassiveAsNonBlocking() {
        let fleetJson = """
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
                "id": "wait:human-1",
                "kind": "parked_wait",
                "priority": 2,
                "agent_id": "agy",
                "agent_label": "Antigravity",
                "session_id": "s-human",
                "session_title": "Approve deploy",
                "summary": "Ready to deploy?",
                "created_at_ms": 1796600000000,
                "parked_wait": {
                  "wait_id": "human-1",
                  "run_id": "run-1",
                  "wait_kind": "human",
                  "title": "Deploy",
                  "prompt": "Ready to deploy?",
                  "input_kind": "confirm",
                  "options": [],
                  "hibernated": false
                }
              }
            },
            {
              "host_id": "host-gpu",
              "host_name": "gpu-box",
              "host_web_url": "https://gpu-box.ts.net",
              "host_ws_url": "wss://gpu-box.ts.net/acp",
              "is_self": false,
              "item": {
                "id": "wait:timer-1",
                "kind": "parked_wait",
                "priority": 3,
                "agent_id": "agy",
                "agent_label": "Antigravity",
                "session_id": "s-timer",
                "session_title": "Sleeping job",
                "summary": "Waiting for timer",
                "created_at_ms": 1796600000000,
                "parked_wait": {
                  "wait_id": "timer-1",
                  "run_id": "run-2",
                  "wait_kind": "timer",
                  "title": "Sleep",
                  "prompt": "Waiting 10m",
                  "options": [],
                  "hibernated": true
                }
              }
            }
          ]
        }
        """
        let fleetInbox = coreParseFleetInbox(rawJson: fleetJson)
        XCTAssertNotNil(fleetInbox)

        let summary = FleetBadgeSummary.compute(localInbox: nil, fleetInbox: fleetInbox, hub: nil)
        XCTAssertEqual(summary.fleetAttentionCount, 2)
        XCTAssertEqual(summary.blockingAttentionCount, 1)
        XCTAssertTrue(summary.hasRemoteOnlyAttention)

        // Fallback when parkedWait metadata is omitted: priority <= 2 counts as blocking, 3 does not.
        let minimalHumanWait = CoreAttentionItem(
            id: "wait:legacy-human",
            kind: "parked_wait",
            priority: 2,
            agentId: "agy",
            agentLabel: "Antigravity",
            sessionId: "s-1",
            sessionTitle: "Wait",
            cwd: nil,
            scheduleName: nil,
            summary: "Needs reply",
            status: nil,
            createdAtMs: 0,
            permission: nil,
            elicitation: nil,
            interruptedRun: nil,
            parkedWait: nil
        )
        let minimalPassiveWait = CoreAttentionItem(
            id: "wait:legacy-timer",
            kind: "parked_wait",
            priority: 3,
            agentId: "agy",
            agentLabel: "Antigravity",
            sessionId: "s-2",
            sessionTitle: "Sleep",
            cwd: nil,
            scheduleName: nil,
            summary: "Sleeping",
            status: nil,
            createdAtMs: 0,
            permission: nil,
            elicitation: nil,
            interruptedRun: nil,
            parkedWait: nil
        )
        XCTAssertTrue(FleetBadgeSummary.isBlockingItem(minimalHumanWait))
        XCTAssertFalse(FleetBadgeSummary.isBlockingItem(minimalPassiveWait))
    }

    @MainActor
    func testSelectUnifiedSessionRoutesRemoteSessionsThroughFleetHostJumpResolver() {
        let suiteName = "cc.westness.redstart.unifiedjump.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let profileStore = HostProfileStore(defaults: defaults, tokens: FleetEdgeCaseNoopTokenStore())
        let local = profileStore.upsertHost(
            serverHostId: "srv-local",
            name: "Bazzite",
            rawUrl: "wss://bazzite.ts.net/acp",
            token: nil,
            defaultCwd: "/repo"
        )!
        let savedPeer = profileStore.upsertHost(
            serverHostId: "srv-gpu",
            name: "Custom GPU Name",
            rawUrl: "wss://gpu-box.ts.net/acp",
            token: nil,
            defaultCwd: "/saved/cwd"
        )!
        profileStore.activeHostId = local.id
        let store = RedstartAppStore(profileStore: profileStore)

        // Cleartext non-loopback ws:// remote session must be rejected without persisting.
        let cleartextSession = CoreUnifiedSession(
            hostId: "srv-evil",
            hostName: "Evil",
            hostWebUrl: "http://attacker.example",
            hostWsUrl: "ws://attacker.example/acp",
            isSelf: false,
            agentId: "agy",
            agentLabel: "Antigravity",
            sessionId: "sess-evil",
            title: "Trap",
            cwd: "/tmp",
            updatedAt: 1_796_600_000_000,
            pinned: false,
            archived: false,
            activeTurnLabel: nil,
            liveState: nil
        )
        XCTAssertFalse(store.selectUnifiedSession(cleartextSession))
        XCTAssertEqual(store.errorNotice, FleetHostJumpResolver.insecureRemoteUrlMessage)
        XCTAssertEqual(profileStore.loadHosts().count, 2)
        XCTAssertEqual(store.activeHostId, local.id)

        // Unsaved wss:// peer must be rejected rather than silently auto-persisted.
        let unsavedSession = CoreUnifiedSession(
            hostId: "srv-new",
            hostName: "Unsaved Box",
            hostWebUrl: "https://unsaved.ts.net",
            hostWsUrl: "wss://unsaved.ts.net/acp",
            isSelf: false,
            agentId: "agy",
            agentLabel: "Antigravity",
            sessionId: "sess-new",
            title: "New",
            cwd: "/tmp",
            updatedAt: 1_796_600_000_000,
            pinned: false,
            archived: false,
            activeTurnLabel: nil,
            liveState: nil
        )
        XCTAssertFalse(store.selectUnifiedSession(unsavedSession))
        XCTAssertEqual(store.errorNotice, FleetHostJumpResolver.saveHostRequiredMessage)
        XCTAssertEqual(profileStore.loadHosts().count, 2)

        // Saved peer jump succeeds and preserves saved name and defaultCwd.
        let peerSession = CoreUnifiedSession(
            hostId: "srv-gpu",
            hostName: "Server Advertised Name",
            hostWebUrl: "https://gpu-box.ts.net",
            hostWsUrl: "wss://gpu-box.ts.net/acp",
            isSelf: false,
            agentId: "agy",
            agentLabel: "Antigravity",
            sessionId: "sess-gpu",
            title: "Train",
            cwd: "/worktree/other",
            updatedAt: 1_796_600_000_000,
            pinned: false,
            archived: false,
            activeTurnLabel: nil,
            liveState: nil
        )
        XCTAssertTrue(store.selectUnifiedSession(peerSession))
        let reloadedPeer = profileStore.loadHosts().first { $0.id == savedPeer.id }
        XCTAssertEqual(reloadedPeer?.name, "Custom GPU Name")
        XCTAssertEqual(reloadedPeer?.defaultCwd, "/saved/cwd")
        store.disconnect(manual: true)
    }

    @MainActor
    func testAttentionActionRouterAndStoreRejectNonSelfMissingOrBlankHostId() async {
        XCTAssertEqual(AttentionActionRouter.resolve(hostId: nil, isSelf: true), .local)
        XCTAssertEqual(AttentionActionRouter.resolve(hostId: "srv-local", isSelf: true), .local)
        XCTAssertEqual(
            AttentionActionRouter.resolve(hostId: nil, isSelf: false),
            .invalid(AttentionActionRouter.missingRemoteHostIdMessage)
        )
        XCTAssertEqual(
            AttentionActionRouter.resolve(hostId: "   ", isSelf: false),
            .invalid(AttentionActionRouter.missingRemoteHostIdMessage)
        )
        XCTAssertEqual(
            AttentionActionRouter.resolve(hostId: " srv-gpu ", isSelf: false),
            .remote(hostId: "srv-gpu")
        )

        let suiteName = "cc.westness.redstart.attrouter.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let profileStore = HostProfileStore(defaults: defaults, tokens: FleetEdgeCaseNoopTokenStore())
        let local = profileStore.upsertHost(
            serverHostId: "srv-local",
            name: "Bazzite",
            rawUrl: "wss://bazzite.ts.net/acp",
            token: nil,
            defaultCwd: "/repo"
        )!
        profileStore.activeHostId = local.id
        let store = RedstartAppStore(profileStore: profileStore)

        let permErr = await store.respondAttentionPermission(
            hostId: nil,
            isSelf: false,
            agentId: "agy",
            sessionId: "s1",
            requestIdJson: "1",
            optionId: "allow",
            cancelled: false
        )
        XCTAssertEqual(permErr, AttentionActionRouter.missingRemoteHostIdMessage)

        let elicErr = await store.respondAttentionElicitation(
            hostId: "  ",
            isSelf: false,
            agentId: "agy",
            sessionId: "s1",
            requestIdJson: "2",
            action: "decline"
        )
        XCTAssertEqual(elicErr, AttentionActionRouter.missingRemoteHostIdMessage)

        let readErr = await store.markAttentionRead(hostId: nil, isSelf: false, sessionId: nil)
        XCTAssertEqual(readErr, AttentionActionRouter.missingRemoteHostIdMessage)

        let runErr = await store.resolveAttentionInterruptedRun(
            hostId: nil,
            isSelf: false,
            runId: "run-1",
            action: "resume"
        )
        XCTAssertEqual(runErr, AttentionActionRouter.missingRemoteHostIdMessage)

        let waitErr = await store.resolveAttentionParkedWait(
            hostId: "",
            isSelf: false,
            waitId: "wait-1",
            request: CoreParkedWaitActionRequest(action: "wake", approved: nil, text: nil, selectedOption: nil)
        )
        XCTAssertEqual(waitErr, AttentionActionRouter.missingRemoteHostIdMessage)
    }

    func testReloadStatesAndSheetLoadFenceClearIsLoadingOnAbortWithoutClobberingNewerLoads() {
        var hubState = AgentHubReloadState()
        let h1 = hubState.beginLoad()
        XCTAssertTrue(hubState.isLoading)
        hubState.abortLoadIfCurrent(seq: h1)
        XCTAssertFalse(hubState.isLoading)

        let h2 = hubState.beginLoad()
        let h3 = hubState.beginLoad()
        hubState.abortLoadIfCurrent(seq: h2)
        XCTAssertTrue(hubState.isLoading)
        hubState.abortLoadIfCurrent(seq: h3)
        XCTAssertFalse(hubState.isLoading)

        var inboxState = AttentionInboxReloadState()
        let i1 = inboxState.beginLoad()
        inboxState.abortLoadIfCurrent(seq: i1)
        XCTAssertFalse(inboxState.isLoading)

        let i2 = inboxState.beginLoad()
        let i3 = inboxState.beginLoad()
        inboxState.abortLoadIfCurrent(seq: i2)
        XCTAssertTrue(inboxState.isLoading)
        inboxState.abortLoadIfCurrent(seq: i3)
        XCTAssertFalse(inboxState.isLoading)

        var fence = SheetLoadFence()
        let f1 = fence.beginLoad()
        fence.abortIfCurrent(seq: f1)
        XCTAssertFalse(fence.isLoading)

        let f2 = fence.beginLoad()
        let f3 = fence.beginLoad()
        fence.abortIfCurrent(seq: f2)
        XCTAssertTrue(fence.isLoading)
        XCTAssertFalse(fence.finishIfCurrent(seq: f2))
        XCTAssertTrue(fence.isLoading)
        XCTAssertTrue(fence.finishIfCurrent(seq: f3))
        XCTAssertFalse(fence.isLoading)
    }
}
