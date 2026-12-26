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

/// Staged pairing request from an external `redstart://` deep link awaiting explicit user approval.
struct PendingPairingRequest: Equatable, Identifiable, Sendable {
    let id: String
    let url: String
    let name: String
    let cwd: String
    let token: String?
    let serverHostId: String?
    let isUnencrypted: Bool
}

struct NormalizedHostOrigin: Equatable, Hashable, Sendable {
    let scheme: String
    let host: String
    let port: Int
}

enum HostUrlResolver {
    private static let defaultWssPort = 443
    private static let defaultWsPort = 80

    /// Returns `true` strictly for loopback hosts (`localhost`, `::1`, or valid IPv4 `127.0.0.0/8`).
    static func isLoopbackHost(_ rawHost: String) -> Bool {
        var host = rawHost.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if host.hasPrefix("[") && host.hasSuffix("]") {
            host = String(host.dropFirst().dropLast())
        }
        if host == "localhost" || host == "::1" {
            return true
        }
        let octets = host.split(separator: ".", omittingEmptySubsequences: false)
        guard octets.count == 4 else { return false }
        var nums: [Int] = []
        nums.reserveCapacity(4)
        for part in octets {
            guard !part.isEmpty, part.allSatisfy(\.isASCII), part.allSatisfy(\.isNumber),
                  let val = Int(part), (0...255).contains(val)
            else {
                return false
            }
            nums.append(val)
        }
        return nums[0] == 127
    }

    /// Validates and normalizes a user-entered host URL (https/http/wss/ws or bare hostname)
    /// into a canonical WebSocket ACP URL, stripping fragments and any embedded `?token=` parameter.
    /// Returns `nil` for invalid schemes, embedded userinfo, forbidden characters, or path traversal.
    static func validatedWebSocketUrl(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !containsForbiddenUrlChars(trimmed) else { return nil }

        let candidate: String
        if let schemeRange = trimmed.range(of: "://") {
            let scheme = trimmed[..<schemeRange.lowerBound].lowercased()
            let rest = trimmed[schemeRange.upperBound...]
            switch scheme {
            case "wss", "https":
                candidate = "wss://" + rest
            case "ws", "http":
                candidate = "ws://" + rest
            default:
                return nil
            }
        } else {
            // Reject non-hierarchical schemes like `javascript:alert(1)` or `mailto:user@host`.
            guard let bareHost = extractBareAuthorityHost(trimmed) else { return nil }
            let scheme = isLoopbackHost(bareHost) ? "ws://" : "wss://"
            candidate = scheme + trimmed
        }

        guard !rawAuthorityContainsAt(candidate) else { return nil }
        guard var comps = URLComponents(string: candidate),
              let scheme = comps.scheme?.lowercased(),
              scheme == "ws" || scheme == "wss",
              comps.user == nil,
              comps.password == nil,
              let host = comps.host?.trimmingCharacters(in: .whitespacesAndNewlines),
              !host.isEmpty
        else {
            return nil
        }
        if let port = comps.port, !(1...65535).contains(port) {
            return nil
        }
        if hasUnsafePathTraversal(comps.percentEncodedPath) {
            return nil
        }

        comps.scheme = scheme
        comps.host = host.lowercased()
        comps.fragment = nil

        if comps.path.isEmpty || comps.path == "/" || comps.path == "/ui" || comps.path == "/ui/" {
            comps.path = "/acp"
        } else if comps.path.hasSuffix("/ui") {
            let stripped = String(comps.path.dropLast("/ui".count))
            comps.path = stripped.isEmpty ? "/acp" : stripped
        } else if comps.path.hasSuffix("/ui/") {
            let stripped = String(comps.path.dropLast("/ui/".count))
            comps.path = stripped.isEmpty ? "/acp" : stripped
        }

        if let queryItems = comps.queryItems {
            let filtered = queryItems.filter { $0.name.lowercased() != "token" }
            comps.queryItems = filtered.isEmpty ? nil : filtered
        }

        return comps.string
    }

    /// Normalizes a user-entered host URL into a canonical WebSocket ACP URL, or `""` if invalid.
    static func normalizeWebSocketUrl(_ raw: String) -> String {
        validatedWebSocketUrl(raw) ?? ""
    }

    /// Returns `true` only when `rawUrl` is a valid `wss://` URL or a loopback `ws://` URL.
    static func isSafeTokenTransport(_ rawUrl: String) -> Bool {
        guard let normalized = validatedWebSocketUrl(rawUrl),
              let comps = URLComponents(string: normalized),
              let scheme = comps.scheme?.lowercased(),
              let host = comps.host
        else {
            return false
        }
        return scheme == "wss" || (scheme == "ws" && isLoopbackHost(host))
    }

    /// Extracts normalized `(scheme, host, port)` origin for token-isolation comparisons.
    static func normalizedOrigin(_ rawUrl: String) -> NormalizedHostOrigin? {
        guard let normalized = validatedWebSocketUrl(rawUrl),
              let comps = URLComponents(string: normalized),
              let scheme = comps.scheme?.lowercased(),
              let host = comps.host?.lowercased()
        else {
            return nil
        }
        let port = comps.port ?? (scheme == "wss" ? defaultWssPort : defaultWsPort)
        return NormalizedHostOrigin(scheme: scheme, host: host, port: port)
    }

