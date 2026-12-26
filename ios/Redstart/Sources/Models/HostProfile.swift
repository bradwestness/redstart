import Foundation

/// Non-secret host profile metadata persisted in `UserDefaults`; bearer tokens live strictly in Keychain.
struct SavedHostProfile: Codable, Equatable, Hashable, Identifiable, Sendable {
    var id: String
    var serverHostId: String?
    var name: String
    var baseUrl: String
    var defaultCwd: String
    var lastAgentId: String?
    var lastSessionId: String?

    init(
        id: String = UUID().uuidString,
        serverHostId: String? = nil,
        name: String,
        baseUrl: String,
        defaultCwd: String = ".",
        lastAgentId: String? = nil,
        lastSessionId: String? = nil
    ) {
        self.id = id
        self.serverHostId = serverHostId
        self.name = name
        self.baseUrl = baseUrl
        self.defaultCwd = defaultCwd
        self.lastAgentId = lastAgentId
        self.lastSessionId = lastSessionId
    }
}

enum HostUrlResolver {
    /// Normalizes a user-entered host URL (https/http/wss/ws or bare hostname) into a canonical WebSocket ACP URL.
    static func normalizeWebSocketUrl(_ raw: String) -> String {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }

        if !trimmed.contains("://") {
            let lower = trimmed.lowercased()
            let isLoopback = lower.hasPrefix("localhost")
                || lower.hasPrefix("127.0.0.1")
                || lower.hasPrefix("[::1]")
            trimmed = (isLoopback ? "ws://" : "wss://") + trimmed
        } else if trimmed.lowercased().hasPrefix("https://") {
            trimmed = "wss://" + trimmed.dropFirst("https://".count)
        } else if trimmed.lowercased().hasPrefix("http://") {
            trimmed = "ws://" + trimmed.dropFirst("http://".count)
        }

        guard var comps = URLComponents(string: trimmed), let host = comps.host, !host.isEmpty else {
            return trimmed
        }
        if comps.path.isEmpty || comps.path == "/" {
            comps.path = "/acp"
        } else if comps.path == "/ui" || comps.path == "/ui/" {
            comps.path = "/acp"
        } else if comps.path.hasSuffix("/ui") {
            comps.path = String(comps.path.dropLast("/ui".count))
        } else if comps.path.hasSuffix("/ui/") {
            comps.path = String(comps.path.dropLast("/ui/".count))
        }
        return comps.string ?? trimmed
    }

    /// Returns a host-scoped WebSocket URL targeting a specific `agentId` (`?agent=<id>`).
    static func webSocketUrl(baseUrl: String, agentId: String?) -> String {
        let normalized = normalizeWebSocketUrl(baseUrl)
        guard let rawAgent = agentId?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawAgent.isEmpty,
              var comps = URLComponents(string: normalized)
        else {
            return normalized
        }
        var items = comps.queryItems ?? []
        items.removeAll { $0.name == "agent" }
        items.append(URLQueryItem(name: "agent", value: rawAgent))
        comps.queryItems = items
        return comps.string ?? normalized
    }

    /// Strips query/fragment and normalizes scheme/host/port/path for stable profile deduplication.
    static func canonicalHostKey(_ rawUrl: String) -> String {
        let normalized = normalizeWebSocketUrl(rawUrl)
        guard var comps = URLComponents(string: normalized) else {
            return normalized.lowercased()
        }
        comps.query = nil
        comps.fragment = nil
        comps.scheme = comps.scheme?.lowercased()
        comps.host = comps.host?.lowercased()
        return (comps.string ?? normalized).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    }

    /// Derives a friendly host display name from a URL when no explicit name was provided.
    static func inferDisplayName(from rawUrl: String) -> String {
        let normalized = normalizeWebSocketUrl(rawUrl)
        guard let host = URLComponents(string: normalized)?.host, !host.isEmpty else {
            return "Redstart Host"
        }
        if let dotIdx = host.firstIndex(of: "."), !host.hasPrefix("127.") {
            let short = String(host[..<dotIdx])
            if !short.isEmpty { return short }
        }
        return host
    }
}
