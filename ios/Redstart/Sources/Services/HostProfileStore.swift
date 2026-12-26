import Foundation
import RedstartCore

enum HostUpsertError: Error, LocalizedError, Equatable, Sendable {
    case invalidUrl
    case insecureTokenTransport
    case duplicateHostUrl

    var errorDescription: String? {
        switch self {
        case .invalidUrl:
            return "Invalid host URL. Enter a valid wss:// URL (or ws://localhost for local testing)."
        case .insecureTokenTransport:
            return "Refusing to save a bearer token for an unencrypted ws:// host. Use wss:// (or loopback ws://localhost)."
        case .duplicateHostUrl:
            return "Another saved host already uses this URL."
        }
    }
}

/// Persists saved Redstart host profiles (non-secret metadata in `UserDefaults`, bearer tokens in
/// `TokenStoring` / Keychain) alongside UI appearance preferences.
final class HostProfileStore {
    private enum Keys {
        static let hosts = "redstart.ios.hosts.v1"
        static let activeHostId = "redstart.ios.activeHostId.v1"
        static let theme = "redstart.ios.theme.v1"
        static let chatFont = "redstart.ios.chatFont.v1"
        static let chatTextSize = "redstart.ios.chatTextSize.v1"
    }

    private let defaults: UserDefaults
    private let tokens: TokenStoring

    init(defaults: UserDefaults = .standard, tokens: TokenStoring = KeychainTokenStore()) {
        self.defaults = defaults
        self.tokens = tokens
    }

    func loadHosts() -> [SavedHostProfile] {
        guard let data = defaults.data(forKey: Keys.hosts),
              let decoded = try? JSONDecoder().decode([SavedHostProfile].self, from: data)
        else {
            return []
        }
        return decoded
    }

    func saveHosts(_ hosts: [SavedHostProfile]) {
        guard let data = try? JSONEncoder().encode(hosts) else { return }
        defaults.set(data, forKey: Keys.hosts)
    }

    var activeHostId: String? {
        get { defaults.string(forKey: Keys.activeHostId) }
        set {
            if let newValue, !newValue.isEmpty {
                defaults.set(newValue, forKey: Keys.activeHostId)
            } else {
                defaults.removeObject(forKey: Keys.activeHostId)
            }
        }
    }

    var themePreference: ThemePreference {
        get {
            defaults.string(forKey: Keys.theme).flatMap(ThemePreference.init(rawValue:)) ?? .system
        }
        set { defaults.set(newValue.rawValue, forKey: Keys.theme) }
    }

    var chatFontFamily: ChatFontFamily {
        get {
            defaults.string(forKey: Keys.chatFont).flatMap(ChatFontFamily.init(rawValue:)) ?? .serif
        }
        set { defaults.set(newValue.rawValue, forKey: Keys.chatFont) }
    }

    var chatTextSize: ChatTextSize {
        get {
            defaults.string(forKey: Keys.chatTextSize).flatMap(ChatTextSize.init(rawValue:)) ?? .medium
        }
        set { defaults.set(newValue.rawValue, forKey: Keys.chatTextSize) }
    }

    func token(forHostId hostId: String) -> String? {
        tokens.token(forHostId: hostId)
    }

    /// Returns the stored bearer token only when the host uses a safe transport (`wss://` or loopback `ws://`).
    func safeToken(for host: SavedHostProfile) -> String? {
        guard HostUrlResolver.isSafeTokenTransport(host.baseUrl) else { return nil }
        return tokens.token(forHostId: host.id)
    }

    /// Accepts `candidate` only if no other saved host with a different canonical origin already owns it.
    static func acceptNonCollidingServerHostId(
        hosts: [SavedHostProfile],
        selfId: String?,
        canonicalKey: String,
        candidate: String?
    ) -> String? {
        let clean = candidate?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !clean.isEmpty else { return nil }
        let collides = hosts.contains { other in
            other.id != selfId
                && other.serverHostId == clean
                && HostUrlResolver.canonicalHostKey(other.baseUrl) != canonicalKey
        }
        return collides ? nil : clean
    }

