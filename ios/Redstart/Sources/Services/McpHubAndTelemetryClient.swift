import Foundation
import RedstartCore

/// Authenticated REST client for `/api/mcp-hub/*` and `/api/sessions/{id}/telemetry`.
final class McpHubAndTelemetryClient: Sendable {
    static let shared = McpHubAndTelemetryClient()

    private static let maxResponseBytes = 512 * 1024
    private let transport: PushHttpTransport

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 12.0
        config.timeoutIntervalForResource = 20.0
        config.waitsForConnectivity = false
        config.httpShouldSetCookies = false
        config.urlCache = nil
        return URLSession(
            configuration: config,
            delegate: NoRedirectSessionDelegate(),
            delegateQueue: nil
        )
    }()

    init(transport: PushHttpTransport? = nil) {
        self.transport = transport ?? Self.liveTransport
    }

    func listMcpServers(
        wsUrl: String,
        token: String?
    ) async -> Result<McpHubListResponse, PushApiError> {
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/mcp-hub/servers",
            method: "GET",
            token: token,
            body: nil
        )
        return raw.flatMap { data in
            do {
                return .success(try JSONDecoder().decode(McpHubListResponse.self, from: data))
            } catch {
                return .failure(.serverError("Invalid MCP Hub server list response."))
            }
        }
    }

    func upsertMcpServer(
        wsUrl: String,
        token: String?,
        payload: McpHubUpsertPayload
    ) async -> Result<Void, PushApiError> {
        guard let body = try? JSONEncoder().encode(payload) else {
            return .failure(.serverError("Failed encoding MCP Hub server."))
        }
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/mcp-hub/servers",
            method: "POST",
            token: token,
            body: body
        ).map { _ in () }
    }

    func updateServerFlags(
        wsUrl: String,
        token: String?,
        id: String,
        enabled: Bool? = nil,
        attachDefault: Bool? = nil,
        shareWithFleet: Bool? = nil
    ) async -> Result<Void, PushApiError> {
        struct FlagsBody: Encodable {
            let enabled: Bool?
            let attachDefault: Bool?
            let shareWithFleet: Bool?
            enum CodingKeys: String, CodingKey {
                case enabled
                case attachDefault = "attach_default"
                case shareWithFleet = "share_with_fleet"
            }
        }
        guard let body = try? JSONEncoder().encode(
            FlagsBody(enabled: enabled, attachDefault: attachDefault, shareWithFleet: shareWithFleet)
        ) else {
            return .failure(.serverError("Failed encoding MCP server flags."))
        }
        let enc = encodePathSegment(id)
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/mcp-hub/servers/\(enc)/flags",
            method: "POST",
            token: token,
            body: body
        ).map { _ in () }
    }

    func deleteMcpServer(
        wsUrl: String,
        token: String?,
        id: String
    ) async -> Result<Void, PushApiError> {
        let enc = encodePathSegment(id)
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/mcp-hub/servers/\(enc)",
            method: "DELETE",
            token: token,
            body: nil
        ).map { _ in () }
    }

    func startOAuthFlow(
        wsUrl: String,
        token: String?,
        id: String
    ) async -> Result<URL, PushApiError> {
        let enc = encodePathSegment(id)
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/mcp-hub/servers/\(enc)/oauth/start",
            method: "POST",
            token: token,
            body: Data("{}".utf8)
        )
        return raw.flatMap { data in
            guard let parsed = try? JSONDecoder().decode(McpHubOAuthStartResponse.self, from: data),
                  let rawUrl = parsed.authorizeUrl,
                  isSafeWebLinkUrl(url: rawUrl),
                  let url = URL(string: rawUrl)
            else {
                let msg = PushAndSpeakersParser.extractServerError(data)
                    ?? "OAuth authorization URL unavailable."
                return .failure(.serverError(msg))
            }
            return .success(url)
        }
    }

    func fetchSessionTelemetry(
        wsUrl: String,
        token: String?,
        sessionId: String,
        limit: Int = 50
    ) async -> Result<[TurnTelemetryItem], PushApiError> {
        let cleanSid = sessionId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanSid.isEmpty else { return .success([]) }
        let enc = encodePathSegment(cleanSid)
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/sessions/\(enc)/telemetry?limit=\(limit)",
            method: "GET",
            token: token,
            body: nil
        )
        return raw.flatMap { data in
            do {
                let resp = try JSONDecoder().decode(SessionTelemetryResponse.self, from: data)
                return .success(resp.turns)
            } catch {
                return .failure(.serverError("Invalid turn telemetry response."))
            }
        }
    }

    private func encodePathSegment(_ raw: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove(charactersIn: "/?&=#%")
        return raw.addingPercentEncoding(withAllowedCharacters: allowed) ?? raw
    }

    private func requestCandidates(
        wsUrl: String,
        endpointPath: String,
        method: String,
        token: String?,
        body: Data?
    ) async -> Result<Data, PushApiError> {
        let trimmed = wsUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .failure(.invalidHostUrl) }
        let urls = candidateHttpEndpoints(wsUrl: trimmed, endpointPath: endpointPath)
            .compactMap(URL.init(string:))
        guard !urls.isEmpty else { return .failure(.invalidHostUrl) }

        let safeToken: String? = HostUrlResolver.isSafeTokenTransport(trimmed)
            ? token?.trimmingCharacters(in: .whitespacesAndNewlines)
            : nil

        var lastError: PushApiError = .transportError("Unable to reach host.")
        for url in urls {
            var req = URLRequest(url: url)
            req.httpMethod = method
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            if let safeToken, !safeToken.isEmpty {
                req.setValue("Bearer \(safeToken)", forHTTPHeaderField: "Authorization")
            }
            if let body {
                req.httpBody = body
                req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
            }
            do {
                let (data, http) = try await transport(req)
                switch http.statusCode {
                case 200...299:
                    return .success(data)
                case 401:
                    return .failure(.unauthorized)
                case 403:
                    return .failure(.forbidden)
                case 400, 404, 409, 422:
                    let msg = PushAndSpeakersParser.extractServerError(data)
                        ?? "HTTP \(http.statusCode)"
                    return .failure(.serverError(msg))
                default:
                    let detail = PushAndSpeakersParser.extractServerError(data)
                    lastError = .serverError(detail ?? "HTTP \(http.statusCode)")
                }
            } catch {
                lastError = .transportError(error.localizedDescription)
            }
        }
        return .failure(lastError)
    }

    private static let liveTransport: PushHttpTransport = { request in
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw URLError(.badServerResponse)
        }
        if data.count > maxResponseBytes {
            throw URLError(.dataLengthExceedsMaximum)
        }
        return (data, http)
    }
}
