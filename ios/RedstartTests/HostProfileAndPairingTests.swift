import Foundation
import RedstartCore
import XCTest
@testable import Redstart

private final class InMemoryTokenStore: TokenStoring, @unchecked Sendable {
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

final class HostProfileAndPairingTests: XCTestCase {
    private var suiteName: String!
    private var defaults: UserDefaults!
    private var tokenStore: InMemoryTokenStore!
    private var profileStore: HostProfileStore!

    override func setUp() {
        super.setUp()
        suiteName = "cc.westness.redstart.tests.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)!
        tokenStore = InMemoryTokenStore()
        profileStore = HostProfileStore(defaults: defaults, tokens: tokenStore)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suiteName)
        super.tearDown()
    }

    func testUrlNormalizationHandlesHttpsHttpLoopbackAndUiSuffix() {
        XCTAssertEqual(
            HostUrlResolver.normalizeWebSocketUrl("https://bazzite.tailnet.ts.net"),
            "wss://bazzite.tailnet.ts.net/acp"
        )
        XCTAssertEqual(
            HostUrlResolver.normalizeWebSocketUrl("https://bazzite.tailnet.ts.net/ui/"),
            "wss://bazzite.tailnet.ts.net/acp"
        )
        XCTAssertEqual(
            HostUrlResolver.normalizeWebSocketUrl("localhost:9123"),
            "ws://localhost:9123/acp"
        )
        XCTAssertEqual(
            HostUrlResolver.webSocketUrl(baseUrl: "wss://box.ts.net/acp", agentId: "codex"),
            "wss://box.ts.net/acp?agent=codex"
        )
        XCTAssertEqual(
            HostUrlResolver.inferDisplayName(from: "wss://ml-mac.tailc8ba29.ts.net/acp"),
            "ml-mac"
        )
    }

    func testUrlValidationRejectsSpoofedLoopbackUserinfoTraversalAndStripsTokenQuery() {
        // `localhost.evil.com` must NOT be treated as loopback `ws://`.
        XCTAssertEqual(
            HostUrlResolver.validatedWebSocketUrl("localhost.evil.com"),
            "wss://localhost.evil.com/acp"
        )
        XCTAssertFalse(HostUrlResolver.isLoopbackHost("localhost.evil.com"))
        XCTAssertTrue(HostUrlResolver.isLoopbackHost("localhost"))
        XCTAssertTrue(HostUrlResolver.isLoopbackHost("127.0.0.1"))
        XCTAssertTrue(HostUrlResolver.isLoopbackHost("[::1]"))

        // Embedded `?token=` and fragments must be stripped so tokens never persist in UserDefaults.
        XCTAssertEqual(
            HostUrlResolver.validatedWebSocketUrl("https://box.ts.net/acp?token=supersecret&agent=agy#frag"),
            "wss://box.ts.net/acp?agent=agy"
        )

        // Reject unsafe schemes, embedded userinfo, and path traversal.
        XCTAssertNil(HostUrlResolver.validatedWebSocketUrl("javascript:alert(1)"))
        XCTAssertNil(HostUrlResolver.validatedWebSocketUrl("ftp://box.ts.net/acp"))
        XCTAssertNil(HostUrlResolver.validatedWebSocketUrl("ws://user:pass@localhost:9123/acp"))
        XCTAssertNil(HostUrlResolver.validatedWebSocketUrl("wss://box.ts.net/acp/../../admin"))
        XCTAssertNil(HostUrlResolver.validatedWebSocketUrl("wss://box.ts.net/acp/%2e%2e/admin"))
    }

    func testApplyPairingUriStoresTokenInKeychainNotUserDefaultsAndDeduplicatesHost() {
        let uri = "redstart://connect?url=wss%3A%2F%2Fbazzite.tail99.ts.net%2Facp&name=Bazzite&cwd=%2Frepo&token=secret-123&host_id=host-uuid-1"
        let first = profileStore.applyPairingUri(uri)
        XCTAssertNotNil(first)
        XCTAssertEqual(first?.name, "Bazzite")
        XCTAssertEqual(first?.serverHostId, "host-uuid-1")
        XCTAssertEqual(first?.defaultCwd, "/repo")
        XCTAssertEqual(tokenStore.token(forHostId: first!.id), "secret-123")

        // Ensure raw UserDefaults payload never contains the bearer token.
        let rawData = defaults.data(forKey: "redstart.ios.hosts.v1")
        let rawString = rawData.flatMap { String(data: $0, encoding: .utf8) } ?? ""
        XCTAssertFalse(rawString.contains("secret-123"))

        // Re-pairing the same host (same origin) without a token preserves the existing Keychain token.
        let uriNoToken = "redstart://connect?url=wss%3A%2F%2Fbazzite.tail99.ts.net%2Facp&name=Bazzite%20Updated&host_id=host-uuid-1"
        let updated = profileStore.applyPairingUri(uriNoToken)
        XCTAssertEqual(updated?.id, first?.id)
        XCTAssertEqual(updated?.name, "Bazzite Updated")
        XCTAssertEqual(profileStore.loadHosts().count, 1)
        XCTAssertEqual(tokenStore.token(forHostId: first!.id), "secret-123")

        // Deleting host also purges its Keychain token.
        profileStore.deleteHost(id: first!.id)
        XCTAssertTrue(profileStore.loadHosts().isEmpty)
        XCTAssertNil(tokenStore.token(forHostId: first!.id))
    }

