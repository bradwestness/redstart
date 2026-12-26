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

        // Re-pairing the same host without a token preserves the existing Keychain token.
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

    func testInvalidPairingUriReturnsNil() {
        XCTAssertNil(profileStore.applyPairingUri("https://example.com/not-a-pairing-uri"))
        XCTAssertNil(parsePairingUri(raw: "redstart://connect?url=javascript:alert(1)"))
    }
}