    /// Inserts or updates a host profile by explicit `id` or canonical origin/path, enforcing URL
    /// validation, origin-bound token reuse, and non-colliding `serverHostId` ownership.
    func upsertHostValidated(
        id: String? = nil,
        serverHostId: String? = nil,
        name: String?,
        rawUrl: String,
        token: String?,
        keepExistingTokenIfEmpty: Bool = false,
        defaultCwd: String? = nil
    ) -> Result<SavedHostProfile, HostUpsertError> {
        guard let normalizedUrl = HostUrlResolver.validatedWebSocketUrl(rawUrl) else {
            return .failure(.invalidUrl)
        }
        let targetKey = HostUrlResolver.canonicalHostKey(normalizedUrl)
        guard !targetKey.isEmpty else {
            return .failure(.invalidUrl)
        }

        let trimmedToken = token?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let safeTransport = HostUrlResolver.isSafeTokenTransport(normalizedUrl)
        if !trimmedToken.isEmpty && !safeTransport {
            return .failure(.insecureTokenTransport)
        }

        var hosts = loadHosts()

        // Match strictly by explicit profile `id` (for manual edits) or canonical URL key.
        // Never match or overwrite across different origins solely via an unverified `serverHostId`.
        let existingIndex: Int? = {
            if let id, !id.isEmpty, let byId = hosts.firstIndex(where: { $0.id == id }) {
                return byId
            }
            return hosts.firstIndex { HostUrlResolver.canonicalHostKey($0.baseUrl) == targetKey }
        }()

        let existingHost = existingIndex.map { hosts[$0] }
        if let existingHost,
           hosts.contains(where: { $0.id != existingHost.id && HostUrlResolver.canonicalHostKey($0.baseUrl) == targetKey }) {
            return .failure(.duplicateHostUrl)
        }
        let canReuseExistingToken = existingHost.map {
            HostUrlResolver.canReuseToken(from: $0.baseUrl, to: normalizedUrl)
        } ?? false

        let resolvedName: String = {
            let trimmed = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !trimmed.isEmpty { return trimmed }
            if let existingHost, canReuseExistingToken, !existingHost.name.isEmpty {
                return existingHost.name
            }
            return HostUrlResolver.inferDisplayName(from: normalizedUrl)
        }()

        let resolvedCwd: String = {
            let trimmed = defaultCwd?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !trimmed.isEmpty { return trimmed }
            if let existingHost, canReuseExistingToken { return existingHost.defaultCwd }
            return "."
        }()

        let resolvedId = existingHost?.id ?? id ?? UUID().uuidString
        let acceptedServerId = Self.acceptNonCollidingServerHostId(
            hosts: hosts,
            selfId: resolvedId,
            canonicalKey: targetKey,
            candidate: serverHostId
        ) ?? (canReuseExistingToken ? Self.acceptNonCollidingServerHostId(
            hosts: hosts,
            selfId: resolvedId,
            canonicalKey: targetKey,
            candidate: existingHost?.serverHostId
        ) : nil)

        let saved: SavedHostProfile
        if let idx = existingIndex {
            var updated = hosts[idx]
            updated.name = resolvedName
            updated.baseUrl = normalizedUrl
            updated.defaultCwd = resolvedCwd
            updated.serverHostId = acceptedServerId
            if !canReuseExistingToken {
                updated.lastAgentId = nil
                updated.lastSessionId = nil
            }
            hosts[idx] = updated
            saved = updated
        } else {
            let created = SavedHostProfile(
                id: resolvedId,
                serverHostId: acceptedServerId,
                name: resolvedName,
                baseUrl: normalizedUrl,
                defaultCwd: resolvedCwd
            )
            hosts.append(created)
            saved = created
        }

        saveHosts(hosts)
        if !trimmedToken.isEmpty {
            tokens.saveToken(trimmedToken, forHostId: saved.id)
        } else if !(keepExistingTokenIfEmpty && canReuseExistingToken) {
            tokens.deleteToken(forHostId: saved.id)
        }
        return .success(saved)
    }