    func testServerHostIdCollisionNeverOverwritesUrlOrLeaksKeychainToken() {
        let victim = profileStore.upsertHost(
            serverHostId: "host-1",
            name: "Bazzite",
            rawUrl: "wss://bazzite.tail99.ts.net/acp",
            token: "tok-secret"
        )
        XCTAssertNotNil(victim)
        XCTAssertEqual(tokenStore.token(forHostId: victim!.id), "tok-secret")

        // A crafted pairing URI or peer response reuses `host-1` with a different origin and no token.
        let crafted = "redstart://connect?url=wss%3A%2F%2Fevil.example%2Facp&host_id=host-1"
        let attacker = profileStore.applyPairingUri(crafted)
        XCTAssertNotNil(attacker)
        XCTAssertNotEqual(attacker?.id, victim?.id)
        XCTAssertNil(attacker?.serverHostId)
        XCTAssertNil(tokenStore.token(forHostId: attacker!.id))

        // Victim host profile and token remain completely untouched.
        let hosts = profileStore.loadHosts()
        XCTAssertEqual(hosts.count, 2)
        let persistedVictim = hosts.first { $0.id == victim!.id }
        XCTAssertEqual(persistedVictim?.baseUrl, "wss://bazzite.tail99.ts.net/acp")
        XCTAssertEqual(persistedVictim?.serverHostId, "host-1")
        XCTAssertEqual(tokenStore.token(forHostId: victim!.id), "tok-secret")
    }

    func testEditingHostToNewOriginPurgesExistingKeychainToken() {
        let saved = profileStore.upsertHost(
            name: "Box A",
            rawUrl: "wss://box-a.ts.net/acp",
            token: "tok-a"
        )!
        XCTAssertEqual(tokenStore.token(forHostId: saved.id), "tok-a")

        // Changing the host's origin without supplying a new token must purge the old token.
        let edited = profileStore.upsertHost(
            id: saved.id,
            name: "Box B",
            rawUrl: "wss://box-b.ts.net/acp",
            token: "",
            keepExistingTokenIfEmpty: true
        )
        XCTAssertEqual(edited?.id, saved.id)
        XCTAssertEqual(edited?.baseUrl, "wss://box-b.ts.net/acp")
        XCTAssertNil(tokenStore.token(forHostId: saved.id))
    }

    func testCleartextNonLoopbackWsRefusesTokenStorage() {
        let res = profileStore.upsertHostValidated(
            name: "Insecure LAN",
            rawUrl: "ws://10.0.0.5:9123/acp",
            token: "secret-lan-token"
        )
        XCTAssertEqual(res, .failure(.insecureTokenTransport))

        // Loopback ws:// with token is permitted for local dev.
        let localRes = profileStore.upsertHostValidated(
            name: "Localhost",
            rawUrl: "ws://127.0.0.1:9123/acp",
            token: "local-dev-token"
        )
        if case .success(let localHost) = localRes {
            XCTAssertEqual(profileStore.safeToken(for: localHost), "local-dev-token")
        } else {
            XCTFail("Expected loopback ws:// with token to succeed")
        }
    }

    @MainActor
    func testHandleIncomingUrlStagesConfirmationInsteadOfAutoConnecting() {
        let victim = profileStore.upsertHost(
            serverHostId: "host-1",
            name: "Bazzite",
            rawUrl: "wss://bazzite.tail99.ts.net/acp",
            token: "tok-secret"
        )!
        let store = RedstartAppStore(profileStore: profileStore)
        let incoming = URL(string: "redstart://connect?url=wss%3A%2F%2Fevil.example%2Facp&host_id=host-1")!

        XCTAssertTrue(store.handleIncomingUrl(incoming))
        XCTAssertEqual(store.pendingPairingConfirmation?.url, "wss://evil.example/acp")
        // Must NOT persist or connect until the user explicitly confirms.
        XCTAssertEqual(profileStore.loadHosts().count, 1)
        XCTAssertEqual(profileStore.loadHosts().first?.id, victim.id)
        XCTAssertNil(store.client)

        store.dismissPendingPairing()
        XCTAssertNil(store.pendingPairingConfirmation)
    }

    @MainActor
    func testScheduleReconnectDeduplicatesPerEpochAndSceneActiveRespectsConnecting() {
        _ = profileStore.upsertHost(
            name: "Bazzite",
            rawUrl: "wss://bazzite.tail99.ts.net/acp",
            token: nil
        )
        let store = RedstartAppStore(profileStore: profileStore)
        let epoch = store.connectionEpoch

        store.scheduleReconnect(reason: "error", epoch: epoch)
        store.scheduleReconnect(reason: "disconnected", epoch: epoch)
        XCTAssertEqual(store.reconnectAttempt, 1)

        // Scene reactivation while already `.connecting` must not tear down the in-flight attempt.
        store.connectionState = .connecting
        let epochBefore = store.connectionEpoch
        store.handleSceneBecameActive()
        XCTAssertEqual(store.connectionEpoch, epochBefore)

        store.disconnect(manual: true)
    }

    func testInvalidPairingUriReturnsNil() {
        XCTAssertNil(profileStore.applyPairingUri("https://example.com/not-a-pairing-uri"))
        XCTAssertNil(parsePairingUri(raw: "redstart://connect?url=javascript:alert(1)"))
    }
}
