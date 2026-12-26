import Foundation
import RedstartCore
import XCTest
@testable import Redstart

private final class StubTokenStore: TokenStoring, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: String] = [:]

    func token(forHostId hostId: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return storage[hostId]
    }

    func saveToken(_ token: String?, forHostId hostId: String) {
        lock.lock()
        defer { lock.unlock() }
        if let token, !token.isEmpty {
            storage[hostId] = token
        } else {
            storage.removeValue(forKey: hostId)
        }
    }

    func deleteToken(forHostId hostId: String) {
        lock.lock()
        defer { lock.unlock() }
        storage.removeValue(forKey: hostId)
    }
}

@MainActor
final class AppStoreStateTests: XCTestCase {
    private var suiteName: String!
    private var defaults: UserDefaults!
    private var profileStore: HostProfileStore!

    override func setUp() {
        super.setUp()
        suiteName = "cc.westness.redstart.appstore.tests.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)!
        profileStore = HostProfileStore(defaults: defaults, tokens: StubTokenStore())
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suiteName)
        super.tearDown()
    }

    private func makeHandshake(hostId: String) -> ServerHandshakeEventInfo {
        ServerHandshakeEventInfo(
            serverVersion: "0.11.0",
            serverApiVersion: 1,
            minClientApiVersion: 1,
            clientApiVersion: 1,
            minServerApiVersion: 1,
            capabilities: ["client_session_lease"],
            hostOs: "linux",
            hostId: hostId,
            hostName: hostId,
            tailnetDnsName: nil,
            legacyUnversioned: false,
            supportsSelfUpdate: false,
            compatibility: .compatible,
            message: nil
        )
    }

    func testPrepareConnectionStateResetsHostScopedStateEvenAfterReloadHostsFromStore() {
        let hostA = profileStore.upsertHost(name: "Host A", rawUrl: "wss://host-a.ts.net/acp", token: nil)!
        let hostB = profileStore.upsertHost(name: "Host B", rawUrl: "wss://host-b.ts.net/acp", token: nil)!

        let store = RedstartAppStore(profileStore: profileStore)
        store.prepareConnectionState(
            to: hostA,
            resolvedAgent: "agy",
            preferredSessionId: "sess-a",
            isAutoReconnect: false
        )
        store.serverHandshake = makeHandshake(hostId: "srv-a")
        store.agentName = "Agy"
        store.slashCommands = [SlashCommandInfo(name: "/compact", description: "Compact")]
        store.timeline = [.user(text: "Hello from Host A")]
        store.filterHostId = "srv-a"
        store.filterAgentId = "agy"

        // Replicates callers (pairing, saveHost, selectUnifiedSession, SidebarView search hit)
        // that call `reloadHostsFromStore(selectId:)` before `connect(to:)`.
        store.reloadHostsFromStore(selectId: hostB.id)
        XCTAssertEqual(store.activeHostId, hostB.id)

        store.prepareConnectionState(
            to: hostB,
            resolvedAgent: nil,
            preferredSessionId: nil,
            isAutoReconnect: false
        )

        XCTAssertEqual(store.connectedHostId, hostB.id)
        XCTAssertNil(store.serverHandshake)
        XCTAssertEqual(store.agentName, "")
        XCTAssertTrue(store.slashCommands.isEmpty)
        XCTAssertTrue(store.timeline.isEmpty)
        XCTAssertNil(store.filterHostId)
        XCTAssertNil(store.filterAgentId)
        XCTAssertNil(store.activeSessionId)
    }

    func testSameHostAutoReconnectPreservesTimelineWhileOriginChangeResetsHostState() {
        let hostA = profileStore.upsertHost(name: "Host A", rawUrl: "wss://host-a.ts.net/acp", token: nil)!
        let store = RedstartAppStore(profileStore: profileStore)
        store.prepareConnectionState(
            to: hostA,
            resolvedAgent: "agy",
            preferredSessionId: "sess-a",
            isAutoReconnect: false
        )
        store.serverHandshake = makeHandshake(hostId: "srv-a")
        store.timeline = [.assistant(text: "Keep me on reconnect")]

        // Same host auto-reconnect must keep timeline and handshake intact.
        store.prepareConnectionState(
            to: hostA,
            resolvedAgent: "agy",
            preferredSessionId: "sess-a",
            isAutoReconnect: true
        )
        XCTAssertEqual(store.timeline.count, 1)
        XCTAssertNotNil(store.serverHandshake)

        // Editing the same host profile ID to a different origin must reset host-scoped state.
        let editedHostA = profileStore.upsertHost(
            id: hostA.id,
            name: "Host A Moved",
            rawUrl: "wss://host-a-new.ts.net/acp",
            token: nil
        )!
        store.reloadHostsFromStore(selectId: editedHostA.id)
        store.prepareConnectionState(
            to: editedHostA,
            resolvedAgent: nil,
            preferredSessionId: nil,
            isAutoReconnect: false
        )
        XCTAssertTrue(store.timeline.isEmpty)
        XCTAssertNil(store.serverHandshake)
    }

    func testHandleIncomingUrlQueuesAlertWhileSheetIsPresentedAndPromotesOnDismiss() {
        let store = RedstartAppStore(profileStore: profileStore)
        store.showHostSetupSheet = true
        let incoming = URL(string: "redstart://connect?url=wss%3A%2F%2Fbox.ts.net%2Facp&name=Box")!

        XCTAssertTrue(store.handleIncomingUrl(incoming))
        // Sheets are dismissed first; alert waits until UIKit finishes sheet dismissal.
        XCTAssertFalse(store.showHostSetupSheet)
        XCTAssertNil(store.pendingPairingConfirmation)
        XCTAssertEqual(store.queuedPairingConfirmation?.url, "wss://box.ts.net/acp")

        store.promoteQueuedPairingIfReady()
        XCTAssertEqual(store.pendingPairingConfirmation?.url, "wss://box.ts.net/acp")
        XCTAssertNil(store.queuedPairingConfirmation)
    }

    func testCommitCreatedLocalSessionBumpsSelectGenAndBlocksStaleRestore() async {
        let host = profileStore.upsertHost(name: "Box", rawUrl: "wss://box.ts.net/acp", token: nil)!
        let store = RedstartAppStore(profileStore: profileStore)
        store.prepareConnectionState(
            to: host,
            resolvedAgent: nil,
            preferredSessionId: nil,
            isAutoReconnect: false
        )
        let epoch = store.connectionEpoch
        let initialGen = store.sessionSelectGen

        store.commitCreatedLocalSession(sessionId: "sess-new", cwd: "/repo")
        XCTAssertNotEqual(store.sessionSelectGen, initialGen)
        XCTAssertEqual(store.activeSessionId, "sess-new")
        store.timeline = [.user(text: "First prompt")]
        store.isGenerating = true

        // A delayed `restoreOrOpenInitialSession` carrying `initialGen` must bail out without wiping state.
        await store.restoreOrOpenInitialSession(preferredId: "sess-new", epoch: epoch, selectGen: initialGen)
        XCTAssertEqual(store.activeSessionId, "sess-new")
        XCTAssertEqual(store.timeline.count, 1)
        XCTAssertTrue(store.isGenerating)
    }

    func testPermissionAndElicitationRollbackRestoresOrderAndRespectsSessionGuard() {
        let store = RedstartAppStore(profileStore: profileStore)
        store.activeSessionId = "sess-1"
        let epoch = store.connectionEpoch
        let gen = store.sessionSelectGen

        let perm1 = PendingPermission(
            requestId: 1,
            requestIdJson: "1",
            sessionId: "sess-1",
            title: "First",
            options: [],
            questions: []
        )
        let perm2 = PendingPermission(
            requestId: 2,
            requestIdJson: "2",
            sessionId: "sess-1",
            title: "Second",
            options: [],
            questions: []
        )
        store.pendingPermissions = [perm2]
        store.rollbackPermissionOnFailure(
            perm1,
            originalIndex: 0,
            epoch: epoch,
            selectGen: gen,
            errorMessage: "Not connected to host."
        )
        XCTAssertEqual(store.pendingPermissions.map(\.id), ["1", "2"])
        XCTAssertEqual(store.errorNotice, "Not connected to host.")

        // Rollback must not duplicate an already-present item or leak into a different session.
        store.rollbackPermissionOnFailure(perm1, originalIndex: 0, epoch: epoch, selectGen: gen, errorMessage: "dup")
        XCTAssertEqual(store.pendingPermissions.count, 2)

        store.activeSessionId = "sess-2"
        store.pendingElicitations = []
        let elic = PendingElicitation(
            requestIdJson: "9",
            sessionId: "sess-1",
            mode: "form",
            message: "Old session",
            elicitationId: "el-9",
            url: nil,
            fields: []
        )
        store.rollbackElicitationOnFailure(elic, originalIndex: 0, epoch: epoch, selectGen: gen, errorMessage: "stale")
        XCTAssertTrue(store.pendingElicitations.isEmpty)

        // Matching session restores elicitation cleanly.
        store.activeSessionId = "sess-1"
        store.rollbackElicitationOnFailure(elic, originalIndex: 0, epoch: epoch, selectGen: gen, errorMessage: "failed")
        XCTAssertEqual(store.pendingElicitations.map(\.id), ["el-9"])
        XCTAssertEqual(store.errorNotice, "failed")
    }

    func testSessionLaunchFallbackPolicyAllowsOnlyLocalUnsupportedEndpointErrors() {
        let err404 = RedstartError.RequestFailed(reason: "HTTP 404")
        let err401 = RedstartError.RequestFailed(reason: "Unauthorized (401)")
        let err502 = RedstartError.RequestFailed(reason: "HTTP 502")
        let errConn = RedstartError.ConnectionFailed(reason: "offline")

        // Local host + matching agent + HTTP 404 -> fallback permitted.
        XCTAssertTrue(
            SessionLaunchPolicy.shouldFallbackToLocalNewSession(
                isSelfHost: true,
                requestedHostId: "host-a",
                currentServerHostId: "host-a",
                requestedAgentId: "agy",
                activeAgentId: "agy",
                error: err404
            )
        )
        // Remote host -> NEVER fall back to local WebSocket newSession.
        XCTAssertFalse(
            SessionLaunchPolicy.shouldFallbackToLocalNewSession(
                isSelfHost: false,
                requestedHostId: "gpu-box",
                currentServerHostId: "host-a",
                requestedAgentId: "agy",
                activeAgentId: "agy",
                error: err404
            )
        )
        // Non-active local agent -> NEVER silently create under the wrong agent.
        XCTAssertFalse(
            SessionLaunchPolicy.shouldFallbackToLocalNewSession(
                isSelfHost: true,
                requestedHostId: "host-a",
                currentServerHostId: "host-a",
                requestedAgentId: "codex",
                activeAgentId: "agy",
                error: err404
            )
        )
        // Auth, gateway, or network errors -> surface error instead of falling back.
        XCTAssertFalse(
            SessionLaunchPolicy.shouldFallbackToLocalNewSession(
                isSelfHost: true,
                requestedHostId: nil,
                currentServerHostId: "host-a",
                requestedAgentId: nil,
                activeAgentId: "agy",
                error: err401
            )
        )
        XCTAssertFalse(
            SessionLaunchPolicy.shouldFallbackToLocalNewSession(
                isSelfHost: true,
                requestedHostId: nil,
                currentServerHostId: "host-a",
                requestedAgentId: nil,
                activeAgentId: "agy",
                error: err502
            )
        )
        XCTAssertFalse(
            SessionLaunchPolicy.shouldFallbackToLocalNewSession(
                isSelfHost: true,
                requestedHostId: nil,
                currentServerHostId: "host-a",
                requestedAgentId: nil,
                activeAgentId: "agy",
                error: errConn
            )
        )
        XCTAssertEqual(RedstartErrorFormatter.describe(RedstartError.NotConnected), "Not connected to host.")
        XCTAssertEqual(RedstartErrorFormatter.describe(err502), "HTTP 502")
    }
}