    /// Returns `true` only when a token saved for `savedUrl` may safely be reused for `targetUrl`.
    static func canReuseToken(from savedUrl: String, to targetUrl: String) -> Bool {
        guard let savedOrigin = normalizedOrigin(savedUrl),
              let targetOrigin = normalizedOrigin(targetUrl),
              isSafeTokenTransport(targetUrl)
        else {
            return false
        }
        if savedOrigin.scheme == "wss" && targetOrigin.scheme != "wss" {
            return false
        }
        guard savedOrigin == targetOrigin else { return false }
        let savedKey = canonicalHostKey(savedUrl)
        let targetKey = canonicalHostKey(targetUrl)
        return !savedKey.isEmpty && savedKey == targetKey
    }

    /// Returns a host-scoped WebSocket URL targeting a specific `agentId` (`?agent=<id>`).
    static func webSocketUrl(baseUrl: String, agentId: String?) -> String {
        guard let normalized = validatedWebSocketUrl(baseUrl) else { return "" }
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

    /// Strips query/fragment and normalizes scheme/host/default-port/path for stable profile deduplication.
    static func canonicalHostKey(_ rawUrl: String) -> String {
        guard let normalized = validatedWebSocketUrl(rawUrl),
              var comps = URLComponents(string: normalized),
              let scheme = comps.scheme?.lowercased()
        else {
            return ""
        }
        comps.query = nil
        comps.fragment = nil
        comps.scheme = scheme
        comps.host = comps.host?.lowercased()
        let defaultPort = (scheme == "wss") ? defaultWssPort : defaultWsPort
        if comps.port == defaultPort {
            comps.port = nil
        }
        return (comps.string ?? normalized).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    }

    /// Derives a friendly host display name from a URL when no explicit name was provided.
    static func inferDisplayName(from rawUrl: String) -> String {
        guard let normalized = validatedWebSocketUrl(rawUrl),
              let host = URLComponents(string: normalized)?.host,
              !host.isEmpty
        else {
            return "Redstart Host"
        }
        if isLoopbackHost(host) {
            return host == "127.0.0.1" ? "127.0.0.1" : host
        }
        if let dotIdx = host.firstIndex(of: ".") {
            let short = String(host[..<dotIdx])
            if !short.isEmpty { return short }
        }
        return host
    }

    // MARK: - Validation helpers

    private static func containsForbiddenUrlChars(_ value: String) -> Bool {
        for scalar in value.unicodeScalars {
            if scalar.properties.generalCategory == .control
                || scalar.properties.isWhitespace
                || scalar == "\\"
                || isBidiControl(scalar)
            {
                return true
            }
        }
        return false
    }

    private static func isBidiControl(_ scalar: UnicodeScalar) -> Bool {
        switch scalar.value {
        case 0x061C, 0x200E, 0x200F, 0x202A...0x202E, 0x2066...0x2069:
            return true
        default:
            return false
        }
    }

    private static func rawAuthorityContainsAt(_ raw: String) -> Bool {
        guard let range = raw.range(of: "://") else { return true }
        let afterScheme = raw[range.upperBound...]
        let endIdx = afterScheme.firstIndex { $0 == "/" || $0 == "?" || $0 == "#" } ?? afterScheme.endIndex
        let authority = afterScheme[..<endIdx]
        return authority.isEmpty || authority.contains("@")
    }

    private static func extractBareAuthorityHost(_ raw: String) -> String? {
        let endIdx = raw.firstIndex { $0 == "/" || $0 == "?" || $0 == "#" } ?? raw.endIndex
        let authority = String(raw[..<endIdx])
        guard !authority.isEmpty, !authority.contains("@") else { return nil }
        if authority.hasPrefix("[") {
            guard let closeIdx = authority.firstIndex(of: "]") else { return nil }
            let afterClose = authority[authority.index(after: closeIdx)...]
            if !afterClose.isEmpty {
                guard afterClose.hasPrefix(":"),
                      let port = Int(afterClose.dropFirst()),
                      (1...65535).contains(port)
                else {
                    return nil
                }
            }
            return String(authority[...closeIdx])
        }
        if let colonIdx = authority.firstIndex(of: ":") {
            let portPart = authority[authority.index(after: colonIdx)...]
            guard !portPart.isEmpty,
                  portPart.allSatisfy(\.isASCII),
                  portPart.allSatisfy(\.isNumber),
                  let port = Int(portPart),
                  (1...65535).contains(port)
            else {
                return nil
            }
            let host = String(authority[..<colonIdx])
            return host.isEmpty ? nil : host
        }
        return authority
    }

    private static func hasUnsafePathTraversal(_ rawPath: String) -> Bool {
        guard !rawPath.isEmpty else { return false }
        if rawPath.contains("//") || rawPath.contains("\\") { return true }
        let lower = rawPath.lowercased()
        if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%00") { return true }
        let trimmed = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard !trimmed.isEmpty else { return false }
        for seg in trimmed.split(separator: "/", omittingEmptySubsequences: false) {
            if seg.isEmpty { return true }
            let decoded = String(seg)
                .replacingOccurrences(of: "%2e", with: ".")
                .replacingOccurrences(of: "%2E", with: ".")
            if decoded == "." || decoded == ".." { return true }
        }
        return false
    }
}