    /// Convenience wrapper returning `nil` when URL or token transport validation fails.
    @discardableResult
    func upsertHost(
        id: String? = nil,
        serverHostId: String? = nil,
        name: String?,
        rawUrl: String,
        token: String?,
        keepExistingTokenIfEmpty: Bool = false,
        defaultCwd: String? = nil
    ) -> SavedHostProfile? {
        try? upsertHostValidated(
            id: id,
            serverHostId: serverHostId,
            name: name,
            rawUrl: rawUrl,
            token: token,
            keepExistingTokenIfEmpty: keepExistingTokenIfEmpty,
            defaultCwd: defaultCwd
        ).get()
    }

    /// Parses and validates an external `redstart://connect?...` pairing URI into a confirmation request
    /// without persisting or mutating saved hosts yet.
    func buildExternalPairingRequest(_ rawUri: String) -> PendingPairingRequest? {
        guard let config = parsePairingUri(raw: rawUri.trimmingCharacters(in: .whitespacesAndNewlines)),
              let normalizedUrl = HostUrlResolver.validatedWebSocketUrl(config.url)
        else {
            return nil
        }
        let trimmedToken = config.token?.trimmingCharacters(in: .whitespacesAndNewlines)
        let nonEmptyToken = (trimmedToken?.isEmpty == false) ? trimmedToken : nil
        let safeTransport = HostUrlResolver.isSafeTokenTransport(normalizedUrl)
        if nonEmptyToken != nil && !safeTransport {
            return nil
        }

        let targetKey = HostUrlResolver.canonicalHostKey(normalizedUrl)
        let matched = loadHosts().first { HostUrlResolver.canonicalHostKey($0.baseUrl) == targetKey }
        let name = config.name?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedName = (name?.isEmpty == false)
            ? name!
            : (matched?.name ?? HostUrlResolver.inferDisplayName(from: normalizedUrl))
        let cwd = config.cwd?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedCwd = (cwd?.isEmpty == false) ? cwd! : (matched?.defaultCwd ?? ".")

        return PendingPairingRequest(
            id: UUID().uuidString,
            url: normalizedUrl,
            name: resolvedName,
            cwd: resolvedCwd,
            token: nonEmptyToken,
            serverHostId: config.hostId,
            isUnencrypted: normalizedUrl.lowercased().hasPrefix("ws://")
        )
    }

    /// Parses and applies a user-initiated `redstart://connect?...` pairing URI using `redstart-core`.
    func applyPairingUri(_ rawUri: String) -> SavedHostProfile? {
        guard let req = buildExternalPairingRequest(rawUri) else { return nil }
        return upsertHost(
            serverHostId: req.serverHostId,
            name: req.name,
            rawUrl: req.url,
            token: req.token,
            keepExistingTokenIfEmpty: req.token == nil,
            defaultCwd: req.cwd
        )
    }

    func updateHostSessionState(hostId: String, serverHostId: String?, agentId: String?, sessionId: String?) {
        var hosts = loadHosts()
        guard let idx = hosts.firstIndex(where: { $0.id == hostId }) else { return }
        if let accepted = Self.acceptNonCollidingServerHostId(
            hosts: hosts,
            selfId: hostId,
            canonicalKey: HostUrlResolver.canonicalHostKey(hosts[idx].baseUrl),
            candidate: serverHostId
        ) {
            hosts[idx].serverHostId = accepted
        }
        if let agentId, !agentId.isEmpty {
            hosts[idx].lastAgentId = agentId
        }
        if let sessionId, !sessionId.isEmpty {
            hosts[idx].lastSessionId = sessionId
        }
        saveHosts(hosts)
    }

    func deleteHost(id: String) {
        var hosts = loadHosts()
        hosts.removeAll { $0.id == id }
        saveHosts(hosts)
        tokens.deleteToken(forHostId: id)
        if activeHostId == id {
            activeHostId = hosts.first?.id
        }
    }
}
