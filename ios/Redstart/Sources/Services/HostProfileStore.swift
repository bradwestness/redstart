import Foundation
import RedstartCore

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

    /// Inserts or updates a host profile by `id`, `serverHostId`, or canonical URL and stores its token in Keychain.
    @discardableResult
    func upsertHost(
        id: String? = nil,
        serverHostId: String? = nil,
        name: String?,
        rawUrl: String,
        token: String?,
        keepExistingTokenIfEmpty: Bool = false,
        defaultCwd: String? = nil
    ) -> SavedHostProfile {
        let normalizedUrl = HostUrlResolver.normalizeWebSocketUrl(rawUrl)
        let targetKey = HostUrlResolver.canonicalHostKey(normalizedUrl)
        var hosts = loadHosts()

        let existingIndex = hosts.firstIndex { existing in
            if let id, existing.id == id { return true }
            if let serverHostId, !serverHostId.isEmpty, existing.serverHostId == serverHostId {
                return true
            }
            return HostUrlResolver.canonicalHostKey(existing.baseUrl) == targetKey
        }

        let resolvedName: String = {
            let trimmed = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !trimmed.isEmpty { return trimmed }
            if let idx = existingIndex, !hosts[idx].name.isEmpty { return hosts[idx].name }
            return HostUrlResolver.inferDisplayName(from: normalizedUrl)
        }()

        let resolvedCwd: String = {
            let trimmed = defaultCwd?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !trimmed.isEmpty { return trimmed }
            if let idx = existingIndex { return hosts[idx].defaultCwd }
            return "."
        }()

        let saved: SavedHostProfile
        if let idx = existingIndex {
            var updated = hosts[idx]
            updated.name = resolvedName
            updated.baseUrl = normalizedUrl
            updated.defaultCwd = resolvedCwd
            if let serverHostId, !serverHostId.isEmpty {
                updated.serverHostId = serverHostId
            }
            hosts[idx] = updated
            saved = updated
        } else {
            let created = SavedHostProfile(
                id: id ?? UUID().uuidString,
                serverHostId: serverHostId,
                name: resolvedName,
                baseUrl: normalizedUrl,
                defaultCwd: resolvedCwd
            )
            hosts.append(created)
            saved = created
        }

        saveHosts(hosts)
        let trimmedToken = token?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmedToken.isEmpty {
            tokens.saveToken(trimmedToken, forHostId: saved.id)
        } else if !keepExistingTokenIfEmpty {
            tokens.deleteToken(forHostId: saved.id)
        }
        return saved
    }

    /// Parses and applies a `redstart://connect?...` pairing URI using `redstart-core`.
    func applyPairingUri(_ rawUri: String) -> SavedHostProfile? {
        guard let config = parsePairingUri(raw: rawUri.trimmingCharacters(in: .whitespacesAndNewlines)) else {
            return nil
        }
        return upsertHost(
            serverHostId: config.hostId,
            name: config.name,
            rawUrl: config.url,
            token: config.token,
            keepExistingTokenIfEmpty: config.token == nil,
            defaultCwd: config.cwd
        )
    }

    func updateHostSessionState(hostId: String, serverHostId: String?, agentId: String?, sessionId: String?) {
        var hosts = loadHosts()
        guard let idx = hosts.firstIndex(where: { $0.id == hostId }) else { return }
        if let serverHostId, !serverHostId.isEmpty {
            hosts[idx].serverHostId = serverHostId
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
